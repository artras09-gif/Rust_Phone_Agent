use super::*;
use crate::{posting::Platform, scenario::Step};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader};
use std::net::{TcpListener, TcpStream};

fn request(socket: &mut TcpStream) -> (String, Value) {
    socket.set_nonblocking(false).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let mut buffer = BufReader::new(socket);
    let mut line = String::new();
    buffer.read_line(&mut line).unwrap();
    let target = line.split_whitespace().nth(1).unwrap().to_owned();
    let mut length = 0;
    loop {
        line.clear();
        assert_ne!(buffer.read_line(&mut line).unwrap(), 0);
        if line == "\r\n" {
            break;
        }
        let lower = line.to_ascii_lowercase();
        if let Some(value) = lower.strip_prefix("content-length:") {
            length = value.trim().parse().unwrap();
        }
    }
    let mut body = vec![0; length];
    buffer.read_exact(&mut body).unwrap();
    let data = if body.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&body).unwrap()
    };
    (target, data)
}

fn respond(socket: &mut TcpStream, result: Value) {
    let body = json!({"ok": true, "result":result}).to_string();
    write!(
        socket,
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    ).unwrap();
}

fn stock_command(update: i64, owner: i64, bot: &str, chat: i64) -> Value {
    json!({"update_id":update,"message":{
        "message_id":800 + update,"date":jobs::now(),"chat":{"id":chat},
        "from":{"id":owner},"message_thread_id":12,"text":bot,
        "reply_to_message":{"message_id":77,"date":100,"chat":{"id":chat},"message_thread_id":12,
          "caption":"куда: TikTok, Reels\nописание: Заголовок 🎬\nописание рилс: Для Reels",
          "video":{"file_id":"selected-stock","file_name":"old.mp4","file_size":6}}
    }})
}

fn callback(update: i64, owner: i64, chat: i64, thread: i64, message: i64, action: &str) -> Value {
    json!({"update_id":update,"callback_query":{
        "id":format!("cb-{update}"),"from":{"id":owner},"data":format!("post:103:{action}"),
        "message":{"message_id":message,"date":jobs::now(),"chat":{"id":chat},"message_thread_id":thread}
    }})
}

