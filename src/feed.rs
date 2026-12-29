use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Platform {
    #[default]
    TikTok,
    Shorts,
    Reels,
}

impl Platform {
    pub fn title(self) -> &'static str {
        match self {
            Self::TikTok => "TikTok",
            Self::Shorts => "YouTube Shorts",
            Self::Reels => "Instagram Reels",
        }
    }
    pub fn package(self) -> &'static str {
        match self {
            Self::TikTok => "com.zhiliaoapp.musically",
            Self::Shorts => "com.google.android.youtube",
            Self::Reels => "com.instagram.android",
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Interests {
    pub topics: String,
    pub excluded: String,
    pub languages: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Config {
    pub platform: Platform,
    pub minutes: u32,
    pub preferences: Interests,
    pub lock_after: bool,
    #[serde(default)]
    pub open_app: bool,
    #[serde(default)]
    pub recover: bool,
    #[serde(default)]
    pub vision: bool,
    #[serde(default)]
    pub background: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Report {
    pub samples: u32,
    pub swipes: u32,
    pub relevant: u32,
    pub excluded: u32,
    pub other: u32,
    pub unknown: u32,
    pub seconds: u64,
    pub outcome: String,
    #[serde(default)]
    pub recoveries: u32,
    #[serde(default)]
    pub recovery_attempts: u32,
    #[serde(default)]
    pub recovery_history: History,
    #[serde(default)]
    pub vision_checks: u32,
    #[serde(default)]
    pub vision_misses: u32,
    #[serde(default)]
    pub vision_vetoes: u32,
    #[serde(default)]
    pub background_frames: u32,
    #[serde(default)]
    pub background_misses: u32,
}

#[derive(Deserialize)]
struct Screen {
    screen: bool,
    locked: bool,
    package: String,
}

#[derive(Deserialize)]
struct Node {
    package: String,
    #[serde(default)]
    id: String,
    #[serde(default)]
    text: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    selected: bool,
    #[serde(default)]
    clickable: bool,
}

type Error = Box<dyn std::error::Error>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Obstruction {
    Share,
    Comments,
    Search,
    Profile,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Method {
    Back,
    BackTwice,
    Tab,
    Reopen,
}

pub type History = BTreeMap<Obstruction, Method>;

#[derive(Clone, Copy)]
enum View<'a> {
    Feed(&'a Node),
    Obstructed(Obstruction, &'a Node),
    Blocked,
    Unknown,
}

const BLOCKED_IDS: &[&str] = &[
    "permission_allow_button",
    "permission_deny_button",
    "consent_dialog",
    "checkout",
    "payment_method",
    "account_switcher",
    "login_button",
    "publish_button",
    "post_button",
    "caption_editor",
];
const BLOCKED_TITLES: &[&str] = &[
    "Log in",
    "Sign in",
    "Sign up",
    "Choose an account",
    "Checkout",
    "Payment method",
    "New post",
    "Create post",
    "Allow access",
    "Войти",
    "Создать аккаунт",
    "Выберите аккаунт",
    "Оплата",
    "Новая публикация",
    "Способ оплаты",
    "Разрешить доступ",
    "Iniciar sesión",
    "Crear publicación",
];
const SHARE_IDS: &[&str] = &[
    "share_sheet",
    "share_panel",
    "share_bottom_sheet",
    "share_recipients",
];
const SHARE_TITLES: &[&str] = &[
    "Send to",
    "Share to",
    "Send this video",
    "Поделиться в",
    "Отправить в",
    "Enviar a",
    "Compartir en",
];
const COMMENT_IDS: &[&str] = &[
    "comments_sheet",
    "comments_panel",
    "comment_dialog",
    "comment_input",
];
const SEARCH_IDS: &[&str] = &[
    "search_bar_input",
    "search_edit_text",
    "search_results",
    "search_results_list",
];
const SEARCH_TITLES: &[&str] = &[
    "Search results",
    "Результаты поиска",
    "Resultados de búsqueda",
];
const PROFILE_IDS: &[&str] = &[
    "profile_header",
    "user_profile_header",
    "profile_grid",
    "reels_grid",
];
const PROFILE_TITLES: &[&str] = &["Edit profile", "Изменить профиль", "Editar perfil"];

fn tail(id: &str) -> &str {
    id.rsplit_once('/').map_or(id, |(_, tail)| tail)
}

fn exact_label(node: &Node, list: &[&str]) -> bool {
    [node.text.trim(), node.description.trim()]
        .into_iter()
        .any(|value| {
            list.iter()
                .any(|label| value.to_lowercase() == label.to_lowercase())
        })
}

fn matching_node<'a>(nodes: &'a [Node], ids: &[&str], titles: &[&str]) -> Option<&'a Node> {
    nodes
        .iter()
        .find(|node| ids.contains(&tail(&node.id)) || exact_label(node, titles))
}

fn dismissals() -> Vec<&'static str> {
    [BLOCKED_IDS, SHARE_IDS, COMMENT_IDS, SEARCH_IDS, PROFILE_IDS]
        .into_iter()
        .flatten()
        .copied()
        .collect()
}

fn halted_titles() -> Vec<&'static str> {
    [BLOCKED_TITLES, SHARE_TITLES, SEARCH_TITLES, PROFILE_TITLES]
        .into_iter()
        .flatten()
        .copied()
        .collect()
}

fn identify_view(platform: Platform, nodes: &[Node]) -> View<'_> {
    if matching_node(nodes, BLOCKED_IDS, BLOCKED_TITLES).is_some() {
        return View::Blocked;
    }
    for (kind, ids, titles) in [
        (Obstruction::Share, SHARE_IDS, SHARE_TITLES),
        (Obstruction::Comments, COMMENT_IDS, &[][..]),
        (Obstruction::Search, SEARCH_IDS, SEARCH_TITLES),
        (Obstruction::Profile, PROFILE_IDS, PROFILE_TITLES),
    ] {
        if let Some(node) = matching_node(nodes, ids, titles) {
            return View::Obstructed(kind, node);
        }
    }
    nodes
        .iter()
        .find(|node| feed_marker(platform, node))
        .map_or(View::Unknown, View::Feed)
}

