use crate::{bot, library::Link};
use chrono::{DateTime, Days, NaiveTime, TimeZone};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

const TEXT_LIMIT: usize = 4000;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub share_saved: bool,
    pub topic: Option<i64>,
    pub times: Vec<String>,
    pub minimum: usize,
    pub since: u64,
}

impl Settings {
    pub fn valid_minimum(&self) -> usize {
        self.minimum.clamp(1, 200)
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.topic.is_some_and(|id| id <= 0) {
            return Err("ID темы подборки должен быть положительным числом".into());
        }
        if self.times.iter().any(|time| parse_time(time).is_none()) {
            return Err("Укажите часы подборки в формате ЧЧ:ММ".into());
        }
        if self.share_saved && self.minimum > 200 {
            return Err("Порог новых ссылок должен быть не больше 200".into());
        }
        Ok(())
    }
}

fn parse_time(value: &str) -> Option<NaiveTime> {
    NaiveTime::parse_from_str(value.trim(), "%H:%M").ok()
}

pub fn parse_times(value: &str) -> Result<Vec<String>, String> {
    let mut times = BTreeSet::new();
    for raw in value
        .split([',', ';', '\n'])
        .map(str::trim)
        .filter(|time| !time.is_empty())
    {
        times.insert(parse_time(raw).ok_or("Укажите часы подборки в формате ЧЧ:ММ через запятую")?);
    }
    Ok(times
        .into_iter()
        .map(|time| time.format("%H:%M").to_string())
        .collect())
}

