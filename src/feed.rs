use chrono::Timelike;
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

    fn editor_ids(self) -> &'static [&'static str] {
        match self {
            Self::TikTok => &["dlm", "lj5", "lk5"],
            Self::Shorts => &["upload_bottom_button"],
            Self::Reels => &["save_draft_button", "caption_input_text_view"],
        }
    }
}

#[derive(Clone, Debug)]
pub struct Rng {
    state: u64,
}

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self {
            state: (seed ^ 0x9E37_79B9_7F4A_7C15) | 1,
        }
    }

    pub fn from_entropy() -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos() as u64;
        Self::new(nanos ^ (u64::from(std::process::id()) << 32))
    }

    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.state;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.state = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    pub fn unit(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }

    pub fn range(&mut self, lo: f64, hi: f64) -> f64 {
        if hi <= lo {
            lo
        } else {
            lo + (hi - lo) * self.unit()
        }
    }

    pub fn integer(&mut self, lo: u64, hi: u64) -> u64 {
        if hi <= lo {
            return lo;
        }
        lo + self.next_u64() % (hi - lo + 1)
    }

    pub fn chance(&mut self, probability: f64) -> bool {
        probability > 0.0 && (probability >= 1.0 || self.unit() < probability)
    }

    pub fn triangular(&mut self, lo: f64, hi: f64, mode: f64) -> f64 {
        if hi <= lo {
            return lo;
        }
        let c = ((mode - lo) / (hi - lo)).clamp(0.0, 1.0);
        let u = self.unit();
        if u < c {
            lo + ((hi - lo) * (mode - lo) * u).sqrt()
        } else {
            hi - ((hi - lo) * (hi - mode) * (1.0 - u)).sqrt()
        }
    }

    pub fn normal(&mut self, mean: f64, sigma: f64) -> f64 {
        let u1 = self.unit().max(1e-12);
        let u2 = self.unit();
        mean + sigma * (-2.0 * u1.ln()).sqrt() * (2.0 * std::f64::consts::PI * u2).cos()
    }

    pub fn gauss(&mut self) -> f64 {
        self.normal(0.0, 1.0)
    }

    pub fn lognormal(&mut self, mu: f64, sigma: f64) -> f64 {
        (mu + sigma * self.gauss()).exp()
    }

    pub fn draw(&mut self, lo: f64, hi: f64, tries: u32, mut f: impl FnMut(&mut Self) -> f64) -> f64 {
        for _ in 0..tries {
            let value = f(self);
            if value >= lo && value <= hi {
                return value;
            }
        }
        self.range(lo, hi)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Behavior {
    pub human: bool,
    pub like_probability: f64,
    pub like_second_tap_ms: [u64; 2],
    pub comments_probability: f64,
    pub comments_every_sec: u64,
    pub comments_open_wait_sec: [f64; 2],
    pub comment_scrolls: [u32; 2],
    pub comments_read_sec: [f64; 2],
    pub comments_close_wait_sec: [f64; 2],
    pub distract_probability: f64,
    pub distract_every_sec: u64,
    pub distract_sec: [f64; 2],
    pub deep_watch_every: [u32; 2],
    pub deep_watch_sec: u64,
    pub swipe_pause_sec: [f64; 2],
    pub quick_pause_sec: [f64; 2],
    pub watch_relevant: [u64; 2],
    pub watch_excluded: [u64; 2],
    pub watch_other: [u64; 2],
    pub watch_unknown: [u64; 2],
    pub likes_per_session: [u32; 2],
    pub like_min_watch_sec: f64,
    pub read_pause_mu_sec: f64,
    pub read_pause_sigma: f64,
    pub read_pause_min_sec: f64,
    pub read_pause_max_sec: f64,
    pub thumb_offset: f64,
}

impl Default for Behavior {
    fn default() -> Self {
        Self {
            human: false,
            like_probability: 0.25,
            like_second_tap_ms: [70, 155],
            comments_probability: 0.06,
            comments_every_sec: 240,
            comments_open_wait_sec: [1.2, 2.0],
            comment_scrolls: [1, 3],
            comments_read_sec: [1.6, 4.5],
            comments_close_wait_sec: [0.6, 1.2],
            distract_probability: 0.08,
            distract_every_sec: 420,
            distract_sec: [10.0, 40.0],
            deep_watch_every: [25, 35],
            deep_watch_sec: 25,
            swipe_pause_sec: [0.4, 1.1],
            quick_pause_sec: [0.05, 0.15],
            watch_relevant: [16, 30],
            watch_excluded: [1, 3],
            watch_other: [4, 7],
            watch_unknown: [8, 12],
            likes_per_session: [2, 4],
            like_min_watch_sec: 10.0,
            read_pause_mu_sec: 5.0,
            read_pause_sigma: 0.45,
            read_pause_min_sec: 1.5,
            read_pause_max_sec: 15.0,
            thumb_offset: 0.0,
        }
    }
}

impl Behavior {
    #[allow(dead_code)]
    pub fn human() -> Self {
        Self {
            human: true,
            ..Self::default()
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Interests {
    pub topics: String,
    pub excluded: String,
    pub languages: String,
    #[serde(default)]
    pub behavior: Behavior,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Config {
    pub platform: Platform,
    pub minutes: u32,
    pub preferences: Interests,
    /// Устаревшее поле для совместимости с сохранёнными заданиями и старыми
    /// вызывающими: уборка в конце сессии (закрыть приложение и заблокировать
    /// экран) теперь выполняется всегда и от этого поля не зависит.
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
    /// Что не удалось сделать при уборке в конце сессии (закрытие или блокировка).
    /// Уборка не меняет итог сессии.
    #[serde(default)]
    pub cleanup: String,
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
    #[serde(default)]
    pub likes: u32,
    #[serde(default)]
    pub comments: u32,
    #[serde(default)]
    pub distractions: u32,
    #[serde(default)]
    pub deep_watches: u32,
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

impl From<&crate::escape::Node> for Node {
    fn from(node: &crate::escape::Node) -> Self {
        Node {
            package: node.package.clone(),
            id: node.id.clone(),
            text: node.text.clone(),
            description: node.description.clone(),
            selected: node.selected,
            clickable: node.clickable,
        }
    }
}

/// Видна ли лента в дереве экрана, которое снял агент.
pub fn feed_visible(platform: Platform, nodes: &[crate::escape::Node]) -> bool {
    nodes
        .iter()
        .map(Node::from)
        .any(|node| node.package == platform.package() && feed_marker(platform, &node))
}

/// Селекторы экранов, которые нельзя нажимать: вход, оплата, публикация, редактор.
pub fn blocked_selectors(
    platform: Platform,
    nodes: &[crate::escape::Node],
) -> Vec<crate::scenario::Selector> {
    nodes
        .iter()
        .map(Node::from)
        .filter(|node| {
            BLOCKED_IDS.contains(&tail(&node.id))
                || platform.editor_ids().contains(&tail(&node.id))
                || exact_label(node, BLOCKED_TITLES)
        })
        .map(|node| crate::scenario::Selector {
            package: node.package,
            id: (!node.id.is_empty()).then_some(node.id),
            text: (!node.text.trim().is_empty()).then_some(node.text),
            contains: None,
            description: (!node.description.trim().is_empty()).then_some(node.description),
            description_contains: None,
            class_contains: None,
            clickable: None,
        })
        .collect()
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
    /// Экран убирает модель: она нажимает только закрывающие кнопки.
    Model,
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

fn halted_titles() -> Vec<&'static str> {
    [BLOCKED_TITLES, SHARE_TITLES, SEARCH_TITLES, PROFILE_TITLES]
        .into_iter()
        .flatten()
        .copied()
        .collect()
}

fn identify_view(platform: Platform, nodes: &[Node]) -> View<'_> {
    if matching_node(nodes, BLOCKED_IDS, BLOCKED_TITLES).is_some()
        || matching_node(nodes, platform.editor_ids(), &[]).is_some()
    {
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
        let mut deny_ids = [BLOCKED_IDS, platform.editor_ids()].concat();
        if swipe {
            deny_ids.extend(
                [SHARE_IDS, COMMENT_IDS, SEARCH_IDS, PROFILE_IDS]
                    .into_iter()
                    .flatten(),
            );
        }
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

/// Вердикт по ответу модели. Модель разбирает каждый ролик, и её точный
/// вердикт главный: локальная оценка по подписи остаётся только при ответе
/// `unknown` или без ответа. Ответ «экран вне ленты» сессию не останавливает:
/// вердикт остаётся локальным, а свайп делает локальная проверка и `feed_guard`
/// на телефоне.
fn use_review(local: Verdict, response: Option<VisionReview>, report: &mut Report) -> Verdict {
    match response {
        Some(review) if review.screen == VisionScreen::Other => {
            report.vision_vetoes += 1;
            local
        }
        Some(review) if review.screen == VisionScreen::Feed => {
            report.vision_checks += 1;
            if review.relevance == Verdict::Unknown {
                local
            } else {
                review.relevance
            }
        }
        _ => {
            report.vision_misses += 1;
            local
        }
    }
}

fn keywords(list: &str) -> impl Iterator<Item = String> + '_ {
    list.split(',')
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty())
}

const MIN_WORD: usize = 3;
const STEM_ENDINGS: &[&str] = &[
    "иями", "ами", "ями", "ому", "ему", "ого", "его", "ыми", "ими", "ов", "ев", "ей", "ой", "ый",
    "ая", "ое", "ые", "ий", "ья", "ую", "юю", "ых", "их", "ам", "ям", "ах", "ях", "ом", "ем",
    "ет", "ит", "ут", "ют", "ат", "ят", "ла", "ло", "ли", "ть", "а", "я", "ы", "и", "у", "ю",
    "е", "о", "ь", "й",
];

fn words_of(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(|word| word.to_lowercase())
        .collect()
}

fn stem(word: &str) -> &str {
    let length = word.chars().count();
    for ending in STEM_ENDINGS {
        if word.ends_with(ending)
            && length.saturating_sub(ending.chars().count()) >= MIN_WORD
        {
            return &word[..word.len() - ending.len()];
        }
    }
    word
}

fn text_stems(lower: &str) -> Vec<String> {
    words_of(lower)
        .into_iter()
        .filter(|word| word.chars().count() >= MIN_WORD)
        .map(|word| stem(&word).to_string())
        .collect()
}

fn keyword_matches(entry: &str, lower_text: &str, stems: &[String]) -> bool {
    let entry = entry.trim().to_lowercase();
    if entry.is_empty() {
        return false;
    }
    let words: Vec<String> = words_of(&entry)
        .into_iter()
        .filter(|word| word.chars().count() >= MIN_WORD)
        .collect();
    if words.is_empty() {
        return lower_text.contains(&entry);
    }
    for word in words {
        let root = stem(&word);
        let root_len = root.chars().count();
        for candidate in stems {
            let candidate_len = candidate.chars().count();
            let (short, long, short_len, long_len) = if root_len <= candidate_len {
                (root, candidate.as_str(), root_len, candidate_len)
            } else {
                (candidate.as_str(), root, candidate_len, root_len)
            };
            if long.starts_with(short) && long_len - short_len <= 1 {
                return true;
            }
        }
    }
    false
}

const AD_WORDS: &[&str] = &[
    "реклама",
    "рекламное",
    "рекламный",
    "рекламная",
    "спонсор",
    "спонсорский",
    "спонсировано",
    "промокод",
    "промо",
    "ad",
    "ads",
    "advert",
    "advertisement",
    "advertising",
    "sponsored",
    "sponsor",
    "promo",
    "promoted",
    "anuncio",
    "publicidad",
    "patrocinado",
    "sponsorizzato",
    "werbung",
    "gesponsert",
    "sponsorisé",
    "sponsorisée",
];

fn has_any(tokens: &[String], list: &[&str]) -> bool {
    tokens
        .iter()
        .any(|token| list.contains(&token.as_str()))
}

fn looks_like_ad(lower: &str) -> bool {
    let tokens = words_of(lower);
    if has_any(&tokens, AD_WORDS) {
        return true;
    }
    lower.contains("на правах рекламы") || lower.contains("sponsored by")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LangSpec {
    Cyrillic,
    Latin,
    Code(&'static str),
}

fn language_specs(list: &str) -> Vec<LangSpec> {
    let mut specs = Vec::new();
    for item in list.split(',') {
        let item = item.trim().to_lowercase();
        if item.is_empty() {
            continue;
        }
        let spec = match item.as_str() {
            "кириллица" | "cyrillic" | "kyrillisch" => LangSpec::Cyrillic,
            "латиница" | "latin" => LangSpec::Latin,
            "ru" | "рус" | "русский" | "russian" => LangSpec::Code("ru"),
            "uk" | "укр" | "украинский" | "ukrainian" => LangSpec::Code("uk"),
            "en" | "англ" | "английский" | "english" => LangSpec::Code("en"),
            "es" | "исп" | "испанский" | "spanish" | "español" | "espanol" => {
                LangSpec::Code("es")
            }
            "de" | "нем" | "немецкий" | "german" | "deutsch" => LangSpec::Code("de"),
            "fr" | "фр" | "французский" | "french" | "français" | "francais" => {
                LangSpec::Code("fr")
            }
            "pt" | "порт" | "португальский" | "portuguese" => LangSpec::Code("pt"),
            "it" | "итал" | "итальянский" | "italian" => LangSpec::Code("it"),
            "tr" | "тур" | "турецкий" | "turkish" => LangSpec::Code("tr"),
            "ar" | "арабский" | "arabic" => LangSpec::Code("ar"),
            "zh" | "китайский" | "chinese" => LangSpec::Code("zh"),
            "ko" | "корейский" | "korean" => LangSpec::Code("ko"),
            "ja" | "японский" | "japanese" => LangSpec::Code("ja"),
            _ => LangSpec::Code("?"),
        };
        specs.push(spec);
    }
    specs
}

fn has_cyrillic(lower: &str) -> bool {
    lower
        .chars()
        .any(|c| matches!(c, '\u{0400}'..='\u{04FF}'))
}

fn has_latin(lower: &str) -> bool {
    lower
        .chars()
        .any(|c| c.is_ascii_alphabetic() || matches!(c, '\u{00C0}'..='\u{024F}'))
}

fn detected_languages(lower: &str) -> Vec<&'static str> {
    let tokens = words_of(lower);
    let mut langs: Vec<&'static str> = Vec::new();
    if has_cyrillic(lower) {
        let ukrainian = lower
            .chars()
            .any(|c| matches!(c, 'і' | 'ї' | 'є' | 'ґ'));
        if ukrainian {
            langs.push("uk");
        }
        if !ukrainian || lower.chars().any(|c| matches!(c, 'ы' | 'э' | 'ъ')) {
            langs.push("ru");
        }
    }
    if has_latin(lower) {
        let mut latin: Vec<&'static str> = Vec::new();
        if lower.contains('ñ')
            || lower.contains('¿')
            || lower.contains('¡')
            || has_any(
                &tokens,
                &[
                    "el", "la", "los", "las", "que", "por", "para", "con", "una", "hola",
                    "gracias", "pero", "como", "muy", "está", "este", "esta", "son", "del",
                    "al",
                ],
            )
        {
            latin.push("es");
        }
        if !latin.contains(&"es")
            && has_any(
                &tokens,
                &[
                    "the", "and", "you", "this", "that", "with", "for", "not", "are", "but",
                    "have", "from", "what", "your", "just", "like", "they", "will",
                ],
            )
        {
            latin.push("en");
        }
        if lower.contains('ß')
            || has_any(
                &tokens,
                &[
                    "der", "die", "das", "und", "nicht", "mit", "für", "ist", "ein", "eine",
                    "ich", "du", "wir", "auf", "den", "dem",
                ],
            )
        {
            latin.push("de");
        }
        if has_any(
            &tokens,
            &[
                "les", "des", "est", "une", "pour", "dans", "avec", "qui", "pas", "vous",
                "nous", "sur", "mais", "cette", "sont",
            ],
        ) {
            latin.push("fr");
        }
        if lower.contains('ã')
            || lower.contains('õ')
            || has_any(
                &tokens,
                &[
                    "não", "uma", "com", "muito", "você", "estão", "pelo", "pela", "mas",
                    "seu", "sua",
                ],
            )
        {
            latin.push("pt");
        }
        if has_any(
            &tokens,
            &[
                "che", "non", "per", "sono", "gli", "della", "questo", "questa", "anche",
                "molto",
            ],
        ) {
            latin.push("it");
        }
        if lower.contains('ğ')
            || lower.contains('ş')
            || has_any(&tokens, &["bir", "ve", "bu", "için", "ile", "çok", "ama", "daha", "gibi"])
        {
            latin.push("tr");
        }
        if latin.is_empty() {
            latin.push("en");
        }
        for lang in latin {
            if !langs.contains(&lang) {
                langs.push(lang);
            }
        }
    }
    if lower.chars().any(|c| matches!(c, '\u{4E00}'..='\u{9FFF}' | '\u{3040}'..='\u{30FF}')) {
        langs.push("zh");
    }
    if lower.chars().any(|c| matches!(c, '\u{AC00}'..='\u{D7AF}')) {
        langs.push("ko");
    }
    if lower.chars().any(|c| matches!(c, '\u{0600}'..='\u{06FF}')) {
        langs.push("ar");
    }
    langs
}

fn language_matches(lower: &str, specs: &[LangSpec]) -> bool {
    if specs.is_empty() {
        return true;
    }
    let detected = detected_languages(lower);
    specs.iter().any(|spec| match spec {
        LangSpec::Cyrillic => has_cyrillic(lower),
        LangSpec::Latin => has_latin(lower),
        LangSpec::Code(code) => detected.contains(code),
    })
}

#[derive(Clone, Debug)]
pub struct Classification {
    pub verdict: Verdict,
    #[allow(dead_code)]
    pub ad: bool,
    pub topic_matched: Option<bool>,
    pub language_matched: Option<bool>,
}

impl Default for Classification {
    fn default() -> Self {
        Self {
            verdict: Verdict::Unknown,
            ad: false,
            topic_matched: None,
            language_matched: None,
        }
    }
}

pub fn classify_detailed(text: &str, prefs: &Interests) -> Classification {
    if text.trim().is_empty() {
        return Classification::default();
    }
    let lower = text.to_lowercase();
    let stems = text_stems(&lower);
    if looks_like_ad(&lower) {
        return Classification {
            verdict: Verdict::Excluded,
            ad: true,
            ..Default::default()
        };
    }
    if keywords(&prefs.excluded).any(|word| keyword_matches(&word, &lower, &stems)) {
        return Classification {
            verdict: Verdict::Excluded,
            ..Default::default()
        };
    }
    let topic_words: Vec<String> = keywords(&prefs.topics).collect();
    let topic_matched = if topic_words.is_empty() {
        None
    } else {
        let hit = topic_words
            .iter()
            .any(|word| keyword_matches(word, &lower, &stems));
        if !hit {
            return Classification {
                verdict: Verdict::Other,
                topic_matched: Some(false),
                ..Default::default()
            };
        }
        Some(true)
    };
    let specs = language_specs(&prefs.languages);
    if specs.is_empty() {
        return Classification {
            verdict: Verdict::Relevant,
            topic_matched,
            ..Default::default()
        };
    }
    if language_matches(&lower, &specs) {
        Classification {
            verdict: Verdict::Relevant,
            topic_matched,
            language_matched: Some(true),
            ..Default::default()
        }
    } else {
        Classification {
            verdict: Verdict::Unknown,
            topic_matched,
            language_matched: Some(false),
            ..Default::default()
        }
    }
}

#[allow(dead_code)]
fn classify(text: &str, prefs: &Interests) -> Verdict {
    classify_detailed(text, prefs).verdict
}

fn legacy_watch_seconds(verdict: Verdict) -> u64 {
    match verdict {
        Verdict::Relevant => 16,
        Verdict::Excluded => 2,
        Verdict::Other => 6,
        Verdict::Unknown => 8,
    }
}

pub fn watch_seconds(verdict: Verdict, behavior: &Behavior, rng: &mut Rng) -> u64 {
    let [lo, hi] = match verdict {
        Verdict::Relevant => behavior.watch_relevant,
        Verdict::Excluded => behavior.watch_excluded,
        Verdict::Other => behavior.watch_other,
        Verdict::Unknown => behavior.watch_unknown,
    };
    let (lo, hi) = if hi < lo { (hi, lo) } else { (lo, hi) };
    rng.integer(lo, hi)
}

fn dwell(rng: &mut Rng) -> f64 {
    rng.lognormal(1.4, 0.85).clamp(1.5, 20.0)
}

fn daypart(hour: f64) -> f64 {
    1.0 + 0.22 * (2.0 * std::f64::consts::PI * (hour - 22.5) / 24.0).cos()
}

fn drift(mood: f64, rng: &mut Rng) -> f64 {
    const STEP: f64 = 0.20;
    const PULL: f64 = 0.10;
    const LO: f64 = 0.40;
    const HI: f64 = 2.5;
    let spread = STEP * STEP / (1.0 - (1.0 - PULL) * (1.0 - PULL));
    let center = -0.5 * spread;
    let base = if mood > 0.0 { mood.ln() } else { 0.0 };
    for _ in 0..24 {
        let value = (center + (1.0 - PULL) * (base - center) + rng.gauss() * STEP).exp();
        if (LO..=HI).contains(&value) {
            return value;
        }
    }
    1.0
}

fn deep_watch_gap(rng: &mut Rng, span: [u32; 2], daypart_value: f64) -> u32 {
    let (low, high) = if span[1] < span[0] {
        (span[1], span[0])
    } else {
        (span[0], span[1])
    };
    if low == 0 || high == 0 {
        return 0;
    }
    let mut gap = rng.integer(u64::from(low), u64::from(high)) as f64;
    if daypart_value > 0.0 {
        gap = (gap / daypart_value).round();
    }
    let gap = gap.max(2.0);
    if gap > f64::from(u32::MAX) {
        u32::MAX
    } else {
        gap as u32
    }
}

fn gamma_sample(rng: &mut Rng, shape: f64) -> f64 {
    let d = shape - 1.0 / 3.0;
    let c = 1.0 / (9.0 * d).sqrt();
    loop {
        let x = rng.normal(0.0, 1.0);
        let v = (1.0 + c * x).powi(3);
        if v <= 0.0 {
            continue;
        }
        let u = rng.unit();
        if u < 1.0 - 0.0331 * x.powi(4)
            || u.ln() < 0.5 * x * x + d * (1.0 - v + v.ln())
        {
            return d * v;
        }
    }
}

fn beta_sample(rng: &mut Rng, alpha: f64, beta: f64) -> f64 {
    let x = gamma_sample(rng, alpha);
    let y = gamma_sample(rng, beta);
    if x + y > 0.0 {
        (x / (x + y)).clamp(0.0, 1.0)
    } else {
        0.5
    }
}

fn like_moment(rng: &mut Rng) -> f64 {
    if rng.chance(0.22) {
        beta_sample(rng, 1.3, 3.2)
    } else {
        beta_sample(rng, 2.8, 1.7)
    }
}

fn like_probability(classification: &Classification, verdict: Verdict, behavior: &Behavior) -> f64 {
    let base = behavior.like_probability.clamp(0.0, 0.6);
    match verdict {
        Verdict::Relevant => base,
        Verdict::Unknown if classification.topic_matched == Some(true) => base * 0.5,
        _ => 0.0,
    }
}

/// Пауза «прочтения» на экране чтения: логнормальное распределение,
/// ограниченное сверху и снизу, чтобы сессия не замирала и не летела.
fn read_pause(rng: &mut Rng, behavior: &Behavior) -> f64 {
    if behavior.read_pause_mu_sec <= 0.0 || behavior.read_pause_max_sec <= 0.0 {
        return 0.0;
    }
    let mu = behavior.read_pause_mu_sec.max(0.5).ln();
    let sigma = behavior.read_pause_sigma.clamp(0.05, 1.5);
    let lo = behavior.read_pause_min_sec.max(0.0);
    let hi = behavior.read_pause_max_sec.max(lo);
    rng.draw(lo, hi, 12, |rng| rng.lognormal(mu, sigma))
}

/// Момент лайка внутри просмотра: бюджет сессии, запрет подряд и минимальный досмотр.
fn planned_like(
    rng: &mut Rng,
    behavior: &Behavior,
    budget: u32,
    liked_previous: bool,
    watch_f: f64,
    eligible: bool,
) -> Option<f64> {
    let min_watch = behavior.like_min_watch_sec.max(0.0);
    if budget == 0 || liked_previous || !eligible || watch_f < min_watch {
        return None;
    }
    Some((like_moment(rng) * watch_f).max(min_watch))
}

fn like_point(rng: &mut Rng, behavior: &Behavior) -> (u32, u32) {
    let center = (0.47 + behavior.thumb_offset).clamp(0.2, 0.75);
    let x = rng.draw(0.18, 0.74, 24, |rng| rng.normal(center, 0.09));
    let y = rng.draw(0.30, 0.68, 24, |rng| rng.normal(0.52, 0.07));
    (
        (x * 10000.0).round().clamp(0.0, 10000.0) as u32,
        (y * 10000.0).round().clamp(0.0, 10000.0) as u32,
    )
}

fn like_gap_ms(rng: &mut Rng, behavior: &Behavior) -> u64 {
    let [first, second] = behavior.like_second_tap_ms;
    let (lo, hi) = if second < first { (second, first) } else { (first, second) };
    rng.draw(lo as f64, hi as f64, 24, |rng| rng.normal(105.0, 22.0))
        .round() as u64
}

fn like_taps(rng: &mut Rng, behavior: &Behavior) -> ((u32, u32), (u32, u32), u64) {
    let (x, y) = like_point(rng, behavior);
    let gap = like_gap_ms(rng, behavior);
    let x2 = (f64::from(x) + rng.normal(0.0, 80.0).round()).clamp(0.0, 10000.0) as u32;
    let y2 = (f64::from(y) + rng.normal(0.0, 70.0).round()).clamp(0.0, 10000.0) as u32;
    ((x, y), (x2, y2), gap)
}

fn distraction_seconds(since_last: Duration, behavior: &Behavior, rng: &mut Rng) -> Option<f64> {
    if since_last < Duration::from_secs(behavior.distract_every_sec) {
        return None;
    }
    if !rng.chance(behavior.distract_probability) {
        return None;
    }
    let [lo, hi] = behavior.distract_sec;
    Some(rng.range(lo.min(hi), hi.max(lo)))
}

fn comment_button<'a>(platform: Platform, nodes: &'a [Node]) -> Option<&'a Node> {
    const LABELS: &[&str] = &[
        "comments",
        "comment",
        "комментарии",
        "комментарий",
        "comentarios",
        "comentar",
        "kommentare",
    ];
    let mut fallback = None;
    for node in nodes.iter().filter(|node| node.package == platform.package()) {
        let id = node.id.to_lowercase();
        let tail_id = id.rsplit('/').next().unwrap_or("");
        let by_id = tail_id.contains("comment") && !COMMENT_IDS.contains(&tail_id);
        let labels = [
            node.text.trim().to_lowercase(),
            node.description.trim().to_lowercase(),
        ];
        let by_label = labels.iter().any(|label| {
            !label.is_empty()
                && LABELS.iter().any(|wanted| {
                    label == wanted
                        || [" ", ".", ",", ":", "("]
                            .iter()
                            .any(|sep| label.starts_with(&format!("{wanted}{sep}")))
                })
        });
        if !(by_id || by_label) {
            continue;
        }
        if node.clickable {
            return Some(node);
        }
        if fallback.is_none() {
            fallback = Some(node);
        }
    }
    fallback
}

fn comment_selector(platform: Platform, node: &Node) -> serde_json::Value {
    let mut selector = serde_json::json!({"package": platform.package()});
    if !node.id.is_empty() {
        selector["id"] = node.id.clone().into();
    }
    let label = if !node.text.trim().is_empty() {
        node.text.trim()
    } else {
        node.description.trim()
    };
    if !label.is_empty() {
        selector["text"] = label.to_string().into();
    }
    if node.clickable {
        selector["clickable"] = true.into();
    }
    selector
}

fn comment_scroll_geometry(rng: &mut Rng, behavior: &Behavior) -> (u32, u32, u32) {
    let center = (5000.0 + behavior.thumb_offset * 10000.0).clamp(2500.0, 7500.0);
    let x = rng.draw(2500.0, 7500.0, 24, |rng| rng.normal(center, 1000.0));
    let y1 = rng.draw(5800.0, 8000.0, 24, |rng| rng.normal(7000.0, 500.0));
    let fraction = rng.draw(0.10, 0.38, 24, |rng| rng.lognormal(-1.5, 0.45));
    let length = (fraction * 10000.0).round().max(500.0);
    (
        (x + rng.normal(0.0, x * 0.04)).clamp(0.0, 10000.0) as u32,
        y1.clamp(0.0, 10000.0) as u32,
        (length.min(3800.0)) as u32,
    )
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

    fn pause_secs(&self, seconds: f64) -> Result<(), Error> {
        if !seconds.is_finite() || seconds <= 0.0 {
            return self.guard();
        }
        self.pause(Duration::from_secs_f64(seconds.min(86_400.0)))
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

/// Дерево экрана без проверки, что открыто именно приложение ленты: после
/// «назад» на экране может быть рабочий стол или системное окно.
fn read_any(
    platform: Platform,
    send: &mut impl FnMut(&str) -> Result<String, Error>,
) -> Result<Vec<Node>, Error> {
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

/// Умеет ли агент на телефоне закрывать приложение командой `close <package>`.
/// `features` — ответ агента на команду `features` (список через запятую).
/// Понимает признак `close` и его версионные варианты `close_*`.
pub(crate) fn agent_has_close(features: &str) -> bool {
    features.split(',').any(|feature| {
        let feature = feature.trim();
        feature == "close" || feature.starts_with("close_")
    })
}

/// Отдаёт ли агент полное дерево окон: без него мини-окно не закрыть.
fn agent_has_full_tree(features: &str) -> bool {
    features
        .split(',')
        .any(|feature| feature.trim() == "tree_full_v1")
}

/// Уборка в конце сессии: убрать приложение площадки из памяти и погасить
/// экран. Ошибки уборки только записываются в отчёт и не роняют сессию.
fn finish_session(
    platform: Platform,
    send: &mut impl FnMut(&str) -> Result<String, Error>,
    report: &mut Report,
) {
    let features = send("features").unwrap_or_default();
    if !crate::escape::forget_app(
        platform.package(),
        agent_has_close(&features),
        agent_has_full_tree(&features),
        send,
    ) {
        report.cleanup = "Приложение не убрано из памяти".into();
    }
    if let Err(error) = send("lock") {
        if !report.cleanup.is_empty() {
            report.cleanup.push_str("; ");
        }
        report.cleanup.push_str(&format!("Экран не заблокирован: {error}"));
    }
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

/// Лесенка для экрана, который не распознан или закрыт помехой: модель
/// закрывает то, что мешает, затем перезапуск приложения и только потом
/// «назад». На экранах входа, оплаты и публикации «назад» при включённой
/// защите ленты не нажимается: их убирает перезапуск.
fn recover_unknown(
    config: &Config,
    guarded: bool,
    blocked: bool,
    report: &mut Report,
    mut settle: impl FnMut(Duration) -> Result<bool, Error>,
    send: &mut impl FnMut(&str) -> Result<String, Error>,
    rescue: &mut dyn FnMut(&Config) -> Result<bool, Error>,
) -> Result<Option<Vec<Node>>, Error> {
    let platform = config.platform;
    let methods: &[Method] = if blocked && guarded {
        &[Method::Reopen, Method::Model]
    } else if blocked {
        &[Method::Reopen, Method::Model, Method::Back, Method::BackTwice]
    } else {
        &[Method::Model, Method::Reopen, Method::Back, Method::BackTwice]
    };
    for &method in methods {
        if !settle(Duration::ZERO)? {
            return Ok(None);
        }
        let performed = match method {
            Method::Back => {
                send("back")?;
                true
            }
            Method::BackTwice => {
                send("back")?;
                if !settle(Duration::from_millis(800))? {
                    return Ok(None);
                }
                send("back")?;
                true
            }
            Method::Reopen => {
                // Приложение убирается из памяти целиком: иначе оно вернётся
                // в том же мини-окне.
                let features = send("features").unwrap_or_default();
                let _ = crate::escape::forget_app(
                    platform.package(),
                    agent_has_close(&features),
                    agent_has_full_tree(&features),
                    send,
                );
                if !settle(Duration::from_millis(1000))? {
                    return Ok(None);
                }
                send(&format!("open {}", platform.package()))?;
                true
            }
            Method::Model => rescue(config)?,
            Method::Tab => false,
        };
        if !performed {
            continue;
        }
        report.recovery_attempts += 1;
        if !settle(Duration::from_millis(1200))? {
            return Ok(None);
        }
        let mut nodes = read_any(platform, send)?;
        if method == Method::Reopen
            && matches!(identify_view(platform, &nodes), View::Unknown)
            && select_tab(platform, &nodes, send)?
        {
            report.recovery_attempts += 1;
            if !settle(Duration::from_millis(1200))? {
                return Ok(None);
            }
            nodes = read_any(platform, send)?;
        }
        if matches!(identify_view(platform, &nodes), View::Feed(_)) {
            report.recoveries += 1;
            return Ok(Some(nodes));
        }
    }
    Err("Не удалось вернуться в ленту. Сессия остановлена".into())
}

fn confirm_feed(
    session: &Session<'_, impl Fn() -> bool>,
    known: &History,
    report: &mut Report,
    mut send: impl FnMut(&str) -> Result<String, Error>,
    rescue: &mut dyn FnMut(&Config) -> Result<bool, Error>,
) -> Result<Option<(Vec<Node>, bool)>, Error> {
    session.guard()?;
    let platform = session.config.platform;
    let mut settle = |delay: Duration| -> Result<bool, Error> {
        session.pause(delay)?;
        Ok(!session.elapsed())
    };
    let mut nodes = match read_nodes(platform, &mut send) {
        Ok(nodes) => nodes,
        Err(error) => {
            if !session.config.recover {
                return Err(error);
            }
            let text = error.to_string();
            if text.contains("Экран выключен") {
                send("unlock-swipe")?;
                if !settle(Duration::from_millis(1200))? {
                    return Ok(None);
                }
            } else if !text.contains("другая программа") {
                return Err(error);
            }
            return recover_unknown(
                session.config,
                session.guarded,
                false,
                report,
                &mut settle,
                &mut send,
                rescue,
            )
            .map(|result| result.map(|nodes| (nodes, true)));
        }
    };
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
    nodes = match read_nodes(platform, &mut send) {
        Ok(nodes) => nodes,
        Err(error) => {
            if !error.to_string().contains("другая программа") {
                return Err(error);
            }
            return recover_unknown(
                session.config,
                session.guarded,
                false,
                report,
                &mut settle,
                &mut send,
                rescue,
            )
            .map(|result| result.map(|nodes| (nodes, true)));
        }
    };
    let (blocked, kind) = match identify_view(platform, &nodes) {
        View::Feed(_) => return Ok(Some((nodes, true))),
        View::Obstructed(kind, _) => (false, Some(kind)),
        View::Blocked => (true, None),
        View::Unknown => (false, None),
    };
    if let Some(kind) = kind {
        let settled = recover_screen(
            session.config,
            session.guarded,
            kind,
            nodes,
            known,
            report,
            &mut settle,
            &mut send,
        );
        if let Ok(result) = settled {
            return Ok(result.map(|nodes| (nodes, true)));
        }
    }
    recover_unknown(
        session.config,
        session.guarded,
        blocked || kind.is_some(),
        report,
        &mut settle,
        &mut send,
        rescue,
    )
    .map(|result| result.map(|nodes| (nodes, true)))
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

fn send_like<F: Fn() -> bool>(
    session: &Session<'_, F>,
    behavior: &Behavior,
    rng: &mut Rng,
    send: &mut impl FnMut(&str) -> Result<String, Error>,
) -> Result<(), Error> {
    session.guard()?;
    let ((x1, y1), (x2, y2), gap) = like_taps(rng, behavior);
    send(&format!("tap {x1} {y1}"))?;
    session.pause(Duration::from_millis(gap))?;
    session.guard()?;
    send(&format!("tap {x2} {y2}"))?;
    Ok(())
}

fn like_current<F: Fn() -> bool>(
    session: &Session<'_, F>,
    behavior: &Behavior,
    rng: &mut Rng,
    send: &mut impl FnMut(&str) -> Result<String, Error>,
) -> Result<bool, Error> {
    let platform = session.config.platform;
    let Ok(nodes) = read_nodes(platform, send) else {
        return Ok(false);
    };
    if !matches!(identify_view(platform, &nodes), View::Feed(_)) {
        return Ok(false);
    }
    send_like(session, behavior, rng, send)?;
    Ok(true)
}

fn maybe_comments<F: Fn() -> bool>(
    session: &Session<'_, F>,
    platform: Platform,
    nodes: &[Node],
    behavior: &Behavior,
    rng: &mut Rng,
    send: &mut impl FnMut(&str) -> Result<String, Error>,
) -> Result<bool, Error> {
    let Some(button) = comment_button(platform, nodes) else {
        return Ok(false);
    };
    let selector = comment_selector(platform, button);
    if send(&format!("click {selector}")).is_err() {
        return Ok(false);
    }
    let [open_lo, open_hi] = behavior.comments_open_wait_sec;
    session.pause_secs(rng.range(open_lo.min(open_hi), open_hi.max(open_lo)))?;
    if session.elapsed() {
        return Ok(false);
    }
    let opened = match read_nodes(platform, send) {
        Ok(current) => matches!(
            identify_view(platform, &current),
            View::Obstructed(Obstruction::Comments, _)
        ),
        Err(_) => false,
    };
    if !opened {
        return Ok(false);
    }
    let [scroll_lo, scroll_hi] = behavior.comment_scrolls;
    let (scroll_lo, scroll_hi) = if scroll_hi < scroll_lo {
        (scroll_hi, scroll_lo)
    } else {
        (scroll_lo, scroll_hi)
    };
    let reads = rng
        .integer(u64::from(scroll_lo), u64::from(scroll_hi))
        .max(1) as u32;
    for _ in 0..reads {
        session.guard()?;
        if session.elapsed() {
            break;
        }
        let (x, y1, length) = comment_scroll_geometry(rng, behavior);
        let y2 = y1.saturating_sub(length);
        let _ = send(&format!("swipe {x} {y1} {x} {y2}"));
        let [read_lo, read_hi] = behavior.comments_read_sec;
        session.pause_secs(rng.range(read_lo.min(read_hi), read_hi.max(read_lo)))?;
    }
    session.guard()?;
    let _ = send("back");
    let [close_lo, close_hi] = behavior.comments_close_wait_sec;
    session.pause_secs(rng.range(close_lo.min(close_hi), close_hi.max(close_lo)))?;
    Ok(true)
}

#[allow(dead_code)]
pub fn run(
    config: &Config,
    stop: impl Fn() -> bool,
    progress: impl FnMut(&Report),
    send: impl FnMut(&str) -> Result<String, Error>,
    known: &History,
    guarded: bool,
    judge: impl FnMut(&Config, &str) -> Result<Option<VisionReview>, Error>,
    record: impl FnMut(&Config, &str) -> Result<bool, Error>,
) -> Report {
    let mut rng = Rng::from_entropy();
    run_seeded(
        config, stop, progress, send, known, guarded, judge, record, &mut rng,
    )
}

/// Сессия с заданным сидом: одинаковый сид даёт одинаковое поведение.
/// Без сида случайность берётся из системы, как раньше.
#[allow(clippy::too_many_arguments)]
pub fn run_with_seed(
    config: &Config,
    seed: Option<u64>,
    stop: impl Fn() -> bool,
    progress: impl FnMut(&Report),
    send: impl FnMut(&str) -> Result<String, Error>,
    known: &History,
    guarded: bool,
    judge: impl FnMut(&Config, &str) -> Result<Option<VisionReview>, Error>,
    record: impl FnMut(&Config, &str) -> Result<bool, Error>,
) -> Report {
    let mut rng = match seed {
        Some(seed) => Rng::new(seed),
        None => Rng::from_entropy(),
    };
    run_seeded(
        config, stop, progress, send, known, guarded, judge, record, &mut rng,
    )
}

/// Сессия с моделью на случай нераспознанного или закрытого помехой экрана:
/// `rescue` вызывается на таком экране и возвращает, видна ли лента снова.
#[allow(clippy::too_many_arguments)]
pub fn run_with_seed_and_rescue(
    config: &Config,
    seed: Option<u64>,
    stop: impl Fn() -> bool,
    progress: impl FnMut(&Report),
    send: impl FnMut(&str) -> Result<String, Error>,
    known: &History,
    guarded: bool,
    judge: impl FnMut(&Config, &str) -> Result<Option<VisionReview>, Error>,
    record: impl FnMut(&Config, &str) -> Result<bool, Error>,
    rescue: impl FnMut(&Config) -> Result<bool, Error>,
) -> Report {
    let mut rng = match seed {
        Some(seed) => Rng::new(seed),
        None => Rng::from_entropy(),
    };
    let mut rescue = rescue;
    run_seeded_rescue(
        config, stop, progress, send, known, guarded, judge, record, &mut rescue, &mut rng,
    )
}

fn run_seeded(
    config: &Config,
    stop: impl Fn() -> bool,
    progress: impl FnMut(&Report),
    send: impl FnMut(&str) -> Result<String, Error>,
    known: &History,
    guarded: bool,
    judge: impl FnMut(&Config, &str) -> Result<Option<VisionReview>, Error>,
    record: impl FnMut(&Config, &str) -> Result<bool, Error>,
    rng: &mut Rng,
) -> Report {
    run_seeded_rescue(
        config,
        stop,
        progress,
        send,
        known,
        guarded,
        judge,
        record,
        &mut |_: &Config| Ok(false),
        rng,
    )
}

#[allow(clippy::too_many_arguments)]
fn run_seeded_rescue(
    config: &Config,
    stop: impl Fn() -> bool,
    mut progress: impl FnMut(&Report),
    mut send: impl FnMut(&str) -> Result<String, Error>,
    known: &History,
    guarded: bool,
    mut judge: impl FnMut(&Config, &str) -> Result<Option<VisionReview>, Error>,
    mut record: impl FnMut(&Config, &str) -> Result<bool, Error>,
    rescue: &mut dyn FnMut(&Config) -> Result<bool, Error>,
    rng: &mut Rng,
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
        let behavior = &config.preferences.behavior;
        let human = behavior.human;
        let session_daypart = if human {
            let now = chrono::Local::now();
            daypart(f64::from(now.hour()) + f64::from(now.minute()) / 60.0)
        } else {
            1.0
        };
        let mut mood = 1.0;
        let mut watched: u32 = 0;
        let mut like_budget = if human {
            let [first, second] = behavior.likes_per_session;
            let (lo, hi) = if second < first {
                (first, second)
            } else {
                (first, second)
            };
            rng.integer(u64::from(lo), u64::from(hi)) as u32
        } else {
            0
        };
        let mut liked_previous = false;
        let mut next_deep = if human {
            let gap = deep_watch_gap(rng, behavior.deep_watch_every, session_daypart);
            if gap == 0 {
                u32::MAX
            } else {
                gap
            }
        } else {
            u32::MAX
        };
        let mut last_comments_at = start;
        let mut last_distraction_at = start;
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
        if human {
            session.pause_secs(read_pause(rng, behavior))?;
        }
        let mut interrupted = 0;
        while !session.elapsed() {
            let Some((nodes, restored)) =
                confirm_feed(&session, known, &mut report, &mut send, rescue)?
            else {
                break;
            };
            interrupted = if restored { interrupted + 1 } else { 0 };
            if interrupted > 8 {
                return Err("Лента снова прерывается. Сессия остановлена".into());
            }
            let analysis_start = Instant::now();
            let caption = caption_text(platform, &nodes);
            let detailed = classify_detailed(&caption, &config.preferences);
            let local = detailed.verdict;
            // Модель отвечает на каждый ролик, включая локально исключённые.
            let verdict = if config.vision && !config.background {
                let review = judge(config, &caption).unwrap_or_default();
                session.guard()?;
                use_review(local, review, &mut report)
            } else {
                local
            };

            report.samples += 1;
            match verdict {
                Verdict::Relevant => report.relevant += 1,
                Verdict::Excluded => report.excluded += 1,
                Verdict::Other => report.other += 1,
                Verdict::Unknown => report.unknown += 1,
            }
            progress(&report);
            let mut quick_swipe = false;
            if human {
                let mut watch_f = watch_seconds(verdict, behavior, rng) as f64;
                if watched >= next_deep && verdict != Verdict::Excluded {
                    watch_f = watch_f.max(behavior.deep_watch_sec as f64);
                    report.deep_watches += 1;
                    let gap = deep_watch_gap(rng, behavior.deep_watch_every, session_daypart);
                    next_deep = if gap == 0 {
                        u32::MAX
                    } else {
                        watched.saturating_add(gap)
                    };
                }
                if verdict == Verdict::Relevant && behavior.watch_relevant[1] > 0 {
                    watch_f = watch_f.max(dwell(rng));
                }
                let cap = behavior.deep_watch_sec.max(20) as f64;
                watch_f = (watch_f * mood * session_daypart).clamp(0.0, cap);
                quick_swipe = verdict == Verdict::Excluded;
                let mut liked_this = false;
                let like_at = planned_like(
                    rng,
                    behavior,
                    like_budget,
                    liked_previous,
                    watch_f,
                    like_probability(&detailed, verdict, behavior) > 0.0,
                );
                let elapsed = analysis_start.elapsed().as_secs_f64();
                let mut remaining = (watch_f - elapsed).max(0.0);
                if let Some(at) = like_at {
                    let until_like = (at - elapsed).max(0.0);
                    if until_like <= remaining {
                        session.pause_secs(until_like)?;
                        if session.elapsed() {
                            break;
                        }
                        remaining -= until_like;
                        if like_current(&session, behavior, rng, &mut send)? {
                            report.likes += 1;
                            like_budget = like_budget.saturating_sub(1);
                            liked_this = true;
                        }
                    }
                }
                session.pause_secs(remaining)?;
                liked_previous = liked_this;
            } else {
                let seconds = legacy_watch_seconds(verdict);
                session.pause(Duration::from_secs(seconds).saturating_sub(analysis_start.elapsed()))?;
            }
            if session.elapsed() {
                break;
            }
            if human
                && verdict == Verdict::Relevant
                && detailed.language_matched != Some(false)
                && last_comments_at.elapsed() >= Duration::from_secs(behavior.comments_every_sec)
                && rng.chance(behavior.comments_probability)
            {
                if maybe_comments(&session, platform, &nodes, behavior, rng, &mut send)? {
                    report.comments += 1;
                }
                last_comments_at = Instant::now();
                session.pause_secs(read_pause(rng, behavior))?;
                if session.elapsed() {
                    break;
                }
            }
            let Some((after, restored)) =
                confirm_feed(&session, known, &mut report, &mut send, rescue)?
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
            if human {
                let [raw_lo, raw_hi] = if quick_swipe {
                    behavior.quick_pause_sec
                } else {
                    behavior.swipe_pause_sec
                };
                let (lo, hi) = if raw_hi < raw_lo {
                    (raw_hi, raw_lo)
                } else {
                    (raw_lo, raw_hi)
                };
                let pause = rng.triangular(lo, hi, lo + (hi - lo) * 0.3);
                session.pause_secs(pause)?;
                if let Some(seconds) =
                    distraction_seconds(last_distraction_at.elapsed(), behavior, rng)
                {
                    session.guard()?;
                    session.pause_secs(seconds)?;
                    report.distractions += 1;
                    last_distraction_at = Instant::now();
                }
                mood = drift(mood, rng);
                watched = watched.saturating_add(1);
            } else {
                session.pause(Duration::from_millis(900))?;
            }
        }
        Ok(())
    })();
    finish_session(config.platform, &mut send, &mut report);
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
            |cmd| match cmd {
                "state" => Ok(
                    r#"{"screen":true,"locked":false,"package":"io.phonehub.usb"}"#.into(),
                ),
                "features" => Ok(String::new()),
                "home" | "lock" => Ok("ok".into()),
                other => panic!("Unexpected command: {other}"),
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
            ..Default::default()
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
                "features" => Ok(String::new()),
                "home" | "lock" => Ok("ok".into()),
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
                    "features" => Ok(String::new()),
                    "home" | "lock" => Ok("ok".into()),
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
                    "features" => Ok(String::new()),
                    "home" | "lock" => Ok("ok".into()),
                    _ => panic!("Unexpected command on the lock screen"),
                }
            },
            &History::new(),
            false,
            |_, _| Ok(None),
            |_, _| Ok(false),
        );
        assert_eq!(
            spoken,
            ["state", "unlock-swipe", "features", "home", "lock"]
        );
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
    fn editors_override_a_selected_feed_tab_and_block_guarded_gestures() {
        for platform in [Platform::TikTok, Platform::Shorts, Platform::Reels] {
            let nodes: Vec<Node> = serde_json::from_value(serde_json::json!([
                {"package": platform.package(), "text": prepare_tab(platform)[0], "selected": true},
                {"package": platform.package(), "id": format!("{}:id/{}", platform.package(), platform.editor_ids()[0])}
            ])).unwrap();
            assert!(matches!(
                identify_view(platform, &nodes[..1]),
                View::Feed(_)
            ));
            assert!(matches!(identify_view(platform, &nodes), View::Blocked));
            action(platform, &nodes[0], true, true, &mut |command| {
                let guard: serde_json::Value =
                    serde_json::from_str(command.strip_prefix("feed_guarded ").unwrap()).unwrap();
                for id in platform.editor_ids() {
                    assert!(
                        guard["deny_ids"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .any(|value| value == id)
                    );
                }
                Ok(String::new())
            })
            .unwrap();
        }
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
                "features" => Ok(String::new()),
                "home" | "lock" => Ok("ok".into()),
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
    fn model_veto_keeps_the_local_verdict_and_does_not_stop_the_session() {
        use std::cell::Cell;
        let stop = Cell::new(false);
        let calls = Cell::new(0);
        let config = Config {
            vision: true,
            preferences: Interests {
                behavior: Behavior {
                    human: true,
                    watch_unknown: [0, 0],
                    watch_excluded: [0, 0],
                    swipe_pause_sec: [0.0, 0.0],
                    quick_pause_sec: [0.0, 0.0],
                    read_pause_max_sec: 0.0,
                    ..Behavior::default()
                },
                ..Interests::default()
            },
            ..recovering_config()
        };
        let report = run(
            &config,
            || stop.get(),
            |_| {},
            |command| match command {
                "state" => Ok(STATE.into()),
                "tree" => Ok(SCREEN_FEED.into()),
                "features" => Ok(String::new()),
                "home" | "lock" => Ok("ok".into()),
                "feed_swipe com.google.android.youtube" => {
                    stop.set(true);
                    Ok("ok".into())
                }
                other => panic!("Неожиданная команда: {other}"),
            },
            &History::new(),
            false,
            |_, _| {
                calls.set(calls.get() + 1);
                Ok(Some(VisionReview {
                    screen: VisionScreen::Other,
                    relevance: Verdict::Relevant,
                }))
            },
            |_, _| Ok(false),
        );
        // Модель увидела чужой экран: сессия идёт дальше, вердикт локальный.
        assert_eq!(calls.get(), 1);
        assert_eq!(report.vision_vetoes, 1);
        assert_eq!(report.samples, 1);
        assert_eq!(report.swipes, 1);
        assert!(report.outcome.contains("Остановлено"));
    }

    #[test]
    #[test]
    fn locally_excluded_video_is_still_sent_to_the_model() {
        use std::cell::Cell;
        let stop = Cell::new(false);
        let asked = Cell::new(0);
        let config = Config {
            vision: true,
            preferences: Interests {
                excluded: "Керамика".into(),
                ..Interests::default()
            },
            ..recovering_config()
        };
        let tree = r#"[{"package":"com.google.android.youtube","description":"Pause video"},
            {"package":"com.google.android.youtube","id":"video_title","text":"Керамика"}]"#;
        let report = run(
            &config,
            || stop.get(),
            |_| stop.set(true),
            |command| match command {
                "state" => Ok(STATE.into()),
                "tree" => Ok(tree.into()),
                "features" => Ok(String::new()),
                "home" | "lock" => Ok("ok".into()),
                _ => panic!("Свайп не ожидается"),
            },
            &History::new(),
            false,
            |_, caption| {
                asked.set(asked.get() + 1);
                assert_eq!(caption, "Керамика");
                Ok(Some(VisionReview {
                    screen: VisionScreen::Feed,
                    relevance: Verdict::Relevant,
                }))
            },
            |_, _| Ok(false),
        );
        assert_eq!(asked.get(), 1);
        assert_eq!(report.samples, 1);
        // Вердикт модели главный: ролик, исключённый по подписи, она одобрила.
        assert_eq!(report.relevant, 1);
        assert_eq!(report.excluded, 0);
        assert_eq!(report.vision_checks, 1);
        assert_eq!(report.swipes, 0);
    }

    #[test]
    fn model_unknown_keeps_the_local_verdict() {
        use std::cell::Cell;
        let stop = Cell::new(false);
        let config = Config {
            vision: true,
            preferences: Interests {
                excluded: "Керамика".into(),
                ..Interests::default()
            },
            ..recovering_config()
        };
        let tree = r#"[{"package":"com.google.android.youtube","description":"Pause video"},
            {"package":"com.google.android.youtube","id":"video_title","text":"Керамика"}]"#;
        let report = run(
            &config,
            || stop.get(),
            |_| stop.set(true),
            |command| match command {
                "state" => Ok(STATE.into()),
                "tree" => Ok(tree.into()),
                "features" => Ok(String::new()),
                "home" | "lock" => Ok("ok".into()),
                _ => panic!("Свайп не ожидается"),
            },
            &History::new(),
            false,
            |_, _| {
                Ok(Some(VisionReview {
                    screen: VisionScreen::Feed,
                    relevance: Verdict::Unknown,
                }))
            },
            |_, _| Ok(false),
        );
        assert_eq!(report.samples, 1);
        assert_eq!(report.excluded, 1);
        assert_eq!(report.vision_checks, 1);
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
                "features" => Ok(String::new()),
                "home" | "lock" => Ok("ok".into()),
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

    #[test]
    fn morphology_matches_inflected_topics_and_exclusions() {
        let prefs = Interests {
            topics: "монтаж, коты".into(),
            excluded: "керамика".into(),
            ..Default::default()
        };
        assert_eq!(classify("делаю монтажную склейку", &prefs), Verdict::Relevant);
        assert_eq!(classify("котами играют", &prefs), Verdict::Relevant);
        assert_eq!(classify("керамикой украсили", &prefs), Verdict::Excluded);
        assert_eq!(classify("погода", &prefs), Verdict::Other);
    }

    #[test]
    fn ads_are_excluded_even_when_topic_matches() {
        let prefs = Interests {
            topics: "кот".into(),
            ..Default::default()
        };
        assert_eq!(
            classify("Sponsored: кот на диване", &prefs),
            Verdict::Excluded
        );
        assert!(classify_detailed("Sponsored: кот", &prefs).ad);
        assert_eq!(classify("#реклама кот", &prefs), Verdict::Excluded);
        assert_eq!(classify("кот и дорога road", &prefs), Verdict::Relevant);
    }

    #[test]
    fn local_languages_cover_codes_and_scripts() {
        let prefs = |langs: &str| Interests {
            languages: langs.into(),
            ..Default::default()
        };
        assert_eq!(
            classify("The cat sleeps on the sofa", &prefs("en")),
            Verdict::Relevant
        );
        assert_eq!(
            classify("El gato duerme en el sofá", &prefs("es")),
            Verdict::Relevant
        );
        assert_eq!(
            classify("The cat sleeps on the sofa", &prefs("es")),
            Verdict::Unknown
        );
        assert_eq!(
            classify("El gato duerme", &prefs("ru,en")),
            Verdict::Unknown
        );
        assert_eq!(
            classify("Привет, как дела", &prefs("ru,en")),
            Verdict::Relevant
        );
        assert_eq!(classify("Привет", &prefs("кириллица")), Verdict::Relevant);
        assert_eq!(classify("Hello", &prefs("кириллица")), Verdict::Unknown);
        assert_eq!(classify("Hello", &prefs("латиница")), Verdict::Relevant);
        assert_eq!(
            classify("Привет", &prefs("unknown-language")),
            Verdict::Unknown
        );
    }

    #[test]
    fn watch_seconds_depend_on_verdict() {
        let behavior = Behavior::human();
        let mut rng = Rng::new(42);
        for _ in 0..200 {
            let value = watch_seconds(Verdict::Relevant, &behavior, &mut rng);
            assert!((16..=30).contains(&value));
            let value = watch_seconds(Verdict::Excluded, &behavior, &mut rng);
            assert!((1..=3).contains(&value));
            let value = watch_seconds(Verdict::Other, &behavior, &mut rng);
            assert!((4..=7).contains(&value));
            let value = watch_seconds(Verdict::Unknown, &behavior, &mut rng);
            assert!((8..=12).contains(&value));
        }
        assert_eq!(legacy_watch_seconds(Verdict::Relevant), 16);
        assert_eq!(legacy_watch_seconds(Verdict::Excluded), 2);
        assert_eq!(legacy_watch_seconds(Verdict::Other), 6);
        assert_eq!(legacy_watch_seconds(Verdict::Unknown), 8);
    }

    #[test]
    fn human_distributions_stay_in_bounds_and_are_not_uniform() {
        let mut rng = Rng::new(7);
        let mut sum = 0.0;
        let mut low_share = 0;
        let samples = 500;
        for _ in 0..samples {
            let pause = rng.triangular(0.4, 1.1, 0.4 + 0.7 * 0.3);
            assert!((0.4..=1.1).contains(&pause));
            sum += pause;
            if pause < 0.61 {
                low_share += 1;
            }
        }
        assert!(sum / f64::from(samples) < 0.75);
        assert!(low_share > samples / 5);
        for _ in 0..200 {
            let value = dwell(&mut rng);
            assert!((1.5..=20.0).contains(&value));
        }
        assert!((daypart(22.5) - 1.22).abs() < 1e-6);
        assert!((daypart(10.5) - 0.78).abs() < 1e-6);
        for _ in 0..200 {
            let value = drift(1.0, &mut rng);
            assert!((0.4..=2.5).contains(&value));
        }
        let mut early = 0;
        let mut late = 0;
        for _ in 0..500 {
            let moment = like_moment(&mut rng);
            assert!((0.0..=1.0).contains(&moment));
            if moment < 0.25 {
                early += 1;
            }
            if moment > 0.65 {
                late += 1;
            }
        }
        assert!(early > 0 && late > 0);
    }

    #[test]
    fn deep_watch_gap_and_distraction_respect_limits() {
        let mut rng = Rng::new(9);
        for _ in 0..100 {
            let gap = deep_watch_gap(&mut rng, [25, 35], 1.0);
            assert!((25..=35).contains(&gap));
        }
        let evening = deep_watch_gap(&mut rng, [25, 35], 1.22);
        assert!((2..=29).contains(&evening));
        assert_eq!(deep_watch_gap(&mut rng, [0, 0], 1.0), 0);
        assert_eq!(deep_watch_gap(&mut rng, [0, 10], 1.0), 0);
        let inverted = deep_watch_gap(&mut rng, [35, 25], 1.0);
        assert!((25..=35).contains(&inverted));

        let behavior = Behavior {
            distract_probability: 1.0,
            ..Behavior::human()
        };
        assert!(distraction_seconds(Duration::from_secs(419), &behavior, &mut rng).is_none());
        for _ in 0..50 {
            let secs = distraction_seconds(Duration::from_secs(420), &behavior, &mut rng).unwrap();
            assert!((10.0..=40.0).contains(&secs));
        }
        let never = Behavior {
            distract_probability: 0.0,
            ..Behavior::human()
        };
        assert!(distraction_seconds(Duration::from_secs(600), &never, &mut rng).is_none());
    }

    #[test]
    fn like_taps_are_inside_video_area_with_human_gap() {
        let behavior = Behavior::human();
        let mut rng = Rng::new(11);
        for _ in 0..200 {
            let ((x1, y1), (x2, y2), gap) = like_taps(&mut rng, &behavior);
            assert!((1800..=7400).contains(&x1));
            assert!((3000..=6800).contains(&y1));
            assert!(x2 <= 10000 && y2 <= 10000);
            assert!((70..=155).contains(&gap));
        }
    }

    #[test]
    fn comment_button_finds_localized_control_and_builds_selector() {
        let nodes: Vec<Node> = serde_json::from_str(
            r#"[
            {"package":"com.google.android.youtube","description":"Pause video"},
            {"package":"com.google.android.youtube","description":"Комментарии","clickable":true},
            {"package":"com.google.android.youtube","id":"com.google.android.youtube:id/comments_sheet"}
        ]"#,
        )
        .unwrap();
        let button = comment_button(Platform::Shorts, &nodes).unwrap();
        let selector = comment_selector(Platform::Shorts, button);
        assert_eq!(selector["text"], "Комментарии");
        assert_eq!(selector["clickable"], true);
        assert!(button.id.is_empty());
    }

    #[test]
    fn comments_open_read_and_close_with_existing_commands() {
        let config = recovering_config();
        let behavior = Behavior {
            comments_open_wait_sec: [0.0, 0.0],
            comments_read_sec: [0.0, 0.0],
            comments_close_wait_sec: [0.0, 0.0],
            comment_scrolls: [1, 1],
            ..Behavior::human()
        };
        let session = Session {
            config: &config,
            stop: || false,
            deadline: Instant::now() + Duration::from_secs(60),
            guarded: false,
        };
        let feed_nodes: Vec<Node> = serde_json::from_str(
            r#"[
            {"package":"com.google.android.youtube","description":"Pause video"},
            {"package":"com.google.android.youtube","description":"Комментарии","clickable":true}
        ]"#,
        )
        .unwrap();
        let panel = r#"[{"package":"com.google.android.youtube","description":"Pause video"},
            {"package":"com.google.android.youtube","id":"com.google.android.youtube:id/comments_sheet"}]"#;
        let mut commands = Vec::new();
        let mut rng = Rng::new(3);
        let opened = maybe_comments(
            &session,
            Platform::Shorts,
            &feed_nodes,
            &behavior,
            &mut rng,
            &mut |cmd| {
                commands.push(cmd.to_owned());
                match cmd {
                    "state" => Ok(STATE.into()),
                    "tree" => Ok(panel.into()),
                    other
                        if other.starts_with("click ")
                            || other.starts_with("swipe ")
                            || other == "back" =>
                    {
                        Ok("ok".into())
                    }
                    other => panic!("Unexpected comment command: {other}"),
                }
            },
        )
        .unwrap();
        assert!(opened);
        assert!(commands.iter().any(|cmd| cmd.starts_with("click ")));
        assert!(commands.iter().any(|cmd| cmd.starts_with("swipe ")));
        assert_eq!(commands.last().map(String::as_str), Some("back"));
    }

    #[test]
    fn human_session_likes_and_can_be_stopped() {
        use std::cell::Cell;
        let stop = Cell::new(false);
        let taps = Cell::new(0);
        let mut behavior = Behavior::human();
        behavior.like_probability = 1.0;
        behavior.comments_probability = 0.0;
        behavior.distract_probability = 0.0;
        behavior.deep_watch_every = [0, 0];
        behavior.watch_relevant = [0, 0];
        behavior.watch_other = [0, 0];
        behavior.watch_unknown = [0, 0];
        behavior.watch_excluded = [0, 0];
        behavior.like_second_tap_ms = [70, 70];
        behavior.like_min_watch_sec = 0.0;
        behavior.read_pause_mu_sec = 0.0;
        behavior.swipe_pause_sec = [0.0, 0.0];
        behavior.quick_pause_sec = [0.0, 0.0];
        let config = Config {
            preferences: Interests {
                topics: "кот".into(),
                behavior,
                ..Default::default()
            },
            ..recovering_config()
        };
        let tree = r#"[{"package":"com.google.android.youtube","description":"Pause video"},
            {"package":"com.google.android.youtube","id":"video_title","text":"кот"}]"#;
        let report = run_seeded(
            &config,
            || stop.get(),
            |_| {},
            |cmd| match cmd {
                "state" => Ok(STATE.into()),
                "tree" => Ok(tree.into()),
                other if other.starts_with("tap ") => {
                    if taps.get() == 1 {
                        stop.set(true);
                    }
                    taps.set(taps.get() + 1);
                    Ok("ok".into())
                }
                "features" => Ok(String::new()),
                "home" | "lock" => Ok("ok".into()),
                other => panic!("Unexpected human feed command: {other}"),
            },
            &History::new(),
            false,
            |_, _| Ok(None),
            |_, _| Ok(false),
            &mut Rng::new(5),
        );
        assert_eq!(taps.get(), 2);
        assert_eq!(report.likes, 1);
        assert!(report.outcome.contains("Остановлено"));
    }

    #[test]
    fn likes_respect_budget_spacing_and_minimum_watch() {
        let behavior = Behavior::human();
        let mut rng = Rng::new(9);
        assert!(planned_like(&mut rng, &behavior, 0, false, 30.0, true).is_none());
        assert!(planned_like(&mut rng, &behavior, 2, true, 30.0, true).is_none());
        assert!(planned_like(&mut rng, &behavior, 2, false, 9.0, true).is_none());
        assert!(planned_like(&mut rng, &behavior, 2, false, 30.0, false).is_none());
        let at = planned_like(&mut rng, &behavior, 2, false, 30.0, true).unwrap();
        assert!(at >= behavior.like_min_watch_sec);
        assert!(at <= 30.0);
    }

    #[test]
    fn read_pause_stays_inside_bounds_and_can_be_disabled() {
        let mut behavior = Behavior::human();
        let mut rng = Rng::new(4);
        for _ in 0..200 {
            let pause = read_pause(&mut rng, &behavior);
            assert!(pause >= behavior.read_pause_min_sec);
            assert!(pause <= behavior.read_pause_max_sec);
        }
        behavior.read_pause_mu_sec = 0.0;
        assert_eq!(read_pause(&mut rng, &behavior), 0.0);
    }

    #[test]
    fn human_deep_watch_is_scheduled_by_interval() {
        use std::cell::Cell;
        let stop = Cell::new(false);
        let swipes = Cell::new(0);
        let mut behavior = Behavior::human();
        behavior.like_probability = 0.0;
        behavior.comments_probability = 0.0;
        behavior.distract_probability = 0.0;
        behavior.deep_watch_every = [1, 1];
        behavior.deep_watch_sec = 0;
        behavior.watch_relevant = [0, 0];
        behavior.read_pause_mu_sec = 0.0;
        behavior.swipe_pause_sec = [0.0, 0.0];
        let config = Config {
            preferences: Interests {
                topics: "кот".into(),
                behavior,
                ..Default::default()
            },
            ..recovering_config()
        };
        let tree = r#"[{"package":"com.google.android.youtube","description":"Pause video"},
            {"package":"com.google.android.youtube","id":"video_title","text":"кот"}]"#;
        let report = run_seeded(
            &config,
            || stop.get(),
            |_| {},
            |cmd| match cmd {
                "state" => Ok(STATE.into()),
                "tree" => Ok(tree.into()),
                other if other.starts_with("feed_swipe ") || other.starts_with("feed_guarded ") => {
                    if swipes.get() == 2 {
                        stop.set(true);
                    }
                    swipes.set(swipes.get() + 1);
                    Ok("ok".into())
                }
                "features" => Ok(String::new()),
                "home" | "lock" => Ok("ok".into()),
                other => panic!("Unexpected deep watch command: {other}"),
            },
            &History::new(),
            false,
            |_, _| Ok(None),
            |_, _| Ok(false),
            &mut Rng::new(6),
        );
        assert_eq!(swipes.get(), 3);
        assert_eq!(report.deep_watches, 1);
        assert!(report.outcome.contains("Остановлено"));
    }

    #[test]
    fn legacy_interests_and_report_deserialize_without_new_fields() {
        let interests: Interests = serde_json::from_str(
            r#"{"topics":"кот","excluded":"","languages":"кириллица"}"#,
        )
        .unwrap();
        assert!(!interests.behavior.human);
        assert_eq!(interests.behavior.watch_relevant, [16, 30]);
        let human: Interests =
            serde_json::from_str(r#"{"topics":"кот","behavior":{"human":true}}"#).unwrap();
        assert!(human.behavior.human);
        let report: Report = serde_json::from_str(
            r#"{"samples":1,"swipes":2,"relevant":1,"excluded":0,"other":0,"unknown":0,"seconds":5,"outcome":"ok"}"#,
        )
        .unwrap();
        assert_eq!(
            (
                report.likes,
                report.comments,
                report.distractions,
                report.deep_watches
            ),
            (0, 0, 0, 0)
        );
    }

    #[test]
    fn cleanup_closes_used_app_when_agent_reports_close() {
        assert!(agent_has_close("feed_v1, close"));
        assert!(agent_has_close("feed_v1, close_v1"));
        assert!(!agent_has_close("feed_v1, feed_guard_v2"));
        let mut report = Report::default();
        let mut spoken = Vec::new();
        finish_session(
            Platform::Reels,
            &mut |cmd| {
                spoken.push(cmd.to_owned());
                match cmd {
                    "features" => Ok("feed_v1, close".into()),
                    "home" | "close com.instagram.android" | "lock" => Ok("ok".into()),
                    other => panic!("Unexpected cleanup command: {other}"),
                }
            },
            &mut report,
        );
        assert_eq!(
            spoken,
            ["features", "home", "close com.instagram.android", "lock"]
        );
        assert!(report.cleanup.is_empty());
    }

    #[test]
    fn cleanup_falls_back_to_home_without_close_feature() {
        let mut report = Report::default();
        let mut spoken = Vec::new();
        finish_session(
            Platform::Shorts,
            &mut |cmd| {
                spoken.push(cmd.to_owned());
                match cmd {
                    "features" => Ok("feed_v1, feed_guard_v2".into()),
                    "home" | "lock" => Ok("ok".into()),
                    other => panic!("Unexpected cleanup command: {other}"),
                }
            },
            &mut report,
        );
        assert_eq!(spoken, ["features", "home", "lock"]);
        assert!(report.cleanup.is_empty());
    }

    #[test]
    fn cleanup_failures_are_recorded_and_do_not_fail_the_session() {
        use std::cell::Cell;
        let stop = Cell::new(false);
        let config = recovering_config();
        let report = run(
            &config,
            || stop.get(),
            |_| stop.set(true),
            |cmd| match cmd {
                "state" => Ok(STATE.into()),
                "tree" => Ok(SCREEN_FEED.into()),
                other
                    if other.starts_with("feed_guarded ")
                        || other.starts_with("feed_swipe ")
                        || other == "back" =>
                {
                    Ok("ok".into())
                }
                "features" => Ok("close".into()),
                "home" => Ok("ok".into()),
                "close com.google.android.youtube" => Err("закрытие недоступно".into()),
                "lock" => Err("экран не погас".into()),
                other => panic!("Unexpected command: {other}"),
            },
            &History::new(),
            false,
            |_, _| Ok(None),
            |_, _| Ok(false),
        );
        assert!(report.outcome.contains("Остановлено"));
        assert!(report.cleanup.contains("не убрано из памяти"));
        assert!(report.cleanup.contains("экран не погас"));
    }
}