fn feed_marker(platform: Platform, node: &Node) -> bool {
    let labels = format!("{} {}", node.text, node.description);
    match platform {
        Platform::TikTok => node.selected && exact_label(node, prepare_tab(platform)),
        Platform::Shorts => {
            (node.selected && exact_label(node, prepare_tab(platform)))
                || exact_label(
                    node,
                    &[
                        "Pause video",
                        "Next video",
                        "Приостановить видео",
                        "Следующее видео",
                        "Pausar vídeo",
                        "Siguiente vídeo",
                    ],
                )
        }
        Platform::Reels => {
            (node.selected && exact_label(node, prepare_tab(platform)))
                || ["reels video", "reel by ", "видео reels"]
                    .iter()
                    .any(|title| labels.trim().to_lowercase().starts_with(title))
        }
    }
}

fn action(
    platform: Platform,
    marker: &Node,
    swipe: bool,
    guarded: bool,
    send: &mut impl FnMut(&str) -> Result<String, Error>,
) -> Result<(), Error> {
    if guarded {
        let deny_ids = if swipe {
            dismissals()
        } else {
            BLOCKED_IDS.to_vec()
        };
        let deny_labels = if swipe {
            halted_titles()
        } else {
            BLOCKED_TITLES.to_vec()
        };
        let value = serde_json::json!({
            "package": platform.package(),
            "action": if swipe { "swipe" } else { "back" },
            "id": marker.id,
            "text": marker.text,
            "description": marker.description,
            "selected": marker.selected,
            "deny_ids": deny_ids,
            "deny_labels": deny_labels,
        });
        send(&format!("feed_guarded {value}"))?;
    } else if swipe {
        send(&format!("feed_swipe {}", platform.package()))?;
    } else {
        check_screen(platform, send)?;
        send("back")?;
    }
    Ok(())
}

fn select_tab(
    platform: Platform,
    nodes: &[Node],
    send: &mut impl FnMut(&str) -> Result<String, Error>,
) -> Result<bool, Error> {
    if matches!(
        identify_view(platform, nodes),
        View::Blocked | View::Obstructed(..)
    ) {
        return Ok(false);
    }
    for label in prepare_tab(platform) {
        let mut candidates = nodes
            .iter()
            .filter(|node| node.clickable && exact_label(node, &[label]));
        let Some(node) = candidates.next() else {
            continue;
        };
        if candidates.next().is_some() {
            continue;
        }
        let mut selector =
            serde_json::json!({"package":platform.package(),"text":label,"clickable":true});
        if !node.id.is_empty() {
            selector["id"] = node.id.clone().into();
        }
        send(&format!("click {selector}"))?;
        return Ok(true);
    }
    Ok(false)
}

