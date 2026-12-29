use crate::scenario::{package_valid, FindAction, Scenario, Selector, Step};
use serde_json::Value;
use std::{io::Read, path::Path};

pub struct Import {
    pub scenario: Scenario,
    pub review: Vec<String>,
    pub notes: Vec<String>,
}

pub struct LegacyBook(Value);

impl LegacyBook {
    pub fn load(path: &Path) -> Result<Self, Box<dyn std::error::Error>> {
        let file = std::fs::File::open(path)?;
        let mut bytes = Vec::new();
        file.take(2_000_001).read_to_end(&mut bytes)?;
        if bytes.len() > 2_000_000 {
            return Err("Файл рецептов слишком большой".into());
        }
        Self::parse(&bytes)
    }

    fn parse(bytes: &[u8]) -> Result<Self, Box<dyn std::error::Error>> {
        let raw: Value =
            serde_json::from_slice(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes))?;
        if !raw.is_object() {
            return Err("Ожидался объект с рецептами PhoneAgent".into());
        }
        Ok(Self(raw))
    }

    pub fn keys(&self) -> Vec<String> {
        self.0
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(key, value)| {
                if value.get("steps").is_some_and(Value::is_array) && value.get("package").is_some()
                {
                    Some(key.clone())
                } else {
                    None
                }
            })
            .collect()
    }

    pub fn convert(&self, key: &str) -> Result<Import, Box<dyn std::error::Error>> {
        let recipe = self.0.get(key).ok_or("Рецепт отсутствует")?;
        let package = recipe["package"]
            .as_str()
            .filter(|name| package_valid(name))
            .ok_or("Неверное имя пакета")?;
        let original = recipe["steps"].as_array().ok_or("Нет списка шагов")?;
        let mut result = Import {
            scenario: Scenario {
                name: format!("PhoneAgent / {}", recipe["title"].as_str().unwrap_or(key)),
                steps: Vec::new(),
            },
            review: Vec::new(),
            notes: Vec::new(),
        };
        for (index, step) in original.iter().enumerate() {
            let op = step["op"].as_str().unwrap_or("unknown");
            let label = step["desc"].as_str().unwrap_or(op);
            let name = format!("Шаг {} ({op}) • {label}", index + 1);
            let converted = translate(op, step, package, &mut result.notes);
            let converted = match converted {
                Ok(steps) => {
                    let probe = Scenario {
                        name: "Проверка шага".into(),
                        steps: steps.clone(),
                    };
                    if probe.validate().is_ok() {
                        Ok(steps)
                    } else {
                        Err("шаг не прошёл проверку PhoneHub")
                    }
                }
                Err(message) => Err(message),
            };
            match converted {
                Ok(steps) => {
                    for step in &steps {
                        if let Step::Review { reason } = step {
                            result.review.push(format!("{name}: {reason}"));
                        }
                    }
                    result.scenario.steps.extend(steps);
                }
                Err(message) => {
                    let reason = format!("{name}: {message}");
                    result.review.push(reason.clone());
                    let reason = reason
                        .chars()
                        .scan(0usize, |bytes, c| {
                            *bytes += c.len_utf8();
                            (*bytes <= 480).then_some(c)
                        })
                        .collect();
                    result.scenario.steps.push(Step::Review { reason });
                }
            }
        }
        result.scenario.validate()?;
        Ok(result)
    }
}

fn strings(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
}

