use crate::{bot, calendar, inbox, jobs, library, prefs, scenario};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

const MANIFEST: &str = "phonehub-backup.json";
const CHUNK: usize = 256 * 1024;

#[derive(Default, Serialize, Deserialize)]
pub struct Data {
    pub preferences: prefs::Preferences,
    pub jobs: Vec<jobs::Job>,
    pub calendar: Vec<calendar::Rule>,
    pub links: Vec<library::Link>,
    pub telegram: bot::Settings,
    #[serde(default)]
    telegram_bots: BTreeMap<String, bot::Settings>,
    #[serde(default)]
    inboxes: BTreeMap<String, inbox::State>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    content: Vec<crate::content::Analyzed>,
}

#[derive(Serialize, Deserialize)]
struct Manifest {
    version: u16,
    created: u64,
    data: Data,
    assets: BTreeMap<String, u64>,
    missing: Vec<String>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Profile {
    pub id: String,
    pub label: String,
}

impl Data {
    pub fn from_hub(hub: &crate::Hub) -> Self {
        Self {
            preferences: hub.preferences.clone(),
            jobs: hub.jobs.clone(),
            calendar: hub.rules.clone(),
            links: hub.library.clone(),
            telegram: hub.inbox_config.clone(),
            telegram_bots: hub
                .bot_book
                .as_ref()
                .map(crate::bot_fleet::Book::backup)
                .unwrap_or_default(),
            ..Self::default()
        }
    }
}

pub enum Output {
    Created(ResultInfo),
    Restored(Profile, ResultInfo),
}

pub struct ResultInfo {
    pub folder: PathBuf,
    pub files: usize,
    pub missing: usize,
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

fn suffix() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos()
}

fn redirected(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_type().is_symlink() || (metadata.file_attributes() & 0x400) != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

fn plain_dir(path: &Path) -> io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_dir() || redirected(&metadata) {
        return Err(invalid("Ожидался обычный каталог"));
    }
    Ok(())
}

fn open_regular(path: &Path) -> io::Result<File> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_file() || redirected(&metadata) {
        return Err(invalid("Ожидался обычный файл"));
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(1);
    }
    options.open(path)
}

struct Stage {
    parent: PathBuf,
    path: PathBuf,
    committed: bool,
}

impl Stage {
    fn new(parent: &Path) -> io::Result<Self> {
        plain_dir(parent)?;
        let parent = parent.canonicalize()?;
        let path = parent.join(format!(".phonehub-partial-{}", suffix()));
        fs::create_dir(&path)?;
        Ok(Self {
            parent,
            path,
            committed: false,
        })
    }

    fn publish(mut self, name: &str) -> io::Result<PathBuf> {
        let path = self.parent.join(name);
        if path.try_exists()? {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "Каталог уже существует",
            ));
        }
        fs::rename(&self.path, &path)?;
        self.committed = true;
        Ok(path)
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        if !self.committed
            && self.path.parent() == Some(self.parent.as_path())
            && plain_dir(&self.path).is_ok()
            && self.path.canonicalize().ok().as_deref() == Some(self.path.as_path())
        {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

fn copy_checked(mut input: File, path: &Path) -> io::Result<(String, u64)> {
    let before = input.metadata()?;
    let mut output = OpenOptions::new().create_new(true).write(true).open(path)?;
    let mut bytes = 0u64;
    let mut digest = Sha256::new();
    let mut buffer = vec![0; CHUNK];
    loop {
        let count = input.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        bytes += count as u64;
        digest.update(&buffer[..count]);
        output.write_all(&buffer[..count])?;
    }
    if before.len() != bytes || before.modified()? != input.metadata()?.modified()? {
        return Err(io::Error::other("Файл изменился во время копирования"));
    }
    output.sync_all()?;
    Ok((format!("{:x}", digest.finalize()), bytes))
}

fn safe_name(name: &str) -> bool {
    if name.is_empty()
        || name.len() > 240
        || name.ends_with(['.', ' '])
        || name.chars().any(|c| {
            c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
        })
    {
        return false;
    }
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_uppercase();
    !matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) && !["COM", "LPT"].into_iter().any(|prefix| {
        stem.strip_prefix(prefix).is_some_and(|tail| {
            tail.chars().count() == 1
                && tail
                    .chars()
                    .any(|c| matches!(c, '0'..='9' | '¹' | '²' | '³'))
        })
    })
}