pub fn prepare_tab(platform: Platform) -> &'static [&'static str] {
    match platform {
        Platform::TikTok => &["For You", "Для вас", "Рекомендации", "Para ti"],
        Platform::Shorts => &["Shorts", "Шортс", "Короткие видео"],
        Platform::Reels => &["Reels", "Клипы", "Видео Reels"],
    }
}

fn caption_text(platform: Platform, nodes: &[Node]) -> String {
    nodes
        .iter()
        .filter(|node| node.package == platform.package() && !node.text.trim().is_empty())
        .filter(|node| {
            let id = node.id.to_lowercase();
            ["caption", "description", "video_title", "reel_title"]
                .iter()
                .any(|key| id.contains(key))
        })
        .map(|node| node.text.trim())
        .collect::<Vec<_>>()
        .join(" ")
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VisionScreen {
    Feed,
    Other,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Relevant,
    Excluded,
    Other,
    Unknown,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VisionReview {
    pub screen: VisionScreen,
    pub relevance: Verdict,
}

pub fn frame_context(
    platform: Platform,
    mut send: impl FnMut(&str) -> Result<String, Error>,
) -> Result<Option<String>, Error> {
    let nodes = read_nodes(platform, &mut send)?;
    Ok(matches!(identify_view(platform, &nodes), View::Feed(_))
        .then(|| caption_text(platform, &nodes)))
}

fn use_review(
    local: Verdict,
    response: Option<VisionReview>,
    report: &mut Report,
) -> Result<Verdict, Error> {
    match response {
        Some(review) if review.screen == VisionScreen::Other => {
            report.vision_vetoes += 1;
            Err("Модель увидела экран вне ленты. Свайп остановлен".into())
        }
        Some(review) if review.screen == VisionScreen::Feed => {
            report.vision_checks += 1;
            Ok(
                if local == Verdict::Excluded || review.relevance == Verdict::Unknown {
                    local
                } else {
                    review.relevance
                },
            )
        }
        _ => {
            report.vision_misses += 1;
            Ok(local)
        }
    }
}

fn keywords(list: &str) -> impl Iterator<Item = String> + '_ {
    list.split(',')
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty())
}

fn classify(text: &str, prefs: &Interests) -> Verdict {
    if text.trim().is_empty() {
        return Verdict::Unknown;
    }
    let lower = text.to_lowercase();
    if keywords(&prefs.excluded).any(|word| lower.contains(&word)) {
        return Verdict::Excluded;
    }
    let has_topic =
        prefs.topics.trim().is_empty() || keywords(&prefs.topics).any(|word| lower.contains(&word));
    if !has_topic {
        return Verdict::Other;
    }
    let langs = keywords(&prefs.languages).collect::<Vec<_>>();
    if langs.is_empty() {
        return Verdict::Relevant;
    }
    let cyrillic = lower
        .chars()
        .any(|c| matches!(c, 'а'..='я' | 'ё' | 'і' | 'ї' | 'є'));
    let latin = lower.chars().any(|c| c.is_ascii_alphabetic());
    if langs.iter().any(|lang| match lang.as_str() {
        "кириллица" => cyrillic,
        "латиница" => latin,
        _ => false,
    }) {
        Verdict::Relevant
    } else {
        Verdict::Unknown
    }
}

struct Session<'a, F> {
    config: &'a Config,
    stop: F,
    deadline: Instant,
    guarded: bool,
}

impl<F: Fn() -> bool> Session<'_, F> {
    fn guard(&self) -> Result<(), Error> {
        if (self.stop)() {
            Err("Остановлено пользователем".into())
        } else {
            Ok(())
        }
    }

    fn elapsed(&self) -> bool {
        Instant::now() >= self.deadline
    }

    fn pause(&self, delay: Duration) -> Result<(), Error> {
        let until = (Instant::now() + delay).min(self.deadline);
        while let Some(left) = until.checked_duration_since(Instant::now()) {
            self.guard()?;
            std::thread::sleep(left.min(Duration::from_millis(100)));
        }
        self.guard()
    }
}

