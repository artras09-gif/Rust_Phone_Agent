use crate::{
    bot::Settings,
    jobs::{Job, Status},
    posting::{Mode, Platform, TelegramArchive, TelegramSource},
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Outcome {
    Forwarding,
    ForwardUnconfirmed,
    Archived { message: i64, removal: Removal },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Removal {
    Kept,
    Started,
    Removed,
    Manual,
}

impl Outcome {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Forwarding | Self::ForwardUnconfirmed => "Пересылка требует проверки",
            Self::Archived {
                removal: Removal::Removed,
                ..
            } => "В архиве · исходник удалён",
            Self::Archived {
                removal: Removal::Kept,
                ..
            } => "В архиве",
            Self::Archived { .. } => "В архиве · исходник требует проверки",
        }
    }
}

pub fn permits(s: &Settings, tag: &TelegramArchive) -> bool {
    let source = &tag.source;
    source.message > 0
        && source.chat == s.chat
        && s.stock_topic == Some(source.topic)
        && s.archive_topic == Some(tag.destination)
        && tag.destination != source.topic
}

fn matches_source(job: &Job, source: &TelegramSource) -> bool {
    job.publication.as_ref().is_some_and(|plan| {
        plan.mode == Mode::Publish
            && plan.fingerprint == source.fingerprint
            && plan
                .telegram
                .as_ref()
                .is_some_and(|tag| &tag.source == source)
    })
}

pub fn duplicate(queue: &[Job], incoming: &Job) -> bool {
    let Some(plan) = &incoming.publication else {
        return false;
    };
    let Some(tag) = &plan.telegram else {
        return false;
    };
    queue.iter().any(|job| {
        matches_source(job, &tag.source)
            && job.phone == incoming.phone
            && job
                .publication
                .as_ref()
                .is_some_and(|prior| prior.platform == plan.platform)
            && matches!(
                job.status,
                Status::Waiting | Status::Running | Status::Done | Status::Uncertain
            )
    })
}

pub fn ready(jobs: &[Job], settings: &Settings) -> Vec<TelegramArchive> {
    let Some(phone) = &settings.phone else {
        return Vec::new();
    };
    let mut groups = BTreeMap::<TelegramSource, (TelegramArchive, BTreeSet<Platform>)>::new();
    for job in jobs.iter().filter(|job| &job.phone == phone) {
        let Some(plan) = &job.publication else {
            continue;
        };
        let Some(tag) = &plan.telegram else {
            continue;
        };
        if !matches_source(job, &tag.source) || !permits(settings, tag) || tag.platforms.is_empty()
        {
            continue;
        }
        let (expected, done) = groups
            .entry(tag.source.clone())
            .or_insert_with(|| (tag.clone(), BTreeSet::new()));
        expected.platforms.extend(&tag.platforms);
        expected.remove_source &= tag.remove_source;
        if job.status == Status::Done && job.result.is_some() {
            done.insert(plan.platform);
        }
    }
    groups
        .into_values()
        .filter_map(|(tag, confirmed)| tag.platforms.is_subset(&confirmed).then_some(tag))
        .collect()
}

fn api_call(client: &ureq::Agent, api: &str, method: &str, body: Value) -> Result<Value, String> {
    let response = client
        .post(&format!("{api}/{method}"))
        .header("Content-Type", "application/json")
        .send(body.to_string().as_bytes())
        .map_err(|_| "Telegram не подтвердил операцию")?;
    crate::inbox::decode(response)
}

pub fn apply(
    client: &ureq::Agent,
    api: &str,
    settings: &Settings,
    bot: &str,
    tag: &TelegramArchive,
    mut record: impl FnMut(Outcome) -> Result<(), String>,
) -> Result<Outcome, String> {
    if tag.source.bot != bot || !permits(settings, tag) {
        return Err("Исходное сообщение не относится к настроенным запасам бота".into());
    }
    forward_then_remove(
        settings,
        tag,
        crate::jobs::now(),
        &mut record,
        |method, body| api_call(client, api, method, body),
    )
}

