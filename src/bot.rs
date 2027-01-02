use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub mod daystats;

pub const CLOUD: &str = "https://api.telegram.org";
pub const CLOUD_LIMIT: u64 = 20 * 1024 * 1024;
pub const LOCAL_LIMIT: u64 = 2_000 * 1024 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub chat: i64,
    pub owner: Option<i64>,
    pub commands: bool,
    pub posting: bool,
    pub notifications: bool,
    pub video_topic: Option<i64>,
    pub links_topic: Option<i64>,
    pub commands_topic: Option<i64>,
    pub notices_topic: Option<i64>,
    pub stock_topic: Option<i64>,
    pub archive_topic: Option<i64>,
    pub archive_delete: bool,
    pub digest: crate::digest::Settings,
    pub daystats: daystats::Settings,
    pub phone: Option<String>,
    pub endpoint: String,
    pub media_root: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            chat: 0,
            owner: None,
            commands: false,
            posting: false,
            notifications: false,
            video_topic: None,
            links_topic: None,
            commands_topic: None,
            notices_topic: None,
            stock_topic: None,
            archive_topic: None,
            archive_delete: false,
            digest: crate::digest::Settings::default(),
            daystats: daystats::Settings::default(),
            phone: None,
            endpoint: CLOUD.into(),
            media_root: String::new(),
        }
    }
}

impl Settings {
    pub fn validate(&self) -> Result<(), String> {
        if self.chat == 0 {
            return Err("Укажите числовой ID разрешённого чата".into());
        }
        if (self.commands || self.notifications) && self.phone.as_deref().is_none_or(str::is_empty)
        {
            return Err("Для управления и уведомлений привяжите телефон".into());
        }
        if self.commands && self.chat < 0 && self.owner.is_none() {
            return Err("Для команд в группе нужен числовой ID владельца".into());
        }
        if self.owner.is_some_and(|id| id <= 0) {
            return Err("ID владельца должен быть положительным числом".into());
        }
        let topics = [
            self.video_topic,
            self.links_topic,
            self.commands_topic,
            self.notices_topic,
            self.stock_topic,
            self.archive_topic,
        ];
        if topics
            .into_iter()
            .any(|topic| topic.is_some_and(|id| id <= 0))
        {
            return Err("ID темы должен быть положительным числом".into());
        }
        if self.archive_topic.is_some() {
            if self.stock_topic.is_none() || self.stock_topic == self.archive_topic {
                return Err("Назначьте разные темы «Запасы» и «Архив»".into());
            }
            if self.phone.as_deref().is_none_or(str::is_empty) {
                return Err("Для архивирования привяжите телефон".into());
            }
        }
        if self.archive_delete && self.archive_topic.is_none() {
            return Err("Для удаления из запасов назначьте тему архива".into());
        }
        if self.posting && !self.commands {
            return Err("Для публикаций включите команды владельца".into());
        }
        if self.posting
            && self.video_topic.is_some()
            && (self.video_topic == self.stock_topic || self.video_topic == self.archive_topic)
        {
            return Err("Назначьте отдельную тему для публикаций".into());
        }
        self.digest.validate()?;
        self.daystats.validate()?;
        endpoint(&self.endpoint)?;
        Ok(())
    }

    pub fn permits_command(&self, sender: Option<i64>, thread: Option<i64>) -> bool {
        self.commands && belongs(self.commands_topic, thread) && self.is_owner(sender)
    }

    pub fn is_owner(&self, sender: Option<i64>) -> bool {
        sender.is_some() && self.owner.or_else(|| (self.chat > 0).then_some(self.chat)) == sender
    }

    pub fn permits_post_owner(&self, sender: Option<i64>) -> bool {
        self.posting && self.commands && self.is_owner(sender)
    }
}

pub fn belongs(config: Option<i64>, actual: Option<i64>) -> bool {
    config.is_none_or(|id| actual == Some(id))
}

/// Дела бота, которые привязываются к темам Telegram.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Video,
    Links,
    Commands,
    Stats,
    Stock,
    Archive,
}

impl Role {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_lowercase().as_str() {
            "видео" | "пост" | "посты" | "video" | "posts" => Some(Self::Video),
            "ссылки" | "ссылка" | "links" => Some(Self::Links),
            "команды" | "команда" | "commands" => Some(Self::Commands),
            "статистика" | "статистику" | "стата" | "stats" => Some(Self::Stats),
            "запасы" | "запас" | "stock" => Some(Self::Stock),
            "архив" | "archive" => Some(Self::Archive),
            _ => None,
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Video => "видео",
            Self::Links => "ссылки",
            Self::Commands => "команды",
            Self::Stats => "статистика",
            Self::Stock => "запасы",
            Self::Archive => "архив",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Help,
    Status,
    Queue,
    Stats,
    /// Аргумент после «каждый день»: время, «выкл» или ничего (показать текущее).
    StatsSchedule(Option<String>),
    /// Период статистики: «вчера», «неделя», «месяц», «год» или дата.
    StatsPeriod(String),
    /// Период статистики, который пока не поддержан.
    StatsHint,
    /// «/here» — привязать дела к этой теме; аргумент — конкретное дело.
    Here(Option<Role>),
    /// «/everywhere» — снять привязку дел к темам.
    Everywhere(Option<Role>),
    Links,
    LinkHistory(usize),
    Stop,
    Resume,
    Cancel(usize),
    /// «/retry N» — повторить задание, завершившееся ошибкой.
    Retry(usize),
    /// «/phones» — телефоны и их состояние.
    Phones,
    /// «/feed <площадка> <минуты> [человек] [фон] [безмодели]» — сессия ленты.
    Feed {
        platform: String,
        minutes: u32,
        human: bool,
        background: bool,
        vision: bool,
        open_app: bool,
        recover: bool,
    },
    /// «/check <площадка> [маршрут]» — пробный прогон маршрута.
    Check {
        platform: String,
        route: Option<String>,
    },
    /// «/measure <площадка> [период]» — снять статистику.
    Measure {
        platform: String,
        period: Option<String>,
    },
    /// «/routes» — маршруты площадок.
    Routes,
    /// «/route <площадка>» — шаги маршрута.
    Route(String),
    /// «/rollback <площадка> да» — вернуть предыдущую ревизию маршрута.
    Rollback {
        platform: String,
        confirmed: bool,
    },
    /// «/backup [папка]» — создать резервную копию.
    Backup(Option<String>),
    /// «/backups [папка]» — список резервных копий.
    Backups(Option<String>),
    /// «/restore N да» — подготовить профиль из резервной копии.
    Restore {
        index: usize,
        confirmed: bool,
    },
    /// «/rules» — правила расписания.
    Rules,
    /// «/rule <вид> <площадка> [минуты] <время> <дни> [название]» — новое правило.
    RuleAdd {
        kind: String,
        platform: String,
        minutes: Option<u32>,
        time: String,
        days: String,
        name: String,
    },
    /// «/rule delete N да» — удалить правило.
    RuleDelete {
        index: usize,
        confirmed: bool,
    },
    /// «/settings» — настройки программы без секретов.
    Settings,
    /// «/journal [N]» — последние строки журнала.
    Journal(usize),
    /// «/recent [N]» — недавно завершённые задания телефона.
    Recent(usize),
    /// «/first» — отправить на публикацию первое готовое задание.
    First,
    /// «/stop all» и «/resume all» — пауза всех телефонов программы.
    All { pause: bool },
    /// Команда телефону: «/state», «/health», «/wake», «/lock», «/home»,
    /// «/back», «/unlock», «/shot», «/tree».
    Device(DeviceCommand),
    /// «/open <пакет>» — открыть приложение на телефоне.
    Open(String),
    /// «/text <текст>» — ввести текст в открытое на телефоне поле.
    Text(String),
    /// «/swipe <направление>» — свайп вверх, вниз, влево или вправо.
    Swipe(Swipe),
    /// «/files» — файлы в папке Download/PhoneHub на телефоне.
    Files,
    /// «/get <имя>» — скачать файл с телефона на компьютер.
    Get(String),
    /// «/put <путь>» — отправить файл с компьютера на телефон.
    Put(String),
    /// «/share <имя>» — открыть на телефоне меню «Поделиться».
    Share(String),
    /// «/record <start|stop|status>» — запись экрана телефона.
    Record(Record),
    /// «/feed topics|exclude|langs <текст>» — что смотреть и на каком языке.
    FeedInterests {
        field: InterestField,
        value: String,
    },
    /// «/feed interests|tuning|report» — вкусы, настройка лент, отчёт.
    FeedShow(FeedView),
    /// «/route <площадка> export <путь>» — сохранить копию маршрута.
    RouteExport { platform: String, path: String },
    /// «/route <площадка> import <путь> [да]» — импорт маршрута из файла.
    RouteImport {
        platform: String,
        path: String,
        confirmed: bool,
    },
    /// «/route <площадка> use <ссылка> [да]» — назначить маршрут площадке.
    RouteUse {
        platform: String,
        reference: String,
        confirmed: bool,
    },
    /// «/route <площадка> del <N> [да]» — удалить шаг маршрута.
    RouteDelete {
        platform: String,
        step: usize,
        confirmed: bool,
    },
    /// «/route <площадка> move <N> <M>» — переставить шаг маршрута.
    RouteMove {
        platform: String,
        from: usize,
        to: usize,
    },
    /// «/route <площадка> add [N] <операция> …» — добавить шаг маршрута.
    RouteAdd {
        platform: String,
        position: Option<usize>,
        spec: String,
    },
    /// «/route <площадка> recipe <файл> <ключ> [да]» — рецепт PhoneAgent.
    RouteRecipe {
        platform: String,
        path: String,
        key: String,
        confirmed: bool,
    },
    /// «/recipes <файл>» — ключи рецептов в файле PhoneAgent.
    Recipes(String),
    /// «/rule on|off <N>» — включить или выключить правило расписания.
    RuleToggle { index: usize, enabled: bool },
    /// «/plans» — планы сессий ленты.
    Plans,
    /// «/plan <площадка> <окно> <минуты> <дни> [название]» — новый план.
    PlanAdd {
        platform: String,
        window: String,
        minutes: String,
        days: String,
        name: String,
    },
    /// «/plan on|off <N>» — включить или выключить план.
    PlanToggle { index: usize, enabled: bool },
    /// «/plan delete <N> [да]» — удалить план.
    PlanDelete { index: usize, confirmed: bool },
    /// «/profiles» — профили программы.
    Profiles,
    /// «/profile next <N> [да]» — профиль для следующего запуска.
    ProfileNext { index: usize, confirmed: bool },
    /// «/set <имя> <вкл|выкл>» — изменить настройку программы.
    Set { name: String, value: bool },
    /// «/name <имя>» — имя телефона в программе.
    Name(String),
    /// «/group <группа>» — группа телефона.
    Group(String),
    /// «/network [start <адрес>|stop|pair|forget]» — подключение по сети.
    Network(NetworkCommand),
    /// «/watch [set <папка> …|on|off]» — правило папки с видео.
    Watch(WatchCommand),
    /// «/summary [дней]» — сводка разбора ленты.
    Summary(u64),
    /// «/analyze» — разобрать накопленные кадры.
    Analyze,
    /// «/stats export <путь> [дней]» — выгрузить статистику в CSV.
    StatsExport { path: String, days: u64 },
    /// «/link <адрес> [заметка]» — сохранить ссылку в подборку.
    Link { address: String, note: String },
    /// «/saved [N]» — последние сохранённые ссылки.
    Saved(usize),
    /// Команда не разобрана: подсказать владельцу.
    Unknown(String),
}

/// Команда телефону, ответ на которую приходит отдельным сообщением.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceCommand {
    State,
    Health,
    Wake,
    Lock,
    Home,
    Back,
    Unlock,
    Shot,
    Tree,
    /// «/harvest» — забрать ссылки, которыми поделились на телефоне.
    Links,
}