fn read_nodes(
    platform: Platform,
    send: &mut impl FnMut(&str) -> Result<String, Error>,
) -> Result<Vec<Node>, Error> {
    check_screen(platform, send)?;
    let mut nodes: Vec<Node> = serde_json::from_str(&send("tree")?)?;
    nodes.retain(|node| node.package == platform.package());
    Ok(nodes)
}

fn screen(send: &mut impl FnMut(&str) -> Result<String, Error>) -> Result<Screen, Error> {
    let state = read_screen(send)?;
    if state.locked || !state.screen {
        return Err("Экран выключен или телефон заблокирован".into());
    }
    Ok(state)
}

fn read_screen(send: &mut impl FnMut(&str) -> Result<String, Error>) -> Result<Screen, Error> {
    Ok(serde_json::from_str(&send("state")?)?)
}

fn check_screen(
    platform: Platform,
    send: &mut impl FnMut(&str) -> Result<String, Error>,
) -> Result<(), Error> {
    if screen(send)?.package != platform.package() {
        return Err("На экране другая программа".into());
    }
    Ok(())
}

fn method_order(known: Option<Method>, allow_open: bool) -> Vec<Method> {
    let mut actions = vec![Method::Back, Method::BackTwice];
    if allow_open {
        actions.extend([Method::Tab, Method::Reopen]);
    }
    if let Some(position) =
        known.and_then(|method| actions.iter().position(|value| *value == method))
    {
        actions[..=position].rotate_right(1);
    }
    actions
}

fn recover_screen(
    config: &Config,
    guarded: bool,
    kind: Obstruction,
    mut nodes: Vec<Node>,
    known: &History,
    report: &mut Report,
    mut settle: impl FnMut(Duration) -> Result<bool, Error>,
    send: &mut impl FnMut(&str) -> Result<String, Error>,
) -> Result<Option<Vec<Node>>, Error> {
    let platform = config.platform;
    let preferred = report
        .recovery_history
        .get(&kind)
        .or_else(|| known.get(&kind))
        .copied();
    let mut back_count = 0;
    for method in method_order(preferred, config.open_app) {
        if !settle(Duration::ZERO)? {
            return Ok(None);
        }
        let view = identify_view(platform, &nodes);
        if matches!(view, View::Blocked) {
            return Err("Открыт экран, требующий участия пользователя. Сессия остановлена".into());
        }
        let performed = match (method, view) {
            (Method::Back | Method::BackTwice, View::Obstructed(current, marker))
                if current == kind && back_count < 2 =>
            {
                action(platform, marker, false, guarded, send)?;
                back_count += 1;
                true
            }
            (Method::Tab, View::Unknown) => select_tab(platform, &nodes, send)?,
            (Method::Reopen, View::Unknown | View::Obstructed(..)) => {
                check_screen(platform, send)?;
                send(&format!("open {}", platform.package()))?;
                true
            }
            _ => false,
        };
        if !performed {
            continue;
        }
        report.recovery_attempts += 1;
        if !settle(Duration::from_millis(1200))? {
            return Ok(None);
        }
        nodes = read_nodes(platform, send)?;
        if method == Method::BackTwice && back_count == 1 {
            if let View::Obstructed(current, marker) = identify_view(platform, &nodes) {
                if current == kind {
                    if !settle(Duration::ZERO)? {
                        return Ok(None);
                    }
                    action(platform, marker, false, guarded, send)?;
                    back_count += 1;
                    report.recovery_attempts += 1;
                    if !settle(Duration::from_millis(1200))? {
                        return Ok(None);
                    }
                    nodes = read_nodes(platform, send)?;
                }
            }
        }
        if method == Method::Reopen
            && settle(Duration::ZERO)?
            && matches!(identify_view(platform, &nodes), View::Unknown)
            && select_tab(platform, &nodes, send)?
        {
            report.recovery_attempts += 1;
            if !settle(Duration::from_millis(1200))? {
                return Ok(None);
            }
            nodes = read_nodes(platform, send)?;
        }
        if matches!(identify_view(platform, &nodes), View::Feed(_)) {
            let successful = if method == Method::BackTwice && back_count == 1 {
                Method::Back
            } else {
                method
            };
            report.recoveries += 1;
            report.recovery_history.insert(kind, successful);
            return Ok(Some(nodes));
        }
    }
    Err("Не удалось подтвердить возврат в ленту. Свайпы остановлены".into())
}

