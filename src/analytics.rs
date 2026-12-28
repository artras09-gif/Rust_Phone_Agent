use crate::posting::Platform;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::PathBuf;
use std::time::{Duration, Instant};

type Error = Box<dyn std::error::Error>;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Config {
    pub platform: Platform,
    pub open_dashboard: bool,
    #[serde(default)]
    pub expected_account: String,
    #[serde(default)]
    pub expected_post: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Snapshot {
    pub timestamp: u64,
    pub platform: Platform,
    pub account: Option<String>,
    pub period: Option<u32>,
    pub followers: Option<u64>,
    pub views: Option<u64>,
    pub likes: Option<u64>,
    pub evidence: PathBuf,
    #[serde(default)]
    pub post: Option<PostSnapshot>,
}

impl Snapshot {
    pub fn count(&self) -> usize {
        self.post.as_ref().map_or_else(
            || self.values().iter().filter(|value| value.is_some()).count(),
            |post| post.metrics.len(),
        )
    }

    pub fn shares_series(&self, other: &Self) -> bool {
        self.platform == other.platform
            && self.account.is_some()
            && self.account == other.account
            && match (&self.post, &other.post) {
                (Some(a), Some(b)) => {
                    same(&a.identity, &[&b.identity]) && a.window.is_some() && a.window == b.window
                }
                (None, None) => true,
                _ => false,
            }
    }

    pub fn post_delta(&self, previous: &Self, metric: PostMetric) -> Option<i128> {
        if self.timestamp <= previous.timestamp || !self.shares_series(previous) {
            return None;
        }
        let current = self.post.as_ref()?.metrics.get(&metric)?;
        let prior = previous.post.as_ref()?.metrics.get(&metric)?;
        if current.approximate || prior.approximate {
            return None;
        }
        Some(i128::from(current.count) - i128::from(prior.count))
    }

    pub fn values(&self) -> [Option<u64>; 3] {
        [self.followers, self.views, self.likes]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PostMetric {
    Views,
    Likes,
    Comments,
    Shares,
    Saves,
    Reach,
}

pub const POST_METRICS: [(PostMetric, &str); 6] = [
    (PostMetric::Views, "Просмотры"),
    (PostMetric::Likes, "Лайки"),
    (PostMetric::Comments, "Комментарии"),
    (PostMetric::Shares, "Публикацией поделились"),
    (PostMetric::Saves, "Сохранения"),
    (PostMetric::Reach, "Охват"),
];

impl PostMetric {
    fn keys(self) -> &'static [&'static str] {
        match self {
            Self::Views => &[
                "views",
                "video views",
                "post views",
                "просмотры",
                "просмотров",
                "просмотры видео",
                "visualizaciones",
                "vistas",
            ],
            Self::Likes => &["likes", "отметки нравится", "лайки", "лайков", "me gusta"],
            Self::Comments => &["comments", "комментарии", "комментариев", "comentarios"],
            Self::Shares => &["shares", "поделились", "репосты", "репостов", "compartidos"],
            Self::Saves => &["saves", "saved", "сохранения", "сохранений", "guardados"],
            Self::Reach => &[
                "reach",
                "accounts reached",
                "охват",
                "охваченные аккаунты",
                "alcance",
                "cuentas alcanzadas",
            ],
        }
    }

    fn ids(self) -> &'static [&'static str] {
        match self {
            Self::Views => &[
                "video_views",
                "views_count",
                "post_views_count",
                "video_view_count",
            ],
            Self::Likes => &["likes_count", "video_like_count", "post_like_count"],
            Self::Comments => &["comments_count", "comment_count", "post_comment_count"],
            Self::Shares => &["shares_count", "share_count", "post_share_count"],
            Self::Saves => &["saves_count", "save_count", "post_save_count"],
            Self::Reach => &["reach_count", "accounts_reached", "post_reach"],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Reading {
    pub count: u64,
    pub approximate: bool,
}

impl Reading {
    pub fn display(self) -> String {
        if self.approximate {
            format!("≈{}", self.count)
        } else {
            self.count.to_string()
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PostWindow {
    Lifetime,
    Today,
    Yesterday,
    Days(u32),
}

impl PostWindow {
    pub fn label(self) -> String {
        match self {
            Self::Lifetime => "Всё время".into(),
            Self::Today => "Сегодня".into(),
            Self::Yesterday => "Вчера".into(),
            Self::Days(days) => format!("{days} дн."),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PostSnapshot {
    pub identity: String,
    pub window: Option<PostWindow>,
    pub metrics: BTreeMap<PostMetric, Reading>,
}

fn post_headings(platform: Platform) -> &'static [&'static str] {
    match platform {
        Platform::Shorts | Platform::TikTok => &[
            "Video analytics",
            "Аналитика видео",
            "Аналитика публикации",
            "Статистика видео",
            "Analíticas de video",
            "Estadísticas del vídeo",
            "Post analytics",
        ],
        Platform::Reels | Platform::Facebook | Platform::Threads => &[
            "Post insights",
            "Reel insights",
            "Content insights",
            "Статистика публикации",
            "Статистика Reels",
            "Estadísticas de la publicación",
            "Estadísticas del reel",
        ],
    }
}

fn post_list(platform: Platform) -> &'static [&'static str] {
    match platform {
        Platform::Shorts => &["Content", "Shorts", "Контент", "Contenido"],
        Platform::TikTok => &["Content", "Posts", "Контент", "Публикации", "Publicaciones"],
        Platform::Facebook | Platform::Reels | Platform::Threads => &[
            "Content",
            "Published",
            "Posts",
            "Контент",
            "Опубликованные",
            "Публикации",
            "Contenido",
            "Publicaciones",
        ],
    }
}

fn post_authorization(config: &Config, title: &str, nodes: &[Node]) -> Result<(), Error> {
    if !has(nodes, post_headings(config.platform)) {
        return Err("Не подтверждён экран статистики отдельной публикации".into());
    }
    check_context(config, nodes)?;
    if !has(nodes, &[title]) {
        return Err("На экране не найдена указанная публикация".into());
    }
    Ok(())
}

fn navigate_post(
    config: &Config,
    title: &str,
    stop: &impl Fn() -> bool,
    send: &mut impl FnMut(&str) -> Result<String, Error>,
) -> Result<(), Error> {
    open_package(config, stop, send)?;
    let mut list_opened = false;
    let mut item_opened = false;
    let mut insights_opened = false;
    let mut backed_out = false;
    let unsafe_title = same(
        title,
        &[
            "Publish",
            "Post",
            "Upload",
            "Delete",
            "Edit",
            "Remove",
            "Create",
            "New post",
            "Опубликовать",
            "Удалить",
            "Редактировать",
            "Создать",
            "Загрузить",
            "Новая публикация",
            "Publicar",
            "Eliminar",
            "Editar",
            "Crear",
            "Subir",
        ],
    );

    let found = wait(Duration::from_secs(12), stop, || {
        check_screen(config, send)?;
        let nodes = read_nodes(config, send)?;
        if post_authorization(config, title, &nodes).is_ok() {
            return Ok(true);
        }
        if check_context(config, &nodes).is_err() {
            return Ok(false);
        }
        if has(&nodes, post_headings(config.platform)) {
            if !item_opened && !insights_opened && !backed_out {
                send("back")?;
                backed_out = true;
                return Ok(false);
            }
            return Err("Открыта статистика другой публикации".into());
        }
        if has(&nodes, &[title]) && !insights_opened {
            insights_opened = click_unique(
                &nodes,
                &[
                    "View insights",
                    "Video analytics",
                    "View analytics",
                    "Смотреть статистику",
                    "Посмотреть статистику",
                    "Аналитика видео",
                    "Ver estadísticas",
                ],
                send,
            )?;
            if insights_opened {
                return Ok(false);
            }
        }
        if has(&nodes, post_list(config.platform)) && !item_opened && !unsafe_title {
            item_opened = click_unique(&nodes, &[title], send)?;
            if item_opened {
                return Ok(false);
            }
        }
        if !list_opened && !item_opened && !insights_opened {
            list_opened = click_unique(&nodes, post_list(config.platform), send)?;
        }
        Ok(false)
    })?;
    if !found {
        return Err("Не удалось открыть статистику указанной публикации по точным подписям".into());
    }
    Ok(())
}

fn post_window(nodes: &[Node]) -> Option<PostWindow> {
    let mut found = BTreeSet::new();
    if has(
        nodes,
        &[
            "Lifetime",
            "Since published",
            "All time",
            "Всё время",
            "За всё время",
            "С момента публикации",
            "Desde la publicación",
            "Desde siempre",
        ],
    ) {
        found.insert(PostWindow::Lifetime);
    }
    for label in nodes.iter().flat_map(labels) {
        let lower = label.to_lowercase();
        let value = match lower.as_str() {
            "today" | "сегодня" | "hoy" => Some(PostWindow::Today),
            "yesterday" | "вчера" | "ayer" => Some(PostWindow::Yesterday),
            _ => ["last ", "последние ", "últimos ", "за "]
                .into_iter()
                .find_map(|prefix| {
                    let (count, unit) = lower
                        .strip_prefix(prefix)?
                        .trim()
                        .split_once(char::is_whitespace)?;
                    let days: u32 = count.parse().ok()?;
                    let valid = matches!(
                        unit.trim(),
                        "day" | "days" | "день" | "дня" | "дней" | "día" | "días"
                    );
                    (valid && (1..=365).contains(&days)).then_some(PostWindow::Days(days))
                }),
        };
        if let Some(value) = value {
            found.insert(value);
        }
    }
    if found.len() == 1 {
        found.first().copied()
    } else {
        None
    }
}

fn post_readings(nodes: &[Node]) -> BTreeMap<PostMetric, Reading> {
    fn reading(text: &str) -> Option<Reading> {
        Some(Reading {
            count: parse_count(text)?,
            approximate: short_count(text).1 > 1,
        })
    }
    let mut values = BTreeMap::<PostMetric, BTreeSet<Reading>>::new();
    for node in nodes {
        let resource = node
            .id
            .rsplit_once('/')
            .map_or(node.id.as_str(), |(_, id)| id);
        for label in labels(node) {
            let text = normalize_label(label);
            for (metric, _) in POST_METRICS {
                let named = metric
                    .keys()
                    .iter()
                    .find_map(|key| number_tail(&text, key).and_then(reading));
                let candidate = named.or_else(|| {
                    metric
                        .ids()
                        .contains(&resource)
                        .then(|| reading(&text))
                        .flatten()
                });
                if let Some(value) = candidate {
                    values.entry(metric).or_default().insert(value);
                }
            }
        }
    }
    values
        .into_iter()
        .filter_map(|(metric, readings)| {
            (readings.len() == 1).then(|| (metric, *readings.first().unwrap()))
        })
        .collect()
}

fn stable_post(
    config: &Config,
    title: &str,
    before: &[Node],
    after: &[Node],
) -> Result<PostSnapshot, Error> {
    post_authorization(config, title, after)?;
    let window = post_window(before);
    if post_window(after) != window {
        return Err("Период статистики изменился при получении снимка".into());
    }
    let second = post_readings(after);
    let mut metrics = post_readings(before);
    metrics.retain(|key, value| second.get(key) == Some(value));
    if metrics.is_empty() {
        return Err("В обоих чтениях не найдено совпадающих показателей публикации".into());
    }
    Ok(PostSnapshot {
        identity: title.to_owned(),
        window,
        metrics,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Metric {
    Followers,
    Views,
    Likes,
}

#[derive(Deserialize)]
struct Screen {
    screen: bool,
    locked: bool,
    package: String,
}

#[derive(Clone, Debug, Deserialize)]
struct Node {
    package: String,
    #[serde(default)]
    id: String,
    #[serde(default)]
    text: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    clickable: bool,
}

fn package(config: &Config) -> &'static str {
    match config.platform {
        Platform::Shorts => "com.google.android.apps.youtube.creator",
        Platform::Facebook | Platform::Reels => "com.facebook.pages.app",
        other => other.detail().1,
    }
}

fn headings(platform: Platform) -> &'static [&'static str] {
    match platform {
        Platform::Shorts => &["Analytics", "Аналитика", "Estadísticas", "Статистика"],
        Platform::TikTok => &["Analytics", "Аналитика", "Estadísticas", "Статистика"],
        Platform::Reels | Platform::Facebook => {
            &["Insights", "Статистика", "Estadísticas", "Аналитика"]
        }
        Platform::Threads => &["Insights", "Статистика", "Estadísticas", "Аналитика"],
    }
}

fn same(value: &str, candidates: &[&str]) -> bool {
    let value = value.trim().to_lowercase();
    candidates.iter().any(|label| value == label.to_lowercase())
}

fn labels(node: &Node) -> [&str; 2] {
    [node.text.trim(), node.description.trim()]
}

fn has(nodes: &[Node], candidates: &[&str]) -> bool {
    nodes
        .iter()
        .any(|node| labels(node).iter().any(|text| same(text, candidates)))
}

fn authorization(config: &Config, nodes: &[Node]) -> Result<Option<String>, Error> {
    if !has(nodes, headings(config.platform)) {
        return Err("Заголовок аналитики не найден".into());
    }
    let account = check_context(config, nodes)?;
    let period = period(nodes);
    if period.is_none() && extract(nodes).is_empty() {
        return Err("Нет показателей или признаков выбранного периода".into());
    }
    Ok((!account.is_empty()).then(|| account.to_owned()))
}

fn check_context<'a>(config: &'a Config, nodes: &[Node]) -> Result<&'a str, Error> {
    if has(
        nodes,
        &[
            "Something went wrong",
            "Что-то пошло не так",
            "Error",
            "Try again",
            "Повторить",
        ],
    ) {
        return Err("Приложение показывает ошибку вместо статистики".into());
    }
    let account = config.expected_account.trim();
    if !account.is_empty() && !has(nodes, &[account]) {
        return Err("Имя ожидаемого аккаунта на экране не найдено".into());
    }
    if matches!(config.platform, Platform::Facebook | Platform::Reels) {
        let signal = if config.platform == Platform::Facebook {
            "Facebook"
        } else {
            "Instagram"
        };
        if !has(nodes, &[signal])
            || has(
                nodes,
                &[if signal == "Facebook" {
                    "Instagram"
                } else {
                    "Facebook"
                }],
            )
        {
            return Err(
                "Не удалось однозначно определить выбранную сеть Meta Business Suite".into(),
            );
        }
    }
    Ok(account)
}

fn check_screen(
    config: &Config,
    send: &mut impl FnMut(&str) -> Result<String, Error>,
) -> Result<(), Error> {
    let state: Screen = serde_json::from_str(&send("state")?)?;
    if state.locked || !state.screen {
        return Err("Телефон заблокирован или экран выключен".into());
    }
    if state.package != package(config) {
        return Err("На экране другое приложение".into());
    }
    Ok(())
}

fn read_nodes(
    config: &Config,
    send: &mut impl FnMut(&str) -> Result<String, Error>,
) -> Result<Vec<Node>, Error> {
    let mut nodes: Vec<Node> = serde_json::from_str(&send("tree")?)?;
    nodes.retain(|node| node.package == package(config));
    Ok(nodes)
}

fn click_unique(
    nodes: &[Node],
    candidates: &[&str],
    send: &mut impl FnMut(&str) -> Result<String, Error>,
) -> Result<bool, Error> {
    for label in candidates {
        let candidates: Vec<_> = nodes
            .iter()
            .filter(|node| node.clickable && labels(node).iter().any(|value| same(value, &[label])))
            .collect();
        if let [node] = candidates.as_slice() {
            let mut selector =
                serde_json::json!({"package":node.package,"text":label,"clickable":true});
            if !node.id.is_empty() {
                selector["id"] = node.id.clone().into();
            }
            send(&format!("click {selector}"))?;
            return Ok(true);
        }
    }
    Ok(false)
}

fn wait(
    timeout: Duration,
    stop: &impl Fn() -> bool,
    mut check: impl FnMut() -> Result<bool, Error>,
) -> Result<bool, Error> {
    let end = Instant::now() + timeout;
    loop {
        if stop() {
            return Err("Задание остановлено".into());
        }
        if check()? {
            return Ok(true);
        }
        let Some(left) = end.checked_duration_since(Instant::now()) else {
            return Ok(false);
        };
        std::thread::sleep(left.min(Duration::from_millis(250)));
    }
}

fn open_package(
    config: &Config,
    stop: &impl Fn() -> bool,
    send: &mut impl FnMut(&str) -> Result<String, Error>,
) -> Result<(), Error> {
    if stop() {
        return Err("Задание остановлено".into());
    }
    if check_screen(config, send).is_err() {
        send(&format!("open {}", package(config)))?;
        if !wait(Duration::from_secs(8), stop, || {
            Ok(check_screen(config, send).is_ok())
        })? {
            return Err("Экран аналитики не открылся".into());
        }
    }
    Ok(())
}

fn navigate(
    config: &Config,
    stop: &impl Fn() -> bool,
    send: &mut impl FnMut(&str) -> Result<String, Error>,
) -> Result<(), Error> {
    open_package(config, stop, send)?;
    let nodes = read_nodes(config, send)?;
    if authorization(config, &nodes).is_ok() {
        return Ok(());
    }
    if config.platform == Platform::TikTok && !has(&nodes, &["TikTok Studio"]) {
        if !has(
            &nodes,
            &[
                "Изменить профиль",
                "Edit profile",
                "Editar perfil",
                "Share profile",
                "Поделиться профилем",
            ],
        ) {
            if !click_unique(&nodes, &["Профиль", "Profile", "Perfil"], send)? {
                return Err("Кнопка собственного профиля TikTok не найдена".into());
            }
        }
        let own = wait(Duration::from_secs(6), stop, || {
            check_screen(config, send)?;
            let nodes = read_nodes(config, send)?;
            Ok(has(
                &nodes,
                &[
                    "Изменить профиль",
                    "Edit profile",
                    "Editar perfil",
                    "Поделиться профилем",
                    "Share profile",
                ],
            ))
        })?;
        if !own {
            return Err("Не подтверждён собственный профиль TikTok".into());
        }
        let nodes = read_nodes(config, send)?;
        if !click_unique(
            &nodes,
            &["Меню", "Menu", "Menú", "Settings and privacy"],
            send,
        )? {
            return Err("Меню профиля TikTok не найдено".into());
        }
    }
    if config.platform == Platform::TikTok {
        let nodes = read_nodes(config, send)?;
        if !has(&nodes, headings(config.platform)) {
            if !wait(Duration::from_secs(7), stop, || {
                check_screen(config, send)?;
                click_unique(&read_nodes(config, send)?, &["TikTok Studio"], send)
            })? {
                return Err("Пункт TikTok Studio не найден".into());
            }
        }
    }
    if !wait(Duration::from_secs(9), stop, || {
        check_screen(config, send)?;
        let nodes = read_nodes(config, send)?;
        if authorization(config, &nodes).is_ok() {
            return Ok(true);
        }
        click_unique(&nodes, headings(config.platform), send)
    })? {
        return Err("Вкладка аналитики не найдена по точной подписи".into());
    }
    Ok(())
}

pub fn collect(
    config: &Config,
    stop: impl Fn() -> bool,
    mut send: impl FnMut(&str) -> Result<String, Error>,
    mut shot: impl FnMut() -> Result<Vec<u8>, Error>,
    destination: impl FnOnce(&[u8]) -> Result<PathBuf, Error>,
) -> Result<Snapshot, Error> {
    if config.expected_account.encode_utf16().count() > 250 {
        return Err("Слишком длинное имя аккаунта".into());
    }
    let post_title = config.expected_post.as_deref().map(str::trim);
    if let Some(title) = post_title {
        if config.expected_account.trim().is_empty()
            || title.is_empty()
            || title.encode_utf16().count() > 250
        {
            return Err("Для публикации укажите точное имя аккаунта и заголовок или видимый ID до 250 знаков".into());
        }
        if same(title, &[config.expected_account.trim()]) {
            return Err("Имя публикации должно отличаться от имени аккаунта".into());
        }
    }
    let confirm = |nodes: &[Node]| match post_title {
        Some(title) => post_authorization(config, title, nodes)
            .map(|_| Some(config.expected_account.trim().to_owned())),
        None => authorization(config, nodes),
    };
    if config.open_dashboard {
        if let Some(title) = post_title {
            navigate_post(config, title, &stop, &mut send)?;
        } else {
            navigate(config, &stop, &mut send)?;
        }
    }
    let mut current = Vec::new();
    if !wait(Duration::from_secs(14), &stop, || {
        check_screen(config, &mut send)?;
        current = read_nodes(config, &mut send)?;
        Ok(confirm(&current).is_ok())
    })? {
        confirm(&current)?;
    }
    let account = confirm(&current)?;
    if stop() {
        return Err("Задание остановлено".into());
    }
    let bytes = shot()?;
    if bytes.len() < 100 || bytes.len() > 32_000_000 {
        return Err("Снимок пуст или повреждён".into());
    }
    check_screen(config, &mut send)?;
    let after = read_nodes(config, &mut send)?;
    confirm(&after)?;
    let post = post_title
        .map(|title| stable_post(config, title, &current, &after))
        .transpose()?;
    let initial = extract(&current);
    let observed_period = post
        .is_none()
        .then(|| period(&current).filter(|p| period(&after) == Some(*p)))
        .flatten();
    let after_metrics = extract(&after);
    let confirmed = |m| {
        initial
            .get(&m)
            .copied()
            .filter(|v| after_metrics.get(&m) == Some(v))
    };
    let evidence = destination(&bytes)?;
    Ok(Snapshot {
        timestamp: crate::jobs::now(),
        platform: config.platform,
        account,
        period: observed_period,
        followers: post
            .is_none()
            .then(|| confirmed(Metric::Followers))
            .flatten(),
        views: post.as_ref().map_or_else(
            || confirmed(Metric::Views),
            |post| {
                post.metrics
                    .get(&PostMetric::Views)
                    .map(|value| value.count)
            },
        ),
        likes: post.as_ref().map_or_else(
            || confirmed(Metric::Likes),
            |post| {
                post.metrics
                    .get(&PostMetric::Likes)
                    .map(|value| value.count)
            },
        ),
        evidence,
        post,
    })
}

fn extract(nodes: &[Node]) -> BTreeMap<Metric, u64> {
    let mut values = BTreeMap::<Metric, BTreeSet<u64>>::new();
    for label in nodes.iter().flat_map(labels) {
        if let Some((kind, value)) = labeled_value(label) {
            values.entry(kind).or_default().insert(value);
        }
    }
    values
        .into_iter()
        .filter_map(|(kind, values)| {
            if values.len() == 1 {
                Some((kind, *values.first()?))
            } else {
                None
            }
        })
        .collect()
}

fn normalize_label(label: &str) -> String {
    label
        .trim()
        .replace(['\u{00a0}', '\u{202f}'], " ")
        .to_lowercase()
}

fn number_tail<'a>(value: &'a str, key: &str) -> Option<&'a str> {
    value.strip_prefix(key).or_else(|| value.strip_suffix(key))
}

fn labeled_value(label: &str) -> Option<(Metric, u64)> {
    let lower = normalize_label(label);
    let value = lower.as_str();
    for (kind, keys) in [
        (
            Metric::Followers,
            &[
                "followers",
                "subscribers",
                "подписчики",
                "подписчиков",
                "suscriptores",
                "seguidores",
            ][..],
        ),
        (
            Metric::Views,
            &[
                "views",
                "просмотры",
                "просмотров",
                "visualizaciones",
                "vistas",
            ][..],
        ),
        (
            Metric::Likes,
            &["likes", "отметки нравится", "лайки", "лайков", "me gusta"][..],
        ),
    ] {
        for key in keys {
            let tail = number_tail(value, key);
            if let Some(number) = tail.and_then(parse_count) {
                return Some((kind, number));
            }
        }
    }
    None
}

fn short_count(text: &str) -> (&str, u64) {
    let text = text.trim_matches(|c: char| c.is_whitespace() || c == ':' || c == '·');
    let mappings = [
        ("млн", 1_000_000u64),
        ("тыс", 1000),
        ("mil", 1000),
        ("k", 1000),
        ("к", 1000),
        ("m", 1_000_000),
    ];
    let text = text.trim_end_matches('.');
    mappings
        .into_iter()
        .find_map(|(suffix, n)| text.strip_suffix(suffix).map(|part| (part.trim(), n)))
        .unwrap_or((text, 1))
}

fn parse_count(text: &str) -> Option<u64> {
    let (number, multiplier) = short_count(text);
    if number.is_empty()
        || !number
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b' ' | b',' | b'.'))
    {
        return None;
    }
    if !number.as_bytes().first()?.is_ascii_digit() || !number.as_bytes().last()?.is_ascii_digit() {
        return None;
    }
    if multiplier > 1 {
        let decimal = number.replace(',', ".");
        let (whole, fraction) = decimal.split_once('.').unwrap_or((&decimal, ""));
        let whole = whole.parse::<u64>().ok()?;
        if fraction.len() > 3 {
            return None;
        }
        let fractional = if fraction.is_empty() {
            0
        } else {
            fraction.parse::<u64>().ok()?.checked_mul(multiplier)?
                / 10u64.pow(fraction.len() as u32)
        };
        whole.checked_mul(multiplier)?.checked_add(fractional)
    } else {
        let digits = number.split([' ', ',', '.']).collect::<Vec<_>>();
        let grouped = digits.len() == 1
            || digits[0].len() <= 3 && digits.iter().skip(1).all(|part| part.len() == 3);
        if grouped {
            digits.concat().parse::<u64>().ok()
        } else {
            None
        }
    }
}

fn period(nodes: &[Node]) -> Option<u32> {
    let mut found = BTreeSet::new();
    for label in nodes.iter().flat_map(labels) {
        let s = label.to_lowercase();
        let numeric = if let Some(rest) = s
            .strip_prefix("last ")
            .or_else(|| s.strip_prefix("последние "))
            .or_else(|| s.strip_prefix("últimos "))
            .or_else(|| s.strip_prefix("за "))
        {
            rest.split_whitespace()
                .next()
                .and_then(|part| part.parse::<u32>().ok())
        } else if matches!(
            s.as_str(),
            "today" | "сегодня" | "hoy" | "yesterday" | "вчера" | "ayer"
        ) {
            Some(1)
        } else {
            None
        };
        if let Some(days) = numeric.filter(|n| (1..=365).contains(n)) {
            found.insert(days);
        }
    }
    (found.len() == 1).then(|| found.first().copied()).flatten()
}

pub fn save_shot(phone: &str, platform: Platform, bytes: &[u8]) -> Result<PathBuf, Error> {
    let decoded = image::load_from_memory(bytes)?.to_luma8();
    let pixel_count = u64::from(decoded.width()) * u64::from(decoded.height());
    if pixel_count == 0 || !decoded.pixels().any(|pixel| pixel[0] > 28) {
        return Err("Экран вернул чёрный снимок".into());
    }
    let name = phone
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .take(50)
        .collect::<String>();
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_nanos();
    let dir = crate::prefs::data_path("analytics")?.join(name);
    std::fs::create_dir_all(&dir)?;
    let platform = platform.detail().2.trim_start_matches('@');
    let path = dir.join(format!("{stamp}-{platform}.jpg"));
    let mut file = std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&path)?;
    if let Err(e) = file.write_all(bytes).and_then(|_| file.sync_all()) {
        drop(file);
        let _ = std::fs::remove_file(&path);
        return Err(e.into());
    }
    Ok(path)
}

pub fn delta(current: &Snapshot, previous: &Snapshot, index: usize) -> Option<i128> {
    if current.post.is_some()
        || !current.shares_series(previous)
        || current.timestamp <= previous.timestamp
    {
        return None;
    }
    if index == 1 && (current.period.is_none() || current.period != previous.period) {
        return None;
    }
    Some(
        i128::from(*current.values().get(index)?.as_ref()?)
            - i128::from(*previous.values().get(index)?.as_ref()?),
    )
}

pub fn export(path: &std::path::Path, records: &[(&str, &Snapshot)]) -> std::io::Result<()> {
    let mut file = std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(path)?;
    file.write_all(
        "\u{feff}Телефон;Площадка;Аккаунт;Время;Период;Подписчики;Просмотры;Лайки;Снимок;Публикация;Период публикации;Комментарии;Поделились;Сохранения;Охват\r\n"
            .as_bytes(),
    )?;
    for (phone, item) in records {
        let post = item.post.as_ref();
        let show = |metric| {
            post.and_then(|post| post.metrics.get(&metric))
                .map_or_else(String::new, |value| value.display())
        };

        let text = [
            (*phone).to_owned(),
            item.platform.detail().0.into(),
            item.account.clone().unwrap_or_default(),
            i64::try_from(item.timestamp)
                .ok()
                .and_then(|seconds| chrono::DateTime::<chrono::Utc>::from_timestamp(seconds, 0))
                .map(|date| date.to_rfc3339())
                .unwrap_or_default(),
            if post.is_some() {
                String::new()
            } else {
                item.period.map_or(String::new(), |n| n.to_string())
            },
            item.followers.map_or(String::new(), |n| n.to_string()),
            if post.is_some() {
                show(PostMetric::Views)
            } else {
                item.views.map_or(String::new(), |n| n.to_string())
            },
            if post.is_some() {
                show(PostMetric::Likes)
            } else {
                item.likes.map_or(String::new(), |n| n.to_string())
            },
            item.evidence.display().to_string(),
            post.map_or_else(String::new, |post| post.identity.clone()),
            post.and_then(|post| post.window)
                .map_or_else(String::new, PostWindow::label),
            show(PostMetric::Comments),
            show(PostMetric::Shares),
            show(PostMetric::Saves),
            show(PostMetric::Reach),
        ]
        .map(|mut value| {
            if value.trim_start().starts_with(['=', '+', '-', '@']) {
                value.insert(0, '\'');
            }
            format!("\"{}\"", value.replace('"', "\"\""))
        })
        .join(";");
        write!(file, "{text}\r\n")?;
    }
    file.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn node(text: &str) -> Node {
        Node {
            package: "com.google.android.apps.youtube.creator".into(),
            id: String::new(),
            text: text.into(),
            description: String::new(),
            clickable: false,
        }
    }
    #[test]
    fn metrics_keep_units_and_reject_ambiguous_values() {
        assert_eq!(
            labeled_value("Подписчиков: 1,2 тыс."),
            Some((Metric::Followers, 1200))
        );
        assert_eq!(labeled_value("2 910 views"), Some((Metric::Views, 2910)));
        assert_eq!(labeled_value("1,2 views"), None);
        assert_eq!(labeled_value("17 profile views"), None);
        let data = extract(&[node("200 views"), node("500 views"), node("Likes: 42")]);
        assert_eq!(data.get(&Metric::Views), None);
        assert_eq!(data.get(&Metric::Likes), Some(&42));
    }
    #[test]
    fn evidence_is_persisted_only_from_verified_dashboard() {
        let config = Config {
            platform: Platform::Shorts,
            open_dashboard: false,
            expected_account: "Channel X".into(),
            expected_post: None,
        };
        let result=collect(&config,||false,|cmd|match cmd{
            "state"=>Ok(r#"{"screen":true,"locked":false,"package":"com.google.android.apps.youtube.creator"}"#.into()),
            "tree"=>Ok(r#"[
                {"package":"com.google.android.apps.youtube.creator","text":"Analytics"},
                {"package":"com.google.android.apps.youtube.creator","text":"Channel X"},
                {"package":"com.google.android.apps.youtube.creator","text":"Last 28 days"},
                {"package":"com.google.android.apps.youtube.creator","description":"1,200 views"}]"#.into()),
            _=>panic!("Read-only analytics issued wrong command")
        },||Ok(vec![3;256]),|bytes|{assert_eq!(bytes.len(),256);Ok(PathBuf::from("fixture.jpg"))}).unwrap();
        assert_eq!(result.views, Some(1200));
        assert_eq!(result.period, Some(28));
        assert_eq!(result.account.as_deref(), Some("Channel X"));
    }
    #[test]
    fn rejects_other_network_and_unconfirmed_account() {
        let config = Config {
            platform: Platform::Facebook,
            open_dashboard: false,
            expected_account: "Mine".into(),
            expected_post: None,
        };
        assert!(authorization(
            &config,
            &[
                node("Insights"),
                node("Mine"),
                node("Instagram"),
                node("Views 100")
            ]
        )
        .is_err());
        assert!(authorization(
            &config,
            &[
                node("Insights"),
                node("Other"),
                node("Facebook"),
                node("Views 100")
            ]
        )
        .is_err());
    }

    const STATE: &str =
        r#"{"screen":true,"locked":false,"package":"com.google.android.apps.youtube.creator"}"#;

    fn post_config(open_dashboard: bool) -> Config {
        Config {
            platform: Platform::Shorts,
            open_dashboard,
            expected_account: "@example".into(),
            expected_post: Some("Видео QA 1".into()),
        }
    }

    fn tree(nodes: &[Node]) -> String {
        serde_json::Value::Array(
            nodes
                .iter()
                .map(|node| {
                    serde_json::json!({
                        "package":node.package, "text":node.text, "description":node.description,
                        "id":node.id, "clickable":node.clickable,
                    })
                })
                .collect(),
        )
        .to_string()
    }

    fn post_nodes(title: &str) -> Vec<Node> {
        vec![
            node("@example"),
            node("Video analytics"),
            node(title),
            node("Lifetime"),
            node("Video views: 1 248"),
            node("Likes: 42"),
            node("Comments: 13"),
            node("Shares: 5"),
            node("Saves: 3"),
            node("Reach: 2,1 тыс."),
        ]
    }

    #[test]
    fn navigates_to_the_exact_post_and_confirms_its_counters() {
        let cfg = post_config(true);
        let mut stage = 0;
        let output = collect(
            &cfg,
            || false,
            |command| {
                if command == "state" {
                    return Ok(STATE.into());
                }
                if command == "tree" {
                    let click = |text| Node {
                        clickable: true,
                        ..node(text)
                    };
                    return Ok(tree(&match stage {
                        0 => vec![node("@example"), click("Content")],
                        1 => vec![
                            node("@example"),
                            node("Shorts"),
                            click("Видео QA 1"),
                            click("Видео QA 2"),
                        ],
                        2 => vec![node("@example"), node("Видео QA 1"), click("View insights")],
                        _ => post_nodes("Видео QA 1"),
                    }));
                }
                let selector: serde_json::Value =
                    serde_json::from_str(command.strip_prefix("click ").unwrap()).unwrap();
                assert_eq!(
                    selector["text"],
                    ["Content", "Видео QA 1", "View insights"][stage]
                );
                stage += 1;
                Ok("ok".into())
            },
            || Ok(vec![3; 256]),
            |_| Ok(PathBuf::from("fixture.jpg")),
        )
        .unwrap();
        assert_eq!(stage, 3);
        assert_eq!(output.count(), 6);
        assert_eq!(output.followers, None);
        let post = output.post.as_ref().unwrap();
        assert_eq!(post.identity, "Видео QA 1");
        assert_eq!(post.window, Some(PostWindow::Lifetime));
        assert_eq!(post.metrics[&PostMetric::Views].count, 1248);
        assert_eq!(post.metrics[&PostMetric::Reach].display(), "≈2100");
        let mut next = output.clone();
        next.timestamp += 1;
        next.post
            .as_mut()
            .unwrap()
            .metrics
            .get_mut(&PostMetric::Views)
            .unwrap()
            .count += 30;
        assert_eq!(next.post_delta(&output, PostMetric::Views), Some(30));
        assert_eq!(next.post_delta(&output, PostMetric::Reach), None);
        next.post.as_mut().unwrap().identity = "Видео QA 2".into();
        assert_eq!(next.post_delta(&output, PostMetric::Views), None);
    }

    #[test]
    fn rejects_changed_post_period_and_ambiguous_numbers() {
        let cfg = post_config(false);
        let before = post_nodes("Видео QA 1");
        let mut after = post_nodes("Видео QA 1");
        after.push(node("155 views"));
        let confirmed = stable_post(&cfg, "Видео QA 1", &before, &after).unwrap();
        assert!(!confirmed.metrics.contains_key(&PostMetric::Views));
        assert!(stable_post(&cfg, "Видео QA 1", &before, &post_nodes("Видео QA 2")).is_err());
        after[3] = node("Last 28 days");
        assert!(stable_post(&cfg, "Видео QA 1", &before, &after).is_err());
        assert_eq!(post_window(&[node("Today"), node("Yesterday")]), None);
        assert_eq!(post_window(&[node("Last 7 minutes")]), None);
        assert_eq!(
            post_window(&[node("За всё время")]),
            Some(PostWindow::Lifetime)
        );
        assert_eq!(
            post_window(&[node("Last 7 days")]),
            Some(PostWindow::Days(7))
        );
    }

    #[test]
    fn exported_post_metrics_keep_approximation_and_content_identity() {
        let config = post_config(false);
        let nodes = tree(&post_nodes("Видео QA 1"));
        let mut sample = collect(
            &config,
            || false,
            |command| match command {
                "state" => Ok(STATE.into()),
                "tree" => Ok(nodes.clone()),
                _ => panic!("Fixture should only read"),
            },
            || Ok(vec![3; 256]),
            |_| Ok(PathBuf::from("fixture.jpg")),
        )
        .unwrap();
        sample.post.as_mut().unwrap().identity = "=QA record".into();
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "phonehub-post-csv-{}-{unique}.csv",
            std::process::id()
        ));
        export(&path, &[("Испытание", &sample)]).unwrap();
        let raw = std::fs::read_to_string(&path).unwrap();
        std::fs::remove_file(path).unwrap();
        let mut lines = raw.lines();
        assert!(lines
            .next()
            .unwrap()
            .ends_with("Публикация;Период публикации;Комментарии;Поделились;Сохранения;Охват"));
        let item = lines.next().unwrap();
        assert!(item.contains("\"'=QA record\";\"Всё время\";\"13\";\"5\";\"3\";\"≈2100\""));
        assert!(item.contains(";\"1248\";\"42\";"));
        assert!(lines.next().is_none());
    }
}
