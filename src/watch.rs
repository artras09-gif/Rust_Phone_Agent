use crate::{
    jobs::{Job, Status},
    posting::{self, Mode, Plan, Platform},
    postspec, scenario,
};

use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

const STABLE: Duration = Duration::from_secs(5);
const VIDEO_EXTENSIONS: [&str; 5] = ["mp4", "mov", "m4v", "mkv", "webm"];

pub use crate::prefs::WatchRule as Rule;

#[derive(Clone, PartialEq, Eq)]
struct Stamp {
    video: (u64, SystemTime),
    caption: Option<(u64, SystemTime)>,
}

struct Observation {
    stamp: Stamp,
    stable_since: Instant,
    retry_after: Instant,
    handled: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Candidate {
    pub phone: String,
    pub source: PathBuf,
}

#[derive(Default)]
pub struct Scanner {
    observations: BTreeMap<Candidate, Observation>,
    routes: BTreeMap<Platform, String>,
}

pub struct Prepared {
    pub candidate: Candidate,
    pub jobs: Vec<Job>,
}

pub type Report = (
    Scanner,
    Scan,
    BTreeMap<String, Rule>,
    BTreeMap<Platform, String>,
);

pub struct Scan {
    pub batches: Vec<Prepared>,
    pub messages: BTreeMap<String, String>,
}

impl Scanner {
    pub fn acknowledge(&mut self, candidate: &Candidate) {
        if let Some(item) = self.observations.get_mut(candidate) {
            item.handled = true;
        }
    }

    pub fn forget(&mut self, phone: &str) {
        self.observations
            .retain(|candidate, _| candidate.phone != phone);
    }

    pub fn scan(
        &mut self,
        rules: &BTreeMap<String, Rule>,
        routes: &BTreeMap<Platform, String>,
        media: &Path,
        observed_at: Instant,
        epoch: u64,
    ) -> Scan {
        if &self.routes != routes {
            self.observations.clear();
            self.routes.clone_from(routes);
        }
        let mut scan = Scan {
            batches: Vec::new(),
            messages: BTreeMap::new(),
        };
        let mut seen = BTreeSet::new();
        for (phone, rule) in rules.iter().filter(|(_, rule)| rule.enabled) {
            let folder = Path::new(&rule.folder);
            match fs::read_dir(folder) {
                Ok(files) => {
                    let mut paths = Vec::new();
                    for entry in files {
                        match entry {
                            Ok(entry) if extension(&entry.path()).is_some() => {
                                paths.push(entry.path())
                            }
                            Ok(_) => {}
                            Err(error) => {
                                scan.messages
                                    .insert(phone.clone(), format!("Чтение папки • {error}"));
                            }
                        }
                    }
                    paths.sort_unstable();
                    for source in paths {
                        let candidate = Candidate {
                            phone: phone.clone(),
                            source,
                        };
                        let Ok(stamp) = stamp(&candidate.source) else {
                            continue;
                        };
                        seen.insert(candidate.clone());
                        let item =
                            self.observations
                                .entry(candidate.clone())
                                .or_insert_with(|| Observation {
                                    stamp: stamp.clone(),
                                    stable_since: observed_at,
                                    retry_after: observed_at,
                                    handled: false,
                                });
                        if item.stamp != stamp {
                            *item = Observation {
                                stamp,
                                stable_since: observed_at,
                                retry_after: observed_at,
                                handled: false,
                            };
                        }
                        if item.handled
                            || observed_at.saturating_duration_since(item.stable_since) < STABLE
                            || observed_at < item.retry_after
                            || scan.batches.len() >= 4
                        {
                            continue;
                        }
                        match prepare(&candidate, rule, routes, media, &item.stamp, epoch) {
                            Ok(jobs) => scan.batches.push(Prepared { candidate, jobs }),
                            Err(error) => {
                                // A corrected caption or growing file changes the stamp and gets a new observation.
                                item.retry_after = observed_at + Duration::from_secs(30);
                                if matches!(
                                    error.kind(),
                                    io::ErrorKind::InvalidData | io::ErrorKind::InvalidInput
                                ) {
                                    item.handled = true;
                                }
                                let name = candidate
                                    .source
                                    .file_name()
                                    .unwrap_or_default()
                                    .to_string_lossy();
                                scan.messages
                                    .insert(phone.clone(), format!("{name} • {error}"));
                            }
                        }
                    }
                }
                Err(error) => {
                    scan.messages
                        .insert(phone.clone(), format!("Папка недоступна • {error}"));
                }
            }
        }
        self.observations
            .retain(|candidate, _| seen.contains(candidate));
        scan
    }
}

fn extension(path: &Path) -> Option<String> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    VIDEO_EXTENSIONS.contains(&ext.as_str()).then_some(ext)
}

