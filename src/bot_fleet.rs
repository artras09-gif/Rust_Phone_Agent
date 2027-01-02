use crate::{bot, digest, inbox, jobs, library, posting, prefs, shelf};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::io;
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc::{self, Receiver, SyncSender},
    Arc,
};
use std::time::{Duration, Instant};
pub const FILE: &str = "telegram-bots.json";

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Book(pub BTreeMap<String, Binding>);

#[derive(Clone, Serialize, Deserialize)]
pub struct Binding {
    pub settings: bot::Settings,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    secret: Vec<u8>,
}

impl Book {
    pub fn load() -> io::Result<Self> {
        let book: Self = prefs::read(FILE)?;
        let mut phones = BTreeSet::new();
        for (id, binding) in &book.0 {
            if !inbox::valid_bot_number(id)
                || binding
                    .settings
                    .phone
                    .as_deref()
                    .is_some_and(|phone| !phones.insert(phone))
            {
                return Err(io::Error::other("Некорректные привязки Telegram"));
            }
        }
        Ok(book)
    }

    pub fn save(&self) -> io::Result<()> {
        prefs::write(FILE, self)
    }

    pub fn allow(&self, id: &str, settings: &bot::Settings) -> Result<(), String> {
        settings.validate()?;
        if self
            .0
            .iter()
            .any(|(other, binding)| other != id && binding.settings.phone == settings.phone)
        {
            return Err(if settings.phone.is_some() {
                "У этого телефона уже есть Telegram-бот".into()
            } else {
                "Привяжите телефон. Бот без привязки уже настроен".into()
            });
        }
        if self.0.get(id).is_some_and(|binding| {
            binding.settings.phone.is_some() && binding.settings.phone != settings.phone
        }) {
            return Err(
                "Этот бот уже принадлежит другому телефону. Сначала снимите старую привязку".into(),
            );
        }
        Ok(())
    }

    pub fn backup(&self) -> BTreeMap<String, bot::Settings> {
        self.0
            .iter()
            .map(|(id, entry)| (id.clone(), entry.settings.clone()))
            .collect()
    }

    pub fn restored(entries: BTreeMap<String, bot::Settings>) -> Self {
        Self(
            entries
                .into_iter()
                .map(|(id, mut settings)| {
                    disable_external_actions(&mut settings);
                    (
                        id,
                        Binding {
                            settings,
                            enabled: false,
                            secret: Vec::new(),
                        },
                    )
                })
                .collect(),
        )
    }
}

pub fn disable_external_actions(settings: &mut bot::Settings) {
    settings.archive_delete = false;
    settings.posting = false;
    settings.digest.share_saved = false;
    settings.digest.since = 0;
}

impl Binding {
    pub fn new(settings: bot::Settings, token: &str) -> io::Result<Self> {
        Ok(Self {
            settings,
            enabled: true,
            secret: prefs::protect(token.as_bytes(), true)?,
        })
    }

    pub fn token(&self, id: &str) -> Result<String, String> {
        if self.secret.is_empty() || self.secret.len() > 4096 {
            return Err("Введите токен этого бота".into());
        }
        let decoded = prefs::protect(&self.secret, false)
            .map_err(|_| "Windows не открыл сохранённый токен. Введите его заново")?;
        let token = String::from_utf8(decoded).map_err(|_| "Некорректный сохранённый токен")?;
        if inbox::bot_id(&token) != Some(id) {
            return Err("Сохранённый токен принадлежит другому боту".into());
        }
        Ok(token)
    }
}

pub struct Origin {
    pub bot: String,
    pub path: PathBuf,
    pub phone: Option<String>,
    pub source: Option<posting::TelegramSource>,
    pub cover: Option<crate::cover::Asset>,
}

pub struct Connection {
    pub events: Receiver<inbox::Event>,
    pub quit: Arc<AtomicBool>,
    pub writer: SyncSender<bot::Outbound>,
}

#[derive(Default)]
pub struct Session {
    pub settings: bot::Settings,
    pub connection: Option<Connection>,
    pub status: String,
    pub items: Vec<inbox::Item>,
    pub archived: BTreeMap<i64, shelf::Outcome>,
    pub archive_pending: BTreeSet<i64>,
    pub archive_checked: Option<Instant>,
    pub digest_pending: bool,
    pub digest_status: String,
    pub digest_check: Option<Instant>,
    pub sent: HashSet<(usize, u64)>,
    pub last_notice: Option<Instant>,
    pub daystats_slot: Option<u64>,
    pub daystats_check: Option<Instant>,
    /// Токен для перезапуска приёма после смены настроек.
    pub restart: Option<String>,
}

