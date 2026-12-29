use crate::{api, feed::Platform, jobs};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use std::{
    io,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread,
    time::Duration,
};

const DATABASE: &str = "feed-content.sqlite";
const MAX_JPEG: usize = 512 * 1024;
const MAX_PENDING_BYTES: u64 = 512 * 1024 * 1024;
const LEASE_SECONDS: u64 = 90;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Finding {
    pub topic: String,
    pub category: String,
    pub onscreen: String,
    pub language: String,
    pub sponsored: Option<bool>,
}

impl Finding {
    pub fn from_answer(text: &str) -> Result<Self, String> {
        let mut result: Self = serde_json::from_str(text)
            .map_err(|_| "Модель вернула неполный разбор ролика".to_owned())?;
        let clean = |source: &str, max| {
            source
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .chars()
                .take(max)
                .collect()
        };
        result.topic = clean(&result.topic, 180);
        result.category = clean(&result.category, 70);
        result.onscreen = clean(&result.onscreen, 500);
        result.language = clean(&result.language, 50);
        if result.category.is_empty() || result.topic.is_empty() {
            return Err("Модель не указала тему или категорию".into());
        }
        Ok(result)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Analyzed {
    pub phone: String,
    pub platform: Platform,
    pub at: u64,
    pub caption: String,
    pub result: Finding,
}

#[derive(Clone, Debug)]
pub struct FrameStat {
    pub phone: String,
    pub platform: Platform,
    pub at: u64,
    pub topic: Option<String>,
    pub pending: bool,
    pub problem: Option<String>,
}

#[derive(Default)]
pub struct Summary {
    pub pending: usize,
    pub complete: usize,
    pub categories: Vec<(String, usize)>,
    pub recent: Vec<Analyzed>,
    pub problem: Option<String>,
}

#[derive(Clone)]
pub struct Store(PathBuf);

struct Claim {
    id: i64,
    platform: Platform,
    caption: String,
    jpeg: Vec<u8>,
    lease: u64,
    attempts: u32,
}

impl Store {
    pub fn profile() -> io::Result<Self> {
        Ok(Self(crate::prefs::data_path(DATABASE)?))
    }

    pub(crate) fn in_profile(profile: &Path) -> Self {
        Self(profile.join(DATABASE))
    }

    fn open(&self) -> io::Result<Connection> {
        let db = Connection::open(&self.0).map_err(io::Error::other)?;
        db.busy_timeout(Duration::from_millis(750))
            .map_err(io::Error::other)?;
        db.execute_batch(
            "PRAGMA secure_delete = ON;
             CREATE TABLE IF NOT EXISTS content (
              id INTEGER PRIMARY KEY,
              phone TEXT NOT NULL,
              platform TEXT NOT NULL,
              at INTEGER NOT NULL,
              caption TEXT NOT NULL,
              jpeg BLOB,
              next_attempt INTEGER NOT NULL DEFAULT 0,
              attempts INTEGER NOT NULL DEFAULT 0,
              last_error TEXT,
              category TEXT,
              result TEXT
             );
             CREATE INDEX IF NOT EXISTS content_ready ON content(next_attempt) WHERE jpeg IS NOT NULL;
             CREATE INDEX IF NOT EXISTS content_history ON content(phone, at);",
        ).map_err(io::Error::other)?;
        Ok(db)
    }

    pub fn enqueue(
        &self,
        phone: &str,
        platform: Platform,
        caption: &str,
        jpeg: &[u8],
    ) -> io::Result<()> {
        if jpeg.is_empty() || jpeg.len() > MAX_JPEG {
            return Err(io::Error::other("Некорректный размер кадра"));
        }
        let now = jobs::now();
        let mut db = self.open()?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(io::Error::other)?;
        let bytes: u64 = tx
            .query_row(
                "SELECT COALESCE(SUM(length(jpeg)), 0) FROM content WHERE jpeg IS NOT NULL",
                [],
                |row| row.get(0),
            )
            .map_err(io::Error::other)?;
        if bytes.saturating_add(jpeg.len() as u64) > MAX_PENDING_BYTES {
            return Err(io::Error::other("Хранилище ожидающих кадров заполнено"));
        }
        let caption = caption.chars().take(1200).collect::<String>();
        tx.execute(
            "INSERT INTO content(phone, platform, at, caption, jpeg, next_attempt) VALUES (?1, ?2, ?3, ?4, ?5, ?3)",
            params![phone, serde_json::to_string(&platform)?, now, caption, jpeg],
        ).map_err(io::Error::other)?;
        tx.commit().map_err(io::Error::other)
    }

    fn claim(&self, now: u64) -> io::Result<Option<Claim>> {
        if !self.0.is_file() {
            return Ok(None);
        }
        let mut db = self.open()?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(io::Error::other)?;
        let selected = tx
            .query_row(
                "SELECT id, platform, caption, jpeg, attempts FROM content
             WHERE jpeg IS NOT NULL AND next_attempt <= ?1
             ORDER BY next_attempt, id LIMIT 1",
                [now],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ))
                },
            )
            .optional()
            .map_err(io::Error::other)?;
        let claim = if let Some((id, platform, caption, jpeg, attempts)) = selected {
            let lease = now + LEASE_SECONDS;
            tx.execute(
                "UPDATE content SET next_attempt = ?1 WHERE id = ?2",
                params![lease, id],
            )
            .map_err(io::Error::other)?;
            Some(Claim {
                id,
                platform: serde_json::from_str(&platform)?,
                caption,
                jpeg,
                lease,
                attempts,
            })
        } else {
            None
        };
        tx.commit().map_err(io::Error::other)?;
        Ok(claim)
    }

    fn complete(&self, claim: Claim, result: &Finding) -> io::Result<bool> {
        let changed = self
            .open()?
            .execute(
                "UPDATE content SET category = ?1, result = ?2, jpeg = NULL, last_error = NULL
             WHERE id = ?3 AND next_attempt = ?4 AND jpeg IS NOT NULL",
                params![
                    result.category,
                    serde_json::to_string(result)?,
                    claim.id,
                    claim.lease
                ],
            )
            .map_err(io::Error::other)?;
        Ok(changed == 1)
    }

    fn defer(&self, claim: Claim, now: u64, message: &str) -> io::Result<()> {
        let retry = now + (30 * (1u64 << claim.attempts.min(5))).min(900);
        self.open()?
            .execute(
                "UPDATE content SET next_attempt = ?1, attempts = attempts + 1, last_error = ?2
             WHERE id = ?3 AND next_attempt = ?4 AND jpeg IS NOT NULL",
                params![retry, message, claim.id, claim.lease],
            )
            .map_err(io::Error::other)?;
        Ok(())
    }

    pub(crate) fn process_next(&self, request: api::FrameRequest) -> io::Result<bool> {
        let Some(claim) = self.claim(jobs::now())? else {
            return Ok(false);
        };
        match request.analyze(&claim.jpeg, claim.platform, &claim.caption) {
            Ok(result) => {
                self.complete(claim, &result)?;
            }
            Err(error) => self.defer(claim, jobs::now(), &error)?,
        }
        Ok(true)
    }

    pub fn frames(
        &self,
        since: u64,
        until: u64,
        phone: Option<&str>,
    ) -> io::Result<Vec<FrameStat>> {
        if !self.0.is_file() {
            return Ok(Vec::new());
        }
        let db = self.open()?;
        let mut query = db
            .prepare(
                "SELECT phone, platform, at, result, jpeg IS NOT NULL, last_error FROM content
             WHERE at >= ?1 AND at < ?2 AND (?3 IS NULL OR phone = ?3) ORDER BY at, id",
            )
            .map_err(io::Error::other)?;
        let rows = query
            .query_map(params![since, until, phone], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, bool>(4)?,
                    row.get::<_, Option<String>>(5)?,
                ))
            })
            .map_err(io::Error::other)?;
        rows.map(|row| {
            let (phone, platform, at, result, pending, problem) = row.map_err(io::Error::other)?;
            let finding = result
                .as_deref()
                .and_then(|text| serde_json::from_str::<Finding>(text).ok());
            Ok(FrameStat {
                phone,
                platform: serde_json::from_str(&platform)?,
                at,
                topic: finding.as_ref().map(|item| item.topic.clone()),
                pending,
                problem: problem.filter(|text| !text.trim().is_empty()),
            })
        })
        .collect()
    }

    pub fn summary(&self, phone: Option<&str>, since: u64) -> io::Result<Summary> {
        if !self.0.is_file() {
            return Ok(Summary::default());
        }
        let db = self.open()?;
        let (pending, complete) = db.query_row(
            "SELECT count(jpeg), count(result) FROM content WHERE at >= ?1 AND (?2 IS NULL OR phone = ?2)",
            params![since, phone], |row| Ok((row.get(0)?, row.get(1)?)),
        ).map_err(io::Error::other)?;
        let mut categories = db.prepare(
            "SELECT category, count(*) FROM content WHERE result IS NOT NULL AND at >= ?1 AND (?2 IS NULL OR phone = ?2)
             GROUP BY category ORDER BY count(*) DESC, category LIMIT 12",
        ).map_err(io::Error::other)?;
        let categories = categories
            .query_map(params![since, phone], |row| Ok((row.get(0)?, row.get(1)?)))
            .map_err(io::Error::other)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(io::Error::other)?;
        let recent = load_results(&db, since, phone, Some(30))?;
        let problem = db
            .query_row(
                "SELECT last_error FROM content WHERE jpeg IS NOT NULL AND last_error IS NOT NULL
             AND at >= ?1 AND (?2 IS NULL OR phone = ?2) ORDER BY next_attempt DESC LIMIT 1",
                params![since, phone],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map_err(io::Error::other)?;
        Ok(Summary {
            pending,
            complete,
            categories,
            recent,
            problem,
        })
    }
}

