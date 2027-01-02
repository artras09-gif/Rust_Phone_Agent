//! Остальные команды бота, повторяющие возможности программы: пульт телефона,
//! очередь, лента, маршруты, расписание, профили, настройки, правило папки,
//! разбор кадров, статистика и ссылки. Разбор команд — в bot.rs.

use crate::bot::{
    Command, DeviceCommand, FeedView, InterestField, NetworkCommand, Record, Settings, Swipe,
    WatchCommand,
};
use crate::jobs::{self, Job, Status};
use crate::{analytics, calendar, content, feed, legacy, library, posting, scenario, watch};
use std::collections::BTreeSet;
use std::path::Path;
use std::time::Instant;

use super::bot_ops::{feed_platform, platform_key, posting_platform, short, step_line};

/// Ответ телефона на команду бота.
#[derive(Clone, Debug)]
pub(crate) enum ProbeAnswer {
    Text(String),
    Shot(Vec<u8>),
}

/// Запрос к телефону, отправленный командой бота: ответ приходит позже.
pub(crate) struct Probe {
    pub label: String,
    pub kind: Option<String>,
    pub started: Instant,
    pub answer: Option<ProbeAnswer>,
}

/// Что телефон должен уметь, чтобы выполнить команду.
#[derive(Clone, Copy)]
pub(crate) enum Need {
    Ready,
    Scenarios,
    Health,
    Projection,
    Links,
}

/// Ответ телефона словами для владельца.
pub(crate) fn probe_text(label: &str, kind: Option<&str>, text: &str) -> String {
    let trimmed = text.trim();
    if trimmed.starts_with("Ошибка") {
        if trimmed.contains("Экран выключен") {
            return format!("{trimmed}\nСначала включите экран: /wake и /unlock");
        }
        return trimmed.to_owned();
    }
    if trimmed == "OK" || trimmed.is_empty() {
        return label.to_owned();
    }
    let body = match kind {
        Some("tree") => tree_text(trimmed),
        Some("files") => files_text(trimmed),
        Some("links") => links_text(trimmed),
        Some("state") | Some("health") | Some("capture_status") => object_text(trimmed),
        _ => short(trimmed, 3000),
    };
    if body.is_empty() {
        label.to_owned()
    } else {
        format!("{label}\n{body}")
    }
}

/// Объект ответа агента построчно: «• ключ: значение».
fn object_text(raw: &str) -> String {
    match serde_json::from_str::<serde_json::Value>(raw) {
        Ok(serde_json::Value::Object(map)) => map
            .iter()
            .map(|(key, value)| {
                let value = match value {
                    serde_json::Value::String(text) => text.clone(),
                    other => other.to_string(),
                };
                format!("• {key}: {}", short(&value, 200))
            })
            .collect::<Vec<_>>()
            .join("\n"),
        _ => short(raw, 3000),
    }
}

/// Дерево элементов: сколько узлов и первые подписанные.
fn tree_text(raw: &str) -> String {
    let Ok(nodes) = serde_json::from_str::<Vec<serde_json::Value>>(raw) else {
        return short(raw, 3000);
    };
    let mut lines = vec![format!("Узлов: {}", nodes.len())];
    for node in &nodes {
        let text = node["text"].as_str().unwrap_or_default().trim();
        let description = node["description"].as_str().unwrap_or_default().trim();
        let id = node["id"].as_str().unwrap_or_default().trim();
        let clickable = node["clickable"].as_bool().unwrap_or(false);
        if !clickable && text.is_empty() && description.is_empty() {
            continue;
        }
        let label = if text.is_empty() { description } else { text };
        let mut line = format!("• {}", short(label, 70));
        if !id.is_empty() {
            line.push_str(&format!(" · id {}", short(id, 60)));
        }
        if !text.is_empty() && !description.is_empty() {
            line.push_str(&format!(" · {}", short(description, 70)));
        }
        lines.push(line);
        if lines.len() >= 45 {
            break;
        }
    }
    short(&lines.join("\n"), 3400)
}

/// Файлы в папке Download/PhoneHub: имя и размер.
fn files_text(raw: &str) -> String {
    let Ok(files) = serde_json::from_str::<Vec<serde_json::Value>>(raw) else {
        return short(raw, 3000);
    };
    if files.is_empty() {
        return "В папке Download/PhoneHub файлов нет".into();
    }
    let lines: Vec<String> = files
        .iter()
        .take(60)
        .map(|file| {
            let name = file["name"].as_str().unwrap_or_default();
            let size = file["size"].as_u64().unwrap_or_default();
            format!("• {} · {} КБ", short(name, 80), (size + 1023) / 1024)
        })
        .collect();
    short(&lines.join("\n"), 3400)
}

/// Ссылки, которыми поделились на телефоне: адрес и заметка.
fn links_text(raw: &str) -> String {
    let Ok(links) = serde_json::from_str::<Vec<serde_json::Value>>(raw) else {
        return short(raw, 3000);
    };
    if links.is_empty() {
        return "Новых ссылок на телефоне нет".into();
    }
    let lines: Vec<String> = links
        .iter()
        .take(40)
        .map(|link| {
            let address = link["address"].as_str().unwrap_or_default();
            let note = link["note"].as_str().unwrap_or_default().trim();
            if note.is_empty() {
                format!("• {}", short(address, 200))
            } else {
                format!("• {} · {}", short(address, 160), short(note, 80))
            }
        })
        .collect();
    format!(
        "Получено ссылок: {}\n{}",
        links.len(),
        short(&lines.join("\n"), 3200)
    )
}

/// Шаг маршрута из слов команды: «wait 1500», «click text Далее», «tap 500 800».
pub(crate) fn parse_step(
    platform: posting::Platform,
    spec: &str,
) -> Result<scenario::Step, String> {
    use scenario::Step;
    let package = platform.detail().1.to_owned();
    let mut args = spec.split_whitespace();
    let operation = args.next().unwrap_or_default().to_lowercase();
    let rest: Vec<&str> = args.collect();
    let number = |word: Option<&&str>, what: &str| {
        word.and_then(|value| value.parse::<u64>().ok())
            .ok_or_else(|| format!("Укажите {what}"))
    };
    let coordinate = |word: Option<&&str>| {
        word.and_then(|value| value.parse::<u16>().ok())
            .ok_or_else(|| "Укажите координаты числами от 0 до 10000".to_owned())
    };
    let word_number = |word: Option<&&str>| word.and_then(|value| value.parse::<u64>().ok());
    let timeout = |tail: Option<u64>| match tail {
        None => Ok(8_000),
        Some(value) if (1..=600_000).contains(&value) => Ok(value),
        Some(_) => Err("Ожидание должно быть от 1 до 600000 мс".to_owned()),
    };
    let selector = |kind: &str, value: &str| {
        if !matches!(kind, "id" | "text") {
            return Err("Укажите id или text".to_owned());
        }
        Ok(scenario::Selector {
            package: package.clone(),
            id: (kind == "id").then(|| value.to_owned()),
            text: (kind == "text").then(|| value.to_owned()),
            contains: None,
            description: None,
            description_contains: None,
            class_contains: None,
            clickable: None,
        })
    };
    let step = match operation.as_str() {
        "wait" | "пауза" => Step::Wait {
            ms: number(rest.first(), "миллисекунды")?,
        },
        "open" | "открыть" => Step::Open {
            package: package.clone(),
        },
        "wait_for_app" => Step::WaitForApp {
            package: package.clone(),
            timeout_ms: timeout(word_number(rest.first()))?,
        },
        "back" | "назад" => Step::Back,
        "home" | "домой" => Step::Home,
        "wake" | "разбудить" => Step::Wake,
        "lock" | "заблокировать" => Step::Lock,
        "hide_keyboard" | "клавиатура" => Step::HideKeyboard,
        "text" | "текст" => {
            if rest.is_empty() {
                return Err("Укажите текст".into());
            }
            Step::TextIn {
                package: package.clone(),
                value: rest.join(" "),
            }
        }
        "click" | "нажать" => {
            let kind = rest.first().ok_or("Укажите id или text")?.to_lowercase();
            let value = if kind == "id" {
                let value = rest.get(1).ok_or("Укажите id")?;
                if rest.len() > 2 {
                    return Err("После id лишние слова".into());
                }
                value.to_string()
            } else {
                if rest.len() < 2 {
                    return Err("Укажите текст надписи".into());
                }
                rest[1..].join(" ")
            };
            Step::Click {
                selector: selector(&kind, &value)?,
            }
        }
        "wait_for" | "ждать" => {
            let kind = rest.first().ok_or("Укажите id или text")?.to_lowercase();
            let (value, timeout_ms) = if kind == "id" {
                let value = rest.get(1).ok_or("Укажите id")?;
                if rest.len() > 3 {
                    return Err("После id лишние слова".into());
                }
                (value.to_string(), timeout(word_number(rest.get(2)))?)
            } else {
                if rest.len() < 2 {
                    return Err("Укажите текст надписи".into());
                }
                let last = word_number(rest.last());
                let split = if last.is_some() {
                    rest.len() - 1
                } else {
                    rest.len()
                };
                (rest[1..split].join(" "), timeout(last)?)
            };
            Step::WaitFor {
                selector: selector(&kind, &value)?,
                timeout_ms,
            }
        }
        "tap" | "точка" => Step::Tap {
            x: coordinate(rest.first())?,
            y: coordinate(rest.get(1))?,
            unless: Vec::new(),
            timeout_ms: timeout(word_number(rest.get(2)))?,
        },
        "swipe" | "свайп" => Step::Swipe {
            from: [coordinate(rest.first())?, coordinate(rest.get(1))?],
            to: [coordinate(rest.get(2))?, coordinate(rest.get(3))?],
        },
        _ => {
            return Err(
                "Операции: wait, open, wait_for_app, back, home, wake, lock, hide_keyboard, text, click, wait_for, tap, swipe"
                    .into(),
            )
        }
    };
    Ok(step)
}