fn selector_of(value: &Value, package: &str) -> Option<Selector> {
    let fields = value.as_object()?;
    const ALLOWED: &[&str] = &[
        "text",
        "rid",
        "desc",
        "desc_exact",
        "contains",
        "cls",
        "clickable",
    ];
    if fields.keys().any(|key| !ALLOWED.contains(&key.as_str())) {
        return None;
    }
    if fields.iter().any(|(key, val)| {
        if key == "clickable" {
            !val.is_boolean()
        } else {
            !val.is_string()
        }
    }) {
        return None;
    }
    let selector = Selector {
        package: package.into(),
        id: strings(value, "rid"),
        text: strings(value, "text"),
        contains: strings(value, "contains"),
        description: strings(value, "desc_exact"),
        description_contains: strings(value, "desc"),
        class_contains: strings(value, "cls"),
        clickable: value["clickable"].as_bool(),
    };
    let useful = selector.id.is_some()
        || selector.text.is_some()
        || selector.contains.is_some()
        || selector.description.is_some()
        || selector.description_contains.is_some()
        || selector.class_contains.is_some();
    useful.then_some(selector)
}

fn selectors(list: &Value, package: &str) -> Option<Vec<Selector>> {
    let source = list.as_array()?;
    if source.is_empty() || source.len() > 40 {
        return None;
    }
    source
        .iter()
        .map(|value| selector_of(value, package))
        .collect()
}

/// Селекторы, которые PhoneHub умеет выразить, и признак потерянных.
fn selectors_lossy(list: &Value, package: &str) -> (Vec<Selector>, bool) {
    let Some(source) = list.as_array() else {
        return (Vec::new(), true);
    };
    let mut kept = Vec::new();
    let mut dropped = false;
    for value in source {
        match selector_of(value, package) {
            Some(selector) => kept.push(selector),
            None => dropped = true,
        }
    }
    (kept, dropped)
}

/// Кнопки «Далее» в редакторе: PhoneHub разрешает только точные подписи.
fn next_selectors(list: &Value, package: &str) -> Option<Vec<Selector>> {
    let source = list.as_array()?;
    if source.is_empty() || source.len() > 40 {
        return None;
    }
    source
        .iter()
        .map(|value| {
            let fields = value.as_object()?;
            const ALLOWED: &[&str] = &["text", "rid", "desc", "desc_exact", "clickable"];
            if fields.keys().any(|key| !ALLOWED.contains(&key.as_str())) {
                return None;
            }
            if fields.iter().any(|(key, val)| {
                if key == "clickable" {
                    !val.is_boolean()
                } else {
                    !val.is_string()
                }
            }) {
                return None;
            }
            let selector = Selector {
                package: package.into(),
                id: strings(value, "rid"),
                text: strings(value, "text"),
                contains: None,
                description: strings(value, "desc_exact").or_else(|| strings(value, "desc")),
                description_contains: None,
                class_contains: None,
                clickable: value["clickable"].as_bool(),
            };
            (selector.id.is_some() || selector.text.is_some() || selector.description.is_some())
                .then_some(selector)
        })
        .collect()
}

