use crate::jobs::{Job, Status};
use chrono::{
    DateTime, Datelike, Duration, Local, NaiveDateTime, NaiveTime, TimeZone, Utc, Weekday,
};
use serde::{Deserialize, Serialize};
use std::io;

pub const DAYS: &[&str] = &["Пн", "Вт", "Ср", "Чт", "Пт", "Сб", "Вс"];

#[derive(Clone, Serialize, Deserialize)]
pub struct Rule {
    pub id: u64,
    pub name: String,
    pub days: [bool; 7],
    pub time: String,
    pub enabled: bool,
    pub created: u64,
    pub template: Job,
}

pub fn load() -> io::Result<Vec<Rule>> {
    crate::prefs::read("calendar.json")
}
pub fn save(rules: &[Rule]) -> io::Result<()> {
    crate::prefs::write("calendar.json", &rules)
}

pub fn parse_time(text: &str) -> Result<NaiveTime, String> {
    NaiveTime::parse_from_str(text.trim(), "%H:%M")
        .map_err(|_| "Укажите время в формате ЧЧ:ММ".into())
}

fn active_on(days: &[bool; 7], day: Weekday) -> bool {
    days[day.num_days_from_monday() as usize]
}

fn scheduled<T: TimeZone>(zone: &T, date: NaiveDateTime) -> Option<u64> {
    u64::try_from(zone.from_local_datetime(&date).single()?.timestamp()).ok()
}

fn eligible<T: TimeZone>(rule: &Rule, now: DateTime<T>) -> Option<u64> {
    let time = parse_time(&rule.time).ok()?;
    let timestamp = u64::try_from(now.timestamp()).ok()?;
    for days_ago in 0..=1 {
        let date = now
            .date_naive()
            .checked_sub_signed(Duration::days(days_ago))?;
        if !active_on(&rule.days, date.weekday()) {
            continue;
        }
        let Some(at) = scheduled(&now.timezone(), date.and_time(time)) else {
            continue;
        };
        if at <= timestamp && timestamp - at <= 1800 && at >= rule.created {
            return Some(at);
        }
    }
    None
}

pub fn next(rule: &Rule, now: DateTime<Local>) -> Option<u64> {
    let time = parse_time(&rule.time).ok()?;
    let now_unix = u64::try_from(now.timestamp()).ok()?;
    (0..=7).find_map(|day| {
        let date = now.date_naive().checked_add_signed(Duration::days(day))?;
        if !active_on(&rule.days, date.weekday()) {
            return None;
        }
        scheduled(&Local, date.and_time(time)).filter(|at| *at > now_unix)
    })
}

pub fn queue_due(rules: &[Rule], jobs: &mut Vec<Job>, timestamp: u64) -> usize {
    let now = DateTime::<Utc>::from_timestamp(i64::try_from(timestamp).unwrap_or(i64::MAX), 0);
    let Some(now) = now.map(|time| time.with_timezone(&Local)) else {
        return 0;
    };
    let mut count = 0;
    for rule in rules.iter().filter(|rule| rule.enabled) {
        let Some(at) = eligible(rule, now) else {
            continue;
        };
        if jobs
            .iter()
            .any(|job| job.rule_id == Some(rule.id) && job.at == at)
        {
            continue;
        }
        let mut job = rule.template.clone();
        job.at = at;
        job.status = Status::Waiting;
        job.feed_report = None;
        job.result = None;
        job.snapshot = None;
        job.repeat_minutes = 0;
        job.rule_id = Some(rule.id);
        jobs.push(job);
        count += 1;
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;
    fn rule() -> Rule {
        Rule {
            id: 12,
            name: "Test".into(),
            days: [true; 7],
            time: "23:55".into(),
            enabled: true,
            created: 0,
            template: Job {
                phone: "test".into(),
                model: "test".into(),
                path: "video.mp4".into(),
                at: 0,
                status: Status::Waiting,
                scenario: None,
                caption: String::new(),
                repeat_minutes: 0,
                rule_id: None,
                feed: None,
                feed_report: None,
                publication: None,
                result: None,
                analytics: None,
                snapshot: None,
            },
        }
    }
    #[test]
    fn schedule_at_midnight_checks_previous_day() {
        let now = Utc.with_ymd_and_hms(2026, 1, 6, 0, 7, 0).unwrap();
        let event = eligible(&rule(), now).unwrap();
        assert_eq!(
            event,
            Utc.with_ymd_and_hms(2026, 1, 5, 23, 55, 0)
                .unwrap()
                .timestamp() as u64
        );
    }
    #[test]
    fn expired_and_predating_creation_are_ignored() {
        let now = Utc.with_ymd_and_hms(2026, 1, 6, 0, 40, 0).unwrap();
        assert!(eligible(&rule(), now).is_none());
        let near = Utc.with_ymd_and_hms(2026, 1, 6, 0, 2, 0).unwrap();
        let mut newer = rule();
        newer.created = near.timestamp() as u64;
        assert!(eligible(&newer, near).is_none());
    }
    #[test]
    fn queue_stores_only_one_copy_per_occurrence() {
        let now = Local::now();
        let mut current = rule();
        current.time = now.format("%H:%M").to_string();
        let mut queue = Vec::new();
        assert_eq!(
            queue_due(
                std::slice::from_ref(&current),
                &mut queue,
                now.timestamp() as u64
            ),
            1
        );
        assert_eq!(queue_due(&[current], &mut queue, now.timestamp() as u64), 0);
        assert_eq!(queue[0].rule_id, Some(12));
    }
}