/// Команды, которых нет в bot_ops. None — команда не из этого модуля.
pub(crate) fn bot_more(
    hub: &mut crate::Hub,
    settings: &Settings,
    command: Command,
) -> Option<String> {
    let phone = settings.phone.clone().unwrap_or_default();
    if phone.trim().is_empty() {
        return Some("В настройках PhoneHub не привязан телефон".into());
    }
    let reply = match command {
        Command::Recent(limit) => hub.bot_recent(&phone, limit),
        Command::First => hub.bot_first(&phone),
        Command::All { pause } => hub.bot_all(pause),
        Command::Device(device) => hub.bot_device_command(&phone, device),
        Command::Open(package) => hub.bot_device(
            &phone,
            &format!("Открыто приложение {package}"),
            &format!("open {package}"),
            None,
            Need::Scenarios,
        ),
        Command::Text(text) => {
            let text = text.trim();
            if text.is_empty() {
                "Укажите текст: /text привет".into()
            } else {
                hub.bot_device(
                    &phone,
                    "Текст введён",
                    &format!("text {}", short(text, 2000)),
                    None,
                    Need::Scenarios,
                )
            }
        }
        Command::Swipe(direction) => {
            let command = match direction {
                Swipe::Up => "swipe 5000 8000 5000 2000",
                Swipe::Down => "swipe 5000 2000 5000 8000",
                Swipe::Left => "swipe 8000 5000 2000 5000",
                Swipe::Right => "swipe 2000 5000 8000 5000",
            };
            hub.bot_device(&phone, "Свайп выполнен", command, None, Need::Scenarios)
        }
        Command::Files => hub.bot_device(
            &phone,
            "Файлы на телефоне",
            "files",
            Some("files"),
            Need::Projection,
        ),
        Command::Get(name) => hub.bot_device(
            &phone,
            "Файл скачан на компьютер",
            &format!("get {name}"),
            None,
            Need::Ready,
        ),
        Command::Put(path) => {
            let path = path.trim().trim_matches('"');
            if !Path::new(path).is_file() {
                "Файл на компьютере не найден".into()
            } else {
                hub.bot_device(
                    &phone,
                    "Файл отправлен на телефон",
                    &format!("put {path}"),
                    None,
                    Need::Ready,
                )
            }
        }
        Command::Share(name) => hub.bot_device(
            &phone,
            "Открыто меню «Поделиться»",
            &format!("share {name}"),
            None,
            Need::Ready,
        ),
        Command::Record(record) => match record {
            Record::Start => hub.bot_device(
                &phone,
                "Запись экрана начата",
                "capture_start record",
                None,
                Need::Projection,
            ),
            Record::Stop => hub.bot_device(
                &phone,
                "Запись экрана остановлена",
                "capture_stop",
                None,
                Need::Projection,
            ),
            Record::Status => hub.bot_device(
                &phone,
                "Состояние записи",
                "capture_status",
                Some("capture_status"),
                Need::Projection,
            ),
        },
        Command::FeedInterests { field, value } => {
            hub.bot_feed_interests(&phone, field, &value)
        }
        Command::FeedShow(view) => match view {
            FeedView::Interests => hub.bot_feed_interests_show(&phone),
            FeedView::Tuning => hub.bot_feed_tuning(&phone),
            FeedView::Report => hub.bot_feed_report(&phone),
        },
        Command::RouteExport { platform, path } => match posting_platform(&platform) {
            Some(platform) => hub.bot_route_export(platform, &path),
            None => "Площадка: tiktok, reels, shorts, facebook или threads".into(),
        },
        Command::RouteImport {
            platform,
            path,
            confirmed,
        } => match posting_platform(&platform) {
            Some(platform) => match scenario::load_ref(path.trim().trim_matches('"')) {
                Ok(route) => hub.bot_route_assign(
                    platform,
                    route,
                    format!("/route {} import {path}", platform_key(platform)),
                    confirmed,
                ),
                Err(error) => format!("Маршрут не прочитан • {error}"),
            },
            None => "Площадка: tiktok, reels, shorts, facebook или threads".into(),
        },
        Command::RouteUse {
            platform,
            reference,
            confirmed,
        } => match posting_platform(&platform) {
            Some(platform) => match scenario::load_ref(reference.trim().trim_matches('"')) {
                Ok(route) => hub.bot_route_assign(
                    platform,
                    route,
                    format!("/route {} use {reference}", platform_key(platform)),
                    confirmed,
                ),
                Err(error) => format!("Маршрут не прочитан • {error}"),
            },
            None => "Площадка: tiktok, reels, shorts, facebook или threads".into(),
        },
        Command::RouteDelete {
            platform,
            step,
            confirmed,
        } => match posting_platform(&platform) {
            Some(platform) => hub.bot_route_delete(platform, step, confirmed),
            None => "Площадка: tiktok, reels, shorts, facebook или threads".into(),
        },
        Command::RouteMove { platform, from, to } => match posting_platform(&platform) {
            Some(platform) => hub.bot_route_move(platform, from, to),
            None => "Площадка: tiktok, reels, shorts, facebook или threads".into(),
        },
        Command::RouteAdd {
            platform,
            position,
            spec,
        } => match posting_platform(&platform) {
            Some(platform) => hub.bot_route_add(platform, position, &spec),
            None => "Площадка: tiktok, reels, shorts, facebook или threads".into(),
        },
        Command::RouteRecipe {
            platform,
            path,
            key,
            confirmed,
        } => match posting_platform(&platform) {
            Some(platform) => hub.bot_route_recipe(platform, &path, &key, confirmed),
            None => "Площадка: tiktok, reels, shorts, facebook или threads".into(),
        },
        Command::Recipes(path) => hub.bot_recipes(&path),
        Command::RuleToggle { index, enabled } => hub.bot_rule_toggle(&phone, index, enabled),
        Command::Plans => hub.bot_plans(&phone),
        Command::PlanAdd {
            platform,
            window,
            minutes,
            days,
            name,
        } => hub.bot_plan_add(&phone, &platform, &window, &minutes, &days, &name),
        Command::PlanToggle { index, enabled } => hub.bot_plan_toggle(&phone, index, enabled),
        Command::PlanDelete { index, confirmed } => hub.bot_plan_delete(&phone, index, confirmed),
        Command::Profiles => hub.bot_profiles(),
        Command::ProfileNext { index, confirmed } => hub.bot_profile_next(index, confirmed),
        Command::Set { name, value } => hub.bot_set(&name, value)?,
        Command::Name(text) => hub.bot_label(&phone, false, &text),
        Command::Group(text) => hub.bot_label(&phone, true, &text),
        Command::Network(command) => hub.bot_network(&phone, command),
        Command::Watch(command) => hub.bot_watch(&phone, command),
        Command::Summary(days) => hub.bot_summary(&phone, days),
        Command::Analyze => hub.bot_analyze(),
        Command::StatsExport { path, days } => hub.bot_stats_export(&phone, &path, days),
        Command::Link { address, note } => hub.bot_link(&address, &note),
        _ => return None,
    };
    Some(reply)
}

