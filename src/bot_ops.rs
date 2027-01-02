//! Команды бота, повторяющие возможности программы: телефоны, лента, проверка
//! маршрута, замеры, маршруты, резервные копии, правила, настройки и журнал.
//! Разбор команд — в `bot.rs`, здесь — исполнение на стороне программы.
//! Модель не участвует: ответы собираются из состояния окна и очереди.

use crate::bot::{Command, Settings};
use crate::jobs::{self, Job, Status};
use crate::scenario::{self, Selector, Step};
use crate::{analytics, calendar, feed, posting};

/// Площадка ленты по названию: латиницей или по-русски.
pub fn feed_platform(value: &str) -> Option<feed::Platform> {
    match value.trim().to_lowercase().as_str() {
        "tiktok" | "тикток" => Some(feed::Platform::TikTok),
        "shorts" | "youtube" | "ютуб" => Some(feed::Platform::Shorts),
        "reels" | "instagram" | "инстаграм" => Some(feed::Platform::Reels),
        _ => None,
    }
}

/// Площадка публикации по названию.
pub fn posting_platform(value: &str) -> Option<posting::Platform> {
    match value.trim().to_lowercase().as_str() {
        "tiktok" | "тикток" => Some(posting::Platform::TikTok),
        "reels" | "instagram" | "инстаграм" => Some(posting::Platform::Reels),
        "shorts" | "youtube" | "ютуб" => Some(posting::Platform::Shorts),
        "facebook" | "фейсбук" => Some(posting::Platform::Facebook),
        "threads" | "тредс" => Some(posting::Platform::Threads),
        _ => None,
    }
}

/// Название площадки, которое понимает разбор команд.
pub fn platform_key(platform: posting::Platform) -> &'static str {
    match platform {
        posting::Platform::TikTok => "tiktok",
        posting::Platform::Reels => "reels",
        posting::Platform::Shorts => "shorts",
        posting::Platform::Facebook => "facebook",
        posting::Platform::Threads => "threads",
    }
}

/// Обрезать подпись до безопасной длины: сообщение Telegram ограничено.
pub(crate) fn short(text: &str, limit: usize) -> String {
    let trimmed = text.trim();
    let mut out: String = trimmed.chars().take(limit).collect();
    if trimmed.chars().count() > limit {
        out.push('…');
    }
    out
}

/// Селектор шага словами: самый точный из заданных признаков.
pub fn selector_line(selector: &Selector) -> String {
    if let Some(id) = &selector.id {
        return format!("id {id}");
    }
    if let Some(text) = &selector.text {
        return format!("текст «{}»", short(text, 60));
    }
    if let Some(text) = &selector.description {
        return format!("описание «{}»", short(text, 60));
    }
    if let Some(text) = &selector.contains {
        return format!("содержит «{}»", short(text, 60));
    }
    if let Some(text) = &selector.description_contains {
        return format!("описание содержит «{}»", short(text, 60));
    }
    if let Some(text) = &selector.class_contains {
        return format!("класс {text}");
    }
    if selector.clickable == Some(true) {
        return "нажимаемый".into();
    }
    "любой".into()
}

/// Шаг маршрута одной строкой: номер, операция и цель.
pub fn step_line(index: usize, step: &Step) -> String {
    let detail = match step {
        Step::Open { package } | Step::WaitForApp { package, .. } | Step::CaptionIn { package } => {
            package.clone()
        }
        Step::Share { package } => package.clone().unwrap_or_else(|| "выбор приложения".into()),
        Step::Click { selector } | Step::WaitFor { selector, .. } => selector_line(selector),
        Step::FindAny {
            selectors, action, ..
        } => {
            let labels: Vec<String> = selectors.iter().take(3).map(selector_line).collect();
            format!("{action:?} · {}", labels.join(" | "))
        }
        Step::AdvanceEditor { next, .. } => {
            let labels: Vec<String> = next.iter().take(2).map(selector_line).collect();
            format!("далее · {}", labels.join(" | "))
        }
        Step::FillField {
            selectors, field, ..
        } => {
            let labels: Vec<String> = selectors.iter().take(2).map(selector_line).collect();
            format!("{field:?} · {}", labels.join(" | "))
        }
        Step::SelectMedia { package, .. } => package.clone(),
        Step::SetAudience { .. } => "аудитория YouTube".into(),
        Step::Cover { .. } => "обложка".into(),
        Step::PublishAny { targets, .. } => {
            targets.first().map(selector_line).unwrap_or_default()
        }
        Step::Publish { target, .. } => selector_line(target),
        Step::TextIn { package, value } => format!("{package} · «{}»", short(value, 40)),
        Step::Text { value } => format!("«{}»", short(value, 40)),
        Step::Tap { x, y, .. } => format!("{x},{y}"),
        Step::Swipe { from, to } => format!("{},{} → {},{}", from[0], from[1], to[0], to[1]),
        Step::Wait { ms } => format!("{ms} мс"),
        _ => String::new(),
    };
    let operation = scenario::step_operation(step);
    if detail.is_empty() {
        format!("{index}. {operation}")
    } else {
        format!("{index}. {operation} · {}", short(&detail, 140))
    }
}