fn confirm_feed(
    session: &Session<'_, impl Fn() -> bool>,
    known: &History,
    report: &mut Report,
    send: &mut impl FnMut(&str) -> Result<String, Error>,
) -> Result<Option<(Vec<Node>, bool)>, Error> {
    session.guard()?;
    let platform = session.config.platform;
    let nodes = read_nodes(platform, send)?;
    if matches!(identify_view(platform, &nodes), View::Feed(_)) {
        return Ok(Some((nodes, false)));
    }
    if !session.config.recover {
        return Err("Подтверждённая лента не найдена. Жесты остановлены".into());
    }
    // A briefly incomplete tree is common during an animation or a new video.
    session.pause(Duration::from_millis(400))?;
    if session.elapsed() {
        return Ok(None);
    }
    let nodes = read_nodes(platform, send)?;
    match identify_view(platform, &nodes) {
        View::Feed(_) => Ok(Some((nodes, true))),
        View::Obstructed(kind, _) => recover_screen(
            session.config,
            session.guarded,
            kind,
            nodes,
            known,
            report,
            |delay| {
                session.pause(delay)?;
                Ok(!session.elapsed())
            },
            send,
        )
        .map(|result| result.map(|nodes| (nodes, true))),
        View::Blocked => {
            Err("Открыт экран, требующий участия пользователя. Сессия остановлена".into())
        }
        View::Unknown => Err("Не удалось распознать экран ленты. Жесты остановлены".into()),
    }
}

pub fn known_methods(jobs: &[crate::jobs::Job], phone: &str, platform: Platform) -> History {
    let mut remembered = History::new();
    let mut completed = BTreeMap::new();
    for job in jobs.iter().filter(|job| job.phone == phone) {
        let Some(config) = &job.feed else {
            continue;
        };
        let Some(report) = &job.feed_report else {
            continue;
        };
        if config.platform != platform {
            continue;
        }
        let at = job.result.as_ref().map_or(job.at, |result| result.at);
        for (&kind, &method) in &report.recovery_history {
            if completed.get(&kind).is_none_or(|previous| *previous <= at) {
                remembered.insert(kind, method);
                completed.insert(kind, at);
            }
        }
    }
    remembered
}