impl crate::Hub {
    /// Отправить команду телефону: ответ придёт отдельным сообщением.
    pub(crate) fn bot_device(
        &mut self,
        phone: &str,
        label: &str,
        command: &str,
        kind: Option<&str>,
        need: Need,
    ) -> String {
        let busy = self
            .jobs
            .iter()
            .position(|job| job.phone == phone && job.status == Status::Running);
        let Some(row) = self
            .rows
            .iter_mut()
            .find(|row| row.identity.as_deref() == Some(phone))
        else {
            return "Телефон не найден среди подключённых".into();
        };
        if let Some(index) = busy {
            return format!(
                "Телефон занят заданием #{} — дождитесь завершения",
                index + 1
            );
        }
        if !row.ready {
            return "Телефон не на связи".into();
        }
        let allowed = match need {
            Need::Ready => true,
            Need::Scenarios => row.capabilities.scenarios,
            Need::Health => row.capabilities.health,
            Need::Projection => row.capabilities.projection,
            Need::Links => row.capabilities.links,
        };
        if !allowed {
            return "Телефон не поддерживает эту команду — обновите приложение на телефоне"
                .into();
        }
        if row.probe.is_some() {
            if row.probe_queue.len() >= 8 {
                return "Телефон занят: в очереди уже восемь команд".into();
            }
            row.probe_queue.push_back((
                label.to_owned(),
                kind.map(str::to_owned),
                command.to_owned(),
            ));
            return format!("Команда в очереди: {label}");
        }
        let Some((tx, _)) = &row.pipe else {
            return "Телефон не на связи".into();
        };
        if tx.try_send(command.to_owned()).is_err() {
            return "Очередь устройства занята".into();
        }
        row.probe = Some(Probe {
            label: label.to_owned(),
            kind: kind.map(str::to_owned),
            started: Instant::now(),
            answer: None,
        });
        String::new()
    }

    /// Команда телефону по имени команды бота.
    fn bot_device_command(&mut self, phone: &str, device: DeviceCommand) -> String {
        match device {
            DeviceCommand::State => self.bot_device(
                phone,
                "Состояние экрана",
                "state",
                Some("state"),
                Need::Scenarios,
            ),
            DeviceCommand::Health => self.bot_device(
                phone,
                "Заряд, температура и время работы",
                "health",
                Some("health"),
                Need::Health,
            ),
            DeviceCommand::Wake => {
                self.bot_device(phone, "Экран включён", "wake", None, Need::Scenarios)
            }
            DeviceCommand::Lock => {
                self.bot_device(phone, "Экран погашен", "lock", None, Need::Scenarios)
            }
            DeviceCommand::Home => self.bot_device(
                phone,
                "Открыт главный экран",
                "home",
                None,
                Need::Scenarios,
            ),
            DeviceCommand::Back => {
                self.bot_device(phone, "Нажато «Назад»", "back", None, Need::Scenarios)
            }
            DeviceCommand::Unlock => self.bot_device(
                phone,
                "Свайп разблокировки выполнен",
                "unlock-swipe",
                None,
                Need::Scenarios,
            ),
            DeviceCommand::Shot => {
                self.bot_device(phone, "Снимок экрана", "shot", Some("shot"), Need::Ready)
            }
            DeviceCommand::Tree => self.bot_device(
                phone,
                "Дерево элементов",
                "tree",
                Some("tree"),
                Need::Scenarios,
            ),
            DeviceCommand::Links => self.bot_device(
                phone,
                "Ссылки с телефона",
                "links",
                Some("links"),
                Need::Links,
            ),
        }
    }

    /// Недавно завершённые задания телефона с итогом.
    fn bot_recent(&self, phone: &str, limit: usize) -> String {
        let lines: Vec<String> = self
            .jobs
            .iter()
            .enumerate()
            .rev()
            .filter(|(_, job)| {
                job.phone == phone
                    && matches!(
                        job.status,
                        Status::Done | Status::Failed | Status::Cancelled
                    )
            })
            .take(limit)
            .map(|(index, job)| {
                let at = job.result.as_ref().map_or(job.at, |result| result.at);
                let text = job
                    .result
                    .as_ref()
                    .map(|result| short(&result.text, 160))
                    .unwrap_or_default();
                let tail = if text.is_empty() {
                    String::new()
                } else {
                    format!(" · {text}")
                };
                format!(
                    "#{} · {} · {} · {}{tail}",
                    index + 1,
                    Self::bot_job_title(job),
                    job.status.label(),
                    jobs::display_time(at)
                )
            })
            .collect();
        if lines.is_empty() {
            "Завершённых заданий пока нет".into()
        } else {
            format!("Недавно завершённые\n{}", lines.join("\n"))
        }
    }

    /// Отправить на публикацию первое готовое задание, ждущее запуска.
    fn bot_first(&mut self, phone: &str) -> String {
        if !self.jobs_available {
            return "Очередь заданий недоступна".into();
        }
        if self.preferences.queue_paused {
            return "Очередь на паузе — снимите её: /set очередь вкл".into();
        }
        if self.preferences.paused_phones.contains(phone) {
            return "Телефон на паузе — снимите её: /resume".into();
        }
        if !self
            .rows
            .iter()
            .any(|row| row.ready && row.identity.as_deref() == Some(phone))
        {
            return "Телефон не на связи".into();
        }
        if self
            .jobs
            .iter()
            .any(|job| job.phone == phone && job.status == Status::Running)
        {
            return "На телефоне уже выполняется задание".into();
        }
        let mut next = self.jobs.clone();
        let count = posting::release_first(&mut next, phone, jobs::now());
        if count == 0 {
            return "Нет заданий, ожидающих запуска вручную".into();
        }
        match jobs::save(&next) {
            Ok(()) => {
                self.jobs = next;
                format!("Запуск публикации · площадок {count}")
            }
            Err(error) => format!("Не удалось сохранить очередь • {error}"),
        }
    }

    /// Пауза или возобновление всех телефонов программы.
    fn bot_all(&mut self, pause: bool) -> String {
        let phones: Vec<String> = self
            .rows
            .iter()
            .filter(|row| row.ready || !pause)
            .filter_map(|row| row.identity.clone())
            .collect();
        let (mut changed, mut failed) = (0, 0);
        for identity in phones {
            if self.preferences.paused_phones.contains(&identity) == pause {
                continue;
            }
            match self.set_phone_pause(&identity, pause) {
                Ok(()) => changed += 1,
                Err(_) => failed += 1,
            }
        }
        let mut text = if pause {
            format!("Поставлено на паузу телефонов: {changed}")
        } else {
            format!("Снято с паузы телефонов: {changed}")
        };
        if failed > 0 {
            text.push_str(&format!(" · не сохранено: {failed}"));
        }
        text
    }