/// Все шаги маршрута строками.
pub fn route_lines(route: &scenario::Scenario) -> Vec<String> {
    route
        .steps
        .iter()
        .enumerate()
        .map(|(index, step)| step_line(index + 1, step))
        .collect()
}

impl crate::Hub {
    /// Команды бота, повторяющие возможности программы.
    pub(crate) fn bot_ops(&mut self, settings: &Settings, command: Command) -> String {
        let phone = settings.phone.clone().unwrap_or_default();
        if phone.trim().is_empty() {
            return "В настройках PhoneHub не привязан телефон".into();
        }
        match command {
            Command::Phones => self.bot_phones(),
            Command::Feed {
                platform,
                minutes,
                human,
                background,
                vision,
                open_app,
                recover,
            } => self.bot_feed(
                &phone,
                &platform,
                minutes,
                human,
                background,
                vision,
                open_app,
                recover,
            ),
            Command::Check { platform, route } => {
                self.bot_check(&phone, &platform, route.as_deref())
            }
            Command::Measure { platform, period } => {
                self.bot_measure(&phone, &platform, period.as_deref())
            }
            Command::Routes => self.bot_routes(),
            Command::Route(platform) => self.bot_route(&platform),
            Command::Rollback {
                platform,
                confirmed,
            } => self.bot_rollback(&platform, confirmed),
            Command::Backup(folder) => self.bot_backup(folder.as_deref()),
            Command::Backups(folder) => self.bot_backups(folder.as_deref()),
            Command::Restore { index, confirmed } => self.bot_restore(index, confirmed),
            Command::Rules => self.bot_rules(&phone),
            Command::RuleAdd {
                kind,
                platform,
                minutes,
                time,
                days,
                name,
            } => self.bot_rule_add(&phone, &kind, &platform, minutes, &time, &days, &name),
            Command::RuleDelete { index, confirmed } => {
                self.bot_rule_delete(&phone, index, confirmed)
            }
            Command::Settings => self.bot_settings(settings),
            Command::Journal(limit) => self.bot_journal(limit),
            other => match crate::bot_more::bot_more(self, settings, other) {
                Some(reply) => reply,
                None => "Команда не поддерживается".into(),
            },
        }
    }

    /// Телефоны программы: связь, модель и пауза.
    fn bot_phones(&self) -> String {
        if self.rows.is_empty() {
            return "Телефоны не найдены".into();
        }
        let mut text = String::from("Телефоны");
        for row in &self.rows {
            let identity = row.identity.clone().unwrap_or_else(|| "не опознан".into());
            let link = if !row.ready {
                "не на связи"
            } else if row.via_network {
                "на связи · сеть"
            } else {
                "на связи · USB"
            };
            let paused = if self.preferences.paused_phones.contains(&identity) {
                " · пауза"
            } else {
                ""
            };
            let model = if row.model.trim().is_empty() {
                "Телефон"
            } else {
                row.model.as_str()
            };
            text.push_str(&format!("\n• {identity} · {model} · {link}{paused}"));
        }
        text
    }

    /// Модель телефона для задания: без строки телефон не найден.
    fn bot_model(&self, phone: &str) -> Option<String> {
        let row = self
            .rows
            .iter()
            .find(|row| row.identity.as_deref() == Some(phone))?;
        Some(if row.model.trim().is_empty() {
            "Телефон".to_owned()
        } else {
            row.model.clone()
        })
    }

    /// Поставить задание в очередь и сохранить её.
    fn bot_enqueue(&mut self, job: Job, title: &str) -> String {
        self.jobs.push(job);
        if !self.save_jobs() {
            self.jobs.pop();
            return "Не удалось сохранить очередь PhoneHub".into();
        }
        format!("{title} · в очереди #{}", self.jobs.len())
    }