impl Session {
    pub fn start(&mut self, token: String, jobs: &[jobs::Job]) -> Result<(), String> {
        if self.connection.is_some() {
            return Err("Приём этого бота уже работает".into());
        }
        let quit = Arc::new(AtomicBool::new(false));
        let (sender, events) = mpsc::channel();
        let writer = inbox::start(token, self.settings.clone(), quit.clone(), sender)?;
        self.connection = Some(Connection {
            events,
            quit,
            writer,
        });
        self.archived.clear();
        self.archive_pending.clear();
        self.archive_checked = None;
        self.digest_pending = false;
        self.digest_status.clear();
        self.digest_check = None;
        self.last_notice = None;
        self.daystats_slot = None;
        self.daystats_check = None;
        self.sent = jobs
            .iter()
            .enumerate()
            .filter_map(|(id, job)| job.result.as_ref().map(|result| (id, result.at)))
            .collect();
        self.status = "Подключение…".into();
        Ok(())
    }

    pub fn writer(&self) -> Option<&SyncSender<bot::Outbound>> {
        self.connection
            .as_ref()
            .filter(|conn| !conn.quit.load(Ordering::Acquire))
            .map(|conn| &conn.writer)
    }

    pub fn stop(&mut self) {
        if let Some(conn) = &self.connection {
            conn.quit.store(true, Ordering::Release);
            self.status = "Останавливается…".into();
        }
    }

    pub fn send(&mut self, outbound: bot::Outbound) -> bool {
        if let Some(writer) = self.writer() {
            if writer.try_send(outbound).is_ok() {
                return true;
            }
            self.status = "Очередь Telegram занята".into();
        }
        false
    }

    pub fn queue_digest(
        &mut self,
        mode: digest::Mode,
        thread: Option<i64>,
        saved: Option<&[library::Link]>,
    ) -> bool {
        if self.digest_pending || self.writer().is_none() {
            return false;
        }
        let links = if self.settings.digest.share_saved {
            let Some(saved) = saved else {
                self.digest_status = "Подборка ссылок недоступна".into();
                return false;
            };
            saved.to_vec()
        } else {
            self.items
                .iter()
                .filter_map(|item| {
                    let (address, network) = library::normalize(item.link.as_ref()?).ok()?;
                    Some(library::Link {
                        address,
                        network,
                        note: item.caption.clone(),
                        source: "Telegram".into(),
                        first_seen: item.date,
                        rating: 0,
                    })
                })
                .collect()
        };
        let request = digest::Request {
            mode,
            thread,
            links,
        };
        self.digest_pending = self.send(bot::Outbound::Digest(request));
        self.digest_pending
    }

    pub fn schedule_digest(&mut self, saved: Option<&[library::Link]>) {
        let schedule = &self.settings.digest;
        if !schedule.share_saved
            || schedule.times.is_empty()
            || self.writer().is_none()
            || self.digest_pending
            || self
                .digest_check
                .is_some_and(|now| now.elapsed() < Duration::from_secs(30))
        {
            return;
        }
        self.digest_check = Some(Instant::now());
        if let Some(slot) = digest::latest_due(chrono::Local::now(), &schedule.times)
            .filter(|slot| *slot >= schedule.since)
        {
            let thread = schedule.topic.or(self.settings.links_topic);
            self.queue_digest(digest::Mode::Scheduled(slot), thread, saved);
        }
    }

    pub fn archive_ready(&mut self, bot: &str, jobs: &[jobs::Job]) {
        if self.settings.archive_topic.is_none()
            || self.writer().is_none()
            || self
                .archive_checked
                .is_some_and(|now| now.elapsed() < Duration::from_secs(3))
        {
            return;
        }
        self.archive_checked = Some(Instant::now());
        for tag in shelf::ready(jobs, &self.settings) {
            let id = tag.source.message;
            if tag.source.bot == bot
                && !self.archived.contains_key(&id)
                && !self.archive_pending.contains(&id)
            {
                if !self.send(bot::Outbound::Archive(tag)) {
                    break;
                }
                self.archive_pending.insert(id);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(phone: &str) -> bot::Settings {
        bot::Settings {
            chat: 43,
            phone: Some(phone.to_owned()),
            commands: true,
            posting: true,
            archive_delete: true,
            stock_topic: Some(5),
            archive_topic: Some(7),
            ..Default::default()
        }
    }

    #[test]
    fn credentials_round_trip_and_backup_keeps_only_inactive_bindings() {
        let token = "123:Example_Only_No_Real_Secret";
        let binding = Binding::new(settings("phone-a"), token).unwrap();
        let data = serde_json::to_string(&binding).unwrap();
        assert!(!data.contains(token));
        let binding: Binding = serde_json::from_str(&data).unwrap();
        assert_eq!(binding.token("123").unwrap(), token);
        assert!(binding.token("124").is_err());
        let book = Book(BTreeMap::from([("123".into(), binding)]));
        assert!(book.allow("124", &settings("phone-a")).is_err());
        assert!(book.allow("123", &settings("phone-b")).is_err());
        assert!(book.allow("124", &settings("phone-b")).is_ok());
        let backup = book.backup();
        let data = serde_json::to_string(&backup).unwrap();
        assert!(!data.contains("secret") && !data.contains(token));
        let restored = Book::restored(backup);
        let binding = &restored.0["123"];
        assert!(!binding.enabled && !binding.settings.posting && !binding.settings.archive_delete);
        assert!(binding.token("123").is_err());
    }
}