    /// Что смотреть: темы, исключения или языки.
    fn bot_feed_interests(&mut self, phone: &str, field: InterestField, value: &str) -> String {
        let mut interests = self
            .preferences
            .interests
            .get(phone)
            .cloned()
            .unwrap_or_default();
        let value: String = value.trim().chars().take(400).collect();
        let title = match field {
            InterestField::Topics => {
                interests.topics = value.clone();
                "Темы"
            }
            InterestField::Excluded => {
                interests.excluded = value.clone();
                "Не смотреть"
            }
            InterestField::Languages => {
                interests.languages = value
                    .split(',')
                    .map(str::trim)
                    .filter(|token| !token.is_empty())
                    .collect::<Vec<_>>()
                    .join(", ");
                "Языки"
            }
        };
        let previous = self
            .preferences
            .interests
            .insert(phone.to_owned(), interests);
        if let Err(error) = self.save_preferences() {
            match previous {
                Some(previous) => {
                    self.preferences.interests.insert(phone.to_owned(), previous);
                }
                None => {
                    self.preferences.interests.remove(phone);
                }
            }
            return format!("Вкусы не сохранены • {error}");
        }
        self.tuning_updated = None;
        if value.is_empty() {
            format!("{title}: пусто — не проверять")
        } else {
            format!("{title}: {value}")
        }
    }

    /// Текущие вкусы ленты.
    fn bot_feed_interests_show(&self, phone: &str) -> String {
        let interests = self.preferences.interests.get(phone);
        let field = |value: Option<&String>| match value.map(|text| text.trim()) {
            Some(text) if !text.is_empty() => short(text, 300),
            _ => "пусто".to_owned(),
        };
        format!(
            "Вкусы ленты\n• Темы: {}\n• Не смотреть: {}\n• Языки: {}\n• Поведение: {}",
            field(interests.map(|item| &item.topics)),
            field(interests.map(|item| &item.excluded)),
            field(interests.map(|item| &item.languages)),
            if interests.is_some_and(|item| item.behavior.human) {
                "человек"
            } else {
                "обычное"
            }
        )
    }

    /// Насколько ленты уже настроены: доля подходящих роликов.
    fn bot_feed_tuning(&self, phone: &str) -> String {
        let interests = self
            .preferences
            .interests
            .get(phone)
            .cloned()
            .unwrap_or_default();
        let recent = content::Store::profile()
            .and_then(|store| store.recent(Some(phone), 240))
            .unwrap_or_default();
        let share = |value: Option<f32>| {
            value.map_or_else(
                || "мало данных".to_owned(),
                |share| format!("{:.0}%", share * 100.0),
            )
        };
        let mut text = String::from("Насколько ленты настроены");
        for platform in [
            feed::Platform::TikTok,
            feed::Platform::Shorts,
            feed::Platform::Reels,
        ] {
            let (mut frames, mut language_seen, mut language_hits) = (0usize, 0usize, 0usize);
            let (mut topic_seen, mut topic_hits) = (0usize, 0usize);
            for item in recent
                .iter()
                .filter(|item| item.platform == platform)
                .take(40)
            {
                let text = format!(
                    "{} {} {}",
                    item.caption, item.result.topic, item.result.onscreen
                );
                let class = feed::classify_detailed(&text, &interests);
                frames += 1;
                if let Some(matched) = class.language_matched {
                    language_seen += 1;
                    if matched {
                        language_hits += 1;
                    }
                }
                if let Some(matched) = class.topic_matched {
                    topic_seen += 1;
                    if matched {
                        topic_hits += 1;
                    }
                }
            }
            text.push_str(&format!(
                "\n• {} · кадров {frames} · язык {} · тема {}",
                platform.title(),
                share((language_seen >= 10).then(|| language_hits as f32 / language_seen as f32)),
                share((topic_seen >= 10).then(|| topic_hits as f32 / topic_seen as f32))
            ));
        }
        text
    }

    /// Отчёт последней сессии ленты.
    fn bot_feed_report(&self, phone: &str) -> String {
        let Some(job) = self
            .jobs
            .iter()
            .rev()
            .find(|job| job.phone == phone && job.feed_report.is_some())
        else {
            return "Отчётов ленты пока нет".into();
        };
        let Some(report) = &job.feed_report else {
            return "Отчётов ленты пока нет".into();
        };
        let platform = job
            .feed
            .as_ref()
            .map(|feed| feed.platform.title())
            .unwrap_or("Лента");
        let at = job.result.as_ref().map_or(job.at, |result| result.at);
        let cleanup = if report.cleanup.is_empty() {
            String::new()
        } else {
            format!("\n• Уборка: {}", short(&report.cleanup, 200))
        };
        format!(
            "Отчёт ленты · {platform} · {}\n• Роликов: {} · свайпов: {}\n• Подходящих: {} · исключено: {} · прочих: {} · неизвестно: {}\n• Время: {} с\n• Итог: {}{cleanup}",
            jobs::display_time(at),
            report.samples,
            report.swipes,
            report.relevant,
            report.excluded,
            report.other,
            report.unknown,
            report.seconds,
            short(&report.outcome, 300)
        )
    }

    /// Маршрут, назначенный площадке.
    fn bot_route_current(
        &self,
        platform: posting::Platform,
    ) -> Result<scenario::Scenario, String> {
        let reference = self.bot_route_reference(platform);
        scenario::load_ref(&reference).map_err(|error| format!("Маршрут {reference} • {error}"))
    }

    /// Сохранить маршрут новой ревизией. Правка прежнего маршрута не должна
    /// лишать его пригодности для публикации: если прежний был пригоден, новый
    /// проверяется строже. Назначение готового маршрута проверяется как в окне.
    fn bot_route_commit(
        &mut self,
        platform: posting::Platform,
        route: &scenario::Scenario,
        strict: bool,
    ) -> Result<String, String> {
        let name = platform.detail().0;
        posting::validate_route(route, platform, posting::Mode::Draft)
            .map_err(|error| format!("{name} • {error}"))?;
        if strict {
            posting::validate_route(route, platform, posting::Mode::Publish)
                .map_err(|error| format!("{name} • {error}"))?;
        }
        self.refresh_routes();
        posting::save_route_revision(route, platform, &mut self.preferences)
            .map_err(|error| error.to_string())
    }

    /// Назначить готовый маршрут площадке: только с подтверждением.
    fn bot_route_assign(
        &mut self,
        platform: posting::Platform,
        route: scenario::Scenario,
        repeat: String,
        confirmed: bool,
    ) -> String {
        let name = platform.detail().0;
        let key = platform_key(platform);
        if let Err(error) = route.validate() {
            return format!("{name} • {error}");
        }
        if route.needs_review() {
            return "Нужно заменить шаги review перед запуском".into();
        }
        if let Err(error) = posting::validate_route(&route, platform, posting::Mode::Draft) {
            return format!("{name} • {error}");
        }
        if !confirmed {
            return format!(
                "Маршрут «{}» · {} шагов будет назначен площадке {name}. Повторите: {repeat} да",
                route.name,
                route.steps.len()
            );
        }
        match self.bot_route_commit(platform, &route, false) {
            Ok(revision) => format!(
                "Маршрут «{}» назначен · {} шагов · ревизия {revision}\nОткат: /rollback {key}",
                route.name,
                route.steps.len()
            ),
            Err(error) => format!("Маршрут не сохранён • {error}"),
        }
    }