    /// Задание ленты на привязанном телефоне.
    fn feed_job(
        &self,
        phone: &str,
        platform: &str,
        minutes: u32,
        human: bool,
        background: bool,
        vision: bool,
        open_app: bool,
        recover: bool,
    ) -> Result<Job, String> {
        let platform = feed_platform(platform)
            .ok_or_else(|| "Площадка ленты: tiktok, shorts или reels".to_owned())?;
        let model = self
            .bot_model(phone)
            .ok_or_else(|| "Телефон не найден среди подключённых".to_owned())?;
        let mut interests = self
            .preferences
            .interests
            .get(phone)
            .cloned()
            .unwrap_or_default();
        interests.behavior.human = human;
        Ok(Job {
            phone: phone.to_owned(),
            model,
            path: String::new(),
            at: jobs::now(),
            status: Status::Waiting,
            scenario: None,
            caption: String::new(),
            repeat_minutes: 0,
            rule_id: None,
            feed: Some(feed::Config {
                platform,
                minutes,
                preferences: interests,
                lock_after: false,
                open_app,
                recover,
                vision,
                background,
            }),
            feed_report: None,
            publication: None,
            result: None,
            analytics: None,
            snapshot: None,
        })
    }

    /// Задание пробного прогона маршрута площадки.
    fn check_job(&self, phone: &str, platform: &str, route: Option<&str>) -> Result<Job, String> {
        let platform = posting_platform(platform)
            .ok_or_else(|| "Площадка: tiktok, reels, shorts, facebook или threads".to_owned())?;
        let model = self
            .bot_model(phone)
            .ok_or_else(|| "Телефон не найден среди подключённых".to_owned())?;
        let name = platform.detail().0;
        let route = match route {
            Some(reference) => scenario::load_ref(reference)
                .map_err(|error| format!("Маршрут {reference} • {error}"))?,
            None => posting::load_check_route(&self.preferences.routes, platform)
                .map_err(|error| format!("{name} • {error}"))?,
        };
        posting::validate_route(&route, platform, posting::Mode::Check)
            .map_err(|error| format!("{name} • {error}"))?;
        Ok(Job {
            phone: phone.to_owned(),
            model,
            path: String::new(),
            at: jobs::now(),
            status: Status::Waiting,
            scenario: Some(route),
            caption: posting::CHECK_CAPTION.into(),
            repeat_minutes: 0,
            rule_id: None,
            feed: None,
            feed_report: None,
            publication: Some(posting::check_plan(platform)),
            result: None,
            analytics: None,
            snapshot: None,
        })
    }

    /// Задание замера статистики: период как на экране или заданный.
    fn measure_job(&self, phone: &str, platform: &str, period: Option<&str>) -> Result<Job, String> {
        let platform = posting_platform(platform)
            .ok_or_else(|| "Площадка: tiktok, reels, shorts, facebook или threads".to_owned())?;
        let model = self
            .bot_model(phone)
            .ok_or_else(|| "Телефон не найден среди подключённых".to_owned())?;
        let period = match period.map(str::trim).filter(|text| !text.is_empty()) {
            Some(text) => {
                if analytics::StatsPeriod::parse(text).is_none() {
                    return Err("Период: вчера, неделя, месяц, год или дата ДД.ММ.ГГГГ".into());
                }
                Some(text.to_owned())
            }
            None => None,
        };
        Ok(Job {
            phone: phone.to_owned(),
            model,
            path: String::new(),
            at: jobs::now(),
            status: Status::Waiting,
            scenario: None,
            caption: String::new(),
            repeat_minutes: 0,
            rule_id: None,
            feed: None,
            feed_report: None,
            publication: None,
            result: None,
            analytics: Some(analytics::Config {
                platform,
                open_dashboard: true,
                expected_account: String::new(),
                expected_post: None,
                period,
            }),
            snapshot: None,
        })
    }

    /// Сессия ленты на привязанном телефоне.
    #[allow(clippy::too_many_arguments)]
    fn bot_feed(
        &mut self,
        phone: &str,
        platform: &str,
        minutes: u32,
        human: bool,
        background: bool,
        vision: bool,
        open_app: bool,
        recover: bool,
    ) -> String {
        if !self.jobs_available {
            return "Очередь заданий недоступна".into();
        }
        let job = match self.feed_job(
            phone, platform, minutes, human, background, vision, open_app, recover,
        ) {
            Ok(job) => job,
            Err(error) => return error,
        };
        let title = match feed_platform(platform) {
            Some(platform) => format!("Лента {} на {} мин", platform.title(), minutes),
            None => "Лента".into(),
        };
        self.bot_enqueue(job, &title)
    }

