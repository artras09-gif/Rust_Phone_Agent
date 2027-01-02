use super::{Link, Result};
use crate::{api, escape, posting, prefs, scenario};
use serde_json::{json, Value};
use std::{cell::Cell, time::Duration};

const FIXTURE: &str = "io.phonehub.usb";
const TEST_PLATFORM: &str = "com.google.android.youtube";
const BUTTON: &str = "Проверить ввод";

pub fn run(link: &Link) -> Result<()> {
    let sandbox = std::env::var_os("PHONEHUB_TEST_SANDBOX").ok_or("Укажите профиль теста")?;
    if std::env::var_os("LOCALAPPDATA").as_ref() != Some(&sandbox) {
        return Err("Пилоту нужен отдельный профиль PhoneHub".into());
    }
    prefs::open_profile()?;
    if prefs::data_path("preferences.json")?.exists() {
        return Err("Для пилота нужен пустой профиль".into());
    }
    let token = api::configured_key(api::DEEPSEEK_URL);
    let model = api::VisionClient::new(api::DEEPSEEK_URL, api::DEEPSEEK_VISION_MODEL, &token)?;
    println!(
        "{}",
        api::check(
            api::DEEPSEEK_URL,
            api::DEEPSEEK_VISION_MODEL,
            &token,
            "Проверка зрения PhoneHub"
        )?
    );

    let recovery = prepare(link, "возврат")?;
    let outcome = escape::run(
        &recovery.goal(FIXTURE)?,
        &[],
        &mut |command| recovery.send(command, FIXTURE),
        &mut |request| model.suggest(escape::INSTRUCTIONS, request),
        &|| false,
        |progress| println!("{progress}"),
    )?;
    if !outcome.escaped || outcome.attempts.is_empty() {
        return Err(format!("Возврат на Redmi не подтверждён: {}", outcome.reason).into());
    }
    println!("DeepSeek выбрал действие, Redmi подтвердил результат");

    let repair = prepare(link, "исправление")?;
    run_repair(&repair, &model)?;

    let rejected = prepare(link, "безопасность")?;
    for (answer, expected) in [
        (Ok(r#"{"action":"tap","index":99}"#), "вне списка"),
        (Ok(r#"{"action":"done"}"#), "маршрут не виден"),
        (Err("тест недоступности API"), "Модель недоступна"),
    ] {
        let outcome = escape::run(
            &rejected.goal(FIXTURE)?,
            &[],
            &mut |command| {
                if command != "tree" {
                    return Err("При отказе модели телефон получил команду изменения".into());
                }
                rejected.send(command, FIXTURE)
            },
            &mut |_| answer.map(str::to_owned).map_err(str::to_owned),
            &|| false,
            |_| {},
        )?;
        if outcome.escaped || !outcome.attempts.is_empty() || !outcome.reason.contains(expected) {
            return Err(format!("Не подтверждён отказ по сценарию «{expected}»").into());
        }
    }
    println!("На Redmi проверены отказ от неизвестной кнопки, ложного done и ошибки API");
    Ok(())
}

struct Fixture<'a> {
    link: &'a Link,
    result: String,
}

fn prepare<'a>(link: &'a Link, case: &str) -> Result<Fixture<'a>> {
    link.open_app(FIXTURE)?;
    let button = json!({"package":FIXTURE,"text":BUTTON,"clickable":true});
    if link.command(&format!("exists {button}"))? != "yes" {
        link.command("fixture")?;
        for _ in 0..15 {
            std::thread::sleep(Duration::from_millis(100));
            if link.command(&format!("exists {button}"))? == "yes" {
                break;
            }
        }
    }
    if link.command(&format!("exists {button}"))? != "yes" {
        return Err("Тестовое окно PhoneHub не открыто".into());
    }
    let text = format!("Тест PhoneHub {} {case}", std::process::id());
    let payload = json!({"selector":{"package":FIXTURE,"class_contains":"EditText"},"value":text});
    link.command(&format!("fill_field {payload}"))?;
    Ok(Fixture {
        link,
        result: format!("Результат: {text}"),
    })
}

impl Fixture<'_> {
    fn goal(&self, package: &str) -> Result<escape::Goal> {
        Ok(escape::Goal {
            package: package.into(),
            selectors: vec![serde_json::from_value(
                json!({"package":package,"text":self.result}),
            )?],
        })
    }

    fn send(&self, command: &str, package: &str) -> Result<String> {
        let screen = self.link.display_state()?;
        if !screen.screen || screen.locked || screen.package != FIXTURE {
            return Err("Тестовое окно PhoneHub сменилось".into());
        }
        if command == "tree" {
            let raw = self.link.read_tree_command("tree")?;
            let nodes: Vec<escape::Node> = serde_json::from_str(&raw)?;
            let allowed = nodes
                .iter()
                .filter_map(|node| {
                    if node.package != FIXTURE {
                        return None;
                    }
                    if node.clickable && node.text.to_lowercase() == BUTTON.to_lowercase() {
                        Some(json!({"package":package,"text":node.text,"clickable":true}))
                    } else if node.text == self.result {
                        Some(json!({"package":package,"text":self.result}))
                    } else {
                        None
                    }
                })
                .collect::<Vec<_>>();
            return Ok(serde_json::to_string(&allowed)?);
        }
        for operation in ["exists", "click"] {
            if let Some(raw) = command.strip_prefix(&format!("{operation} ")) {
                let selector: Value = serde_json::from_str(raw)?;
                let text = selector["text"]
                    .as_str()
                    .ok_or("Неизвестный тестовый элемент")?;
                if selector["package"] != package {
                    return Err("Элемент принадлежит другому приложению".into());
                }
                if (text == self.result && operation == "exists")
                    || text.to_lowercase() == BUTTON.to_lowercase()
                {
                    let exact = json!({"package":FIXTURE,"text":text});
                    return self.link.command(&format!("{operation} {exact}"));
                }
                if operation == "exists" && text == "Старая кнопка проверки" {
                    return Ok("no".into());
                }
            }
        }
        Err("Не разрешено действовать за пределами тестового окна".into())
    }
}