    /// Сохранить копию маршрута в новый файл JSON.
    fn bot_route_export(&self, platform: posting::Platform, path: &str) -> String {
        let route = match self.bot_route_current(platform) {
            Ok(route) => route,
            Err(error) => return error,
        };
        let path = Path::new(path.trim().trim_matches('"'));
        if !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
        {
            return "Укажите новый файл с расширением .json".into();
        }
        let result = (|| -> Result<(), Box<dyn std::error::Error>> {
            use std::io::Write;
            let bytes = serde_json::to_vec_pretty(&route)?;
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(path)?;
            file.write_all(&bytes)?;
            Ok(())
        })();
        match result {
            Ok(()) => format!("Копия маршрута сохранена • {}", path.display()),
            Err(error) => format!("Копия не сохранена • {error}"),
        }
    }

    /// Удалить шаг маршрута: только с подтверждением.
    fn bot_route_delete(
        &mut self,
        platform: posting::Platform,
        step: usize,
        confirmed: bool,
    ) -> String {
        let mut route = match self.bot_route_current(platform) {
            Ok(route) => route,
            Err(error) => return error,
        };
        let Some(line) = route.steps.get(step).map(|value| step_line(step + 1, value)) else {
            return "Шага с таким номером нет".into();
        };
        let strict = posting::validate_route(&route, platform, posting::Mode::Publish).is_ok();
        let key = platform_key(platform);
        if !confirmed {
            return format!(
                "Шаг {line} будет удалён. Повторите: /route {key} del {} да",
                step + 1
            );
        }
        route.steps.remove(step);
        match self.bot_route_commit(platform, &route, strict) {
            Ok(revision) => format!(
                "Шаг удалён: {line}\nМаршрут: {} шагов · ревизия {revision}\nОткат: /rollback {key}",
                route.steps.len()
            ),
            Err(error) => format!("Шаг не удалён • {error}"),
        }
    }

    /// Переставить шаг маршрута на новое место.
    fn bot_route_move(
        &mut self,
        platform: posting::Platform,
        from: usize,
        to: usize,
    ) -> String {
        let mut route = match self.bot_route_current(platform) {
            Ok(route) => route,
            Err(error) => return error,
        };
        if from >= route.steps.len() || to >= route.steps.len() {
            return "Шага с таким номером нет".into();
        }
        if from == to {
            return "Шаг уже на этом месте".into();
        }
        let strict = posting::validate_route(&route, platform, posting::Mode::Publish).is_ok();
        let step = route.steps.remove(from);
        route.steps.insert(to, step);
        let key = platform_key(platform);
        match self.bot_route_commit(platform, &route, strict) {
            Ok(revision) => format!(
                "Шаг перемещён: {} → {}\n{}\nМаршрут: {} шагов · ревизия {revision}\nОткат: /rollback {key}",
                from + 1,
                to + 1,
                step_line(to + 1, &route.steps[to]),
                route.steps.len()
            ),
            Err(error) => format!("Шаг не перемещён • {error}"),
        }
    }

    /// Добавить шаг маршрута: в конец или на место N.
    fn bot_route_add(
        &mut self,
        platform: posting::Platform,
        position: Option<usize>,
        spec: &str,
    ) -> String {
        let mut route = match self.bot_route_current(platform) {
            Ok(route) => route,
            Err(error) => return error,
        };
        let strict = posting::validate_route(&route, platform, posting::Mode::Publish).is_ok();
        let step = match parse_step(platform, spec) {
            Ok(step) => step,
            Err(error) => return error,
        };
        let index = match position {
            None => route.steps.len(),
            Some(value) if (1..=route.steps.len() + 1).contains(&value) => value - 1,
            Some(_) => return "Позиция вне маршрута".into(),
        };
        route.steps.insert(index, step);
        let key = platform_key(platform);
        match self.bot_route_commit(platform, &route, strict) {
            Ok(revision) => format!(
                "Шаг добавлен: {}\nМаршрут: {} шагов · ревизия {revision}\nОткат: /rollback {key}",
                step_line(index + 1, &route.steps[index]),
                route.steps.len()
            ),
            Err(error) => format!("Шаг не добавлен • {error}"),
        }
    }

    /// Импорт рецепта PhoneAgent: только если он перенесён без шагов review.
    fn bot_route_recipe(
        &mut self,
        platform: posting::Platform,
        path: &str,
        key: &str,
        confirmed: bool,
    ) -> String {
        let path = path.trim().trim_matches('"');
        let book = match legacy::LegacyBook::load(Path::new(path)) {
            Ok(book) => book,
            Err(error) => return format!("Рецепты не прочитаны • {error}"),
        };
        let keys = book.keys();
        let found = if keys.iter().any(|item| item == key) {
            key.to_owned()
        } else {
            let mut matching = keys
                .iter()
                .filter(|item| item.to_lowercase().ends_with(&key.to_lowercase()))
                .cloned()
                .collect::<Vec<_>>();
            match matching.len() {
                1 => matching.remove(0),
                0 => return format!("Рецепта «{key}» в файле нет"),
                _ => return format!("Подходит несколько рецептов: {}", matching.join(", ")),
            }
        };
        let import = match book.convert(&found) {
            Ok(import) => import,
            Err(error) => return format!("Рецепт не перенесён • {error}"),
        };
        if !import.review.is_empty() {
            return format!(
                "Рецепт «{found}» требует ручного переноса шагов:\n{}",
                import.review.join("\n")
            );
        }
        self.bot_route_assign(
            platform,
            import.scenario,
            format!("/route {} recipe {path} {found}", platform_key(platform)),
            confirmed,
        )
    }

    /// Ключи рецептов в файле PhoneAgent.
    fn bot_recipes(&self, path: &str) -> String {
        let book = match legacy::LegacyBook::load(Path::new(path.trim().trim_matches('"'))) {
            Ok(book) => book,
            Err(error) => return format!("Рецепты не прочитаны • {error}"),
        };
        let keys = book.keys();
        if keys.is_empty() {
            return "В файле нет рецептов PhoneAgent".into();
        }
        let mut text = format!("Рецепты PhoneAgent • {path}");
        for (index, key) in keys.iter().take(50).enumerate() {
            text.push_str(&format!("\n{}. {key}", index + 1));
        }
        text.push_str("\n\n/route <площадка> recipe <файл> <ключ> да — перенести рецепт");
        text
    }

    /// Включить или выключить правило расписания.
    fn bot_rule_toggle(&mut self, phone: &str, index: usize, enabled: bool) -> String {
        let owned = Self::bot_rule_positions(&self.rules, phone);
        let Some(&position) = owned.get(index) else {
            return "Правила с таким номером нет".into();
        };
        let name = self.rules[position].name.clone();
        if self.rules[position].enabled == enabled {
            return format!(
                "Правило «{name}» уже {}",
                if enabled { "включено" } else { "выключено" }
            );
        }
        self.rules[position].enabled = enabled;
        if let Err(error) = calendar::save(&self.rules) {
            self.rules[position].enabled = !enabled;
            return format!("Расписание не сохранено • {error}");
        }
        format!(
            "Правило «{name}» {}",
            if enabled { "включено" } else { "выключено" }
        )
    }

    /// Позиции планов привязанного телефона.
    fn bot_plan_positions(&self, phone: &str) -> Vec<usize> {
        self.plan_rules
            .iter()
            .enumerate()
            .filter(|(_, rule)| {
                rule.template
                    .as_ref()
                    .is_some_and(|job| job.phone == phone)
            })
            .map(|(position, _)| position)
            .collect()
    }

