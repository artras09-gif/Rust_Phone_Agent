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
}

impl Command {
    pub fn mutates(&self) -> bool {
        matches!(
            self,
            Self::Stop
                | Self::Resume
                | Self::Cancel(_)
                | Self::Retry(_)
                | Self::StatsSchedule(_)
                | Self::Here(_)
                | Self::Everywhere(_)
        )
    }
}

pub fn parse_command(text: &str, bot_name: &str) -> Option<Command> {
    let mut args = text.split_whitespace();
    let command = args.next()?.strip_prefix('/')?;
    let raw = if let Some((verb, address)) = command.split_once('@') {
        if bot_name.is_empty() || !address.eq_ignore_ascii_case(bot_name) {
            return None;
        }
        verb
    } else {
        command
    };
    let verb = raw.to_ascii_lowercase();
    if verb == "stats" {
        let rest = text
            .split_whitespace()
            .skip(1)
            .collect::<Vec<_>>()
            .join(" ");
        if rest.is_empty() {
            return Some(Command::Stats);
        }
        return match daystats::parse_stats_command(text, bot_name) {
            Some(daystats::StatsCommand::Schedule(argument)) => {
                Some(Command::StatsSchedule(argument))
            }
            _ => {
                if crate::analytics::StatsPeriod::parse(&rest).is_some() {
                    Some(Command::StatsPeriod(rest))
                } else {
                    Some(Command::StatsHint)
                }
            }
        };
    }
    if verb == "here" || verb == "everywhere" {
        let rest = args.collect::<Vec<_>>();
        if rest.len() > 1 {
            return None;
        }
        let role = match rest.first() {
            None => None,
            Some(word) => Some(Role::parse(word)?),
        };
        return Some(if verb == "here" {
            Command::Here(role)
        } else {
            Command::Everywhere(role)
        });
    }
    let cmd = match verb.as_str() {
        "start" | "help" => Command::Help,
        "status" => Command::Status,
        "queue" => Command::Queue,
        "retry" | "повтор" => Command::Retry(
            args.next()?
                .trim_start_matches('#')
                .parse::<usize>()
                .ok()?
                .checked_sub(1)?,
        ),
        "links" => match args.next() {
            None => Command::Links,
            Some(value) => {
                let limit = if matches!(value.to_lowercase().as_str(), "все" | "всё" | "all")
                {
                    50
                } else {
                    value
                        .parse::<usize>()
                        .ok()
                        .filter(|n| (1..=200).contains(n))?
                };
                Command::LinkHistory(limit)
            }
        },
        "stop" => Command::Stop,
        "resume" => Command::Resume,
        "cancel" => Command::Cancel(
            args.next()?
                .trim_start_matches('#')
                .parse::<usize>()
                .ok()?
                .checked_sub(1)?,
        ),
        _ => return None,
    };
    (args.next().is_none()).then_some(cmd)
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
}