fn asset_parts(key: &str) -> io::Result<(&str, &str)> {
    let mut parts = key.split('/');
    match (parts.next(), parts.next(), parts.next(), parts.next()) {
        (Some("assets"), Some(hash), Some(name), None)
            if hash.len() == 64
                && hash
                    .bytes()
                    .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
                && safe_name(name) =>
        {
            Ok((hash, name))
        }
        _ => Err(invalid("Некорректный путь файла в копии")),
    }
}

fn asset_path(root: &Path, key: &str) -> io::Result<PathBuf> {
    let (hash, name) = asset_parts(key)?;
    Ok(root.join("assets").join(hash).join(name))
}

struct Writer<'a> {
    root: &'a Path,
    used: BTreeMap<PathBuf, Option<String>>,
    assets: BTreeMap<String, u64>,
    missing: Vec<String>,
}

impl Writer<'_> {
    fn add(&mut self, path: &Path) -> io::Result<Option<String>> {
        if let Some(key) = self.used.get(path) {
            return Ok(key.clone());
        }
        let source = match open_regular(path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                self.missing.push(
                    path.file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned(),
                );
                self.used.insert(path.to_path_buf(), None);
                return Ok(None);
            }
            Err(error) => {
                return Err(io::Error::new(
                    error.kind(),
                    format!("{} • {error}", path.display()),
                ))
            }
        };
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .filter(|name| safe_name(name))
            .unwrap_or("file.bin");
        let temp = self.root.join(format!("copy-{}.partial", suffix()));
        let (hash, size) = copy_checked(source, &temp)?;
        let mut key = format!("assets/{hash}/{name}");
        let target = asset_path(self.root, &key)?;
        if target.try_exists()? {
            if let Some(recorded) = self
                .assets
                .keys()
                .find(|recorded| recorded.to_lowercase() == key.to_lowercase())
            {
                key.clone_from(recorded);
            } else {
                return Err(invalid("Неоднозначное имя файла в копии"));
            }
            fs::remove_file(temp)?;
        } else {
            fs::create_dir_all(target.parent().unwrap())?;
            fs::rename(temp, target)?;
        }
        self.assets.insert(key.clone(), size);
        self.used.insert(path.to_path_buf(), Some(key.clone()));
        Ok(Some(key))
    }

    fn add_job(&mut self, job: &mut jobs::Job) -> io::Result<()> {
        if !job.path.is_empty() {
            let key = self.add(Path::new(&job.path))?;
            if let Some(key) = key {
                if let Some(plan) = &job.publication {
                    let (hash, _) = asset_parts(&key)?;
                    if (hash != plan.fingerprint || self.assets[&key] != plan.size)
                        && matches!(job.status, jobs::Status::Waiting | jobs::Status::Running)
                    {
                        job.status = jobs::Status::Uncertain;
                        job.result = Some(crate::posting::ResultInfo {
                            at: jobs::now(),
                            text: "Содержимое файла изменилось после постановки в очередь".into(),
                        });
                    }
                }
                job.path = key;
            } else {
                job.path.clear();
                if matches!(job.status, jobs::Status::Waiting | jobs::Status::Running) {
                    job.status = jobs::Status::Uncertain;
                    job.result = Some(crate::posting::ResultInfo {
                        at: jobs::now(),
                        text: "Исходный файл отсутствовал при создании копии".into(),
                    });
                }
            }
        }
        if let Some(plan) = &mut job.publication {
            if let Some(cover) = &mut plan.cover {
                let key = self.add(Path::new(&cover.path))?;
                let intact = if let Some(key) = key {
                    let (hash, _) = asset_parts(&key)?;
                    let same = hash == cover.fingerprint && self.assets[&key] == cover.size;
                    cover.path = key;
                    same
                } else {
                    plan.cover = None;
                    false
                };
                if !intact && matches!(job.status, jobs::Status::Waiting | jobs::Status::Running) {
                    job.status = jobs::Status::Uncertain;
                    job.result = Some(crate::posting::ResultInfo {
                        at: jobs::now(),
                        text: "Обложка отсутствовала или изменилась при создании копии".into(),
                    });
                }
            }
        }
        if let Some(snapshot) = &mut job.snapshot {
            if !snapshot.evidence.as_os_str().is_empty() {
                snapshot.evidence = self
                    .add(&snapshot.evidence)?
                    .map_or_else(PathBuf::new, PathBuf::from);
            }
        }
        Ok(())
    }
}

