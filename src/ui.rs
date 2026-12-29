use super::{autostart, calendar, jobs, legacy, prefs, scenario, usb, Hub, Ordering, Row, Status};
use crate::posting;
use eframe::egui::{self, Color32, RichText};
use std::time::{Duration, Instant};

/// Насколько лента соцсети уже настроена: считается по последним
/// разобранным кадрам и отчётам сессий телефона.
#[derive(Clone, Copy, Default)]
pub(super) struct TuningRow {
    pub platform: crate::feed::Platform,
    pub frames: usize,
    pub language_share: Option<f32>,
    pub topic_share: Option<f32>,
    pub likes: u32,
    pub sessions: usize,
}

pub(super) struct ContentView {
    phone: Option<String>,
    days: u64,
    updated: Instant,
    summary: Result<crate::content::Summary, String>,
}

impl Hub {
    fn open_route_editor(&mut self, platform: posting::Platform, reference: &str) {
        self.page = Page::Scenarios;
        match scenario::load_ref(reference) {
            Ok(route) => {
                self.route_platform = Some(platform);
                self.scenario_editor = serde_json::to_string_pretty(&route).unwrap_or_default();
                self.import_report = format!("{} · {} шагов", route.name, route.steps.len());
            }
            Err(error) => self.import_report = error.to_string(),
        }
    }

    fn scenarios_page(&mut self, ui: &mut egui::Ui) {
        ui.label(
            RichText::new(
                "Маршрут — это последовательность шагов, по которой программа публикует ролик на выбранной площадке. Выберите площадку, откройте готовый маршрут или вставьте свой JSON.",
            )
            .color(MUTED),
        );
        ui.add_space(6.);
        ui.horizontal_wrapped(|ui| {
            ui.label("Площадка");
            let current = self
                .route_platform
                .map_or("Выбрать", |platform| platform.detail().0);
            let mut selected = None;
            egui::ComboBox::from_id_salt("route_platform")
                .selected_text(current)
                .show_ui(ui, |ui| {
                    for platform in posting::PLATFORMS {
                        if ui
                            .selectable_label(
                                self.route_platform == Some(platform),
                                platform.detail().0,
                            )
                            .clicked()
                        {
                            selected = Some(platform);
                        }
                    }
                });
            if let Some(platform) = selected {
                let active = self.preferences.routes.get(&platform).cloned();
                self.open_route_editor(
                    platform,
                    active.as_deref().unwrap_or(platform.default_route()),
                );
            }
            if let Some(platform) = self.route_platform {
                if ui.button("С главной (PhoneAgent)").clicked() {
                    self.open_route_editor(platform, platform.phoneagent());
                }
                if ui.button("Через редактор").clicked() {
                    self.open_route_editor(platform, platform.editor());
                }
            }
            if ui.button("Открыть маршрут JSON").clicked() {
                match choose_file("Маршрут JSON\0*.json\0\0") {
                    Ok(Some(path)) => match scenario::load_ref(&path) {
                        Ok(route) => {
                            self.scenario_editor =
                                serde_json::to_string_pretty(&route).unwrap_or_default();
                            self.import_report = format!("Открыт {}", route.name);
                        }
                        Err(error) => self.import_report = error.to_string(),
                    },
                    Ok(None) => {}
                    Err(error) => self.import_report = error,
                }
            }
        });
        if let Some(platform) = self.route_platform {
            ui.label(if self.preferences.routes.contains_key(&platform) {
                "Назначена своя версия маршрута"
            } else {
                "Назначен встроенный маршрут"
            });
        }
        ui.separator();
        egui::CollapsingHeader::new("Импорт recipes.json из PhoneAgent").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.legacy_path)
                        .hint_text("Путь к recipes.json из PhoneAgent")
                        .desired_width(390.),
                );
                if ui.button("Открыть рецепты").clicked() {
                    let path = std::path::Path::new(self.legacy_path.trim().trim_matches('"'));
                    match legacy::LegacyBook::load(path) {
                        Ok(book) => {
                            self.import_report = format!("Рецептов: {}", book.keys().len());
                            self.legacy_book = Some(book);
                        }
                        Err(e) => {
                            self.legacy_book = None;
                            self.import_report = e.to_string();
                        }
                    }
                }
            });
            if let Some(book) = &self.legacy_book {
                egui::ComboBox::from_id_salt("legacy_recipes")
                    .selected_text("Импортировать рецепт")
                    .show_ui(ui, |ui| {
                        for key in book.keys() {
                            if ui.button(&key).clicked() {
                                match book.convert(&key) {
                                    Ok(converted) => {
                                        self.scenario_editor =
                                            serde_json::to_string_pretty(&converted.scenario)
                                                .unwrap_or_default();
                                        self.import_report = format!(
                                            "Шагов: {}. Требуют переноса: {}.
{}
{}",
                                            converted.scenario.steps.len(),
                                            converted.review.len(),
                                            converted.review.join(
                                                "
"
                                            ),
                                            converted.notes.join(
                                                "
"
                                            )
                                        );
                                    }
                                    Err(e) => self.import_report = e.to_string(),
                                }
                            }
                        }
                    });
            }
        });
        egui::ScrollArea::vertical()
            .id_salt("route_json_editor")
            .max_height(330.)
            .show(ui, |ui| {
                ui.add(
                    egui::TextEdit::multiline(&mut self.scenario_editor)
                        .code_editor()
                        .desired_rows(12)
                        .desired_width(f32::INFINITY),
                );
            });
        ui.horizontal(|ui| {
            let validate = ui.button("Проверить JSON").clicked();
            let assign = ui
                .add_enabled(
                    self.route_platform.is_some(),
                    egui::Button::new("Сохранить и назначить"),
                )
                .clicked();
            let use_draft = ui.button("Выбрать для очереди").clicked();
            if validate || assign || use_draft {
                match serde_json::from_str::<scenario::Scenario>(&self.scenario_editor) {
                    Ok(script) => match script.validate() {
                        Ok(()) if script.needs_review() => {
                            self.import_report = "Нужно заменить шаги review перед запуском".into()
                        }
                        Ok(()) => {
                            if let Some(platform) = self.route_platform.filter(|_| !use_draft) {
                                let result = if assign {
                                    self.preferences.reconnect = self.auto_connect;
                                    posting::save_route(&script, platform, &mut self.preferences)
                                        .map_err(|error| error.to_string())
                                } else {
                                    posting::validate_route(&script, platform, posting::Mode::Draft)
                                };
                                if let Err(error) = result {
                                    self.import_report = error;
                                    return;
                                }
                            }
                            self.import_report = if assign {
                                format!("Назначен «{}» · {} шагов", script.name, script.steps.len())
                            } else {
                                format!("Сценарий готов · {} шагов", script.steps.len())
                            };
                            if use_draft {
                                self.scenario_path = "@editor".into();
                                self.queue_scenario = true;
                                self.page = Page::Queue;
                            }
                        }
                        Err(e) => self.import_report = e,
                    },
                    Err(e) => self.import_report = e.to_string(),
                }
            }
        });
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.export_path)
                    .hint_text("Путь к новому JSON")
                    .desired_width(390.),
            );
            if ui.button("Сохранить копию").clicked() {
                let result = (|| -> Result<(), Box<dyn std::error::Error>> {
                    use std::io::Write;
                    let script: scenario::Scenario = serde_json::from_str(&self.scenario_editor)?;
                    script.validate()?;
                    let bytes = serde_json::to_vec_pretty(&script)?;
                    let path = std::path::Path::new(self.export_path.trim().trim_matches('"'));
                    if !path
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
                    {
                        return Err("Укажите новый файл с расширением .json".into());
                    }
                    let mut file = std::fs::OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .open(path)?;
                    file.write_all(&bytes)?;
                    Ok(())
                })();
                self.import_report = match result {
                    Ok(()) => "Копия сохранена".into(),
                    Err(e) => e.to_string(),
                };
            }
        });
        egui::ScrollArea::vertical()
            .max_height(155.)
            .show(ui, |ui| {
                ui.label(&self.import_report);
            });
    }
    fn queue_page(&mut self, ui: &mut egui::Ui) {
        let mut submit = false;
        let mut cancel = None;
        let busy = self.posting_pending.is_some();
        card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.heading("Добавить видео");
            let label = if self.path.is_empty() {
                "Перетащите видео сюда или нажмите, чтобы выбрать файл".into()
            } else {
                std::path::Path::new(&self.path)
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned()
            };
            if ui
                .add_enabled_ui(!busy, |ui| {
                    ui.add_sized([ui.available_width(), 60.], egui::Button::new(label))
                        .on_hover_text("MP4, MOV, MKV, WEBM, M4V")
                        .clicked()
                })
                .inner
            {
                self.open_video_picker();
            }
            ui.label("Описание для следующего файла");
            ui.add(
                egui::TextEdit::multiline(&mut self.caption)
                    .desired_rows(3)
                    .desired_width(ui.available_width())
                    .hint_text("Можно оставить пустым"),
            );
            ui.horizontal_wrapped(|ui| {
                ui.label("Куда");
                for (i, platform) in posting::PLATFORMS.iter().copied().enumerate() {
                    ui.checkbox(&mut self.posting_targets[i], platform.detail().0);
                }
            });
            if posting::PLATFORMS
                .iter()
                .enumerate()
                .any(|(index, platform)| self.posting_targets[index] && platform.supports_cover())
                || self.cover_path.is_some()
            {
                ui.add_enabled_ui(!busy, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .button("Обложка")
                            .on_hover_text("JPG, PNG или WebP · TikTok, Reels и YouTube Shorts")
                            .clicked()
                        {
                            match choose_file(
                                "Обложка JPG, PNG, WebP\0*.jpg;*.jpeg;*.png;*.webp\0\0",
                            ) {
                                Ok(Some(path)) => self.cover_path = Some(path),
                                Ok(None) => {}
                                Err(error) => self.notice = error,
                            }
                        }
                        if let Some(path) = self.cover_path.as_deref() {
                            let name = std::path::Path::new(path).file_name().unwrap_or_default();
                            ui.label(name.to_string_lossy());
                            if ui.small_button("Убрать").clicked() {
                                self.cover_path = None;
                            }
                        }
                    });
                });
            }
            if self.posting_targets[2] {
                egui::ComboBox::from_id_salt("shorts-audience")
                    .selected_text(match self.youtube_audience {
                        Some(true) => "Для детей",
                        Some(false) => "Не для детей",
                        None => "Аудитория Shorts",
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(
                            &mut self.youtube_audience,
                            Some(false),
                            "Не для детей",
                        );
                        ui.selectable_value(&mut self.youtube_audience, Some(true), "Для детей");
                    });
            }
            egui::CollapsingHeader::new("Запуск по расписанию").show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.date_time)
                            .hint_text("ГГГГ-ММ-ДД ЧЧ:ММ")
                            .desired_width(170.),
                    );
                    ui.add_enabled_ui(self.date_time.trim().is_empty(), |ui| {
                        ui.add(
                            egui::DragValue::new(&mut self.delay_minutes)
                                .range(0..=10080)
                                .prefix("через ")
                                .suffix(" мин"),
                        );
                    });
                    if self.queue_scenario {
                        ui.add(
                            egui::DragValue::new(&mut self.repeat_minutes)
                                .range(0..=10080)
                                .prefix("повтор через ")
                                .suffix(" мин"),
                        );
                    }
                });
            });
        });
        ui.add_space(10.);
        card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.heading("В очереди");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add_enabled(
                            self.first_publication_ready(),
                            egui::Button::new("Опубликовать первое"),
                        )
                        .on_hover_text("Отправить на публикацию первое готовое задание. Публикация выполняется только по этому нажатию.")
                        .clicked()
                    {
                        self.publish_first();
                    }
                });
            });
            ui.label(
                RichText::new(
                    "Ожидает — ждёт своей очереди · Передаётся — идёт работа · Проверьте телефон — связь оборвалась, посмотрите экран · Ошибка — не получилось, можно повторить",
                )
                .color(MUTED)
                .size(12.),
            );
            let focused = self
                .rows
                .get(self.focus)
                .and_then(|row| row.identity.as_deref());
            let mut shown = false;
            let mut grouped = std::collections::BTreeSet::new();
            for (i, job) in self.jobs.iter().enumerate() {
                if !matches!(
                    job.status,
                    Status::Waiting | Status::Running | Status::Uncertain
                ) || focused.is_some_and(|phone| phone != job.phone)
                    || grouped.contains(&i)
                {
                    continue;
                }
                let batch = posting::manual_batch(&self.jobs, i);
                grouped.extend(batch.iter().copied());
                let targets = if batch.is_empty() {
                    job.publication
                        .iter()
                        .map(|plan| plan.platform.detail().0)
                        .collect::<Vec<_>>()
                        .join(", ")
                } else {
                    batch
                        .iter()
                        .filter_map(|&index| self.jobs[index].publication.as_ref())
                        .map(|plan| plan.platform.detail().0)
                        .collect::<Vec<_>>()
                        .join(", ")
                };
                shown = true;
                ui.separator();
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        let name = std::path::Path::new(&job.path)
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy();
                        let title = if name.is_empty() {
                            job.feed
                                .as_ref()
                                .map(|feed| feed.platform.title())
                                .or_else(|| job.scenario.as_ref().map(|route| route.name.as_str()))
                                .unwrap_or("Задание")
                        } else {
                            name.as_ref()
                        };
                        ui.label(RichText::new(title).strong());
                        ui.horizontal_wrapped(|ui| {
                            ui.label(self.alias_for(&job.phone, &job.model));
                            if !targets.is_empty() {
                                ui.label(&targets);
                            }
                            let label = if posting::awaits_start(job) {
                                "Готово к публикации".into()
                            } else if job.status == Status::Waiting && job.at > jobs::now() {
                                jobs::display_time(job.at)
                            } else {
                                job.status.label().into()
                            };
                            status_badge(ui, &label, job_color(job.status));
                        });
                        if let Some(result) = &job.result {
                            ui.label(RichText::new(&result.text).color(MUTED));
                        }
                        if let Some(asset) = job
                            .publication
                            .as_ref()
                            .and_then(|plan| plan.cover.as_ref())
                        {
                            let name = std::path::Path::new(&asset.path)
                                .file_name()
                                .unwrap_or_default();
                            ui.label(
                                RichText::new(format!("Обложка · {}", name.to_string_lossy()))
                                    .color(MUTED),
                            );
                        }
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if job.status == Status::Waiting && ui.small_button("Убрать").clicked()
                        {
                            cancel = Some(i);
                        }
                    });
                });
            }
            if !shown {
                ui.label(RichText::new("Очередь пуста").color(MUTED));
            }
        });
        ui.add_space(10.);
        card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.heading("Недавно завершённые");
            ui.label(
                RichText::new(
                    "Последние 15 заданий выбранного телефона. Кнопка «Повторить» есть только у заданий с ошибкой.",
                )
                .color(MUTED)
                .size(12.),
            );
            let focused = self
                .rows
                .get(self.focus)
                .and_then(|row| row.identity.as_deref());
            let mut retry = None;
            let mut listed = false;
            for (i, job) in self
                .jobs
                .iter()
                .enumerate()
                .rev()
                .filter(|(_, job)| {
                    matches!(
                        job.status,
                        Status::Done | Status::Failed | Status::Cancelled
                    ) && focused.is_none_or(|phone| phone == job.phone)
                })
                .take(15)
            {
                listed = true;
                ui.separator();
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        let name = std::path::Path::new(&job.path)
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy();
                        let title = if name.is_empty() {
                            job.feed
                                .as_ref()
                                .map(|feed| feed.platform.title())
                                .or_else(|| job.scenario.as_ref().map(|route| route.name.as_str()))
                                .unwrap_or("Задание")
                        } else {
                            name.as_ref()
                        };
                        ui.label(RichText::new(title).strong());
                        ui.label(
                            RichText::new(format!(
                                "{} · {}",
                                self.alias_for(&job.phone, &job.model),
                                jobs::display_time(
                                    job.result.as_ref().map_or(job.at, |result| result.at)
                                )
                            ))
                            .color(MUTED),
                        );
                        if let Some(result) = &job.result {
                            ui.label(RichText::new(&result.text).color(MUTED));
                        }
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        status_badge(ui, job.status.label(), job_color(job.status));
                        if job.status == Status::Failed && ui.small_button("Повторить").clicked()
                        {
                            retry = Some(i);
                        }
                    });
                });
            }
            if !listed {
                ui.label(RichText::new("Завершённых заданий пока нет").color(MUTED));
            }
            if let Some(index) = retry {
                if let Err(text) = self.retry_job(index) {
                    self.notice = text;
                }
            }
        });
        ui.add_space(10.);
        card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.heading("Файл уже лежит на компьютере");
            ui.label(
                RichText::new(
                    "Укажите путь к видео и нажмите «Добавить в очередь» — задание появится в списке выше. Публикация начнётся только по кнопке «Опубликовать первое».",
                )
                .color(MUTED)
                .size(12.),
            );
            if self.queue_scenario {
                ui.label(RichText::new("Выбран сценарий из настроек").color(MUTED));
            }
            ui.horizontal(|ui| {
                ui.add_sized(
                    [(ui.available_width() - 112.).max(60.), 25.],
                    egui::TextEdit::singleline(&mut self.path).hint_text(r"C:\videos\clip.mp4"),
                );
                submit = ui
                    .add_enabled(
                        !busy && self.jobs_available && !self.path.trim().is_empty(),
                        egui::Button::new("Добавить в очередь"),
                    )
                    .on_hover_text("Создать задание для выбранного телефона. Само по себе добавление публикацию не запускает.")
                    .clicked();
            });
        });
        if submit {
            self.submit_video();
        }
        if let Some(i) = cancel {
            let mut batch = posting::manual_batch(&self.jobs, i);
            if batch.is_empty() {
                batch.push(i);
            }
            for &index in &batch {
                self.jobs[index].status = Status::Cancelled;
            }
            if !self.save_jobs() {
                for index in batch {
                    self.jobs[index].status = Status::Waiting;
                }
            }
        }
    }
    fn log_page(&mut self, ui: &mut egui::Ui) {
        ui.label(
            RichText::new(
                "Журнал команд USB: что программа отправляла телефону и что он ответил. Нужен, когда связь работает нестабильно.",
            )
            .color(MUTED),
        );
        ui.add_space(6.);
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.log_filter)
                    .desired_width(300.)
                    .hint_text("Фильтр по порту или событию"),
            );
            if let Ok(path) = prefs::data_path("usb-history.jsonl") {
                if ui.button("Копировать путь к журналу").clicked() {
                    ui.ctx().copy_text(path.display().to_string());
                }
            }
        });
        let filter = self.log_filter.trim().to_lowercase();
        egui::ScrollArea::vertical()
            .stick_to_bottom(true)
            .max_height(670.)
            .show(ui, |ui| {
                if self.log.is_empty() {
                    ui.label(
                        RichText::new(
                            "Записей пока нет — журнал появится после первого обмена с телефоном.",
                        )
                        .color(MUTED),
                    );
                }
                for event in &self.log {
                    if event.to_lowercase().contains(&filter) {
                        ui.label(event);
                    }
                }
            });
    }
    fn diagnostics_page(&mut self, ui: &mut egui::Ui) {
        let mut diagnostic_command = None;
        ui.label(
            RichText::new(
                "Проверка связи и возможностей выбранного телефона. Кнопка отправляет команду, ответ агента появляется ниже.",
            )
            .color(MUTED),
        );
        ui.add_space(6.);

        if let Some(row) = self.rows.get(self.focus) {
            ui.label(format!("{} • {}", row.phone.key, row.model));
            if row.capabilities.usb_background {
                ui.label("Android открывает разрешённый USB-сеанс в фоне.");
            }
            ui.horizontal_wrapped(|ui| {
                ui.label(if row.present {
                    "USB обнаружен"
                } else {
                    "USB не обнаружен"
                });
                if let Some(at) = row.health.lost_at {
                    ui.label(format!("Без связи {} с", at.elapsed().as_secs()));
                } else if let Some(at) = row.health.last_reply {
                    ui.label(format!("Ответ агента {} с назад", at.elapsed().as_secs()));
                }
                if let Some(latency) = row.health.last_round_trip {
                    ui.label(format!("{} мс", latency.as_millis()));
                }
            });
            ui.label(format!(
                "Проверки связи {} · Без ответа {} · Восстановлений {}",
                row.health.answered, row.health.missed, row.health.recoveries
            ));
            ui.separator();

            if ui
                .add_enabled(
                    row.ready && row.capabilities.health,
                    egui::Button::new("Заряд, температура и время работы"),
                )
                .on_hover_text("Заряд батареи, температура и время работы телефона")
                .clicked()
            {
                diagnostic_command = Some("health");
            }
            ui.add_enabled_ui(row.ready && row.capabilities.scenarios, |ui| {
                for (label, cmd, hint) in [
                    ("Состояние экрана", "state", "Включён ли экран и какое приложение открыто"),
                    ("Дерево элементов", "tree", "Список кнопок и подписей на экране телефона"),
                    ("Разбудить", "wake", "Включить экран"),
                    ("Заблокировать", "lock", "Погасить экран"),
                ] {
                    if ui.button(label).on_hover_text(hint).clicked() {
                        diagnostic_command = Some(cmd);
                    }
                }
            });
            ui.add_enabled_ui(row.ready && row.capabilities.projection, |ui| {
                for (label, cmd, hint) in [
                    ("Прямой показ", "capture_start preview", "Показывать экран телефона в окне программы"),
                    ("Запись MP4", "capture_start record", "Записывать видео с экрана телефона"),
                    ("Состояние захвата", "capture_status", "Проверить, идёт ли показ или запись"),
                    ("Остановить захват", "capture_stop", "Остановить показ и запись"),
                ] {
                    if ui.button(label).on_hover_text(hint).clicked() {
                        diagnostic_command = Some(cmd);
                    }
                }
            });
            if let Some((kind, raw)) = &row.diagnostic {
                let mut pretty = serde_json::from_str::<serde_json::Value>(raw)
                    .and_then(|value| serde_json::to_string_pretty(&value))
                    .unwrap_or_else(|_| raw.clone());
                ui.label(kind);
                egui::ScrollArea::vertical()
                    .max_height(380.)
                    .show(ui, |ui| {
                        ui.add(
                            egui::TextEdit::multiline(&mut pretty)
                                .desired_width(570.)
                                .code_editor()
                                .interactive(false),
                        );
                    });
            }
        }
        if let Some(cmd) = diagnostic_command {
            if let Some(row) = self.rows.get_mut(self.focus) {
                if let Some((tx, _)) = &row.pipe {
                    if tx.try_send(cmd.into()).is_err() {
                        self.notice = "Очередь устройства занята".into();
                    } else if cmd.starts_with("capture_") {
                        row.next_capture_check = Some(Instant::now() + Duration::from_secs(2));
                        if cmd == "capture_stop" {
                            row.projection_active = false;
                        }
                        if cmd == "capture_start preview" {
                            self.live = true;
                        }
                    }
                }
            }
        }
    }
    fn files_page(&mut self, ui: &mut egui::Ui) {
        let mut file_command = None;
        ui.label(
            RichText::new(
                "Файлы из папки Download/PhoneHub на выбранном телефоне. Скачанные файлы сохраняются рядом с программой.",
            )
            .color(MUTED),
        );
        ui.add_space(6.);

        if let Some(row) = self.rows.get(self.focus) {
            ui.label(format!("{} • Download/PhoneHub", row.model));
            if ui
                .add_enabled(
                    row.ready && row.capabilities.projection,
                    egui::Button::new("Обновить список файлов"),
                )
                .clicked()
            {
                file_command = Some("files".to_owned());
            }
            egui::ScrollArea::vertical()
                .max_height(380.)
                .show(ui, |ui| {
                    if row.remote_files.is_empty() {
                        ui.label(
                            RichText::new("Список пуст. Нажмите «Обновить список файлов».")
                                .color(MUTED),
                        );
                    }
                    for file in &row.remote_files {
                        ui.horizontal(|ui| {
                            ui.label(format!("{} • {} КБ", file.name, (file.size + 1023) / 1024));
                            if ui
                                .add_enabled(row.ready, egui::Button::new("Скачать"))
                                .clicked()
                            {
                                file_command = Some(format!("get {}", file.name));
                            }
                        });
                    }
                });
        }
        if let Some(cmd) = file_command {
            if let Some((tx, _)) = self.rows.get(self.focus).and_then(|row| row.pipe.as_ref()) {
                if tx.try_send(cmd).is_err() {
                    self.notice = "Очередь устройства занята".into();
                }
            }
        }
    }
    fn device_controls(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.add_space(12.);
        ui.heading("Управление");
        ui.label(format!(
            "Получателей: {}",
            self.rows.iter().filter(|r| r.selected && r.ready).count()
        ));
        ui.add_space(10.);
        let enabled = self.rows.iter().any(|r| r.selected && r.ready);
        ui.add_enabled_ui(enabled, |ui| {
            for (label, cmd, tip) in [
                ("Получить снимок", "shot", "Сделать снимок экрана телефона."),
                ("Разблокировать свайпом", "unlock-swipe", "Провести пальцем снизу вверх, чтобы снять блокировку экрана."),
                ("Назад", "back", "Нажать кнопку «Назад» на телефоне."),
                ("Домой", "home", "Выйти на главный экран телефона."),
                ("Свайп вверх", "swipe 5000 8000 5000 2000", "Провести пальцем снизу вверх."),
                ("Свайп вниз", "swipe 5000 2000 5000 8000", "Провести пальцем сверху вниз."),
            ] {
                if ui
                    .add_sized([ui.available_width(), 34.], egui::Button::new(label))
                    .on_hover_text(tip)
                    .clicked()
                {
                    self.send(cmd.into())
                }
            }
        });
        ui.collapsing("Приложения и текст", |ui| {
            ui.label("Текст для ввода или имя приложения");
            ui.add(
                egui::TextEdit::singleline(&mut self.command_text)
                    .hint_text("например: com.android.settings"),
            );
            ui.add_enabled_ui(enabled && !self.command_text.is_empty(), |ui| {
                if ui
                    .button("Ввести в поле")
                    .on_hover_text("Напечатать этот текст в поле, которое открыто на телефоне.")
                    .clicked()
                {
                    self.send(format!("text {}", self.command_text));
                }
                if ui
                    .button("Открыть приложение по имени пакета")
                    .on_hover_text("Имя пакета — техническое имя приложения, например com.android.settings.")
                    .clicked()
                {
                    self.send(format!("open {}", self.command_text.trim()));
                }
            });
        });
        ui.collapsing("Файлы", |ui| {
        ui.label("Для отправки укажи путь на ПК или перетащи файл в окно. Для получения введи имя из Download/PhoneHub.");
        if let Some(path) = ctx.input(|i| i.raw.dropped_files.first().and_then(|f| f.path.clone()))
        {
            self.path = path.display().to_string()
        }
        ui.add(
            egui::TextEdit::singleline(&mut self.path)
                .hint_text("путь на ПК или имя файла в Download/PhoneHub"),
        );
        ui.add_enabled_ui(enabled && !self.path.is_empty(), |ui| {
            if ui
                .button("Отправить на телефон")
                .on_hover_text("Скопировать файл с ПК в папку Download/PhoneHub на телефоне.")
                .clicked()
            {
                self.send(format!("put {}", self.path.trim_matches('"')))
            }
            if ui
                .button("Получить на ПК")
                .on_hover_text("Забрать файл из папки Download/PhoneHub на телефоне.")
                .clicked()
            {
                self.send(format!("get {}", self.path))
            }
            if ui
                .button("Поделиться на Android")
                .on_hover_text("Открыть на телефоне меню «Поделиться» для файла, который уже лежит в Download/PhoneHub.")
                .clicked()
            {
                self.send(format!("share {}", self.path))
            }
        });
        });
    }
    fn device_view(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.add_space(12.);
        let Some(row) = self.rows.get(self.focus) else {
            ui.label("Подключите и выберите телефон во вкладке «Флот».");
            return;
        };
        let title = self.device_title(row).to_owned();
        ui.horizontal(|ui| {
            ui.heading(title);
            ui.checkbox(&mut self.live, "Автообновление");
            if row.projected_frame {
                ui.label("Прямой показ • управление жестами со снимка");
            }
            if row.capabilities.projection && ui.button("Режим захвата").clicked() {
                self.page = Page::Diagnostics;
            }
        });
        let Some((texture, bytes)) = &row.frame else {
            if row.ready
                && !self.rows.iter().any(|row| row.selected && row.ready)
                && ui.button("Получить снимок").clicked()
            {
                self.send_focus("shot");
            }
            return;
        };
        if ui.button("Сохранить JPEG рядом с EXE").clicked() {
            let dest = usb::destination("jpg");
            self.notice = match std::fs::write(&dest, bytes) {
                Ok(_) => dest.display().to_string(),
                Err(e) => e.to_string(),
            };
        }
        let size = texture.size_vec2();
        let scale = (ui.available_width() / size.x).min(ui.available_height().max(40.) / size.y);
        let response = ui.add(
            egui::Image::new(texture)
                .fit_to_exact_size(size * scale)
                .sense(if row.projected_frame {
                    egui::Sense::hover()
                } else {
                    egui::Sense::click_and_drag()
                }),
        );
        if row.projected_frame {
            return;
        }
        let response = response.on_hover_text("Жесты на снимке получают отмеченные телефоны");
        let coords = |p: egui::Pos2| {
            let f = (p - response.rect.min) / response.rect.size() * 10000.;
            format!("{} {}", f.x as i32, f.y as i32)
        };
        if response.drag_started() {
            self.drag = ctx.input(|i| i.pointer.press_origin()).map(coords)
        }
        if let Some(pos) = response.interact_pointer_pos() {
            if response.clicked() {
                self.send(format!("tap {}", coords(pos)))
            }
            if response.drag_stopped() {
                if let Some(start) = self.drag.take() {
                    self.send(format!("swipe {start} {}", coords(pos)))
                }
            }
        }
    }
}