/// Направление свайпа.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Swipe {
    Up,
    Down,
    Left,
    Right,
}

/// Запись экрана телефона.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Record {
    Start,
    Stop,
    Status,
}

/// Поле вкусов ленты.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InterestField {
    Topics,
    Excluded,
    Languages,
}

/// Что показать о ленте.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FeedView {
    Interests,
    Tuning,
    Report,
}

/// Команда управления сетью.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NetworkCommand {
    Status,
    Start(String),
    Stop,
    Pair,
    Forget,
}

/// Команда правила папки с видео.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WatchCommand {
    Show,
    On,
    Off,
    Set {
        folder: String,
        targets: Vec<String>,
        publish: bool,
        audience: Option<bool>,
    },
}

impl Command {
    /// Меняет ли команда состояние: такие команды принимаются только свежими.
    pub fn mutates(&self) -> bool {
        !matches!(
            self,
            Self::Help
                | Self::Status
                | Self::Queue
                | Self::Stats
                | Self::StatsPeriod(_)
                | Self::StatsHint
                | Self::Links
                | Self::LinkHistory(_)
                | Self::Phones
                | Self::Routes
                | Self::Route(_)
                | Self::Backups(_)
                | Self::Rules
                | Self::Settings
                | Self::Journal(_)
                | Self::Recent(_)
                | Self::Plans
                | Self::Profiles
                | Self::Summary(_)
                | Self::FeedShow(_)
                | Self::Recipes(_)
                | Self::Network(NetworkCommand::Status)
                | Self::Watch(WatchCommand::Show)
                | Self::Saved(_)
                | Self::Unknown(_)
        )
    }
}

/// Слова подтверждения: «да» или «yes».
fn confirmed(word: &str) -> bool {
    matches!(word.to_lowercase().as_str(), "да" | "yes")
}

/// Номер из команды: «3» или «#3» → 2 (с нуля). Ноль и мусор → None.
fn index(word: &str) -> Option<usize> {
    word.trim_start_matches('#')
        .parse::<usize>()
        .ok()
        .and_then(|value| value.checked_sub(1))
}

/// Число в границах.
fn bounded<T>(word: &str, low: T, high: T) -> Option<T>
where
    T: std::str::FromStr + PartialOrd + Copy,
{
    word.parse::<T>()
        .ok()
        .filter(|value| *value >= low && *value <= high)
}

/// Хвост команды, который может заканчиваться подтверждением: «… да».
fn with_confirmation(rest: &str) -> (&str, bool) {
    let rest = rest.trim();
    match rest.rsplit_once(char::is_whitespace) {
        Some((head, tail)) if confirmed(tail) => (head.trim_end(), true),
        _ => (rest, false),
    }
}

/// Текст после первого слова команды.
fn after_first(rest: &str) -> &str {
    rest.split_once(char::is_whitespace)
        .map(|(_, tail)| tail.trim())
        .unwrap_or_default()
}

/// Включено или выключено: «вкл», «on», «да» или «выкл», «off», «нет».
fn on_off(word: &str) -> Option<bool> {
    match word.to_lowercase().as_str() {
        "вкл" | "on" | "да" | "yes" | "1" => Some(true),
        "выкл" | "off" | "нет" | "no" | "0" => Some(false),
        _ => None,
    }
}

/// Имя файла на телефоне: без путей и переходов вверх.
fn plain_name(text: &str) -> Option<String> {
    let name = text.trim();
    let safe = !name.is_empty()
        && name.chars().count() <= 200
        && !name.contains(['/', '\\', '\r', '\n'])
        && !name.contains("..");
    safe.then(|| name.to_owned())
}

/// Путь и число в конце строки: «C:\отчёты\stats.csv 30» → (путь, 30).
fn path_with_days(rest: &str, default: u64) -> Option<(&str, u64)> {
    let rest = rest.trim();
    if rest.is_empty() {
        return None;
    }
    if let Some((head, tail)) = rest.rsplit_once(char::is_whitespace) {
        if let Some(days) = tail
            .parse::<u64>()
            .ok()
            .filter(|value| (1..=3650).contains(value))
        {
            return Some((head.trim_end(), days));
        }
    }
    Some((rest, default))
}

/// Все телефоны: «all» или «все».
fn is_all(word: &str) -> bool {
    matches!(word.to_lowercase().as_str(), "all" | "все")
}

