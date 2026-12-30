use crate::{
    jobs::{Job, Status},
    scenario::{FindAction, Scenario, Selector, Step},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::{self, Read};
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Platform {
    TikTok,
    Reels,
    Shorts,
    Facebook,
    Threads,
}

pub const PLATFORMS: [Platform; 5] = [
    Platform::TikTok,
    Platform::Reels,
    Platform::Shorts,
    Platform::Facebook,
    Platform::Threads,
];

impl Platform {
    pub fn supports_cover(self) -> bool {
        crate::cover::supported(self.detail().1) || self == Self::Shorts
    }

    pub fn from_package(package: &str) -> Option<Self> {
        PLATFORMS
            .into_iter()
            .find(|platform| platform.detail().1 == package)
    }

    pub fn default_route(self) -> &'static str {
        if self == Self::TikTok {
            self.phoneagent()
        } else {
            self.editor()
        }
    }

    pub fn phoneagent(self) -> &'static str {
        match self {
            Self::TikTok => "@phoneagent-tiktok",
            Self::Reels => "@phoneagent-reels",
            Self::Shorts => "@phoneagent-shorts",
            Self::Facebook => "@phoneagent-facebook",
            Self::Threads => "@phoneagent-threads",
        }
    }

    pub fn editor(self) -> &'static str {
        match self {
            Self::TikTok => "@editor-tiktok",
            Self::Reels => "@editor-reels",
            Self::Shorts => "@editor-shorts",
            Self::Facebook => "@editor-facebook",
            Self::Threads => "@editor-threads",
        }
    }
    pub fn detail(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::TikTok => ("TikTok", "com.zhiliaoapp.musically", "@tiktok"),
            Self::Reels => ("Instagram Reels", "com.instagram.android", "@reels"),
            Self::Shorts => ("YouTube Shorts", "com.google.android.youtube", "@shorts"),
            Self::Facebook => ("Facebook", "com.facebook.katana", "@facebook"),
            Self::Threads => ("Threads", "com.instagram.barcelona", "@threads"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Draft,
    Publish,
    Check,
}

pub const CHECK_CLIP: &[u8] = include_bytes!("../assets/route-check.mp4");
pub const CHECK_NAME: &str = "PhoneHub route check 724.mp4";
pub const CHECK_SECONDS: f64 = 7.24;

pub fn is_check(job: &Job) -> bool {
    job.publication
        .as_ref()
        .is_some_and(|plan| plan.mode == Mode::Check)
}

pub fn check_plan(platform: Platform) -> Plan {
    Plan {
        platform,
        mode: Mode::Check,
        fingerprint: format!("{:x}", Sha256::digest(CHECK_CLIP)),
        size: CHECK_CLIP.len() as u64,
        manual_start: false,
        telegram: None,
        telegram_request: None,
        cover: None,
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Plan {
    pub platform: Platform,
    pub mode: Mode,
    pub fingerprint: String,
    pub size: u64,
    #[serde(default)]
    pub manual_start: bool,
    #[serde(default)]
    pub telegram: Option<TelegramArchive>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub telegram_request: Option<TelegramRequest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover: Option<crate::cover::Asset>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TelegramRequest {
    pub bot: String,
    pub chat: i64,
    pub update: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct TelegramSource {
    pub bot: String,
    pub chat: i64,
    pub message: i64,
    pub topic: i64,
    pub posted: u64,
    pub fingerprint: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TelegramArchive {
    pub source: TelegramSource,
    pub destination: i64,
    pub platforms: std::collections::BTreeSet<Platform>,
    pub remove_source: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ResultInfo {
    pub at: u64,
    pub text: String,
}

pub fn validate_cover_route(
    route: &Scenario,
    platform: Platform,
    mode: Mode,
    caption: &str,
) -> Result<(), String> {
    if platform != Platform::Shorts {
        return route
            .has_cover()
            .then_some(())
            .ok_or_else(|| "В назначенном маршруте нет шага обложки".into());
    }
    if mode != Mode::Publish {
        return Err("Значок Shorts настраивается после подтверждённой загрузки".into());
    }
    if crate::scenario::field_text(caption, crate::scenario::MediaField::Title).is_empty() {
        return Err("Для обложки Shorts укажите название ролика в первой строке описания".into());
    }
    if !route.steps.iter().any(|step| {
        matches!(
            step,
            Step::FillField {
                field: crate::scenario::MediaField::Title,
                ..
            }
        )
    }) {
        return Err("Для значка Shorts маршрут должен заполнять поле названия".into());
    }
    Ok(())
}

pub fn validate_route(route: &Scenario, platform: Platform, mode: Mode) -> Result<(), String> {
    route.validate()?;
    if route.needs_review() {
        return Err("Уберите шаги review из маршрута".into());
    }
    let package = platform.detail().1;
    let mut shared = false;
    let mut publish = 0;
    let mut covers = 0;
    for step in &route.steps {
        let same = match step {
            Step::Open { package: target }
            | Step::WaitForApp {
                package: target, ..
            }
            | Step::CaptionIn { package: target }
            | Step::TextIn {
                package: target, ..
            } => target == package,
            Step::Share { package: target } => {
                let same = target.as_deref() == Some(package);
                shared |= same;
                same
            }
            Step::SelectMedia {
                package: target, ..
            } => {
                let same = target == package;
                shared |= same;
                same
            }
            Step::AdvanceEditor { ready, next, .. } => {
                ready.iter().chain(next).all(|s| s.package == package)
            }
            Step::FillField { selectors, .. } => selectors.iter().all(|s| s.package == package),
            Step::Cover { flow } => {
                if !shared || publish > 0 || !crate::cover::supported(package) {
                    return Err("Добавьте обложку после выбора видео и до публикации".into());
                }
                covers += 1;
                flow.groups()
                    .into_iter()
                    .flatten()
                    .all(|selector| selector.package == package)
            }
            Step::SetAudience {
                open,
                made_for_kids,
                general,
                choice,
                ..
            } => {
                if mode == Mode::Publish && choice.is_none() {
                    return Err("Укажите возрастную аудиторию YouTube".into());
                }
                open.iter()
                    .chain(made_for_kids)
                    .chain(general)
                    .all(|s| s.package == package)
            }
            Step::PublishAny {
                targets,
                confirmations,
                confirm_gate,
                confirm_targets,
                ..
            } => {
                if !shared {
                    return Err("Перед публикацией нужен шаг передачи или выбора видео".into());
                }
                publish += 1;
                targets
                    .iter()
                    .chain(confirmations)
                    .chain(confirm_gate)
                    .chain(confirm_targets)
                    .all(|s| s.package == package)
            }
            Step::Click { selector } | Step::WaitFor { selector, .. } => {
                selector.package == package
            }
            Step::FindAny {
                selectors,
                skip_if,
                only_if,
                ..
            } => selectors
                .iter()
                .chain(skip_if)
                .chain(only_if)
                .all(|selector| selector.package == package),
            Step::Publish {
                target,
                confirmation,
                ..
            } => {
                if !shared {
                    return Err("Перед публикацией нужен шаг передачи видео".into());
                }
                publish += 1;
                target.package == package && confirmation.package == package
            }
            Step::Caption | Step::Text { .. } => false,
            _ => true,
        };
        if !same {
            return Err("Маршрут содержит действие для другого пакета или ввод без пакета".into());
        }
    }
    if !shared {
        return Err("Маршрут должен передать или выбрать ролик в целевой площадке".into());
    }
    if covers > 1 || (covers == 1 && publish != 1) {
        return Err("Для обложки нужен один шаг обложки и завершающая проверка публикации".into());
    }
    if publish > 1
        || ((publish > 0 || mode != Mode::Draft)
            && !matches!(
                route.steps.last(),
                Some(Step::Publish { .. } | Step::PublishAny { .. })
            ))
    {
        return Err("Для публикации нужен один завершающий шаг с подтверждением результата".into());
    }
    if mode == Mode::Check {
        validate_check_actions(route, platform)?;
    }
    Ok(())
}

fn click_targets(step: &Step) -> Vec<&Selector> {
    match step {
        Step::Click { selector } => vec![selector],
        Step::FindAny {
            selectors,
            action: FindAction::Click | FindAction::ClickIfPresent,
            ..
        } => selectors.iter().collect(),
        Step::AdvanceEditor { next, .. } => next.iter().collect(),
        Step::SetAudience {
            open,
            made_for_kids,
            general,
            dialog,
            ..
        } => open
            .iter()
            .chain(made_for_kids)
            .chain(general)
            .chain(dialog.iter().flat_map(|dialog| &dialog.close))
            .collect(),
        _ => Vec::new(),
    }
}

fn validate_check_actions(route: &Scenario, platform: Platform) -> Result<(), String> {
    let official = [platform.phoneagent(), platform.editor()]
        .map(crate::scenario::load_ref)
        .into_iter()
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    let safe_clicks = official
        .iter()
        .flat_map(|preset| &preset.steps)
        .flat_map(click_targets)
        .collect::<Vec<_>>();
    if route.steps.iter().any(|step| {
        matches!(step, Step::Tap { .. } | Step::Swipe { .. })
            || click_targets(step)
                .iter()
                .any(|target| !safe_clicks.contains(target))
    }) {
        return Err(
            "Для проверки по расписанию используйте селекторы нажатий из встроенного маршрута"
                .into(),
        );
    }
    Ok(())
}

pub fn load_check_route(
    routes: &std::collections::BTreeMap<Platform, String>,
    platform: Platform,
) -> Result<Scenario, String> {
    let reference = routes
        .get(&platform)
        .map_or(platform.default_route(), String::as_str);
    check_route(platform, reference)
}

fn check_route(platform: Platform, reference: &str) -> Result<Scenario, String> {
    let mut route = crate::scenario::load_ref(reference).map_err(|error| error.to_string())?;
    validate_route(&route, platform, Mode::Check)?;
    for step in &mut route.steps {
        if let Step::SetAudience { choice, .. } = step {
            // The included test clip is a general-purpose color pattern.
            *choice = Some(false);
        }
    }
    Ok(route)
}

/// A model can select a built-in check route, never a path or a list of commands.
pub(crate) fn pick_check_backup(
    platform: Platform,
    original: &Scenario,
    obstacle: &str,
    ask: impl FnOnce(&str, &str) -> Result<String, String>,
) -> Result<Option<(&'static str, Scenario)>, String> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Selection {
        route: Option<String>,
    }

    let original = serde_json::to_value(&original.steps).map_err(|error| error.to_string())?;
    let mut choices = Vec::new();
    for (reference, method) in [
        (platform.phoneagent(), "навигация по встроенному маршруту площадки"),
        (platform.editor(), "прямая передача точного тестового файла в редактор"),
    ] {
        let route = check_route(platform, reference)?;
        let route_value = serde_json::to_value(&route.steps).map_err(|error| error.to_string())?;
        if route_value != original {
            choices.push((reference, method, route));
        }
    }
    if choices.is_empty() {
        return Ok(None);
    }
    let question = serde_json::json!({
        "platform": platform.detail().0,
        "obstacle": obstacle,
        "allowed_routes": choices.iter().map(|(id, method, _)| {
            serde_json::json!({"id": id, "method": method})
        }).collect::<Vec<_>>(),
    });
    let message = ask(
        "Выбери один запасной маршрут для пробного прогона без публикации. Используй только id из allowed_routes. При неоднозначном файле в галерее предпочти прямую передачу. Верни строго JSON {\"route\":\"id\"} или {\"route\":null}, если подходящего маршрута нет. Не предлагай команды и не меняй идентификаторы.",
        &question.to_string(),
    )?;
    let selection: Selection = serde_json::from_str(message.trim())
        .map_err(|_| "Модель вернула неверный ответ для запасного маршрута".to_owned())?;
    let Some(route) = selection.route else {
        return Ok(None);
    };
    choices.into_iter().find(|(id, _, _)| *id == route)
        .map(|(id, _, recipe)| Some((id, recipe)))
        .ok_or_else(|| "Модель выбрала маршрут вне проверенного списка".into())
}

fn route_key(platform: Platform) -> &'static str {
    platform.phoneagent().trim_start_matches('@')
}

fn revision_name(reference: &str) -> String {
    Path::new(reference)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| reference.to_owned())
}

fn history_file(dir: &Path, platform: Platform) -> std::path::PathBuf {
    dir.join(format!("route-history-{}.json", route_key(platform)))
}

fn read_history(
    dir: &Path,
    platform: Platform,
) -> Result<Vec<Option<String>>, Box<dyn std::error::Error>> {
    match std::fs::read(history_file(dir, platform)) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error.into()),
    }
}

fn save_revision_at(
    dir: &Path,
    route: &Scenario,
    platform: Platform,
    prefs: &mut crate::prefs::Preferences,
) -> Result<String, Box<dyn std::error::Error>> {
    use std::io::Write;
    validate_route(route, platform, Mode::Draft)?;
    let json = serde_json::to_vec_pretty(route)?;
    if json.len() > 262_144 {
        return Err("Сценарий слишком большой".into());
    }
    let revision = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?;
    let key = route_key(platform);
    let path = dir.join(format!("route-{key}-{}.json", revision.as_nanos()));
    let name = revision_name(&path.to_string_lossy());
    let mut next = prefs.clone();
    next.routes
        .insert(platform, path.to_string_lossy().into_owned());
    let previous_history = read_history(dir, platform)?;
    let mut history = previous_history.clone();
    history.push(prefs.routes.get(&platform).cloned());
    let history_path = history_file(dir, platform);
    // Queue entries keep their own copies. Commit the new revision only after it is saved.
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)?;
    let saved = file.write_all(&json).and_then(|_| file.sync_all());
    drop(file);
    if let Err(error) = saved
        .and_then(|_| crate::prefs::write_at(&history_path, &history))
        .and_then(|_| crate::prefs::write_at(&dir.join("preferences.json"), &next))
    {
        let _ = std::fs::remove_file(&path);
        let _ = crate::prefs::write_at(&history_path, &previous_history);
        return Err(error.into());
    }
    *prefs = next;
    Ok(name)
}

/// Сохранить маршрут как новую ревизию и вернуть имя её файла.
pub fn save_route_revision(
    route: &Scenario,
    platform: Platform,
    prefs: &mut crate::prefs::Preferences,
) -> Result<String, Box<dyn std::error::Error>> {
    let target = crate::prefs::data_path("preferences.json")?;
    let dir = target
        .parent()
        .ok_or("Каталог настроек не найден")?
        .to_path_buf();
    save_revision_at(&dir, route, platform, prefs)
}

pub fn save_route(
    route: &Scenario,
    platform: Platform,
    prefs: &mut crate::prefs::Preferences,
) -> Result<(), Box<dyn std::error::Error>> {
    save_route_revision(route, platform, prefs).map(|_| ())
}

#[allow(dead_code)]
fn rollback_at(
    dir: &Path,
    platform: Platform,
    prefs: &mut crate::prefs::Preferences,
) -> Result<String, Box<dyn std::error::Error>> {
    let mut history = read_history(dir, platform)?;
    let previous = history
        .last()
        .cloned()
        .ok_or("Предыдущая ревизия маршрута не найдена")?;
    let reference = previous.clone();
    let target = previous.unwrap_or_else(|| platform.default_route().to_owned());
    let route = crate::scenario::load_ref(&target)
        .map_err(|error| format!("Ревизия маршрута не прочитана · {error}"))?;
    validate_route(&route, platform, Mode::Draft)?;
    let mut next = prefs.clone();
    match &reference {
        Some(reference) => {
            next.routes.insert(platform, reference.clone());
        }
        None => {
            next.routes.remove(&platform);
        }
    }
    history.pop();
    crate::prefs::write_at(&dir.join("preferences.json"), &next)?;
    crate::prefs::write_at(&history_file(dir, platform), &history)?;
    *prefs = next;
    Ok(revision_name(&target))
}

/// Откатить площадку к предыдущей ревизии маршрута и вернуть её имя.
/// Пока не подключено к интерфейсу: ui.rs вне области правки.
#[allow(dead_code)]
pub fn rollback_route(
    platform: Platform,
    prefs: &mut crate::prefs::Preferences,
) -> Result<String, Box<dyn std::error::Error>> {
    let target = crate::prefs::data_path("preferences.json")?;
    let dir = target
        .parent()
        .ok_or("Каталог настроек не найден")?
        .to_path_buf();
    rollback_at(&dir, platform, prefs)
}

pub fn fingerprint(path: &Path, mut stop: impl FnMut() -> bool) -> io::Result<(String, u64)> {
    let mut file = std::fs::File::open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("Нужен обычный файл"));
    }
    let mut hasher = Sha256::new();
    let mut count = 0u64;
    let mut buffer = vec![0; 128 * 1024];
    loop {
        if stop() {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "Остановлено"));
        }
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hasher.update(&buffer[..n]);
        count += u64::try_from(n).expect("buffer length");
    }
    if count == 0 {
        return Err(io::Error::other("Пустой видеофайл"));
    }
    Ok((format!("{:x}", hasher.finalize()), count))
}