fn translate(
    op: &str,
    value: &Value,
    package: &str,
    notes: &mut Vec<String>,
) -> Result<Vec<Step>, &'static str> {
    let timeout = (value["timeout"].as_f64().unwrap_or(8.0) * 1000.0).clamp(100., 60_000.) as u64;
    let step = match op{
        "tap"|"optional_tap"|"wait"=>{
            if value.get("watch").is_some()
                || (value.get("unless").is_some() && (op == "wait" || value.get("expect").is_some()))
            {
                return Err("надо перенести условие перед действием");
            }
            let chosen=selectors(&value["any"],package).ok_or("неподдерживаемые селекторы")?;
            let action=match op{
                "tap"=>FindAction::Click,
                "optional_tap"=>FindAction::ClickIfPresent,
                _=>FindAction::Wait,
            };
            if value.get("xy").is_some() || value.get("pause_xy").is_some(){
                notes.push("Координатный запасной путь пропущен. Нажатие выполняется только по найденному элементу.".into());
            }
            let skip_if = match value.get("unless") {
                Some(guard) => selectors(guard, package).ok_or("неподдерживаемое условие пропуска")?,
                None => Vec::new(),
            };
            let mut steps=vec![Step::FindAny{selectors:chosen,action,timeout_ms:timeout,skip_if,only_if:Vec::new()}];
            if let Some(expect)=value.get("expect"){
                let checks=selectors(expect,package).ok_or("неподдерживаемое подтверждение перехода")?;
                steps.push(Step::FindAny{selectors:checks,action:FindAction::Wait,timeout_ms:timeout,skip_if:Vec::new(),only_if:Vec::new()});
            }
            return Ok(steps);
        }
        "type"=>match value["value"].as_str() {
            Some("$caption")=>Step::CaptionIn{package:package.into()},
            Some(text) if !text.contains('$')=>Step::TextIn{package:package.into(),value:text.into()},
            _=>return Err("неизвестная подстановка текста"),
        },
        "sleep"=>Step::Wait{ms:(value["max"].as_f64().or_else(||value["min"].as_f64()).unwrap_or(1.0)*1000.0).clamp(0.,30_000.) as u64},
        "hide_keyboard"=>Step::HideKeyboard,
        "back"=>Step::Back,
        "home"=>{
            let (home,home_dropped)=selectors_lossy(&value["home"],package);
            let (tab,tab_dropped)=selectors_lossy(&value["tab"],package);
            if home.is_empty() && tab.is_empty() {
                return Err("в рецепте нет селекторов главной");
            }
            let wait=(value["open_timeout"].as_f64().unwrap_or(8.0)*1000.0).clamp(100.,30_000.) as u64;
            let mut steps=vec![
                Step::Open{package:package.into()},
                Step::WaitForApp{package:package.into(),timeout_ms:wait},
            ];
            if !tab.is_empty() {
                steps.push(Step::FindAny{
                    selectors:tab,
                    action:FindAction::ClickIfPresent,
                    timeout_ms:timeout.min(60_000),
                    skip_if:if home_dropped {Vec::new()} else {home.clone()},
                    only_if:Vec::new(),
                });
            }
            if !home.is_empty() {
                steps.push(Step::FindAny{
                    selectors:home,
                    action:FindAction::Wait,
                    timeout_ms:timeout.min(60_000),
                    skip_if:Vec::new(),
                    only_if:Vec::new(),
                });
            }
            if home_dropped || tab_dropped {
                notes.push("Признак выбранной вкладки из рецепта не переносится: главная проверяется по наличию элементов.".into());
            }
            if value.get("reveal").is_some()
                || value.get("home_uri").is_some()
                || value.get("home_xy").is_some()
                || value.get("pause_xy").is_some()
            {
                notes.push("Запасные выходы на главную (прокрутка, ссылка, точка) не переносятся.".into());
            }
            notes.push("Приложение открывается без принудительного закрытия.".into());
            return Ok(steps);
        }
        "publish"|"publish_more"=>return Err("нужен явный шаг publish с селектором подтверждения"),
        "cover" => {
            if !crate::cover::supported(package) {
                return Err("обложка требует отдельного маршрута для этой площадки");
            }
            let required = |key| selectors(&value[key], package).ok_or("неподдерживаемые селекторы обложки");
            let optional = |key| {
                if value.get(key).is_none() || value[key].as_array().is_some_and(Vec::is_empty) {
                    Ok(Vec::new())
                } else {
                    required(key)
                }
            };
            Step::Cover {
                flow: crate::cover::Flow {
                    entry: required("entry")?,
                    upload: required("upload")?,
                    save: required("save")?,
                    back_to: required("back_to")?,
                    next: optional("next")?,
                    preview: optional("preview")?,
                    cancel: optional("cancel")?,
                }
            }
        }
        "pick_video"=>{
            let by_name=value["by_name"].as_bool().unwrap_or(false);
            let by_duration=value["cell_by_duration"].as_bool().unwrap_or(false);
            if !by_name && !(by_duration && package=="com.zhiliaoapp.musically") {
                return Err("выбор ролика по длине или свежести не перенесён: возьмите встроенный маршрут");
            }
            let mut steps=vec![Step::SelectMedia{
                package:package.into(),
                timeout_ms:timeout.min(30_000),
                duration_fallback:!by_name,
            }];
            if let Some(expect)=value.get("expect"){
                let checks=selectors(expect,package).ok_or("неподдерживаемое подтверждение выбора")?;
                let wait=(value["expect_timeout"].as_f64().unwrap_or(8.0)*1000.0).clamp(100.,60_000.) as u64;
                steps.push(Step::FindAny{selectors:checks,action:FindAction::Wait,timeout_ms:wait,skip_if:Vec::new(),only_if:Vec::new()});
            }
            if !by_name {
                notes.push("Ролик ищется по точному имени файла, а если его нет — первый ролик сверяется по длительности.".into());
            }
            return Ok(steps);
        }
        "advance_until"=>{
            let ready=selectors(&value["any"],package).ok_or("неподдерживаемые селекторы цели")?;
            let next=next_selectors(&value["advance"],package).ok_or("кнопки «Далее» не переносятся")?;
            if value.get("length_chip").is_some() || value.get("drop_sound").is_some() {
                notes.push("Выбор длины и удаление звука из рецепта не выполняются: проверьте ролик перед публикацией.".into());
            }
            if value.get("pause_xy").is_some() || value.get("vision_after").is_some() {
                notes.push("Пауза по видео и подсказки модели на промежуточных экранах не переносятся.".into());
            }
            return Ok(vec![Step::AdvanceEditor{
                ready,
                next,
                timeout_ms:timeout.min(30_000),
                max_steps:3,
            }]);
        }
        "discard_if"=>{
            let mut guards=selectors(&value["if"],package).ok_or("неподдерживаемое условие чужого черновика")?;
            if let Some(filled)=value.get("filled"){
                guards.extend(selectors(filled,package).ok_or("неподдерживаемые селекторы заполненного поля")?);
            }
            if guards.is_empty() {
                return Err("в рецепте нет признаков чужого черновика");
            }
            let taps=value["taps"].as_array().ok_or("нет последовательности нажатий")?;
            if taps.is_empty() || taps.len()>10 {
                return Err("слишком длинная последовательность нажатий");
            }
            let mut steps=Vec::new();
            for group in taps {
                let chosen=selectors(group,package).ok_or("неподдерживаемые селекторы нажатия")?;
                steps.push(Step::FindAny{
                    selectors:chosen,
                    action:FindAction::Click,
                    timeout_ms:timeout.min(60_000),
                    skip_if:Vec::new(),
                    only_if:guards.clone(),
                });
            }
            notes.push("Чужой черновик определяется по наличию окна, а не по заполненности поля.".into());
            return Ok(steps);
        }
        "tap_xy"=>{
            let x=value["x"].as_f64().ok_or("нет координаты x")?;
            let y=value["y"].as_f64().ok_or("нет координаты y")?;
            if !(0.0..=1.0).contains(&x) || !(0.0..=1.0).contains(&y) {
                return Err("координаты вне экрана");
            }
            let unless=match value.get("unless"){
                Some(guard)=>selectors(guard,package).ok_or("неподдерживаемое условие перед нажатием")?,
                None=>Vec::new(),
            };
            return Ok(vec![Step::Tap{
                x:(x*10_000.0).round() as u16,
                y:(y*10_000.0).round() as u16,
                unless,
                timeout_ms:timeout.min(60_000),
            }]);
        }
        "reel_gallery"=>return Err("переход к галерее Reels не перенесён: возьмите встроенный маршрут"),
        "clear_overlay"=>return Err("закрытие рекламы поверх редактора не перенесено"),
        "yt_audience"=>return Err("в рецепте нет селекторов аудитории: выберите её во встроенном маршруте"),
        "yt_details"=>return Err("в рецепте нет селекторов описания: заполните его во встроенном маршруте"),
        "permissions"=>return Err("системное разрешение требует настройки на телефоне"),
        _=>return Err("этот шаг пока требует ручного переноса"),
    };
    Ok(vec![step])
}