#[test]
fn album_parts_survive_restart_and_attach_only_to_their_own_videos() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let image = image::RgbImage::from_pixel(48, 64, image::Rgb([140, 62, 18]));
    let jpeg = root.join("first.jpg");
    let webp = root.join("second.webp");
    image.save(&jpeg).unwrap();
    image.save(&webp).unwrap();
    let video = root.join("sample.mp4");
    std::fs::write(&video, b"album clip").unwrap();

    let storage = || Storage {
        state: root.join("state.json"),
        media: root.join("download"),
    };
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let unlocked = Arc::new(AtomicBool::new(false));
    let server_unlocked = unlocked.clone();
    let server_quit = Arc::new(AtomicBool::new(false));
    let stop_server = server_quit.clone();
    let (position_tx, position_rx) = mpsc::sync_channel(1);
    let server = std::thread::spawn(move || {
        let mut position_tx = Some(position_tx);
        let mut downloads = Vec::new();
        let mut cards = Vec::<String>::new();
        let update = |id, sender, thread, group, attachment: Value| {
            let mut message = json!({
                "message_id": id, "date": jobs::now(), "chat": {"id": -50},
                "from": {"id": sender}, "message_thread_id": thread, "media_group_id": group
            });
            message
                .as_object_mut()
                .unwrap()
                .extend(attachment.as_object().unwrap().clone());
            json!({"update_id": id, "message": message})
        };
        let videos =
            |name| json!({"video":{"file_id":name,"file_name":"sample.mp4","file_size":10}});
        let photo = |id| {
            json!({"photo":[
                {"file_id":"thumbnail","width":24,"height":24},
                {"file_id":id,"width":48,"height":64}
            ]})
        };
        let deadline = Instant::now() + Duration::from_secs(15);
        while !stop_server.load(Ordering::Acquire) && Instant::now() < deadline {
            let (mut socket, _) = match listener.accept() {
                Ok(pair) => pair,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10));
                    continue;
                }
                Err(error) => panic!("{error}"),
            };
            let (target, data) = request(&mut socket);
            let result = if target.ends_with("/getMe") {
                json!({"username":"FixtureBot"})
            } else if target.contains("/getUpdates") {
                if !target.contains("offset=") {
                    json!([update(
                        200,
                        42,
                        5,
                        "photo-first",
                        json!({
                            "caption":"Текст с изображения",
                            "document":{"file_id":"second-image","file_name":"second.webp","mime_type":"image/webp"}
                        })
                    )])
                } else if target.contains("offset=201") && !server_unlocked.load(Ordering::Acquire)
                {
                    if let Some(position_tx) = position_tx.take() {
                        position_tx.send(()).unwrap();
                    }
                    json!([])
                } else if target.contains("offset=201") {
                    json!([
                        update(201, 42, 5, "video-first", videos("first-video")),
                        update(202, 7, 5, "video-first", photo("wrong-sender")),
                        update(203, 42, 5, "photo-first", videos("second-video")),
                    ])
                } else if target.contains("offset=204") {
                    json!([
                        update(204, 42, 8, "video-first", photo("wrong-topic")),
                        update(205, 42, 5, "video-first", photo("first-image")),
                    ])
                } else {
                    json!([])
                }
            } else if let Some(id) = target.split("file_id=").nth(1) {
                downloads.push(id.to_owned());
                let path = match id {
                    "first-video" | "second-video" => &video,
                    "first-image" => &jpeg,
                    "second-image" => &webp,
                    _ => panic!("Unrelated Telegram file was requested: {id}"),
                };
                json!({"file_path":path, "file_size":std::fs::metadata(path).unwrap().len()})
            } else if target.ends_with("/sendMessage") {
                assert_eq!(data["message_thread_id"], 5);
                assert!(data["text"]
                    .as_str()
                    .unwrap()
                    .contains("Обложка из альбома"));
                cards.push(data["text"].as_str().unwrap().to_owned());
                json!({"message_id": 900+cards.len()})
            } else {
                panic!("Unexpected Bot API fixture request: {target}");
            };
            respond(&mut socket, result);
        }
        (downloads, cards)
    });
    let settings = Settings {
        chat: -50,
        owner: Some(42),
        commands: true,
        posting: true,
        video_topic: Some(5),
        phone: Some("registered-phone".into()),
        endpoint: base,
        media_root: root.display().to_string(),
        ..Settings::default()
    };
    let start = || {
        let settings = settings.clone();
        let storage = storage();
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = stop.clone();
        let (tx, rx) = mpsc::channel();
        let (writer, outgoing) = mpsc::sync_channel(4);
        let worker = std::thread::spawn(move || {
            let _writer = writer;
            poll_at(
                "123456:fixture_only_test_token",
                &settings,
                &worker_stop,
                &tx,
                outgoing,
                storage,
            )
        });
        (stop, rx, worker)
    };
    let (quit, _, worker) = start();
    position_rx.recv_timeout(Duration::from_secs(10)).unwrap();
    quit.store(true, Ordering::Release);
    worker.join().unwrap().unwrap();
    unlocked.store(true, Ordering::Release);
    let (quit, rx, worker) = start();
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let event = rx
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap();
        match event {
            Event::Added(items) if items.len() == 2 => break,
            Event::Delivery(error) | Event::Error(error) => panic!("{error}"),
            _ => {}
        }
    }
    quit.store(true, Ordering::Release);
    worker.join().unwrap().unwrap();
    server_quit.store(true, Ordering::Release);
    let (mut downloads, cards) = server.join().unwrap();
    downloads.sort();
    assert_eq!(
        downloads,
        ["first-image", "first-video", "second-image", "second-video"]
    );
    assert_eq!(cards.len(), 2);
    assert!(cards
        .iter()
        .any(|text| text.contains("Текст с изображения")));
    let state: State = serde_json::from_slice(&std::fs::read(storage().state).unwrap()).unwrap();
    assert_eq!(state.posts.len(), 2);
    for (id, expected) in [
        (201, "telegram-cover-205.jpg"),
        (203, "telegram-cover-200.webp"),
    ] {
        let mut draft = state.posts.get(&id).unwrap().clone();
        let cover = draft.item.cover.as_ref().unwrap();
        assert!(cover.path.ends_with(expected));
        assert!(cover.prepare().is_ok());
        draft.targets = [Platform::TikTok, Platform::Reels, Platform::Facebook].into();
        draft.confirm(jobs::now() + 60).unwrap();
        let queued = bot_post::jobs_for(
            &draft,
            &settings,
            &Default::default(),
            jobs::now(),
            "Redmi",
            &[],
        )
        .unwrap();
        assert_eq!(queued.len(), 3);
        for job in &queued {
            let plan = job.publication.as_ref().unwrap();
            assert_eq!(plan.cover.is_some(), plan.platform != Platform::Facebook);
        }
    }
}