    /// Пробный прогон маршрута площадки до кнопки публикации.
    fn bot_check(&mut self, phone: &str, platform: &str, route: Option<&str>) -> String {
        if !self.jobs_available {
            return "Очередь заданий недоступна".into();
        }
        let job = match self.check_job(phone, platform, route) {
            Ok(job) => job,
            Err(error) => return error,
        };
        let title = match posting_platform(platform) {
            Some(platform) => format!("Проверка маршрута {}", platform.detail().0),
            None => "Проверка маршрута".into(),
        };
        self.bot_enqueue(job, &title)
    }

    /// Снять статистику площадки.
    fn bot_measure(&mut self, phone: &str, platform: &str, period: Option<&str>) -> String {
        if !self.jobs_available {
            return "Очередь заданий недоступна".into();
        }
        let job = match self.measure_job(phone, platform, period) {
            Ok(job) => job,
            Err(error) => return error,
        };
        let title = match posting_platform(platform) {
            Some(platform) => format!("Замер {}", platform.detail().0),
            None => "Замер".into(),
        };
        self.bot_enqueue(job, &title)
    }
    /// Ссылка на маршрут площадки: ревизия владельца или встроенный.
    pub(crate) fn bot_route_reference(&self, platform: posting::Platform) -> String {
        self.preferences
            .routes
            .get(&platform)
            .cloned()
            .unwrap_or_else(|| platform.default_route().to_owned())
    }

    /// Маршруты всех площадок: имя, ссылка и число шагов.
    fn bot_routes(&self) -> String {
        let mut text = String::from("Маршруты площадок");
        for platform in posting::PLATFORMS {
            let reference = self.bot_route_reference(platform);
            match scenario::load_ref(&reference) {
                Ok(route) => text.push_str(&format!(
                    "\n• {} · {reference} · {} шагов · {}",
                    platform.detail().0,
                    route.steps.len(),
                    short(&route.name, 60)
                )),
                Err(error) => text.push_str(&format!(
                    "\n• {} · {reference} · ошибка: {error}",
                    platform.detail().0
                )),
            }
        }
        text.push_str("\n\n/route <площадка> — шаги маршрута");
        text
    }

    /// Шаги маршрута площадки.
    fn bot_route(&self, platform: &str) -> String {
        let Some(platform) = posting_platform(platform) else {
            return "Площадка: tiktok, reels, shorts, facebook или threads".into();
        };
        let reference = self.bot_route_reference(platform);
        let route = match scenario::load_ref(&reference) {
            Ok(route) => route,
            Err(error) => return format!("Маршрут {reference} • {error}"),
        };
        let mut text = format!(
            "{} · {reference} · {}\n",
            platform.detail().0,
            short(&route.name, 80)
        );
        text.push_str(&route_lines(&route).join("\n"));
        text
    }

    /// Вернуть предыдущую ревизию маршрута: только с подтверждением.
    fn bot_rollback(&mut self, platform: &str, confirmed: bool) -> String {
        let Some(platform) = posting_platform(platform) else {
            return "Площадка: tiktok, reels, shorts, facebook или threads".into();
        };
        let name = platform.detail().0;
        if !confirmed {
            return format!(
                "Откат вернёт маршрут {name} к предыдущей ревизии. Повторите: /rollback {} да",
                platform_key(platform)
            );
        }
        match posting::rollback_route(platform, &mut self.preferences) {
            Ok(revision) => match self.save_preferences() {
                Ok(()) => format!("Маршрут {name} откачен к ревизии {revision}"),
                Err(error) => format!(
                    "Ревизия {revision} выбрана, но настройки не сохранены • {error}"
                ),
            },
            Err(error) => format!("Откат не выполнен • {error}"),
        }
    }

    /// Папка резервных копий: из команды или из окна программы.
    fn bot_backup_folder(&mut self, folder: Option<&str>) -> std::path::PathBuf {
        if let Some(folder) = folder.map(str::trim).filter(|text| !text.is_empty()) {
            self.backup_folder = folder.trim_matches('"').to_owned();
        }
        std::path::PathBuf::from(self.backup_folder.trim().trim_matches('"'))
    }