pub fn awaits_start(job: &Job) -> bool {
    job.status == Status::Waiting
        && job
            .publication
            .as_ref()
            .is_some_and(|plan| plan.mode == Mode::Publish && plan.manual_start)
}

pub fn manual_key(job: &Job) -> Option<(&str, &str, u64, &str)> {
    let plan = job.publication.as_ref()?;
    awaits_start(job).then_some((&job.phone, &job.path, job.at, &plan.fingerprint))
}

pub fn manual_batch(queue: &[Job], first: usize) -> Vec<usize> {
    let Some(key) = queue.get(first).and_then(manual_key) else {
        return Vec::new();
    };
    queue
        .iter()
        .enumerate()
        .filter_map(|(i, job)| (manual_key(job) == Some(key)).then_some(i))
        .collect()
}

pub fn release_first(queue: &mut [Job], phone: &str, now: u64) -> usize {
    let Some(first) = queue
        .iter()
        .position(|job| job.phone == phone && awaits_start(job))
    else {
        return 0;
    };
    let batch = manual_batch(queue, first);
    for &i in &batch {
        let job = &mut queue[i];
        if let Some(plan) = &mut job.publication {
            plan.manual_start = false;
            job.at = now;
        }
    }
    batch.len()
}

pub fn duplicate(queue: &[Job], job: &Job, now: u64) -> bool {
    let Some(plan) = job.publication.as_ref() else {
        return false;
    };
    queue.iter().any(|existing| {
        let Some(prior) = existing.publication.as_ref() else {
            return false;
        };
        if existing.phone != job.phone
            || prior.platform != plan.platform
            || prior.mode != plan.mode
            || prior.fingerprint != plan.fingerprint
        {
            return false;
        }
        match existing.status {
            Status::Waiting | Status::Running | Status::Uncertain => true,
            Status::Done => {
                now.saturating_sub(existing.result.as_ref().map_or(existing.at, |r| r.at))
                    < 72 * 3600
            }
            Status::Failed | Status::Cancelled => false,
        }
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn check_backup_is_selected_only_from_distinct_validated_presets() {
        let platform = Platform::TikTok;
        let mut primary = check_route(platform, platform.phoneagent()).unwrap();
        primary.name = "Переименованный основной маршрут".into();
        let chosen = pick_check_backup(platform, &primary, "Неоднозначный файл", |_, question| {
            assert!(question.contains("@editor-tiktok"));
            assert!(!question.contains("@phoneagent-tiktok"));
            Ok(r#"{"route":"@editor-tiktok"}"#.into())
        }).unwrap().unwrap();
        assert_eq!(chosen.0, "@editor-tiktok");
        validate_route(&chosen.1, platform, Mode::Check).unwrap();

        for answer in [
            r#"{"route":"@editor-reels"}"#,
            r#"{"route":"@phoneagent-tiktok"}"#,
            r#"{"route":"@editor-tiktok","steps":[]}"#,
        ] {
            assert!(pick_check_backup(platform, &primary, "Сбой", |_, _| Ok(answer.into())).is_err());
        }
        assert!(pick_check_backup(platform, &primary, "Сбой", |_, _| Ok(r#"{"route":null}"#.into())).unwrap().is_none());
    }

    use super::*;

    #[test]
    fn publish_first_releases_only_the_selected_phones_first_video() {
        let job = |phone, path, platform, manual_start| {
            let mut plan = serde_json::json!({
                "platform": platform, "mode":"publish", "fingerprint":"same-content", "size":9
            });
            if manual_start {
                plan["manual_start"] = true.into();
            }
            serde_json::from_value::<Job>(serde_json::json!({
                "phone":phone, "model":"Test", "path":path, "at":42, "status":"Waiting",
                "publication":plan
            }))
            .unwrap()
        };
        let mut queue = [
            job("a", "scheduled.mp4", "tik_tok", false),
            job("a", "first.mp4", "tik_tok", true),
            job("a", "first.mp4", "reels", true),
            job("b", "first.mp4", "tik_tok", true),
            job("a", "second.mp4", "tik_tok", true),
        ];
        assert_eq!(manual_batch(&queue, 1), [1, 2]);
        assert!(!awaits_start(&queue[0]));
        assert_eq!(release_first(&mut queue, "a", 100), 2);
        assert_eq!(
            queue.map(|job| (job.at, awaits_start(&job))),
            [
                (42, false),
                (100, false),
                (100, false),
                (42, true),
                (42, true)
            ]
        );
    }

    #[test]
    fn plain_share_only_supports_a_draft() {
        let route = crate::scenario::load_ref("@tiktok").unwrap();
        assert!(validate_route(&route, Platform::TikTok, Mode::Draft).is_ok());
        assert!(validate_route(&route, Platform::TikTok, Mode::Publish).is_err());
        assert!(validate_route(&route, Platform::Reels, Mode::Draft).is_err());
    }

    #[test]
    fn phoneagent_routes_check_uploaded_filename_and_stop_before_publish() {
        let filename = "PhoneHub route fixture.mp4";
        for platform in PLATFORMS {
            let mut route = crate::scenario::load_ref(platform.phoneagent()).unwrap();
            let (_, package, _) = platform.detail();
            let mut excluded = Vec::new();
            for step in &mut route.steps {
                if let Step::SetAudience { choice, .. } = step {
                    *choice = Some(false);
                }
                if let Step::FindAny {
                    selectors,
                    action: crate::scenario::FindAction::RequireAbsent,
                    ..
                } = step
                {
                    excluded.extend(selectors.iter().map(|s| serde_json::to_value(s).unwrap()));
                }
            }
            validate_route(&route, platform, Mode::Draft).unwrap();
            validate_route(&route, platform, Mode::Publish).unwrap();
            let Some(Step::PublishAny { targets, .. }) = route.steps.last() else {
                panic!("Missing publication targets");
            };
            let targets = targets
                .iter()
                .map(|s| serde_json::to_value(s).unwrap())
                .collect::<Vec<_>>();
            let mut opened = false;
            let mut selected = false;
            let mut filled = false;
            let mut checked_final = false;
            let (_, reached_finish) = route
                .run_mode(
                    "Тест маршрута",
                    Some(filename),
                    false,
                    || false,
                    |_, _, _| {},
                    |cmd| {
                        if matches!(cmd, "wake" | "hide_keyboard") {
                            return Ok("OK".into());
                        }
                        if cmd == "state" {
                            assert!(opened);
                            return Ok(serde_json::json!({
                                "screen": true, "locked": false, "package": package
                            })
                            .to_string());
                        }
                        let (op, payload) = cmd.split_once(' ').unwrap();
                        if op == "open" {
                            assert_eq!(payload, package);
                            opened = true;
                            return Ok("OK".into());
                        }
                        assert!(opened);
                        let selector: serde_json::Value = serde_json::from_str(payload)?;
                        if targets.contains(&selector) {
                            assert_eq!(op, "exists");
                            assert!(filled);
                            checked_final = true;
                        }
                        match op {
                            "exists" => {
                                let present =
                                    selector["text"] != filename && !excluded.contains(&selector);
                                Ok(if present { "yes" } else { "no" }.into())
                            }
                            "click" => {
                                selected |= selector["description"] == filename;
                                Ok("OK".into())
                            }
                            "fill_field" => {
                                assert!(selected);
                                filled = true;
                                Ok("OK".into())
                            }
                            _ => panic!("Unexpected command {op}"),
                        }
                    },
                )
                .unwrap_or_else(|error| panic!("{platform:?}: {error}"));
            assert!(reached_finish && checked_final);
        }
    }

    #[test]
    fn built_in_editors_complete_dry_passes_and_checked_publication() {
        use crate::scenario::{MediaField, Step};
        for platform in super::PLATFORMS {
            let mut route = crate::scenario::load_ref(platform.editor()).unwrap();
            let package = platform.detail().1;
            for step in &mut route.steps {
                if let Step::SetAudience { choice, .. } = step {
                    *choice = Some(false);
                }
            }
            assert!(validate_route(&route, platform, Mode::Draft).is_ok());
            assert!(validate_route(&route, platform, Mode::Publish).is_ok());
            for live in [false, true] {
                struct Fixture {
                    uploaded: bool,
                    audience: bool,
                    posted: bool,
                    confirm: bool,
                    field: bool,
                }
                let mut device = Fixture {
                    uploaded: false,
                    audience: false,
                    posted: false,
                    confirm: false,
                    field: false,
                };
                let (ready, publish, success, gate, follow) = {
                    let ready = route
                        .steps
                        .iter()
                        .find_map(|s| match s {
                            Step::AdvanceEditor { ready, .. } => Some(&ready[0]),
                            _ => None,
                        })
                        .unwrap();
                    let Step::PublishAny {
                        targets,
                        confirmations,
                        confirm_gate,
                        confirm_targets,
                        ..
                    } = route.steps.last().unwrap()
                    else {
                        panic!("missing final step")
                    };
                    (
                        ready,
                        &targets[0],
                        &confirmations[0],
                        confirm_gate.first(),
                        confirm_targets.first(),
                    )
                };
                let same = |a: &serde_json::Value, b: &crate::scenario::Selector| {
                    *a == serde_json::to_value(b).unwrap()
                };
                let result = route
                    .run_mode(
                        "Заголовок
Описание",
                        Some("fixture.mp4"),
                        live,
                        || false,
                        |_, _, _| {},
                        |cmd| {
                            if cmd == "wake" || cmd == "hide_keyboard" {
                                return Ok("OK".into());
                            }
                            let (op, body) = cmd
                                .split_once(' ')
                                .ok_or("missing fixture command payload")?;
                            let body: serde_json::Value = serde_json::from_str(body)?;
                            if op == "share_to" {
                                assert_eq!(body["package"], package);
                                assert_eq!(body["name"], "fixture.mp4");
                                device.uploaded = true;
                                return Ok("OK".into());
                            }
                            if op == "fill_field" {
                                assert!(device.uploaded && same(&body["selector"], ready));
                                let title = route.steps.iter().any(|step| {
                                    matches!(
                                        step,
                                        Step::FillField {
                                            field: MediaField::Title,
                                            ..
                                        }
                                    )
                                });
                                assert_eq!(
                                    body["value"],
                                    if title {
                                        "Заголовок"
                                    } else {
                                        "Заголовок
Описание"
                                    }
                                );
                                device.field = true;
                                return Ok("OK".into());
                            }
                            if op == "exists" {
                                let found = if same(&body, publish) {
                                    device.field
                                } else if same(&body, ready) {
                                    device.uploaded
                                } else if same(&body, success) {
                                    device.posted
                                } else if gate.is_some_and(|s| same(&body, s))
                                    || follow.is_some_and(|s| same(&body, s))
                                {
                                    device.confirm
                                } else if body["text"] == "Select audience" {
                                    !device.audience
                                } else if body["text"] == "No, it's not made for kids" {
                                    device.audience
                                } else {
                                    false
                                };
                                return Ok(if found { "yes" } else { "no" }.into());
                            }
                            assert_eq!(op, "click");
                            if body["text"] == "Select audience" {
                                device.audience = true;
                            } else if body["text"] == "No, it's not made for kids" {
                                device.audience = false;
                            } else if same(&body, publish) {
                                assert!(live && device.field && !device.posted);
                                if gate.is_some() {
                                    device.confirm = true;
                                } else {
                                    device.posted = true;
                                }
                            } else if follow.is_some_and(|s| same(&body, s)) {
                                assert!(live && device.confirm && !device.posted);
                                device.posted = true;
                                device.confirm = false;
                            } else {
                                panic!("unexpected click");
                            }
                            Ok("OK".into())
                        },
                    )
                    .unwrap();
                assert!(device.field);
                assert_eq!(device.posted, live);
                assert_eq!(result.1, !live);
            }
        }
    }

    #[test]
    fn fingerprint_detects_changed_media() {
        let base =
            std::env::temp_dir().join(format!("phonehub-fingerprint-{}.txt", std::process::id()));
        std::fs::write(&base, b"first").unwrap();
        let initial = fingerprint(&base, || false).unwrap();
        std::fs::write(&base, b"other").unwrap();
        let changed = fingerprint(&base, || false).unwrap();
        std::fs::remove_file(base).unwrap();
        assert_ne!(initial.0, changed.0);
        assert_eq!(initial.1, changed.1);
    }
    #[test]
    fn scheduled_checks_require_a_guarded_route_up_to_the_publish_button() {
        for platform in PLATFORMS {
            let mut route = crate::scenario::load_ref(platform.phoneagent()).unwrap();
            validate_route(&route, platform, Mode::Check).unwrap();
            validate_route(
                &crate::scenario::load_ref(platform.editor()).unwrap(),
                platform,
                Mode::Check,
            )
            .unwrap();
            route.steps.insert(1, Step::Tap { x: 1, y: 1, unless: Vec::new(), timeout_ms: 8_000 });
            assert!(validate_route(&route, platform, Mode::Check).is_err());
            route.steps.remove(1);
            route.steps.pop();
            assert!(validate_route(&route, platform, Mode::Check).is_err());
        }
    }

    #[test]
    fn embedded_check_clip_matches_phone_cleanup_and_tiktok_duration() {
        use std::io::Write;
        let plan = check_plan(Platform::TikTok);
        let agent = include_str!("../android/src/Session.kt");
        assert!(agent.contains(&plan.fingerprint));
        assert!(agent.contains(&format!("ROUTE_CHECK_SIZE = {}", plan.size)));
        assert!(agent.contains(&format!("\"{CHECK_NAME}\"")));
        let mut file = tempfile::NamedTempFile::new().unwrap();
        file.write_all(CHECK_CLIP).unwrap();
        let duration = crate::media::duration_seconds(file.path()).unwrap();
        assert!((duration - CHECK_SECONDS).abs() < 0.02);
    }

    fn revision_route(name: &str, text: &str) -> Scenario {
        serde_json::from_value(serde_json::json!({
            "name": name,
            "steps": [
                {"op": "share", "package": "com.zhiliaoapp.musically"},
                {"op": "wait_for", "selector": {"package": "com.zhiliaoapp.musically", "text": text}, "timeout_ms": 1000}
            ]
        }))
        .unwrap()
    }

    #[test]
    fn platforms_are_resolved_by_package() {
        for platform in PLATFORMS {
            assert_eq!(Platform::from_package(platform.detail().1), Some(platform));
        }
        assert_eq!(Platform::from_package("com.other.app"), None);
    }

    #[test]
    fn route_revisions_keep_history_and_roll_back() {
        let dir = tempfile::tempdir().unwrap();
        let platform = Platform::TikTok;
        let mut prefs = crate::prefs::Preferences::default();
        let first = save_revision_at(
            dir.path(),
            &revision_route("Первый", "Один"),
            platform,
            &mut prefs,
        )
        .unwrap();
        assert!(first.starts_with("route-phoneagent-tiktok-"));
        assert!(first.ends_with(".json"));
        let first_path = prefs.routes.get(&platform).cloned().unwrap();
        let second = save_revision_at(
            dir.path(),
            &revision_route("Второй", "Два"),
            platform,
            &mut prefs,
        )
        .unwrap();
        assert_ne!(first, second);
        let second_path = prefs.routes.get(&platform).cloned().unwrap();
        assert_ne!(first_path, second_path);
        let saved: crate::prefs::Preferences =
            serde_json::from_slice(&std::fs::read(dir.path().join("preferences.json")).unwrap())
                .unwrap();
        assert_eq!(saved.routes.get(&platform), Some(&second_path));
        let rolled = rollback_at(dir.path(), platform, &mut prefs).unwrap();
        assert_eq!(rolled, first);
        assert_eq!(prefs.routes.get(&platform), Some(&first_path));
        let saved: crate::prefs::Preferences =
            serde_json::from_slice(&std::fs::read(dir.path().join("preferences.json")).unwrap())
                .unwrap();
        assert_eq!(saved.routes.get(&platform), Some(&first_path));
        let route = crate::scenario::load_ref(&first_path).unwrap();
        assert_eq!(route.name, "Первый");
        let rolled = rollback_at(dir.path(), platform, &mut prefs).unwrap();
        assert_eq!(rolled, "@phoneagent-tiktok");
        assert!(!prefs.routes.contains_key(&platform));
        assert!(rollback_at(dir.path(), platform, &mut prefs).is_err());
    }

    #[test]
    fn invalid_route_is_not_saved_as_a_revision() {
        let dir = tempfile::tempdir().unwrap();
        let platform = Platform::TikTok;
        let mut prefs = crate::prefs::Preferences::default();
        let bad: Scenario = serde_json::from_value(serde_json::json!({
            "name": "Чужой пакет",
            "steps": [{"op": "share", "package": "com.instagram.android"}]
        }))
        .unwrap();
        assert!(save_revision_at(dir.path(), &bad, platform, &mut prefs).is_err());
        assert!(prefs.routes.is_empty());
        assert!(!dir.path().join("preferences.json").exists());
        assert!(!history_file(dir.path(), platform).exists());
    }

    #[test]
    fn rollback_keeps_preferences_when_the_previous_revision_is_missing() {
        let dir = tempfile::tempdir().unwrap();
        let platform = Platform::TikTok;
        let mut prefs = crate::prefs::Preferences::default();
        let _ = save_revision_at(
            dir.path(),
            &revision_route("Первый", "Один"),
            platform,
            &mut prefs,
        )
        .unwrap();
        let first_path = prefs.routes.get(&platform).cloned().unwrap();
        let _ = save_revision_at(
            dir.path(),
            &revision_route("Второй", "Два"),
            platform,
            &mut prefs,
        )
        .unwrap();
        let second_path = prefs.routes.get(&platform).cloned().unwrap();
        std::fs::remove_file(&first_path).unwrap();
        assert!(rollback_at(dir.path(), platform, &mut prefs).is_err());
        assert_eq!(prefs.routes.get(&platform), Some(&second_path));
        assert_eq!(read_history(dir.path(), platform).unwrap().len(), 2);
    }
}