/// Инструкция лежит в программе: окно само записывает её в папку данных и
/// открывает в браузере, чтобы рядом с EXE ничего искать не пришлось.
const INSTRUCTION: &str = include_str!("../ИНСТРУКЦИЯ.html");

// Палитра спокойная: нейтральный графит без синевы и один приглушённый синий акцент.
// Насыщенные цвета на тёмном фоне слепят, поэтому статусы тоже приглушены.
const INK: Color32 = Color32::from_rgb(216, 220, 226);
const MUTED: Color32 = Color32::from_rgb(142, 148, 157);
const ACCENT: Color32 = Color32::from_rgb(95, 143, 216);
const FEED_ACCENT: Color32 = Color32::from_rgb(88, 166, 160);
const OK: Color32 = Color32::from_rgb(95, 169, 139);
const WARNING: Color32 = Color32::from_rgb(201, 154, 75);
const DANGER: Color32 = Color32::from_rgb(201, 112, 112);
const LINK: Color32 = Color32::from_rgb(127, 166, 217);
const CANVAS: Color32 = Color32::from_rgb(20, 22, 26);
const SURFACE: Color32 = Color32::from_rgb(27, 30, 35);
const HEADER: Color32 = Color32::from_rgb(23, 26, 30);
const POPUP: Color32 = Color32::from_rgb(34, 38, 44);
const BORDER: Color32 = Color32::from_rgb(46, 51, 59);
const BORDER_HOVER: Color32 = Color32::from_rgb(67, 74, 84);
const CONTROL: Color32 = Color32::from_rgb(37, 42, 49);
const CONTROL_HOVER: Color32 = Color32::from_rgb(46, 52, 60);
const CONTROL_ACTIVE: Color32 = Color32::from_rgb(55, 62, 71);
const FIELD: Color32 = Color32::from_rgb(18, 21, 25);
const TAB_HOVER: Color32 = Color32::from_rgb(35, 39, 46);

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum Page {
    #[default]
    Home,
    Devices,
    Control,
    Library,
    Queue,
    Calendar,
    Scenarios,
    Files,
    Diagnostics,
    Journal,
    Summary,
    Analytics,
    Settings,
    Inbox,
    Feed,
    Posts,
    Api,
    Watched,
    Backup,
}

impl Page {
    fn title(self) -> &'static str {
        match self {
            Self::Home => "Главная",
            Self::Devices => "Флот",
            Self::Control => "Управление",
            Self::Library => "Подборка ссылок",
            Self::Queue => "Очередь",
            Self::Calendar => "Расписание",
            Self::Scenarios => "Маршруты",
            Self::Files => "Файлы телефона",
            Self::Diagnostics => "Диагностика",
            Self::Journal => "Журнал USB",
            Self::Summary => "Сводка",
            Self::Analytics => "Аналитика",
            Self::Settings => "Настройки",
            Self::Inbox => "Бот",
            Self::Feed => "Вкусы",
            Self::Posts => "Добавить видео",
            Self::Api => "API и модели",
            Self::Watched => "Входящие папки",
            Self::Backup => "Резервные копии",
        }
    }

    /// Короткое пояснение, что делает страница. Показывается под заголовком
    /// и при наведении на вкладку, чтобы не приходилось угадывать.
    fn hint(self) -> &'static str {
        match self {
            Self::Home => "Быстрый запуск: лента, публикация и ближайшие события.",
            Self::Devices => "Телефоны на связи, их состояние и журнал службы.",
            Self::Control => "Снимок экрана телефона и управление жестами.",
            Self::Library => "Подборка ссылок из Telegram: оценка и сохранение.",
            Self::Queue => "Задания, которые ждут отправки, и недавно завершённые.",
            Self::Calendar => "Расписание запусков и план сессий ленты.",
            Self::Scenarios => "Маршруты публикации: встроенные, импорт и редактор JSON.",
            Self::Files => "Файлы на телефоне: отправка, получение и публикация.",
            Self::Diagnostics => "Проверка связи, возможностей телефона и команд.",
            Self::Journal => "Журнал команд USB: что отправлялось и что ответил телефон.",
            Self::Summary => "Сводка по работе: сессии, публикации, разбор ленты.",
            Self::Analytics => "Снимки статистики по периодам и отчёты.",
            Self::Settings => "Подключение, автозапуск и общие настройки программы.",
            Self::Inbox => "Telegram-бот: материалы, команды и уведомления.",
            Self::Feed => "Интересы ленты и человекоподобное поведение.",
            Self::Posts => "Добавление видео в очередь на публикацию.",
            Self::Api => "Нейросеть для разбора роликов: адрес, модель, ключ, очередь.",
            Self::Watched => "Папки, за которыми следит программа.",
            Self::Backup => "Резервные копии настроек и данных.",
        }
    }

    fn primary(self) -> Self {
        match self {
            Self::Posts => Self::Queue,
            Self::Control | Self::Files | Self::Diagnostics | Self::Journal => Self::Devices,
            Self::Library => Self::Inbox,
            Self::Api | Self::Scenarios | Self::Watched | Self::Backup => Self::Settings,
            Self::Analytics => Self::Summary,
            page => page,
        }
    }
}

pub fn apply_theme(ctx: &egui::Context) {
    let font_path = std::env::var_os("WINDIR")
        .map(std::path::PathBuf::from)
        .map(|path| path.join("Fonts").join("segoeui.ttf"));
    if let Some(bytes) = font_path.and_then(|path| std::fs::read(path).ok()) {
        let mut fonts = egui::FontDefinitions::default();
        fonts
            .font_data
            .insert("segoe".into(), egui::FontData::from_owned(bytes).into());
        if let Some(family) = fonts.families.get_mut(&egui::FontFamily::Proportional) {
            family.insert(0, "segoe".into());
        }
        ctx.set_fonts(fonts);
    }
    // Система может быть в светлом режиме, а egui держит отдельные стили для тёмной и светлой темы.
    // Поэтому один и тот же вид задаётся обоим стилям, а тема закрепляется тёмной.
    ctx.set_theme(egui::ThemePreference::Dark);
    let mut style = egui::Style::default();
    style.visuals = theme_visuals();
    style.spacing.item_spacing = egui::vec2(8., 9.);
    style.spacing.button_padding = egui::vec2(10., 6.);
    style.spacing.slider_width = 140.;
    style.spacing.interact_size = egui::vec2(40., 24.);
    for (text_style, size) in [
        (egui::TextStyle::Body, 14.),
        (egui::TextStyle::Button, 14.),
        (egui::TextStyle::Small, 12.),
        (egui::TextStyle::Heading, 19.),
    ] {
        style
            .text_styles
            .insert(text_style, egui::FontId::proportional(size));
    }
    style
        .text_styles
        .insert(egui::TextStyle::Monospace, egui::FontId::monospace(13.));
    ctx.set_style_of(egui::Theme::Dark, style.clone());
    ctx.set_style_of(egui::Theme::Light, style);
}