/// «/feed …»: сессия ленты или её настройки.
fn parse_feed(rest: &str) -> Option<Command> {
    let mut args = rest.split_whitespace();
    let first = args.next()?;
    let lower = first.to_lowercase();
    let field = match lower.as_str() {
        "topics" | "темы" => Some(InterestField::Topics),
        "exclude" | "минус" | "исключить" => Some(InterestField::Excluded),
        "langs" | "языки" => Some(InterestField::Languages),
        "interests" | "вкусы" => {
            return (args.next().is_none()).then_some(Command::FeedShow(FeedView::Interests));
        }
        "tuning" | "настройка" => {
            return (args.next().is_none()).then_some(Command::FeedShow(FeedView::Tuning));
        }
        "report" | "отчёт" | "отчет" => {
            return (args.next().is_none()).then_some(Command::FeedShow(FeedView::Report));
        }
        _ => None,
    };
    if let Some(field) = field {
        return Some(Command::FeedInterests {
            field,
            value: after_first(rest).to_owned(),
        });
    }
    let platform = first.to_owned();
    let minutes = bounded(args.next()?, 1u32, 240)?;
    let mut human = false;
    let mut background = false;
    let mut vision = true;
    let mut open_app = true;
    let mut recover = true;
    for flag in args {
        match flag.to_lowercase().as_str() {
            "человек" | "human" => human = true,
            "фон" | "background" => background = true,
            "безмодели" | "nomodel" => vision = false,
            "безоткрытия" | "noopen" => open_app = false,
            "безвосстановления" | "norecover" => recover = false,
            _ => return None,
        }
    }
    Some(Command::Feed {
        platform,
        minutes,
        human,
        background,
        vision,
        open_app,
        recover,
    })
}

/// «/route <площадка> …»: шаги маршрута и их правка.
fn parse_route(rest: &str) -> Option<Command> {
    let (platform, body) = match rest.split_once(char::is_whitespace) {
        Some((platform, body)) => (platform, body.trim()),
        None => (rest, ""),
    };
    let platform = platform.to_owned();
    let mut args = body.split_whitespace();
    let Some(first) = args.next() else {
        return Some(Command::Route(platform));
    };
    let tail = after_first(body);
    match first.to_lowercase().as_str() {
        "export" | "экспорт" => {
            let path = tail.to_owned();
            (!path.is_empty()).then_some(Command::RouteExport { platform, path })
        }
        "import" | "импорт" => {
            let (path, confirmed) = with_confirmation(tail);
            (!path.is_empty()).then(|| Command::RouteImport {
                platform,
                path: path.to_owned(),
                confirmed,
            })
        }
        "use" | "назначить" => {
            let (reference, confirmed) = with_confirmation(tail);
            (!reference.is_empty()).then(|| Command::RouteUse {
                platform,
                reference: reference.to_owned(),
                confirmed,
            })
        }
        "del" | "delete" | "удалить" => {
            let step = index(args.next()?)?;
            let confirmed = args.next().is_some_and(confirmed);
            (args.next().is_none()).then_some(Command::RouteDelete {
                platform,
                step,
                confirmed,
            })
        }
        "move" | "переместить" => {
            let from = index(args.next()?)?;
            let to = index(args.next()?)?;
            (args.next().is_none()).then_some(Command::RouteMove { platform, from, to })
        }
        "add" | "добавить" => {
            let mut words = tail.split_whitespace();
            let position = words
                .clone()
                .next()
                .and_then(|word| word.parse::<usize>().ok())
                .filter(|value| *value >= 1);
            if position.is_some() {
                words.next();
            }
            let spec = words.collect::<Vec<_>>().join(" ");
            (!spec.is_empty()).then_some(Command::RouteAdd {
                platform,
                position,
                spec,
            })
        }
        "recipe" | "рецепт" => {
            let (body, confirmed) = with_confirmation(tail);
            let (path, key) = body.rsplit_once(char::is_whitespace)?;
            Some(Command::RouteRecipe {
                platform,
                path: path.trim().to_owned(),
                key: key.trim().to_owned(),
                confirmed,
            })
        }
        _ => None,
    }
}

/// «/rule …» и «/rules»: правила расписания.
fn parse_rule(rest: &str) -> Option<Command> {
    let tokens: Vec<&str> = rest.split_whitespace().collect();
    let Some(first) = tokens.first() else {
        return Some(Command::Rules);
    };
    let lower = first.to_lowercase();
    if matches!(lower.as_str(), "delete" | "удалить") {
        let index = index(tokens.get(1)?)?;
        let confirmed = tokens.get(2).is_some_and(|word| confirmed(word));
        if tokens.len() > 3 {
            return None;
        }
        return Some(Command::RuleDelete { index, confirmed });
    }
    for (words, enabled) in [
        (["on", "вкл", "включить"], true),
        (["off", "выкл", "выключить"], false),
    ] {
        if words.contains(&lower.as_str()) {
            return (tokens.len() == 2)
                .then(|| index(tokens[1]))
                .flatten()
                .map(|index| Command::RuleToggle { index, enabled });
        }
    }
    let platform = (*tokens.get(1)?).to_owned();
    let mut tail = tokens[2..].iter();
    let minutes = tail
        .clone()
        .next()
        .and_then(|value| value.parse::<u32>().ok())
        .filter(|value| (1..=240).contains(value));
    if minutes.is_some() {
        tail.next();
    }
    let time = (*tail.next()?).to_owned();
    let mut days: Vec<&str> = Vec::new();
    while let Some(token) = tail.clone().next() {
        if day_mask(token).is_none() {
            break;
        }
        days.push(*token);
        tail.next();
    }
    Some(Command::RuleAdd {
        kind: (*first).to_owned(),
        platform,
        minutes,
        time,
        days: days.join(" "),
        name: tail.copied().collect::<Vec<_>>().join(" "),
    })
}

/// «/plan …»: планы сессий ленты.
fn parse_plan(rest: &str) -> Option<Command> {
    let tokens: Vec<&str> = rest.split_whitespace().collect();
    let first = *tokens.first()?;
    let lower = first.to_lowercase();
    if matches!(lower.as_str(), "delete" | "удалить") {
        let index = index(tokens.get(1)?)?;
        let confirmed = tokens.get(2).is_some_and(|word| confirmed(word));
        if tokens.len() > 3 {
            return None;
        }
        return Some(Command::PlanDelete { index, confirmed });
    }
    for (words, enabled) in [
        (["on", "вкл", "включить"], true),
        (["off", "выкл", "выключить"], false),
    ] {
        if words.contains(&lower.as_str()) {
            return (tokens.len() == 2)
                .then(|| index(tokens[1]))
                .flatten()
                .map(|index| Command::PlanToggle { index, enabled });
        }
    }
    let platform = first.to_owned();
    let window = (*tokens.get(1)?).to_owned();
    let minutes = (*tokens.get(2)?).to_owned();
    let mut days: Vec<&str> = Vec::new();
    let mut at = 3;
    while let Some(token) = tokens.get(at) {
        if day_mask(token).is_none() {
            break;
        }
        days.push(*token);
        at += 1;
    }
    if days.is_empty() {
        return None;
    }
    Some(Command::PlanAdd {
        platform,
        window,
        minutes,
        days: days.join(" "),
        name: tokens[at..].join(" "),
    })
}

/// «/network …»: подключение телефонов по сети.
fn parse_network(rest: &str) -> Option<Command> {
    let mut args = rest.split_whitespace();
    let Some(first) = args.next() else {
        return Some(Command::Network(NetworkCommand::Status));
    };
    let command = match first.to_lowercase().as_str() {
        "start" | "запустить" => {
            return Some(Command::Network(NetworkCommand::Start(
                after_first(rest).to_owned(),
            )));
        }
        "stop" | "остановить" => NetworkCommand::Stop,
        "pair" | "привязать" => NetworkCommand::Pair,
        "forget" | "отвязать" => NetworkCommand::Forget,
        _ => return None,
    };
    (args.next().is_none()).then_some(Command::Network(command))
}

/// «/watch …»: правило папки с видео.
fn parse_watch(rest: &str) -> Option<Command> {
    let mut args = rest.split_whitespace();
    let Some(first) = args.next() else {
        return Some(Command::Watch(WatchCommand::Show));
    };
    let command = match first.to_lowercase().as_str() {
        "on" | "вкл" => WatchCommand::On,
        "off" | "выкл" => WatchCommand::Off,
        "set" | "задать" => return watch_set(after_first(rest)),
        _ => return None,
    };
    (args.next().is_none()).then_some(Command::Watch(command))
}