#[cfg(test)]
mod tests {
    use super::{FindAction, LegacyBook, Step};

    fn import(doc: &str) -> super::Import {
        LegacyBook::parse(doc.as_bytes())
            .unwrap()
            .convert("app")
            .unwrap()
    }

    #[test]
    fn legacy_publish_does_not_turn_into_click() {
        let doc=br#"{"app":{"package":"com.example.app","steps":[{"op":"tap","any":[{"rid":"next","clickable":true}]},{"op":"type","value":"$caption"},{"op":"publish","any":[{"text":"Post"}]}]}}"#;
        let result = LegacyBook::parse(doc)
            .unwrap()
            .convert("app")
            .unwrap();
        assert_eq!(result.review.len(), 1);
        assert!(matches!(result.scenario.steps[0], Step::FindAny { .. }));
        assert!(matches!(result.scenario.steps[1], Step::CaptionIn { .. }));
        assert!(matches!(result.scenario.steps[2], Step::Review { .. }));
    }

    #[test]
    fn legacy_home_opens_app_and_clicks_guarded_tab() {
        let doc = r#"{"app":{"package":"com.example.app","steps":[{"op":"home","home":[{"rid":"home_marker"}],"tab":[{"rid":"home_tab","clickable":true}]}]}}"#;
        let result = import(doc);
        assert!(result.review.is_empty());
        assert_eq!(result.scenario.steps.len(), 4);
        assert!(matches!(result.scenario.steps[0], Step::Open { .. }));
        assert!(matches!(result.scenario.steps[1], Step::WaitForApp { .. }));
        match &result.scenario.steps[2] {
            Step::FindAny {
                selectors,
                action,
                skip_if,
                only_if,
                ..
            } => {
                assert!(matches!(action, FindAction::ClickIfPresent));
                assert_eq!(selectors.len(), 1);
                assert_eq!(skip_if.len(), 1);
                assert!(only_if.is_empty());
            }
            other => panic!("неожиданный шаг {other:?}"),
        }
        assert!(matches!(
            result.scenario.steps[3],
            Step::FindAny {
                action: FindAction::Wait,
                ..
            }
        ));
    }