pub fn latest_due<T: TimeZone>(clock: DateTime<T>, times: &[String]) -> Option<u64> {
    let today = clock.date_naive();
    [Some(today), today.checked_sub_days(Days::new(1))]
        .into_iter()
        .flatten()
        .flat_map(|date| {
            times
                .iter()
                .filter_map(move |time| parse_time(time).map(|time| date.and_time(time)))
        })
        .filter_map(|time| clock.timezone().from_local_datetime(&time).earliest())
        .filter(|time| time.timestamp() <= clock.timestamp())
        .filter_map(|time| time.timestamp().try_into().ok())
        .max()
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Route {
    pub delivered: BTreeSet<String>,
    pub pending: BTreeSet<String>,
    pub last_slot: Option<u64>,
}

pub type Ledger = BTreeMap<i64, Route>;

pub struct Request {
    pub mode: Mode,
    pub thread: Option<i64>,
    pub links: Vec<Link>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Scheduled(u64),
    SendNow,
    CommandNew,
    History(usize),
}

struct Batch {
    text: String,
    ids: Vec<String>,
    keys: Vec<Vec<(String, String)>>,
}

fn entry(link: &Link) -> Option<(String, String, i8)> {
    let (url, network) = crate::library::normalize(&link.address).ok()?;
    let id = crate::library::link_id(&url);
    let note = link.note.split_whitespace().collect::<Vec<_>>().join(" ");
    let label = if note.is_empty() {
        network
    } else {
        format!("{network} · {}", note.chars().take(180).collect::<String>())
    };
    let text = format!("{label}\n{url}");
    (text.encode_utf16().count() + 40 <= TEXT_LIMIT).then_some((id, text, link.rating))
}

/// Ряд кнопок оценки для пары ссылок: «👍» и «👎», выбранная оценка отмечена.
fn rate_keys(pair: &[(String, i8)]) -> Vec<(String, String)> {
    pair.iter()
        .flat_map(|(id, rating)| {
            [
                (
                    if *rating > 0 { "✓ 👍" } else { "👍" }.to_owned(),
                    format!("link:{id}:1"),
                ),
                (
                    if *rating < 0 { "✓ 👎" } else { "👎" }.to_owned(),
                    format!("link:{id}:-1"),
                ),
            ]
        })
        .collect()
}

fn batches(request: &Request, route: &Route) -> Vec<Batch> {
    let history = matches!(request.mode, Mode::History(_));
    let limit = match request.mode {
        Mode::History(limit) => limit.clamp(1, 200),
        _ => usize::MAX,
    };
    let heading = if history {
        "Последние ссылки"
    } else {
        "Новые ссылки"
    };
    let mut links = request.links.iter().collect::<Vec<_>>();
    links.sort_by_key(|link| std::cmp::Reverse(link.first_seen));
    let mut unique = BTreeSet::new();
    let mut batches = Vec::new();
    let mut current = Batch {
        text: heading.into(),
        ids: Vec::new(),
        keys: Vec::new(),
    };
    let mut pair: Vec<(String, i8)> = Vec::new();
    for (id, text, rating) in links
        .into_iter()
        .filter_map(entry)
        .filter(|(id, _, _)| {
            (history || (!route.delivered.contains(id) && !route.pending.contains(id)))
                && unique.insert(id.clone())
        })
        .take(limit)
    {
        if current.text.encode_utf16().count() + 2 + text.encode_utf16().count() > TEXT_LIMIT {
            if !pair.is_empty() {
                current.keys.push(rate_keys(&pair));
                pair.clear();
            }
            batches.push(current);
            current = Batch {
                text: heading.into(),
                ids: Vec::new(),
                keys: Vec::new(),
            };
        }
        current.text.push_str("\n\n");
        current.text.push_str(&text);
        current.ids.push(id.clone());
        pair.push((id, rating));
        if pair.len() == 2 {
            current.keys.push(rate_keys(&pair));
            pair.clear();
        }
    }
    if !pair.is_empty() {
        current.keys.push(rate_keys(&pair));
    }
    if !current.ids.is_empty() {
        batches.push(current);
    }
    batches
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResultInfo {
    AlreadySent,
    WaitingForMinimum,
    Sent { links: usize, messages: usize },
    Rejected { links: usize },
    NeedsReview { links: usize },
    Stopped { links: usize },
}

impl ResultInfo {
    pub fn label(self) -> String {
        match self {
            Self::AlreadySent => "Подборка за этот срок уже отправлена".into(),
            Self::WaitingForMinimum => "Новых ссылок пока недостаточно".into(),
            Self::Sent { links, messages } => format!("Ссылок отправлено: {links} · сообщений: {messages}"),
            Self::Rejected { links } => format!("Telegram отклонил сообщение · отправлено ссылок: {links}"),
            Self::NeedsReview { links } => format!("Подтверждение Telegram потеряно · отправлено ссылок: {links}. Проверьте последнее сообщение."),
            Self::Stopped { links } => format!("Отправка остановлена · отправлено ссылок: {links}"),
        }
    }
}

pub fn deliver(
    request: &Request,
    mut route: Route,
    minimum: usize,
    mut save: impl FnMut(&Route) -> Result<(), String>,
    mut send: impl FnMut(bot::Reply) -> Result<(), bot::SendError>,
    stopped: impl Fn() -> bool,
) -> Result<ResultInfo, String> {
    if let Mode::Scheduled(slot) = request.mode {
        if route.last_slot.is_some_and(|last| last >= slot) {
            return Ok(ResultInfo::AlreadySent);
        }
    }
    let history = matches!(request.mode, Mode::History(_));
    let batches = batches(request, &route);
    let links = batches.iter().map(|batch| batch.ids.len()).sum::<usize>();
    if links == 0 || matches!(request.mode, Mode::Scheduled(_)) && links < minimum {
        if matches!(request.mode, Mode::Scheduled(_)) {
            return Ok(ResultInfo::WaitingForMinimum);
        }
        let text = if !history && !route.pending.is_empty() {
            "Новых ссылок нет. Часть предыдущей подборки требует проверки в чате."
        } else if history {
            "Ссылок пока нет"
        } else {
            "Новых ссылок нет. /links 20 покажет последние."
        };
        return Ok(
            match send(bot::Reply {
                text: text.into(),
                thread: request.thread,
                buttons: Vec::new(),
            }) {
                Ok(()) => ResultInfo::WaitingForMinimum,
                Err(bot::SendError::Rejected) => ResultInfo::Rejected { links: 0 },
                Err(bot::SendError::Unconfirmed) => ResultInfo::NeedsReview { links: 0 },
            },
        );
    }

    let mut sent = 0;
    let mut messages = 0;
    for batch in batches {
        if stopped() {
            return Ok(ResultInfo::Stopped { links: sent });
        }
        if !history {
            route.pending.extend(batch.ids.iter().cloned());
            save(&route)?;
        }
        match send(bot::Reply {
            text: batch.text,
            thread: request.thread,
            buttons: batch.keys,
        }) {
            Ok(()) => {
                sent += batch.ids.len();
                messages += 1;
                if !history {
                    for id in batch.ids {
                        route.pending.remove(&id);
                        route.delivered.insert(id);
                    }
                    save(&route)?;
                }
            }
            Err(bot::SendError::Rejected) => {
                if !history {
                    for id in batch.ids {
                        route.pending.remove(&id);
                    }
                    save(&route)?;
                }
                return Ok(ResultInfo::Rejected { links: sent });
            }
            Err(bot::SendError::Unconfirmed) => return Ok(ResultInfo::NeedsReview { links: sent }),
        }
    }
    if let Mode::Scheduled(slot) = request.mode {
        route.last_slot = Some(slot);
        save(&route)?;
    }
    Ok(ResultInfo::Sent {
        links: sent,
        messages,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use std::cell::RefCell;

    fn item(suffix: &str, timestamp: u64) -> Link {
        Link {
            address: format!("https://example.test/{suffix}"),
            network: "Fixture".into(),
            note: "Сохранённое видео".into(),
            source: "fixture".into(),
            first_seen: timestamp,
            rating: 0,
        }
    }

    fn request(mode: Mode) -> Request {
        Request {
            mode,
            thread: Some(19),
            links: vec![item("first", 10), item("second", 20)],
        }
    }

    #[test]
    fn finds_missed_daily_slot_without_using_a_future_time() {
        let times = parse_times("21:00, 13:15; 21:00").unwrap();
        assert_eq!(times, ["13:15", "21:00"]);
        assert!(parse_times("29:00").is_err());
        let today = Utc.with_ymd_and_hms(2026, 12, 27, 21, 5, 0).unwrap();
        let same_day = Utc.with_ymd_and_hms(2026, 12, 27, 21, 0, 0).unwrap();
        assert_eq!(latest_due(today, &times), Some(same_day.timestamp() as u64));
        let morning = Utc.with_ymd_and_hms(2026, 12, 28, 8, 0, 0).unwrap();
        assert_eq!(
            latest_due(morning, &times),
            Some(same_day.timestamp() as u64)
        );
    }

    #[test]
    fn keeps_complete_urls_when_splitting_a_unicode_digest() {
        let links = (0..40)
            .map(|id| {
                let mut link = item(&format!("{id}/{}", "x".repeat(900)), id);
                link.note = "🎬".repeat(200);
                link
            })
            .collect::<Vec<_>>();
        let request = Request {
            mode: Mode::SendNow,
            thread: None,
            links,
        };
        let messages = batches(&request, &Route::default());
        assert!(messages.len() > 1);
        assert!(messages
            .iter()
            .all(|batch| batch.text.encode_utf16().count() <= TEXT_LIMIT));
        let text = messages
            .into_iter()
            .map(|batch| batch.text)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(request
            .links
            .iter()
            .all(|link| text.contains(&link.address)));
    }

    #[test]
    fn marks_delivered_only_after_confirmation_and_history_keeps_the_ledger() {
        let ledger = RefCell::new(Route::default());
        let req = request(Mode::Scheduled(100));
        let outcome = deliver(
            &req,
            Route::default(),
            2,
            |value| {
                ledger.replace(value.clone());
                Ok(())
            },
            |reply| {
                assert_eq!(reply.thread, Some(19));
                assert_ne!(ledger.borrow().pending.len(), 0);
                assert!(ledger.borrow().delivered.is_empty());
                Ok(())
            },
            || false,
        )
        .unwrap();
        assert_eq!(
            outcome,
            ResultInfo::Sent {
                links: 2,
                messages: 1
            }
        );
        assert_eq!(ledger.borrow().delivered.len(), 2);
        assert_eq!(ledger.borrow().last_slot, Some(100));
        assert_eq!(
            deliver(
                &req,
                ledger.borrow().clone(),
                2,
                |_| panic!("Completed slot must not be changed"),
                |_| panic!("Completed slot must not be sent"),
                || false
            )
            .unwrap(),
            ResultInfo::AlreadySent
        );
        let history = request(Mode::History(1));
        assert_eq!(
            deliver(
                &history,
                ledger.borrow().clone(),
                2,
                |_| panic!("History keeps delivery marks"),
                |reply| {
                    assert!(reply.text.contains("/second"));
                    assert!(!reply.text.contains("/first"));
                    Ok(())
                },
                || false
            )
            .unwrap(),
            ResultInfo::Sent {
                links: 1,
                messages: 1
            }
        );
    }

    #[test]
    fn distinguishes_retryable_rejection_from_ambiguous_delivery() {
        let req = request(Mode::Scheduled(100));
        for error in [bot::SendError::Rejected, bot::SendError::Unconfirmed] {
            let mut ledger = Route::default();
            let status = deliver(
                &req,
                Route::default(),
                1,
                |value| {
                    ledger = value.clone();
                    Ok(())
                },
                |_| Err(error),
                || false,
            )
            .unwrap();
            assert!(ledger.delivered.is_empty());
            assert!(ledger.last_slot.is_none());
            if error == bot::SendError::Rejected {
                assert!(ledger.pending.is_empty());
                assert_eq!(status, ResultInfo::Rejected { links: 0 });
            } else {
                assert_eq!(ledger.pending.len(), 2);
                assert_eq!(status, ResultInfo::NeedsReview { links: 0 });
                assert_eq!(
                    deliver(
                        &req,
                        ledger,
                        1,
                        |_| Ok(()),
                        |_| panic!("Do not replay an unconfirmed message"),
                        || false
                    )
                    .unwrap(),
                    ResultInfo::WaitingForMinimum
                );
            }
        }
    }
}
