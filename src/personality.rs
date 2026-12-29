//! Профиль характера телефона: стабильные параметры поведения на одно устройство.
//!
//! Профиль создаётся один раз при первом обращении и больше не меняется.
//! Случайность внутри сессии детерминирована: сид сессии выводится из
//! `noise_seed`, времени создания задания и его номера.

use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, io, path::PathBuf};

use crate::feed::{Behavior, Rng};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SessionBias {
    Short,
    Medium,
    Long,
}

impl SessionBias {
    #[allow(dead_code)]
    pub fn title(self) -> &'static str {
        match self {
            Self::Short => "короткие",
            Self::Medium => "средние",
            Self::Long => "длинные",
        }
    }

    /// Доля диапазона правила, к которой стремится средняя сессия.
    pub fn share(self) -> f64 {
        match self {
            Self::Short => 0.35,
            Self::Medium => 0.55,
            Self::Long => 0.8,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThumbSide {
    Left,
    Right,
}

impl ThumbSide {
    #[allow(dead_code)]
    pub fn title(self) -> &'static str {
        match self {
            Self::Left => "левая",
            Self::Right => "правая",
        }
    }

    /// Смещение точки касания по горизонтали в долях экрана.
    pub fn offset(self) -> f64 {
        match self {
            Self::Left => -0.06,
            Self::Right => 0.06,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Profile {
    pub phone: String,
    pub scroll_speed: f64,
    pub tap_mu_ms: f64,
    pub tap_sigma_ms: f64,
    pub read_speed: f64,
    pub session_bias: SessionBias,
    pub thumb_side: ThumbSide,
    pub noise_seed: u64,
    pub created: u64,
}

impl Profile {
    /// Профиль из сида: одинаковый сид даёт одинаковый характер.
    pub fn generate(phone: &str, seed: u64, created: u64) -> Self {
        let mut rng = Rng::new(seed);
        Self {
            phone: phone.to_string(),
            scroll_speed: rng.range(0.8, 1.6),
            tap_mu_ms: rng.draw(80.0, 125.0, 24, |rng| rng.normal(100.0, 12.0)),
            tap_sigma_ms: rng.draw(12.0, 30.0, 24, |rng| rng.normal(20.0, 4.0)),
            read_speed: rng.range(0.5, 2.0),
            session_bias: match rng.integer(0, 2) {
                0 => SessionBias::Short,
                1 => SessionBias::Medium,
                _ => SessionBias::Long,
            },
            thumb_side: if rng.chance(0.5) {
                ThumbSide::Left
            } else {
                ThumbSide::Right
            },
            noise_seed: seed,
            created,
        }
    }

    /// Сид сессии: стабилен для одного задания и разный у разных заданий.
    pub fn session_seed(&self, created: u64, job: u64) -> u64 {
        let mixed = self.noise_seed
            ^ created.wrapping_mul(0x9E37_79B9_7F4A_7C15)
            ^ job.wrapping_mul(0xBF58_476D_1CE4_E5B9);
        Rng::new(mixed).next_u64()
    }

    /// Поведение ленты: профиль поправляет только производные параметры,
    /// выбор пользователя (человекоподобное поведение, вероятности) не трогаем.
    pub fn behavior(&self, base: &Behavior) -> Behavior {
        let mut out = base.clone();
        let mu = self.tap_mu_ms.clamp(60.0, 160.0);
        out.like_second_tap_ms = [(mu * 0.7).round() as u64, (mu * 1.55).round() as u64];
        let read = self.read_speed.clamp(0.5, 2.0);
        out.comments_read_sec = scale_range(out.comments_read_sec, 1.0 / read);
        out.comments_open_wait_sec = scale_range(out.comments_open_wait_sec, 1.0 / read);
        out.comments_close_wait_sec = scale_range(out.comments_close_wait_sec, 1.0 / read);
        if out.read_pause_mu_sec > 0.0 {
            out.read_pause_mu_sec = (out.read_pause_mu_sec / read).max(1.0);
        }
        let scroll = self.scroll_speed.clamp(0.8, 1.6);
        out.comment_scrolls = [
            scale_count(out.comment_scrolls[0], scroll),
            scale_count(out.comment_scrolls[1], scroll),
        ];
        out.thumb_offset = self.thumb_side.offset();
        out
    }
}

fn scale_range(range: [f64; 2], factor: f64) -> [f64; 2] {
    let [lo, hi] = if range[1] < range[0] {
        [range[1], range[0]]
    } else {
        [range[0], range[1]]
    };
    [(lo * factor).max(0.2), (hi * factor).max(0.4)]
}

fn scale_count(value: u32, factor: f64) -> u32 {
    ((f64::from(value) * factor).round() as u32).clamp(1, 5)
}

#[derive(Clone)]
pub struct Store(PathBuf);

impl Store {
    pub fn profile() -> io::Result<Self> {
        Ok(Self(crate::prefs::data_path("jobs.sqlite")?))
    }

    #[cfg(test)]
    pub(crate) fn at(path: PathBuf) -> Self {
        Self(path)
    }

    fn database(&self) -> io::Result<Connection> {
        let db = Connection::open(&self.0).map_err(io::Error::other)?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS phone_profiles (
            phone TEXT PRIMARY KEY NOT NULL,
            profile TEXT NOT NULL,
            created INTEGER NOT NULL
        );",
        )
        .map_err(io::Error::other)?;
        Ok(db)
    }

    pub fn load(&self, phone: &str) -> io::Result<Option<Profile>> {
        let db = self.database()?;
        let mut query = db
            .prepare("SELECT profile FROM phone_profiles WHERE phone = ?1")
            .map_err(io::Error::other)?;
        let mut rows = query
            .query_map([phone], |row| row.get::<_, String>(0))
            .map_err(io::Error::other)?;
        match rows.next() {
            Some(row) => {
                let text = row.map_err(io::Error::other)?;
                Ok(Some(
                    serde_json::from_str(&text).map_err(io::Error::other)?,
                ))
            }
            None => Ok(None),
        }
    }

    #[allow(dead_code)]
pub fn load_all(&self) -> io::Result<BTreeMap<String, Profile>> {
        let db = self.database()?;
        let mut query = db
            .prepare("SELECT phone, profile FROM phone_profiles")
            .map_err(io::Error::other)?;
        let rows = query
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(io::Error::other)?;
        let mut out = BTreeMap::new();
        for row in rows {
            let (phone, text) = row.map_err(io::Error::other)?;
            let profile: Profile = serde_json::from_str(&text).map_err(io::Error::other)?;
            out.insert(phone, profile);
        }
        Ok(out)
    }

    pub fn save(&self, profile: &Profile) -> io::Result<()> {
        let text = serde_json::to_string(profile).map_err(io::Error::other)?;
        self.database()?
            .execute(
                "INSERT INTO phone_profiles(phone, profile, created) VALUES (?1, ?2, ?3)
             ON CONFLICT(phone) DO NOTHING",
                params![profile.phone, text, profile.created],
            )
            .map_err(io::Error::other)?;
        Ok(())
    }

    /// Профиль телефона: существующий или созданный при первом обращении.
    pub fn load_or_create(&self, phone: &str) -> io::Result<Profile> {
        if let Some(profile) = self.load(phone)? {
            return Ok(profile);
        }
        let mut seed_bytes = [0u8; 8];
        getrandom::fill(&mut seed_bytes).map_err(io::Error::other)?;
        let seed = u64::from_be_bytes(seed_bytes);
        self.save(&Profile::generate(phone, seed, crate::jobs::now()))?;
        self.load(phone)?
            .ok_or_else(|| io::Error::other("Профиль телефона не сохранился"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(seed: u64) -> Profile {
        Profile::generate("01010101-0101-4101-8101-010101010101", seed, 1_700_000_000)
    }

    #[test]
    fn generation_is_reproducible_and_stays_in_bounds() {
        let first = profile(42);
        let second = profile(42);
        assert_eq!(first, second);
        assert!((0.8..=1.6).contains(&first.scroll_speed));
        assert!((0.5..=2.0).contains(&first.read_speed));
        assert!((80.0..=125.0).contains(&first.tap_mu_ms));
        assert!((12.0..=30.0).contains(&first.tap_sigma_ms));
        assert_ne!(first, profile(43));
    }

    #[test]
    fn session_seed_is_stable_per_job_and_differs_between_jobs() {
        let profile = profile(7);
        assert_eq!(
            profile.session_seed(1_700_000_000, 11),
            profile.session_seed(1_700_000_000, 11)
        );
        assert_ne!(
            profile.session_seed(1_700_000_000, 11),
            profile.session_seed(1_700_000_000, 12)
        );
        assert_ne!(
            profile.session_seed(1_700_000_000, 11),
            profile.session_seed(1_700_000_100, 11)
        );
    }

    #[test]
    fn behavior_keeps_user_choice_and_follows_profile() {
        let mut base = Behavior::human();
        base.human = true;
        base.like_probability = 0.31;
        let mut custom = profile(11);
        custom.tap_mu_ms = 100.0;
        custom.read_speed = 2.0;
        custom.scroll_speed = 1.6;
        custom.thumb_side = ThumbSide::Left;
        let out = custom.behavior(&base);
        assert!(out.human);
        assert!((out.like_probability - 0.31).abs() < f64::EPSILON);
        assert_eq!(out.like_second_tap_ms, [70, 155]);
        assert!(out.comments_read_sec[1] < base.comments_read_sec[1]);
        assert!(out.read_pause_mu_sec < base.read_pause_mu_sec);
        assert!(out.comment_scrolls[1] >= base.comment_scrolls[1]);
        assert!((out.thumb_offset + 0.06).abs() < f64::EPSILON);
    }

    #[test]
    fn store_creates_once_and_keeps_the_first_profile() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::at(dir.path().join("profiles.sqlite"));
        assert!(store.load("phone-a").unwrap().is_none());
        let created = store.load_or_create("phone-a").unwrap();
        let again = store.load_or_create("phone-a").unwrap();
        assert_eq!(created, again);
        let mut other = created.clone();
        other.noise_seed = other.noise_seed.wrapping_add(1);
        store.save(&other).unwrap();
        assert_eq!(store.load("phone-a").unwrap().unwrap(), created);
        let all = store.load_all().unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all.get("phone-a"), Some(&created));
    }
}