fn file_stamp(metadata: &Metadata) -> io::Result<(u64, SystemTime)> {
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return Err(io::Error::other("Нужен обычный файл"));
    }
    Ok((metadata.len(), metadata.modified()?))
}

fn stamp(path: &Path) -> io::Result<Stamp> {
    let video = file_stamp(&fs::symlink_metadata(path)?)?;
    let caption = match fs::symlink_metadata(path.with_extension("txt")) {
        Ok(meta) => Some(file_stamp(&meta)?),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    Ok(Stamp { video, caption })
}

fn stable_open(path: &Path, expected: (u64, SystemTime)) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // Allow other readers. On Windows this denies new writers while the file is read.
        options.share_mode(1);
    }
    let file = options.open(path)?;
    if file_stamp(&file.metadata()?)? != expected {
        return Err(io::Error::other("Файл ещё изменяется"));
    }
    Ok(file)
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

fn prepare(
    candidate: &Candidate,
    rule: &Rule,
    routes: &BTreeMap<Platform, String>,
    media: &Path,
    expected: &Stamp,
    epoch: u64,
) -> io::Result<Vec<Job>> {
    let mut caption = String::new();
    if let Some(caption_stamp) = expected.caption {
        if caption_stamp.0 > 64 * 1024 {
            return Err(invalid("Файл подписи больше 64 КБ"));
        }
        stable_open(&candidate.source.with_extension("txt"), caption_stamp)?
            .read_to_string(&mut caption)?;
    }
    let spec = postspec::parse(&caption, &rule.targets, epoch).map_err(invalid)?;
    let mode = if rule.publish {
        Mode::Publish
    } else {
        Mode::Draft
    };
    let mut jobs = Vec::new();
    for platform in spec.targets {
        let path = routes
            .get(&platform)
            .map_or(platform.default_route(), String::as_str);
        let mut workflow = scenario::load_ref(path).map_err(|error| invalid(error.to_string()))?;
        for step in &mut workflow.steps {
            if let scenario::Step::SetAudience { choice, .. } = step {
                if rule.audience.is_some() {
                    *choice = rule.audience;
                }
            }
        }
        posting::validate_route(&workflow, platform, mode)
            .map_err(|error| invalid(format!("{} • {error}", platform.detail().0)))?;
        let description = spec
            .captions
            .get(&platform)
            .unwrap_or(&spec.caption)
            .clone();
        if description.len() > 8000 {
            return Err(invalid("Описание слишком длинное"));
        }
        jobs.push(Job {
            phone: candidate.phone.clone(),
            model: rule.model.clone(),
            path: String::new(),
            at: spec.when,
            status: Status::Waiting,
            scenario: Some(workflow),
            caption: description,
            repeat_minutes: 0,
            rule_id: None,
            feed: None,
            feed_report: None,
            publication: Some(Plan {
                platform,
                mode,
                fingerprint: String::new(),
                size: 0,
                manual_start: false,
                telegram: None,
                telegram_request: None,
                cover: None,
            }),
            result: None,
            analytics: None,
            snapshot: None,
        });
    }
    let imported = copy_video(&candidate.source, expected, media)?;
    for task in &mut jobs {
        task.path = imported.0.to_string_lossy().into_owned();
        if let Some(plan) = &mut task.publication {
            plan.fingerprint.clone_from(&imported.1);
            plan.size = expected.video.0;
        }
    }
    Ok(jobs)
}

fn copy_video(source: &Path, expected: &Stamp, media: &Path) -> io::Result<(PathBuf, String)> {
    let ext = extension(source).ok_or_else(|| invalid("Неподдерживаемый тип видео"))?;
    if expected.video.0 < 64 * 1024 {
        return Err(invalid("Видео занимает меньше 64 КБ"));
    }
    let mut input = stable_open(source, expected.video)?;
    let mut header = [0; 12];
    input.read_exact(&mut header)?;
    let valid = match ext.as_str() {
        "mkv" | "webm" => header[..4] == [0x1a, 0x45, 0xdf, 0xa3],
        _ => {
            &header[4..8] == b"ftyp"
                || (ext == "mov" && matches!(&header[4..8], b"moov" | b"mdat" | b"wide" | b"free"))
        }
    };
    if !valid {
        return Err(invalid("Содержимое не похоже на указанный видеоконтейнер"));
    }
    fs::create_dir_all(media)?;
    let unique = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let temporary = media.join(format!("import-{}-{unique}.part", std::process::id()));
    let mut output = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&temporary)?;
    let result = (|| {
        let mut digest = Sha256::new();
        output.write_all(&header)?;
        digest.update(header);
        let mut bytes = header.len() as u64;
        let mut buffer = vec![0; 128 * 1024];
        loop {
            let read = input.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            output.write_all(&buffer[..read])?;
            digest.update(&buffer[..read]);
            bytes += read as u64;
        }
        if bytes != expected.video.0 || &stamp(source)? != expected {
            return Err(io::Error::other(
                "Видео или подпись изменились во время копирования",
            ));
        }
        output.sync_all()?;
        let hash = format!("{:x}", digest.finalize());
        Ok((media.join(format!("{hash}.{ext}")), hash))
    })();
    drop(output);
    let result = result.and_then(|(path, hash)| {
        if path.exists() {
            if posting::fingerprint(&path, || false)? == (hash.clone(), expected.video.0) {
                return Ok((path, hash));
            }
            return Err(io::Error::other("Сохранённая копия видео изменилась"));
        }
        fs::rename(&temporary, &path)?;
        Ok((path, hash))
    });
    let _ = fs::remove_file(temporary);
    result
}