#[test]
fn stock_reply_and_owner_confirmation_survive_restart_as_one_queue_request() {
    let root = std::env::temp_dir().join(format!(
        "phonehub-post-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&root).unwrap();
    let source = root.join("fixture.mp4");
    std::fs::write(&source, b"sample").unwrap();
    let storage = || Storage {
        state: root.join("state.json"),
        media: root.join("download"),
    };
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let now = chrono::Local::now();
    let local = (now + chrono::Duration::days(2))
        .format("%Y-%m-%d %H:%M")
        .to_string();
    let expected_at = jobs::schedule_time(&local, 0).unwrap();
    let server = std::thread::spawn(move || {
        let until = Instant::now() + Duration::from_secs(20);
        let mut fetched = 0;
        let mut created = 0;
        let mut denied = Vec::new();
        let mut cleaned = false;
        while Instant::now() < until {
            let (mut socket, _) = match listener.accept() {
                Ok(pair) => pair,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10));
                    continue;
                }
                Err(error) => panic!("{error}"),
            };
            let (target, data) = request(&mut socket);
            let result = if target.ends_with("/getMe") {
                json!({"username":"FixtureBot"})
            } else if target.contains("/getUpdates") && !target.contains("offset=") {
                json!([
                    stock_command(100, 13, "/post", -50),
                    stock_command(101, 42, "/post@DifferentBot", -50),
                    stock_command(102, 42, "/post", -51),
                    stock_command(103, 42, "/post@FixtureBot", -50)
                ])
            } else if target.contains("/getUpdates") && target.contains("offset=104") {
                json!([
                    callback(104, 13, -50, 5, 901, "now"),
                    callback(105, 42, -50, 8, 901, "now"),
                    callback(106, 42, -50, 5, 902, "now"),
                    callback(107, 42, -50, 5, 901, "add-2"),
                    callback(108, 42, -50, 5, 901, "now"),
                    callback(109, 42, -50, 5, 901, "general"),
                    {"update_id":110,"message":{"message_id":963,"date":jobs::now(),"chat":{"id":-50},
                       "from":{"id":42},"message_thread_id":5,"text":format!("/time@FixtureBot {local}"),
                       "reply_to_message":{"message_id":901,"date":jobs::now(),"chat":{"id":-50},"message_thread_id":5}}},
                    callback(111, 42, -50, 5, 901, "now")
                ])
            } else if target.contains("/getUpdates") {
                std::thread::sleep(Duration::from_millis(35));
                json!([])
            } else if target.contains("/getFile?") {
                assert!(target.ends_with("file_id=selected-stock"));
                fetched += 1;
                json!({"file_path":source,"file_size":6})
            } else if target.ends_with("/sendMessage") {
                assert_eq!(data["chat_id"], -50);
                assert_eq!(data["message_thread_id"], 5);
                if let Some(keys) = data.pointer("/reply_markup/inline_keyboard") {
                    created += 1;
                    assert_eq!(keys[0][2]["callback_data"], "post:103:add-2");
                    assert!(data["text"].as_str().unwrap().contains("Заголовок 🎬"));
                    assert!(data["text"].as_str().unwrap().contains("Для Reels"));
                    json!({"message_id":901})
                } else {
                    assert_eq!(data["text"], "Добавляю в очередь");
                    json!({"message_id":903})
                }
            } else if target.ends_with("/answerCallbackQuery") {
                let key = data["callback_query_id"].as_str().unwrap();
                if matches!(key, "cb-104" | "cb-105" | "cb-106" | "cb-108" | "cb-111") {
                    assert!(!data["text"].as_str().unwrap().is_empty());
                    denied.push(key.to_owned());
                }
                json!(true)
            } else if target.ends_with("/editMessageText") {
                assert_eq!(data["message_id"], 901);
                let keys = data.pointer("/reply_markup/inline_keyboard").unwrap();
                if keys.as_array().unwrap().is_empty() {
                    assert_eq!(data["text"], "В очереди #1, #2, #3");
                    cleaned = true;
                }
                json!({"message_id":901})
            } else {
                panic!("Unexpected Bot API fixture request: {target}");
            };
            respond(&mut socket, result);
            if cleaned {
                break;
            }
        }
        (fetched, created, denied, cleaned)
    });
    let settings = Settings {
        chat: -50,
        owner: Some(42),
        commands: true,
        posting: true,
        video_topic: Some(5),
        stock_topic: Some(12),
        archive_topic: Some(8),
        archive_delete: true,
        phone: Some("registered-phone".into()),
        endpoint: base,
        media_root: root.display().to_string(),
        ..Settings::default()
    };
    assert!(settings.validate().is_ok());
    let start = || {
        let storage = storage();
        let settings = settings.clone();
        let quit = Arc::new(AtomicBool::new(false));
        let stop = quit.clone();
        let (events, rx) = mpsc::channel();
        let (writer, outgoing) = mpsc::sync_channel(4);
        let worker = std::thread::spawn(move || {
            poll_at(
                "123:Fixture_Only_Token_12345",
                &settings,
                &stop,
                &events,
                outgoing,
                storage,
            )
        });
        (quit, rx, writer, worker)
    };
    let receive_post = |events: &mpsc::Receiver<Event>| {
        let end = Instant::now() + Duration::from_secs(7);
        loop {
            let event = events
                .recv_timeout(end.saturating_duration_since(Instant::now()))
                .unwrap();
            if let Event::Post(draft) = event {
                break draft;
            }
        }
    };
    let (quit, events, _writer, worker) = start();
    let draft = receive_post(&events);
    assert_eq!(draft.at, Some(expected_at));
    assert_eq!(draft.phone, "registered-phone");
    assert_eq!(draft.item.source.as_ref().unwrap().message, 77);
    assert_eq!(draft.item.source.as_ref().unwrap().topic, 12);
    assert_eq!(draft.targets.len(), 3);
    assert_eq!(draft.audience, Some(false));
    quit.store(true, Ordering::Release);
    worker.join().unwrap().unwrap();

    let (quit, events, writer, worker) = start();
    let replay = receive_post(&events);
    assert_eq!(replay.key, draft.key);
    assert_eq!(replay.at, draft.at);
    let jobs = bot_post::jobs_for(
        &replay,
        &settings,
        &BTreeMap::new(),
        jobs::now(),
        "Fixture",
        &[],
    )
    .unwrap();
    assert_eq!(jobs.len(), 3);
    assert!(jobs.iter().all(|job| {
        let plan = job.publication.as_ref().unwrap();
        let tag = plan.telegram.as_ref().unwrap();
        job.phone == draft.phone
            && job.at == expected_at
            && tag.remove_source
            && tag.source.message == 77
            && plan.telegram_request.as_ref() == Some(&draft.key)
    }));
    assert_eq!(
        jobs.iter()
            .find(|job| job.publication.as_ref().unwrap().platform == Platform::Reels)
            .unwrap()
            .caption,
        "Для Reels"
    );
    assert!(jobs
        .iter()
        .find(|job| job.publication.as_ref().unwrap().platform == Platform::Shorts)
        .unwrap()
        .scenario
        .as_ref()
        .unwrap()
        .steps
        .iter()
        .any(|step| matches!(
            step,
            Step::SetAudience {
                choice: Some(false),
                ..
            }
        )));
    assert!(bot_post::jobs_for(
        &replay,
        &settings,
        &BTreeMap::new(),
        jobs::now(),
        "Fixture",
        &jobs
    )
    .is_err());
    let partial = bot_post::jobs_for(
        &replay,
        &settings,
        &BTreeMap::new(),
        jobs::now(),
        "Fixture",
        &jobs[..1],
    )
    .unwrap();
    assert_eq!(partial.len(), 2);
    assert!(partial
        .iter()
        .all(|job| job.publication.as_ref().unwrap().telegram.is_none()));
    writer
        .send(Outbound::PostResult(
            replay.key,
            Ok("В очереди #1, #2, #3".into()),
        ))
        .unwrap();
    let (fetched, created, denied, cleaned) = server.join().unwrap();
    quit.store(true, Ordering::Release);
    worker.join().unwrap().unwrap();
    assert_eq!(fetched, 1);
    assert_eq!(created, 1);
    assert_eq!(denied, ["cb-104", "cb-105", "cb-106", "cb-108", "cb-111"]);
    assert!(cleaned);
    let persisted: State =
        serde_json::from_slice(&std::fs::read(storage().state).unwrap()).unwrap();
    assert_eq!(persisted.offset, Some(112));
    assert!(persisted.posts.is_empty());
    assert_eq!(persisted.items.len(), 1);
    std::fs::remove_file(persisted.items[0].path.as_ref().unwrap()).unwrap();
    std::fs::remove_file(storage().state).unwrap();
    std::fs::remove_file(root.join("fixture.mp4")).unwrap();
    std::fs::remove_dir(storage().media).unwrap();
    std::fs::remove_dir(root).unwrap();
}