pub fn run(
    config: &Config,
    stop: impl Fn() -> bool,
    mut progress: impl FnMut(&Report),
    mut send: impl FnMut(&str) -> Result<String, Error>,
    known: &History,
    guarded: bool,
    mut judge: impl FnMut(&Config, &str) -> Result<Option<VisionReview>, Error>,
    mut record: impl FnMut(&Config, &str) -> Result<bool, Error>,
) -> Report {
    let start = Instant::now();
    let mut report = Report::default();
    let result = (|| -> Result<(), Error> {
        if !(1..=240).contains(&config.minutes) {
            return Err("Сессия должна длиться от 1 до 240 минут".into());
        }
        let session = Session {
            config,
            stop,
            deadline: start + Duration::from_secs(u64::from(config.minutes) * 60),
            guarded,
        };
        let platform = config.platform;
        session.guard()?;
        let mut initial = read_screen(&mut send)?;
        if !initial.screen || initial.locked {
            session.guard()?;
            send("unlock-swipe")?;
            session.guard()?;
            initial = screen(&mut send)?;
        }
        if config.open_app {
            if initial.package != platform.package() {
                send(&format!("open {}", platform.package()))?;
                for _ in 0..15 {
                    session.pause(Duration::from_millis(400))?;
                    if screen(&mut send)?.package == platform.package() {
                        break;
                    }
                }
            }
            let nodes = read_nodes(platform, &mut send)?;
            if matches!(identify_view(platform, &nodes), View::Unknown)
                && select_tab(platform, &nodes, &mut send)?
            {
                session.pause(Duration::from_secs(2))?;
            }
        }
        let mut interrupted = 0;
        while !session.elapsed() {
            let Some((nodes, restored)) = confirm_feed(&session, known, &mut report, &mut send)?
            else {
                break;
            };
            interrupted += u8::from(restored);
            if interrupted > 3 {
                return Err("Лента снова прерывается. Сессия остановлена".into());
            }
            let analysis_start = Instant::now();
            let caption = caption_text(platform, &nodes);
            let local = classify(&caption, &config.preferences);
            let verdict = if config.vision && !config.background {
                let review = judge(config, &caption).unwrap_or_default();
                session.guard()?;
                use_review(local, review, &mut report)?
            } else {
                local
            };

            report.samples += 1;
            let seconds = match verdict {
                Verdict::Relevant => {
                    report.relevant += 1;
                    16
                }
                Verdict::Excluded => {
                    report.excluded += 1;
                    2
                }
                Verdict::Other => {
                    report.other += 1;
                    6
                }
                Verdict::Unknown => {
                    report.unknown += 1;
                    8
                }
            };
            progress(&report);
            session.pause(Duration::from_secs(seconds).saturating_sub(analysis_start.elapsed()))?;
            if session.elapsed() {
                break;
            }
            let Some((after, restored)) = confirm_feed(&session, known, &mut report, &mut send)?
            else {
                break;
            };
            if restored {
                interrupted += 1;
                if interrupted > 3 {
                    return Err("Лента снова прерывается. Сессия остановлена".into());
                }
                progress(&report);
                continue;
            }
            if let View::Feed(marker) = identify_view(platform, &after) {
                session.guard()?;
                if config.background {
                    if record(config, &caption_text(platform, &after)).unwrap_or(false) {
                        report.background_frames += 1;
                    } else {
                        report.background_misses += 1;
                    }
                    session.guard()?;
                }
                action(platform, marker, true, guarded, &mut send)?;
                report.swipes += 1;
                interrupted = 0;
            }
            session.pause(Duration::from_millis(900))?;
        }
        if config.lock_after {
            session.guard()?;
            check_screen(platform, &mut send)?;
            send("lock")?;
        }
        Ok(())
    })();
    report.seconds = start.elapsed().as_secs();
    report.outcome = match result {
        Ok(()) => "Завершено".into(),
        Err(e) => e.to_string(),
    };
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_wrong_app_before_gesture() {
        let cfg = Config {
            platform: Platform::Shorts,
            minutes: 1,
            preferences: Interests::default(),
            lock_after: false,
            open_app: false,
            recover: false,
            vision: false,
            background: false,
        };
        let report = run(
            &cfg,
            || false,
            |_| {},
            |cmd| {
                assert_eq!(cmd, "state");
                Ok(r#"{"screen":true,"locked":false,"package":"io.phonehub.usb"}"#.into())
            },
            &History::new(),
            false,
            |_, _| Ok(None),
            |_, _| Ok(false),
        );
        assert!(report.outcome.contains("другая программа"));
        assert_eq!(report.swipes, 0);
    }
    #[test]
    fn excluded_topic_wins_over_positive_match() {
        let p = Interests {
            topics: "кот".into(),
            excluded: "реклама".into(),
            languages: "кириллица".into(),
        };
        assert_eq!(classify("КОТ и Реклама", &p), Verdict::Excluded);
        assert_eq!(classify("кот спит", &p), Verdict::Relevant);
        assert_eq!(classify("", &p), Verdict::Unknown);
    }
    #[test]
    fn cancellation_keeps_current_sample_and_avoids_swipe() {
        use std::cell::Cell;
        let cancelled = Cell::new(false);
        let cfg = Config {
            platform: Platform::Shorts,
            minutes: 1,
            preferences: Interests::default(),
            lock_after: false,
            open_app: false,
            recover: false,
            vision: false,
            background: false,
        };
        let report = run(
            &cfg,
            || cancelled.get(),
            |_| cancelled.set(true),
            |cmd| match cmd {
                "state" => Ok(
                    r#"{"screen":true,"locked":false,"package":"com.google.android.youtube"}"#
                        .into(),
                ),
                "tree" => Ok(
                    r#"[{"package":"com.google.android.youtube","description":"Pause video"}]"#
                        .into(),
                ),
                _ => panic!("Unexpected command"),
            },
            &History::new(),
            false,
            |_, _| Ok(None),
            |_, _| Ok(false),
        );
        assert_eq!(report.samples, 1);
        assert_eq!(report.swipes, 0);
        assert!(report.outcome.contains("Остановлено"));
    }

    const SHORTS: &str = "com.google.android.youtube";
    const STATE: &str = r#"{"screen":true,"locked":false,"package":"com.google.android.youtube"}"#;
    const SCREEN_FEED: &str =
        r#"[{"package":"com.google.android.youtube","description":"Pause video"}]"#;
    const COMMENTS: &str = r#"[
        {"package":"com.google.android.youtube","description":"Pause video"},
        {"package":"com.google.android.youtube","id":"com.google.android.youtube:id/comments_sheet"}
    ]"#;

    fn recovering_config() -> Config {
        Config {
            platform: Platform::Shorts,
            minutes: 1,
            preferences: Interests::default(),
            lock_after: false,
            open_app: false,
            recover: true,
            vision: false,
            background: false,
        }
    }

    #[test]
    fn wakes_and_verifies_unlock_before_opening_the_feed() {
        use std::cell::Cell;

        let config = Config {
            open_app: true,
            ..recovering_config()
        };
        let cancelled = Cell::new(false);
        let mut spoken = Vec::new();
        let mut unlocked = false;
        let mut opened = false;
        let report = run(
            &config,
            || cancelled.get(),
            |_| cancelled.set(true),
            |cmd| {
                spoken.push(cmd.to_owned());
                match cmd {
                    "state" if opened => Ok(STATE.into()),
                    "state" if unlocked => {
                        Ok(r#"{"screen":true,"locked":false,"package":"com.miui.home"}"#.into())
                    }
                    "state" => Ok(
                        r#"{"screen":false,"locked":true,"package":"com.android.systemui"}"#.into(),
                    ),
                    "unlock-swipe" => {
                        unlocked = true;
                        Ok("Экран разблокирован".into())
                    }
                    "open com.google.android.youtube" => {
                        assert!(unlocked);
                        opened = true;
                        Ok("OK".into())
                    }
                    "tree" => Ok(SCREEN_FEED.into()),
                    _ => panic!("Unexpected startup command"),
                }
            },
            &History::new(),
            false,
            |_, _| Ok(None),
            |_, _| Ok(false),
        );
        assert_eq!(
            &spoken[..4],
            [
                "state",
                "unlock-swipe",
                "state",
                "open com.google.android.youtube"
            ]
        );
        assert_eq!(report.samples, 1);
        assert_eq!(report.swipes, 0);
    }

    #[test]
    fn does_not_open_apps_or_touch_the_feed_if_the_lock_remains() {
        let config = Config {
            open_app: true,
            ..recovering_config()
        };
        let mut spoken = Vec::new();
        let report = run(
            &config,
            || false,
            |_| {},
            |cmd| {
                spoken.push(cmd.to_owned());
                match cmd {
                    "state" => Ok(
                        r#"{"screen":true,"locked":true,"package":"com.android.systemui"}"#.into(),
                    ),
                    "unlock-swipe" => Err("Android оставил экран заблокированным".into()),
                    _ => panic!("Unexpected command on the lock screen"),
                }
            },
            &History::new(),
            false,
            |_, _| Ok(None),
            |_, _| Ok(false),
        );
        assert_eq!(spoken, ["state", "unlock-swipe"]);
        assert_eq!(report.outcome, "Android оставил экран заблокированным");
        assert_eq!(report.swipes, 0);
    }

    #[test]
    fn keeps_video_marker_under_comments_from_triggering_a_swipe() {
        let nodes: Vec<Node> = serde_json::from_str(COMMENTS).unwrap();
        assert!(matches!(
            identify_view(Platform::Shorts, &nodes),
            View::Obstructed(Obstruction::Comments, _)
        ));
        let mut nodes: Vec<Node> = serde_json::from_str(SCREEN_FEED).unwrap();
        nodes[0].text = "Войти".into();
        assert!(matches!(
            identify_view(Platform::Shorts, &nodes),
            View::Blocked
        ));
    }

    #[test]
    fn checks_after_each_back_and_remembers_a_confirmed_return() {
        let config = recovering_config();
        let initial: Vec<Node> = serde_json::from_str(COMMENTS).unwrap();
        let mut report = Report::default();
        let mut backs = 0;
        let known = History::from([(Obstruction::Comments, Method::BackTwice)]);
        let result = recover_screen(
            &config,
            true,
            Obstruction::Comments,
            initial,
            &known,
            &mut report,
            |_| Ok(true),
            &mut |command| match command {
                "state" => Ok(STATE.into()),
                "tree" => Ok(if backs == 1 { COMMENTS } else { SCREEN_FEED }.into()),
                other => {
                    let encoded = other.strip_prefix("feed_guarded ").unwrap();
                    let payload: serde_json::Value = serde_json::from_str(encoded).unwrap();
                    assert_eq!(payload["action"], "back");
                    assert_eq!(payload["package"], SHORTS);
                    assert_eq!(
                        payload["id"],
                        "com.google.android.youtube:id/comments_sheet"
                    );
                    backs += 1;
                    Ok("ok".into())
                }
            },
        )
        .unwrap()
        .unwrap();
        assert!(matches!(
            identify_view(Platform::Shorts, &result),
            View::Feed(_)
        ));
        assert_eq!(backs, 2);
        assert_eq!(report.recoveries, 1);
        assert_eq!(report.recovery_attempts, 2);
        assert_eq!(
            report.recovery_history[&Obstruction::Comments],
            Method::BackTwice
        );
    }

    #[test]
    fn never_blindly_continues_after_switch_to_another_app() {
        let config = recovering_config();
        let mut report = Report::default();
        let mut actions = 0;
        let initial: Vec<Node> = serde_json::from_str(COMMENTS).unwrap();
        let result = recover_screen(
            &config,
            false,
            Obstruction::Comments,
            initial,
            &History::new(),
            &mut report,
            |_| Ok(true),
            &mut |command| match command {
                "back" => {
                    actions += 1;
                    Ok("ok".into())
                }
                "state" if actions == 0 => Ok(STATE.into()),
                "state" => Ok(r#"{"screen":true,"locked":false,"package":"other.app"}"#.into()),
                _ => panic!("No feed action is allowed in the other app"),
            },
        );
        assert!(result
            .err()
            .unwrap()
            .to_string()
            .contains("другая программа"));
        assert_eq!(actions, 1);
        assert!(report.recovery_history.is_empty());
    }

    #[test]
    fn stopping_after_recovery_prevents_the_next_swipe() {
        use std::cell::Cell;
        let stop = Cell::new(false);
        let back = Cell::new(false);
        let cfg = recovering_config();
        let report = run(
            &cfg,
            || stop.get(),
            |_| stop.set(true),
            |command| match command {
                "state" => Ok(STATE.into()),
                "tree" => Ok(if back.get() { SCREEN_FEED } else { COMMENTS }.into()),
                "back" => {
                    assert!(!back.replace(true));
                    Ok("ok".into())
                }
                _ => panic!("No swipe should follow cancellation"),
            },
            &History::new(),
            false,
            |_, _| Ok(None),
            |_, _| Ok(false),
        );
        assert!(report.outcome.contains("Остановлено"));
        assert_eq!(report.samples, 1);
        assert_eq!(report.swipes, 0);
        assert_eq!(report.recoveries, 1);
    }

    #[test]
    fn model_veto_stops_a_locally_recognized_feed_before_swipe() {
        let config = Config {
            vision: true,
            ..recovering_config()
        };
        let report = run(
            &config,
            || false,
            |_| {},
            |command| match command {
                "state" => Ok(STATE.into()),
                "tree" => Ok(SCREEN_FEED.into()),
                _ => panic!("The model must never cause a gesture"),
            },
            &History::new(),
            false,
            |_, _| {
                Ok(Some(VisionReview {
                    screen: VisionScreen::Other,
                    relevance: Verdict::Relevant,
                }))
            },
            |_, _| Ok(false),
        );
        assert_eq!(report.swipes, 0);
        assert_eq!(report.samples, 0);
        assert_eq!(report.vision_vetoes, 1);
    }

    #[test]
    fn background_capture_does_not_wait_for_a_model_review() {
        use std::cell::Cell;
        let stop = Cell::new(false);
        let snapshots = Cell::new(0);
        let config = Config {
            background: true,
            vision: true,
            preferences: Interests {
                excluded: "Керамика".into(),
                ..Default::default()
            },
            ..recovering_config()
        };
        let tree = r#"[{"package":"com.google.android.youtube","description":"Pause video"},
            {"package":"com.google.android.youtube","id":"video_title","text":"Керамика"}]"#;
        let report = run(
            &config,
            || stop.get(),
            |_| {},
            |command| match command {
                "state" => Ok(STATE.into()),
                "tree" => Ok(tree.into()),
                _ => panic!("No gesture should follow cancellation"),
            },
            &History::new(),
            false,
            |_, _| panic!("Background capture must not call synchronous review"),
            |_, caption| {
                assert_eq!(caption, "Керамика");
                snapshots.set(snapshots.get() + 1);
                stop.set(true);
                Ok(true)
            },
        );
        assert_eq!(snapshots.get(), 1);
        assert_eq!(report.background_frames, 1);
        assert_eq!(report.swipes, 0);
    }
}