fn widget_colors(
    weak: Color32,
    bg: Color32,
    stroke: Color32,
    text: Color32,
    radius: u8,
    expansion: f32,
) -> egui::style::WidgetVisuals {
    egui::style::WidgetVisuals {
        weak_bg_fill: weak,
        bg_fill: bg,
        bg_stroke: egui::Stroke::new(1_f32, stroke),
        corner_radius: egui::CornerRadius::same(radius),
        fg_stroke: egui::Stroke::new(1_f32, text),
        expansion,
    }
}

fn theme_visuals() -> egui::Visuals {
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = CANVAS;
    visuals.window_fill = POPUP;
    visuals.window_stroke = egui::Stroke::new(1_f32, BORDER);
    visuals.window_corner_radius = egui::CornerRadius::same(8);
    visuals.menu_corner_radius = egui::CornerRadius::same(8);
    visuals.extreme_bg_color = FIELD;
    visuals.faint_bg_color = Color32::from_rgb(22, 24, 28);
    visuals.code_bg_color = Color32::from_rgb(30, 33, 38);
    visuals.hyperlink_color = LINK;
    visuals.warn_fg_color = WARNING;
    visuals.error_fg_color = DANGER;
    visuals.override_text_color = Some(INK);
    visuals.selection.bg_fill = Color32::from_rgb(40, 52, 72);
    visuals.selection.stroke = egui::Stroke::new(1_f32, ACCENT);
    visuals.widgets.noninteractive = widget_colors(SURFACE, SURFACE, BORDER, INK, 4, 0.);
    visuals.widgets.inactive = widget_colors(CONTROL, CONTROL, BORDER, INK, 4, 0.);
    visuals.widgets.hovered =
        widget_colors(CONTROL_HOVER, CONTROL_HOVER, BORDER_HOVER, INK, 4, 1.);
    visuals.widgets.active = widget_colors(CONTROL_ACTIVE, CONTROL_ACTIVE, ACCENT, INK, 4, 1.);
    visuals.widgets.open = widget_colors(CONTROL_HOVER, SURFACE, BORDER, INK, 4, 0.);
    visuals
}

fn nav_tab(ui: &mut egui::Ui, label: &str, active: bool) -> egui::Response {
    ui.scope(|ui| {
        let none = egui::Stroke::new(0_f32, Color32::TRANSPARENT);
        let visuals = ui.visuals_mut();
        visuals.widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
        visuals.widgets.inactive.bg_stroke = none;
        visuals.widgets.hovered.weak_bg_fill = TAB_HOVER;
        visuals.widgets.hovered.bg_stroke = none;
        visuals.widgets.hovered.expansion = 0.;
        visuals.widgets.active.weak_bg_fill = TAB_HOVER;
        visuals.widgets.active.bg_stroke = none;
        visuals.widgets.active.expansion = 0.;
        ui.add(
            egui::Button::new(
                RichText::new(label)
                    .size(14.)
                    .color(if active { INK } else { MUTED }),
            )
            .corner_radius(8),
        )
    })
    .inner
}

fn choose_file(filter: &str) -> Result<Option<String>, String> {
    use windows_sys::Win32::UI::{
        Controls::Dialogs::{
            CommDlgExtendedError, GetOpenFileNameW, OFN_EXPLORER, OFN_FILEMUSTEXIST,
            OFN_NOCHANGEDIR, OFN_PATHMUSTEXIST, OPENFILENAMEW,
        },
        Input::KeyboardAndMouse::GetActiveWindow,
    };
    let mut buffer = vec![0_u16; 32_768];
    let filters: Vec<u16> = filter.encode_utf16().collect();
    let mut dialog = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: unsafe { GetActiveWindow() },
        lpstrFilter: filters.as_ptr(),
        lpstrFile: buffer.as_mut_ptr(),
        nMaxFile: buffer.len() as u32,
        Flags: OFN_EXPLORER | OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR,
        ..Default::default()
    };
    if unsafe { GetOpenFileNameW(&mut dialog) } != 0 {
        let end = buffer
            .iter()
            .position(|unit| *unit == 0)
            .unwrap_or(buffer.len());
        return Ok(Some(String::from_utf16_lossy(&buffer[..end])));
    }
    let error = unsafe { CommDlgExtendedError() };
    if error == 0 {
        Ok(None)
    } else {
        Err(format!("Не удалось открыть выбор файла • {error:#X}"))
    }
}

fn card() -> egui::Frame {
    egui::Frame::new()
        .fill(SURFACE)
        .stroke(egui::Stroke::new(1_f32, BORDER))
        .corner_radius(12)
        .inner_margin(16)
}

fn status_badge(ui: &mut egui::Ui, label: &str, color: Color32) {
    egui::Frame::new()
        .fill(color.gamma_multiply(0.13))
        .corner_radius(5)
        .inner_margin(egui::Margin::symmetric(8, 3))
        .show(ui, |ui| {
            ui.label(RichText::new(label).color(color).size(12.));
        });
}

fn row_cell(ui: &mut egui::Ui, label: &str, width: f32) {
    ui.add_sized([width, 25.], egui::Label::new(label).truncate())
        .on_hover_text(label);
}

fn job_color(status: Status) -> Color32 {
    match status {
        Status::Done => OK,
        Status::Failed | Status::Uncertain => WARNING,
        Status::Running => ACCENT,
        _ => MUTED,
    }
}

impl Hub {
    fn open_video_picker(&mut self) {
        match choose_file("Видео\0*.mp4;*.mov;*.mkv;*.webm;*.m4v\0\0") {
            Ok(Some(path)) => {
                self.path = path;
                self.inbox_origin = None;
                self.page = Page::Queue;
                if !self.queue_scenario {
                    self.submit_video();
                }
            }
            Ok(None) => {}
            Err(error) => self.notice = error,
        }
    }

    fn select_focused_phone(&mut self) {
        for (index, row) in self.rows.iter_mut().enumerate() {
            row.selected = index == self.focus && row.ready;
        }
    }

    fn submit_video(&mut self) {
        if self.posting_pending.is_some() {
            return;
        }
        if !self.rows.iter().any(|row| row.selected && row.ready) {
            self.select_focused_phone();
        }
        if !self.queue_scenario {
            self.queue_publication();
        } else if self.enqueue() {
            self.queue_scenario = false;
        }
    }

    fn alias_for<'a>(&'a self, identity: &str, fallback: &'a str) -> &'a str {
        self.preferences
            .aliases
            .get(identity)
            .map(String::as_str)
            .unwrap_or(fallback)
    }

    fn device_title<'a>(&'a self, row: &'a Row) -> &'a str {
        let fallback = if row.model.is_empty() {
            row.phone.key.as_str()
        } else {
            row.model.as_str()
        };
        self.alias_for(row.identity.as_deref().unwrap_or_default(), fallback)
    }

    fn send_focus(&mut self, command: &str) {
        if let Some((tx, _)) = self
            .rows
            .get(self.focus)
            .filter(|row| row.ready)
            .and_then(|row| row.pipe.as_ref())
        {
            if tx.try_send(command.to_owned()).is_err() {
                self.notice = "Очередь устройства занята".into();
            }
        }
    }

    fn persist_preferences(&mut self) {
        self.preferences.reconnect = self.auto_connect;
        match prefs::write("preferences.json", &self.preferences) {
            Ok(()) => self.notice = "Настройки сохранены".into(),
            Err(e) => self.notice = format!("Настройки не сохранены • {e}"),
        }
    }

