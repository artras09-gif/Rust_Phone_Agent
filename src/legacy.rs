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

fn selectors(list: &Value, package: &str) -> Option<Vec<Selector>> {
    let source = list.as_array()?;
    if source.is_empty() || source.len() > 40 {
        return None;
    }
    source
        .iter()
        .map(|value| {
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
            if selector.id.is_none()
                && selector.text.is_none()
                && selector.contains.is_none()
                && selector.description.is_none()
                && selector.description_contains.is_none()
                && selector.class_contains.is_none()
            {
                return None;
            }
            Some(selector)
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
            let mut steps=vec![Step::FindAny{selectors:chosen,action,timeout_ms:timeout,skip_if}];
            if let Some(expect)=value.get("expect"){
                let checks=selectors(expect,package).ok_or("неподдерживаемое подтверждение перехода")?;
                steps.push(Step::FindAny{selectors:checks,action:FindAction::Wait,timeout_ms:timeout,skip_if:Vec::new()});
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
        "home"=>return Ok(vec![
            Step::Open{package:package.into()},
            Step::Review{reason:"Проверьте начальный экран: старый рецепт возвращает приложение на свою главную вкладку.".into()},
        ]),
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
        "pick_video"|"reel_gallery"=>return Err("нужно выбрать нужный файл или настроить передачу через меню Android"),
        "permissions"=>return Err("системное разрешение требует настройки на телефоне"),
        _=>return Err("этот шаг пока требует ручного переноса"),
    };
    Ok(vec![step])
}

#[cfg(test)]
mod tests {
    #[test]
    fn legacy_publish_does_not_turn_into_click() {
        let doc=br#"{"app":{"package":"com.example.app","steps":[{"op":"tap","any":[{"rid":"next","clickable":true}]},{"op":"type","value":"$caption"},{"op":"publish","any":[{"text":"Post"}]}]}}"#;
        let result = super::LegacyBook::parse(doc)
            .unwrap()
            .convert("app")
            .unwrap();
        assert_eq!(result.review.len(), 1);
        assert!(matches!(
            result.scenario.steps[0],
            super::Step::FindAny { .. }
        ));
        assert!(matches!(
            result.scenario.steps[1],
            super::Step::CaptionIn { .. }
        ));
        assert!(matches!(
            result.scenario.steps[2],
            super::Step::Review { .. }
        ));
    }
}