/// «/watch set <папка> [площадки…] [авто|проба] [дети|недети]»: ключевые
/// слова читаются с конца строки, всё остальное — папка.
fn watch_set(body: &str) -> Option<Command> {
    let mut tokens: Vec<&str> = body.split_whitespace().collect();
    let mut targets: Vec<String> = Vec::new();
    let mut publish = false;
    let mut audience = None;
    while let Some(last) = tokens.last() {
        let lower = last.to_lowercase();
        if let Some(platform) = crate::bot_ops::posting_platform(&lower) {
            targets.push(crate::bot_ops::platform_key(platform).to_owned());
        } else if matches!(lower.as_str(), "авто" | "auto") {
            publish = true;
        } else if matches!(lower.as_str(), "проба" | "пробный" | "trial") {
            publish = false;
        } else if matches!(lower.as_str(), "дети" | "kids") {
            audience = Some(true);
        } else if matches!(lower.as_str(), "недети" | "не-дети" | "взрослые" | "general") {
            audience = Some(false);
        } else {
            break;
        }
        tokens.pop();
    }
    let folder = tokens.join(" ");
    if folder.is_empty() {
        return None;
    }
    targets.reverse();
    Some(Command::Watch(WatchCommand::Set {
        folder,
        targets,
        publish,
        audience,
    }))
}

pub fn parse_command(text: &str, bot_name: &str) -> Option<Command> {
    let text = text.trim();
    let (head, rest) = match text.split_once(char::is_whitespace) {
        Some((head, rest)) => (head, rest.trim()),
        None => (text, ""),
    };
    let command = head.strip_prefix('/')?;
    let raw = if let Some((verb, address)) = command.split_once('@') {
        if bot_name.is_empty() || !address.eq_ignore_ascii_case(bot_name) {
            return None;
        }
        verb
    } else {
        command
    };
    let verb = raw.to_ascii_lowercase();
    let mut args = rest.split_whitespace();
    if verb == "stats" {
        if rest.is_empty() {
            return Some(Command::Stats);
        }
        if args.next().is_some_and(|word| word.eq_ignore_ascii_case("export")) {
            let (path, days) = path_with_days(after_first(rest), 30)?;
            return Some(Command::StatsExport {
                path: path.to_owned(),
                days,
            });
        }
        return match daystats::parse_stats_command(text, bot_name) {
            Some(daystats::StatsCommand::Schedule(argument)) => {
                Some(Command::StatsSchedule(argument))
            }
            _ => {
                let period = rest.split_whitespace().collect::<Vec<_>>().join(" ");
                if crate::analytics::StatsPeriod::parse(&period).is_some() {
                    Some(Command::StatsPeriod(period))
                } else {
                    Some(Command::StatsHint)
                }
            }
        };
    }
    // Команды, которые берут весь хвост строки: путь или текст с пробелами.
    match verb.as_str() {
        "backup" | "backups" => {
            let folder = (!rest.is_empty()).then(|| rest.to_owned());
            return Some(if verb == "backup" {
                Command::Backup(folder)
            } else {
                Command::Backups(folder)
            });
        }
        "text" => return Some(Command::Text(rest.to_owned())),
        "put" => return Some(Command::Put(rest.to_owned())),
        "get" => return Some(Command::Get(plain_name(rest)?)),
        "share" => return Some(Command::Share(plain_name(rest)?)),
        "open" => {
            let package = args.next()?;
            return crate::scenario::package_valid(package).then(|| Command::Open(package.to_owned()));
        }
        "name" => return Some(Command::Name(rest.to_owned())),
        "group" => return Some(Command::Group(rest.to_owned())),
        "recipes" => return Some(Command::Recipes(rest.to_owned())),
        "link" => {
            let address = args.next()?.to_owned();
            let note = args.collect::<Vec<_>>().join(" ");
            return Some(Command::Link { address, note });
        }
        "feed" => return parse_feed(rest),
        "route" => return parse_route(rest),
        "rule" | "rules" => return parse_rule(rest),
        "plan" => return parse_plan(rest),
        "watch" => return parse_watch(rest),
        "network" => return parse_network(rest),
        _ => {}
    }
    let cmd = match verb.as_str() {
        "start" | "help" => Command::Help,
        "status" => Command::Status,
        "queue" => Command::Queue,
        "retry" | "повтор" => Command::Retry(index(args.next()?)?),
        "links" => match args.next() {
            None => Command::Links,
            Some(value) => {
                let limit = if matches!(value.to_lowercase().as_str(), "все" | "всё" | "all") {
                    50
                } else {
                    bounded(value, 1usize, 200)?
                };
                Command::LinkHistory(limit)
            }
        },
        "stop" => match args.next() {
            None => Command::Stop,
            Some(word) if is_all(word) => Command::All { pause: true },
            Some(_) => return None,
        },
        "resume" => match args.next() {
            None => Command::Resume,
            Some(word) if is_all(word) => Command::All { pause: false },
            Some(_) => return None,
        },
        "cancel" => Command::Cancel(index(args.next()?)?),
        "phones" => Command::Phones,
        "saved" => Command::Saved(match args.next() {
            None => 20,
            Some(value) => {
                if matches!(value.to_lowercase().as_str(), "все" | "всё" | "all") {
                    200
                } else {
                    bounded(value, 1usize, 200)?
                }
            }
        }),
        "recent" => Command::Recent(match args.next() {
            None => 15,
            Some(value) => bounded(value, 1usize, 50)?,
        }),
        "first" => Command::First,
        "state" => Command::Device(DeviceCommand::State),
        "health" => Command::Device(DeviceCommand::Health),
        "wake" => Command::Device(DeviceCommand::Wake),
        "lock" => Command::Device(DeviceCommand::Lock),
        "home" => Command::Device(DeviceCommand::Home),
        "back" => Command::Device(DeviceCommand::Back),
        "unlock" => Command::Device(DeviceCommand::Unlock),
        "shot" => Command::Device(DeviceCommand::Shot),
        "tree" => Command::Device(DeviceCommand::Tree),
        "harvest" => Command::Device(DeviceCommand::Links),
        "files" => Command::Files,
        "swipe" => Command::Swipe(match args.next()?.to_lowercase().as_str() {
            "вверх" | "up" => Swipe::Up,
            "вниз" | "down" => Swipe::Down,
            "влево" | "left" => Swipe::Left,
            "вправо" | "right" => Swipe::Right,
            _ => return None,
        }),
        "record" => Command::Record(match args.next()?.to_lowercase().as_str() {
            "start" | "старт" => Record::Start,
            "stop" | "стоп" => Record::Stop,
            "status" | "статус" => Record::Status,
            _ => return None,
        }),
        "check" => {
            let platform = args.next()?.to_owned();
            let route = args.next().map(str::to_owned);
            if args.next().is_some() {
                return None;
            }
            Command::Check { platform, route }
        }
        "measure" => {
            let platform = args.next()?.to_owned();
            let period = args.by_ref().collect::<Vec<_>>().join(" ");
            Command::Measure {
                platform,
                period: (!period.is_empty()).then_some(period),
            }
        }
        "routes" => Command::Routes,
        "rollback" => {
            let platform = args.next()?.to_owned();
            let confirmed = args.next().is_some_and(confirmed);
            if args.next().is_some() {
                return None;
            }
            Command::Rollback { platform, confirmed }
        }
        "restore" => {
            let position = index(args.next()?)?;
            let confirmed = args.next().is_some_and(confirmed);
            if args.next().is_some() {
                return None;
            }
            Command::Restore {
                index: position,
                confirmed,
            }
        }
        "plans" => Command::Plans,
        "profiles" => Command::Profiles,
        "profile" => match args.next()?.to_lowercase().as_str() {
            "next" | "следующий" => {
                let position = index(args.next()?)?;
                let confirmed = args.next().is_some_and(confirmed);
                Command::ProfileNext {
                    index: position,
                    confirmed,
                }
            }
            _ => return None,
        },
        "settings" => Command::Settings,
        "set" => {
            let name = args.next()?.to_lowercase();
            let value = on_off(args.next()?)?;
            Command::Set { name, value }
        }
        "summary" => Command::Summary(match args.next() {
            None => 7,
            Some(value) => bounded(value, 1u64, 3650)?,
        }),
        "analyze" => Command::Analyze,
        "journal" => Command::Journal(match args.next() {
            None => 15,
            Some(value) => bounded(value, 1usize, 50)?,
        }),
        "here" | "everywhere" => {
            let role = match args.next() {
                None => None,
                Some(word) => Some(Role::parse(word)?),
            };
            if verb == "here" {
                Command::Here(role)
            } else {
                Command::Everywhere(role)
            }
        }
        _ => return None,
    };
    (args.next().is_none()).then_some(cmd)
}