fn valid_inbox(name: &str) -> bool {
    name.strip_prefix("telegram-")
        .and_then(|val| val.strip_suffix(".json"))
        .and_then(|val| val.split_once('-'))
        .is_some_and(|(bot, chat)| {
            bot.parse::<u64>()
                .is_ok_and(|value| bot == value.to_string())
                && chat
                    .parse::<i64>()
                    .is_ok_and(|value| chat == value.to_string())
        })
}

fn load_inboxes(root: &Path) -> io::Result<BTreeMap<String, inbox::State>> {
    let mut output = BTreeMap::new();
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if valid_inbox(&name) {
            output.insert(name, serde_json::from_reader(open_regular(&entry.path())?)?);
        }
    }
    Ok(output)
}

pub fn create(parent: &Path, profile: &Path, mut data: Data) -> io::Result<ResultInfo> {
    if !parent.is_absolute() {
        return Err(invalid("Укажите полный путь к каталогу для копии"));
    }
    data.inboxes = load_inboxes(profile)?;
    data.content = crate::content::export(profile)?;
    let stage = Stage::new(parent)?;
    let mut writer = Writer {
        root: &stage.path,
        used: BTreeMap::new(),
        assets: BTreeMap::new(),
        missing: Vec::new(),
    };
    for job in &mut data.jobs {
        writer.add_job(job)?;
    }
    for rule in &mut data.calendar {
        writer.add_job(&mut rule.template)?;
        if rule.template.status != jobs::Status::Waiting {
            rule.enabled = false;
        }
    }
    let mut routes = BTreeMap::new();
    for (platform, reference) in &data.preferences.routes {
        if reference.starts_with('@') {
            routes.insert(*platform, reference.clone());
        } else if let Some(key) = writer.add(Path::new(reference))? {
            routes.insert(*platform, key);
        }
    }
    data.preferences.routes = routes;
    for state in data.inboxes.values_mut() {
        state.discard_album_sessions();
        for item in state
            .items
            .iter_mut()
            .chain(state.posts.values_mut().map(|draft| &mut draft.item))
        {
            if let Some(path) = &item.path {
                item.path = writer.add(path)?.map(PathBuf::from);
            }
            if let Some(cover) = &mut item.cover {
                if let Some(key) = writer.add(Path::new(&cover.path))? {
                    let (hash, _) = asset_parts(&key)?;
                    if hash == cover.fingerprint && writer.assets[&key] == cover.size {
                        cover.path = key;
                    } else {
                        item.cover = None;
                    }
                } else {
                    item.cover = None;
                }
            }
        }
    }
    let manifest = Manifest {
        version: 1,
        created: jobs::now(),
        data,
        assets: writer.assets,
        missing: writer.missing,
    };
    prefs::write_at(&stage.path.join(MANIFEST), &manifest)?;
    let folder = stage.publish(&format!("PhoneHub-backup-{}", suffix()))?;
    Ok(ResultInfo {
        folder,
        files: manifest.assets.len(),
        missing: manifest.missing.len(),
    })
}

fn mapped(root: &Path, contents: &BTreeMap<String, u64>, key: &str) -> io::Result<PathBuf> {
    if !contents.contains_key(key) {
        return Err(invalid(
            "Файл, на который ссылается копия, отсутствует в списке",
        ));
    }
    asset_path(root, key)
}

fn map_job(root: &Path, contents: &BTreeMap<String, u64>, job: &mut jobs::Job) -> io::Result<()> {
    if !job.path.is_empty() {
        job.path = mapped(root, contents, &job.path)?
            .to_string_lossy()
            .into_owned();
    }
    if let Some(cover) = job
        .publication
        .as_mut()
        .and_then(|plan| plan.cover.as_mut())
    {
        cover.path = mapped(root, contents, &cover.path)?
            .to_string_lossy()
            .into_owned();
    }
    if let Some(snapshot) = &mut job.snapshot {
        if !snapshot.evidence.as_os_str().is_empty() {
            let key = snapshot
                .evidence
                .to_str()
                .ok_or_else(|| invalid("Некорректное имя снимка"))?;
            snapshot.evidence = mapped(root, contents, key)?;
        }
    }
    if let Some(script) = &job.scenario {
        script.validate().map_err(invalid)?;
    }
    if job.status == jobs::Status::Running {
        job.status = jobs::Status::Uncertain;
    }
    Ok(())
}

