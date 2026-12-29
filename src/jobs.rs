#[path = "jobs/store.rs"]
mod store;
use serde::{Deserialize, Serialize};
use std::{
    io,
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Serialize, Deserialize)]
pub struct Job {
    pub phone: String,
    pub model: String,
    pub path: String,
    pub at: u64,
    pub status: Status,
    #[serde(default)]
    pub scenario: Option<crate::scenario::Scenario>,
    #[serde(default)]
    pub caption: String,
    #[serde(default)]
    pub repeat_minutes: u32,
    #[serde(default)]
    pub rule_id: Option<u64>,
    #[serde(default)]
    pub feed: Option<crate::feed::Config>,
    #[serde(default)]
    pub feed_report: Option<crate::feed::Report>,
    #[serde(default)]
    pub publication: Option<crate::posting::Plan>,
    #[serde(default)]
    pub result: Option<crate::posting::ResultInfo>,
    #[serde(default)]
    pub analytics: Option<crate::analytics::Config>,
    #[serde(default)]
    pub snapshot: Option<crate::analytics::Snapshot>,
}

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum Status {
    Waiting,
    Running,
    Done,
    Failed,
    Uncertain,
    Cancelled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Done,
    Failed,
    Uncertain,
    Cancelled,
}

impl Status {
    pub fn label(self) -> &'static str {
        match self {
            Self::Waiting => "Ожидает",
            Self::Running => "Передаётся",
            Self::Done => "Передано",
            Self::Failed => "Ошибка",
            Self::Uncertain => "Проверьте телефон",
            Self::Cancelled => "Отменено",
        }
    }
}

#[derive(Serialize, Deserialize)]
pub struct Run {
    pub id: usize,
    pub generation: u64,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub feed_history: crate::feed::History,
    pub job: Job,
}

pub fn defer(jobs: &mut [Job], id: usize) -> bool {
    let Some(job) = jobs.get_mut(id).filter(|job| job.status == Status::Running) else {
        return false;
    };
    job.status = Status::Waiting;
    true
}

pub fn complete(jobs: &mut Vec<Job>, id: usize, outcome: Outcome, timestamp: u64) -> bool {
    let Some(job) = jobs.get_mut(id) else {
        return false;
    };
    if job.status != Status::Running {
        return false;
    }
    job.status = match outcome {
        Outcome::Done => Status::Done,
        Outcome::Failed => Status::Failed,
        Outcome::Uncertain => Status::Uncertain,
        Outcome::Cancelled => Status::Cancelled,
    };
    if outcome == Outcome::Done && job.repeat_minutes > 0 {
        let interval = u64::from(job.repeat_minutes) * 60;
        let missed = timestamp.saturating_sub(job.at) / interval;
        let mut next = job.clone();
        next.at = job.at.saturating_add(interval.saturating_mul(missed + 1));
        next.status = Status::Waiting;
        next.feed_report = None;
        next.result = None;
        next.snapshot = None;
        jobs.push(next);
    }
    true
}

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub fn schedule_time(value: &str, delay: u32) -> Result<u64, String> {
    use chrono::{Local, NaiveDateTime, TimeZone};
    if value.trim().is_empty() {
        return Ok(now() + u64::from(delay) * 60);
    }
    let local = NaiveDateTime::parse_from_str(value.trim(), "%Y-%m-%d %H:%M")
        .map_err(|_| "Укажите дату и время в формате ГГГГ-ММ-ДД ЧЧ:ММ".to_string())?;
    let time = Local
        .from_local_datetime(&local)
        .single()
        .ok_or("Это местное время неоднозначно или отсутствует из-за перевода часов")?;
    let unix = u64::try_from(time.timestamp()).map_err(|_| "Дата вне допустимого диапазона")?;
    if unix <= now() {
        return Err("Указанное время уже прошло".into());
    }
    Ok(unix)
}

pub fn display_time(timestamp: u64) -> String {
    use chrono::{Local, TimeZone};
    i64::try_from(timestamp)
        .ok()
        .and_then(|seconds| Local.timestamp_opt(seconds, 0).single())
        .map(|local| local.format("%d.%m %H:%M").to_string())
        .unwrap_or_default()
}

pub fn restore() -> io::Result<Vec<Job>> {
    store::restore(&crate::prefs::data_path("jobs.sqlite")?)
}

pub fn snapshot() -> io::Result<Vec<Job>> {
    store::snapshot(&crate::prefs::data_path("jobs.sqlite")?)
}

pub fn save(jobs: &[Job]) -> io::Result<()> {
    store::save(&crate::prefs::data_path("jobs.sqlite")?, jobs)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_time_rejects_malformed_and_past_dates() {
        assert!(schedule_time("tomorrow 10 am", 0).is_err());
        assert!(schedule_time("2000-01-01 12:00", 0).is_err());
        assert!(schedule_time("", 1).unwrap() >= now() + 59);
        let exact = schedule_time("2035-02-01 12:00", 0).unwrap();
        assert_eq!(display_time(exact), "01.02 12:00");
    }
    #[test]
    fn repeat_skips_expired_slots_and_never_completes_twice() {
        let mut jobs = vec![Job {
            phone: "phone".into(),
            model: "test".into(),
            path: "file".into(),
            at: 100,
            status: Status::Running,
            scenario: None,
            caption: String::new(),
            repeat_minutes: 1,
            rule_id: None,
            feed: None,
            feed_report: None,
            publication: None,
            result: None,
            analytics: None,
            snapshot: None,
        }];
        assert!(complete(&mut jobs, 0, Outcome::Done, 240));
        assert_eq!(jobs.len(), 2);
        assert!(jobs[1].status == Status::Waiting);
        assert_eq!(jobs[1].at, 280);
        assert!(!complete(&mut jobs, 0, Outcome::Done, 240));
        jobs[1].status = Status::Running;
        assert!(complete(&mut jobs, 1, Outcome::Uncertain, 281));
        assert!(jobs[1].status == Status::Uncertain);
        assert_eq!(jobs.len(), 2);
    }
}