    pub fn render_workspace(&mut self, ctx: &egui::Context) {
        if let Some(path) = ctx.input(|input| {
            input
                .raw
                .dropped_files
                .first()
                .and_then(|file| file.path.clone())
        }) {
            self.path = path.display().to_string();
            self.inbox_origin = None;
            if matches!(self.page, Page::Home | Page::Queue) {
                self.page = Page::Queue;
                if !self.queue_scenario {
                    self.submit_video();
                }
            }
        }
        let ready = self.rows.iter().filter(|row| row.ready).count();
        let mut queued_videos = std::collections::BTreeSet::new();
        let pending = self
            .jobs
            .iter()
            .filter(|job| job.status == Status::Waiting)
            .filter(|job| posting::manual_key(job).is_none_or(|key| queued_videos.insert(key)))
            .count();
        egui::TopBottomPanel::top("app-header")
            .frame(
                egui::Frame::new()
                    .fill(HEADER)
                    .inner_margin(egui::Margin::symmetric(22, 12)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    egui::Frame::new()
                        .fill(ACCENT)
                        .corner_radius(10)
                        .inner_margin(egui::Margin::symmetric(9, 8))
                        .show(ui, |ui| {
                            ui.label(RichText::new("PH").strong().color(Color32::WHITE));
                        });
                    ui.label(RichText::new("PhoneHub").size(21.).strong());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let label = if ready == 0 {
                            "Нет телефонов на связи".into()
                        } else {
                            format!("На связи: {ready}")
                        };
                        status_badge(ui, &label, if ready == 0 { MUTED } else { OK });
                    });
                });
            });
        egui::TopBottomPanel::top("primary-navigation")
            .frame(
                egui::Frame::new()
                    .fill(HEADER)
                    .inner_margin(egui::Margin::symmetric(18, 3)),
            )
            .show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    for page in [
                        Page::Home,
                        Page::Queue,
                        Page::Calendar,
                        Page::Devices,
                        Page::Feed,
                        Page::Inbox,
                        Page::Settings,
                        Page::Summary,
                    ] {
                        let active = self.page.primary() == page;
                        let count = match page {
                            Page::Queue => pending,
                            Page::Calendar => self.rules.iter().filter(|rule| rule.enabled).count(),
                            Page::Devices => ready,
                            _ => 0,
                        };
                        let label = if count > 0 {
                            format!("{}  {count}", page.title())
                        } else {
                            page.title().to_owned()
                        };
                        let response = nav_tab(ui, &label, active).on_hover_text(page.hint());
                        if active {
                            use egui::{pos2, Stroke};
                            let rect = response.rect;
                            ui.painter().line_segment(
                                [
                                    pos2(rect.left() + 6., rect.bottom()),
                                    pos2(rect.right() - 6., rect.bottom()),
                                ],
                                Stroke::new(2_f32, ACCENT),
                            );
                        }
                        if response.clicked() {
                            self.page = page;
                        }
                    }
                    ui.add_space(4.);
                    let help = nav_tab(ui, "Инструкция", false);
                    if help.clicked() {
                        self.open_instruction();
                    }
                });
            });
        if !self.notice.is_empty() {
            egui::TopBottomPanel::bottom("connection-footer")
                .frame(
                    egui::Frame::new()
                        .fill(HEADER)
                        .inner_margin(egui::Margin::symmetric(20, 6)),
                )
                .show(ctx, |ui| {
                    ui.add(
                        egui::Label::new(RichText::new(&self.notice).size(12.).color(MUTED))
                            .truncate(),
                    );
                });
        }
        if self.page == Page::Control {
            egui::SidePanel::right("operator")
                .default_width(260.)
                .min_width(220.)
                .frame(egui::Frame::new().fill(SURFACE).inner_margin(12))
                .show(ctx, |ui| {
                    egui::ScrollArea::vertical().show(ui, |ui| self.device_controls(ui, ctx));
                });
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(CANVAS).inner_margin(20))
            .show(ctx, |ui| {
                let page = self.page;
                let width = ui.available_width().min(1000.);
                ui.horizontal_top(|ui| {
                    ui.add_space(
                        ((ui.available_width() - width) / 2. - ui.spacing().item_spacing.x).max(0.),
                    );
                    ui.vertical(|ui| {
                        ui.set_width(width);
                        ui.label(RichText::new(page.title()).size(21.).strong());
                        ui.label(RichText::new(page.hint()).color(MUTED));
                        ui.add_space(8.);
                        self.workspace_tools(ui, page);
                        if page == Page::Control {
                            self.device_view(ui, ctx);
                        } else {
                            egui::ScrollArea::vertical()
                                .id_salt(page.title())
                                .auto_shrink([false, false])
                                .show(ui, |ui| self.workspace_page(ui, page));
                        }
                    });
                });
            });
    }

    fn workspace_tools(&mut self, ui: &mut egui::Ui, page: Page) {
        let (tabs, tools): (&[Page], &[Page]) = match page.primary() {
            Page::Queue => return,
            Page::Devices if page == Page::Devices => return,
            Page::Devices => (
                &[Page::Devices],
                &[Page::Control, Page::Diagnostics, Page::Files, Page::Journal],
            ),
            Page::Inbox => (&[Page::Inbox, Page::Library], &[]),
            Page::Settings => (
                &[Page::Settings],
                &[Page::Api, Page::Scenarios, Page::Watched, Page::Backup],
            ),
            Page::Summary => (&[Page::Summary, Page::Analytics], &[]),
            _ => return,
        };
        ui.horizontal(|ui| {
            for &target in tabs {
                let title = match target {
                    Page::Inbox => "Telegram",
                    Page::Devices => "Телефоны",
                    Page::Settings => "Подключение",
                    _ => target.title(),
                };
                if ui.selectable_label(page == target, title).clicked() {
                    if target == Page::Control && !self.rows.iter().any(|row| row.selected) {
                        if let Some(row) = self.rows.get_mut(self.focus).filter(|row| row.ready) {
                            row.selected = true;
                        }
                    }
                    self.page = target;
                }
            }
            if !tools.is_empty() {
                ui.menu_button("Дополнительно", |ui| {
                    for &target in tools {
                        if ui
                            .button(target.title())
                            .on_hover_text(target.hint())
                            .clicked()
                        {
                            self.page = target;
                            ui.close_menu();
                        }
                    }
                });
            }
        });
        ui.add_space(4.);
    }

    fn workspace_page(&mut self, ui: &mut egui::Ui, page: Page) {
        match page {
            Page::Home => self.home_page(ui),
            Page::Devices => self.fleet_page(ui),
            Page::Queue => self.queue_page(ui),
            Page::Calendar => self.calendar_page(ui),
            Page::Scenarios => self.scenarios_page(ui),
            Page::Files => self.files_page(ui),
            Page::Diagnostics => self.diagnostics_page(ui),
            Page::Journal => self.log_page(ui),
            Page::Summary => self.summary_page(ui),
            Page::Analytics => self.analytics_page(ui),
            Page::Backup => self.backup_page(ui),
            Page::Settings => self.settings_page(ui),
            Page::Inbox => self.inbox_page(ui),
            Page::Library => self.library_page(ui),
            Page::Feed => self.feed_page(ui),
            Page::Posts => self.queue_page(ui),
            Page::Watched => self.watched_page(ui),
            Page::Api => self.api_page(ui),
            Page::Control => {}
        }
    }

    fn fleet_page(&mut self, ui: &mut egui::Ui) {
        card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new("Телефоны").strong().size(17.));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let running = self.jobs.iter().any(|job| job.status == Status::Running);
                    if ui
                        .add_enabled(running, egui::Button::new("Остановить все"))
                        .on_hover_text("Остановить текущие задания на всех телефонах")
                        .clicked()
                    {
                        for row in &self.rows {
                            row.generation.fetch_add(1, Ordering::AcqRel);
                        }
                    }
                });
            });
            self.fleet_list(ui);
        });
        if !self.fleet_log_key.is_empty() {
            self.fleet_service_log(ui);
        }
    }

    /// Журнал службы выбранного телефона — под списком, как в образце: видно,
    /// что именно делал этот телефон, не уходя с вкладки «Флот».
    fn fleet_service_log(&mut self, ui: &mut egui::Ui) {
        ui.add_space(12.);
        let name = self
            .rows
            .iter()
            .find(|row| row.phone.key == self.fleet_log_key)
            .map(|row| self.device_title(row).to_owned())
            .unwrap_or_else(|| self.fleet_log_key.clone());
        let mut close = false;
        card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("Журнал службы · {name}")).strong().size(16.));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Закрыть").clicked() {
                        close = true;
                    }
                });
            });
            egui::ScrollArea::vertical()
                .id_salt("fleet-service-log")
                .stick_to_bottom(true)
                .max_height(240.)
                .show(ui, |ui| {
                    let mut shown = 0;
                    for event in &self.log {
                        if event.contains(&self.fleet_log_key) {
                            ui.label(event);
                            shown += 1;
                        }
                    }
                    if shown == 0 {
                        ui.label(RichText::new("Служба ещё ничего не сказала.").color(MUTED));
                    }
                });
        });
        if close {
            self.fleet_log_key.clear();
        }
    }

    fn fleet_list(&mut self, ui: &mut egui::Ui) {
        if self.rows.is_empty() {
            ui.label(RichText::new("Подключите телефон по USB").color(MUTED));
            return;
        }
        let groups = self
            .preferences
            .groups
            .values()
            .cloned()
            .collect::<std::collections::BTreeSet<_>>();
        if self.rows.len() > 1 {
            ui.horizontal_wrapped(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.fleet_filter)
                        .hint_text("Найти телефон или порт")
                        .desired_width(160.),
                );
                egui::ComboBox::from_id_salt("fleet_group")
                    .selected_text(if self.fleet_group.is_empty() {
                        "Все группы"
                    } else {
                        self.fleet_group.as_str()
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut self.fleet_group, String::new(), "Все группы");
                        for group in groups {
                            ui.selectable_value(&mut self.fleet_group, group.clone(), group);
                        }
                    });
            });
        }
        let filter = self.fleet_filter.to_lowercase();
        let visible = self
            .rows
            .iter()
            .enumerate()
            .filter_map(|(i, row)| {
                let ident = row.identity.as_deref().unwrap_or_default();
                let group = self
                    .preferences
                    .groups
                    .get(ident)
                    .map(String::as_str)
                    .unwrap_or_default();
                let label = self.device_title(row);
                let text =
                    format!("{label} {} {} {group}", row.model, row.phone.key).to_lowercase();
                (text.contains(&filter)
                    && (self.fleet_group.is_empty() || group == self.fleet_group))
                    .then(|| (i, label.to_string(), group.to_string()))
            })
            .collect::<Vec<_>>();
        if visible.is_empty() {
            ui.label(
                RichText::new(if self.rows.is_empty() {
                    "Подключите телефон по USB."
                } else {
                    "По этому фильтру телефоны не найдены."
                })
                .color(MUTED),
            );
            return;
        }
        let multiple = self.rows.len() > 1;
        let mut connect_selected = false;
        let mut manage_phone = None;
        let mut watch_selected = false;
        egui::ScrollArea::vertical()
            .id_salt("fleet")
            .max_height(480.)
            .show(ui, |ui| {
                egui::Grid::new("devices-table")
                    .striped(true)
                    .spacing([10., 7.])
                    .show(ui, |ui| {
                        for label in ["", "Телефон", "Группа", "Канал", "Состояние", ""]
                        {
                            ui.label(RichText::new(label).color(MUTED).size(12.));
                        }
                        ui.end_row();
                        for (i, title, group) in visible {
                            let row = &mut self.rows[i];
                            ui.checkbox(&mut row.selected, "");
                            let name = ui.selectable_label(self.focus == i, title);
                            if name.clicked() {
                                self.focus = i;
                            }
                            if name.double_clicked() && row.pipe.is_none() {
                                row.connect();
                            }
                            name.context_menu(|ui| {
                                if row.pipe.is_none() && ui.button("Подключить по USB").clicked()
                                {
                                    row.connect();
                                    ui.close_menu();
                                }
                                if multiple && ui.button("Подключить отмеченные").clicked()
                                {
                                    connect_selected = true;
                                    ui.close_menu();
                                }
                                if multiple && ui.button("Смотреть ленту").clicked() {
                                    row.selected = true;
                                    watch_selected = true;
                                    ui.close_menu();
                                }
                                if row.identity.is_some() && ui.button("Обслуживание").clicked()
                                {
                                    manage_phone = row.identity.clone();
                                    ui.close_menu();
                                }
                                for page in [
                                    Page::Control,
                                    Page::Diagnostics,
                                    Page::Files,
                                    Page::Journal,
                                ] {
                                    if ui.button(page.title()).clicked() {
                                        self.focus = i;
                                        row.selected = true;
                                        self.page = page;
                                        ui.close_menu();
                                    }
                                }
                            });
                            ui.label(if group.is_empty() {
                                "—"
                            } else {
                                group.as_str()
                            });
                            let channel = if row.ready && row.via_network {
                                "Сеть"
                            } else if row.ready {
                                "USB AOA"
                            } else {
                                "—"
                            };
                            let channel_hint = match channel {
                                "Сеть" => "Телефон подключён по сети",
                                "USB AOA" => "Телефон подключён по кабелю в режиме AOA",
                                _ => "Связи с телефоном нет",
                            };
                            let key_hint = if row.usb_notice.is_empty() {
                                row.phone.key.clone()
                            } else {
                                format!("{} · {}", row.phone.key, row.usb_notice)
                            };
                            ui.label(channel)
                                .on_hover_text(format!("{channel_hint} · {key_hint}"));
                            let state = if row.ready {
                                "На связи"
                            } else if row.pipe.is_some() {
                                "Подключается"
                            } else if row.phone.aoa {
                                "Ожидает APK"
                            } else {
                                "Режим USB"
                            };
                            let state_hint = match state {
                                "На связи" => "Программа управляет телефоном",
                                "Подключается" => "Идёт подключение, подождите",
                                "Ожидает APK" => "Телефон подключён кабелем, но агент PhoneHub на нём ещё не отвечает",
                                _ => "Телефон подключён кабелем в обычном режиме USB",
                            };
                            ui.label(RichText::new(state).color(if row.ready {
                                OK
                            } else {
                                MUTED
                            }))
                            .on_hover_text(format!("{state_hint} · {}", row.status));
                            if ui.small_button("Журнал").clicked() {
                                self.fleet_log_key = row.phone.key.clone();
                            }
                            ui.end_row();
                        }
                    });
            });
        if let Some(phone) = manage_phone {
            self.open_mdm(Some(phone));
        }
        if connect_selected {
            for row in &mut self.rows {
                if row.selected && row.pipe.is_none() {
                    row.connect();
                }
            }
        }
        if watch_selected {
            self.enqueue_feed();
        }
    }

    /// Открыть инструкцию в браузере: файл лежит в программе, окно само
    /// записывает его в папку данных.
    fn open_instruction(&mut self) {
        match prefs::data_path("ИНСТРУКЦИЯ.html") {
            Ok(path) => {
                let fresh =
                    std::fs::read_to_string(&path).map_or(true, |text| text != INSTRUCTION);
                if fresh && std::fs::write(&path, INSTRUCTION).is_err() {
                    self.notice = "Не удалось сохранить инструкцию".into();
                    return;
                }
                if let Err(error) = std::process::Command::new("explorer.exe")
                    .arg(&path)
                    .spawn()
                {
                    self.notice = format!("Не удалось открыть инструкцию • {error}");
                }
            }
            Err(error) => self.notice = format!("Не удалось найти папку программы • {error}"),
        }
    }

    /// Запуск вместе с Windows: состояние читаем из автозагрузки не каждый кадр.
    fn autostart_section(&mut self, ui: &mut egui::Ui) {
        ui.heading("Запуск вместе с Windows");
        if self
            .autostart_check
            .map_or(true, |at| at.elapsed() >= Duration::from_secs(2))
        {
            self.autostart_on = autostart::is_on();
            self.autostart_check = Some(Instant::now());
        }
        let mut on = self.autostart_on;
        if ui
            .checkbox(&mut on, "Запускать программу вместе с Windows")
            .changed()
        {
            self.autostart_notice = autostart::set(on).unwrap_or_else(|error| error);
            self.autostart_on = autostart::is_on();
            self.autostart_check = Some(Instant::now());
        }
        ui.label(
            RichText::new(
                "Компьютер включился — программа запустилась сама, а с ней расписание, очередь и бот, даже если вас нет рядом. Windows запускает программы после входа в учётную запись: если при входе спрашивается пароль, программа ждёт, пока его введут.",
            )
            .color(MUTED),
        );
        if !self.autostart_notice.is_empty() {
            ui.label(&self.autostart_notice);
        }
    }

    fn calendar_page(&mut self, ui: &mut egui::Ui) {
        ui.heading("Новое правило");
        ui.label(
            RichText::new(
                "Выберите тип запуска, отметьте телефоны и задайте время. Правило появится в списке ниже.",
            )
            .color(MUTED)
            .size(12.),
        );
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.plan_name).hint_text("Название правила"));
            ui.add(
                egui::TextEdit::singleline(&mut self.plan_time)
                    .hint_text("ЧЧ:ММ")
                    .desired_width(65.),
            );
            for (day, label) in calendar::DAYS.iter().enumerate() {
                ui.checkbox(&mut self.plan_days[day], *label);
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(
                &mut self.calendar_kind,
                super::CalendarKind::Queue,
                "Файл или сценарий",
            );
            ui.selectable_value(&mut self.calendar_kind, super::CalendarKind::Feed, "Лента");
            ui.selectable_value(
                &mut self.calendar_kind,
                super::CalendarKind::Analytics,
                "Аналитика",
            );
            ui.selectable_value(
                &mut self.calendar_kind,
                super::CalendarKind::RouteCheck,
                "Проверка маршрута",
            );
        });
        if self.calendar_kind == super::CalendarKind::Feed {
            ui.label(format!(
                "{} • {} мин",
                self.feed_platform.title(),
                self.feed_minutes
            ));
        } else if self.calendar_kind == super::CalendarKind::Analytics {
            ui.label("Площадки и имена аккаунтов берутся из раздела «Аналитика».");
        } else if self.calendar_kind == super::CalendarKind::RouteCheck {
            ui.horizontal_wrapped(|ui| {
                for (i, platform) in posting::PLATFORMS.iter().copied().enumerate() {
                    ui.checkbox(&mut self.posting_targets[i], platform.detail().0);
                }
            });
            ui.label("Требуется APK 0.18. PhoneHub проверит маршрут до кнопки публикации.");
        } else {
            ui.horizontal_wrapped(|ui| {
                ui.label("Файл из очереди");
                ui.add(egui::TextEdit::singleline(&mut self.path).desired_width(330.));
                ui.label("Сценарий");
                ui.add(egui::TextEdit::singleline(&mut self.scenario_path).desired_width(180.));
            });
        }
        if ui
            .add_enabled(
                self.calendar_available,
                egui::Button::new("Добавить правило"),
            )
            .clicked()
        {
            if !self.rows.iter().any(|row| row.selected && row.ready) {
                self.select_focused_phone();
            }
            self.add_calendar_rules();
        }
        ui.add_space(12.);
        ui.heading("Правила");
        ui.label(
            RichText::new(
                "Постоянные запуски по времени: файл, сценарий, лента, аналитика или проверка маршрута.",
            )
            .color(MUTED)
            .size(12.),
        );
        let mut toggle = None;
        for (i, rule) in self.rules.iter().enumerate() {
            let days = calendar::DAYS
                .iter()
                .zip(rule.days)
                .filter_map(|(label, on)| on.then_some(*label))
                .collect::<Vec<_>>()
                .join(" ");
            let name = self.alias_for(&rule.template.phone, &rule.template.model);
            let upcoming = calendar::next(rule, chrono::Local::now())
                .map(jobs::display_time)
                .unwrap_or_default();
            ui.horizontal(|ui| {
                row_cell(ui, &rule.name, 190.);
                row_cell(ui, name, 135.);
                row_cell(ui, &format!("{}  {days}", rule.time), 150.);
                if rule.enabled {
                    status_badge(ui, &upcoming, OK);
                } else {
                    status_badge(ui, "Выключено", MUTED);
                }
                if ui
                    .button(if rule.enabled {
                        "Выключить"
                    } else {
                        "Включить"
                    })
                    .clicked()
                {
                    toggle = Some(i);
                }
            });
            if posting::is_check(&rule.template) {
                if let Some(result) = self
                    .jobs
                    .iter()
                    .rev()
                    .find(|job| job.rule_id == Some(rule.id))
                    .and_then(|job| job.result.as_ref())
                {
                    ui.label(format!(
                        "{} · {}",
                        jobs::display_time(result.at),
                        result.text
                    ));
                }
            }
            ui.separator();
        }
        if let Some(i) = toggle {
            self.rules[i].enabled = !self.rules[i].enabled;
            if let Err(e) = calendar::save(&self.rules) {
                self.rules[i].enabled = !self.rules[i].enabled;
                self.notice = format!("Расписание не сохранено • {e}");
            }
        }
        if self.rules.is_empty() {
            ui.label(
                "Правил пока нет. Отметьте устройства, выберите файл или сценарий и задайте время.",
            );
        }
        ui.add_space(12.);
        ui.heading("План сессий ленты");
        ui.label(
            RichText::new(
                "Окно, в которое программа сама запустит просмотр ленты на отмеченных телефонах. Время начала и длительность внутри окна выбираются случайно, чтобы сессии не шли минута в минуту.",
            )
            .color(MUTED),
        );
        ui.horizontal_wrapped(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.session_name).hint_text("Название плана"));
            ui.add(
                egui::TextEdit::singleline(&mut self.session_window)
                    .hint_text("Окно, например 21:00-22:00")
                    .desired_width(170.),
            );
            ui.add(
                egui::TextEdit::singleline(&mut self.session_minutes)
                    .hint_text("Минуты: 20-40")
                    .desired_width(110.),
            );
            ui.add(
                egui::TextEdit::singleline(&mut self.session_days)
                    .hint_text("Дни: каждый день, будни, пн, ср")
                    .desired_width(210.),
            );
            if ui.button("Добавить план").clicked() {
                self.add_session_plan();
            }
        });
        if !self.session_notice.is_empty() {
            ui.label(&self.session_notice);
        }
        let mut plan_toggle = None;
        let mut plan_remove = None;
        for (i, rule) in self.plan_rules.iter().enumerate() {
            let phone = rule.template.as_ref().map_or_else(
                || "—".to_owned(),
                |job| self.alias_for(&job.phone, &job.model).to_owned(),
            );
            ui.horizontal(|ui| {
                let mut enabled = rule.enabled;
                if ui.checkbox(&mut enabled, "").changed() {
                    plan_toggle = Some(i);
                }
                row_cell(ui, &rule.name, 160.);
                row_cell(ui, &phone, 130.);
                row_cell(ui, &rule.window, 120.);
                row_cell(
                    ui,
                    &format!("{}-{} мин", rule.minutes_min, rule.minutes_max),
                    110.,
                );
                row_cell(ui, &calendar::days_text(&rule.days), 130.);
                if ui.small_button("Удалить").clicked() {
                    plan_remove = Some(i);
                }
            });
        }
        if let Some(i) = plan_toggle {
            self.plan_rules[i].enabled = !self.plan_rules[i].enabled;
            self.save_session_plan();
        }
        if let Some(i) = plan_remove {
            self.plan_rules.remove(i);
            self.save_session_plan();
        }
        if !self.plan_rules.is_empty() {
            ui.add_space(8.);
            ui.label(RichText::new("План на сегодня").strong());
            let today = chrono::Local::now().date_naive();
            let mut by_phone: std::collections::BTreeMap<String, Vec<calendar::PlanRule>> =
                std::collections::BTreeMap::new();
            for rule in &self.plan_rules {
                if let Some(template) = &rule.template {
                    by_phone
                        .entry(template.phone.clone())
                        .or_default()
                        .push(rule.clone());
                }
            }
            for (phone, rules) in by_phone {
                let title = self
                    .rows
                    .iter()
                    .find(|row| row.identity.as_deref() == Some(phone.as_str()))
                    .map_or_else(|| phone.clone(), |row| self.device_title(row).to_owned());
                let slots = calendar::day_plan(today, &rules);
                if slots.is_empty() {
                    ui.label(RichText::new(format!("{title} — сегодня сессий нет")).color(MUTED));
                    continue;
                }
                for slot in slots {
                    ui.label(format!(
                        "{title} · {} · {} мин · {}",
                        jobs::display_time(slot.at),
                        (slot.seconds / 60).max(1),
                        slot.name
                    ));
                }
            }
        }
    }

    fn analytics_page(&mut self, ui: &mut egui::Ui) {
        use crate::posting::PLATFORMS;
        egui::CollapsingHeader::new("Разбор ленты").show(ui, |ui| self.content_summary(ui));
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut self.stats_by_post, false, "Аккаунты");
            ui.selectable_value(&mut self.stats_by_post, true, "Публикации");
        });

        for (index, platform) in PLATFORMS.iter().copied().enumerate() {
            ui.horizontal_wrapped(|ui| {
                ui.checkbox(&mut self.stats_targets[index], platform.detail().0);
                if self.stats_targets[index] {
                    ui.add(
                        egui::TextEdit::singleline(
                            self.stats_accounts.entry(platform).or_default(),
                        )
                        .desired_width(300.)
                        .hint_text("Точное имя аккаунта на экране (необязательно)"),
                    );
                }
            });
            if self.stats_by_post && self.stats_targets[index] {
                ui.add(
                    egui::TextEdit::multiline(self.stats_posts.entry(platform).or_default())
                        .desired_rows(2)
                        .desired_width(470.)
                        .hint_text("Точный заголовок или видимый ID, по одному в строке"),
                );
            }
        }
        ui.checkbox(
            &mut self.stats_open,
            "Открывать экран статистики автоматически",
        );
        ui.horizontal_wrapped(|ui| {
            ui.label("За какой период снимать");
            ui.add(
                egui::TextEdit::singleline(&mut self.stats_period)
                    .desired_width(260.)
                    .hint_text("пусто — как на экране; вчера, неделя, месяц, год, ДД.ММ.ГГГГ"),
            )
            .on_hover_text("Период, который нужно открыть на экране статистики телефона.");
        });
        ui.label(
            RichText::new(
                "Пусто — снимаю то, что открыто на экране телефона. Период выбирается на самом телефоне; если приложение не даёт выбрать, снимок сохранится с пометкой.",
            )
            .color(MUTED),
        );
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    self.jobs_available,
                    egui::Button::new("Собрать с отмеченных телефонов"),
                )
                .clicked()
            {
                self.enqueue_analytics();
            }
            if ui.button("Добавить в расписание").clicked() {
                self.calendar_kind = super::CalendarKind::Analytics;
                self.page = Page::Calendar;
            }
        });
        if self.stats_by_post {
            ui.label(RichText::new("Чтобы посчитать изменение, аккаунт и публикация должны совпадать с предыдущим снимком. Знак ≈ — число на экране телефона округлено.").color(MUTED));
        } else {
            ui.label(
                RichText::new("Без точного имени аккаунта динамика между снимками не считается.")
                    .color(MUTED),
            );
        }
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            for (days, label) in [(1, "Сутки"), (7, "Неделя"), (30, "Месяц")] {
                ui.selectable_value(&mut self.stats_days, days, label);
            }
            ui.add(
                egui::TextEdit::singleline(&mut self.stats_export)
                    .desired_width(220.)
                    .hint_text("Путь к новому CSV"),
            );
        });
        let since = jobs::now().saturating_sub(self.stats_days * 86400);
        let all = self
            .jobs
            .iter()
            .filter_map(|job| job.snapshot.as_ref().map(|value| (job, value)))
            .collect::<Vec<_>>();
        let mut rows = all
            .iter()
            .copied()
            .filter(|(_, shot)| {
                shot.timestamp >= since && shot.post.is_some() == self.stats_by_post
            })
            .collect::<Vec<_>>();
        rows.sort_by_key(|(_, shot)| std::cmp::Reverse(shot.timestamp));
        let mut export_notice = None;
        ui.label(
            RichText::new("В скобках — насколько значение изменилось по сравнению с предыдущим снимком того же аккаунта или публикации.")
                .color(MUTED),
        );
        ui.horizontal_wrapped(|ui| {
            ui.label(format!("Снимков статистики: {}", rows.len()));
            if ui
                .add_enabled(
                    !rows.is_empty() && !self.stats_export.trim().is_empty(),
                    egui::Button::new("Экспорт CSV"),
                )
                .clicked()
            {
                let filename = std::path::Path::new(self.stats_export.trim().trim_matches('"'));
                let export = rows
                    .iter()
                    .map(|(job, shot)| (self.alias_for(&job.phone, &job.model), *shot))
                    .collect::<Vec<_>>();
                export_notice = Some(
                    if filename
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("csv"))
                    {
                        match crate::analytics::export(filename, &export) {
                            Ok(()) => format!("Отчёт сохранён • {}", filename.display()),
                            Err(e) => format!("Экспорт не выполнен • {e}"),
                        }
                    } else {
                        "Укажите новый файл с расширением .csv".into()
                    },
                );
            }
        });
        let mut evidence = None;
        egui::ScrollArea::horizontal()
            .id_salt("metrics-table")
            .show(ui, |ui| {
                egui::Grid::new("metrics")
                    .striped(true)
                    .spacing([11., 7.])
                    .show(ui, |ui| {
                        for label in ["Площадка", "Телефон / аккаунт", "Получено", "Период"]
                        {
                            ui.label(RichText::new(label).color(MUTED));
                        }
                        if self.stats_by_post {
                            ui.label(RichText::new("Публикация").color(MUTED));
                            for (_, label) in crate::analytics::POST_METRICS {
                                ui.label(RichText::new(label).color(MUTED));
                            }
                        } else {
                            for label in ["Подписчики", "Просмотры", "Лайки"]
                            {
                                ui.label(RichText::new(label).color(MUTED));
                            }
                        }
                        ui.label("");

                        ui.end_row();
                        for (job, shot) in rows.iter().take(250) {
                            let before = all
                                .iter()
                                .filter(|(prior, other)| {
                                    prior.phone == job.phone
                                        && other.timestamp < shot.timestamp
                                        && shot.shares_series(other)
                                })
                                .max_by_key(|(_, other)| other.timestamp)
                                .map(|(_, other)| *other);
                            row_cell(ui, shot.platform.detail().0, 115.);
                            let phone = self.alias_for(&job.phone, &job.model);
                            let who = shot.account.as_deref().map_or_else(
                                || phone.to_owned(),
                                |name| format!("{phone} / {name}"),
                            );
                            row_cell(ui, &who, 140.);
                            ui.label(jobs::display_time(shot.timestamp));

                            if let Some(post) = &shot.post {
                                ui.label(post.window.map_or("—".into(), |window| window.label()));
                                row_cell(ui, &post.identity, 160.);
                                for (metric, _) in crate::analytics::POST_METRICS {
                                    let change = before
                                        .and_then(|previous| shot.post_delta(previous, metric));
                                    let text = post.metrics.get(&metric).map_or_else(
                                        || "—".into(),
                                        |reading| {
                                            let display = reading.display();
                                            change.map_or_else(
                                                || display.clone(),
                                                |delta| format!("{display} ({delta:+})"),
                                            )
                                        },
                                    );
                                    ui.label(text);
                                }
                            } else {
                                let requested = shot
                                    .target
                                    .as_deref()
                                    .and_then(crate::analytics::StatsPeriod::parse)
                                    .map(|value| {
                                        crate::analytics::period_phrase(
                                            value,
                                            chrono::Local::now().date_naive(),
                                        )
                                    });
                                let hint = match (&requested, shot.note.is_empty()) {
                                    (Some(text), true) => text.clone(),
                                    (Some(text), false) => format!("{text}\n{}", shot.note),
                                    (None, true) => String::new(),
                                    (None, false) => shot.note.clone(),
                                };
                                ui.label(
                                    shot.period.map_or("—".into(), |days| format!("{days} дн.")),
                                )
                                .on_hover_text(hint);
                                for (n, value) in shot.values().into_iter().enumerate() {
                                    let change = before.and_then(|previous| {
                                        crate::analytics::delta(shot, previous, n)
                                    });
                                    let text = value.map_or("—".into(), |value| {
                                        change.map_or(value.to_string(), |d| {
                                            format!("{value} ({d:+})")
                                        })
                                    });
                                    ui.label(text);
                                }
                            }

                            if ui.small_button("Снимок").clicked() {
                                evidence = Some(shot.evidence.clone());
                            }
                            ui.end_row();
                        }
                    });
            });
        if rows.is_empty() {
            ui.label("За выбранный период снимков ещё нет.");
        }
        if let Some(message) = export_notice {
            self.notice = message;
        }
        if let Some(path) = evidence {
            let result = (|| -> Result<egui::TextureHandle, Box<dyn std::error::Error>> {
                let decoded = image::open(&path)?.to_rgba8();
                let color = egui::ColorImage::from_rgba_unmultiplied(
                    [decoded.width() as usize, decoded.height() as usize],
                    &decoded,
                );
                Ok(ui
                    .ctx()
                    .load_texture("analytics-evidence", color, Default::default()))
            })();
            match result {
                Ok(texture) => self.stats_evidence = Some((texture, path)),
                Err(e) => self.notice = format!("Снимок недоступен • {e}"),
            }
        }
        if let Some((texture, path)) = &self.stats_evidence {
            ui.separator();
            ui.label(path.display().to_string());
            let size = texture.size_vec2();
            let scale = 1_f32.min(540. / size.y).min(ui.available_width() / size.x);
            ui.add(egui::Image::new(texture).fit_to_exact_size(size * scale));
            if ui.button("Закрыть снимок").clicked() {
                self.stats_evidence = None;
            }
        }
    }

    fn content_summary(&mut self, ui: &mut egui::Ui) {
        let focused = self
            .rows
            .get(self.focus)
            .and_then(|row| row.identity.clone());
        if focused.is_some() {
            ui.checkbox(&mut self.content_all_phones, "Все телефоны");
        }
        let phone = if self.content_all_phones {
            None
        } else {
            focused
        };
        let days = self.stats_days;
        if self.content_view.as_ref().is_none_or(|view| {
            view.phone != phone
                || view.days != days
                || view.updated.elapsed() >= Duration::from_secs(3)
        }) {
            let since = jobs::now().saturating_sub(days * 86400);
            let summary = crate::content::Store::profile()
                .and_then(|store| store.summary(phone.as_deref(), since))
                .map_err(|error| error.to_string());
            self.content_view = Some(ContentView {
                phone,
                days,
                updated: Instant::now(),
                summary,
            });
        }
        match &self.content_view.as_ref().unwrap().summary {
            Ok(report) => {
                ui.label(format!(
                    "За {days} дн. · разобрано {} · ожидают {}",
                    report.complete, report.pending
                ));
                if let Some(problem) = &report.problem {
                    ui.label(RichText::new(problem).color(MUTED));
                }
                if !report.categories.is_empty() {
                    ui.horizontal_wrapped(|ui| {
                        for (category, count) in &report.categories {
                            ui.label(format!("{category} · {count}"));
                        }
                    });
                }
                for clip in &report.recent {
                    ui.separator();
                    ui.horizontal_wrapped(|ui| {
                        ui.label(clip.platform.title());
                        ui.label(self.alias_for(&clip.phone, "Телефон"));
                        ui.label(jobs::display_time(clip.at));
                        ui.label(RichText::new(&clip.result.topic).strong());
                        if let Some(true) = clip.result.sponsored {
                            ui.label("Реклама");
                        }
                        if !clip.result.language.is_empty() {
                            ui.label(&clip.result.language);
                        }
                    });
                    if !clip.result.onscreen.is_empty() {
                        ui.label(RichText::new(&clip.result.onscreen).color(MUTED));
                    }
                }
            }
            Err(error) => {
                ui.label(format!("Разбор ленты недоступен · {error}"));
            }
        }
    }

    fn summary_page(&mut self, ui: &mut egui::Ui) {
        ui.label(
            RichText::new(
                "Сводка по всем заданиям. «Проверить» — связь оборвалась на середине, нужно посмотреть экран телефона.",
            )
            .color(MUTED),
        );
        ui.add_space(6.);
        let stats = [
            ("Ожидают", Status::Waiting),
            ("В работе", Status::Running),
            ("Выполнено", Status::Done),
            ("Проверить", Status::Uncertain),
        ];
        ui.horizontal_wrapped(|ui| {
            for (label, state) in stats {
                egui::Frame::new()
                    .fill(SURFACE)
                    .corner_radius(7)
                    .inner_margin(14)
                    .show(ui, |ui| {
                        ui.set_min_width(105.);
                        ui.label(
                            RichText::new(
                                self.jobs
                                    .iter()
                                    .filter(|job| job.status == state)
                                    .count()
                                    .to_string(),
                            )
                            .size(30.)
                            .color(job_color(state)),
                        );
                        ui.label(RichText::new(label).color(MUTED));
                    });
            }
        });
        let mut per_device = std::collections::BTreeMap::new();
        for job in &self.jobs {
            let key = (job.phone.as_str(), job.model.as_str());
            let counts = per_device.entry(key).or_insert([0usize; 3]);
            counts[0] += 1;
            counts[1] += usize::from(job.status == Status::Done);
            counts[2] += usize::from(job.status == Status::Uncertain);
        }
        ui.add_space(14.);
        egui::Grid::new("summary").striped(true).show(ui, |ui| {
            for label in ["Телефон", "Всего заданий", "Выполнено", "Требуют проверки"]
            {
                ui.label(RichText::new(label).color(MUTED));
            }
            ui.end_row();
            for ((identity, model), counts) in per_device {
                ui.label(self.alias_for(identity, model));
                for count in counts {
                    ui.label(count.to_string());
                }
                ui.end_row();
            }
        });
        ui.add_space(14.);
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Сводка по ленте").strong());
            for (index, title) in [(0u8, "за сутки"), (1, "за неделю"), (2, "за месяц")] {
                ui.selectable_value(&mut self.summary_period, index, title);
            }
            if ui.button("Обновить").clicked() {
                self.summary_shown = None;
            }
        });
        let period = match self.summary_period {
            1 => crate::bot::daystats::Period::Week,
            2 => crate::bot::daystats::Period::Month,
            _ => crate::bot::daystats::Period::Day,
        };
        if self.summary_shown != Some(period) {
            self.summary_text = crate::bot::daystats::summary_text(period, None, jobs::now());
            self.summary_shown = Some(period);
        }
        egui::Frame::new()
            .fill(CANVAS)
            .corner_radius(8)
            .inner_margin(10)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(self.summary_text.as_str());
            });
    }

    fn watched_page(&mut self, ui: &mut egui::Ui) {
        let focused = self.rows.get(self.focus).and_then(|row| {
            row.identity
                .as_ref()
                .map(|id| (id.clone(), row.model.clone()))
        });
        let mut selected = self.watch_identity.clone();
        ui.horizontal_wrapped(|ui| {
            if let Some((id, model)) = &focused {
                if ui.button(format!("Настроить {model}")).clicked() {
                    selected = Some(id.clone());
                }
            }
            egui::ComboBox::from_id_salt("watched_device")
                .selected_text(
                    selected
                        .as_ref()
                        .and_then(|id| self.preferences.watch.get(id))
                        .map_or("Сохранённые папки", |rule| {
                            rule.model.as_str()
                        }),
                )
                .show_ui(ui, |ui| {
                    for (id, rule) in &self.preferences.watch {
                        let name = self.preferences.aliases.get(id).unwrap_or(&rule.model);
                        ui.selectable_value(&mut selected, Some(id.clone()), name);
                    }
                });
        });
        if selected != self.watch_identity {
            self.watch_identity = selected.clone();
            self.watch_edit = selected
                .as_ref()
                .map(|id| {
                    self.preferences.watch.get(id).cloned().unwrap_or_else(|| {
                        let model = focused
                            .as_ref()
                            .filter(|(focus, _)| focus == id)
                            .map_or_else(|| id.clone(), |(_, model)| model.clone());
                        super::watch::Rule {
                            model,
                            targets: std::collections::BTreeSet::from([
                                super::posting::Platform::TikTok,
                            ]),
                            ..Default::default()
                        }
                    })
                })
                .unwrap_or_default();
        }
        let Some(phone) = selected else {
            ui.label("Выберите подключённый телефон или уже сохранённое правило папки.");
            return;
        };
        ui.heading(&self.watch_edit.model);
        ui.label("Папка с видео на компьютере");
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.watch_edit.folder)
                    .desired_width(460.)
                    .hint_text(r"Полный путь к папке, например F:\Входящие\Телефон 1"),
            );
            if ui.button("Открыть папку").clicked() {
                let folder = std::path::Path::new(self.watch_edit.folder.trim());
                if !folder.is_absolute() || !folder.is_dir() {
                    self.notice = "Папка недоступна".into();
                } else if let Err(error) = std::process::Command::new("explorer.exe")
                    .arg(folder)
                    .spawn()
                {
                    self.notice = format!("Не удалось открыть папку • {error}");
                }
            }
        });
        ui.checkbox(
            &mut self.watch_edit.enabled,
            "Проверять папку, пока открыт PhoneHub",
        );
        ui.label("Площадки по умолчанию");
        ui.horizontal_wrapped(|ui| {
            for platform in super::posting::PLATFORMS {
                let mut selected = self.watch_edit.targets.contains(&platform);
                if ui.checkbox(&mut selected, platform.detail().0).changed() {
                    if selected {
                        self.watch_edit.targets.insert(platform);
                    } else {
                        self.watch_edit.targets.remove(&platform);
                    }
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.radio_value(&mut self.watch_edit.publish, false, "Пробный проход")
                .on_hover_text("Видео готовится на телефоне, но кнопка публикации не нажимается.");
            ui.radio_value(
                &mut self.watch_edit.publish,
                true,
                "Автоматическая публикация по правилу",
            )
            .on_hover_text("Видео сразу публикуется на выбранных площадках без подтверждения.");
        });
        if self.watch_edit.publish {
            ui.horizontal_wrapped(|ui| {
                ui.label("Аудитория для YouTube Shorts");
                ui.radio_value(&mut self.watch_edit.audience, None, "Не выбрана");
                ui.radio_value(&mut self.watch_edit.audience, Some(true), "Для детей");
                ui.radio_value(&mut self.watch_edit.audience, Some(false), "Не для детей");
            });
        }
        ui.label(
            RichText::new(
                "Рядом с видео можно положить текстовый файл с тем же именем: ролик.mp4 → ролик.txt. В нём пишут строки «куда: рилс, тикток», «когда: завтра 18:30», «описание: текст подписи». Нераспознанные строки попадут в подпись. Файлы остаются в папке.",
            )
            .color(MUTED),
        );
        if ui.button("Сохранить правило").clicked() {
            let mut rule = self.watch_edit.clone();
            rule.folder = rule.folder.trim().trim_matches('"').to_owned();
            self.notice = match self.save_watch_rule(&phone, rule) {
                Ok(()) => "Правило папки сохранено".into(),
                Err(error) => format!("Правило не сохранено • {error}"),
            };
        }
        if let Some(status) = self.watch_status.get(&phone) {
            ui.label(status);
        } else if self
            .preferences
            .watch
            .get(&phone)
            .is_some_and(|rule| rule.enabled)
        {
            ui.label("Проверка папки включена");
        }
    }

    fn backup_page(&mut self, ui: &mut egui::Ui) {
        if self.backup_profiles.is_empty() && self.backup_notice.is_empty() {
            self.refresh_profiles();
        }
        ui.heading("Копирование и восстановление");
        ui.add_enabled_ui(self.backup_pending.is_none(), |ui| {
            ui.label("Для сохранения укажите папку назначения. Для восстановления укажите папку готовой копии.");
            ui.add(egui::TextEdit::singleline(&mut self.backup_folder)
                .desired_width(520.)
                .hint_text(r"Полный путь, например F:\Копии PhoneHub"));
            ui.horizontal_wrapped(|ui| {
                if ui
                    .button("Создать копию")
                    .on_hover_text("Сохранить настройки, очередь заданий, расписание, подборку ссылок и материалы в указанную папку.")
                    .clicked()
                {
                    self.run_backup(false);
                }
                if ui
                    .button("Восстановить в отдельный профиль")
                    .on_hover_text("Текущие данные не перезаписываются: копия откроется в новом профиле.")
                    .clicked()
                {
                    self.run_backup(true);
                }
            });
        });
        if !self.backup_notice.is_empty() {
            ui.label(&self.backup_notice);
        }
        ui.separator();
        ui.heading("Профиль");
        ui.label(
            RichText::new(
                "Профиль — отдельный набор настроек, очереди заданий и расписания. Восстановленная копия открывается в новом профиле, а текущие данные остаются нетронутыми.",
            )
            .color(MUTED),
        );
        let label = |id: &str| {
            self.backup_profiles
                .iter()
                .find(|profile| profile.id == id)
                .map_or_else(
                    || {
                        if id.is_empty() {
                            "Не выбран".into()
                        } else {
                            id.to_owned()
                        }
                    },
                    |profile| profile.label.clone(),
                )
        };
        ui.label(format!("Открыт • {}", label(&self.profile_current)));
        ui.label(format!(
            "При следующем запуске • {}",
            label(&self.profile_next)
        ));
        let selected = label(&self.profile_selected);
        ui.horizontal_wrapped(|ui| {
            egui::ComboBox::from_id_salt("backup_profile")
                .selected_text(selected)
                .show_ui(ui, |ui| {
                    for profile in &self.backup_profiles {
                        ui.selectable_value(
                            &mut self.profile_selected,
                            profile.id.clone(),
                            &profile.label,
                        );
                    }
                });
            if ui
                .add_enabled(
                    !self.profile_selected.is_empty() && self.profile_selected != self.profile_next,
                    egui::Button::new("Использовать при следующем запуске"),
                )
                .clicked()
            {
                self.set_next_profile();
            }
        });
        ui.label("Восстановленный профиль открывается с очередью на паузе и выключенными правилами расписания и входящих папок.");
    }

    fn settings_page(&mut self, ui: &mut egui::Ui) {
        let selected = self
            .rows
            .get(self.focus)
            .and_then(|row| row.identity.clone());
        ui.heading("Подключение");
        ui.label(
            RichText::new(
                "Обычная работа идёт с главной страницы. Здесь собраны настройки подключения, автозапуска, нейросети и обслуживания.",
            )
            .color(MUTED),
        );
        ui.add_space(6.);
        if ui
            .checkbox(
                &mut self.auto_connect,
                "Переводить отмеченные устройства без передачи файлов в AOA",
            )
            .on_hover_text("Нужно, чтобы управлять телефонами по кабелю. Файлы при этом не передаются.")
            .changed()
        {
            self.persist_preferences();
        }
        let mut paused = self.preferences.queue_paused;
        if ui
            .checkbox(&mut paused, "Пауза очереди")
            .on_hover_text("Временно остановить отправку заданий на все телефоны. Задания останутся в очереди.")
            .changed()
        {
            self.set_queue_pause(paused);
        }
        ui.add_space(12.);
        ui.collapsing("Сетевое подключение", |ui| {
            ui.label(
                RichText::new(
                    "Чтобы телефоны подключались по сети, запустите сервер и один раз привяжите телефон по USB. Дальше кабель не нужен.",
                )
                .color(MUTED)
                .size(12.),
            );
            let running = self.network.running();
            ui.horizontal(|ui| {
                ui.add_enabled(
                    !running,
                    egui::TextEdit::singleline(&mut self.network_address)
                        .hint_text("192.168.1.10:8443")
                        .desired_width(165.),
                );
                if ui
                    .button(if running {
                        "Остановить"
                    } else {
                        "Запустить"
                    })
                    .clicked()
                {
                    if running {
                        self.network.stop();
                        self.preferences.network_enabled = false;
                        self.persist_preferences();
                        self.network_notice = "Сеть остановлена".into();
                    } else {
                        match self
                            .network_address
                            .trim()
                            .parse()
                            .map_err(std::io::Error::other)
                            .and_then(|address| self.network.start(address))
                        {
                            Ok(()) => {
                                self.preferences.network_enabled = true;
                                self.persist_preferences();
                                self.network_notice =
                                    "Сеть запущена. Привяжите телефон по USB.".into();
                                self.refresh();
                            }
                            Err(error) => {
                                self.network_notice = format!("Сеть не запустилась • {error}")
                            }
                        }
                    }
                }
            });
            if let Some(row) = self.rows.get(self.focus) {
                let active = row.identity.as_ref().is_some_and(|id| {
                    self.jobs
                        .iter()
                        .any(|job| &job.phone == id && job.status == Status::Running)
                });
                let can_pair = running && row.ready && row.phone.aoa && !active;
                if ui
                    .add_enabled(
                        can_pair,
                        egui::Button::new("Привязать выбранный телефон по USB"),
                    )
                    .clicked()
                {
                    if let Some((tx, _)) = &row.pipe {
                        self.network_notice = if tx.try_send("pair-network".into()).is_ok() {
                            "Привязка отправлена в очередь телефона".into()
                        } else {
                            "Телефон занят. Повторите позже.".into()
                        };
                    }
                }
                if row.phone.paired.is_some()
                    && ui
                        .add_enabled(!active, egui::Button::new("Снять привязку"))
                        .clicked()
                {
                    self.network_notice = match self.network.forget(&row.phone.key) {
                        Ok(()) => {
                            self.refresh();
                            "Сетевая привязка снята".into()
                        }
                        Err(error) => format!("Не удалось снять привязку • {error}"),
                    };
                }
            }
            if !self.network_notice.is_empty() {
                ui.label(&self.network_notice);
            }
        });
        ui.add_space(12.);
        self.autostart_section(ui);
        ui.add_space(12.);
        self.vision_section(ui);
        ui.add_space(12.);
        self.mdm_settings(ui, selected.as_deref());
        ui.add_space(12.);
        ui.heading("Имя и группа телефона");
        if self.editing_identity != selected {
            self.alias_edit = selected
                .as_ref()
                .and_then(|id| self.preferences.aliases.get(id))
                .cloned()
                .unwrap_or_default();
            self.group_edit = selected
                .as_ref()
                .and_then(|id| self.preferences.groups.get(id))
                .cloned()
                .unwrap_or_default();
            self.editing_identity = selected.clone();
        }
        let Some(identity) = selected else {
            ui.label("Подключите телефон и выберите его на вкладке устройств.");
            return;
        };
        let mut paused = self.preferences.paused_phones.contains(&identity);
        if ui
            .checkbox(&mut paused, "Пауза очереди для этого телефона")
            .changed()
        {
            match self.set_phone_pause(&identity, paused) {
                Ok(()) => {
                    self.notice = if paused {
                        "Очередь телефона поставлена на паузу".into()
                    } else {
                        "Очередь телефона возобновлена".into()
                    }
                }
                Err(e) => self.notice = format!("Пауза не сохранена • {e}"),
            }
        }
        if let Some(row) = self.rows.get(self.focus) {
            ui.label(RichText::new(format!("{} • {}", row.model, row.phone.key)).color(MUTED));
        }
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.alias_edit)
                    .hint_text("Имя")
                    .char_limit(48),
            );
            ui.add(
                egui::TextEdit::singleline(&mut self.group_edit)
                    .hint_text("Группа")
                    .char_limit(48),
            );
            if ui.button("Сохранить").clicked() {
                for (text, field) in [
                    (&self.alias_edit, &mut self.preferences.aliases),
                    (&self.group_edit, &mut self.preferences.groups),
                ] {
                    if text.trim().is_empty() {
                        field.remove(&identity);
                    } else {
                        field.insert(identity.clone(), text.trim().into());
                    }
                }
                self.persist_preferences();
            }
        });
    }
}

