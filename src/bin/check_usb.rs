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
    /// Живой прогон задания с моделью: события печатаются по мере поступления.
    fn run_live(
        link: &Link,
        request: &crate::jobs::Run,
        vision: &crate::api::VisionSlot,
    ) -> Result<String> {
        let (events, logs) = std::sync::mpsc::channel();
        let printer = std::thread::spawn(move || {
            for event in logs {
                match event {
                    Event::Progress(line) => println!("{line}"),
                    Event::FeedReport(_, report) => println!(
                        "Отчёт ленты: {}",
                        serde_json::to_string(&report).unwrap_or_default()
                    ),
                    Event::Analytics(_, snapshot) => println!(
                        "Снимок статистики: {}",
                        serde_json::to_string(&snapshot).unwrap_or_default()
                    ),
                    Event::Diagnostic(kind, data) => println!("Диагностика {kind}: {data}"),
                    _ => {}
                }
            }
        });
        let result = link.run_job(request, &events, vision, || false);
        drop(events);
        let _ = printer.join();
        result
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
                let platform = crate::posting_platform(&target)?;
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
                let vision = crate::model_slot();
                let result = run_live(&link, &request, &vision);
                println!("{}", result?);
                return Ok(());
            }
            if mode == "feed" {
                let target = std::env::args()
                    .nth(2)
                    .ok_or("Pass a platform: tiktok, shorts or reels")?;
                let minutes: u32 = std::env::args()
                    .nth(3)
                    .ok_or("Pass minutes, 1..240")?
                    .parse()?;
                let human = std::env::args().nth(4).is_some_and(|value| value == "human");
                let platform = crate::feed_platform(&target)?;
                link.ping()?;
                let vision = crate::model_slot();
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
                        scenario: None,
                        caption: String::new(),
                        repeat_minutes: 0,
                        rule_id: None,
                        feed: Some(crate::feed::Config {
                            platform,
                            minutes,
                            preferences: crate::feed::Interests {
                                behavior: crate::feed::Behavior {
                                    human,
                                    ..Default::default()
                                },
                                ..Default::default()
                            },
                            lock_after: false,
                            open_app: true,
                            recover: true,
                            vision: true,
                            background: false,
                        }),
                        feed_report: None,
                        publication: None,
                        result: None,
                        analytics: None,
                        snapshot: None,
                    },
                };
                let result = run_live(&link, &request, &vision);
                println!("{}", result?);
                return Ok(());
            }
            if mode == "stats" {
                let target = std::env::args()
                    .nth(2)
                    .ok_or("Pass a platform, for example shorts")?;
                let platform = crate::posting_platform(&target)?;
                let period = std::env::args()
                    .nth(3)
                    .filter(|value| !value.trim().is_empty());
                let account = std::env::args().nth(4).unwrap_or_default();
                link.ping()?;
                let vision = crate::model_slot();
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
                        scenario: None,
                        caption: String::new(),
                        repeat_minutes: 0,
                        rule_id: None,
                        feed: None,
                        feed_report: None,
                        publication: None,
                        result: None,
                        analytics: Some(crate::analytics::Config {
                            platform,
                            open_dashboard: true,
                            expected_account: account,
                            expected_post: None,
                            period,
                        }),
                        snapshot: None,
                    },
                };
                let result = run_live(&link, &request, &vision);
                println!("{}", result?);
                return Ok(());
            }
            if mode == "publish" {
                let target = std::env::args()
                    .nth(2)
                    .ok_or("Pass a platform, for example shorts")?;
                let platform = crate::posting_platform(&target)?;
                let file = std::env::args().nth(3).ok_or("Pass a local video file")?;
                let caption = std::env::args()
                    .nth(4)
                    .unwrap_or_else(|| "Тестовая публикация PhoneHub".into());
                let reference = std::env::args()
                    .nth(5)
                    .unwrap_or_else(|| platform.default_route().to_owned());
                let (fingerprint, size) =
                    crate::posting::fingerprint(std::path::Path::new(&file), || false)?;
                let mut route = crate::scenario::load_ref(&reference)?;
                for step in &mut route.steps {
                    if let crate::scenario::Step::SetAudience { choice, .. } = step {
                        *choice = Some(false);
                    }
                }
                let plan = crate::posting::Plan {
                    platform,
                    mode: crate::posting::Mode::Publish,
                    fingerprint,
                    size,
                    manual_start: false,
                    telegram: None,
                    telegram_request: None,
                    cover: None,
                };
                crate::posting::validate_route(&route, platform, crate::posting::Mode::Publish)?;
                link.ping()?;
                let vision = crate::model_slot();
                let request = crate::jobs::Run {
                    id: 0,
                    generation: 0,
                    feed_history: Default::default(),
                    job: crate::jobs::Job {
                        phone: link.identity().ok_or("APK did not return an identity")?,
                        model: String::new(),
                        path: file,
                        at: crate::jobs::now(),
                        status: crate::jobs::Status::Running,
                        scenario: Some(route),
                        caption,
                        repeat_minutes: 0,
                        rule_id: None,
                        feed: None,
                        feed_report: None,
                        publication: Some(plan),
                        result: None,
                        analytics: None,
                        snapshot: None,
                    },
                };
                let result = run_live(&link, &request, &vision);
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
            if mode == "expand" {
                link.ping()?;
                let package = std::env::args().nth(2).ok_or("Pass a package")?;
                let mut send = |cmd: &str| link.read_tree_command(cmd);
                let state = crate::escape::expand_window(&package, &mut send)?;
                println!(
                    "{}",
                    match state {
                        None => "Приложения нет на экране",
                        Some(true) => "Окно на весь экран",
                        Some(false) => "Развернуть не удалось",
                    }
                );
            }
            if mode == "forget" {
                link.ping()?;
                let package = std::env::args().nth(2).ok_or("Pass a package")?;
                let capabilities = link.capabilities();
                let removed = crate::escape::forget_app(
                    &package,
                    capabilities.close,
                    capabilities.tree_full,
                    &mut |cmd| link.read_tree_command(cmd),
                );
                println!("{removed}");
                return Ok(());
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
                let frame = image::load_from_memory(&jpeg)?;
                // view x y w h [путь]: вырезка в полном разрешении для мелких надписей.
                // view x y w h [путь]: вырезка в полном разрешении для мелких надписей.
                let given: Vec<String> = std::env::args().skip(2).take(4).collect();
                let crop: Option<[u32; 4]> = if given.is_empty() {
                    None
                } else {
                    let parsed: Vec<u32> = given
                        .iter()
                        .map(|value| value.parse())
                        .collect::<std::result::Result<Vec<u32>, _>>()
                        .map_err(|_| "Вырезка: нужны четыре числа x y w h")?;
                    let [x, y, width, height]: [u32; 4] = parsed
                        .try_into()
                        .map_err(|_| "Вырезка: нужны четыре числа x y w h")?;
                    if width == 0
                        || height == 0
                        || x >= frame.width()
                        || y >= frame.height()
                    {
                        return Err("Вырезка выходит за границы снимка".into());
                    }
                    Some([x, y, width, height])
                };
                match crop {
                    Some([x, y, width, height]) => {
                        let path = std::env::args()
                            .nth(6)
                            .unwrap_or_else(|| "target/test-crop.jpg".into());
                        let width = width.min(frame.width() - x);
                        let height = height.min(frame.height() - y);
                        frame.crop_imm(x, y, width, height).save(&path)?;
                        println!("Вырезка сохранена · {path}");
                    }
                    None => {
                        frame.thumbnail(270, 600).save("target/test-preview.jpg")?;
                    }
                }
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

/// Подключить модель из настроек приложения. Ключ берётся из переменной
/// окружения или из защищённого хранилища Windows и в вывод не попадает.
fn model_slot() -> api::VisionSlot {
    let slot = api::VisionSlot::default();
    if std::env::var_os("PHONEHUB_NO_MODEL").is_some() {
        println!("Модель: выключена переменной PHONEHUB_NO_MODEL");
        return slot;
    }
    match api::Settings::load() {
        Ok(settings) => match settings.frames_client() {
            Ok(client) => {
                println!("Модель: {}", client.label());
                if let Ok(mut guard) = slot.write() {
                    *guard = Some(std::sync::Arc::new(client));
                }
            }
            Err(error) => println!("Модель не подключена: {error}"),
        },
        Err(error) => println!("Настройки модели недоступны: {error}"),
    }
    slot
}

fn posting_platform(
    value: &str,
) -> Result<crate::posting::Platform, Box<dyn std::error::Error>> {
    use crate::posting::Platform;
    Ok(match value.trim().to_lowercase().as_str() {
        "tiktok" | "tik_tok" => Platform::TikTok,
        "reels" | "instagram" => Platform::Reels,
        "shorts" | "youtube" => Platform::Shorts,
        "facebook" => Platform::Facebook,
        "threads" => Platform::Threads,
        _ => return Err(format!("Неизвестная площадка: {value}").into()),
    })
}

fn feed_platform(value: &str) -> Result<crate::feed::Platform, Box<dyn std::error::Error>> {
    use crate::feed::Platform;
    Ok(match value.trim().to_lowercase().as_str() {
        "tiktok" | "tik_tok" => Platform::TikTok,
        "reels" | "instagram" => Platform::Reels,
        "shorts" | "youtube" => Platform::Shorts,
        _ => return Err(format!("Лента поддерживает tiktok, shorts и reels, а не {value}").into()),
    })
}

fn main() -> usb::Result<()> {
    if std::env::args().nth(1).as_deref() == Some("deepseek-status") {
        let settings = api::Settings::load()
            .map_err(|error| format!("Настройки модели недоступны: {error}"))?;
        println!("Адрес: {}", settings.address());
        println!("Модель: {}", settings.effective_model());
        println!(
            "Ключ: {}",
            if settings.has_key() {
                "сохранён в защищённом виде"
            } else {
                "только из переменной окружения"
            }
        );
        let key = settings.effective_key()?;
        let started = std::time::Instant::now();
        match api::check(
            &settings.address(),
            &settings.effective_model(),
            &key,
            "Проверка зрения PhoneHub",
        ) {
            Ok(message) => println!("{message} · {:?}", started.elapsed()),
            Err(error) => return Err(format!("Модель не ответила: {error}").into()),
        }
        return Ok(());
    }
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