/// День недели или группа дней: «пн»…«вс», «все», «будни», «выходные».
pub fn day_mask(value: &str) -> Option<[bool; 7]> {
    match value.trim().to_lowercase().as_str() {
        "пн" => Some([true, false, false, false, false, false, false]),
        "вт" => Some([false, true, false, false, false, false, false]),
        "ср" => Some([false, false, true, false, false, false, false]),
        "чт" => Some([false, false, false, true, false, false, false]),
        "пт" => Some([false, false, false, false, true, false, false]),
        "сб" => Some([false, false, false, false, false, true, false]),
        "вс" => Some([false, false, false, false, false, false, true]),
        "все" | "all" => Some([true; 7]),
        "будни" => Some([true, true, true, true, true, false, false]),
        "выходные" => Some([false, false, false, false, false, true, true]),
        _ => None,
    }
}

pub fn endpoint(value: &str) -> Result<(String, bool), String> {
    let value = value.trim();
    let parsed = url::Url::parse(if value.is_empty() { CLOUD } else { value })
        .map_err(|_| "Некорректный адрес Bot API")?;
    let host = parsed
        .host_str()
        .ok_or("В адресе Bot API отсутствует сервер")?;
    let local = matches!(host, "localhost" | "127.0.0.1" | "[::1]");
    if !(parsed.scheme() == "https" || parsed.scheme() == "http" && local)
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return Err("Для Bot API нужен HTTPS или HTTP на локальном компьютере".into());
    }
    let base = parsed.as_str().trim_end_matches('/').to_owned();
    Ok((base, local))
}

pub fn local_media(root: &Path, file: &Path) -> Result<PathBuf, String> {
    if !file.is_absolute() {
        return Err("Путь к файлу локального Bot API относительный".into());
    }
    let root = root
        .canonicalize()
        .map_err(|_| "Папка файлов локального Bot API недоступна")?;
    let file = file
        .canonicalize()
        .map_err(|_| "Файл локального Bot API недоступен")?;
    if !root.is_dir() || !file.starts_with(&root) || !file.is_file() {
        return Err("Файл находится вне настроенной папки Bot API".into());
    }
    Ok(file)
}

#[derive(Clone, Default)]
pub struct Reply {
    pub text: String,
    pub thread: Option<i64>,
    /// Ряды кнопок под сообщением: (подпись, данные обратного вызова).
    pub buttons: Vec<Vec<(String, String)>>,
}