impl Hub {
    fn inbox_page(&mut self, ui: &mut egui::Ui) {
        ui.label(
            RichText::new(
                "Привязка Telegram-бота к телефону: токен, разрешённый чат и темы. Пока бот запущен, настройки не меняются — сначала остановите приём.",
            )
            .color(MUTED),
        );
        ui.add_space(6.);
        let choices =
            self.inboxes
                .iter()
                .map(|(id, session)| {
                    let phone = session.settings.phone.as_deref().map_or(
                        "Без телефона",
                        |phone| {
                            let model = self
                                .rows
                                .iter()
                                .find(|row| row.identity.as_deref() == Some(phone))
                                .map_or("Телефон", |row| row.model.as_str());
                            self.alias_for(phone, model)
                        },
                    );
                    (id.clone(), format!("{phone} · {id}"))
                })
                .collect::<Vec<_>>();
        let mut selected = self.inbox_selected.clone();
        let title = choices
            .iter()
            .find(|(id, _)| Some(id) == selected.as_ref())
            .map_or("Новая привязка", |(_, title)| title.as_str());
        ui.horizontal_wrapped(|ui| {
            egui::ComboBox::from_id_salt("telegram-bot-selection")
                .selected_text(title)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut selected, None, "Новая привязка");
                    for (id, label) in &choices {
                        ui.selectable_value(&mut selected, Some(id.clone()), label);
                    }
                });
            let online = self
                .inboxes
                .values()
                .filter(|session| session.writer().is_some())
                .count();
            ui.label(format!("Запущено ботов: {online}"));
        });
        if selected != self.inbox_selected {
            self.select_bot(selected);
        }
        let enabled = self
            .inbox_selected
            .as_ref()
            .and_then(|id| self.inboxes.get(id))
            .is_some_and(|session| session.connection.is_some());
        let viewed = self
            .rows
            .get(self.focus)
            .and_then(|row| row.identity.clone());
        ui.add_enabled_ui(!enabled, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.inbox_token)
                        .password(true)
                        .hint_text(if self.inbox_selected.is_some() { "Новый токен, если прежний изменился" } else { "Токен Telegram-бота" })
                        .desired_width(270.),
                );
                ui.add(
                    egui::TextEdit::singleline(&mut self.inbox_chat)
                        .hint_text("ID разрешённого чата")
                        .desired_width(170.),
                );
                ui.add(
                    egui::TextEdit::singleline(&mut self.inbox_owner)
                        .hint_text("ID владельца")
                        .desired_width(145.),
                );
            });
            ui.horizontal_wrapped(|ui| {
                ui.checkbox(
                    &mut self.inbox_config.commands,
                    "Отвечать на команды владельца",
                );
                ui.checkbox(
                    &mut self.inbox_config.notifications,
                    "Уведомлять о результатах",
                );
                if ui
                    .add_enabled(
                        viewed.is_some(),
                        egui::Button::new("Привязать выбранный телефон"),
                    )
                    .clicked()
                {
                    self.inbox_config.phone = viewed.clone();
                }
                if let Some(phone) = &self.inbox_config.phone {
                    ui.label(self.alias_for(phone, "Телефон привязан"));
                }
            });
            ui.checkbox(&mut self.inbox_config.posting, "Публикации из Telegram после подтверждения владельцем");
            ui.collapsing("Темы Telegram", |ui| {
                ui.horizontal_wrapped(|ui| {
                    for (title, value) in [
                        ("Видео", &mut self.inbox_topic_video),
                        ("Ссылки", &mut self.inbox_topic_links),
                        ("Команды", &mut self.inbox_topic_commands),
                        ("Уведомления", &mut self.inbox_topic_notices),
                        ("Запасы", &mut self.inbox_topic_stock),
                        ("Архив", &mut self.inbox_topic_archive),
                    ] {
                        ui.label(title);
                        ui.add(
                            egui::TextEdit::singleline(value)
                                .hint_text("ID темы")
                                .desired_width(85.),
                        );
                    }
                });
            });
            ui.checkbox(
                &mut self.inbox_config.archive_delete,
                "Удалять из запасов после подтверждения архива",
            );

            ui.collapsing("Подборка ссылок", |ui| {
                ui.checkbox(&mut self.inbox_config.digest.share_saved, "Разрешить этому боту отправлять общую подборку ссылок");
                if self.inbox_config.digest.share_saved {
                    ui.horizontal_wrapped(|ui| {
                        ui.add(egui::TextEdit::singleline(&mut self.inbox_digest_times)
                            .hint_text("Часы Windows через запятую, например 13:00, 21:00")
                            .desired_width(300.));
                        ui.add(egui::TextEdit::singleline(&mut self.inbox_digest_topic)
                            .hint_text("ID темы подборки")
                            .desired_width(140.));
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.label("Минимум новых ссылок");
                        ui.add(egui::DragValue::new(&mut self.inbox_config.digest.minimum).range(1..=200));
                    });
                    ui.label("Без расписания — отправка по запросу. Если тема подборки пуста, используется тема ссылок.");
                }
            });

            ui.collapsing("Итог дня", |ui| {
                ui.checkbox(
                    &mut self.inbox_config.daystats.enabled,
                    "Присылать итог дня в Telegram",
                );
                if self.inbox_config.daystats.enabled {
                    ui.horizontal_wrapped(|ui| {
                        ui.label("Время");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.inbox_config.daystats.hour)
                                .hint_text("ЧЧ:ММ")
                                .desired_width(90.),
                        );
                    });
                }
                ui.label("Итог за вчерашние сутки. Время можно поменять командой /stats каждый день 10:00, выключить — /stats каждый день выкл.");
            });

            ui.collapsing("Сервер Bot API", |ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.inbox_config.endpoint)
                        .hint_text("Адрес Bot API")
                        .desired_width(370.),
                );
                ui.add(
                    egui::TextEdit::singleline(&mut self.inbox_config.media_root)
                        .hint_text("Папка файлов локального Bot API")
                        .desired_width(370.),
                );
            });
            if ui.add_enabled(self.bot_book.is_some(), egui::Button::new("Запустить бота")).clicked() {
                let result = (|| -> Result<(), String> {
                    let parse = |value: &str| -> Result<Option<i64>, String> {
                        if value.trim().is_empty() {
                            Ok(None)
                        } else {
                            value
                                .trim()
                                .parse::<i64>()
                                .map(Some)
                                .map_err(|_| "ID должен быть числом".into())
                        }
                    };
                    let mut settings = self.inbox_config.clone();
                    let previous_target = (settings.chat, settings.digest.topic.or(settings.links_topic));
                    settings.chat = parse(&self.inbox_chat)?.unwrap_or(0);
                    settings.owner = parse(&self.inbox_owner)?;
                    settings.video_topic = parse(&self.inbox_topic_video)?;
                    settings.links_topic = parse(&self.inbox_topic_links)?;
                    settings.commands_topic = parse(&self.inbox_topic_commands)?;
                    settings.notices_topic = parse(&self.inbox_topic_notices)?;
                    settings.stock_topic = parse(&self.inbox_topic_stock)?;
                    settings.archive_topic = parse(&self.inbox_topic_archive)?;
                    settings.digest.topic = parse(&self.inbox_digest_topic)?;
                    let times = crate::digest::parse_times(&self.inbox_digest_times)?;
                    if settings.digest.share_saved
                        && (settings.digest.since == 0 || times != settings.digest.times
                            || previous_target != (settings.chat, settings.digest.topic.or(settings.links_topic)))
                    {
                        settings.digest.since = jobs::now();
                    }
                    if !settings.digest.share_saved {
                        settings.digest.since = 0;
                    }
                    settings.digest.times = times;
                    self.start_bot(settings)
                })();
                if let Err(message) = result {
                    self.inbox_status = message;
                }
            }
        });
        if !self.inbox_status.is_empty() {
            ui.label(RichText::new(&self.inbox_status).color(MUTED));
        }
        let Some(id) = self.inbox_selected.clone() else {
            return;
        };
        let Some(session) = self.inboxes.get_mut(&id) else {
            return;
        };
        let mut stop = false;
        let mut remove = false;
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(&session.status).color(MUTED));
            if session.writer().is_some() {
                stop = ui.button("Остановить приём").clicked();
            }
            if session.connection.is_none() {
                remove = ui.button("Снять привязку").clicked();
            }
        });
        if stop || remove {
            let result = if stop {
                self.stop_bot(&id)
            } else {
                self.remove_bot(&id)
            };
            if let Err(message) = result {
                self.inbox_status = message;
            }
            return;
        }
        ui.separator();
        if session.writer().is_some() && session.settings.digest.share_saved {
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(
                        !session.digest_pending,
                        egui::Button::new("Отправить новые ссылки сейчас"),
                    )
                    .clicked()
                {
                    let thread = session
                        .settings
                        .digest
                        .topic
                        .or(session.settings.links_topic);
                    session.queue_digest(
                        crate::digest::Mode::SendNow,
                        thread,
                        self.library_available.then_some(self.library.as_slice()),
                    );
                }
                if !session.digest_status.is_empty() {
                    ui.label(&session.digest_status);
                }
            });
        }
        if session.items.is_empty() {
            ui.label("Нет входящих материалов.");
        }
        let mut queued = None;
        egui::ScrollArea::vertical()
            .id_salt(("telegram-items", &id))
            .max_height(540.)
            .show(ui, |ui| {
                for item in &session.items {
                    ui.horizontal(|ui| {
                        row_cell(ui, &item.title, 275.);
                        if let Some(topic) = item.thread {
                            ui.label(RichText::new(format!("Тема {topic}")).color(MUTED));
                        }
                        ui.label(RichText::new(jobs::display_time(item.date)).color(MUTED));
                        if let Some(source) = &item.source {
                            let status = session.archived.get(&source.message).map_or_else(
                                || {
                                    if session.archive_pending.contains(&source.message) {
                                        "Архивирование…"
                                    } else {
                                        "Запасы"
                                    }
                                },
                                |outcome| outcome.label(),
                            );
                            ui.label(status);
                        }
                        if let Some(path) = &item.path {
                            if item.cover.is_some() {
                                ui.label(RichText::new("С обложкой").color(MUTED));
                            }
                            if ui.button("Подготовить задачу").clicked() {
                                queued = Some((
                                    path.clone(),
                                    item.caption.clone(),
                                    item.source.clone(),
                                    item.cover.clone(),
                                ));
                            }
                        }
                        if let Some(url) = &item.link {
                            if ui.button("Копировать ссылку").clicked() {
                                ui.ctx().copy_text(url.clone());
                            }
                        }
                    });
                    if let Some(link) = &item.link {
                        ui.label(RichText::new(link).small().color(MUTED));
                    }
                    ui.separator();
                }
            });
        if let Some((path, caption, source, cover)) = queued {
            self.path = path.display().to_string();
            self.cover_path = cover.as_ref().map(|asset| asset.path.clone());
            let phone = session.settings.phone.clone();
            if let Some(phone) = phone.as_deref() {
                for row in &mut self.rows {
                    row.selected = row.identity.as_deref() == Some(phone);
                }
            }
            self.inbox_origin = Some(crate::bot_fleet::Origin {
                bot: id,
                path,
                phone,
                source,
                cover,
            });
            self.caption = caption;
            self.page = Page::Posts;
        }
    }
}