    /// Планы сессий ленты и сегодняшние запуски.
    fn bot_plans(&self, phone: &str) -> String {
        let owned = self.bot_plan_positions(phone);
        if owned.is_empty() {
            return "Планов сессий нет".into();
        }
        let mut text = String::from("Планы сессий ленты");
        let mut rules = Vec::new();
        for (number, &position) in owned.iter().enumerate() {
            let rule = &self.plan_rules[position];
            let platform = rule
                .template
                .as_ref()
                .and_then(|job| job.feed.as_ref())
                .map(|feed| feed.platform.title())
                .unwrap_or("Лента");
            text.push_str(&format!(
                "\n{}. {} · {platform} · {} · {}-{} мин · {} · {}",
                number + 1,
                short(&rule.name, 60),
                rule.window,
                rule.minutes_min,
                rule.minutes_max,
                calendar::days_text(&rule.days),
                if rule.enabled {
                    "включён"
                } else {
                    "выключен"
                }
            ));
            rules.push(rule.clone());
        }
        let slots = calendar::day_plan(chrono::Local::now().date_naive(), &rules);
        if !slots.is_empty() {
            text.push_str("\n\nСегодня");
            for slot in slots {
                text.push_str(&format!(
                    "\n• {} · {} мин · {}",
                    jobs::display_time(slot.at),
                    (slot.seconds / 60).max(1),
                    short(&slot.name, 60)
                ));
            }
        }
        text.push_str("\n\n/plan on N и /plan off N — включить и выключить");
        text
    }