fn run_repair(fixture: &Fixture<'_>, model: &api::VisionClient) -> Result<()> {
    let route: scenario::Scenario = serde_json::from_value(
        json!({"name":"Стенд навигации PhoneHub","steps":[
            {"op":"find_any","action":"click","timeout_ms":100,"selectors":[{"package":TEST_PLATFORM,"text":"Старая кнопка проверки"}]},
            {"op":"wait_for","selector":{"package":TEST_PLATFORM,"text":fixture.result},"timeout_ms":3000},
            {"op":"share","package":TEST_PLATFORM}
        ]}),
    )?;
    let goal = fixture.goal(TEST_PLATFORM)?;
    let saved = Cell::new(false);
    let boundary = Cell::new(false);
    let platform = posting::Platform::Shorts;
    let mut preferences = prefs::Preferences::default();
    posting::save_route_revision(&route, platform, &mut preferences)?;
    let original = preferences.routes[&platform].clone();
    let result = route.run_with_recovery(
        "",
        Some("synthetic-test.mp4"),
        false,
        || false,
        |_, _, operation| println!("Исправление · {operation}"),
        |command| {
            if command.starts_with("share_to ") && saved.get() {
                // This boundary is observed by the pilot. No file or command goes to a social app.
                boundary.set(true);
                return Ok("OK".into());
            }
            fixture.send(command, TEST_PLATFORM)
        },
        |_| Err("Обложек в тесте нет".into()),
        &mut |failure| {
            let nodes = serde_json::from_str::<Vec<escape::Node>>(&fixture.send("tree", TEST_PLATFORM)?)?;
            let entries = escape::menu(&nodes, &goal, failure.blocked);
            let repair = escape::repair(
                &serde_json::to_string(failure.route)?,
                failure.step,
                "Старая кнопка исчезла. Замени текущий шаг на нажатие видимой кнопки проверки, чтобы появилось значение результата.",
                &goal,
                &entries,
                None,
                &mut |instructions, request, image: Option<&[u8]>| match image {
                    Some(jpeg) => model.suggest_with_image(instructions, request, jpeg),
                    None => model.suggest(instructions, request),
                },
            )?;
            Ok(scenario::Recovery::Repaired(repair))
        },
        &mut |_| {},
        &mut |fixed| {
            let nodes = serde_json::from_str::<Vec<escape::Node>>(&fixture.send("tree", TEST_PLATFORM)?)?;
            if !escape::visible(&nodes, &goal) {
                return Err("Redmi не подтвердил результат исправления".into());
            }
            if boundary.get() {
                return Err("Действие с побочным эффектом началось до сохранения ревизии".into());
            }
            let revision = posting::save_route_revision(fixed, platform, &mut preferences)?;
            saved.set(true);
            Ok(revision)
        },
    )?;
    if !saved.get() || !boundary.get() || result.0 != 3 {
        return Err("Исправление и граница пробного прогона не подтверждены".into());
    }
    let mut preferences: prefs::Preferences = prefs::read("preferences.json")?;
    let version = preferences
        .routes
        .get(&platform)
        .ok_or("Ревизия не записана")?;
    if version == &original
        || serde_json::to_value(scenario::load_ref(version)?)? == serde_json::to_value(&route)?
    {
        return Err("В профиле остался исходный маршрут".into());
    }
    posting::rollback_route(platform, &mut preferences)?;
    let restored: prefs::Preferences = prefs::read("preferences.json")?;
    if restored.routes.get(&platform) != Some(&original) {
        return Err("Откат маршрута не подтверждён".into());
    }
    println!("DeepSeek исправил маршрут, Redmi подтвердил шаг, ревизия сохранена и откатилась");
    Ok(())
}
