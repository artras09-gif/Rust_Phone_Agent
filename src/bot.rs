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

    fn is_owner(&self, sender: Option<i64>) -> bool {
        sender.is_some() && self.owner.or_else(|| (self.chat > 0).then_some(self.chat)) == sender
    }

    pub fn permits_post_owner(&self, sender: Option<i64>) -> bool {
        self.posting && self.commands && self.is_owner(sender)
    }
}

pub fn belongs(config: Option<i64>, actual: Option<i64>) -> bool {
    config.is_none_or(|id| actual == Some(id))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Help,
    Status,
    Queue,
    Stats,
    Links,
    LinkHistory(usize),
    Stop,
    Resume,
    Cancel(usize),
}

impl Command {
    pub fn mutates(self) -> bool {
        matches!(self, Self::Stop | Self::Resume | Self::Cancel(_))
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
    let cmd = match raw.to_ascii_lowercase().as_str() {
        "start" | "help" => Command::Help,
        "status" => Command::Status,
        "queue" => Command::Queue,
        "stats" => Command::Stats,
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

#[derive(Clone)]
pub struct Reply {
    pub text: String,
    pub thread: Option<i64>,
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
            },
        );
        worker.join().unwrap();
        result.unwrap();
    }
}