#[test]
fn two_bots_use_separate_phone_queues_and_incoming_link_topics() {
    use crate::{bot_fleet, Hub};

    let root = std::env::temp_dir().join(format!(
        "phonehub-fleet-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&root).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let until = Instant::now() + Duration::from_secs(10);
        let mut delivered = BTreeMap::<i64, (String, String)>::new();
        while Instant::now() < until {
            let (mut socket, _) = match listener.accept() {
                Ok(pair) => pair,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10));
                    continue;
                }
                Err(error) => panic!("{error}"),
            };
            let (target, data) = request(&mut socket);
            let first = target.starts_with("/bot301:");
            assert!(first || target.starts_with("/bot302:"));
            let (username, command_topic, links_topic, slug) = if first {
                ("FixtureOne", 8, 11, "one")
            } else {
                ("FixtureTwo", 9, 12, "two")
            };
            let result = if target.ends_with("/getMe") {
                json!({"username": username})
            } else if target.contains("/getUpdates") && !target.contains("offset=") {
                let date = jobs::now();
                json!([
                    {"update_id":100,"message":{"message_id":51,"date":date,"chat":{"id":-50},"from":{"id":42},
                        "message_thread_id":links_topic,"text":format!("https://example.test/{slug}")}},
                    {"update_id":101,"message":{"message_id":52,"date":date,"chat":{"id":-50},"from":{"id":42},
                        "message_thread_id":command_topic,"text":format!("/queue@{username}")}},
                    {"update_id":102,"message":{"message_id":53,"date":date,"chat":{"id":-50},"from":{"id":42},
                        "message_thread_id":command_topic,"text":format!("/links 10")}},
                    {"update_id":103,"message":{"message_id":54,"date":date,"chat":{"id":-50},"from":{"id":666},
                        "message_thread_id":command_topic,"text":"/queue"}}
                ])
            } else if target.contains("/getUpdates") {
                assert!(target.contains("offset=104"));
                std::thread::sleep(Duration::from_millis(30));
                json!([])
            } else if target.ends_with("/sendMessage") {
                assert_eq!(data["chat_id"], -50);
                assert_eq!(data["message_thread_id"], command_topic);
                let text = data["text"].as_str().unwrap();
                let result = delivered.entry(command_topic).or_default();
                if text.starts_with('#') {
                    assert!(result.0.is_empty());
                    result.0 = text.to_owned();
                } else {
                    assert!(result.1.is_empty());
                    result.1 = text.to_owned();
                }
                json!({"message_id":501})
            } else {
                panic!("Unexpected Bot API method on fixture");
            };
            respond(&mut socket, result);
            if delivered.len() == 2
                && delivered
                    .values()
                    .all(|(queue, links)| !queue.is_empty() && !links.is_empty())
            {
                break;
            }
        }
        delivered
    });

    let mut hub = Hub {
        jobs: ["phone-one", "phone-two"]
            .into_iter()
            .map(|phone| {
                serde_json::from_value(
                    json!({"phone":phone,"model":"Fixture","path":"","at":1,"status":"Waiting"}),
                )
                .unwrap()
            })
            .collect(),
        inbox_selected: Some("302".into()),
        ..Hub::default()
    };
    let mut workers = Vec::new();
    for (id, phone, commands_topic, links_topic) in
        [("301", "phone-one", 8, 11), ("302", "phone-two", 9, 12)]
    {
        let settings = Settings {
            chat: -50,
            owner: Some(42),
            commands: true,
            phone: Some(phone.to_owned()),
            commands_topic: Some(commands_topic),
            links_topic: Some(links_topic),
            endpoint: base.clone(),
            ..Default::default()
        };
        let quit = Arc::new(AtomicBool::new(false));
        let stop = quit.clone();
        let storage = Storage {
            state: root.join(format!("{id}.json")),
            media: root.join(id),
        };
        let (events_tx, events) = mpsc::channel();
        let (writer, outbound) = mpsc::sync_channel(8);
        hub.inboxes.insert(
            id.into(),
            bot_fleet::Session {
                settings: settings.clone(),
                connection: Some(bot_fleet::Connection {
                    events,
                    quit: quit.clone(),
                    writer,
                }),
                ..Default::default()
            },
        );
        let token = format!("{id}:Example_Only_No_Real_Secret");
        workers.push((
            quit,
            std::thread::spawn(move || {
                poll_at(&token, &settings, &stop, &events_tx, outbound, storage)
            }),
        ));
    }
    let limit = Instant::now() + Duration::from_secs(9);
    while !server.is_finished() && Instant::now() < limit {
        hub.tick_inboxes();
        hub.inbox_selected = if hub.inbox_selected.as_deref() == Some("301") {
            Some("302".into())
        } else {
            Some("301".into())
        };
        std::thread::sleep(Duration::from_millis(20));
    }
    for (quit, worker) in workers {
        quit.store(true, Ordering::Release);
        worker.join().unwrap().unwrap();
    }
    let delivered = server.join().unwrap();
    assert_eq!(delivered.len(), 2);
    assert!(delivered[&8].0.starts_with("#1") && !delivered[&8].0.contains("#2"));
    assert!(delivered[&9].0.starts_with("#2") && !delivered[&9].0.contains("#1"));
    assert!(
        delivered[&8].1.contains("example.test/one")
            && !delivered[&8].1.contains("example.test/two")
    );
    assert!(
        delivered[&9].1.contains("example.test/two")
            && !delivered[&9].1.contains("example.test/one")
    );
    for id in ["301", "302"] {
        let state: State =
            serde_json::from_slice(&std::fs::read(root.join(format!("{id}.json"))).unwrap())
                .unwrap();
        assert_eq!(state.offset, Some(104));
        assert_eq!(state.items.len(), 1);
        std::fs::remove_file(root.join(format!("{id}.json"))).unwrap();
        std::fs::remove_dir(root.join(id)).unwrap();
    }
    std::fs::remove_dir(root).unwrap();
}