    /// Копии в папке: новые сверху.
    fn bot_backup_archives(
        &mut self,
        folder: Option<&str>,
    ) -> Result<(std::path::PathBuf, Vec<String>), String> {
        let folder = self.bot_backup_folder(folder);
        if !folder.is_absolute() || !folder.is_dir() {
            return Err("Укажите папку резервных копий: /backups C:\\путь\\к\\папке".into());
        }
        let entries = std::fs::read_dir(&folder)
            .map_err(|error| format!("Папка недоступна • {error}"))?;
        let mut names: Vec<(u128, String)> = entries
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.path().is_dir())
            .filter_map(|entry| entry.file_name().to_str().map(str::to_owned))
            .filter_map(|name| {
                let stamp = name.strip_prefix("PhoneHub-backup-")?.parse::<u128>().ok()?;
                Some((stamp, name))
            })
            .collect();
        names.sort_by(|left, right| right.0.cmp(&left.0));
        Ok((folder, names.into_iter().map(|(_, name)| name).collect()))
    }

    /// Создать резервную копию в папке.
    fn bot_backup(&mut self, folder: Option<&str>) -> String {
        let folder = self.bot_backup_folder(folder);
        if self.backup_pending.is_some() {
            return "Резервная копия уже создаётся".into();
        }
        self.run_backup_in(folder, false);
        self.backup_notice.clone()
    }

    /// Список резервных копий.
    fn bot_backups(&mut self, folder: Option<&str>) -> String {
        let (folder, names) = match self.bot_backup_archives(folder) {
            Ok(list) => list,
            Err(error) => return error,
        };
        if names.is_empty() {
            return format!("Резервных копий в папке нет • {}", folder.display());
        }
        let mut text = format!("Резервные копии • {}", folder.display());
        for (index, name) in names.iter().take(20).enumerate() {
            text.push_str(&format!("\n{}. {name}", index + 1));
        }
        text.push_str("\n\n/restore N да — подготовить профиль из копии");
        text
    }

    /// Подготовить профиль из резервной копии: только с подтверждением.
    fn bot_restore(&mut self, index: usize, confirmed: bool) -> String {
        let (folder, names) = match self.bot_backup_archives(None) {
            Ok(list) => list,
            Err(error) => return error,
        };
        let Some(name) = names.get(index) else {
            return "Копии с таким номером нет".into();
        };
        if !confirmed {
            return format!(
                "Копия {name} будет подготовлена как новый профиль. Повторите: /restore {} да. Потом выберите его: /profiles и /profile next N да",
                index + 1
            );
        }
        if self.backup_pending.is_some() {
            return "Резервная копия уже создаётся".into();
        }
        self.run_backup_in(folder.join(name), true);
        self.backup_notice.clone()
    }

    /// Дни недели из слов команды: «пн вт ср», «все», «будни», «выходные».
    pub(crate) fn bot_days(text: &str) -> Option<[bool; 7]> {
        let mut days = [false; 7];
        let mut any = false;
        for token in text.split_whitespace() {
            let mask = crate::bot::day_mask(token)?;
            for (slot, on) in days.iter_mut().zip(mask) {
                *slot |= on;
            }
            any = true;
        }
        any.then_some(days)
    }

    /// Новое правило расписания: вид задания, площадка, время и дни.
    #[allow(clippy::too_many_arguments)]
    fn bot_rule_add(
        &mut self,
        phone: &str,
        kind: &str,
        platform: &str,
        minutes: Option<u32>,
        time: &str,
        days: &str,
        name: &str,
    ) -> String {
        let Some(days) = Self::bot_days(days) else {
            return "Дни: пн вт ср чт пт сб вс, все, будни или выходные".into();
        };
        let time = match calendar::parse_time(time) {
            Ok(time) => time.format("%H:%M").to_string(),
            Err(error) => return error,
        };
        let (template, title) = match kind.trim().to_lowercase().as_str() {
            "feed" | "лента" => {
                let job = self.feed_job(phone, platform, minutes.unwrap_or(10), false, false, true, true, true);
                let title = feed_platform(platform)
                    .map(|platform| format!("Лента {}", platform.title()))
                    .unwrap_or_else(|| "Лента".into());
                (job, title)
            }
            "measure" | "замер" | "stats" => {
                let job = self.measure_job(phone, platform, None);
                let title = posting_platform(platform)
                    .map(|platform| format!("Замер {}", platform.detail().0))
                    .unwrap_or_else(|| "Замер".into());
                (job, title)
            }
            "check" | "проверка" => {
                let job = self.check_job(phone, platform, None);
                let title = posting_platform(platform)
                    .map(|platform| format!("Проверка {}", platform.detail().0))
                    .unwrap_or_else(|| "Проверка".into());
                (job, title)
            }
            _ => return "Вид правила: feed, measure или check".into(),
        };
        let template = match template {
            Ok(job) => job,
            Err(error) => return error,
        };
        let name = if name.trim().is_empty() {
            title
        } else {
            name.trim().to_owned()
        };
        let base = self.rules.iter().map(|rule| rule.id).max().unwrap_or_default();
        let Some(id) = base.checked_add(1) else {
            return "Слишком много правил".into();
        };
        self.rules.push(calendar::Rule {
            id,
            name: name.clone(),
            days,
            time: time.clone(),
            enabled: true,
            created: jobs::now(),
            template,
        });
        if let Err(error) = calendar::save(&self.rules) {
            self.rules.pop();
            return format!("Правило не сохранено • {error}");
        }
        let days: Vec<&str> = days
            .iter()
            .zip(calendar::DAYS)
            .filter(|(on, _)| **on)
            .map(|(_, day)| *day)
            .collect();
        format!("Правило «{name}» добавлено · {time} · {}", days.join(" "))
    }

    /// Позиции правил привязанного телефона: нумерация в командах бота своя.
    pub(crate) fn bot_rule_positions(rules: &[calendar::Rule], phone: &str) -> Vec<usize> {
        rules
            .iter()
            .enumerate()
            .filter(|(_, rule)| rule.template.phone == phone)
            .map(|(position, _)| position)
            .collect()
    }

    /// Удалить правило расписания: только с подтверждением.
    fn bot_rule_delete(&mut self, phone: &str, index: usize, confirmed: bool) -> String {
        let owned = Self::bot_rule_positions(&self.rules, phone);
        let Some(&position) = owned.get(index) else {
            return "Правила с таким номером нет".into();
        };
        let name = self.rules[position].name.clone();
        if !confirmed {
            return format!(
                "Правило «{name}» будет удалено. Повторите: /rule delete {} да",
                index + 1
            );
        }
        let removed = self.rules.remove(position);
        if let Err(error) = calendar::save(&self.rules) {
            self.rules.insert(position, removed);
            return format!("Правило не удалено • {error}");
        }
        format!("Правило «{name}» удалено")
    }

    /// Правила расписания привязанного телефона: имя, вид, дни, время и запуск.
    fn bot_rules(&self, phone: &str) -> String {
        let owned = Self::bot_rule_positions(&self.rules, phone);
        if owned.is_empty() {
            return "Правил расписания нет".into();
        }
        let now = chrono::Local::now();
        let mut text = String::from("Правила расписания");
        for (number, &position) in owned.iter().enumerate() {
            let rule = &self.rules[position];
            let days: Vec<&str> = rule
                .days
                .iter()
                .zip(calendar::DAYS)
                .filter(|(on, _)| **on)
                .map(|(_, day)| *day)
                .collect();
            let days = if days.is_empty() {
                "без дней".to_owned()
            } else {
                days.join(" ")
            };
            let next = if rule.enabled {
                calendar::next(rule, now)
                    .map(jobs::display_time)
                    .unwrap_or_else(|| "запусков нет".into())
            } else {
                "выключено".into()
            };
            text.push_str(&format!(
                "\n{}. {} · {} · {days} · {} · {next}",
                number + 1,
                short(&rule.name, 60),
                Self::bot_job_title(&rule.template),
                rule.time,
            ));
        }
        text.push_str("\n\n/rule on N и /rule off N — включить и выключить");
        text
    }

    /// Настройки программы без секретов.
    fn bot_settings(&self, settings: &Settings) -> String {
        let on = |value: bool| if value { "вкл" } else { "выкл" };
        let service = if self.vision_settings.service.trim().is_empty() {
            "не выбрана"
        } else {
            self.vision_settings.service.as_str()
        };
        let model = if self.vision_settings.model.trim().is_empty() {
            "не выбрана"
        } else {
            self.vision_settings.model.as_str()
        };
        format!(
            "Настройки\n• Очередь: {}\n• Автозапуск: {}\n• Сеть: {} · автоподключение: {}\n• Модель: {service} · {model} · анализ кадров {}\n• Бот: команды {} · публикации {} · уведомления {}\n• Телефон: {}",
            if self.preferences.queue_paused { "на паузе" } else { "работает" },
            on(self.autostart_on),
            on(self.preferences.network_enabled),
            on(self.preferences.reconnect),
            on(self.vision_settings.analysis),
            on(settings.commands),
            on(settings.posting),
            on(settings.notifications),
            settings.phone.clone().unwrap_or_default()
        )
    }

    /// Последние строки журнала программы.
    fn bot_journal(&self, limit: usize) -> String {
        let lines: Vec<&str> = self
            .log
            .iter()
            .rev()
            .take(limit)
            .map(String::as_str)
            .collect();
        if lines.is_empty() {
            return "Журнал пуст".into();
        }
        lines.into_iter().rev().collect::<Vec<_>>().join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn platforms_are_parsed_by_latin_and_russian_names() {
        assert_eq!(feed_platform("TikTok"), Some(feed::Platform::TikTok));
        assert_eq!(feed_platform("шортс"), None);
        assert_eq!(feed_platform("shorts"), Some(feed::Platform::Shorts));
        assert_eq!(feed_platform("инстаграм"), Some(feed::Platform::Reels));
        assert_eq!(feed_platform("facebook"), None);
        assert_eq!(posting_platform("фейсбук"), Some(posting::Platform::Facebook));
        assert_eq!(posting_platform("threads"), Some(posting::Platform::Threads));
        assert_eq!(posting_platform("нетакого"), None);
        for platform in posting::PLATFORMS {
            assert_eq!(posting_platform(platform_key(platform)), Some(platform));
        }
    }

    #[test]
    fn step_lines_name_the_operation_and_the_target() {
        let route: scenario::Scenario = serde_json::from_value(serde_json::json!({
            "name": "Тест",
            "steps": [
                {"op": "open", "package": "com.zhiliaoapp.musically"},
                {"op": "click", "selector": {"package": "com.zhiliaoapp.musically", "id": "ipv"}},
                {"op": "wait_for", "selector": {"package": "com.zhiliaoapp.musically", "text": "Создать"}, "timeout_ms": 5000},
                {"op": "fill_field", "field": "caption", "selectors": [{"package": "com.zhiliaoapp.musically", "id": "dzp"}], "timeout_ms": 8000},
                {"op": "publish_any", "targets": [{"package": "com.zhiliaoapp.musically", "id": "btn_post"}], "confirmations": [{"package": "com.zhiliaoapp.musically", "text": "Видео опубликовано"}], "timeout_ms": 90000},
                {"op": "wait", "ms": 1500},
                {"op": "back"}
            ]
        }))
        .unwrap();
        let lines = route_lines(&route);
        assert_eq!(lines[0], "1. open · com.zhiliaoapp.musically");
        assert_eq!(lines[1], "2. click · id ipv");
        assert_eq!(lines[2], "3. wait_for · текст «Создать»");
        assert_eq!(lines[3], "4. fill_field · Caption · id dzp");
        assert_eq!(lines[4], "5. publish_any · id btn_post");
        assert_eq!(lines[5], "6. wait · 1500 мс");
        assert_eq!(lines[6], "7. back");
    }

    #[test]
    fn rule_days_merge_masks_and_reject_unknown_words() {
        assert_eq!(
            crate::Hub::bot_days("пн ср"),
            Some([true, false, true, false, false, false, false])
        );
        assert_eq!(crate::Hub::bot_days("все"), Some([true; 7]));
        assert_eq!(crate::Hub::bot_days(""), None);
        assert_eq!(crate::Hub::bot_days("пн ерунда"), None);
    }

    #[test]
    fn long_step_text_is_cut_for_the_message_limit() {
        let long = "а".repeat(400);
        let route: scenario::Scenario = serde_json::from_value(serde_json::json!({
            "name": "Тест",
            "steps": [{"op": "text", "value": long}]
        }))
        .unwrap();
        let line = &route_lines(&route)[0];
        assert!(line.starts_with("1. text · «"));
        assert!(line.ends_with("…»"));
        assert!(line.chars().count() < 100);
        assert_eq!(short("  коротко  ", 40), "коротко");
        assert_eq!(short("ровно", 5), "ровно");
    }
}