fn load_results(
    db: &Connection,
    since: u64,
    phone: Option<&str>,
    limit: Option<i64>,
) -> io::Result<Vec<Analyzed>> {
    let mut query = db
        .prepare(
            "SELECT phone, platform, at, caption, result FROM content
         WHERE result IS NOT NULL AND at >= ?1 AND (?2 IS NULL OR phone = ?2)
         ORDER BY at DESC, id DESC LIMIT ?3",
        )
        .map_err(io::Error::other)?;
    let rows = query
        .query_map(params![since, phone, limit.unwrap_or(-1)], |row| {
            Ok((
                row.get(0)?,
                row.get::<_, String>(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get::<_, String>(4)?,
            ))
        })
        .map_err(io::Error::other)?;
    rows.map(|row| {
        let (phone, platform, at, caption, result) = row.map_err(io::Error::other)?;
        Ok(Analyzed {
            phone,
            platform: serde_json::from_str(&platform)?,
            at,
            caption,
            result: serde_json::from_str(&result)?,
        })
    })
    .collect()
}

pub fn export(profile: &Path) -> io::Result<Vec<Analyzed>> {
    let store = Store::in_profile(profile);
    if !store.0.is_file() {
        return Ok(Vec::new());
    }
    load_results(&store.open()?, 0, None, None)
}

pub fn restore(profile: &Path, records: &[Analyzed]) -> io::Result<()> {
    if records.is_empty() {
        return Ok(());
    }
    let mut db = Store::in_profile(profile).open()?;
    let tx = db.transaction().map_err(io::Error::other)?;
    for row in records {
        tx.execute(
            "INSERT INTO content(phone, platform, at, caption, category, result) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![row.phone, serde_json::to_string(&row.platform)?, row.at, row.caption, row.result.category, serde_json::to_string(&row.result)?],
        ).map_err(io::Error::other)?;
    }
    tx.commit().map_err(io::Error::other)
}

pub struct Worker(Arc<AtomicBool>);

impl Worker {
    pub fn start(vision: api::VisionSlot) -> io::Result<Self> {
        let store = Store::profile()?;
        let stopped = Arc::new(AtomicBool::new(false));
        let quit = stopped.clone();
        thread::Builder::new()
            .name("PhoneHub content analysis".into())
            .spawn(move || {
                while !quit.load(Ordering::Acquire) {
                    let client = vision.read().ok().and_then(|current| current.clone());
                    if let Some(client) = client {
                        if let Some(request) =
                            client.wait_for_frame(Duration::ZERO, || quit.load(Ordering::Acquire))
                        {
                            if store.process_next(request).unwrap_or(false) {
                                continue;
                            }
                        }
                    }
                    thread::sleep(Duration::from_secs(2));
                }
            })?;
        Ok(Self(stopped))
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_frames_survive_restart_and_backoff_and_completed_frames_are_removed() {
        let profile = tempfile::tempdir().unwrap();
        let phone = "redmi";
        Store::in_profile(profile.path())
            .enqueue(phone, Platform::TikTok, "Лепка", &[1, 2, 3])
            .unwrap();
        let now = jobs::now();
        let store = Store::in_profile(profile.path());
        let claimed = store.claim(now + 1).unwrap().unwrap();
        assert_eq!(claimed.jpeg, vec![1, 2, 3]);
        assert!(store.claim(now + 1).unwrap().is_none());
        store.defer(claimed, now + 1, "API недоступен").unwrap();
        assert_eq!(
            store.summary(Some(phone), 0).unwrap().problem.as_deref(),
            Some("API недоступен")
        );
        assert!(store.claim(now + 28).unwrap().is_none());
        let restarted = Store::in_profile(profile.path());
        let claimed = restarted.claim(now + 31).unwrap().unwrap();
        assert_eq!(claimed.caption, "Лепка");
        let result = Finding::from_answer(r#"{"topic":"Лепка вазы","category":"Керамика","onscreen":"","language":"ru","sponsored":null}"#).unwrap();
        assert!(restarted.complete(claimed, &result).unwrap());
        let summary = restarted.summary(Some(phone), 0).unwrap();
        assert_eq!((summary.pending, summary.complete), (0, 1));
        assert_eq!(summary.categories, vec![("Керамика".into(), 1)]);
        assert_eq!(summary.recent[0].result.topic, "Лепка вазы");
        assert!(restarted.claim(now + 500).unwrap().is_none());
        let blob: Option<Vec<u8>> = restarted
            .open()
            .unwrap()
            .query_row("SELECT jpeg FROM content", [], |row| row.get(0))
            .unwrap();
        assert!(blob.is_none());

        restarted
            .enqueue(phone, Platform::Shorts, "Ожидающий кадр", &[4, 5, 6])
            .unwrap();
        let restored = tempfile::tempdir().unwrap();
        restore(restored.path(), &export(profile.path()).unwrap()).unwrap();
        let restored = Store::in_profile(restored.path());
        let summary = restored.summary(None, 0).unwrap();
        assert_eq!((summary.pending, summary.complete), (0, 1));
        assert_eq!(summary.recent[0].platform, Platform::TikTok);
    }

    #[test]
    fn frame_stats_return_topic_pending_and_errors_inside_the_range() {
        let profile = tempfile::tempdir().unwrap();
        let phone = "redmi";
        let store = Store::in_profile(profile.path());
        store
            .enqueue(phone, Platform::TikTok, "Лепка", &[1, 2, 3])
            .unwrap();
        store
            .enqueue(phone, Platform::TikTok, "Ремонт", &[4, 5, 6])
            .unwrap();
        let now = jobs::now();
        let claimed = store.claim(now + 1).unwrap().unwrap();
        let result = Finding::from_answer(
            r#"{"topic":"Лепка вазы","category":"Керамика","onscreen":"","language":"ru","sponsored":null}"#,
        )
        .unwrap();
        assert!(store.complete(claimed, &result).unwrap());
        let claimed = store.claim(now + 32).unwrap().unwrap();
        store
            .defer(claimed, now + 32, "API недоступен")
            .unwrap();
        let frames = store.frames(0, now + 100, Some(phone)).unwrap();
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0].topic.as_deref(), Some("Лепка вазы"));
        assert!(!frames[0].pending);
        assert!(frames[0].problem.is_none());
        assert!(frames[1].topic.is_none());
        assert!(frames[1].pending);
        assert_eq!(frames[1].problem.as_deref(), Some("API недоступен"));
        assert!(store.frames(0, 1, Some(phone)).unwrap().is_empty());
        assert!(store.frames(0, now + 100, Some("other")).unwrap().is_empty());
    }

    #[test]
    fn malformed_model_response_cannot_clear_a_pending_frame() {
        assert!(Finding::from_answer(
            r#"{"topic":"","category":"Реклама","onscreen":"","language":"","sponsored":true}"#
        )
        .is_err());
        assert!(Finding::from_answer(r#"{"topic":"Предмет","category":"Урок","onscreen":"","language":"","sponsored":false,"action":"tap"}"#).is_err());
    }
}