pub fn restore(parent: &Path, base: &Path) -> io::Result<(Profile, ResultInfo)> {
    if !parent.is_absolute() {
        return Err(invalid("Укажите полный путь к папке копии"));
    }
    plain_dir(parent)?;
    let input = open_regular(&parent.join(MANIFEST))?;
    if input.metadata()?.len() > 64 * 1024 * 1024 {
        return Err(invalid("Файл описания копии занимает больше 64 МБ"));
    }
    let mut manifest: Manifest = serde_json::from_reader(io::BufReader::new(input))?;
    if manifest.version != 1 {
        return Err(invalid("Эта версия резервной копии не поддерживается"));
    }
    let profiles = base.join("profiles");
    fs::create_dir_all(&profiles)?;
    let stage = Stage::new(&profiles)?;
    let id = format!("restored-{}", suffix());
    let future = stage.parent.join(&id);
    let source_assets = parent.join("assets");
    if !manifest.assets.is_empty() {
        plain_dir(&source_assets)?;
    }
    for (key, size) in &manifest.assets {
        let (expected, _) = asset_parts(key)?;
        plain_dir(&source_assets.join(expected))?;
        let input = open_regular(&asset_path(parent, key)?)?;
        let output = asset_path(&stage.path, key)?;
        fs::create_dir_all(output.parent().unwrap())?;
        let (hash, bytes) = copy_checked(input, &output)?;
        if hash != expected || bytes != *size {
            return Err(invalid(format!("Проверка содержимого не пройдена • {key}")));
        }
    }
    let data = &mut manifest.data;
    let contents = &manifest.assets;
    for job in &mut data.jobs {
        map_job(&future, contents, job)?;
    }
    for rule in &mut data.calendar {
        map_job(&future, contents, &mut rule.template)?;
        rule.enabled = false;
    }
    for reference in data.preferences.routes.values_mut() {
        if reference.starts_with('@') {
            scenario::load_ref(reference).map_err(|error| invalid(error.to_string()))?;
        } else {
            let staged = mapped(&stage.path, contents, reference)?;
            serde_json::from_reader::<_, scenario::Scenario>(open_regular(&staged)?)?
                .validate()
                .map_err(invalid)?;
            *reference = mapped(&future, contents, reference)?
                .to_string_lossy()
                .into_owned();
        }
    }
    for rule in data.preferences.watch.values_mut() {
        rule.enabled = false;
    }
    if !bot::endpoint(&data.telegram.endpoint)
        .is_ok_and(|(endpoint, local)| local || endpoint == bot::CLOUD)
    {
        data.telegram.endpoint = bot::CLOUD.into();
        data.telegram.media_root.clear();
    }
    data.preferences.queue_paused = true;
    crate::bot_fleet::disable_external_actions(&mut data.telegram);
    for settings in data.telegram_bots.values_mut() {
        if !bot::endpoint(&settings.endpoint)
            .is_ok_and(|(endpoint, local)| local || endpoint == bot::CLOUD)
        {
            settings.endpoint = bot::CLOUD.into();
            settings.media_root.clear();
        }
    }
    data.preferences.reconnect = false;
    for (name, state) in &mut data.inboxes {
        state.discard_album_sessions();
        if !valid_inbox(name) {
            return Err(invalid("Некорректное имя состояния Telegram"));
        }
        for item in state
            .items
            .iter_mut()
            .chain(state.posts.values_mut().map(|draft| &mut draft.item))
        {
            if let Some(path) = &item.path {
                let key = path
                    .to_str()
                    .ok_or_else(|| invalid("Некорректное имя файла Telegram"))?;
                item.path = Some(mapped(&future, contents, key)?);
            }
            if let Some(cover) = &mut item.cover {
                cover.path = mapped(&future, contents, &cover.path)?
                    .to_string_lossy()
                    .into_owned();
            }
        }
        for draft in state.posts.values_mut() {
            draft.at = None;
        }
        prefs::write_at(&stage.path.join(name), state)?;
    }
    let profile = Profile {
        id,
        label: format!("Копия от {}", jobs::display_time(manifest.created)),
    };
    prefs::write_at(&stage.path.join("preferences.json"), &data.preferences)?;
    prefs::write_at(&stage.path.join("jobs.json"), &data.jobs)?;
    crate::content::restore(&stage.path, &data.content)?;
    prefs::write_at(&stage.path.join("calendar.json"), &data.calendar)?;
    prefs::write_at(&stage.path.join("links.json"), &data.links)?;
    prefs::write_at(&stage.path.join("telegram-settings.json"), &data.telegram)?;
    let telegram = crate::bot_fleet::Book::restored(std::mem::take(&mut data.telegram_bots));
    prefs::write_at(&stage.path.join(crate::bot_fleet::FILE), &telegram)?;
    prefs::write_at(&stage.path.join("profile.json"), &profile)?;
    let folder = stage.publish(&profile.id)?;
    Ok((
        profile,
        ResultInfo {
            folder,
            files: contents.len(),
            missing: manifest.missing.len(),
        },
    ))
}