pub enum Outbound {
    Reply(Reply),
    /// Снимок экрана телефона: подпись и байты изображения.
    Photo(Reply, Vec<u8>),
    Archive(crate::posting::TelegramArchive),
    Digest(crate::digest::Request),
    PostResult(crate::posting::TelegramRequest, Result<String, String>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SendError {
    Rejected,
    Unconfirmed,
}

pub fn send_reply_checked(
    client: &ureq::Agent,
    api: &str,
    chat: i64,
    message: Reply,
) -> Result<(), SendError> {
    let mut length = 0;
    let text = message
        .text
        .chars()
        .take_while(|character| {
            length += character.len_utf16();
            length <= 4000
        })
        .collect::<String>();
    if text.trim().is_empty() {
        return Err(SendError::Rejected);
    }
    let mut data =
        serde_json::json!({"chat_id":chat,"text":text,"link_preview_options":{"is_disabled":true}});
    if !message.buttons.is_empty() {
        let keys = message
            .buttons
            .iter()
            .map(|row| {
                row.iter()
                    .map(|(label, callback)| {
                        serde_json::json!({"text": label, "callback_data": callback})
                    })
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();
        data["reply_markup"] = serde_json::json!({"inline_keyboard": keys});
    }
    if let Some(thread) = message.thread {
        data["message_thread_id"] = thread.into();
    }
    let response = client
        .post(&format!("{api}/sendMessage"))
        .header("Content-Type", "application/json")
        .send(data.to_string().as_bytes())
        .map_err(|error| match error {
            ureq::Error::StatusCode(400 | 401 | 403 | 404 | 429) => SendError::Rejected,
            _ => SendError::Unconfirmed,
        })?;
    let result: serde_json::Value =
        crate::inbox::decode(response).map_err(|_| SendError::Unconfirmed)?;
    if !result["message_id"].as_i64().is_some_and(|id| id > 0) {
        return Err(SendError::Unconfirmed);
    }
    Ok(())
}

pub fn send_reply(
    client: &ureq::Agent,
    api: &str,
    chat: i64,
    message: Reply,
) -> Result<(), String> {
    send_reply_checked(client, api, chat, message).map_err(|error| match error {
        SendError::Rejected => "Telegram отклонил сообщение".into(),
        SendError::Unconfirmed => "Telegram не подтвердил отправку сообщения".into(),
    })
}

/// Поле multipart-тела для снимка.
fn multipart_field(body: &mut Vec<u8>, boundary: &str, name: &str, value: &str) {
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
        )
        .as_bytes(),
    );
}

/// Отправить снимок экрана в чат: текст сообщения становится подписью.
pub fn send_photo(
    client: &ureq::Agent,
    api: &str,
    chat: i64,
    message: Reply,
    bytes: &[u8],
) -> Result<(), SendError> {
    let (name, mime) = if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        ("shot.jpg", "image/jpeg")
    } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        ("shot.png", "image/png")
    } else {
        return Err(SendError::Rejected);
    };
    if bytes.len() > 10 * 1024 * 1024 {
        return Err(SendError::Rejected);
    }
    let mut length = 0;
    let caption: String = message
        .text
        .chars()
        .take_while(|character| {
            length += character.len_utf16();
            length <= 1000
        })
        .collect();
    let boundary = format!(
        "phonehub{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    );
    let mut body = Vec::with_capacity(bytes.len() + 512);
    multipart_field(&mut body, &boundary, "chat_id", &chat.to_string());
    if let Some(thread) = message.thread {
        multipart_field(&mut body, &boundary, "message_thread_id", &thread.to_string());
    }
    if !caption.trim().is_empty() {
        multipart_field(&mut body, &boundary, "caption", caption.trim());
    }
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"photo\"; filename=\"{name}\"\r\nContent-Type: {mime}\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(bytes);
    body.extend_from_slice(b"\r\n");
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    let response = client
        .post(&format!("{api}/sendPhoto"))
        .header(
            "Content-Type",
            &format!("multipart/form-data; boundary={boundary}"),
        )
        .send(&body)
        .map_err(|error| match error {
            ureq::Error::StatusCode(400 | 401 | 403 | 404 | 429) => SendError::Rejected,
            _ => SendError::Unconfirmed,
        })?;
    let result: serde_json::Value =
        crate::inbox::decode(response).map_err(|_| SendError::Unconfirmed)?;
    if !result["message_id"].as_i64().is_some_and(|id| id > 0) {
        return Err(SendError::Unconfirmed);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn restricts_commands_by_chat_owner_topic_and_username() {
        use super::*;
        let settings = Settings {
            chat: -100,
            owner: Some(12),
            commands: true,
            phone: Some("phone".into()),
            commands_topic: Some(8),
            ..Settings::default()
        };
        assert!(settings.validate().is_ok());
        assert!(settings.permits_command(Some(12), Some(8)));
        assert!(!settings.permits_command(Some(13), Some(8)));
        assert!(!settings.permits_command(Some(12), None));
        assert_eq!(
            parse_command("/cancel@PhoneHubBot #17", "phonehubbot"),
            Some(Command::Cancel(16))
        );
        assert_eq!(parse_command("/stop@someoneelse", "phonehubbot"), None);
        assert_eq!(parse_command("/cancel 0", "phonehubbot"), None);
    }

    #[test]
    fn parses_stats_schedule_and_reports_unknown_periods() {
        use super::*;
        assert_eq!(parse_command("/stats", "phonehubbot"), Some(Command::Stats));
        assert_eq!(
            parse_command("/stats каждый день 10:00", "phonehubbot"),
            Some(Command::StatsSchedule(Some("10:00".into())))
        );
        assert_eq!(
            parse_command("/stats@PhoneHubBot каждый день", "phonehubbot"),
            Some(Command::StatsSchedule(None))
        );
        assert_eq!(
            parse_command("/stats неделя", "phonehubbot"),
            Some(Command::StatsPeriod("неделя".into()))
        );
        assert_eq!(
            parse_command("/stats 05.12.2026", "phonehubbot"),
            Some(Command::StatsPeriod("05.12.2026".into()))
        );
        assert_eq!(
            parse_command("/stats ерунда", "phonehubbot"),
            Some(Command::StatsHint)
        );
        assert_eq!(parse_command("/stats@other каждый день", "phonehubbot"), None);
        assert!(Command::StatsSchedule(None).mutates());
        assert!(!Command::Stats.mutates());
        assert!(!Command::StatsHint.mutates());
    }

    #[test]
    fn parses_topic_binding_and_retry_commands() {
        use super::*;
        assert_eq!(parse_command("/here", "phonehubbot"), Some(Command::Here(None)));
        assert_eq!(
            parse_command("/here ссылки", "phonehubbot"),
            Some(Command::Here(Some(Role::Links)))
        );
        assert_eq!(
            parse_command("/everywhere@PhoneHubBot статистика", "phonehubbot"),
            Some(Command::Everywhere(Some(Role::Stats)))
        );
        assert_eq!(parse_command("/here архив лишнее", "phonehubbot"), None);
        assert_eq!(parse_command("/here нетакого", "phonehubbot"), None);
        assert_eq!(parse_command("/retry 3", "phonehubbot"), Some(Command::Retry(2)));
        assert_eq!(parse_command("/retry #1", "phonehubbot"), Some(Command::Retry(0)));
        assert_eq!(parse_command("/retry 0", "phonehubbot"), None);
        assert!(Command::Here(None).mutates());
        assert!(Command::Everywhere(None).mutates());
        assert!(Command::Retry(0).mutates());
    }

    #[test]
    fn validates_local_and_blocks_insecure_remote() {
        use super::*;
        assert!(endpoint("http://127.0.0.1:8081/").unwrap().1);
        assert!(endpoint("http://remote.test").is_err());
        assert!(!endpoint(CLOUD).unwrap().1);
    }

    #[test]
    fn answer_uses_configured_chat_and_topic_in_local_http_fixture() {
        use std::{
            io::{Read, Write},
            net::TcpListener,
            time::{Duration, Instant},
        };
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let worker = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut socket = loop {
                match listener.accept() {
                    Ok((socket, _)) => break socket,
                    Err(e)
                        if e.kind() == std::io::ErrorKind::WouldBlock
                            && Instant::now() < deadline =>
                    {
                        std::thread::sleep(Duration::from_millis(20))
                    }
                    Err(e) => panic!("{e}"),
                }
            };
            socket.set_nonblocking(false).unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(4)))
                .unwrap();
            let mut bytes = Vec::new();
            let mut read = [0; 512];
            let body_start = loop {
                let read_count = socket.read(&mut read).unwrap();
                assert!(read_count > 0);
                bytes.extend_from_slice(&read[..read_count]);
                if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                    let data = String::from_utf8_lossy(&bytes[..end]).to_ascii_lowercase();
                    let len = data
                        .lines()
                        .find_map(|line| line.strip_prefix("content-length:"))
                        .unwrap()
                        .trim()
                        .parse::<usize>()
                        .unwrap();
                    if bytes.len() >= end + 4 + len {
                        break end + 4;
                    }
                }
            };
            assert!(bytes.starts_with(b"POST /bot-fixture/sendMessage "));
            let payload: serde_json::Value = serde_json::from_slice(&bytes[body_start..]).unwrap();
            assert_eq!(payload["chat_id"], -150);
            assert_eq!(payload["message_thread_id"], 72);
            assert_eq!(payload["text"], "Тест");
            let body = br#"{"ok":true,"result":{"message_id":1}}"#;
            write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",body.len()).unwrap();
            socket.write_all(body).unwrap();
        });
        let result = super::send_reply(
            &ureq::Agent::new_with_defaults(),
            &format!("{base}/bot-fixture"),
            -150,
            super::Reply {
                text: "Тест".into(),
                thread: Some(72),
                buttons: Vec::new(),
            },
        );
        worker.join().unwrap();
        result.unwrap();
    }

    #[test]
    fn parses_program_commands_and_marks_the_mutating_ones() {
        use super::*;
        assert_eq!(parse_command("/phones", "phonehubbot"), Some(Command::Phones));
        assert_eq!(
            parse_command("/feed tiktok 15 человек фон", "phonehubbot"),
            Some(Command::Feed {
                platform: "tiktok".into(),
                minutes: 15,
                human: true,
                background: true,
                vision: true,
                open_app: true,
                recover: true
            })
        );
        assert_eq!(
            parse_command("/feed@PhoneHubBot shorts 5 безмодели", "phonehubbot"),
            Some(Command::Feed {
                platform: "shorts".into(),
                minutes: 5,
                human: false,
                background: false,
                vision: false,
                open_app: true,
                recover: true
            })
        );
        assert_eq!(parse_command("/feed tiktok 0", "phonehubbot"), None);
        assert_eq!(parse_command("/feed tiktok 241", "phonehubbot"), None);
        assert_eq!(parse_command("/feed tiktok 10 лишнее", "phonehubbot"), None);
        assert_eq!(parse_command("/feed tiktok", "phonehubbot"), None);
        assert_eq!(
            parse_command("/check reels @editor-reels", "phonehubbot"),
            Some(Command::Check {
                platform: "reels".into(),
                route: Some("@editor-reels".into())
            })
        );
        assert_eq!(
            parse_command("/check tiktok", "phonehubbot"),
            Some(Command::Check {
                platform: "tiktok".into(),
                route: None
            })
        );
        assert_eq!(parse_command("/check tiktok @a @b", "phonehubbot"), None);
        assert_eq!(
            parse_command("/measure tiktok неделя", "phonehubbot"),
            Some(Command::Measure {
                platform: "tiktok".into(),
                period: Some("неделя".into())
            })
        );
        assert_eq!(
            parse_command("/measure shorts", "phonehubbot"),
            Some(Command::Measure {
                platform: "shorts".into(),
                period: None
            })
        );
        assert_eq!(parse_command("/routes", "phonehubbot"), Some(Command::Routes));
        assert_eq!(
            parse_command("/route Shorts", "phonehubbot"),
            Some(Command::Route("Shorts".into()))
        );
        assert_eq!(
            parse_command("/rollback tiktok", "phonehubbot"),
            Some(Command::Rollback {
                platform: "tiktok".into(),
                confirmed: false
            })
        );
        assert_eq!(
            parse_command("/rollback tiktok ДА", "phonehubbot"),
            Some(Command::Rollback {
                platform: "tiktok".into(),
                confirmed: true
            })
        );
        assert_eq!(parse_command("/rollback tiktok да лишнее", "phonehubbot"), None);
        assert_eq!(parse_command("/backup", "phonehubbot"), Some(Command::Backup(None)));
        assert_eq!(
            parse_command("/backup C:\\Users\\Admin\\My Backups", "phonehubbot"),
            Some(Command::Backup(Some("C:\\Users\\Admin\\My Backups".into())))
        );
        assert_eq!(
            parse_command("/backups@PhoneHubBot D:\\копии", "phonehubbot"),
            Some(Command::Backups(Some("D:\\копии".into())))
        );
        assert_eq!(
            parse_command("/restore #2 да", "phonehubbot"),
            Some(Command::Restore {
                index: 1,
                confirmed: true
            })
        );
        assert_eq!(parse_command("/restore 0 да", "phonehubbot"), None);
        assert_eq!(parse_command("/rules", "phonehubbot"), Some(Command::Rules));
        assert_eq!(parse_command("/settings", "phonehubbot"), Some(Command::Settings));
        assert_eq!(parse_command("/journal", "phonehubbot"), Some(Command::Journal(15)));
        assert_eq!(parse_command("/journal 7", "phonehubbot"), Some(Command::Journal(7)));
        assert_eq!(parse_command("/journal 100", "phonehubbot"), None);
        assert_eq!(parse_command("/feed@other tiktok 5", "phonehubbot"), None);
        assert!(Command::Feed {
            platform: "tiktok".into(),
            minutes: 5,
            human: false,
            background: false,
            vision: true,
            open_app: true,
            recover: true
        }
        .mutates());
        assert!(Command::Check {
            platform: "tiktok".into(),
            route: None
        }
        .mutates());
        assert!(Command::Measure {
            platform: "tiktok".into(),
            period: None
        }
        .mutates());
        assert!(Command::Rollback {
            platform: "tiktok".into(),
            confirmed: true
        }
        .mutates());
        assert!(Command::Backup(None).mutates());
        assert!(Command::Restore {
            index: 0,
            confirmed: true
        }
        .mutates());
        assert!(!Command::Phones.mutates());
        assert!(!Command::Routes.mutates());
        assert!(!Command::Rules.mutates());
        assert!(!Command::Settings.mutates());
        assert!(!Command::Journal(5).mutates());
        assert!(!Command::Backups(None).mutates());
    }

    #[test]
    fn parses_schedule_rules_and_day_masks() {
        use super::*;
        assert_eq!(parse_command("/rules", "phonehubbot"), Some(Command::Rules));
        assert_eq!(parse_command("/rule", "phonehubbot"), Some(Command::Rules));
        assert_eq!(
            parse_command("/rule feed tiktok 15 21:30 пн ср пт", "phonehubbot"),
            Some(Command::RuleAdd {
                kind: "feed".into(),
                platform: "tiktok".into(),
                minutes: Some(15),
                time: "21:30".into(),
                days: "пн ср пт".into(),
                name: String::new()
            })
        );
        assert_eq!(
            parse_command("/rule measure shorts 09:00 будни Утренний замер", "phonehubbot"),
            Some(Command::RuleAdd {
                kind: "measure".into(),
                platform: "shorts".into(),
                minutes: None,
                time: "09:00".into(),
                days: "будни".into(),
                name: "Утренний замер".into()
            })
        );
        assert_eq!(parse_command("/rule feed tiktok", "phonehubbot"), None);
        assert_eq!(
            parse_command("/rule delete 2", "phonehubbot"),
            Some(Command::RuleDelete {
                index: 1,
                confirmed: false
            })
        );
        assert_eq!(
            parse_command("/rule delete #2 да", "phonehubbot"),
            Some(Command::RuleDelete {
                index: 1,
                confirmed: true
            })
        );
        assert_eq!(parse_command("/rule delete 0 да", "phonehubbot"), None);
        assert_eq!(
            day_mask("ПН"),
            Some([true, false, false, false, false, false, false])
        );
        assert_eq!(
            day_mask("выходные"),
            Some([false, false, false, false, false, true, true])
        );
        assert_eq!(day_mask("ерунда"), None);
        assert!(Command::RuleAdd {
            kind: "feed".into(),
            platform: "tiktok".into(),
            minutes: None,
            time: "10:00".into(),
            days: "все".into(),
            name: String::new()
        }
        .mutates());
        assert!(Command::RuleDelete {
            index: 0,
            confirmed: true
        }
        .mutates());
    }

    #[test]
    fn parses_phone_queue_and_feed_commands() {
        use super::*;
        assert_eq!(
            parse_command("/state", "phonehubbot"),
            Some(Command::Device(DeviceCommand::State))
        );
        assert_eq!(
            parse_command("/shot", "phonehubbot"),
            Some(Command::Device(DeviceCommand::Shot))
        );
        assert_eq!(
            parse_command("/open com.android.settings", "phonehubbot"),
            Some(Command::Open("com.android.settings".into()))
        );
        assert_eq!(parse_command("/open 123", "phonehubbot"), None);
        assert_eq!(
            parse_command("/text привет мир", "phonehubbot"),
            Some(Command::Text("привет мир".into()))
        );
        assert_eq!(
            parse_command("/swipe вверх", "phonehubbot"),
            Some(Command::Swipe(Swipe::Up))
        );
        assert_eq!(parse_command("/swipe вбок", "phonehubbot"), None);
        assert_eq!(
            parse_command("/get clip.mp4", "phonehubbot"),
            Some(Command::Get("clip.mp4".into()))
        );
        assert_eq!(parse_command("/get ../secret", "phonehubbot"), None);
        assert_eq!(
            parse_command("/put C:\\Мои видео\\clip.mp4", "phonehubbot"),
            Some(Command::Put("C:\\Мои видео\\clip.mp4".into()))
        );
        assert_eq!(
            parse_command("/record stop", "phonehubbot"),
            Some(Command::Record(Record::Stop))
        );
        assert_eq!(
            parse_command("/recent", "phonehubbot"),
            Some(Command::Recent(15))
        );
        assert_eq!(
            parse_command("/recent 5", "phonehubbot"),
            Some(Command::Recent(5))
        );
        assert_eq!(parse_command("/recent 0", "phonehubbot"), None);
        assert_eq!(
            parse_command("/stop all", "phonehubbot"),
            Some(Command::All { pause: true })
        );
        assert_eq!(
            parse_command("/resume все", "phonehubbot"),
            Some(Command::All { pause: false })
        );
        assert_eq!(parse_command("/stop", "phonehubbot"), Some(Command::Stop));
        assert_eq!(parse_command("/stop вчера", "phonehubbot"), None);
        assert_eq!(
            parse_command("/feed topics коты, мемы", "phonehubbot"),
            Some(Command::FeedInterests {
                field: InterestField::Topics,
                value: "коты, мемы".into()
            })
        );
        assert_eq!(
            parse_command("/feed topics", "phonehubbot"),
            Some(Command::FeedInterests {
                field: InterestField::Topics,
                value: String::new()
            })
        );
        assert_eq!(
            parse_command("/feed tuning", "phonehubbot"),
            Some(Command::FeedShow(FeedView::Tuning))
        );
        assert_eq!(
            parse_command("/feed tiktok 5 безоткрытия", "phonehubbot"),
            Some(Command::Feed {
                platform: "tiktok".into(),
                minutes: 5,
                human: false,
                background: false,
                vision: true,
                open_app: false,
                recover: true
            })
        );
        assert!(Command::Device(DeviceCommand::Wake).mutates());
        assert!(!Command::Recent(5).mutates());
        assert!(!Command::FeedShow(FeedView::Report).mutates());
    }

    #[test]
    fn parses_route_editing_and_schedule_commands() {
        use super::*;
        assert_eq!(
            parse_command("/route tiktok", "phonehubbot"),
            Some(Command::Route("tiktok".into()))
        );
        assert_eq!(
            parse_command("/route tiktok export C:\\Маршруты\\tiktok.json", "phonehubbot"),
            Some(Command::RouteExport {
                platform: "tiktok".into(),
                path: "C:\\Маршруты\\tiktok.json".into()
            })
        );
        assert_eq!(
            parse_command(
                "/route reels import C:\\Мои маршруты\\reels.json да",
                "phonehubbot"
            ),
            Some(Command::RouteImport {
                platform: "reels".into(),
                path: "C:\\Мои маршруты\\reels.json".into(),
                confirmed: true
            })
        );
        assert_eq!(
            parse_command("/route shorts use @editor-shorts", "phonehubbot"),
            Some(Command::RouteUse {
                platform: "shorts".into(),
                reference: "@editor-shorts".into(),
                confirmed: false
            })
        );
        assert_eq!(
            parse_command("/route tiktok del 3", "phonehubbot"),
            Some(Command::RouteDelete {
                platform: "tiktok".into(),
                step: 2,
                confirmed: false
            })
        );
        assert_eq!(
            parse_command("/route tiktok move 5 2", "phonehubbot"),
            Some(Command::RouteMove {
                platform: "tiktok".into(),
                from: 4,
                to: 1
            })
        );
        assert_eq!(
            parse_command("/route tiktok add wait 1500", "phonehubbot"),
            Some(Command::RouteAdd {
                platform: "tiktok".into(),
                position: None,
                spec: "wait 1500".into()
            })
        );
        assert_eq!(
            parse_command("/route tiktok add 3 click text Создать ролик", "phonehubbot"),
            Some(Command::RouteAdd {
                platform: "tiktok".into(),
                position: Some(3),
                spec: "click text Создать ролик".into()
            })
        );
        assert_eq!(
            parse_command(
                "/route tiktok recipe C:\\PhoneAgent\\recipes.json tiktok да",
                "phonehubbot"
            ),
            Some(Command::RouteRecipe {
                platform: "tiktok".into(),
                path: "C:\\PhoneAgent\\recipes.json".into(),
                key: "tiktok".into(),
                confirmed: true
            })
        );
        assert_eq!(parse_command("/route tiktok del 0", "phonehubbot"), None);
        assert_eq!(parse_command("/route tiktok move 1", "phonehubbot"), None);
        assert_eq!(
            parse_command("/rule on 2", "phonehubbot"),
            Some(Command::RuleToggle {
                index: 1,
                enabled: true
            })
        );
        assert_eq!(
            parse_command("/rule выкл #3", "phonehubbot"),
            Some(Command::RuleToggle {
                index: 2,
                enabled: false
            })
        );
        assert_eq!(parse_command("/rule on", "phonehubbot"), None);
        assert_eq!(
            parse_command("/plan tiktok 21:00-22:00 20-40 пн ср Вечер", "phonehubbot"),
            Some(Command::PlanAdd {
                platform: "tiktok".into(),
                window: "21:00-22:00".into(),
                minutes: "20-40".into(),
                days: "пн ср".into(),
                name: "Вечер".into()
            })
        );
        assert_eq!(
            parse_command("/plan delete 1 да", "phonehubbot"),
            Some(Command::PlanDelete {
                index: 0,
                confirmed: true
            })
        );
        assert_eq!(parse_command("/plan tiktok 21:00 20", "phonehubbot"), None);
        assert_eq!(parse_command("/plans", "phonehubbot"), Some(Command::Plans));
    }

    #[test]
    fn parses_settings_watch_and_content_commands() {
        use super::*;
        assert_eq!(
            parse_command("/profiles", "phonehubbot"),
            Some(Command::Profiles)
        );
        assert_eq!(
            parse_command("/profile next 2 да", "phonehubbot"),
            Some(Command::ProfileNext {
                index: 1,
                confirmed: true
            })
        );
        assert_eq!(parse_command("/profile", "phonehubbot"), None);
        assert_eq!(
            parse_command("/set очередь выкл", "phonehubbot"),
            Some(Command::Set {
                name: "очередь".into(),
                value: false
            })
        );
        assert_eq!(parse_command("/set очередь как", "phonehubbot"), None);
        assert_eq!(
            parse_command("/name Мой телефон", "phonehubbot"),
            Some(Command::Name("Мой телефон".into()))
        );
        assert_eq!(
            parse_command("/network", "phonehubbot"),
            Some(Command::Network(NetworkCommand::Status))
        );
        assert_eq!(
            parse_command("/network start 192.168.1.10:8443", "phonehubbot"),
            Some(Command::Network(NetworkCommand::Start(
                "192.168.1.10:8443".into()
            )))
        );
        assert_eq!(
            parse_command("/network stop", "phonehubbot"),
            Some(Command::Network(NetworkCommand::Stop))
        );
        assert_eq!(
            parse_command("/watch", "phonehubbot"),
            Some(Command::Watch(WatchCommand::Show))
        );
        assert_eq!(
            parse_command("/watch off", "phonehubbot"),
            Some(Command::Watch(WatchCommand::Off))
        );
        assert_eq!(
            parse_command(
                "/watch set F:\\Входящие\\Телефон 1 tiktok reels авто недети",
                "phonehubbot"
            ),
            Some(Command::Watch(WatchCommand::Set {
                folder: "F:\\Входящие\\Телефон 1".into(),
                targets: vec!["tiktok".into(), "reels".into()],
                publish: true,
                audience: Some(false)
            }))
        );
        assert_eq!(parse_command("/watch set", "phonehubbot"), None);
        assert_eq!(
            parse_command("/summary", "phonehubbot"),
            Some(Command::Summary(7))
        );
        assert_eq!(
            parse_command("/summary 30", "phonehubbot"),
            Some(Command::Summary(30))
        );
        assert_eq!(parse_command("/analyze", "phonehubbot"), Some(Command::Analyze));
        assert_eq!(
            parse_command("/stats export C:\\Отчёты\\stats.csv 7", "phonehubbot"),
            Some(Command::StatsExport {
                path: "C:\\Отчёты\\stats.csv".into(),
                days: 7
            })
        );
        assert_eq!(
            parse_command("/stats export C:\\stats.csv", "phonehubbot"),
            Some(Command::StatsExport {
                path: "C:\\stats.csv".into(),
                days: 30
            })
        );
        assert_eq!(
            parse_command("/link https://example.com/a Пример", "phonehubbot"),
            Some(Command::Link {
                address: "https://example.com/a".into(),
                note: "Пример".into()
            })
        );
        assert_eq!(
            parse_command("/saved", "phonehubbot"),
            Some(Command::Saved(20))
        );
        assert_eq!(
            parse_command("/saved все", "phonehubbot"),
            Some(Command::Saved(200))
        );
        assert_eq!(
            parse_command("/harvest", "phonehubbot"),
            Some(Command::Device(DeviceCommand::Links))
        );
        assert!(!Command::Saved(5).mutates());
        assert!(!Command::Watch(WatchCommand::Show).mutates());
        assert!(!Command::Network(NetworkCommand::Status).mutates());
        assert!(Command::Network(NetworkCommand::Stop).mutates());
    }

    #[test]
    fn photo_is_sent_as_multipart_with_chat_thread_and_caption() {
        use std::{
            io::{Read, Write},
            net::TcpListener,
            time::{Duration, Instant},
        };
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let jpeg = vec![0xFF, 0xD8, 0xFF, 0xE0, 1, 2, 3, 4, 5];
        let expected = jpeg.clone();
        let worker = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut socket = loop {
                match listener.accept() {
                    Ok((socket, _)) => break socket,
                    Err(e)
                        if e.kind() == std::io::ErrorKind::WouldBlock
                            && Instant::now() < deadline =>
                    {
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    Err(e) => panic!("{e}"),
                }
            };
            socket.set_nonblocking(false).unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(4)))
                .unwrap();
            let mut bytes = Vec::new();
            let mut read = [0; 4096];
            let (head_end, length) = loop {
                let count = socket.read(&mut read).unwrap();
                assert!(count > 0);
                bytes.extend_from_slice(&read[..count]);
                if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&bytes[..end]).to_ascii_lowercase();
                    let length: usize = head
                        .lines()
                        .find_map(|line| line.strip_prefix("content-length:"))
                        .unwrap()
                        .trim()
                        .parse()
                        .unwrap();
                    if bytes.len() >= end + 4 + length {
                        break (end + 4, length);
                    }
                }
            };
            let head = String::from_utf8_lossy(&bytes[..head_end]).to_ascii_lowercase();
            assert!(head.starts_with("post /bot-fixture/sendphoto "));
            assert!(head.contains("content-type: multipart/form-data; boundary=phonehub"));
            let body = &bytes[head_end..head_end + length];
            let has = |needle: &[u8]| body.windows(needle.len()).any(|window| window == needle);
            assert!(has(b"name=\"chat_id\"\r\n\r\n-150\r\n"));
            assert!(has(b"name=\"message_thread_id\"\r\n\r\n72\r\n"));
            assert!(has(b"filename=\"shot.jpg\"\r\nContent-Type: image/jpeg\r\n\r\n"));
            assert!(has(&expected));
            assert!(String::from_utf8_lossy(body).contains("name=\"caption\"\r\n\r\nСнимок"));
            let body = br#"{"ok":true,"result":{"message_id":7}}"#;
            write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",body.len()).unwrap();
            socket.write_all(body).unwrap();
        });
        let result = super::send_photo(
            &ureq::Agent::new_with_defaults(),
            &format!("{base}/bot-fixture"),
            -150,
            super::Reply {
                text: "Снимок экрана".into(),
                thread: Some(72),
                buttons: Vec::new(),
            },
            &jpeg,
        );
        worker.join().unwrap();
        result.unwrap();
        assert_eq!(
            super::send_photo(
                &ureq::Agent::new_with_defaults(),
                "http://127.0.0.1:9/bot",
                -150,
                super::Reply::default(),
                b"not an image",
            ),
            Err(super::SendError::Rejected)
        );
    }
}