    #[test]
    fn legacy_home_without_selected_still_clicks_tab() {
        let doc = r#"{"app":{"package":"com.example.app","steps":[{"op":"home","home":[{"desc":"Главная","selected":true}],"tab":[{"desc":"Главная","clickable":true}]}]}}"#;
        let result = import(doc);
        assert!(result.review.is_empty());
        assert_eq!(result.scenario.steps.len(), 3);
        match &result.scenario.steps[2] {
            Step::FindAny { skip_if, .. } => assert!(skip_if.is_empty()),
            other => panic!("неожиданный шаг {other:?}"),
        }
        assert!(result
            .notes
            .iter()
            .any(|note| note.contains("выбранной вкладки")));
    }

    #[test]
    fn legacy_advance_until_becomes_editor_pass() {
        let doc = r#"{"app":{"package":"com.google.android.youtube","steps":[{"op":"advance_until","timeout":90,"drop_sound":true,"any":[{"rid":"title_edit_text"}],"advance":[{"text":"Next"},{"desc":"Done"}]}]}}"#;
        let result = import(doc);
        assert!(result.review.is_empty());
        match &result.scenario.steps[0] {
            Step::AdvanceEditor {
                ready,
                next,
                timeout_ms,
                max_steps,
            } => {
                assert_eq!(ready.len(), 1);
                assert_eq!(next.len(), 2);
                assert_eq!(*timeout_ms, 30_000);
                assert_eq!(*max_steps, 3);
                assert_eq!(next[1].description.as_deref(), Some("Done"));
            }
            other => panic!("неожиданный шаг {other:?}"),
        }
        assert!(result
            .notes
            .iter()
            .any(|note| note.contains("удаление звука")));
    }

