#![allow(dead_code)]
#[path = "../analytics.rs"]
mod analytics;
#[path = "../api.rs"]
mod api;
#[path = "../content.rs"]
mod content;
#[path = "../cover.rs"]
mod cover;
#[path = "../escape.rs"]
mod escape;
#[path = "../feed.rs"]
mod feed;
#[path = "../jobs.rs"]
mod jobs;
#[path = "../legacy.rs"]
mod legacy;
#[path = "../media.rs"]
mod media;
#[path = "../network.rs"]
mod network;
#[path = "../personality.rs"]
mod personality;
#[path = "../posting.rs"]
mod posting;
#[path = "../prefs.rs"]
mod prefs;
#[path = "../receipts.rs"]
mod receipts;
#[path = "../scenario.rs"]
mod scenario;
mod usb {
    include!("../usb.rs");
    mod monitor {
        include!("diagnostics/usb_monitor.rs");
    }
    mod pilot {
        include!("diagnostics/network_pilot.rs");
    }
    mod deepseek {
        include!("diagnostics/deepseek_pilot.rs");
    }
    pub fn test() -> Result<()> {
        if std::env::args().nth(1).as_deref() == Some("network-pilot") {
            let address = std::env::args()
                .nth(2)
                .ok_or("Pass a local IPv4 address and port")?;
            return pilot::run(address.parse()?);
        }
        if std::env::args().nth(1).as_deref() == Some("stability-monitor") {
            let path = std::env::args()
                .nth(2)
                .ok_or("Pass a new JSONL report path")?;
            let minutes = std::env::args()
                .nth(3)
                .ok_or("Pass monitor duration in minutes")?
                .parse()?;
            return monitor::run(std::path::Path::new(&path), minutes);
        }
        let mut phones = scan()?;
        println!("Found {}", phones.len());
        if phones.len() != 1 {
            return Err("Expected one phone".into());
        }
        let phone = phones.remove(0);
        println!("{} AOA={}", phone.key, phone.aoa);
        let mode = std::env::args().nth(1).unwrap_or_default();
        if !phone.aoa {
            if mode == "switch" {
                return phone.switch();
            }
            let h = phone.device.as_ref().ok_or("USB unavailable")?.open()?;
            let mut ver = [0; 2];
            h.read_control(0xc0, 51, 0, 0, &mut ver, TIME)?;
            println!("AOA protocol {}", u16::from_le_bytes(ver));
            if !matches!(mode.as_str(), "" | "protocol") {
                return Err("Телефон ещё в обычном режиме USB. Агент по AOA не проверен.".into());
            }
        } else {
            let (link, observed_model) = phone.open_usb_with(|link| {
                let model = if matches!(mode.as_str(), "" | "protocol" | "wake-accessory" | "usb-recover") {
                    None
                } else {
                    Some(link.ping()?)
                };
                Ok((link, model))
            })?;
            println!("Interface claimed");
            if let Transport::Usb {
                h: Wire::WinUsb(_), ..
            } = &link.medium
            {
                println!("Канал аксессуара открыт напрямую через WinUSB");
            }
            if mode == "deepseek-pilot" {
                return deepseek::run(&link);
            }
            if mode == "usb-recover" {
                let Transport::Usb { h, input, output } = &link.medium else {
                    return Err("Не открыт интерфейс USB AOA".into());
                };
                h.clear_halt(*input)?;
                h.clear_halt(*output)?;
                println!("Каналы чтения и записи USB AOA сброшены");
                link.send_timeout(b'C', b"ping", PROBE_TIMEOUT)?;
                println!("Проверочный запрос отправлен по USB AOA");
                let hello = link.receive_timeout("ping", &mut std::io::sink(), PROBE_TIMEOUT)?;
                let model = hello
                    .strip_prefix("PhoneHub/1 ")
                    .ok_or("Неожиданный ответ по USB AOA")?;
                println!("Агент ответил: {model}");
                return Ok(());
            }
            if mode == "wake-accessory" {
                link.send_hid_wake()?;
                println!("AOA wake key sent");
                return Ok(());
            }
            if mode == "editor-fixture" {
                link.ping()?;
                if !link.capabilities().editor {
                    return Err("APK 0.9 is not active".into());
                }
                link.open_app("io.phonehub.usb")?;
                let button = serde_json::json!({"package":"io.phonehub.usb","text":"Проверить ввод"});
                if link.command(&format!("exists {button}"))? != "yes" {
                    link.command("fixture")?;
                }
                let text = format!("Тест редактора PhoneHub {}", std::process::id());
                let route: crate::scenario::Scenario = serde_json::from_value(serde_json::json!({
                    "name":"PhoneHub editor fixture",
                    "steps":[
                        {"op":"wait_for","selector":button},
                        {"op":"fill_field","field":"caption","selectors":[{"package":"io.phonehub.usb","class_contains":"EditText"}]},
                        {"op":"find_any","action":"click","selectors":[button]},
                        {"op":"wait_for","selector":{"package":"io.phonehub.usb","text":format!("Результат: {text}")}}
                    ]
                }))?;
                route.run_mode(
                    &text,
                    None,
                    false,
                    || false,
                    |i, n, op| println!("{i}/{n} {op}"),
                    |cmd| link.command(cmd),
                )?;
                println!("Local editor fixture confirmed Android text");
            }
            if mode == "route-check" {
                let target = std::env::args()
                    .nth(2)
                    .ok_or("Pass a platform, for example shorts")?;
                let platform: crate::posting::Platform =
                    serde_json::from_value(serde_json::Value::String(target))?;
                let routes = std::env::args().nth(3).map_or_else(Default::default, |reference| {
                    std::collections::BTreeMap::from([(platform, reference)])
                });
                let route = crate::posting::load_check_route(&routes, platform)?;
                link.ping()?;
                let request = crate::jobs::Run {
                    id: 0,
                    generation: 0,
                    feed_history: Default::default(),
                    job: crate::jobs::Job {
                        phone: link.identity().ok_or("APK did not return an identity")?,
                        model: String::new(),
                        path: String::new(),
                        at: crate::jobs::now(),
                        status: crate::jobs::Status::Running,
                        scenario: Some(route),
                        caption: "Проверка маршрута PhoneHub".into(),
                        repeat_minutes: 0,
                        rule_id: None,
                        feed: None,
                        feed_report: None,
                        publication: Some(crate::posting::check_plan(platform)),
                        result: None,
                        analytics: None,
                        snapshot: None,
                    },
                };
                let (events, logs) = std::sync::mpsc::channel();
                let result = link.run_job(&request, &events, &Default::default(), || false);
                for event in logs.try_iter() {
                    if let Event::Progress(progress) = event {
                        println!("{progress}");
                    }
                }
                println!("{}", result?);
                return Ok(());
            }
            if mode == "fixture" {
                link.ping()?;
                if !link.capabilities().scenarios {
                    return Err("APK 0.3 required".into());
                }
                let state: serde_json::Value = serde_json::from_str(&link.command("state")?)?;
                if state["locked"] == true {
                    return Err("Test phone locked".into());
                }
                link.command("wake")?;
                link.command("fixture")?;
                let script: crate::scenario::Scenario = serde_json::from_value(
                    serde_json::json!({
                        "name":"PhoneHub fixture",
                        "steps":[
                            {"op":"wait_for","selector":{"package":"io.phonehub.usb","text":"Проверить ввод"}},
                            {"op":"caption"},
                            {"op":"click","selector":{"package":"io.phonehub.usb","text":"Проверить ввод"}},
                            {"op":"wait_for","selector":{"package":"io.phonehub.usb","text":"Результат: Тест PhoneHub"}}
                        ]
                    }),
                )?;
                script.run(
                    "Тест PhoneHub",
                    None,
                    || false,
                    |i, n, op| println!("{i}/{n} {op}"),
                    |cmd| link.command(cmd),
                )?;
                let mut tree = Vec::new();
                link.request("tree", &mut tree)?;
                assert!(String::from_utf8(tree)?.contains("Результат: Тест PhoneHub"));
                println!("Accessibility fixture verified");
            }
            if mode == "wake-display" {
                link.ping()?;
                println!("{}", link.wake_display()?);
            }
            if mode == "unlock-swipe" {
                link.ping()?;
                println!("{}", link.unlock_by_swipe()?);
            }
            if mode == "command" {
                link.ping()?;
                let command = std::env::args().nth(2).ok_or("Pass a USB command")?;
                println!("{}", link.read_tree_command(&command)?);
            }
            if mode == "verify-upload" {
                use std::path::Path;
                let file = std::env::args().nth(2).ok_or("Pass local test file")?;
                let (fingerprint, size) = crate::posting::fingerprint(Path::new(&file), || false)?;
                let valid = crate::posting::Plan {
                    platform: crate::posting::Platform::TikTok,
                    mode: crate::posting::Mode::Draft,
                    fingerprint,
                    size,
                    manual_start: false,
                    telegram: None,
                    telegram_request: None,
                    cover: None,
                };
                let invalid = crate::posting::Plan {
                    fingerprint: "0".repeat(64),
                    ..valid.clone()
                };
                assert!(link
                    .upload_checked(&file, Some(&invalid), || false)
                    .unwrap_err()
                    .to_string()
                    .contains("изменилось"));
                let name = link.upload_checked(&file, Some(&valid), || false)?;
                let mut bytes = Vec::new();
                link.request(&format!("get {name}"), &mut bytes)?;
                assert_eq!(std::fs::read(&file)?, bytes);
                println!(
                    "Checked upload rejected altered digest and verified {} bytes",
                    bytes.len()
                );
            }
            if mode == "verify" {
                let file = std::env::args().nth(2).ok_or("Pass the local test file")?;
                let name = std::path::Path::new(&file)
                    .file_name()
                    .ok_or("Missing name")?
                    .to_string_lossy();
                let mut bytes = Vec::new();
                link.request(&format!("get {name}"), &mut bytes)?;
                assert_eq!(std::fs::read(&file)?, bytes);
                println!("Verified {name}: {} bytes", bytes.len());
            }
            if mode == "view" {
                link.ping()?;
                let mut jpeg = Vec::new();
                link.request("shot", &mut jpeg)?;
                image::load_from_memory(&jpeg)?
                    .thumbnail(270, 600)
                    .save("target/test-preview.jpg")?;
            }
            if mode == "gestures" {
                link.ping()?;
                for cmd in ["tap 5000 8050", "swipe 5000 8500 5000 7000"] {
                    let start = std::time::Instant::now();
                    println!("{} {} {:?}", cmd, link.command(cmd)?, start.elapsed());
                }
            }
            if mode == "stability" {
                let mut stats = Vec::new();
                for _ in 0..300 {
                    let start = std::time::Instant::now();
                    link.ping()?;
                    stats.push(start.elapsed());
                    std::thread::sleep(Duration::from_millis(100));
                }
                stats.sort();
                println!(
                    "300 replies. Median {:?}, p95 {:?}, max {:?}",
                    stats[150], stats[284], stats[299]
                );
            }
            if mode == "send" {
                link.ping()?;
                let file = std::env::args().nth(2).ok_or("Pass a filename")?;
                let (tx, _) = std::sync::mpsc::channel();
                println!("{}", link.execute(&format!("put {file}"), &tx)?);
            }
            if mode == "identity" {
                println!(
                    "Identity: {}",
                    link.identity().ok_or("APK 0.2 is not active")?
                );
            }
            if mode == "smoke" {
                let start = std::time::Instant::now();
                for _ in 0..20 {
                    link.ping()?;
                }
                println!("20 pings {:?}", start.elapsed());
                let start = std::time::Instant::now();
                let mut jpeg = Vec::new();
                link.request("shot", &mut jpeg)?;
                let elapsed = start.elapsed();
                let img = image::load_from_memory(&jpeg)?;
                println!(
                    "JPEG {}x{} {} bytes {:?}",
                    img.width(),
                    img.height(),
                    jpeg.len(),
                    elapsed
                );
                let name = format!("PhoneHubTest-{}.txt", std::process::id());
                let payload = "PhoneHub USB test.\n".repeat(2000);
                link.command(&format!("put {name}"))?;
                for chunk in payload.as_bytes().chunks(16000) {
                    link.send(b'D', chunk)?;
                    link.receive("chunk", &mut std::io::sink())?;
                }
                link.command("end")?;
                let mut received = Vec::new();
                link.request(&format!("get {name}"), &mut received)?;
                if received != payload.as_bytes() {
                    return Err("File mismatch".into());
                }
                println!("File verified: {name}");
            }
            if mode == "ping" {
                println!("{}", observed_model.ok_or("Агент не ответил на ping")?);
            }
        }
        Ok(())
    }
}
#[path = "../winusb.rs"]
mod winusb;
fn main() -> usb::Result<()> {
    if std::env::args().nth(1).as_deref() == Some("deepseek-check") {
        let token = api::configured_key(api::DEEPSEEK_URL);
        let result = api::check(
            api::DEEPSEEK_URL,
            api::DEEPSEEK_VISION_MODEL,
            &token,
            "Проверка зрения PhoneHub",
        )?;
        println!("{result}");
        return Ok(());
    }
    if std::env::args().nth(1).as_deref() == Some("import-check") {
        let path = std::env::args().nth(2).ok_or("Pass recipes.json")?;
        let book = legacy::LegacyBook::load(std::path::Path::new(&path))?;
        for key in book.keys() {
            let imported = book.convert(&key)?;
            let ready = imported
                .scenario
                .steps
                .iter()
                .filter(|step| !matches!(step, scenario::Step::Review { .. }))
                .count();
            println!("{key}: {ready} converted; {} review", imported.review.len());
        }
        return Ok(());
    }
    usb::test()
}