    /// Новый план сессий ленты для привязанного телефона.
    fn bot_plan_add(
        &mut self,
        phone: &str,
        platform: &str,
        window: &str,
        minutes: &str,
        days: &str,
        name: &str,
    ) -> String {
        let Some(platform) = feed_platform(platform) else {
            return "Площадка ленты: tiktok, shorts или reels".into();
        };
        let Some(row) = self
            .rows
            .iter()
            .find(|row| row.identity.as_deref() == Some(phone))
        else {
            return "Телефон не найден среди подключённых".into();
        };
        if !row.ready || !row.capabilities.feed {
            return "Телефон не на связи или не поддерживает ленту".into();
        }
        let model = if row.model.trim().is_empty() {
            "Телефон".to_owned()
        } else {
            row.model.clone()
        };
        if let Err(error) = calendar::parse_window(window) {
            return error;
        }
        let (low, high) =
            match calendar::parse_minutes(&serde_json::Value::String(minutes.to_owned())) {
                Ok(bounds) => bounds,
                Err(error) => return error,
            };
        let Some(days) = Self::bot_days(days) else {
            return "Дни: пн вт ср чт пт сб вс, все, будни или выходные".into();
        };
        let name = if name.trim().is_empty() {
            format!("{} · {}", platform.title(), calendar::days_text(&days))
        } else {
            name.trim().to_owned()
        };
        let id = self
            .plan_rules
            .iter()
            .map(|rule| rule.id)
            .max()
            .unwrap_or(jobs::now())
            + 1;
        let interests = self
            .preferences
            .interests
            .get(phone)
            .cloned()
            .unwrap_or_default();
        self.plan_rules.push(calendar::PlanRule {
            id,
            name: name.clone(),
            days,
            window: window.to_owned(),
            minutes_min: low,
            minutes_max: high,
            enabled: true,
            created: jobs::now(),
            template: Some(Job {
                phone: phone.to_owned(),
                model,
                path: String::new(),
                at: 0,
                status: Status::Waiting,
                scenario: None,
                caption: String::new(),
                repeat_minutes: 0,
                rule_id: None,
                feed: Some(feed::Config {
                    platform,
                    minutes: 1,
                    preferences: interests,
                    lock_after: true,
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
            }),
        });
        if let Err(error) = calendar::plan_save(&self.plan_rules) {
            self.plan_rules.pop();
            return format!("План не сохранён • {error}");
        }
        format!(
            "План «{name}» добавлен · окно {window} · {low}-{high} мин · {}",
            calendar::days_text(&days)
        )
    }

    /// Включить или выключить план сессий.
    fn bot_plan_toggle(&mut self, phone: &str, index: usize, enabled: bool) -> String {
        let owned = self.bot_plan_positions(phone);
        let Some(&position) = owned.get(index) else {
            return "Плана с таким номером нет".into();
        };
        let name = self.plan_rules[position].name.clone();
        if self.plan_rules[position].enabled == enabled {
            return format!(
                "План «{name}» уже {}",
                if enabled { "включён" } else { "выключен" }
            );
        }
        self.plan_rules[position].enabled = enabled;
        if let Err(error) = calendar::plan_save(&self.plan_rules) {
            self.plan_rules[position].enabled = !enabled;
            return format!("План не сохранён • {error}");
        }
        format!(
            "План «{name}» {}",
            if enabled { "включён" } else { "выключен" }
        )
    }

    /// Удалить план сессий: только с подтверждением.
    fn bot_plan_delete(&mut self, phone: &str, index: usize, confirmed: bool) -> String {
        let owned = self.bot_plan_positions(phone);
        let Some(&position) = owned.get(index) else {
            return "Плана с таким номером нет".into();
        };
        let name = self.plan_rules[position].name.clone();
        if !confirmed {
            return format!(
                "План «{name}» будет удалён. Повторите: /plan delete {} да",
                index + 1
            );
        }
        let removed = self.plan_rules.remove(position);
        if let Err(error) = calendar::plan_save(&self.plan_rules) {
            self.plan_rules.insert(position, removed);
            return format!("План не удалён • {error}");
        }
        format!("План «{name}» удалён")
    }

    /// Профили программы: открытый и тот, что откроется следующим.
    fn bot_profiles(&mut self) -> String {
        self.refresh_profiles();
        if self.backup_profiles.is_empty() {
            return if self.backup_notice.is_empty() {
                "Профили недоступны".into()
            } else {
                self.backup_notice.clone()
            };
        }
        let mut text = String::from("Профили программы");
        for (index, profile) in self.backup_profiles.iter().enumerate() {
            let mut marks = Vec::new();
            if profile.id == self.profile_current {
                marks.push("открыт");
            }
            if profile.id == self.profile_next {
                marks.push("следующий");
            }
            let tail = if marks.is_empty() {
                String::new()
            } else {
                format!(" · {}", marks.join(" · "))
            };
            text.push_str(&format!(
                "\n{}. {}{tail}",
                index + 1,
                short(&profile.label, 60)
            ));
        }
        text.push_str("\n\n/profile next N да — открыть профиль при следующем запуске");
        text
    }

    /// Выбрать профиль для следующего запуска: только с подтверждением.
    fn bot_profile_next(&mut self, index: usize, confirmed: bool) -> String {
        self.refresh_profiles();
        let Some(profile) = self.backup_profiles.get(index).cloned() else {
            return "Профиля с таким номером нет".into();
        };
        if !confirmed {
            return format!(
                "Профиль «{}» откроется при следующем запуске. Повторите: /profile next {} да",
                profile.label,
                index + 1
            );
        }
        self.profile_selected = profile.id;
        self.set_next_profile();
        self.backup_notice.clone()
    }

    /// Изменить настройку программы. None — настройка не из этого списка.
    fn bot_set(&mut self, name: &str, value: bool) -> Option<String> {
        let reply = match name {
            "очередь" | "queue" => {
                let before = self.notice.clone();
                self.set_queue_pause(!value);
                if self.notice != before {
                    self.notice.clone()
                } else if self.preferences.queue_paused {
                    "Пауза очереди включена: задания остаются в очереди".into()
                } else {
                    "Пауза очереди снята".into()
                }
            }
            "автозапуск" | "autostart" => {
                let available = std::env::current_exe()
                    .ok()
                    .and_then(|path| path.file_name().map(|name| name.to_os_string()))
                    .and_then(|name| name.into_string().ok())
                    .is_some_and(|name| name.eq_ignore_ascii_case("PhoneHubUsb.exe"));
                if !available {
                    return Some("Автозапуск доступен только у собранного PhoneHubUsb.exe".into());
                }
                let notice = crate::autostart::set(value).unwrap_or_else(|error| error);
                self.autostart_on = crate::autostart::is_on();
                self.autostart_check = Some(Instant::now());
                format!(
                    "Автозапуск: {} · {notice}",
                    if self.autostart_on {
                        "включён"
                    } else {
                        "выключен"
                    }
                )
            }
            "переподключение" | "автоподключение" | "reconnect" => {
                let previous = (self.preferences.reconnect, self.auto_connect);
                self.preferences.reconnect = value;
                self.auto_connect = value;
                if let Err(error) = self.save_preferences() {
                    self.preferences.reconnect = previous.0;
                    self.auto_connect = previous.1;
                    return Some(format!("Настройка не сохранена • {error}"));
                }
                format!(
                    "Перевод устройств в AOA: {}",
                    if value { "включён" } else { "выключен" }
                )
            }
            "анализ" | "analysis" => {
                if value {
                    self.enable_vision_analysis();
                } else {
                    self.disable_vision_analysis();
                }
                self.api_result.clone()
            }
            _ => return None,
        };
        Some(reply)
    }

    /// Имя или группа телефона: пустое значение очищает.
    fn bot_label(&mut self, phone: &str, group: bool, text: &str) -> String {
        let text: String = text.trim().chars().take(48).collect();
        let title = if group { "Группа" } else { "Имя" };
        let previous = {
            let field = if group {
                &mut self.preferences.groups
            } else {
                &mut self.preferences.aliases
            };
            if text.is_empty() {
                field.remove(phone)
            } else {
                field.insert(phone.to_owned(), text.clone())
            }
        };
        if let Err(error) = self.save_preferences() {
            let field = if group {
                &mut self.preferences.groups
            } else {
                &mut self.preferences.aliases
            };
            match previous {
                Some(previous) => {
                    field.insert(phone.to_owned(), previous);
                }
                None => {
                    field.remove(phone);
                }
            }
            return format!("{title} не сохранено • {error}");
        }
        if text.is_empty() {
            format!("{title} телефона очищено")
        } else {
            format!("{title} телефона: {text}")
        }
    }

    /// Подключение телефонов по сети.
    fn bot_network(&mut self, phone: &str, command: NetworkCommand) -> String {
        match command {
            NetworkCommand::Status => {
                let address = self
                    .network
                    .address()
                    .map(|address| address.to_string())
                    .unwrap_or_default();
                format!(
                    "Сеть: {} · адрес: {} · привязано телефонов: {}",
                    if self.network.running() {
                        "запущена"
                    } else {
                        "остановлена"
                    },
                    if address.is_empty() {
                        "не задан"
                    } else {
                        &address
                    },
                    self.network.phones().len()
                )
            }
            NetworkCommand::Start(address) => {
                let address = address.trim();
                if address.is_empty() {
                    return "Укажите адрес: /network start 192.168.1.10:8443".into();
                }
                if self.network.running() {
                    return "Сеть уже запущена".into();
                }
                let parsed = address
                    .parse::<std::net::SocketAddr>()
                    .map_err(std::io::Error::other);
                match parsed.and_then(|address| self.network.start(address)) {
                    Ok(()) => {
                        self.network_address = address.to_owned();
                        self.preferences.network_enabled = true;
                        let _ = self.save_preferences();
                        self.refresh();
                        "Сеть запущена. Привяжите телефон по USB: /network pair".into()
                    }
                    Err(error) => format!("Сеть не запустилась • {error}"),
                }
            }
            NetworkCommand::Stop => {
                self.network.stop();
                self.preferences.network_enabled = false;
                let _ = self.save_preferences();
                "Сеть остановлена".into()
            }
            NetworkCommand::Pair => {
                let Some(row) = self
                    .rows
                    .iter()
                    .find(|row| row.identity.as_deref() == Some(phone))
                else {
                    return "Телефон не найден среди подключённых".into();
                };
                if !row.ready || !row.phone.aoa {
                    return "Для привязки нужен телефон на связи по USB".into();
                }
                if !self.network.running() {
                    return "Сначала запустите сеть: /network start <адрес>".into();
                }
                self.bot_device(phone, "Привязка по сети", "pair-network", None, Need::Ready)
            }
            NetworkCommand::Forget => {
                let Some(row) = self
                    .rows
                    .iter()
                    .find(|row| row.identity.as_deref() == Some(phone))
                else {
                    return "Телефон не найден среди подключённых".into();
                };
                let key = row.phone.key.clone();
                match self.network.forget(&key) {
                    Ok(()) => {
                        self.refresh();
                        "Сетевая привязка снята".into()
                    }
                    Err(error) => format!("Не удалось снять привязку • {error}"),
                }
            }
        }
    }

    /// Правило папки с видео: показать, включить, выключить или задать.
    fn bot_watch(&mut self, phone: &str, command: WatchCommand) -> String {
        match command {
            WatchCommand::Show => {
                let Some(rule) = self.preferences.watch.get(phone) else {
                    return "Правило папки ещё не задано: /watch set <папка>".into();
                };
                let targets = rule
                    .targets
                    .iter()
                    .map(|platform| platform.detail().0)
                    .collect::<Vec<_>>()
                    .join(", ");
                format!(
                    "Правило папки\n• Папка: {}\n• Проверка: {}\n• Площадки: {}\n• Режим: {}\n• Аудитория Shorts: {}",
                    short(&rule.folder, 200),
                    if rule.enabled {
                        "включена"
                    } else {
                        "выключена"
                    },
                    if targets.is_empty() {
                        "не выбраны"
                    } else {
                        &targets
                    },
                    if rule.publish {
                        "автопубликация"
                    } else {
                        "пробный проход"
                    },
                    match rule.audience {
                        Some(true) => "для детей",
                        Some(false) => "не для детей",
                        None => "не выбрана",
                    }
                )
            }
            WatchCommand::On | WatchCommand::Off => {
                let Some(mut rule) = self.preferences.watch.get(phone).cloned() else {
                    return "Правило папки ещё не задано: /watch set <папка>".into();
                };
                rule.enabled = matches!(command, WatchCommand::On);
                let enabled = rule.enabled;
                match self.save_watch_rule(phone, rule) {
                    Ok(()) => format!(
                        "Проверка папки {}",
                        if enabled { "включена" } else { "выключена" }
                    ),
                    Err(error) => format!("Правило не сохранено • {error}"),
                }
            }
            WatchCommand::Set {
                folder,
                targets,
                publish,
                audience,
            } => {
                let mut chosen = BTreeSet::new();
                for target in &targets {
                    match posting_platform(target) {
                        Some(platform) => {
                            chosen.insert(platform);
                        }
                        None => {
                            return "Площадка: tiktok, reels, shorts, facebook или threads".into();
                        }
                    }
                }
                if chosen.is_empty() {
                    chosen.insert(posting::Platform::TikTok);
                }
                let model = self
                    .rows
                    .iter()
                    .find(|row| row.identity.as_deref() == Some(phone))
                    .map(|row| row.model.clone())
                    .filter(|model| !model.trim().is_empty())
                    .unwrap_or_else(|| "Телефон".into());
                let rule = watch::Rule {
                    folder: folder.trim().trim_matches('"').to_owned(),
                    model,
                    enabled: true,
                    publish,
                    targets: chosen,
                    audience,
                };
                match self.save_watch_rule(phone, rule) {
                    Ok(()) => format!(
                        "Правило папки сохранено · {} · {}",
                        short(folder.trim().trim_matches('"'), 200),
                        if publish {
                            "автопубликация"
                        } else {
                            "пробный проход"
                        }
                    ),
                    Err(error) => format!("Правило не сохранено • {error}"),
                }
            }
        }
    }

    /// Сводка разбора ленты за несколько дней.
    fn bot_summary(&self, phone: &str, days: u64) -> String {
        let since = jobs::now().saturating_sub(days * 86400);
        let report = match content::Store::profile()
            .and_then(|store| store.summary(Some(phone), since))
        {
            Ok(report) => report,
            Err(error) => return format!("Разбор ленты недоступен • {error}"),
        };
        let mut text = format!(
            "Разбор ленты за {days} дн.\n• Разобрано: {}\n• Ожидают: {}",
            report.complete, report.pending
        );
        if let Some(problem) = &report.problem {
            text.push_str(&format!("\n• Проблема: {}", short(problem, 200)));
        }
        if !report.categories.is_empty() {
            let categories = report
                .categories
                .iter()
                .take(12)
                .map(|(category, count)| format!("{} {count}", short(category, 40)))
                .collect::<Vec<_>>()
                .join(", ");
            text.push_str(&format!("\n• Категории: {categories}"));
        }
        for (index, clip) in report.recent.iter().take(10).enumerate() {
            let mut line = format!(
                "\n{}. {} · {} · {}",
                index + 1,
                clip.platform.title(),
                jobs::display_time(clip.at),
                short(&clip.result.topic, 80)
            );
            if clip.result.sponsored == Some(true) {
                line.push_str(" · реклама");
            }
            if !clip.result.language.is_empty() {
                line.push_str(&format!(" · {}", short(&clip.result.language, 20)));
            }
            if !clip.result.onscreen.is_empty() {
                line.push_str(&format!("\n   {}", short(&clip.result.onscreen, 140)));
            }
            text.push_str(&line);
        }
        short(&text, 3600)
    }

    /// Разобрать накопленные кадры: итог придёт отдельным сообщением.
    fn bot_analyze(&mut self) -> String {
        if self.analysis_pending.is_some() {
            return "Разбор кадров уже идёт".into();
        }
        let settings = self.vision_settings.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        self.analysis_pending = Some(rx);
        std::thread::spawn(move || {
            let result = content::analyze_pending(&settings, Some(50)).map(|report| {
                let mut text = format!(
                    "Разобрано кадров: {} · сбоев: {} · осталось: {}",
                    report.processed, report.failed, report.remaining
                );
                if let Some(problem) = report.problem {
                    text.push_str(&format!("\n{problem}"));
                }
                text
            });
            let _ = tx.send(result);
        });
        "Разбираю накопленные кадры…".into()
    }

    /// Выгрузить снимки статистики аккаунтов в новый файл CSV.
    fn bot_stats_export(&self, phone: &str, path: &str, days: u64) -> String {
        let since = jobs::now().saturating_sub(days * 86400);
        let rows: Vec<(&str, &analytics::Snapshot)> = self
            .jobs
            .iter()
            .filter(|job| job.phone == phone)
            .filter_map(|job| {
                job.snapshot
                    .as_ref()
                    .map(|shot| (self.alias_for(&job.phone, &job.model), shot))
            })
            .filter(|(_, shot)| shot.timestamp >= since && shot.post.is_none())
            .collect();
        if rows.is_empty() {
            return "За выбранный период снимков ещё нет".into();
        }
        let filename = Path::new(path.trim().trim_matches('"'));
        if !filename
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("csv"))
        {
            return "Укажите новый файл с расширением .csv".into();
        }
        match analytics::export(filename, &rows) {
            Ok(()) => format!(
                "Отчёт сохранён • {} · снимков {}",
                filename.display(),
                rows.len()
            ),
            Err(error) => format!("Экспорт не выполнен • {error}"),
        }
    }

    /// Сохранить ссылку в подборку.
    fn bot_link(&mut self, address: &str, note: &str) -> String {
        if !self.library_available {
            return "Подборка ссылок недоступна".into();
        }
        let mut next = self.library.clone();
        match library::insert(&mut next, address, note, "ПК", jobs::now()) {
            Err(error) => error,
            Ok(false) => "Ссылка уже в подборке".into(),
            Ok(true) => match library::save(&next) {
                Ok(()) => {
                    self.library = next;
                    "Ссылка сохранена".into()
                }
                Err(error) => format!("Подборка не сохранена • {error}"),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn step_specs_become_route_steps() {
        let tiktok = posting::Platform::TikTok;
        let package = "com.zhiliaoapp.musically".to_owned();
        assert!(matches!(
            parse_step(tiktok, "wait 1500"),
            Ok(scenario::Step::Wait { ms: 1500 })
        ));
        assert!(matches!(
            parse_step(tiktok, "open"),
            Ok(scenario::Step::Open { package: target }) if target == package
        ));
        assert!(matches!(
            parse_step(tiktok, "back"),
            Ok(scenario::Step::Back)
        ));
        match parse_step(tiktok, "click text Создать ролик") {
            Ok(scenario::Step::Click { selector }) => {
                assert_eq!(selector.package, package);
                assert_eq!(selector.text.as_deref(), Some("Создать ролик"));
                assert!(selector.id.is_none());
            }
            other => panic!("{other:?}"),
        }
        match parse_step(tiktok, "wait_for id ipv 5000") {
            Ok(scenario::Step::WaitFor {
                selector,
                timeout_ms,
            }) => {
                assert_eq!(selector.id.as_deref(), Some("ipv"));
                assert_eq!(timeout_ms, 5000);
            }
            other => panic!("{other:?}"),
        }
        match parse_step(tiktok, "wait_for text Далее") {
            Ok(scenario::Step::WaitFor {
                selector,
                timeout_ms,
            }) => {
                assert_eq!(selector.text.as_deref(), Some("Далее"));
                assert_eq!(timeout_ms, 8000);
            }
            other => panic!("{other:?}"),
        }
        match parse_step(tiktok, "tap 500 800") {
            Ok(scenario::Step::Tap {
                x: 500,
                y: 800,
                timeout_ms: 8000,
                ..
            }) => {}
            other => panic!("{other:?}"),
        }
        match parse_step(tiktok, "swipe 5000 8000 5000 2000") {
            Ok(scenario::Step::Swipe {
                from: [5000, 8000],
                to: [5000, 2000],
            }) => {}
            other => panic!("{other:?}"),
        }
        assert!(parse_step(tiktok, "wait").is_err());
        assert!(parse_step(tiktok, "click").is_err());
        assert!(parse_step(tiktok, "click color red").is_err());
        assert!(parse_step(tiktok, "click id ipv лишнее").is_err());
        assert!(parse_step(tiktok, "publish").is_err());
    }

    #[test]
    fn probe_answers_are_shaped_for_the_owner() {
        assert_eq!(probe_text("Экран включён", None, "OK"), "Экран включён");
        assert_eq!(
            probe_text("Экран включён", None, "Ошибка команды • связи нет"),
            "Ошибка команды • связи нет"
        );
        assert_eq!(
            probe_text(
                "Дерево элементов",
                Some("tree"),
                "Ошибка команды • java.lang.IllegalStateException: Экран выключен"
            ),
            "Ошибка команды • java.lang.IllegalStateException: Экран выключен\nСначала включите экран: /wake и /unlock"
        );
        let state = probe_text(
            "Состояние экрана",
            Some("state"),
            r#"{"screen":true,"locked":false,"package":"com.miui.home"}"#,
        );
        assert!(state.starts_with("Состояние экрана\n"));
        assert!(state.contains("• screen: true"));
        assert!(state.contains("• locked: false"));
        assert!(state.contains("• package: com.miui.home"));
        assert_eq!(
            probe_text(
                "Файлы на телефоне",
                Some("files"),
                r#"[{"name":"clip.mp4","size":2048}]"#
            ),
            "Файлы на телефоне\n• clip.mp4 · 2 КБ"
        );
        assert_eq!(
            probe_text("Файлы на телефоне", Some("files"), "[]"),
            "Файлы на телефоне\nВ папке Download/PhoneHub файлов нет"
        );
        assert_eq!(
            probe_text(
                "Дерево элементов",
                Some("tree"),
                r#"[{"package":"com.miui.home","id":"icon","text":"TikTok","clickable":true},{"package":"com.miui.home","id":"","text":"","clickable":false}]"#
            ),
            "Дерево элементов\nУзлов: 2\n• TikTok · id icon"
        );
    }
}