    #[test]
    fn legacy_advance_until_rejects_unknown_next_labels() {
        let doc = r#"{"app":{"package":"com.google.android.youtube","steps":[{"op":"advance_until","any":[{"rid":"title_edit_text"}],"advance":[{"contains":"Next"}]}]}}"#;
        let result = import(doc);
        assert_eq!(result.review.len(), 1);
        assert!(matches!(result.scenario.steps[0], Step::Review { .. }));
    }

    #[test]
    fn legacy_pick_video_by_name_becomes_select_media() {
        let doc = r#"{"app":{"package":"com.google.android.youtube","steps":[{"op":"pick_video","by_name":true,"timeout":20,"items":[{"rid":"thumb_image_view"}],"duration":[{"rid":"duration_text_view"}]}]}}"#;
        let result = import(doc);
        assert!(result.review.is_empty());
        match &result.scenario.steps[0] {
            Step::SelectMedia {
                package,
                timeout_ms,
                duration_fallback,
            } => {
                assert_eq!(package.as_str(), "com.google.android.youtube");
                assert_eq!(*timeout_ms, 20_000);
                assert!(!*duration_fallback);
            }
            other => panic!("неожиданный шаг {other:?}"),
        }
    }

    #[test]
    fn legacy_pick_video_by_duration_only_for_tiktok() {
        let tiktok = r#"{"app":{"package":"com.zhiliaoapp.musically","steps":[{"op":"pick_video","cell_by_duration":true,"items":[{"rid":"ipj"}]}]}}"#;
        let result = import(tiktok);
        assert!(result.review.is_empty());
        assert!(matches!(
            result.scenario.steps[0],
            Step::SelectMedia {
                duration_fallback: true,
                ..
            }
        ));
        let other = r#"{"app":{"package":"com.instagram.android","steps":[{"op":"pick_video","cell_by_duration":true,"items":[{"rid":"ipj"}]}]}}"#;
        let result = import(other);
        assert_eq!(result.review.len(), 1);
        assert!(matches!(result.scenario.steps[0], Step::Review { .. }));
    }

    #[test]
    fn legacy_discard_if_guards_every_tap() {
        let doc = r#"{"app":{"package":"com.instagram.barcelona","steps":[{"op":"discard_if","timeout":10,"if":[{"desc":"Remove attachment"}],"filled":[{"rid":"composer"}],"taps":[[{"rid":"back"}],[{"rid":"confirm"}]]}]}}"#;
        let result = import(doc);
        assert!(result.review.is_empty());
        assert_eq!(result.scenario.steps.len(), 2);
        for step in &result.scenario.steps {
            match step {
                Step::FindAny {
                    action, only_if, ..
                } => {
                    assert!(matches!(action, FindAction::Click));
                    assert_eq!(only_if.len(), 2);
                }
                other => panic!("неожиданный шаг {other:?}"),
            }
        }
    }

    #[test]
    fn legacy_tap_xy_uses_normalized_point_and_guard() {
        let doc = r#"{"app":{"package":"com.facebook.katana","steps":[{"op":"tap_xy","x":0.918,"y":0.908,"timeout":20,"unless":[{"text":"Create reel"}]}]}}"#;
        let result = import(doc);
        assert!(result.review.is_empty());
        match &result.scenario.steps[0] {
            Step::Tap {
                x,
                y,
                unless,
                timeout_ms,
            } => {
                assert_eq!((*x, *y), (9180, 9080));
                assert_eq!(unless.len(), 1);
                assert_eq!(*timeout_ms, 20_000);
            }
            other => panic!("неожиданный шаг {other:?}"),
        }
    }

    #[test]
    fn legacy_tap_xy_outside_screen_is_reviewed() {
        let doc = r#"{"app":{"package":"com.facebook.katana","steps":[{"op":"tap_xy","x":1.5,"y":0.5}]}}"#;
        let result = import(doc);
        assert_eq!(result.review.len(), 1);
        assert!(matches!(result.scenario.steps[0], Step::Review { .. }));
    }
}