pub fn profiles(base: &Path) -> io::Result<Vec<Profile>> {
    let mut listed = vec![Profile {
        id: prefs::DEFAULT_PROFILE.into(),
        label: "Основной профиль".into(),
    }];
    let folder = base.join("profiles");
    match plain_dir(&folder) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(listed),
        Err(error) => return Err(error),
    }
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let Ok(id) = entry.file_name().into_string() else {
            continue;
        };
        if !prefs::is_restored_profile(&id) || prefs::profile_path(base, &id).is_err() {
            continue;
        }
        if let Ok(file) = open_regular(&entry.path().join("profile.json")) {
            if let Ok(profile) = serde_json::from_reader::<_, Profile>(file) {
                if profile.id == id {
                    listed.push(profile);
                }
            }
        }
    }
    listed[1..].sort_unstable_by(|a, b| b.id.cmp(&a.id));
    Ok(listed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        jobs::{Job, Status},
        posting,
    };

    fn task(path: &Path) -> Job {
        Job {
            phone: "offline".into(),
            model: "fixture".into(),
            path: path.to_string_lossy().into_owned(),
            at: jobs::now(),
            status: Status::Waiting,
            scenario: None,
            caption: String::new(),
            repeat_minutes: 0,
            rule_id: None,
            feed: None,
            feed_report: None,
            publication: None,
            result: None,
            analytics: None,
            snapshot: None,
        }
    }

    #[test]
    fn restores_verified_files_into_separate_paused_profile() {
        let root = Stage::new(&std::env::temp_dir()).unwrap();
        let base = root.path.join("active");
        let backups = root.path.join("exports");
        fs::create_dir(&base).unwrap();
        fs::create_dir(&backups).unwrap();
        let media = root.path.join("Ролик.mp4");
        let route = root.path.join("Рецепт.json");
        let contents = vec![0x4a_u8; CHUNK + 81];
        fs::write(&media, &contents).unwrap();
        prefs::write_at(&route, &scenario::load_ref("@editor-tiktok").unwrap()).unwrap();
        fs::write(base.join("jobs.json"), b"original").unwrap();
        prefs::write_at(&base.join("telegram-42--90.json"), &serde_json::json!({
            "offset": 230,
            "items": [{"id":229,"date": 1700000000,"title":"video","caption":"caption","path":media,"link":null}]
        })).unwrap();
        let missing = root.path.join("Нет.mp4");
        let mut running = task(&media);
        running.status = Status::Running;
        let mut settings = prefs::Preferences::default();
        settings.reconnect = true;
        settings.watch.insert(
            "offline".into(),
            prefs::WatchRule {
                enabled: true,
                ..Default::default()
            },
        );
        settings.routes.insert(
            posting::Platform::TikTok,
            route.to_string_lossy().into_owned(),
        );
        let data = Data {
            jobs: vec![task(&media), task(&missing), running],
            calendar: vec![calendar::Rule {
                id: 2,
                name: "fixture".into(),
                days: [true; 7],
                time: "15:00".into(),
                enabled: true,
                created: jobs::now(),
                template: task(&media),
            }],
            links: vec![library::Link {
                address: "https://example.test/clip".into(),
                network: "example".into(),
                note: String::new(),
                source: "fixture".into(),
                first_seen: jobs::now(),
                rating: 1,
            }],
            preferences: settings,
            ..Default::default()
        };
        let report = create(&backups, &base, data).unwrap();
        assert_eq!((report.files, report.missing), (2, 1));
        assert_eq!(fs::read(base.join("jobs.json")).unwrap(), b"original");
        let (profile, outcome) = restore(&report.folder, &base).unwrap();
        assert_eq!(prefs::next_profile(&base).unwrap(), prefs::DEFAULT_PROFILE);
        let work = prefs::profile_path(&base, &profile.id).unwrap();
        assert_eq!(
            work.canonicalize().unwrap(),
            outcome.folder.canonicalize().unwrap()
        );
        let restored: Vec<Job> =
            serde_json::from_slice(&fs::read(work.join("jobs.json")).unwrap()).unwrap();
        assert_eq!(fs::read(&restored[0].path).unwrap(), contents);
        assert!(Path::new(&restored[0].path).ends_with("Ролик.mp4"));
        assert!(restored[1].status == Status::Uncertain && restored[1].path.is_empty());
        assert!(restored[2].status == Status::Uncertain);
        let rules: Vec<calendar::Rule> =
            serde_json::from_slice(&fs::read(work.join("calendar.json")).unwrap()).unwrap();
        assert!(!rules[0].enabled);
        assert_eq!(rules[0].template.path, restored[0].path);
        let links: Vec<library::Link> =
            serde_json::from_slice(&fs::read(work.join("links.json")).unwrap()).unwrap();
        assert_eq!(links[0].rating, 1);
        let preferences: prefs::Preferences =
            serde_json::from_slice(&fs::read(work.join("preferences.json")).unwrap()).unwrap();
        assert!(
            preferences.queue_paused
                && !preferences.reconnect
                && !preferences.watch["offline"].enabled
        );
        assert!(Path::new(&preferences.routes[&posting::Platform::TikTok]).is_file());
        let inbox: serde_json::Value =
            serde_json::from_slice(&fs::read(work.join("telegram-42--90.json")).unwrap()).unwrap();
        assert_eq!(inbox["offset"], 230);
        assert_eq!(inbox["items"][0]["path"], restored[0].path);
        prefs::choose_profile(&base, &profile.id).unwrap();
        assert_eq!(prefs::next_profile(&base).unwrap(), profile.id);
        prefs::choose_profile(&base, prefs::DEFAULT_PROFILE).unwrap();
        assert_eq!(fs::read(base.join("jobs.json")).unwrap(), b"original");
        let manifest: Manifest =
            serde_json::from_slice(&fs::read(report.folder.join(MANIFEST)).unwrap()).unwrap();
        let suspect = manifest
            .assets
            .keys()
            .find(|key| key.ends_with("Ролик.mp4"))
            .unwrap();
        fs::write(asset_path(&report.folder, suspect).unwrap(), b"tampered").unwrap();
        let err = restore(&report.folder, &base).err().unwrap();
        assert!(err.to_string().contains("Проверка содержимого"));
        assert_eq!(fs::read_dir(base.join("profiles")).unwrap().count(), 1);
        assert_eq!(profiles(&base).unwrap().len(), 2);
    }

    #[test]
    fn restricts_manifest_paths_to_backed_up_assets() {
        let hash = "a".repeat(64);
        assert!(asset_parts(&format!("assets/{hash}/ролик.mov")).is_ok());
        for path in [
            "../jobs.json",
            r"C:\secret",
            "assets/../../jobs.json",
            "assets/.../x",
        ] {
            assert!(asset_parts(path).is_err());
        }
        for name in ["..", "CON.txt", "a.txt:stream", "a.txt ", r"a\b.txt"] {
            assert!(asset_parts(&format!("assets/{hash}/{name}")).is_err());
        }
        assert!(!valid_inbox("telegram-45-7.json/../../preferences.json"));
    }

    #[test]
    fn backup_does_not_include_vision_key() {
        let root = Stage::new(&std::env::temp_dir()).unwrap();
        let base = root.path.join("active");
        let backups = root.path.join("exports");
        fs::create_dir(&base).unwrap();
        fs::create_dir(&backups).unwrap();
        let mut settings = crate::api::Settings::default();
        settings.analysis = true;
        settings.set_key("sk-backup-secret-98765").unwrap();
        settings
            .save_to(&base.join(crate::api::SETTINGS_FILE))
            .unwrap();
        let report = create(&backups, &base, Data::default()).unwrap();
        let manifest = fs::read_to_string(report.folder.join(MANIFEST)).unwrap();
        assert!(!manifest.contains("sk-backup-secret-98765"));
        assert!(!manifest.contains(crate::api::SETTINGS_FILE));
        assert!(!report.folder.join(crate::api::SETTINGS_FILE).exists());
        let (profile, _) = restore(&report.folder, &base).unwrap();
        let work = prefs::profile_path(&base, &profile.id).unwrap();
        assert!(!work.join(crate::api::SETTINGS_FILE).exists());
        assert!(!fs::read_to_string(work.join("preferences.json"))
            .unwrap()
            .contains("sk-backup-secret-98765"));
    }
}