pub fn already_imported(queue: &[Job], incoming: &Job) -> bool {
    let Some(plan) = &incoming.publication else {
        return false;
    };
    queue.iter().any(|job| {
        job.phone == incoming.phone
            && job.publication.as_ref().is_some_and(|prior| {
                prior.platform == plan.platform
                    && prior.mode == plan.mode
                    && prior.fingerprint == plan.fingerprint
            })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn watches_stable_video_and_keeps_source_idempotent_after_restart() {
        let stamp = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base =
            std::env::temp_dir().join(format!("phonehub-watch-{}-{stamp}", std::process::id()));
        fs::create_dir(&base).unwrap();
        let folder = base.join("input");
        let media = base.join("media");
        fs::create_dir_all(&folder).unwrap();
        let source = folder.join("Тест.mp4");
        let caption = folder.join("Тест.txt");
        let mut video = vec![0; 70_000];
        video[4..8].copy_from_slice(b"ftyp");
        fs::write(&source, &video).unwrap();
        fs::write(&caption, "куда: рилс\nописание: Тест на русском").unwrap();
        fs::write(folder.join("Не видео.mp4"), vec![1; 70_000]).unwrap();
        let rules = BTreeMap::from([(
            "phone".into(),
            Rule {
                enabled: true,
                model: "test".into(),
                folder: folder.to_string_lossy().into_owned(),
                targets: BTreeSet::from([Platform::TikTok]),
                ..Rule::default()
            },
        )]);
        let routes = BTreeMap::new();
        let mut scan = Scanner::default();
        let t = Instant::now();
        let epoch = crate::jobs::now();
        assert!(scan
            .scan(&rules, &routes, &media, t, epoch)
            .batches
            .is_empty());
        let next = scan.scan(&rules, &routes, &media, t + STABLE, epoch);
        assert!(next.messages["phone"].contains("видеоконтейнер"));
        assert_eq!(next.batches.len(), 1);
        let batch = &next.batches[0];
        let job = &batch.jobs[0];
        assert_eq!(job.caption, "Тест на русском");
        assert_eq!(job.publication.as_ref().unwrap().platform, Platform::Reels);
        assert_eq!(job.publication.as_ref().unwrap().mode, Mode::Draft);
        assert_eq!(fs::read(&job.path).unwrap(), video);
        assert!(source.exists() && caption.exists());
        scan.acknowledge(&batch.candidate);
        assert!(scan
            .scan(&rules, &routes, &media, t + STABLE * 2, epoch)
            .batches
            .is_empty());
        let mut restarted = Scanner::default();
        restarted.scan(&rules, &routes, &media, t, epoch);
        let repeat = restarted.scan(&rules, &routes, &media, t + STABLE, epoch);
        assert_eq!(repeat.batches.len(), 1);
        let queue_path = base.join("jobs.json");
        crate::prefs::write_at(&queue_path, &batch.jobs).unwrap();
        let recovered: Vec<Job> = serde_json::from_slice(&fs::read(&queue_path).unwrap()).unwrap();
        assert!(already_imported(&recovered, &repeat.batches[0].jobs[0]));
        fs::remove_file(queue_path).unwrap();
        for path in [
            source,
            caption,
            folder.join("Не видео.mp4"),
            PathBuf::from(&job.path),
        ] {
            fs::remove_file(path).unwrap();
        }
        fs::remove_dir(folder).unwrap();
        fs::remove_dir(media).unwrap();
        // Windows can briefly retain directory entries after their last handles close.
        for _ in 0..10 {
            match fs::remove_dir(&base) {
                Ok(()) => return,
                Err(error) if error.kind() == io::ErrorKind::DirectoryNotEmpty => {
                    std::thread::sleep(Duration::from_millis(100));
                }
                Err(error) => panic!("Fixture cleanup: {error}"),
            }
        }
        fs::remove_dir(base).unwrap();
    }
}