impl Hub {
    /// Насколько лента каждой соцсети уже настроена: последние 40 разобранных
    /// кадров телефона и отчёты его сессий.
    fn refresh_tuning(&mut self) {
        let Some(phone) = self.rows.get(self.focus).and_then(|row| row.identity.clone()) else {
            self.tuning.clear();
            self.tuning_phone = None;
            return;
        };
        if self.tuning_phone.as_deref() == Some(phone.as_str())
            && self
                .tuning_updated
                .is_some_and(|at| at.elapsed() < Duration::from_secs(5))
        {
            return;
        }
        self.tuning_phone = Some(phone.clone());
        self.tuning_updated = Some(Instant::now());
        let interests = self
            .preferences
            .interests
            .get(&phone)
            .cloned()
            .unwrap_or_default();
        let recent = crate::content::Store::profile()
            .and_then(|store| store.recent(Some(&phone), 240))
            .unwrap_or_default();
        let mut rows = Vec::new();
        for platform in [
            crate::feed::Platform::TikTok,
            crate::feed::Platform::Shorts,
            crate::feed::Platform::Reels,
        ] {
            let mut frames = 0_usize;
            let (mut language_hits, mut language_seen) = (0_usize, 0_usize);
            let (mut topic_hits, mut topic_seen) = (0_usize, 0_usize);
            for item in recent
                .iter()
                .filter(|item| item.platform == platform)
                .take(40)
            {
                let text = format!(
                    "{} {} {}",
                    item.caption, item.result.topic, item.result.onscreen
                );
                let class = crate::feed::classify_detailed(&text, &interests);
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
            let (likes, sessions) = self
                .jobs
                .iter()
                .filter(|job| job.phone == phone)
                .filter(|job| {
                    job.feed
                        .as_ref()
                        .is_some_and(|feed| feed.platform == platform)
                })
                .filter_map(|job| job.feed_report.as_ref())
                .fold((0_u32, 0_usize), |(likes, sessions), report| {
                    (likes + report.likes, sessions + 1)
                });
            rows.push(TuningRow {
                platform,
                frames,
                language_share: (language_seen > 0)
                    .then(|| language_hits as f32 / language_seen as f32),
                topic_share: (topic_seen > 0).then(|| topic_hits as f32 / topic_seen as f32),
                likes,
                sessions,
            });
        }
        self.tuning = rows;
    }

    fn feed_page(&mut self, ui: &mut egui::Ui) {
        use crate::feed::Platform;
        ui.horizontal_wrapped(|ui| {
            ui.label("Площадка");
            for platform in [Platform::TikTok, Platform::Shorts, Platform::Reels] {
                ui.selectable_value(&mut self.feed_platform, platform, platform.title());
            }
            ui.label("Длительность сессии");
            ui.add(
                egui::DragValue::new(&mut self.feed_minutes)
                    .range(1..=240)
                    .suffix(" мин"),
            )
            .on_hover_text("Сколько минут смотреть ленту за один запуск.");
        });
        egui::CollapsingHeader::new("Параметры запуска").show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.checkbox(&mut self.feed_open_app, "Открыть приложение и вкладку");
                ui.checkbox(&mut self.feed_recover, "Восстанавливать ленту");
                let mut mode = if self.feed_background { 2 } else { usize::from(self.feed_vision) };
                egui::ComboBox::from_id_salt("feed-frame-analysis")
                    .selected_text(["Разбор выключен", "Оценивать сразу", "Разбирать в фоне"][mode])
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut mode, 0, "Разбор выключен");
                        ui.selectable_value(&mut mode, 1, "Оценивать сразу");
                        ui.selectable_value(&mut mode, 2, "Разбирать в фоне");
                    }).response.on_hover_text("Фоновый разбор сохраняет кадры на ПК и отправляет их после включения анализа.");
                self.feed_vision = mode == 1;
                self.feed_background = mode == 2;
                ui.checkbox(&mut self.feed_lock_after, "Заблокировать после завершения");
            });
        });
        ui.separator();
        ui.heading("Что смотреть");
        ui.label(
            RichText::new(
                "Тема — своими словами, модель сверяет её с роликом по смыслу. Тем можно несколько через запятую, тогда достаточно совпадения по любой. Пусто — значит не проверять.",
            )
            .color(MUTED),
        );
        let device = self
            .rows
            .get(self.focus)
            .and_then(|row| row.identity.clone());
        if self.feed_editor_device != device {
            self.feed_edit = device
                .as_ref()
                .and_then(|id| self.preferences.interests.get(id))
                .cloned()
                .unwrap_or_default();
            self.feed_editor_device = device.clone();
        }
        ui.add_enabled_ui(device.is_some(), |ui| {
            ui.label("Тема (или несколько через запятую)");
            ui.add(
                egui::TextEdit::singleline(&mut self.feed_edit.topics)
                    .hint_text("коты, кулинария, мемы")
                    .desired_width(500.),
            );
            ui.label("Не смотреть — листаю сразу, даже если тема совпала (через запятую)");
            ui.add(
                egui::TextEdit::singleline(&mut self.feed_edit.excluded)
                    .hint_text("нейросети, мамы с детьми, пранки")
                    .desired_width(500.),
            );
            ui.label("Языки — подходит любой из указанных. Пусто — язык не проверяю.");
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.feed_edit.languages)
                        .hint_text("кириллица, латиница, ru, en")
                        .desired_width(250.),
                );
                if ui.button("Сохранить").clicked() {
                    if let Some(id) = device {
                        self.preferences
                            .interests
                            .insert(id, self.feed_edit.clone());
                        self.persist_preferences();
                    }
                }
            });
            ui.checkbox(
                &mut self.feed_edit.behavior.human,
                "Человекоподобное поведение",
            )
            .on_hover_text(
                "Паузы разной длины, лайки, редкие комментарии, «отвлечения» и досмотры. Без него — ровные паузы и только просмотр.",
            );
        });
        ui.separator();
        ui.heading("Насколько ленты уже настроены");
        ui.label(
            RichText::new(
                "Считаю по последним 40 разобранным кадрам и отчётам сессий выбранного телефона. Язык лента понимает быстрее, тему — медленнее.",
            )
            .color(MUTED),
        );
        self.refresh_tuning();
        for row in &self.tuning {
            ui.horizontal_wrapped(|ui| {
                row_cell(ui, row.platform.title(), 130.);
                ui.label(format!("кадров {}", row.frames))
                    .on_hover_text("Сколько кадров разобрано за последние сессии.");
                ui.label(match row.language_share {
                    Some(share) => format!("на нужном языке {}%", (share * 100.).round()),
                    None => "язык не проверяю".to_owned(),
                })
                .on_hover_text("Доля кадров на нужном языке.");
                ui.label(match row.topic_share {
                    Some(share) => format!("по теме {}%", (share * 100.).round()),
                    None => "тема не задана".to_owned(),
                })
                .on_hover_text("Доля кадров, подходящих под ваши темы.");
                ui.label(format!("сессий {} · лайков {}", row.sessions, row.likes))
                    .on_hover_text("Сессий — сколько раз запускался просмотр ленты. Лайков — сколько роликов отмечено.");
            });
        }
        if self.tuning.iter().all(|row| row.frames == 0) {
            ui.label(
                RichText::new(
                    "Разобранных кадров пока нет — включите разбор в параметрах запуска.",
                )
                .color(MUTED),
            );
        }
        ui.separator();
        ui.heading("Как это работает");
        ui.label(
            RichText::new(
                "Совпали тема и язык — смотрю 16–30 секунд и могу лайкнуть.\n\
                 Совпала тема, но язык чужой — 8–12 секунд, лайк вдвое реже.\n\
                 Тема не совпала — 4–7 секунд.\n\
                 Реклама или слово из списка «не смотреть» — листаю сразу, 1–3 секунды.\n\
                 Не понял, о чём ролик, — 8–12 секунд.\n\n\
                 Тема — своими словами: «кот» поймает и «котами», и «котёнок». Языки можно перечислить через запятую — подходит любой из них.\n\n\
                 «Человекоподобное поведение» добавляет паузы разной длины, лайки, редкие комментарии, «отвлечения» и досмотры. Без него — ровные паузы и только просмотр: 16, 2, 6 и 8 секунд.",
            )
            .color(MUTED),
        );
        ui.separator();
        ui.heading("Последние сессии");
        ui.label(
            RichText::new(
                "Сессия — один запуск просмотра ленты. Проверок — сколько роликов проверено, свайпов — сколько раз листали дальше. Оценок — сколько раз модель подтвердила, что открыта лента; без ответа — модель не ответила; остановок — модель увидела чужой экран, и свайп был остановлен. Возвраты — сколько раз удалось вернуться в ленту из числа попыток.",
            )
            .color(MUTED),
        );
        for job in self
            .jobs
            .iter()
            .rev()
            .filter(|job| job.feed.is_some())
            .take(30)
        {
            ui.horizontal_wrapped(|ui|{
                row_cell(ui,self.alias_for(&job.phone,&job.model),150.);
                if let Some(feed)=&job.feed{row_cell(ui,feed.platform.title(),135.);}
                ui.label(jobs::display_time(job.at));
                if let Some(report)=&job.feed_report{
                    if report.vision_checks + report.vision_misses + report.vision_vetoes > 0 {
                        ui.label(format!("Модель • оценок {} · без ответа {} · остановок {}",
                            report.vision_checks, report.vision_misses, report.vision_vetoes));
                    }
                    if report.background_frames + report.background_misses > 0 {
                        ui.label(format!("Фоновый разбор · кадров {} · пропущено {}",
                            report.background_frames, report.background_misses));
                    }
                    if report.recovery_attempts > 0 {
                        ui.label(format!("Возвраты {} из {}", report.recoveries, report.recovery_attempts));
                    }
                    if report.likes + report.comments + report.distractions + report.deep_watches
                        > 0
                    {
                        ui.label(format!(
                            "Лайков {} · Комментариев {} · Отвлечений {} · Досмотров {}",
                            report.likes,
                            report.comments,
                            report.distractions,
                            report.deep_watches
                        ));
                    }
                    ui.label(format!("{} с · Проверок {} · Свайпов {} · По теме {} · Исключено {} · Не определено {}",
                        report.seconds,report.samples,report.swipes,report.relevant,report.excluded,report.unknown));
                    status_badge(ui,&report.outcome,job_color(job.status));
                }else{status_badge(ui,if job.status==Status::Done{"Завершено"}else{job.status.label()},job_color(job.status));}
            });
        }
    }

    fn vision_section(&mut self, ui: &mut egui::Ui) {
        ui.heading("Нейросеть для разбора роликов");
        ui.label(
            RichText::new(
                "Модель смотрит на кадр и говорит, о чём ролик. Считать может сервер в своей сети или сервис по API.",
            )
            .color(MUTED),
        );
        ui.add_enabled_ui(self.api_receiver.is_none(), |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label("Ключ от сервиса");
                let hint = if self.vision_settings.has_key() {
                    "Ключ сохранён — впишите новый, чтобы сменить"
                } else {
                    "sk-…"
                };
                ui.add(
                    egui::TextEdit::singleline(&mut self.api_key)
                        .password(true)
                        .hint_text(hint)
                        .desired_width(360.),
                );
                if ui.button("Вставить ключ").clicked() {
                    self.insert_vision_key();
                }
            });
            ui.label(
                RichText::new(
                    "Этого достаточно: сервис, адрес и модель определятся по ключу, а анализ переключится на облако.",
                )
                .small()
                .color(MUTED),
            );
            ui.horizontal_wrapped(|ui| {
                ui.label("Где считать");
                let mut place = self.api_place.clone();
                egui::ComboBox::from_id_salt("vision-place")
                    .selected_text(if place == "local" {
                        "В своей сети"
                    } else {
                        "По API"
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut place, "local".into(), "В своей сети");
                        ui.selectable_value(&mut place, "api".into(), "По API");
                    });
                if place != self.api_place {
                    self.api_place = place;
                }
                if self.api_place == "api" {
                    ui.label("Сервис");
                    let mut service = self.api_service.clone();
                    egui::ComboBox::from_id_salt("vision-service")
                        .selected_text(crate::api::preset_title(&service))
                        .show_ui(ui, |ui| {
                            for (id, title, _, _) in crate::api::PRESETS {
                                ui.selectable_value(&mut service, id.to_owned(), title);
                            }
                        });
                    if service != self.api_service {
                        self.api_service = service.clone();
                        if let Some((_, url, model)) = crate::api::preset(&service) {
                            if !url.is_empty() {
                                self.api_url = url.to_owned();
                                self.api_model = model.to_owned();
                                self.api_manual_model = false;
                            }
                        }
                    }
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.label("Адрес");
                let hint = if self.api_place == "local" {
                    crate::api::LOCAL_URL
                } else {
                    "https://…/v1"
                };
                ui.add(
                    egui::TextEdit::singleline(&mut self.api_url)
                        .hint_text(hint)
                        .desired_width(430.),
                );
            });
            let preset_model = crate::api::preset(&self.api_service)
                .filter(|entry| !entry.2.is_empty() && self.api_place == "api")
                .map(|entry| entry.2);
            if let Some(preset_model) = preset_model {
                let mut manual = self.api_manual_model;
                let mut model = self.api_model.clone();
                ui.horizontal_wrapped(|ui| {
                    ui.label("Модель");
                    egui::ComboBox::from_id_salt("vision-model")
                        .selected_text(if manual {
                            "вписать имя модели вручную…"
                        } else {
                            preset_model
                        })
                        .show_ui(ui, |ui| {
                            if ui.selectable_label(!manual, preset_model).clicked() {
                                model = preset_model.to_owned();
                                manual = false;
                            }
                            if ui
                                .selectable_label(manual, "вписать имя модели вручную…")
                                .clicked()
                            {
                                manual = true;
                            }
                        });
                });
                if !manual {
                    self.api_model = model;
                }
                self.api_manual_model = manual;
            }
            ui.horizontal_wrapped(|ui| {
                ui.label("Имя модели");
                let changed = ui
                    .add(
                        egui::TextEdit::singleline(&mut self.api_model)
                            .hint_text("как она называется у сервиса")
                            .desired_width(300.),
                    )
                    .changed();
                if changed {
                    if let Some(preset_model) = preset_model {
                        self.api_manual_model = self.api_model.trim() != preset_model;
                    }
                }
            });
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(
                        self.api_models_receiver.is_none(),
                        egui::Button::new("Список моделей"),
                    )
                    .clicked()
                {
                    self.load_vision_models();
                }
                let models = self.api_models.clone();
                if !models.is_empty() {
                    let mut model = self.api_model.clone();
                    egui::ComboBox::from_id_salt("vision-models")
                        .selected_text("выбрать из списка…")
                        .show_ui(ui, |ui| {
                            for name in &models {
                                if ui.selectable_label(model == *name, name).clicked() {
                                    model = name.clone();
                                }
                            }
                        });
                    if model != self.api_model {
                        self.api_model = model;
                        self.api_manual_model = true;
                    }
                }
            });
            ui.collapsing("Очередь, повторы и резерв", |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label("Параллельных обращений к модели");
                    ui.add(egui::DragValue::new(&mut self.vision_settings.queue_slots).range(0..=64));
                    ui.label(
                        RichText::new("0 — авто: 1 в своей сети, 4 в облаке")
                            .small()
                            .color(MUTED),
                    );
                });
                ui.horizontal_wrapped(|ui| {
                    ui.label("Ждать свободной модели, с");
                    ui.add(
                        egui::DragValue::new(&mut self.vision_settings.queue_wait_secs)
                            .range(0..=3600),
                    );
                });
                ui.horizontal_wrapped(|ui| {
                    ui.label("Повторов при сбое");
                    ui.add(egui::DragValue::new(&mut self.vision_settings.retries).range(0..=5));
                    ui.label("Пауза, мс");
                    ui.add(
                        egui::DragValue::new(&mut self.vision_settings.retry_pause_ms)
                            .range(0..=60000),
                    );
                });
                ui.checkbox(
                    &mut self.vision_settings.fallback,
                    "Резервный локальный сервер, если облако недоступно",
                );
                if self.vision_settings.fallback {
                    ui.horizontal_wrapped(|ui| {
                        ui.label("Адрес резерва");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.vision_settings.fallback_url)
                                .hint_text(crate::api::LOCAL_URL)
                                .desired_width(430.),
                        );
                    });
                }
                ui.label(
                    RichText::new("Настройки применяются после кнопки «Сохранить».")
                        .small()
                        .color(MUTED),
                );
            });
            ui.horizontal_wrapped(|ui| {
                if ui.button("Сохранить").clicked() {
                    self.save_vision_draft(None);
                }
                if ui.button("Проверить API").clicked() {
                    self.check_vision_api();
                }
                if ui.button("Включить анализ кадров").clicked() {
                    self.enable_vision_analysis();
                }
                let active = self.vision.read().ok().and_then(|current| current.clone());
                if ui
                    .add_enabled(active.is_some(), egui::Button::new("Выключить анализ"))
                    .clicked()
                {
                    self.disable_vision_analysis();
                }
            });
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(
                        self.api_receiver.is_none(),
                        egui::Button::new("Разобрать накопленные кадры"),
                    )
                    .clicked()
                {
                    self.analyze_pending_frames();
                }
                ui.label(
                    RichText::new("Разбирает очередь фонового разбора по текущим настройкам модели.")
                        .small()
                        .color(MUTED),
                );
            });
            let active = self.vision.read().ok().and_then(|current| current.clone());
            if let Some(client) = active.filter(|client| client.active()) {
                ui.label(client.label());
                let frame = self.rows.get(self.focus).and_then(|row| row.frame.as_ref());
                if ui
                    .add_enabled(
                        frame.is_some(),
                        egui::Button::new("Отправить последний снимок на анализ"),
                    )
                    .clicked()
                {
                    if let Some((_, frame)) = frame {
                        let frame = frame.clone();
                        let platform = self.feed_platform;
                        let interests = self
                            .rows
                            .get(self.focus)
                            .and_then(|row| row.identity.as_ref())
                            .and_then(|id| self.preferences.interests.get(id))
                            .cloned()
                            .unwrap_or_default();
                        let (tx, rx) = std::sync::mpsc::channel();
                        self.api_receiver = Some(rx);
                        self.api_result = "Анализирую выбранный кадр…".into();
                        std::thread::spawn(move || {
                            let result = client
                                .wait_for_frame(client.queue_wait(), || false)
                                .ok_or_else(|| "Модель занята или анализ выключен".to_owned())
                                .and_then(|request| {
                                    request.review(&frame, platform, &interests, "")
                                })
                                .map(|result| {
                                    let screen = match result.screen {
                                        crate::feed::VisionScreen::Feed => "Лента",
                                        crate::feed::VisionScreen::Other => "Другой экран",
                                        crate::feed::VisionScreen::Unknown => "Экран не определён",
                                    };
                                    let relevance = match result.relevance {
                                        crate::feed::Verdict::Relevant => "по интересам",
                                        crate::feed::Verdict::Excluded => "исключённая тема",
                                        crate::feed::Verdict::Other => "другая тема",
                                        crate::feed::Verdict::Unknown => "тема не определена",
                                    };
                                    format!("{screen} • {relevance}")
                                });
                            let _ = tx.send(result);
                        });
                    }
                }
            }
        });
        ui.label(
            RichText::new(
                "Проверка API отправляет модели тестовый кадр с цветами и при отказе подбирает другую модель. При включённом анализе PhoneHub отправляет кадры из настроенных сессий и накопленные кадры фонового разбора.",
            )
            .color(MUTED),
        );
        ui.separator();
        ui.label(&self.api_result);
    }

    fn api_page(&mut self, ui: &mut egui::Ui) {
        self.vision_section(ui);
    }

    fn vision_draft_settings(&self) -> Result<crate::api::Settings, String> {
        let mut next = self.vision_settings.clone();
        next.place = if self.api_place == "local" {
            "local".into()
        } else {
            "api".into()
        };
        next.service = self.api_service.clone();
        let mut url = self.api_url.trim().to_owned();
        if url.is_empty() {
            url = if next.is_local() {
                crate::api::LOCAL_URL.to_owned()
            } else {
                crate::api::preset(&next.service)
                    .map(|entry| entry.1.to_owned())
                    .unwrap_or_default()
            };
        }
        if url.is_empty() {
            return Err("Укажите адрес API".into());
        }
        crate::api::validate_address(&url)?;
        next.url = url;
        let mut model = self.api_model.trim().to_owned();
        if model.is_empty() && !next.is_local() {
            if let Some((_, _, preset_model)) = crate::api::preset(&next.service) {
                model = preset_model.to_owned();
            }
        }
        if model.is_empty() {
            return Err("Укажите имя модели".into());
        }
        next.model = model;
        if !self.api_key.trim().is_empty() {
            next.set_key(self.api_key.trim())?;
        }
        Ok(next)
    }

    fn sync_vision_draft(&mut self) {
        self.api_place = self.vision_settings.place.clone();
        self.api_service = self.vision_settings.service.clone();
        self.api_url = self.vision_settings.address();
        self.api_model = self.vision_settings.model.clone();
        let preset_model =
            crate::api::preset(&self.vision_settings.service).map_or("", |entry| entry.2);
        self.api_manual_model =
            preset_model.is_empty() || self.vision_settings.model != preset_model;
        self.api_key.clear();
    }

    fn install_vision_client(&mut self, client: crate::api::VisionClient) {
        if let Ok(mut slot) = self.vision.write() {
            if let Some(previous) = slot.replace(std::sync::Arc::new(client)) {
                previous.revoke();
            }
        }
    }

    fn persist_vision_draft(&mut self, analysis: Option<bool>) -> Result<(), String> {
        let mut next = self.vision_draft_settings()?;
        if let Some(flag) = analysis {
            next.analysis = flag;
        }
        let client = if next.analysis {
            Some(next.frames_client()?)
        } else {
            None
        };
        next.save()
            .map_err(|error| format!("Настройки нейросети не сохранены • {error}"))?;
        self.vision_settings = next;
        if let Some(client) = client {
            self.install_vision_client(client);
        }
        self.sync_vision_draft();
        Ok(())
    }

    fn save_vision_draft(&mut self, analysis: Option<bool>) {
        match self.persist_vision_draft(analysis) {
            Ok(()) => self.api_result = "Настройки нейросети сохранены".into(),
            Err(error) => self.api_result = error,
        }
    }

    fn insert_vision_key(&mut self) {
        let key = self.api_key.trim().to_owned();
        let mut next = self.vision_settings.clone();
        if let Err(error) = next.apply_key(&key) {
            self.api_result = error;
            return;
        }
        let mut restart_error = None;
        let client = if next.analysis {
            match next.frames_client() {
                Ok(client) => Some(client),
                Err(error) => {
                    next.analysis = false;
                    restart_error = Some(error);
                    None
                }
            }
        } else {
            None
        };
        match next.save() {
            Ok(()) => {
                let service = next.service.clone();
                self.vision_settings = next;
                if let Some(client) = client {
                    self.install_vision_client(client);
                } else if restart_error.is_some() {
                    if let Ok(mut slot) = self.vision.write() {
                        if let Some(previous) = slot.take() {
                            previous.revoke();
                        }
                    }
                }
                self.api_result = if let Some(error) = restart_error {
                    format!("Ключ сохранён, но анализ не перезапущен • {error}")
                } else {
                    format!("Ключ сохранён · сервис «{}»", crate::api::preset_title(&service))
                };
                self.sync_vision_draft();
            }
            Err(error) => self.api_result = format!("Ключ не сохранён • {error}"),
        }
    }

    fn enable_vision_analysis(&mut self) {
        match self.persist_vision_draft(Some(true)) {
            Ok(()) => {
                let label = self
                    .vision
                    .read()
                    .ok()
                    .and_then(|current| current.clone())
                    .map(|client| client.label())
                    .unwrap_or_default();
                self.api_result = if label.is_empty() {
                    "Анализ кадров включён".into()
                } else {
                    format!("Анализ кадров включён и сохранён · {label}")
                };
            }
            Err(error) => self.api_result = error,
        }
    }

    fn disable_vision_analysis(&mut self) {
        if let Ok(mut slot) = self.vision.write() {
            if let Some(previous) = slot.take() {
                previous.revoke();
            }
        }
        self.vision_settings.analysis = false;
        self.api_result = match self.vision_settings.save() {
            Ok(()) => "Анализ кадров выключен".into(),
            Err(error) => format!("Анализ выключен, но настройка не сохранена • {error}"),
        };
    }

    fn check_vision_api(&mut self) {
        let settings = match self.vision_draft_settings() {
            Ok(settings) => settings,
            Err(error) => {
                self.api_result = error;
                return;
            }
        };
        let key = match settings.effective_key() {
            Ok(key) => key,
            Err(error) => {
                self.api_result = error;
                return;
            }
        };
        let url = settings.address();
        let model = settings.effective_model();
        let (tx, rx) = std::sync::mpsc::channel();
        self.api_receiver = Some(rx);
        self.api_result = "Проверяю API…".into();
        std::thread::spawn(move || {
            let result = crate::api::check(&url, &model, &key, "Ответь одним словом OK.");
            let _ = tx.send(result);
        });
    }

    /// Адрес и ключ из черновика окна — для запроса списка моделей.
    fn vision_draft_address(&self) -> Result<(String, String), String> {
        let mut url = self.api_url.trim().to_owned();
        if url.is_empty() {
            url = if self.api_place == "local" {
                crate::api::LOCAL_URL.to_owned()
            } else {
                crate::api::preset(&self.api_service)
                    .map(|entry| entry.1.to_owned())
                    .unwrap_or_default()
            };
        }
        if url.is_empty() {
            return Err("Укажите адрес API".into());
        }
        crate::api::validate_address(&url)?;
        let key = if self.api_key.trim().is_empty() {
            let mut settings = self.vision_settings.clone();
            settings.url = url.clone();
            settings.effective_key()?
        } else {
            self.api_key.trim().to_owned()
        };
        Ok((url, key))
    }

    fn load_vision_models(&mut self) {
        let (url, key) = match self.vision_draft_address() {
            Ok(pair) => pair,
            Err(error) => {
                self.api_result = error;
                return;
            }
        };
        let (tx, rx) = std::sync::mpsc::channel();
        self.api_models_receiver = Some(rx);
        self.api_result = "Запрашиваю список моделей…".into();
        std::thread::spawn(move || {
            let result = crate::api::list_models(&url, &key)
                .map(|items| crate::api::visual_models(&items))
                .and_then(|models| {
                    if models.is_empty() {
                        Err("Модели с картинкой не найдены".to_owned())
                    } else {
                        Ok(models)
                    }
                });
            let _ = tx.send(result);
        });
    }

    fn analyze_pending_frames(&mut self) {
        let settings = self.vision_settings.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        self.api_receiver = Some(rx);
        self.api_result = "Разбираю накопленные кадры…".into();
        std::thread::spawn(move || {
            let result = crate::content::analyze_pending(&settings, Some(50)).map(|report| {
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
    }
}

impl Hub {
    /// Подсказка «что дальше»: зависит от состояния, чтобы следующий шаг
    /// был виден сразу, без поиска по вкладкам.
    fn next_step(&self) -> (String, String, Option<(String, Page)>) {
        if self.rows.is_empty() {
            return (
                "Телефон ещё не подключён".into(),
                "Подключите телефон кабелем к ПК и дождитесь надписи «На связи» вверху окна. Первую привязку программа делает по USB.".into(),
                Some(("Открыть «Флот»".into(), Page::Devices)),
            );
        }
        if !self.rows.iter().any(|row| row.ready) {
            return (
                "Телефоны не на связи".into(),
                "Проверьте кабель, включённую службу специальных возможностей и настройки подключения.".into(),
                Some(("Открыть «Флот»".into(), Page::Devices)),
            );
        }
        if self.preferences.queue_paused {
            return (
                "Служба по расписанию на паузе".into(),
                "Задания не отправляются, пока пауза не снята. Пауза и правила — во вкладке «Расписание».".into(),
                Some(("Открыть «Расписание»".into(), Page::Calendar)),
            );
        }
        if self.jobs.is_empty() {
            return (
                "Пока нет заданий".into(),
                "Нажмите «Смотреть ленту», чтобы запустить просмотр, или перетащите видео в окно, чтобы добавить публикацию.".into(),
                None,
            );
        }
        (
            "Всё готово к работе".into(),
            "Выберите действие выше или откройте «Очередь», чтобы посмотреть задания и повторить завершённые с ошибкой.".into(),
            Some(("Открыть «Очередь»".into(), Page::Queue)),
        )
    }

    fn home_page(&mut self, ui: &mut egui::Ui) {
        let active = self
            .rows
            .get(self.focus)
            .and_then(|row| row.identity.as_deref());
        let busy = active.is_some_and(|phone| {
            self.jobs
                .iter()
                .any(|job| job.phone == phone && job.status == Status::Running)
        });
        let can_watch = !busy
            && self.jobs_available
            && !self.preferences.queue_paused
            && self.rows.get(self.focus).is_some_and(|row| {
                row.ready
                    && row.capabilities.feed
                    && row
                        .identity
                        .as_ref()
                        .is_some_and(|phone| !self.preferences.paused_phones.contains(phone))
            });
        let actions = [
            (true, "Смотреть ленту", "▶", FEED_ACCENT, can_watch),
            (
                false,
                "Опубликовать первое",
                "↑",
                ACCENT,
                self.first_publication_ready(),
            ),
        ];
        ui.columns(2, |columns| {
            for (ui, (watch, title, symbol, color, enabled)) in columns.iter_mut().zip(actions) {
                let mut label = egui::text::LayoutJob::default();
                label.append(
                    symbol,
                    0.,
                    egui::TextFormat {
                        font_id: egui::FontId::proportional(21.),
                        color,
                        ..Default::default()
                    },
                );
                label.append(
                    title,
                    14.,
                    egui::TextFormat {
                        font_id: egui::FontId::proportional(17.),
                        color: INK,
                        ..Default::default()
                    },
                );
                let button = egui::Button::new(label)
                    .fill(CONTROL)
                    .stroke(egui::Stroke::new(1_f32, BORDER))
                    .corner_radius(12);
                let response = ui
                    .add_enabled_ui(enabled, |ui| {
                        ui.add_sized([ui.available_width(), 78.], button)
                    })
                    .inner;
                let response = response
                    .on_hover_text(if watch {
                        "Запустить просмотр ленты на выбранном телефоне"
                    } else {
                        "Отправить на публикацию первое готовое задание из очереди"
                    })
                    .on_disabled_hover_text(if watch {
                        "Для запуска нужен свободный телефон на связи"
                    } else {
                        "Добавьте видео для выбранного телефона в очереди"
                    });
                if response.clicked() {
                    if watch {
                        self.select_focused_phone();
                        self.enqueue_feed();
                    } else {
                        self.publish_first();
                    }
                }
            }
        });
        ui.add_space(11.);
        let devices = self
            .rows
            .iter()
            .enumerate()
            .map(|(index, row)| (index, self.device_title(row).to_owned(), row.ready))
            .collect::<Vec<_>>();
        let current = devices
            .iter()
            .find(|(index, _, _)| *index == self.focus)
            .map_or("Не подключён", |(_, title, _)| title.as_str());
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Телефон").color(MUTED));
            if devices.is_empty() {
                ui.label(RichText::new("Не подключён").color(MUTED));
            } else {
                let previous = self.focus;
                egui::ComboBox::from_id_salt("home-device")
                    .selected_text(current)
                    .show_ui(ui, |ui| {
                        for (index, title, connected) in &devices {
                            let name = if *connected {
                                title.clone()
                            } else {
                                format!("{title} · вне связи")
                            };
                            ui.selectable_value(&mut self.focus, *index, name);
                        }
                    });
                if self.focus != previous {
                    self.select_focused_phone();
                }
            }
            ui.add_space(12.);
            ui.label(RichText::new("Лента").color(MUTED));
            for platform in [
                crate::feed::Platform::TikTok,
                crate::feed::Platform::Shorts,
                crate::feed::Platform::Reels,
            ] {
                ui.selectable_value(&mut self.feed_platform, platform, platform.title());
            }
        });
        ui.add_space(11.);
        let (step_title, step_text, step_action) = self.next_step();
        card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new(step_title).strong().size(16.));
                    ui.label(RichText::new(step_text).color(MUTED));
                });
                if let Some((label, page)) = step_action {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button(label).clicked() {
                            self.page = page;
                        }
                    });
                }
            });
        });
        ui.add_space(11.);
        let (day_start, day_end) = crate::bot::daystats::Period::Day.bounds(jobs::now());
        let in_today = |at: u64| at >= day_start && at < day_end;
        let sessions_today = self
            .jobs
            .iter()
            .filter(|job| {
                job.feed.is_some()
                    && in_today(job.result.as_ref().map_or(job.at, |result| result.at))
            })
            .count();
        let publications_today = self
            .jobs
            .iter()
            .filter(|job| {
                job.publication.is_some()
                    && !crate::posting::is_check(job)
                    && job.status == Status::Done
                    && in_today(job.result.as_ref().map_or(job.at, |result| result.at))
            })
            .count();
        let next_plan = self
            .rules
            .iter()
            .filter(|rule| rule.enabled)
            .filter_map(|rule| calendar::next(rule, chrono::Local::now()))
            .min();
        ui.horizontal_wrapped(|ui| {
            for (value, label) in [
                (sessions_today.to_string(), "сессий сегодня"),
                (publications_today.to_string(), "публикаций сегодня"),
                (
                    next_plan.map_or("—".to_owned(), jobs::display_time),
                    "ближайшее по плану",
                ),
            ] {
                egui::Frame::new()
                    .fill(SURFACE)
                    .corner_radius(7)
                    .inner_margin(12)
                    .show(ui, |ui| {
                        ui.set_min_width(120.);
                        ui.label(RichText::new(value).size(22.).color(INK));
                        ui.label(RichText::new(label).color(MUTED));
                    });
            }
        });
        ui.add_space(13.);

        card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new("Служба по расписанию").strong().size(16.));
                    let next = self
                        .rules
                        .iter()
                        .filter(|rule| rule.enabled)
                        .filter_map(|rule| calendar::next(rule, chrono::Local::now()))
                        .min();
                    let info = next.map_or_else(
                        || "Нет запланированных запусков".to_owned(),
                        |at| format!("Следующий запуск · {}", jobs::display_time(at)),
                    );
                    ui.label(RichText::new(info).color(MUTED));
                    ui.label(
                        RichText::new(
                            "Задания по расписанию уходят на телефон сами. Правила и пауза — во вкладке «Расписание».",
                        )
                        .color(MUTED)
                        .size(12.),
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let paused = self.preferences.queue_paused;
                    status_badge(
                        ui,
                        if paused {
                            "На паузе"
                        } else {
                            "Включено"
                        },
                        if paused { WARNING } else { OK },
                    );
                    if ui.button("Открыть расписание").clicked() {
                        self.page = Page::Calendar;
                    }
                });
            });
        });
        ui.add_space(10.);
        card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new("Что происходит").strong().size(16.));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add_enabled(busy, egui::Button::new("Остановить"))
                        .on_hover_text("Остановить текущее задание на выбранном телефоне")
                        .clicked()
                    {
                        if let Some(row) = self.rows.get(self.focus) {
                            row.generation.fetch_add(1, Ordering::AcqRel);
                        }
                    }
                    if ui
                        .button("Журнал")
                        .on_hover_text("Полный журнал команд USB")
                        .clicked()
                    {
                        self.page = Page::Journal;
                    }
                });
            });
            egui::Frame::new()
                .fill(CANVAS)
                .corner_radius(8)
                .inner_margin(10)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    if self.log.is_empty() {
                        ui.label(RichText::new("Пока ничего не запускали.").color(MUTED));
                    }
                    for event in self.log.iter().rev().take(6).rev() {
                        ui.add(
                            egui::Label::new(RichText::new(event).color(MUTED).size(12.))
                                .truncate(),
                        )
                        .on_hover_text(event);
                    }
                });
        });
    }

    fn library_page(&mut self, ui: &mut egui::Ui) {
        ui.label(
            RichText::new(
                "Ссылки, которые прислал бот или вы сохранили сами. Оценка «Нравится» и «Не подходит» помогает подбирать следующие ссылки.",
            )
            .color(MUTED),
        );
        ui.add_space(6.);
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.link_address)
                    .hint_text("Ссылка")
                    .desired_width(355.),
            );
            ui.add(
                egui::TextEdit::singleline(&mut self.link_note)
                    .hint_text("Заметка")
                    .desired_width(220.),
            );
            if ui
                .add_enabled(self.library_available, egui::Button::new("Сохранить"))
                .clicked()
            {
                let mut next = self.library.clone();
                match crate::library::insert(
                    &mut next,
                    &self.link_address,
                    &self.link_note,
                    "ПК",
                    jobs::now(),
                ) {
                    Err(e) => self.notice = e,
                    Ok(false) => self.notice = "Ссылка уже в подборке".into(),
                    Ok(true) => match crate::library::save(&next) {
                        Ok(()) => {
                            self.library = next;
                            self.link_address.clear();
                            self.link_note.clear();
                            self.notice = "Ссылка сохранена".into();
                        }
                        Err(e) => self.notice = format!("Подборка не сохранена • {e}"),
                    },
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            let supported = self
                .rows
                .get(self.focus)
                .is_some_and(|row| row.ready && row.capabilities.links);
            if ui
                .add_enabled(
                    self.library_available && supported,
                    egui::Button::new("Получить с выбранного телефона"),
                )
                .clicked()
            {
                self.send_focus("links");
            }
            ui.add(
                egui::TextEdit::singleline(&mut self.link_filter)
                    .hint_text("Поиск по адресу, сети и заметке")
                    .desired_width(285.),
            );
            ui.label(format!("Ссылок: {}", self.library.len()));
        });
        ui.separator();
        if self.library.is_empty() {
            ui.label(
                RichText::new("Ссылок пока нет. Добавьте ссылку выше или получите её с телефона.")
                    .color(MUTED),
            );
        }
        let mut rating = None;
        let filter = self.link_filter.trim().to_lowercase();
        for (index, item) in self.library.iter().enumerate() {
            if !format!("{} {} {}", item.address, item.note, item.network)
                .to_lowercase()
                .contains(&filter)
            {
                continue;
            }
            ui.horizontal_wrapped(|ui| {
                status_badge(ui, &item.network, ACCENT);
                ui.label(
                    RichText::new(format!(
                        "{} · {}",
                        item.source,
                        jobs::display_time(item.first_seen)
                    ))
                    .color(MUTED),
                );
                if ui.button("Копировать").clicked() {
                    ui.ctx().copy_text(item.address.clone());
                }
                if ui.selectable_label(item.rating == 1, "Нравится").clicked() {
                    rating = Some((index, if item.rating == 1 { 0 } else { 1 }));
                }
                if ui
                    .selectable_label(item.rating == -1, "Не подходит")
                    .clicked()
                {
                    rating = Some((index, if item.rating == -1 { 0 } else { -1 }));
                }
            });
            ui.label(RichText::new(&item.address).color(MUTED));
            if !item.note.is_empty() {
                ui.label(&item.note);
            }
            ui.separator();
        }
        if let Some((index, value)) = rating {
            let previous = self.library[index].rating;
            self.library[index].rating = value;
            if let Err(e) = crate::library::save(&self.library) {
                self.library[index].rating = previous;
                self.notice = format!("Подборка не сохранена • {e}");
            }
        }
    }
}