fn forward_then_remove(
    settings: &Settings,
    tag: &TelegramArchive,
    now: u64,
    record: &mut impl FnMut(Outcome) -> Result<(), String>,
    mut call: impl FnMut(&str, Value) -> Result<Value, String>,
) -> Result<Outcome, String> {
    let source = &tag.source;
    record(Outcome::Forwarding)?;
    let forward = call(
        "forwardMessage",
        json!({
            "chat_id":source.chat, "from_chat_id":source.chat,
            "message_id":source.message, "message_thread_id":tag.destination,
        }),
    );
    let Some(archived) = forward.ok().and_then(|value| {
        let message = value["message_id"].as_i64()?;
        (message > 0
            && message != source.message
            && value["chat"]["id"].as_i64() == Some(source.chat)
            && value["message_thread_id"].as_i64() == Some(tag.destination))
        .then_some(message)
    }) else {
        let outcome = Outcome::ForwardUnconfirmed;
        record(outcome.clone())?;
        return Ok(outcome);
    };

    let make = |removal| Outcome::Archived {
        message: archived,
        removal,
    };
    let removal = if !tag.remove_source || !settings.archive_delete {
        Removal::Kept
    } else if source.posted == 0 || now.saturating_sub(source.posted) >= 48 * 3600 {
        Removal::Manual
    } else {
        // Persist the archive receipt before any mutation of the source.
        record(make(Removal::Started))?;
        match call(
            "deleteMessage",
            json!({"chat_id":source.chat,"message_id":source.message}),
        ) {
            Ok(Value::Bool(true)) => Removal::Removed,
            _ => Removal::Manual,
        }
    };
    let outcome = make(removal);
    record(outcome.clone())?;
    Ok(outcome)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    fn fixture() -> (Settings, TelegramArchive) {
        let settings = Settings {
            chat: -25,
            stock_topic: Some(12),
            archive_topic: Some(16),
            archive_delete: true,
            phone: Some("test-phone".into()),
            ..Settings::default()
        };
        let tag = TelegramArchive {
            source: TelegramSource {
                bot: "42".into(),
                chat: -25,
                message: 88,
                topic: 12,
                posted: 1000,
                fingerprint: "a".repeat(64),
            },
            destination: 16,
            platforms: BTreeSet::from([Platform::TikTok, Platform::Reels]),
            remove_source: true,
        };
        (settings, tag)
    }

    fn task(tag: &TelegramArchive, platform: &str, status: &str) -> Job {
        serde_json::from_value(json!({
            "phone":"test-phone","model":"fixture","path":"fixture.mp4","at":1200,"status":status,
            "publication": {"platform":platform,"mode":"publish","fingerprint":tag.source.fingerprint,"size":100,"telegram":tag},
            "result":{"at":1210,"text":"fixture"}
        })).unwrap()
    }

    #[test]
    fn waits_for_every_confirmed_platform_for_the_same_phone_and_source() {
        let (settings, tag) = fixture();
        let mut jobs = vec![
            task(&tag, "tik_tok", "Done"),
            task(&tag, "reels", "Uncertain"),
        ];
        assert!(ready(&jobs, &settings).is_empty());
        jobs[1].status = Status::Done;
        assert_eq!(ready(&jobs, &settings).len(), 1);
        assert!(duplicate(&jobs, &task(&tag, "reels", "Waiting")));
        jobs[1].phone = "another".into();
        assert!(ready(&jobs, &settings).is_empty());
        jobs[1].phone = "test-phone".into();
        jobs[1].publication.as_mut().unwrap().fingerprint = "b".repeat(64);
        assert!(ready(&jobs, &settings).is_empty());
    }

    #[test]
    fn confirms_archive_receipt_before_removing_the_exact_source() {
        let (settings, tag) = fixture();
        let changes = RefCell::new(Vec::new());
        let outcome = forward_then_remove(
            &settings,
            &tag,
            1100,
            &mut |value| {
                changes.borrow_mut().push(value);
                Ok(())
            },
            |method, body| match method {
                "forwardMessage" => {
                    assert_eq!(&*changes.borrow(), &[Outcome::Forwarding]);
                    assert_eq!(body["chat_id"], -25);
                    assert_eq!(body["from_chat_id"], -25);
                    assert_eq!(body["message_thread_id"], 16);
                    assert_eq!(body["message_id"], 88);
                    Ok(json!({"message_id":111,"chat":{"id":-25},"message_thread_id":16}))
                }
                "deleteMessage" => {
                    assert_eq!(
                        changes.borrow()[1],
                        Outcome::Archived {
                            message: 111,
                            removal: Removal::Started
                        }
                    );
                    assert_eq!(body, json!({"chat_id":-25,"message_id":88}));
                    Ok(json!(true))
                }
                _ => panic!("unexpected Bot API method"),
            },
        )
        .unwrap();
        assert_eq!(
            outcome,
            Outcome::Archived {
                message: 111,
                removal: Removal::Removed
            }
        );
    }

    #[test]
    fn leaves_source_intact_when_forwarding_fails_or_destination_differs() {
        let (settings, tag) = fixture();
        for response in [
            Err("timeout".into()),
            Ok(json!({"message_id":111,"chat":{"id":-25},"message_thread_id":17})),
        ] {
            let outcome =
                forward_then_remove(&settings, &tag, 1100, &mut |_| Ok(()), |method, _| {
                    assert_eq!(method, "forwardMessage");
                    response.clone()
                })
                .unwrap();
            assert_eq!(outcome, Outcome::ForwardUnconfirmed);
        }
        let outcome = forward_then_remove(
            &settings,
            &tag,
            1000 + 48 * 3600,
            &mut |_| Ok(()),
            |method, _| {
                assert_eq!(method, "forwardMessage");
                Ok(json!({"message_id":111,"chat":{"id":-25},"message_thread_id":16}))
            },
        )
        .unwrap();
        assert_eq!(
            outcome,
            Outcome::Archived {
                message: 111,
                removal: Removal::Manual
            }
        );
    }

    #[test]
    fn loopback_api_receives_forward_before_delete() {
        use std::{
            io::{Read, Write},
            net::TcpListener,
            time::Duration,
        };
        let (settings, mut tag) = fixture();
        tag.source.posted = crate::jobs::now();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let base = format!("http://{}/bot-fixture", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            for (method, result) in [
                (
                    "forwardMessage",
                    json!({"message_id":111,"chat":{"id":-25},"message_thread_id":16}),
                ),
                ("deleteMessage", json!(true)),
            ] {
                let deadline = std::time::Instant::now() + Duration::from_secs(5);
                let mut socket = loop {
                    match listener.accept() {
                        Ok((socket, _)) => break socket,
                        Err(err)
                            if err.kind() == std::io::ErrorKind::WouldBlock
                                && std::time::Instant::now() < deadline =>
                        {
                            std::thread::sleep(Duration::from_millis(15))
                        }
                        Err(err) => panic!("Local API: {err}"),
                    }
                };
                socket.set_nonblocking(false).unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut bytes = Vec::new();
                let mut buffer = [0; 512];
                let start = loop {
                    let len = socket.read(&mut buffer).unwrap();
                    assert!(len > 0);
                    bytes.extend_from_slice(&buffer[..len]);
                    if let Some(head) = bytes.windows(4).position(|bytes| bytes == b"\r\n\r\n") {
                        let headers = String::from_utf8_lossy(&bytes[..head]).to_ascii_lowercase();
                        let content = headers
                            .lines()
                            .find_map(|line| line.strip_prefix("content-length:"))
                            .unwrap()
                            .trim()
                            .parse::<usize>()
                            .unwrap();
                        if bytes.len() >= head + 4 + content {
                            break head + 4;
                        }
                    }
                };
                assert!(String::from_utf8_lossy(&bytes[..start])
                    .starts_with(&format!("POST /bot-fixture/{method} ")));
                let data: Value = serde_json::from_slice(&bytes[start..]).unwrap();
                assert_eq!(data["message_id"], 88);
                assert_eq!(data["chat_id"], -25);
                if method == "forwardMessage" {
                    assert_eq!(data["message_thread_id"], 16);
                }
                let body = json!({"ok":true,"result":result}).to_string();
                write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            }
        });
        let client = ureq::Agent::new_with_defaults();
        let mut ledger = Vec::new();
        let result = apply(&client, &base, &settings, "42", &tag, |state| {
            ledger.push(state);
            Ok(())
        })
        .unwrap();
        server.join().unwrap();
        assert_eq!(
            result,
            Outcome::Archived {
                message: 111,
                removal: Removal::Removed
            }
        );
        assert_eq!(ledger.len(), 3);
    }
}
