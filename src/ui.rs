use super::{autostart, calendar, jobs, legacy, prefs, scenario, usb, Hub, Ordering, Row, Status};
use crate::posting;
use eframe::egui::{self, Color32, RichText};
use std::time::{Duration, Instant};

/// Порог, после которого язык ленты считается настроенным (доля роликов
/// на нужном языке). Общий для шкалы, плашки этапа и пояснений.
const LANGUAGE_NEED: f32 = 0.6;

/// Насколько лента соцсети уже настроена: считается по последним
/// разобранным кадрам выбранного телефона.
#[derive(Clone, Copy, Default)]
pub(super) struct TuningRow {
    pub platform: crate::feed::Platform,
    pub frames: usize,
    pub language_seen: usize,
    pub topic_seen: usize,
    pub language_share: Option<f32>,
    pub topic_share: Option<f32>,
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
            ui.horizontal_wrapped(|ui| {
                ui.label(if self.preferences.routes.contains_key(&platform) {
                    "Назначена своя версия маршрута"
                } else {
                    "Назначен встроенный маршрут"
                });
                if ui
                    .button("Вернуть предыдущую ревизию")
                    .on_hover_text(
                        "Модель могла исправить маршрут и сохранить новую ревизию. Кнопка возвращает прежний маршрут площадки.",
                    )
                    .clicked()
                {
                    self.refresh_routes();
                    match posting::rollback_route(platform, &mut self.preferences) {
                        Ok(name) => {
                            let active = self.preferences.routes.get(&platform).cloned();
                            self.open_route_editor(
                                platform,
                                active.as_deref().unwrap_or(platform.default_route()),
                            );
                            self.import_report = format!("Возвращена ревизия «{name}»");
                        }
                        Err(error) => {
                            self.import_report = format!("Откат не выполнен · {error}")
                        }
                    }
                }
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
                                    self.refresh_routes();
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
        let mut cancel = None;
        let busy = self.posting_pending.is_some();
        card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.heading("Добавить видео");
            if self.queue_scenario {
                let scenario_path = self.scenario_path.trim().to_owned();
                let mode = if scenario_path.is_empty() {
                    "Режим сценария: «В очередь» создаст сценарное задание".to_owned()
                } else if scenario_path == "@editor" {
                    "Режим сценария «черновик из редактора»: «В очередь» создаст сценарное задание"
                        .to_owned()
                } else {
                    format!("Режим сценария «{scenario_path}»: «В очередь» создаст сценарное задание")
                };
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(mode).color(WARNING).size(12.));
                    if ui.small_button("Обычная публикация").clicked() {
                        self.queue_scenario = false;
                    }
                });
            }
            ui.label(
                RichText::new(
                    "Перетащи файл сюда — он попадёт в очередь. Описание можно вписать ниже, оно уйдёт в подпись.",
                )
                .color(MUTED)
                .size(12.),
            );
            let dragging = ui.ctx().input(|input| !input.raw.hovered_files.is_empty());
            let mut label = egui::text::LayoutJob::default();
            label.append(
                "Перетащи видео сюда",
                0.,
                egui::TextFormat {
                    font_id: egui::FontId::proportional(15.),
                    color: INK,
                    ..Default::default()
                },
            );
            label.append(
                "\nили нажми, чтобы выбрать файл · mp4, mov, mkv, webm",
                0.,
                egui::TextFormat {
                    font_id: egui::FontId::proportional(12.),
                    color: MUTED,
                    ..Default::default()
                },
            );
            let drop_button = egui::Button::new(label)
                .fill(if dragging {
                    Color32::from_rgb(37, 50, 66)
                } else {
                    CONTROL
                })
                .stroke(egui::Stroke::new(
                    1_f32,
                    if dragging { ACCENT } else { BORDER },
                ))
                .corner_radius(10);
            if ui
                .add_enabled_ui(!busy, |ui| {
                    ui.add_sized([ui.available_width(), 64.], drop_button)
                        .clicked()
                })
                .inner
            {
                self.open_video_picker();
            }
            if busy {
                ui.add(
                    egui::ProgressBar::new(0.0)
                        .animate(true)
                        .desired_width(ui.available_width()),
                );
            }
            ui.label("Описание для следующего файла");
            ui.add(
                egui::TextEdit::multiline(&mut self.caption)
                    .desired_rows(4)
                    .desired_width(ui.available_width())
                    .hint_text("можно оставить пустым · абзацы сохраняются"),
            );
            ui.label("Куда (можно несколько)");
            ui.horizontal_wrapped(|ui| {
                for (i, platform) in posting::PLATFORMS.iter().copied().enumerate() {
                    if ui
                        .selectable_label(self.posting_targets[i], target_title(platform))
                        .clicked()
                    {
                        self.posting_targets[i] = !self.posting_targets[i];
                    }
                }
            });
            if !self.posting_targets.iter().any(|target| *target) {
                ui.label(
                    RichText::new("отметь хотя бы одну соцсеть в «Куда»")
                        .color(WARNING)
                        .size(12.),
                );
            }
        });
        ui.add_space(10.);
        card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.heading("В очереди");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add_enabled(
                            self.publish_enabled(),
                            egui::Button::new("Опубликовать первое"),
                        )
                        .on_hover_text("Отправить на публикацию первое готовое задание. Публикация выполняется только по этому нажатию.")
                        .clicked()
                    {
                        self.publish_first();
                    }
                });
            });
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
                        .map(|plan| target_title(plan.platform))
                        .collect::<Vec<_>>()
                        .join(", ")
                } else {
                    batch
                        .iter()
                        .filter_map(|&index| self.jobs[index].publication.as_ref())
                        .map(|plan| target_title(plan.platform))
                        .collect::<Vec<_>>()
                        .join(", ")
                };
                let platforms = if !targets.is_empty() {
                    targets
                } else if let Some(feed) = &job.feed {
                    feed.platform.title().to_owned()
                } else if job.analytics.is_some() {
                    "Аналитика".into()
                } else {
                    String::new()
                };
                let when = match job.status {
                    Status::Running => "публикуется сейчас".to_owned(),
                    Status::Uncertain => job.status.label().to_owned(),
                    _ if posting::awaits_start(job) => "Готово к публикации".to_owned(),
                    _ => jobs::display_time(job.at),
                };
                let caption = job.caption.trim();
                let mut parts = Vec::new();
                if !platforms.is_empty() {
                    parts.push(platforms.clone());
                }
                parts.push(when);
                parts.push(if caption.is_empty() {
                    "без описания".to_owned()
                } else {
                    format!("«{caption}»")
                });
                let details = parts.join(" · ");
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
                        ui.label(RichText::new(details).color(MUTED));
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
                ui.label(RichText::new("Пусто. Перетащи видео выше.").color(MUTED));
            }
        });
        ui.add_space(10.);
        card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.heading("Файл уже лежит на компьютере");
            ui.label(
                RichText::new("Полный путь — видео не копируется, берётся с места.")
                    .color(MUTED)
                    .size(12.),
            );
            ui.horizontal(|ui| {
                ui.add_enabled_ui(!busy, |ui| {
                    let changed = ui
                        .add(
                            egui::TextEdit::singleline(&mut self.path)
                                .hint_text(r"C:\videos\clip.mp4")
                                .desired_width(300.),
                        )
                        .changed();
                    if changed {
                        self.cover_path = None;
                        self.path_caption.clear();
                    }
                    ui.add(
                        egui::TextEdit::multiline(&mut self.path_caption)
                            .desired_rows(3)
                            .desired_width(280.)
                            .hint_text("описание · абзацы сохраняются"),
                    );
                });
                if ui
                    .add_enabled(
                        !busy && self.jobs_available && !self.path.trim().is_empty(),
                        egui::Button::new("В очередь"),
                    )
                    .on_hover_text("Создать задание для выбранного телефона. Само по себе добавление публикацию не запускает.")
                    .clicked()
                {
                    self.submit_file_card();
                }
            });
        });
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

    fn queue_extras_page(&mut self, ui: &mut egui::Ui) {
        let busy = self.posting_pending.is_some();
        if posting::PLATFORMS
            .iter()
            .enumerate()
            .any(|(index, platform)| self.posting_targets[index] && platform.supports_cover())
            || self.cover_path.is_some()
        {
            egui::CollapsingHeader::new("Обложка").show(ui, |ui| {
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
            });
        }
        if self.posting_targets[2] {
            egui::CollapsingHeader::new("Аудитория Shorts").show(ui, |ui| {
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
    }

    fn recent_jobs_block(&mut self, ui: &mut egui::Ui) {
        egui::CollapsingHeader::new("Недавно завершённые").show(ui, |ui| {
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
                    ) && focused.is_some_and(|phone| phone == job.phone)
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
    Queue,
    Calendar,
    Scenarios,
    Diagnostics,
    Summary,
    Settings,
    More,
    Inbox,
    Feed,
}

impl Page {
    fn title(self) -> &'static str {
        match self {
            Self::Home => "Главная",
            Self::Devices => "Флот",
            Self::Control => "Управление",
            Self::Queue => "Очередь",
            Self::Calendar => "Расписание",
            Self::Scenarios => "Маршруты",
            Self::Diagnostics => "Диагностика",
            Self::Summary => "Сводка",
            Self::Settings => "Настройки",
            Self::More => "Дополнительно",
            Self::Inbox => "Бот",
            Self::Feed => "Вкусы",
        }
    }

    fn primary(self) -> Self {
        match self {
            Self::More | Self::Control | Self::Diagnostics | Self::Scenarios => Self::Settings,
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

fn nav_tab(ui: &mut egui::Ui, label: &str, count: Option<usize>, active: bool) -> egui::Response {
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
        let mut job = egui::text::LayoutJob::default();
        job.append(
            label,
            0.,
            egui::TextFormat {
                font_id: egui::FontId::proportional(14.),
                color: if active { INK } else { MUTED },
                ..Default::default()
            },
        );
        if let Some(count) = count {
            job.append(
                &format!("  {count}"),
                0.,
                egui::TextFormat {
                    font_id: egui::FontId::proportional(12.),
                    color: MUTED,
                    ..Default::default()
                },
            );
        }
        ui.add(egui::Button::new(job).corner_radius(8))
    })
    .inner
}

fn pill(ui: &mut egui::Ui, color: Color32, label: Option<&str>, value: &str) {
    egui::Frame::new()
        .fill(CONTROL)
        .stroke(egui::Stroke::new(1_f32, BORDER))
        .corner_radius(12)
        .inner_margin(egui::Margin::symmetric(10, 4))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.;
                ui.label(RichText::new("●").color(color).size(11.));
                if let Some(label) = label {
                    ui.label(RichText::new(label).strong().size(12.));
                }
                ui.label(RichText::new(value).size(12.).color(INK));
            });
        });
}

fn target_title(platform: posting::Platform) -> &'static str {
    if platform == posting::Platform::Facebook {
        "Facebook Reels"
    } else {
        platform.detail().0
    }
}

fn log_is_error(line: &str) -> bool {
    line.contains("ОШИБКА") || line.contains("не нашёл") || line.contains("не смог")
}

fn log_is_success(line: &str) -> bool {
    let lower = line.to_lowercase();
    lower.contains("готово") || lower.contains("ok") || lower.contains("опубликов")
}

fn log_color(line: &str) -> Color32 {
    if log_is_error(line) {
        DANGER
    } else if log_is_success(line) {
        OK
    } else {
        MUTED
    }
}

fn job_action(job: &jobs::Job) -> String {
    if let Some(feed) = &job.feed {
        return format!("сессия {}", feed.platform.title());
    }
    if posting::is_check(job) {
        return "проверка маршрута".into();
    }
    if job.publication.is_some() {
        return "публикация из очереди".into();
    }
    if job.analytics.is_some() {
        return "аналитика".into();
    }
    if job.scenario.is_some() {
        return "сценарий".into();
    }
    "задание".into()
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

/// Текст подсказки с выделенными словами: части с strong = true идут цветом
/// основного текста вместо приглушённого.
fn hint_layout(parts: &[(&str, bool)], width: f32) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = width;
    for (text, strong) in parts {
        job.append(
            text,
            0.0,
            egui::TextFormat {
                font_id: egui::FontId::proportional(12.),
                color: if *strong { INK } else { MUTED },
                ..Default::default()
            },
        );
    }
    job
}

/// «Как это работает» на вкладке «Вкусы»: пять строк образца.
fn how_it_works_layout(width: f32) -> egui::text::LayoutJob {
    hint_layout(
        &[
            (
                "Совпали и тема, и язык (любой из отмеченных) — смотрю 20-30 секунд, могу лайкнуть.\nСовпала тема (любая из списка), но язык чужой — 15-25 секунд, лайк вдвое реже.\nНе совпало ничего — листаю сразу.\n\n",
                false,
            ),
            ("Сначала язык, потом тема.", true),
            (
                " Новый телефон быстро привыкает к языку, с темой труднее. Пока роликов на нужном языке меньше 60%, ролик на своём языке, но не по теме, смотрю 3-7 секунд — так лента быстрее понимает язык. Как только язык настроен — такие листаю сразу, всё внимание теме: чем реже она попадается, тем чаще лайкаю и иногда пересматриваю попадания. Считается отдельно для каждой соцсети.\n\nКороткий ролик не кручу по второму разу: как только он пошёл на второй круг, листаю дальше.",
                false,
            ),
        ],
        width,
    )
}

/// Языки для чипов на вкладке «Вкусы»: сначала девять из образца,
/// затем то, что PhoneHub уже понимает сверх него.
const FEED_LANGUAGES: &[(&str, &str)] = &[
    ("ru", "русский"),
    ("en", "английский"),
    ("es", "испанский"),
    ("de", "немецкий"),
    ("fr", "французский"),
    ("pt", "португальский"),
    ("it", "итальянский"),
    ("uk", "украинский"),
    ("tr", "турецкий"),
    ("ar", "арабский"),
    ("zh", "китайский"),
    ("ko", "корейский"),
    ("ja", "японский"),
    ("кириллица", ""),
    ("латиница", ""),
];

fn language_token_matches(token: &str, code: &str, name: &str) -> bool {
    let token = token.trim().to_lowercase();
    token == code.to_lowercase() || (!name.is_empty() && token == name.to_lowercase())
}

fn stage_badge(ui: &mut egui::Ui, label: &str, color: Color32) {
    let (fill, stroke) = if color == MUTED {
        (Color32::TRANSPARENT, BORDER)
    } else {
        (color.gamma_multiply(0.12), color.gamma_multiply(0.35))
    };
    egui::Frame::new()
        .fill(fill)
        .stroke(egui::Stroke::new(1_f32, stroke))
        .corner_radius(12)
        .inner_margin(egui::Margin::symmetric(10, 3))
        .show(ui, |ui| {
            ui.label(RichText::new(label).color(color).size(12.));
        });
}

fn platform_color(platform: crate::feed::Platform) -> Color32 {
    match platform {
        crate::feed::Platform::TikTok => FEED_ACCENT,
        crate::feed::Platform::Shorts => DANGER,
        crate::feed::Platform::Reels => WARNING,
    }
}

fn tuning_meter_plain(ui: &mut egui::Ui, label: &str, value: &str) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).color(MUTED).size(12.));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(RichText::new(value).color(MUTED).size(12.));
        });
    });
}

fn tuning_meter(
    ui: &mut egui::Ui,
    label: &str,
    value: Option<f32>,
    seen: usize,
    color: Color32,
    mark: Option<f32>,
) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).color(MUTED).size(12.));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if let Some(value) = value {
                ui.label(
                    RichText::new(format!("{}%", (value * 100.).round()))
                        .strong()
                        .size(14.),
                );
            } else {
                ui.label(
                    RichText::new(format!("мало данных: {seen} из 10"))
                        .color(MUTED)
                        .size(12.),
                );
            }
        });
    });
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 8.), egui::Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, egui::CornerRadius::same(4), CANVAS);
    if let Some(value) = value {
        let width = (rect.width() * value.clamp(0., 1.)).max(rect.width() * 0.02);
        painter.rect_filled(
            egui::Rect::from_min_size(rect.min, egui::vec2(width, rect.height())),
            egui::CornerRadius::same(4),
            color,
        );
    }
    if let Some(mark) = mark {
        let x = rect.left() + rect.width() * mark;
        painter.line_segment(
            [
                egui::pos2(x, rect.top() - 4.),
                egui::pos2(x, rect.bottom() + 4.),
            ],
            egui::Stroke::new(2_f32, INK.gamma_multiply(0.5)),
        );
        let _ = response.on_hover_text("порог 60%");
    }
}

fn tune_card(ui: &mut egui::Ui, row: TuningRow, langs: &[String], topic: &str) {
    let has_langs = !langs.is_empty();
    let has_topic = !topic.is_empty();
    let (stage, color, note) = if !has_langs && !has_topic {
        ("ничего не задано", MUTED, "Смотрю всё подряд.".to_owned())
    } else if !has_topic {
        (
            "только язык",
            MUTED,
            "Тема не задана — смотрю всё на нужном языке.".to_owned(),
        )
    } else if has_langs
        && row
            .language_share
            .is_none_or(|share| share < LANGUAGE_NEED)
    {
        (
            "учу язык",
            WARNING,
            "Пока роликов на нужном языке меньше 60%, ролики на своём языке смотрю по 3–7 секунд, даже не по теме — так лента быстрее понимает язык.".to_owned(),
        )
    } else {
        (
            "упор на тему",
            OK,
            format!(
                "{}Всё не по теме листаю сразу.",
                if has_langs { "Язык настроен. " } else { "" }
            ),
        )
    };
    egui::Frame::new()
        .fill(POPUP)
        .stroke(egui::Stroke::new(1_f32, BORDER))
        .corner_radius(10)
        .inner_margin(12)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 5.;
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("●")
                        .color(platform_color(row.platform))
                        .size(11.),
                );
                ui.label(RichText::new(row.platform.title()).strong().size(15.));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    stage_badge(ui, stage, color);
                });
            });
            ui.add_space(4.);
            if has_langs {
                let joined = langs.join(" / ");
                let label = if langs.len() > 1 {
                    format!("Языки {joined} (вместе)")
                } else {
                    format!("Язык {joined}")
                };
                let color = row.language_share.map_or(WARNING, |share| {
                    if share >= LANGUAGE_NEED {
                        OK
                    } else {
                        WARNING
                    }
                });
                tuning_meter(
                    ui,
                    &label,
                    row.language_share,
                    row.language_seen,
                    color,
                    Some(LANGUAGE_NEED),
                );
            } else {
                tuning_meter_plain(ui, "Язык", "не важен");
            }
            if has_topic {
                tuning_meter(
                    ui,
                    &format!("Тема «{topic}»"),
                    row.topic_share,
                    row.topic_seen,
                    FEED_ACCENT,
                    None,
                );
            } else {
                tuning_meter_plain(ui, "Тема", "не задана");
            }
            ui.add_space(2.);
            ui.separator();
            ui.label(RichText::new(note).color(MUTED).size(12.));
            ui.label(
                RichText::new(format!("по последним {} кадрам", row.frames))
                    .color(MUTED)
                    .size(11.),
            );
        });
}

fn row_cell(ui: &mut egui::Ui, label: &str, width: f32) {
    ui.add_sized([width, 25.], egui::Label::new(label).truncate())
        .on_hover_text(label);
}

/// Длительности сессии ленты в форме расписания: значение — в минутах.
const PLAN_LENGTHS: &[(&str, &str)] = &[
    ("10-15", "10-15 минут"),
    ("15-25", "15-25 минут"),
    ("20-40", "20-40 минут"),
    ("40-60", "40-60 минут"),
    ("60-90", "1-1,5 часа"),
    ("90-120", "1,5-2 часа"),
    ("120-180", "2-3 часа"),
    ("180-240", "3-4 часа"),
];

fn plan_length_label(value: &str) -> &'static str {
    PLAN_LENGTHS
        .iter()
        .find(|(minutes, _)| *minutes == value)
        .map_or("20-40 минут", |(_, label)| *label)
}

/// Как лента называется в расписании: коротко, как в образце.
fn plan_app_title(platform: crate::feed::Platform) -> &'static str {
    match platform {
        crate::feed::Platform::TikTok => "TikTok",
        crate::feed::Platform::Shorts => "Shorts",
        crate::feed::Platform::Reels => "Reels",
    }
}

fn plan_number(value: f64) -> String {
    if value.fract() == 0. {
        format!("{value:.0}")
    } else {
        format!("{value}")
    }
}

/// «60-90» → «1–1,5 часа», «20-40» → «20–40 минут».
fn plan_length_text(minutes: &str) -> String {
    let parts = minutes
        .split('-')
        .map(|part| part.trim().parse::<f64>())
        .collect::<Result<Vec<_>, _>>();
    let Ok(parts) = parts else {
        return format!("{minutes} минут");
    };
    if parts.is_empty() {
        return format!("{minutes} минут");
    }
    if parts
        .iter()
        .all(|value| *value >= 60. && (*value / 30.).fract() == 0.)
    {
        let hours = parts
            .iter()
            .map(|value| {
                let hours = value / 60.;
                if hours.fract() == 0. {
                    format!("{hours:.0}")
                } else {
                    format!("{hours}").replace('.', ",")
                }
            })
            .collect::<Vec<_>>();
        let last = parts[parts.len() - 1] / 60.;
        let suffix = if last == 1. {
            " час"
        } else if last >= 5. && last.fract() == 0. {
            " часов"
        } else {
            " часа"
        };
        format!("{}{suffix}", hours.join("–"))
    } else {
        let numbers = parts
            .iter()
            .map(|value| plan_number(*value))
            .collect::<Vec<_>>();
        format!("{} минут", numbers.join("–"))
    }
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
                self.path_caption.clear();
                self.cover_path = None;
                self.inbox_origin = None;
                self.page = Page::Queue;
                if !self.queue_scenario {
                    self.submit_video();
                } else {
                    self.notice = "Режим сценария: файл выбран, нажми «В очередь»".into();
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

    fn focused_busy(&self) -> bool {
        let active = self
            .rows
            .get(self.focus)
            .and_then(|row| row.identity.as_deref());
        active.is_some_and(|phone| {
            self.jobs
                .iter()
                .any(|job| job.phone == phone && job.status == Status::Running)
        })
    }

    fn running_job_for(&self, phone: &str) -> Option<&jobs::Job> {
        self.jobs
            .iter()
            .find(|job| job.phone == phone && job.status == Status::Running)
    }

    fn queue_line_count(&self) -> usize {
        let focused = self
            .rows
            .get(self.focus)
            .and_then(|row| row.identity.as_deref());
        let mut grouped = std::collections::BTreeSet::new();
        let mut count = 0;
        for (index, job) in self.jobs.iter().enumerate() {
            if !matches!(
                job.status,
                Status::Waiting | Status::Running | Status::Uncertain
            ) || focused.is_some_and(|phone| phone != job.phone)
                || grouped.contains(&index)
            {
                continue;
            }
            let batch = posting::manual_batch(&self.jobs, index);
            grouped.extend(batch.iter().copied());
            count += 1;
        }
        count
    }

    fn enabled_rule_count(&self) -> usize {
        self.plan_rules.iter().filter(|rule| rule.enabled).count()
            + self.rules.iter().filter(|rule| rule.enabled).count()
    }

    fn next_planned_time(&self, now: chrono::DateTime<chrono::Local>) -> Option<u64> {
        let now_unix = u64::try_from(now.timestamp()).ok()?;
        let mut next: Option<u64> = None;
        for rule in self.rules.iter().filter(|rule| rule.enabled) {
            if let Some(at) = calendar::next(rule, now.clone()) {
                next = Some(next.map_or(at, |cur| cur.min(at)));
            }
        }
        let today = now.date_naive();
        for offset in 0..=7 {
            let Some(date) = today.checked_add_signed(chrono::Duration::days(offset)) else {
                break;
            };
            let slots = calendar::day_plan(date, &self.plan_rules);
            if let Some(at) = slots
                .into_iter()
                .map(|slot| slot.at)
                .filter(|at| *at > now_unix)
                .min()
            {
                next = Some(next.map_or(at, |cur| cur.min(at)));
                break;
            }
        }
        next
    }

    fn publish_enabled(&self) -> bool {
        self.first_publication_ready() && self.posting_pending.is_none()
    }

    fn submit_file_card(&mut self) {
        let previous = std::mem::replace(&mut self.caption, self.path_caption.clone());
        self.submit_video();
        self.caption = previous;
        if self.notice.starts_with("В очередь добавлено") {
            self.path.clear();
            self.path_caption.clear();
            self.cover_path = None;
            self.date_time.clear();
            self.delay_minutes = 0;
            self.inbox_origin = None;
        }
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
        match self.save_preferences() {
            Ok(()) => self.notice = "Настройки сохранены".into(),
            Err(e) => self.notice = format!("Настройки не сохранены • {e}"),
        }
    }

    /// То же сохранение без сообщения об успехе: на вкладке «Вкусы»
    /// сообщения быть не должно, как в образце.
    fn persist_preferences_quiet(&mut self) {
        self.preferences.reconnect = self.auto_connect;
        match self.save_preferences() {
            Ok(()) => {}
            Err(e) => self.notice = format!("Настройки не сохранены • {e}"),
        }
    }

    pub fn render_workspace(&mut self, ctx: &egui::Context) {
        if self.page != Page::Queue {
            self.queue_scenario = false;
        }
        if let Some(path) = ctx.input(|input| {
            input
                .raw
                .dropped_files
                .first()
                .and_then(|file| file.path.clone())
        }) {
            if self.posting_pending.is_some() {
                self.notice = "Дождись окончания проверки файла".into();
            } else {
                self.path = path.display().to_string();
                self.path_caption.clear();
                self.cover_path = None;
                self.inbox_origin = None;
                if matches!(self.page, Page::Home | Page::Queue) {
                    self.page = Page::Queue;
                    if !self.queue_scenario {
                        self.submit_video();
                    } else {
                        self.notice = "Режим сценария: файл выбран, нажми «В очередь»".into();
                    }
                }
            }
        }
        let selected_phone = self.rows.get(self.focus);
        let subtitle = match selected_phone {
            Some(row) if row.ready => {
                if row.via_network {
                    "по сети"
                } else {
                    "кабель"
                }
            }
            _ => "телефон не подключён",
        };
        let phone_ok = selected_phone.is_some_and(|row| row.ready);
        let phone_text = selected_phone
            .filter(|row| !row.model.trim().is_empty())
            .map_or_else(|| "не подключён".to_owned(), |row| row.model.clone());
        let vision_client = self.vision.read().ok().and_then(|slot| slot.clone());
        let vision_ok = self.vision_settings.analysis && vision_client.is_some();
        let vision_text = vision_client
            .as_ref()
            .map_or_else(|| "выключено".to_owned(), |client| client.label());
        let queue_count = self.queue_line_count();
        let calendar_count = self.plan_rules.iter().filter(|rule| rule.enabled).count();
        let working_count = self
            .rows
            .iter()
            .filter(|row| {
                row.ready
                    && !row
                        .identity
                        .as_deref()
                        .is_some_and(|id| self.preferences.paused_phones.contains(id))
            })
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
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 0.;
                        ui.label(RichText::new("PhoneHub").size(21.).strong());
                        ui.label(RichText::new(subtitle).size(12.).color(MUTED));
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        pill(
                            ui,
                            if vision_ok { OK } else { WARNING },
                            Some("зрение"),
                            &vision_text,
                        );
                        pill(
                            ui,
                            if phone_ok { OK } else { DANGER },
                            Some("телефон"),
                            &phone_text,
                        );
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
                            Page::Queue => Some(queue_count),
                            Page::Calendar => Some(calendar_count),
                            Page::Devices => Some(working_count),
                            _ => None,
                        };
                        let response = nav_tab(ui, page.title(), count, active);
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
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let help = nav_tab(ui, "Инструкция", None, false);
                        if help.clicked() {
                            self.open_instruction();
                        }
                    });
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
        self.rename_dialog(ctx);
    }

    fn workspace_tools(&mut self, ui: &mut egui::Ui, page: Page) {
        if page.primary() != Page::Settings {
            return;
        }
        ui.horizontal(|ui| {
            for target in [Page::Settings, Page::More] {
                let active = if target == Page::Settings {
                    page == Page::Settings
                } else {
                    page != Page::Settings
                };
                if ui.selectable_label(active, target.title()).clicked() {
                    self.page = target;
                }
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
            Page::Diagnostics => self.diagnostics_page(ui),
            Page::Summary => self.summary_page(ui),
            Page::Settings => self.settings_page(ui),
            Page::More => self.more_page(ui),
            Page::Inbox => self.inbox_page(ui),
            Page::Feed => self.feed_page(ui),
            Page::Control => {}
        }
    }

    fn fleet_page(&mut self, ui: &mut egui::Ui) {
        let mut stop_all = false;
        card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.heading("Телефоны");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Остановить все").clicked() {
                        stop_all = true;
                    }
                });
            });
            ui.label(
                RichText::new(
                    "Каждый подключённый телефон работает сам, в своём процессе: своё расписание, своя очередь, свои вкусы, свой бот. Они работают одновременно — пока один публикует, другой смотрит ленту. Окно — пульт: на главной выбери телефон наверху, и кнопки, журнал и вкладки покажут его. Переключаться можно в любой момент, другие телефоны при этом не останавливаются.",
                )
                .color(MUTED)
                .size(12.),
            );
        });
        if stop_all {
            self.stop_all_services();
        }
        ui.add_space(10.);
        card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            self.fleet_list(ui);
        });
        if !self.fleet_log_key.is_empty() {
            ui.add_space(10.);
            self.fleet_service_log(ui);
        }
    }

    /// «Остановить все»: текущие задания отменяются, телефоны встают на паузу.
    fn stop_all_services(&mut self) {
        let working = self
            .rows
            .iter()
            .filter_map(|row| {
                let identity = row.identity.clone()?;
                (row.ready && !self.preferences.paused_phones.contains(&identity))
                    .then_some(identity)
            })
            .collect::<Vec<_>>();
        if working.is_empty() {
            self.notice = "работающих служб нет".into();
            return;
        }
        let mut stopped = 0;
        let mut failure = None;
        for identity in working {
            match self.set_phone_pause(&identity, true) {
                Ok(()) => stopped += 1,
                Err(error) => failure = failure.or(Some(error)),
            }
        }
        self.notice = match failure {
            Some(error) => format!("Пауза не сохранена • {error}"),
            None => format!("остановлено служб: {stopped}"),
        };
    }

    /// Журнал службы выбранного телефона — под списком, как в образце: видно,
    /// что именно делал этот телефон, не уходя с вкладки «Флот».
    fn fleet_service_log(&mut self, ui: &mut egui::Ui) {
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
                            let color = if event.contains("ОШИБКА")
                                || event.contains("сбой")
                                || event.contains("не удалось")
                            {
                                DANGER
                            } else {
                                INK
                            };
                            ui.label(RichText::new(event).color(color));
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
            ui.label(RichText::new("Телефонов не найдено.").color(MUTED));
            return;
        }
        let mut focus_to = None;
        let mut rename_to = None;
        let mut log_to = None;
        let mut stop = None;
        let mut start = None;
        let mut connect_to = None;
        for index in 0..self.rows.len() {
            let (title, state, working, ready, can_connect) = {
                let row = &self.rows[index];
                let paused = row
                    .identity
                    .as_deref()
                    .is_some_and(|id| self.preferences.paused_phones.contains(id));
                let action = row
                    .identity
                    .as_deref()
                    .and_then(|id| self.running_job_for(id))
                    .map(job_action);
                let connecting = row.pipe.is_some() && !row.ready;
                let control_ready = row.control_state == Some(crate::usb::ControlState::Ready);
                let working = row.ready && control_ready && !paused;
                let state = if paused && row.ready {
                    "остановлен кнопкой".to_owned()
                } else if paused {
                    "остановлен кнопкой · нет связи".to_owned()
                } else if row.ready && !control_ready {
                    "на связи · ожидает службу Android".to_owned()
                } else if row.ready {
                    match action {
                        Some(action) => format!("{action} · работает"),
                        None => "свободен · работает".to_owned(),
                    }
                } else if connecting {
                    "запускается".to_owned()
                } else {
                    "стоит · нет связи".to_owned()
                };
                let can_connect = row.present && row.pipe.is_none();
                (
                    self.device_title(row).to_owned(),
                    state,
                    working,
                    row.ready,
                    can_connect,
                )
            };
            ui.separator();
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    let name = if self.focus == index {
                        format!("{title} · на главной")
                    } else {
                        title.clone()
                    };
                    let label = ui.add(
                        egui::Label::new(RichText::new(name).strong())
                            .sense(egui::Sense::click()),
                    );
                    if label.clicked() {
                        focus_to = Some(index);
                    }
                    if label.double_clicked() && can_connect {
                        connect_to = Some(index);
                    }
                    ui.label(RichText::new(state).color(if working { INK } else { MUTED }));
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if working {
                        if ui.button("Остановить").clicked() {
                            stop = Some(index);
                        }
                    } else {
                        let button = ui.add_enabled(ready, egui::Button::new("Запустить"));
                        let button = if ready {
                            button
                        } else {
                            button.on_disabled_hover_text("телефон не на связи")
                        };
                        if button.clicked() {
                            start = Some(index);
                        }
                    }
                    if can_connect
                        && ui
                            .button("Подключить")
                            .on_hover_text("Подключить телефон по USB")
                            .clicked()
                    {
                        connect_to = Some(index);
                    }
                    if ui.button("Журнал").clicked() {
                        log_to = Some(index);
                    }
                    if ui.button("Переименовать").clicked() {
                        rename_to = Some(index);
                    }
                });
            });
        }
        if let Some(index) = focus_to {
            self.focus = index;
            self.select_focused_phone();
        }
        if let Some(index) = log_to {
            if let Some(key) = self.rows.get(index).map(|row| row.phone.key.clone()) {
                self.fleet_log_key = key;
            }
        }
        if let Some(index) = rename_to {
            if let Some(row) = self.rows.get(index) {
                let title = self.device_title(row).to_owned();
                if let Some(identity) = row.identity.clone() {
                    self.open_rename_dialog(&identity, &title);
                }
            }
        }
        if let Some(index) = stop {
            self.stop_service(index);
        }
        if let Some(index) = start {
            self.start_service(index);
        }
        if let Some(index) = connect_to {
            if let Some(row) = self.rows.get_mut(index) {
                row.connect();
            }
        }
    }

    fn stop_service(&mut self, index: usize) {
        let Some(row) = self.rows.get(index) else {
            return;
        };
        let title = self.device_title(row).to_owned();
        let identity = row.identity.clone();
        match identity {
            Some(identity) => match self.set_phone_pause(&identity, true) {
                Ok(()) => self.notice = format!("служба остановлена: {title}"),
                Err(error) => self.notice = format!("Пауза не сохранена • {error}"),
            },
            None => {
                if let Some(row) = self.rows.get_mut(index) {
                    row.generation.fetch_add(1, Ordering::AcqRel);
                }
                self.notice =
                    format!("Служба остановлена до перезапуска (телефон не привязан): {title}");
            }
        }
    }

    fn start_service(&mut self, index: usize) {
        let Some(row) = self.rows.get(index) else {
            return;
        };
        let title = self.device_title(row).to_owned();
        let Some(identity) = row.identity.clone() else {
            return;
        };
        match self.set_phone_pause(&identity, false) {
            Ok(()) => self.notice = format!("служба запущена: {title}"),
            Err(error) => self.notice = format!("Пауза не сохранена • {error}"),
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
    fn autostart_card(&mut self, ui: &mut egui::Ui) {
        let available = std::env::current_exe()
            .ok()
            .and_then(|path| path.file_name().map(|name| name.to_os_string()))
            .and_then(|name| name.into_string().ok())
            .is_some_and(|name| name.eq_ignore_ascii_case("PhoneHubUsb.exe"));
        if self
            .autostart_check
            .map_or(true, |at| at.elapsed() >= Duration::from_secs(2))
        {
            self.autostart_on = autostart::is_on();
            self.autostart_check = Some(Instant::now());
        }
        card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.heading("Запуск вместе с Windows");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let mut on = self.autostart_on;
                    let response = ui.add_enabled(available, egui::Checkbox::new(&mut on, ""));
                    let response = if available {
                        response
                    } else {
                        response.on_disabled_hover_text("только у собранного PhoneHubUsb.exe")
                    };
                    if response.changed() {
                        self.autostart_notice = autostart::set(on).unwrap_or_else(|error| error);
                        self.autostart_on = autostart::is_on();
                        self.autostart_check = Some(Instant::now());
                    }
                });
            });
            ui.label(
                RichText::new(
                    "Компьютер включился — программа запустилась сама, а с ней расписание, очередь и бот, даже если тебя нет рядом. Windows запускает программы после входа в учётную запись: если при входе спрашивается пароль, программа ждёт, пока его введут.",
                )
                .color(MUTED),
            );
            if !self.autostart_notice.is_empty() {
                ui.label(&self.autostart_notice);
            }
        });
    }

    /// Вкладка «Расписание»: карточка нового правила и список правил.
    fn calendar_page(&mut self, ui: &mut egui::Ui) {
        let mut add = false;
        card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.heading("Новое правило");
            let days = self.plan_chip_days;
            let from = if self.plan_from.trim().is_empty() {
                "21:00".to_owned()
            } else {
                self.plan_from.trim().to_owned()
            };
            let to = if self.plan_to.trim().is_empty() {
                "22:00".to_owned()
            } else {
                self.plan_to.trim().to_owned()
            };
            let say = if !days.iter().any(|day| *day) {
                "Выбери хотя бы один день.".to_owned()
            } else {
                format!(
                    "{}: начну в случайный момент между {} и {} и посмотрю {} — {}.",
                    calendar::days_text(&days),
                    from,
                    to,
                    plan_length_label(&self.plan_length),
                    plan_app_title(self.plan_platform)
                )
            };
            ui.label(RichText::new(say).color(MUTED).size(12.));
            ui.add_space(4.);
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.;
                    ui.label(RichText::new("С").size(12.).color(MUTED));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.plan_from)
                            .desired_width(56.)
                            .char_limit(5),
                    );
                });
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.;
                    ui.label(RichText::new("до").size(12.).color(MUTED));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.plan_to)
                            .desired_width(56.)
                            .char_limit(5),
                    );
                });
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.;
                    ui.label(RichText::new("Смотреть").size(12.).color(MUTED));
                    egui::ComboBox::from_id_salt("plan-length")
                        .width(130.)
                        .selected_text(plan_length_label(&self.plan_length))
                        .show_ui(ui, |ui| {
                            for &(value, label) in PLAN_LENGTHS {
                                ui.selectable_value(
                                    &mut self.plan_length,
                                    value.to_owned(),
                                    label,
                                );
                            }
                        });
                });
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.;
                    ui.label(RichText::new("Лента").size(12.).color(MUTED));
                    egui::ComboBox::from_id_salt("plan-platform")
                        .width(130.)
                        .selected_text(plan_app_title(self.plan_platform))
                        .show_ui(ui, |ui| {
                            for platform in [
                                crate::feed::Platform::TikTok,
                                crate::feed::Platform::Shorts,
                                crate::feed::Platform::Reels,
                            ] {
                                ui.selectable_value(
                                    &mut self.plan_platform,
                                    platform,
                                    plan_app_title(platform),
                                );
                            }
                        });
                });
            });
            ui.add_space(8.);
            ui.horizontal(|ui| {
                for (index, label) in ["пн", "вт", "ср", "чт", "пт", "сб", "вс"]
                    .iter()
                    .enumerate()
                {
                    let on = self.plan_chip_days[index];
                    if ui.selectable_label(on, *label).clicked() {
                        self.plan_chip_days[index] = !on;
                    }
                }
                ui.separator();
                for (label, mask) in [
                    ("все", [true; 7]),
                    ("будни", [true, true, true, true, true, false, false]),
                    ("выходные", [false, false, false, false, false, true, true]),
                ] {
                    if ui.selectable_label(false, label).clicked() {
                        self.plan_chip_days = mask;
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Добавить правило").clicked() {
                        add = true;
                    }
                });
            });
            if !self.plan_notice.is_empty() {
                ui.label(RichText::new(&self.plan_notice).color(MUTED).size(12.));
            }
        });
        if add {
            self.add_plan_from_form();
        }
        ui.add_space(10.);
        card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.heading("Правила");
            if self.plan_rules.is_empty() {
                ui.label(RichText::new("Правил нет — добавь правило выше.").color(MUTED));
            }
            let mut toggle = None;
            let mut remove = None;
            for (index, rule) in self.plan_rules.iter().enumerate() {
                let days = calendar::days_text(&rule.days);
                let window = rule.window.replace('-', "–");
                let minutes = format!(
                    "{}-{}",
                    plan_number(rule.minutes_min),
                    plan_number(rule.minutes_max)
                );
                let length = plan_length_text(&minutes);
                let platform = rule
                    .template
                    .as_ref()
                    .and_then(|job| job.feed.as_ref())
                    .map_or("лента", |feed| plan_app_title(feed.platform));
                let phone = rule.template.as_ref().map_or_else(
                    || "—".to_owned(),
                    |job| self.alias_for(&job.phone, &job.model).to_owned(),
                );
                let ink = if rule.enabled { INK } else { MUTED };
                ui.separator();
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new(format!("{days} · {window}"))
                                .strong()
                                .color(ink),
                        );
                        ui.label(
                            RichText::new(format!("{length} · {platform} · {phone}"))
                                .color(MUTED),
                        );
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("Удалить").clicked() {
                            remove = Some(index);
                        }
                        let mut enabled = rule.enabled;
                        if ui.checkbox(&mut enabled, "").changed() {
                            toggle = Some(index);
                        }
                    });
                });
            }
            if let Some(index) = toggle {
                self.plan_rules[index].enabled = !self.plan_rules[index].enabled;
                if let Err(error) = calendar::plan_save(&self.plan_rules) {
                    self.plan_rules[index].enabled = !self.plan_rules[index].enabled;
                    self.plan_notice = format!("План не сохранён • {error}");
                } else {
                    self.plan_notice.clear();
                }
            }
            if let Some(index) = remove {
                let rule = self.plan_rules.remove(index);
                if let Err(error) = calendar::plan_save(&self.plan_rules) {
                    self.plan_rules.insert(index, rule);
                    self.plan_notice = format!("План не сохранён • {error}");
                } else {
                    self.plan_notice.clear();
                }
            }
        });
    }

    /// Правило из формы на вкладке «Расписание»: окно, минуты, дни и лента
    /// передаются в тот же механизм планов сессий, что и раньше.
    fn add_plan_from_form(&mut self) {
        if !self.plan_chip_days.iter().any(|day| *day) {
            self.plan_notice = "не выбран ни один день".into();
            return;
        }
        let from = self.plan_from.trim();
        let to = self.plan_to.trim();
        let from = if from.is_empty() { "21:00" } else { from };
        let to = if to.is_empty() { "22:00" } else { to };
        let window = if from == to {
            from.to_owned()
        } else {
            format!("{from}-{to}")
        };
        let length = if self.plan_length.is_empty() {
            "20-40".to_owned()
        } else {
            self.plan_length.clone()
        };
        let days = calendar::days_text(&self.plan_chip_days);
        let platform = self.plan_platform;
        let name = format!("{} · {days}", plan_app_title(platform));
        if !self.rows.iter().any(|row| row.selected && row.ready) {
            self.select_focused_phone();
        }
        let bounds = calendar::parse_minutes(&serde_json::Value::String(length.clone())).ok();
        let targets = self
            .rows
            .iter()
            .filter(|row| row.selected && row.ready && row.capabilities.feed)
            .filter_map(|row| row.identity.clone())
            .collect::<Vec<_>>();
        let taken = bounds
            .map(|(low, high)| {
                targets
                    .iter()
                    .filter(|phone| {
                        self.plan_rules.iter().any(|rule| {
                            rule.name == name
                                && rule.days == self.plan_chip_days
                                && rule.window == window
                                && rule.minutes_min == low
                                && rule.minutes_max == high
                                && rule.template.as_ref().is_some_and(|job| {
                                    job.phone.as_str() == phone.as_str()
                                        && job
                                            .feed
                                            .as_ref()
                                            .is_some_and(|feed| feed.platform == platform)
                                })
                        })
                    })
                    .cloned()
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        if !targets.is_empty() && taken.len() == targets.len() {
            self.plan_notice = "Такое правило уже есть".into();
            return;
        }
        let previous_len = self.plan_rules.len();
        let result = self.create_session_plan(&name, &window, &length, &days, platform, &taken);
        match result {
            Ok(()) => match calendar::plan_save(&self.plan_rules) {
                Ok(()) => self.plan_notice = "План добавлен".into(),
                Err(error) => {
                    self.plan_rules.truncate(previous_len);
                    self.plan_notice = format!("План не сохранён • {error}");
                }
            },
            Err(text) => self.plan_notice = text,
        }
    }

    fn calendar_rules_block(&mut self, ui: &mut egui::Ui) {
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
    }

    fn legacy_plan_block(&mut self, ui: &mut egui::Ui) {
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
            if let Err(error) = calendar::plan_save(&self.plan_rules) {
                self.plan_rules[i].enabled = !self.plan_rules[i].enabled;
                self.session_notice = format!("План не сохранён • {error}");
            }
        }
        if let Some(i) = plan_remove {
            let rule = self.plan_rules.remove(i);
            if let Err(error) = calendar::plan_save(&self.plan_rules) {
                self.plan_rules.insert(i, rule);
                self.session_notice = format!("План не сохранён • {error}");
            }
        }
    }

    fn plan_today_block(&mut self, ui: &mut egui::Ui) {
        if !self.plan_rules.is_empty() {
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

    /// Открыть общий диалог «Имя устройства»: кнопка «Переименовать» есть
    /// на «Флоте», и её же можно поставить в «Настройках».
    fn open_rename_dialog(&mut self, identity: &str, name: &str) {
        self.rename_target = Some(identity.to_owned());
        self.rename_text = name.to_owned();
    }

    fn apply_rename(&mut self) {
        let Some(identity) = self.rename_target.clone() else {
            return;
        };
        let Some(index) = self
            .rows
            .iter()
            .position(|row| row.identity.as_deref() == Some(identity.as_str()))
        else {
            self.rename_target = None;
            self.notice = "телефон не найден".into();
            return;
        };
        let name = self.rename_text.trim().chars().take(80).collect::<String>();
        let previous = self.preferences.aliases.get(&identity).cloned();
        if name.is_empty() {
            self.preferences.aliases.remove(&identity);
        } else {
            self.preferences.aliases.insert(identity.clone(), name.clone());
        }
        self.preferences.reconnect = self.auto_connect;
        match self.save_preferences() {
            Ok(()) => {
                let shown = if name.is_empty() {
                    let model = self.rows[index].model.trim();
                    if model.is_empty() {
                        self.rows[index].phone.key.clone()
                    } else {
                        model.to_owned()
                    }
                } else {
                    name
                };
                self.rename_target = None;
                self.notice = format!("имя телефона: {shown}");
            }
            Err(error) => {
                match previous {
                    Some(old) => {
                        self.preferences.aliases.insert(identity, old);
                    }
                    None => {
                        self.preferences.aliases.remove(&identity);
                    }
                }
                self.notice = format!("не удалось сохранить имя: {error}");
            }
        }
    }

    /// Общий диалог переименования: рисуется из render_workspace, поэтому
    /// кнопку «Переименовать» можно ставить с любой страницы.
    fn rename_dialog(&mut self, ctx: &egui::Context) {
        if self.rename_target.is_none() {
            return;
        }
        let mut open = true;
        let mut save = false;
        let mut cancel = false;
        egui::Window::new("Имя устройства")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0., 0.])
            .show(ctx, |ui| {
                ui.set_min_width(300.);
                ui.label("Название");
                let field = ui.add(
                    egui::TextEdit::singleline(&mut self.rename_text)
                        .char_limit(80)
                        .desired_width(300.),
                );
                if field.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter)) {
                    save = true;
                }
                ui.label(
                    RichText::new("До 80 символов. Пустое поле вернёт название модели.")
                        .color(MUTED)
                        .size(12.),
                );
                ui.add_space(6.);
                ui.horizontal(|ui| {
                    if ui.button("Сохранить").clicked() {
                        save = true;
                    }
                    if ui.button("Отмена").clicked() {
                        cancel = true;
                    }
                });
            });
        if cancel || !open {
            self.rename_target = None;
        }
        if save {
            self.apply_rename();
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
                self.more_calendar_open = true;
                self.page = Page::More;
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
        card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.heading("Сводка");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Обновить").clicked() {
                        let period = match self.summary_period {
                            1 => crate::bot::daystats::Period::Week,
                            2 => crate::bot::daystats::Period::Month,
                            _ => crate::bot::daystats::Period::Day,
                        };
                        self.summary_text =
                            crate::bot::daystats::summary_text(period, None, jobs::now());
                        self.summary_shown = Some(period);
                    }
                    let current = match self.summary_period {
                        1 => "за неделю",
                        2 => "за месяц",
                        _ => "за сутки",
                    };
                    let previous_period = self.summary_period;
                    egui::ComboBox::from_id_salt("summary_period")
                        .selected_text(current)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut self.summary_period, 0, "за сутки");
                            ui.selectable_value(&mut self.summary_period, 1, "за неделю");
                            ui.selectable_value(&mut self.summary_period, 2, "за месяц");
                        });
                    if self.summary_period != previous_period {
                        self.summary_shown = None;
                        self.summary_text.clear();
                    }
                });
            });
            ui.add_space(10.);
            let text = if self.summary_shown.is_some() {
                self.summary_text.as_str()
            } else {
                "Нажми «Обновить»."
            };
            egui::Frame::new()
                .fill(CANVAS)
                .corner_radius(8)
                .inner_margin(10)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new(text).monospace());
                });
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
        self.vision_card(ui);
        ui.add_space(10.);
        self.phones_card(ui);
        ui.add_space(10.);
        self.autostart_card(ui);
    }

    fn phones_card(&mut self, ui: &mut egui::Ui) {
        let mut rename_to = None;
        card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.heading("Телефоны");
            ui.label(
                RichText::new(
                    "У каждого телефона своё хозяйство: очередь, расписание, вкусы и сводка. Переключаться между ними — кружками на главной, над выбором ленты. Тут просто видно, кто на связи.",
                )
                .color(MUTED)
                .size(12.),
            );
            if self.rows.is_empty() {
                ui.add_space(6.);
                ui.label(
                    RichText::new(
                        "Телефонов не видно. Подключите телефон по USB и подтвердите доступ на экране.",
                    )
                    .color(MUTED),
                );
                return;
            }
            ui.add_space(6.);
            for index in 0..self.rows.len() {
                let (title, line, identity) = {
                    let row = &self.rows[index];
                    let title = self.device_title(row).to_owned();
                    let link = if row.via_network {
                        "по сети"
                    } else {
                        "кабель"
                    };
                    let state = if row.ready {
                        "готов".to_owned()
                    } else if row.present {
                        row.status.clone()
                    } else {
                        "нет связи".to_owned()
                    };
                    (
                        title,
                        format!("{} · {link} · {state}", row.phone.key),
                        row.identity.clone(),
                    )
                };
                ui.separator();
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(RichText::new(title).strong());
                        ui.label(RichText::new(line).color(MUTED));
                    });
                    ui.with_layout(
                        egui::Layout::right_to_left(egui::Align::Center),
                        |ui| {
                            if ui
                                .add_enabled(
                                    identity.is_some(),
                                    egui::Button::new("Переименовать"),
                                )
                                .clicked()
                            {
                                rename_to = Some(index);
                            }
                        },
                    );
                });
            }
        });
        if let Some(index) = rename_to {
            if let Some(row) = self.rows.get(index) {
                let title = self.device_title(row).to_owned();
                if let Some(identity) = row.identity.clone() {
                    self.open_rename_dialog(&identity, &title);
                }
            }
        }
    }

    fn connection_block(&mut self, ui: &mut egui::Ui) {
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
    }

    fn network_block(&mut self, ui: &mut egui::Ui) {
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
                .button(if running { "Остановить" } else { "Запустить" })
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
                            self.network_notice = "Сеть запущена. Привяжите телефон по USB.".into();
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
    }

    fn phone_identity_block(&mut self, ui: &mut egui::Ui, selected: Option<&str>) {
        if self.editing_identity.as_deref() != selected {
            self.alias_edit = selected
                .and_then(|id| self.preferences.aliases.get(id))
                .cloned()
                .unwrap_or_default();
            self.group_edit = selected
                .and_then(|id| self.preferences.groups.get(id))
                .cloned()
                .unwrap_or_default();
            self.editing_identity = selected.map(str::to_owned);
        }
        let Some(identity) = selected else {
            ui.label("Подключите телефон и выберите его на вкладке «Флот».");
            return;
        };
        let mut paused = self.preferences.paused_phones.contains(identity);
        if ui
            .checkbox(&mut paused, "Пауза очереди для этого телефона")
            .changed()
        {
            match self.set_phone_pause(identity, paused) {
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
                        field.remove(identity);
                    } else {
                        field.insert(identity.to_owned(), text.trim().into());
                    }
                }
                self.persist_preferences();
            }
        });
    }
}

impl Hub {
    fn bot_phone_name(&self, phone: &str) -> String {
        let model = self
            .rows
            .iter()
            .find(|row| row.identity.as_deref() == Some(phone))
            .map_or("Телефон", |row| row.model.as_str());
        self.alias_for(phone, model).to_owned()
    }

    fn apply_bot_settings(&mut self) {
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
            if self.inbox_selected.is_none() {
                if let Some(phone) = self.rows.get(self.focus).and_then(|row| row.identity.clone()) {
                    settings.phone = Some(phone);
                }
            }
            settings.video_topic = parse(&self.inbox_topic_video)?;
            settings.links_topic = parse(&self.inbox_topic_links)?;
            settings.commands_topic = parse(&self.inbox_topic_commands)?;
            settings.notices_topic = parse(&self.inbox_topic_notices)?;
            settings.stock_topic = parse(&self.inbox_topic_stock)?;
            settings.archive_topic = parse(&self.inbox_topic_archive)?;
            settings.digest.topic = parse(&self.inbox_digest_topic)?;
            let times = crate::digest::parse_times(&self.inbox_digest_times)?;
            if settings.digest.share_saved
                && (settings.digest.since == 0
                    || times != settings.digest.times
                    || previous_target
                        != (settings.chat, settings.digest.topic.or(settings.links_topic)))
            {
                settings.digest.since = jobs::now();
            }
            if !settings.digest.share_saved {
                settings.digest.since = 0;
            }
            settings.digest.times = times;
            self.start_bot(settings)
        })();
        match result {
            Ok(()) => self.bot_setup_dirty = false,
            Err(message) => self.inbox_status = message,
        }
    }

    fn save_bot_endpoint(&mut self) {
        let endpoint = self.inbox_config.endpoint.trim().to_owned();
        if let Err(message) = crate::bot::endpoint(&endpoint) {
            self.inbox_status = message;
            return;
        }
        self.inbox_config.endpoint = endpoint.clone();
        let Some(id) = self.inbox_selected.clone() else {
            self.inbox_status = "Адрес сохранится после запуска бота".into();
            return;
        };
        let Some(mut book) = self.bot_book.clone() else {
            self.inbox_status = "Привязки Telegram недоступны".into();
            return;
        };
        if let Some(binding) = book.0.get_mut(&id) {
            binding.settings.endpoint = endpoint.clone();
            if let Err(error) = book.save() {
                self.inbox_status = format!("Адрес сервера не сохранён • {error}");
                return;
            }
            self.bot_book = Some(book);
        }
        if let Some(session) = self.inboxes.get_mut(&id) {
            session.settings.endpoint = endpoint;
        }
        self.inbox_status = "Адрес сервера сохранён".into();
    }

    fn inbox_page(&mut self, ui: &mut egui::Ui) {
        if self.inbox_selected.is_none() {
            let viewed = self
                .rows
                .get(self.focus)
                .and_then(|row| row.identity.clone());
            if viewed.is_some() {
                self.inbox_config.phone = viewed;
            }
        }
        let title = match self.inbox_config.phone.as_deref() {
            Some(phone) => format!("Telegram-бот телефона «{}»", self.bot_phone_name(phone)),
            None => "Telegram-бот".to_owned(),
        };
        let has_token = self.inbox_selected.as_ref().is_some_and(|id| {
            self.bot_book
                .as_ref()
                .is_some_and(|book| book.0.contains_key(id))
        }) || !self.inbox_token.trim().is_empty();
        let session = self
            .inbox_selected
            .as_ref()
            .and_then(|id| self.inboxes.get(id));
        let running = session.is_some_and(|session| session.writer().is_some());
        let connected = session.is_some_and(|session| session.connection.is_some());
        let trouble = session.and_then(|session| {
            let status = session.status.trim();
            if status.is_empty()
                || matches!(
                    status,
                    "Приём остановлен"
                        | "Приём включён"
                        | "Подключение…"
                        | "Останавливается…"
                        | "Очередь Telegram занята"
                )
            {
                None
            } else {
                Some(status.to_owned())
            }
        });
        let (dot, status_text) = if !has_token {
            (DANGER, "токен не задан".to_owned())
        } else if let Some(problem) = &trouble {
            (WARNING, problem.clone())
        } else if running {
            (OK, "работает".to_owned())
        } else {
            (WARNING, "остановлен".to_owned())
        };
        let mut start = false;
        let mut save_address = false;
        let mut choose: Option<Option<String>> = None;
        card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.heading(&title);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    pill(ui, dot, None, &status_text);
                });
            });
            ui.label(
                RichText::new(
                    "Кидаешь боту видео с подписью — оно уходит в публикацию на ЭТОМ телефоне. Подпись становится описанием поста. У каждого телефона может быть свой бот: выбери телефон на главной, впиши ID разрешённого чата и вставь токен его бота.",
                )
                .color(MUTED)
                .size(12.),
            );
            ui.add_space(6.);
            ui.add_enabled_ui(!connected, |ui| {
                ui.label("Токен от @BotFather");
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.inbox_token)
                            .password(true)
                            .hint_text("1234567890:AA...")
                            .desired_width(360.),
                    );
                    if ui.button("Сохранить и запустить").clicked() {
                        start = true;
                    }
                });
                ui.add_space(6.);
                let phone_line = match self.inbox_config.phone.as_deref() {
                    Some(phone) => format!("{} — выбран на главной", self.bot_phone_name(phone)),
                    None => "выбери телефон на главной".to_owned(),
                };
                ui.label("Телефон");
                ui.label(RichText::new(phone_line).color(MUTED).size(12.));
                ui.add_space(6.);
                ui.horizontal_wrapped(|ui| {
                    ui.label("ID разрешённого чата");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.inbox_chat)
                            .hint_text("числовой ID")
                            .desired_width(170.),
                    );
                    ui.label("ID владельца");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.inbox_owner)
                            .hint_text("для группы")
                            .desired_width(145.),
                    );
                });
                ui.add_space(6.);
                ui.label("Адрес уже запущенного сервера Bot API (если не нашёлся сам)");
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.inbox_config.endpoint)
                            .hint_text("http://127.0.0.1:8081")
                            .desired_width(360.),
                    );
                    if ui.button("Сохранить адрес").clicked() {
                        save_address = true;
                    }
                });
            });
            let endpoint = self.inbox_config.endpoint.trim();
            let server_line = if endpoint.is_empty()
                || endpoint.eq_ignore_ascii_case(crate::bot::CLOUD)
            {
                "видео до 20 МБ (облако Telegram). Запущенный на этом ПК сервер Bot API (telegram-bot-api, обычно порт 8081) подключится, если вписать его адрес выше.".to_owned()
            } else {
                format!("сервер Telegram: {endpoint} — видео до 2 ГБ")
            };
            ui.label(RichText::new(server_line).color(MUTED).size(12.));
            let chat_line = match self.inbox_chat.trim().parse::<i64>() {
                Ok(id) if id != 0 => format!("Работает в чате: {id}"),
                _ => {
                    "В чатах: добавь бота в группу — он заработает там так же, как в личке."
                        .to_owned()
                }
            };
            ui.label(RichText::new(chat_line).color(MUTED).size(12.));
            if !self.inboxes.is_empty() {
                ui.add_space(6.);
                ui.label(RichText::new("Боты телефонов:").color(MUTED).size(12.));
                let mut rows = vec![(
                    None,
                    format!(
                        "Новая привязка{}",
                        if self.inbox_selected.is_none() {
                            " (этот)"
                        } else {
                            ""
                        }
                    ),
                    String::new(),
                )];
                for (id, session) in &self.inboxes {
                    let phone = session.settings.phone.as_deref().map_or_else(
                        || "общий".to_owned(),
                        |phone| self.bot_phone_name(phone),
                    );
                    let current = self.inbox_selected.as_deref() == Some(id.as_str());
                    let where_line = if session.writer().is_some() {
                        "работает здесь, в окне"
                    } else {
                        "не запущен — выбери его в списке и запусти"
                    };
                    rows.push((
                        Some(id.clone()),
                        format!("{phone} — {id}{}", if current { " (этот)" } else { "" }),
                        where_line.to_owned(),
                    ));
                }
                for (id, main, second) in rows {
                    ui.separator();
                    ui.vertical(|ui| {
                        let label = ui.add(
                            egui::Label::new(RichText::new(main).strong())
                                .sense(egui::Sense::click()),
                        );
                        if label.clicked() {
                            choose = Some(id);
                        }
                        if !second.is_empty() {
                            ui.label(RichText::new(second).color(MUTED).size(12.));
                        }
                    });
                }
            }
            ui.add_space(6.);
            ui.label(
                RichText::new(
                    "Через облако Telegram отдаёт боту видео только до 20 МБ. Если на этом ПК уже запущен сервер Bot API (telegram-bot-api, обычно порт 8081) — впиши его адрес выше, тогда видео пойдёт до 2 ГБ. Сервер общий для ботов всех телефонов.",
                )
                .color(MUTED)
                .size(12.),
            );
            ui.label(
                RichText::new(
                    "Владельца бот запоминает сам: в личном чате им становится тот, кто пишет боту; в группе укажи ID владельца в «Дополнительно». Туда он будет слать подборку ссылок, тревоги и отчёты. Пробелы по краям токена программа уберёт сама, а кавычки и «bot» спереди убери.",
                )
                .color(MUTED)
                .size(12.),
            );
        });
        if let Some(id) = choose {
            self.select_bot(id);
        }
        if start {
            self.apply_bot_settings();
        }
        if save_address {
            self.save_bot_endpoint();
        }
        if !self.inbox_status.is_empty() {
            ui.label(RichText::new(&self.inbox_status).color(MUTED));
        }
        if has_token {
            ui.add_space(10.);
            let connected = self
                .inbox_selected
                .as_ref()
                .and_then(|id| self.inboxes.get(id))
                .is_some_and(|session| session.connection.is_some());
            let mut save_setup = false;
            card().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.heading("Что бот делает и где");
                ui.label(
                    RichText::new(
                        "Для каждого дела — чат и тема группы. То же, что команды /here в Telegram: поменяешь здесь — бот сразу работает по-новому. Тему указывают её числовым ID из Telegram.",
                    )
                    .color(MUTED)
                    .size(12.),
                );
                ui.add_space(6.);
                let mut dirty = false;
                ui.add_enabled_ui(!connected, |ui| {
                    for (title, field, default) in [
                        (
                            "Видео на постинг",
                            &mut self.inbox_topic_video,
                            "в любом чате и теме",
                        ),
                        ("Ссылки", &mut self.inbox_topic_links, "в любом чате и теме"),
                        ("Запасы", &mut self.inbox_topic_stock, "запасов нет"),
                        (
                            "Архив (опубликованное)",
                            &mut self.inbox_topic_archive,
                            "архива нет",
                        ),
                    ] {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(title).strong());
                            if ui
                                .add(
                                    egui::TextEdit::singleline(field)
                                        .hint_text("ID темы")
                                        .desired_width(110.),
                                )
                                .changed()
                            {
                                dirty = true;
                            }
                        });
                        let bound = !field.trim().is_empty();
                        ui.label(
                            RichText::new(if bound { "только здесь" } else { default })
                                .color(MUTED)
                                .size(12.),
                        );
                    }
                    ui.add_space(8.);
                    ui.label(RichText::new("Статистика сама").strong());
                    ui.label(
                        RichText::new(
                            "В это время каждый день бот снимает статистику и шлёт её владельцу. Недельный и месячный отчёт приходят по командам /stats неделя и /stats месяц.",
                        )
                        .color(MUTED)
                        .size(12.),
                    );
                    ui.horizontal_wrapped(|ui| {
                        ui.label("Время");
                        if ui
                            .add(
                                egui::TextEdit::singleline(&mut self.inbox_config.daystats.hour)
                                    .hint_text("ЧЧ:ММ")
                                    .desired_width(90.),
                            )
                            .changed()
                        {
                            dirty = true;
                        }
                        let on = self.inbox_config.daystats.enabled;
                        if ui
                            .selectable_label(on, "за вчера — каждый день")
                            .clicked()
                        {
                            self.inbox_config.daystats.enabled = !on;
                            dirty = true;
                        }
                        let _ = ui
                            .add_enabled(
                                false,
                                egui::Button::new("за неделю — по понедельникам"),
                            )
                            .on_disabled_hover_text("приходит по команде /stats неделя");
                        let _ = ui
                            .add_enabled(false, egui::Button::new("за месяц — 1-го"))
                            .on_disabled_hover_text("приходит по команде /stats месяц");
                    });
                });
                if dirty {
                    self.bot_setup_dirty = true;
                }
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(!connected, egui::Button::new("Сохранить"))
                        .clicked()
                    {
                        save_setup = true;
                    }
                    if self.bot_setup_dirty {
                        ui.label(
                            RichText::new("есть несохранённые изменения")
                                .color(MUTED)
                                .size(12.),
                        );
                    }
                });
            });
            if save_setup {
                self.apply_bot_settings();
            }
        }
        ui.add_space(10.);
        card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.heading("Как он решает, куда и когда");
            let width = ui.available_width();
            ui.add(egui::Label::new(hint_layout(
                &[
                    ("Подпись = текст поста как есть.", true),
                    (
                        " Первая строка — название на YouTube, весь текст — в TikTok и Instagram.\n\n",
                        false,
                    ),
                    ("Куда.", true),
                    (" По умолчанию — ", false),
                    ("во все", true),
                    (
                        " сети. Пропустить — отдельной строкой в конце подписи: «без ютуба», «кроме инсты и тиктока», «- тикток». Ещё можно снять галочку под черновиком.\n\n",
                        false,
                    ),
                    ("Когда.", true),
                    (
                        " Кнопками под черновиком: «Опубликовать сейчас», «Через час», «Своё время» или готовой датой и временем. Пока время не выбрано, видео не публикуется.\n\n",
                        false,
                    ),
                    ("Сорвалось", true),
                    (
                        " — бот напишет в ответ по заданиям со статусом «Передано» или «Проверьте телефон», а по проверке маршрута — и при ошибке.",
                        false,
                    ),
                ],
                width,
            )));
        });
    }

    fn bot_management_block(&mut self, ui: &mut egui::Ui) {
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
                if let Some(phone) = self.inbox_config.phone.clone() {
                    let label = self.alias_for(&phone, "Телефон привязан").to_owned();
                    ui.label(label);
                }
            });
            ui.checkbox(
                &mut self.inbox_config.posting,
                "Публикации из Telegram после подтверждения владельцем",
            );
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
                ui.checkbox(
                    &mut self.inbox_config.digest.share_saved,
                    "Разрешить этому боту отправлять общую подборку ссылок",
                );
                if self.inbox_config.digest.share_saved {
                    ui.horizontal_wrapped(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.inbox_digest_times)
                                .hint_text("Часы Windows через запятую, например 13:00, 21:00")
                                .desired_width(300.),
                        );
                        ui.add(
                            egui::TextEdit::singleline(&mut self.inbox_digest_topic)
                                .hint_text("ID темы подборки")
                                .desired_width(140.),
                        );
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.label("Минимум новых ссылок");
                        ui.add(
                            egui::DragValue::new(&mut self.inbox_config.digest.minimum)
                                .range(1..=200),
                        );
                    });
                    ui.label("Без расписания — отправка по запросу. Если тема подборки пуста, используется тема ссылок.");
                }
            });
            ui.collapsing("Сервер Bot API", |ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.inbox_config.media_root)
                        .hint_text("Папка файлов локального Bot API")
                        .desired_width(370.),
                );
            });
            if ui
                .add_enabled(self.bot_book.is_some(), egui::Button::new("Запустить бота"))
                .clicked()
            {
                self.apply_bot_settings();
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
            self.path_caption = caption;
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
            self.page = Page::Queue;
            self.notice = "Задача подготовлена".into();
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
            rows.push(TuningRow {
                platform,
                frames,
                language_seen,
                topic_seen,
                language_share: (language_seen >= 10)
                    .then(|| language_hits as f32 / language_seen as f32),
                topic_share: (topic_seen >= 10).then(|| topic_hits as f32 / topic_seen as f32),
            });
        }
        self.tuning = rows;
    }

    fn sync_feed_editor(&mut self) {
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
            self.feed_editor_device = device;
        }
    }

    fn feed_page(&mut self, ui: &mut egui::Ui) {
        self.sync_feed_editor();
        let device = self
            .rows
            .get(self.focus)
            .and_then(|row| row.identity.clone());
        card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.heading("Что смотреть");
            ui.add(egui::Label::new(hint_layout(
                &[
                    (
                        "Тема — своими словами, модель сверяет её с роликом по смыслу. Тем можно несколько ",
                        false,
                    ),
                    ("через запятую", true),
                    (
                        ", тогда достаточно совпадения по любой. Пусто — значит не проверять.",
                        false,
                    ),
                ],
                ui.available_width(),
            )));
            ui.add_space(4.);
            let mut save = false;
            ui.add_enabled_ui(device.is_some(), |ui| {
                let field_width = (ui.available_width() - 110.).max(160.);
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.;
                        ui.label("Тема (или несколько через запятую)");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.feed_edit.topics)
                                .hint_text("коты, кулинария, мемы")
                                .desired_width(field_width),
                        );
                    });
                    if ui.button("Сохранить").clicked() {
                        save = true;
                    }
                });
                ui.add_space(6.);
                ui.label("Не смотреть — листаю сразу, даже если тема совпала (через запятую)");
                ui.add(
                    egui::TextEdit::singleline(&mut self.feed_edit.excluded)
                        .hint_text("нейросети, мамы с детьми, пранки")
                        .desired_width(ui.available_width()),
                );
                ui.add_space(6.);
                ui.label("Языки — подходит любой из отмеченных. Ничего не отмечено — язык не проверяю.");
                let mut tokens: Vec<String> = self
                    .feed_edit
                    .languages
                    .split(',')
                    .map(|token| token.trim().to_owned())
                    .filter(|token| !token.is_empty())
                    .collect();
                let mut changed = false;
                ui.horizontal_wrapped(|ui| {
                    for (code, name) in FEED_LANGUAGES {
                        let active = tokens
                            .iter()
                            .any(|token| language_token_matches(token, code, name));
                        let label = if name.is_empty() {
                            (*code).to_owned()
                        } else {
                            format!("{code} — {name}")
                        };
                        if ui.selectable_label(active, label).clicked() {
                            if active {
                                tokens.retain(|token| !language_token_matches(token, code, name));
                            } else {
                                tokens.push((*code).to_owned());
                            }
                            changed = true;
                        }
                    }
                });
                if changed {
                    self.feed_edit.languages = tokens.join(", ");
                }
            });
            if save {
                if let Some(id) = device.as_ref() {
                    self.preferences
                        .interests
                        .insert(id.clone(), self.feed_edit.clone());
                    self.persist_preferences_quiet();
                    self.tuning_updated = None;
                }
            }
        });
        ui.add_space(10.);
        card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.heading("Насколько ленты уже настроены");
            ui.label(
                RichText::new(
                    "Каждая соцсеть учится отдельно, по последним 40 роликам. Сначала лента привыкает к языку — потом всё внимание теме. Черта на шкале языка — порог, после которого язык считается настроенным.",
                )
                .color(MUTED)
                .size(12.),
            );
            ui.add_space(8.);
            self.refresh_tuning();
            let saved = device
                .as_ref()
                .and_then(|id| self.preferences.interests.get(id))
                .cloned()
                .unwrap_or_default();
            let langs: Vec<String> = saved
                .languages
                .split(',')
                .map(|token| token.trim().to_owned())
                .filter(|token| !token.is_empty())
                .collect();
            let topic = saved.topics.trim().to_owned();
            let has_langs = !langs.is_empty();
            let has_topic = !topic.is_empty();
            let tuning = self.tuning.clone();
            if device.is_none() {
                ui.label(
                    RichText::new("Телефон не выбран — выбери его на главной.")
                        .color(MUTED),
                );
            } else if (!has_langs && !has_topic) || tuning.is_empty() {
                ui.label(
                    RichText::new("Задай тему или отметь язык — тогда покажу.")
                        .color(MUTED),
                );
            } else {
                ui.columns(3, |columns| {
                    for (column, row) in columns.iter_mut().zip(tuning) {
                        tune_card(column, row, &langs, &topic);
                    }
                });
            }
        });
        ui.add_space(10.);
        card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.heading("Как это работает");
            ui.add(egui::Label::new(how_it_works_layout(ui.available_width())));
        });
    }

    fn feed_extras_page(&mut self, ui: &mut egui::Ui) {
        use crate::feed::Platform;
        egui::CollapsingHeader::new("Площадка и длительность сессии").show(ui, |ui| {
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
                ui.label(
                    RichText::new("В конце сессии приложение закрывается, экран блокируется")
                        .color(MUTED),
                );
            });
        });
        egui::CollapsingHeader::new("Человекоподобное поведение").show(ui, |ui| {
            self.sync_feed_editor();
            let device = self
                .rows
                .get(self.focus)
                .and_then(|row| row.identity.clone());
            let mut changed = false;
            ui.add_enabled_ui(device.is_some(), |ui| {
                changed = ui
                    .checkbox(
                        &mut self.feed_edit.behavior.human,
                        "Человекоподобное поведение",
                    )
                    .on_hover_text(
                        "Паузы разной длины, лайки, редкие комментарии, «отвлечения» и досмотры. Без него — ровные паузы и только просмотр.",
                    )
                    .changed();
            });
            if changed {
                if let Some(id) = device {
                    self.preferences
                        .interests
                        .insert(id, self.feed_edit.clone());
                    self.persist_preferences();
                    self.tuning_updated = None;
                }
            }
        });
        egui::CollapsingHeader::new("Последние сессии").show(ui, |ui| {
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
                ui.horizontal_wrapped(|ui| {
                    row_cell(ui, self.alias_for(&job.phone, &job.model), 150.);
                    if let Some(feed) = &job.feed {
                        row_cell(ui, feed.platform.title(), 135.);
                    }
                    ui.label(jobs::display_time(job.at));
                    if let Some(report) = &job.feed_report {
                        if report.vision_checks + report.vision_misses + report.vision_vetoes > 0 {
                            ui.label(format!(
                                "Модель • оценок {} · без ответа {} · остановок {}",
                                report.vision_checks, report.vision_misses, report.vision_vetoes
                            ));
                        }
                        if report.background_frames + report.background_misses > 0 {
                            ui.label(format!(
                                "Фоновый разбор · кадров {} · пропущено {}",
                                report.background_frames, report.background_misses
                            ));
                        }
                        if report.recovery_attempts > 0 {
                            ui.label(format!(
                                "Возвраты {} из {}",
                                report.recoveries, report.recovery_attempts
                            ));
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
                        ui.label(format!(
                            "{} с · Проверок {} · Свайпов {} · По теме {} · Исключено {} · Не определено {}",
                            report.seconds,
                            report.samples,
                            report.swipes,
                            report.relevant,
                            report.excluded,
                            report.unknown
                        ));
                        status_badge(ui, &report.outcome, job_color(job.status));
                    } else {
                        status_badge(
                            ui,
                            if job.status == Status::Done {
                                "Завершено"
                            } else {
                                job.status.label()
                            },
                            job_color(job.status),
                        );
                    }
                });
            }
        });
    }

    fn vision_card(&mut self, ui: &mut egui::Ui) {
        card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.heading("Нейросеть для разбора роликов");
            ui.label(
                RichText::new(
                    "Модель смотрит на кадр и говорит, о чём ролик. Считать может сервер в твоей сети или сервис по API — разговор с ними одинаковый, отличаются только адрес, ключ и имя модели.",
                )
                .color(MUTED)
                .size(12.),
            );
            ui.add_space(6.);
            let mut reload_models = false;
            ui.add_enabled_ui(self.api_receiver.is_none(), |ui| {
                ui.label("Ключ от сервиса");
                ui.horizontal_wrapped(|ui| {
                    let hint = if self.vision_settings.has_key() {
                        "ключ сохранён — впиши новый, чтобы сменить"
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
                        if self.api_key.trim().is_empty() {
                            self.api_result = "вставь ключ в поле".into();
                        } else {
                            self.insert_vision_key();
                        }
                    }
                });
                ui.label(
                    RichText::new(
                        "Этого достаточно: сервис, адрес и модель определятся по самому ключу, зрение переключится на него. Всё, что ниже, нужно только для настройки вручную.",
                    )
                    .small()
                    .color(MUTED),
                );
                if !self.api_result.is_empty() {
                    ui.label(RichText::new(&self.api_result).small().color(MUTED));
                }
                ui.horizontal_wrapped(|ui| {
                    ui.label("Где считать");
                    let mut place = self.api_place.clone();
                    egui::ComboBox::from_id_salt("vision-place")
                        .selected_text(if place == "local" {
                            "В своей сети — LM Studio"
                        } else {
                            "По API — сервис в интернете"
                        })
                        .show_ui(ui, |ui| {
                            ui.selectable_value(
                                &mut place,
                                "local".into(),
                                "В своей сети — LM Studio",
                            );
                            ui.selectable_value(
                                &mut place,
                                "api".into(),
                                "По API — сервис в интернете",
                            );
                        });
                    if place != self.api_place {
                        let was_local = self.api_place == "local";
                        self.api_place = place;
                        if self.api_place == "local" {
                            let current = self.api_url.trim();
                            let preset_url = crate::api::PRESETS.iter().any(|entry| {
                                !entry.1.is_empty() && current.eq_ignore_ascii_case(entry.1)
                            });
                            if current.is_empty() || preset_url {
                                self.api_url = crate::api::LOCAL_URL.to_owned();
                            }
                        } else if was_local && self.api_url.trim() == crate::api::LOCAL_URL {
                            if let Some((_, url, _)) = crate::api::preset(&self.api_service) {
                                if !url.is_empty() {
                                    self.api_url = url.to_owned();
                                }
                            }
                        }
                        reload_models = true;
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
                            reload_models = true;
                        }
                    }
                });
                ui.label("Адрес");
                {
                    let hint = if self.api_place == "local" {
                        crate::api::LOCAL_URL
                    } else {
                        "https://…/v1"
                    };
                    let response = ui.add(
                        egui::TextEdit::singleline(&mut self.api_url)
                            .hint_text(hint)
                            .desired_width(430.),
                    );
                    if response.lost_focus() && response.changed() {
                        reload_models = true;
                    }
                }
                let models_missing = self.api_models.is_empty() && self.api_models_missing;
                let auto_label = if models_missing {
                    "выбрать самой (список сервис не отдал)"
                } else {
                    "выбрать самой"
                };
                let selected_text = if self.api_manual_model {
                    "вписать руками…".to_owned()
                } else if self.api_model.trim().is_empty() {
                    auto_label.to_owned()
                } else {
                    self.api_model.trim().to_owned()
                };
                ui.horizontal_wrapped(|ui| {
                    ui.label("Модель");
                    egui::ComboBox::from_id_salt("vision-model")
                        .selected_text(selected_text)
                        .show_ui(ui, |ui| {
                            if ui
                                .selectable_label(
                                    !self.api_manual_model && self.api_model.trim().is_empty(),
                                    auto_label,
                                )
                                .clicked()
                            {
                                self.api_manual_model = false;
                                self.api_model.clear();
                            }
                            for name in &self.api_models {
                                let selected =
                                    !self.api_manual_model && self.api_model.trim() == name;
                                if ui.selectable_label(selected, name).clicked() {
                                    self.api_model = name.clone();
                                    self.api_manual_model = false;
                                }
                            }
                            if ui
                                .selectable_label(self.api_manual_model, "вписать руками…")
                                .clicked()
                            {
                                self.api_manual_model = true;
                            }
                        });
                });
                if self.api_manual_model {
                    ui.label("Имя модели");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.api_model)
                            .hint_text("как она называется у сервиса")
                            .desired_width(300.),
                    );
                }
                ui.horizontal_wrapped(|ui| {
                    if ui.button("Сохранить").clicked() {
                        if !self.api_manual_model
                            && self.api_model.trim().is_empty()
                            && self.api_place == "local"
                        {
                            if let Some(first) = self.api_models.first().cloned() {
                                self.api_model = first;
                            }
                        }
                        self.save_vision_draft(None);
                    }
                });
                if !self.api_models.is_empty() {
                    let count = self.api_models.len();
                    ui.label(
                        RichText::new(format!(
                            "Видят картинки: {count} {}",
                            if count == 1 { "модель" } else { "модели" }
                        ))
                        .small()
                        .color(MUTED),
                    );
                }
                let client = self.vision.read().ok().and_then(|slot| slot.clone());
                if let Some(client) = client {
                    let ready = self.vision_settings.analysis && client.active();
                    let text = if ready {
                        format!("Сейчас работает: {}", client.label())
                    } else {
                        format!("Зрение не готово: {}", client.label())
                    };
                    ui.label(RichText::new(text).color(MUTED));
                }
            });
            if reload_models {
                self.load_vision_models();
            }
        });
    }

    fn vision_extra_section(&mut self, ui: &mut egui::Ui) {
        let mut save_queue = false;
        ui.add_enabled_ui(self.api_receiver.is_none(), |ui| {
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
                if ui.button("Сохранить").clicked() {
                    save_queue = true;
                }
            });
            ui.horizontal_wrapped(|ui| {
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
                        self.api_models_receiver.is_none(),
                        egui::Button::new("Список моделей"),
                    )
                    .clicked()
                {
                    self.load_vision_models();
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
        if save_queue {
            self.save_vision_draft(None);
        }
        ui.label(
            RichText::new(
                "Проверка API отправляет модели тестовый кадр с цветами и при отказе подбирает другую модель. При включённом анализе PhoneHub отправляет кадры из настроенных сессий и накопленные кадры фонового разбора.",
            )
            .color(MUTED),
        );
        ui.separator();
        ui.label(&self.api_result);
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
        self.api_manual_model = false;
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
        self.api_models.clear();
        self.api_models_missing = false;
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
    fn home_page(&mut self, ui: &mut egui::Ui) {
        let active_identity = self
            .rows
            .get(self.focus)
            .and_then(|row| row.identity.clone());
        let can_stop = self.focused_busy();
        let busy = can_stop || self.posting_pending.is_some();
        let phone_ready = self.rows.get(self.focus).is_some_and(|row| row.ready);
        let watch_ready = !busy
            && self.jobs_available
            && !self.preferences.queue_paused
            && self.rows.get(self.focus).is_some_and(|row| {
                row.ready
                    && row.capabilities.feed
                    && row
                        .identity
                        .as_deref()
                        .is_some_and(|id| !self.preferences.paused_phones.contains(id))
            });
        let watch_caption = if phone_ready {
            format!("живая сессия · {}", self.feed_platform.title())
        } else {
            "телефона не видно — нажми, скажу почему".to_owned()
        };
        let queue_count = self.queue_line_count();
        let post_caption = if queue_count > 0 {
            format!("первое из очереди · {queue_count} шт.")
        } else {
            "очередь пуста".to_owned()
        };
        let actions = [
            (
                true,
                "Смотреть ленту",
                "▶",
                FEED_ACCENT,
                watch_ready,
                watch_caption,
            ),
            (
                false,
                "Опубликовать",
                "↑",
                ACCENT,
                self.publish_enabled(),
                post_caption,
            ),
        ];
        ui.columns(2, |columns| {
            for (ui, (watch, title, symbol, color, enabled, caption)) in
                columns.iter_mut().zip(actions)
            {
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
                    12.,
                    egui::TextFormat {
                        font_id: egui::FontId::proportional(17.),
                        color: INK,
                        ..Default::default()
                    },
                );
                label.append(
                    &format!("\n{caption}"),
                    0.,
                    egui::TextFormat {
                        font_id: egui::FontId::proportional(12.),
                        color: MUTED,
                        ..Default::default()
                    },
                );
                let button = egui::Button::new(label)
                    .fill(CONTROL)
                    .stroke(egui::Stroke::new(1_f32, BORDER))
                    .corner_radius(12);
                let response = ui
                    .add_enabled_ui(enabled, |ui| {
                        ui.add_sized([ui.available_width(), 86.], button)
                    })
                    .inner;
                let response = response.on_hover_text(if watch {
                    "Запустить просмотр ленты на выбранном телефоне"
                } else {
                    "Отправить на публикацию первое готовое задание из очереди"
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
        if self.rows.len() > 1 {
            let chips = self
                .rows
                .iter()
                .enumerate()
                .map(|(index, row)| {
                    let name = self.device_title(row).to_owned();
                    let link = if !row.ready {
                        "отключён"
                    } else if row.via_network {
                        "по сети"
                    } else {
                        "кабель"
                    };
                    let suffix = if !row.ready {
                        if row.pipe.is_some() {
                            " · запускается".to_owned()
                        } else {
                            " · нет связи".to_owned()
                        }
                    } else if let Some(identity) = row.identity.as_deref() {
                        if let Some(job) = self.running_job_for(identity) {
                            format!(" · {}", job_action(job))
                        } else if self.preferences.paused_phones.contains(identity) {
                            " · остановлен".to_owned()
                        } else {
                            String::new()
                        }
                    } else {
                        String::new()
                    };
                    (
                        index,
                        format!("{name}{suffix}"),
                        format!("{} · {link}", row.phone.key),
                    )
                })
                .collect::<Vec<_>>();
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Телефон:").color(MUTED).size(13.));
                let previous = self.focus;
                for (index, text, hint) in &chips {
                    if ui
                        .selectable_label(self.focus == *index, text)
                        .on_hover_text(hint)
                        .clicked()
                    {
                        self.focus = *index;
                    }
                }
                if self.focus != previous {
                    self.select_focused_phone();
                }
            });
            ui.add_space(6.);
        }
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Лента:").color(MUTED).size(13.));
            for platform in [
                crate::feed::Platform::TikTok,
                crate::feed::Platform::Shorts,
                crate::feed::Platform::Reels,
            ] {
                ui.selectable_value(&mut self.feed_platform, platform, platform.title());
            }
        });
        ui.add_space(11.);
        let enabled_rules = self.enabled_rule_count();
        let serve_hint = if enabled_rules >= 1 {
            format!(
                "сессии по расписанию ({enabled_rules} {}) и публикации из очереди — сами, без кнопок",
                if enabled_rules == 1 {
                    "правило"
                } else {
                    "правил"
                }
            )
        } else {
            "правил в расписании нет — добавь их на вкладке «Расписание», и служба поднимется сама"
                .to_owned()
        };
        let (serve_color, serve_text) = if self.preferences.queue_paused {
            (DANGER, "на паузе")
        } else if enabled_rules > 0 {
            (OK, "работает")
        } else {
            (WARNING, "нечего делать")
        };
        card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new("Служба по расписанию").strong().size(16.));
                    ui.label(RichText::new(serve_hint).color(MUTED));
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    pill(ui, serve_color, None, serve_text);
                });
            });
        });
        ui.add_space(10.);
        let running_action = active_identity
            .as_deref()
            .and_then(|phone| self.running_job_for(phone))
            .map(job_action);
        card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new("Что происходит").strong().size(16.));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add_enabled(can_stop, egui::Button::new("Остановить"))
                        .on_hover_text("Остановить текущее задание на выбранном телефоне")
                        .clicked()
                    {
                        if let Some(row) = self.rows.get(self.focus) {
                            row.generation.fetch_add(1, Ordering::AcqRel);
                        }
                    }
                    if busy {
                        if let Some(action) = &running_action {
                            ui.label(RichText::new(action).color(ACCENT).size(13.));
                        }
                    }
                });
            });
            egui::Frame::new()
                .fill(CANVAS)
                .corner_radius(8)
                .inner_margin(10)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    egui::ScrollArea::vertical()
                        .id_salt("home-console")
                        .stick_to_bottom(true)
                        .max_height(170.)
                        .show(ui, |ui| {
                            if self.log.is_empty() {
                                ui.label(
                                    RichText::new("Пока ничего не запускали.").color(MUTED),
                                );
                            }
                            for event in &self.log {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(event).color(log_color(event)).size(12.),
                                    )
                                    .truncate(),
                                )
                                .on_hover_text(event);
                            }
                        });
                });
        });
        ui.add_space(13.);
        let (day_start, day_end) = crate::bot::daystats::Period::Day.bounds(jobs::now());
        let in_today = |at: u64| at >= day_start && at < day_end;
        let selected_phone = active_identity.as_deref();
        let sessions_today = self
            .jobs
            .iter()
            .filter(|job| {
                selected_phone.is_some_and(|phone| job.phone == phone)
                    && job.feed.is_some()
                    && matches!(
                        job.status,
                        Status::Running | Status::Done | Status::Uncertain
                    )
                    && in_today(job.result.as_ref().map_or(job.at, |result| result.at))
            })
            .count();
        let publications_today = self
            .jobs
            .iter()
            .filter(|job| {
                selected_phone.is_some_and(|phone| job.phone == phone)
                    && job.publication.is_some()
                    && !crate::posting::is_check(job)
                    && job.status == Status::Done
                    && in_today(job.result.as_ref().map_or(job.at, |result| result.at))
            })
            .count();
        let next_plan = self.next_planned_time(chrono::Local::now());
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
    }

    fn more_page(&mut self, ui: &mut egui::Ui) {
        let selected = self
            .rows
            .get(self.focus)
            .and_then(|row| row.identity.clone());
        egui::CollapsingHeader::new("Подключение")
            .show(ui, |ui| self.connection_block(ui));
        egui::CollapsingHeader::new("Сетевое подключение")
            .show(ui, |ui| self.network_block(ui));
        egui::CollapsingHeader::new("Имя и группа телефона").show(ui, |ui| {
            self.phone_identity_block(ui, selected.as_deref());
        });
        egui::CollapsingHeader::new("Управление ботом")
            .show(ui, |ui| self.bot_management_block(ui));
        egui::CollapsingHeader::new("Нейросеть: дополнительно")
            .show(ui, |ui| self.vision_extra_section(ui));
        self.mdm_settings(ui, selected.as_deref());
        ui.add_space(6.);
        egui::CollapsingHeader::new("Резервные копии")
            .show(ui, |ui| self.backup_page(ui));
        egui::CollapsingHeader::new("Маршруты").show(ui, |ui| self.scenarios_page(ui));
        egui::CollapsingHeader::new("Диагностика").show(ui, |ui| self.diagnostics_page(ui));
        egui::CollapsingHeader::new("Журнал USB").show(ui, |ui| self.log_page(ui));
        egui::CollapsingHeader::new("Файлы телефона").show(ui, |ui| self.files_page(ui));
        egui::CollapsingHeader::new("Управление").show(ui, |ui| {
            if !self.rows.iter().any(|row| row.selected) {
                if let Some(row) = self.rows.get_mut(self.focus).filter(|row| row.ready) {
                    row.selected = true;
                }
            }
            let ctx = ui.ctx().clone();
            self.device_controls(ui, &ctx);
            self.device_view(ui, &ctx);
        });
        egui::CollapsingHeader::new("Входящие папки").show(ui, |ui| self.watched_page(ui));
        egui::CollapsingHeader::new("Подборка ссылок")
            .show(ui, |ui| self.library_page(ui));
        egui::CollapsingHeader::new("Аналитика").show(ui, |ui| self.analytics_page(ui));
        let open_calendar = std::mem::take(&mut self.more_calendar_open);
        egui::CollapsingHeader::new("Расписание запусков")
            .open(open_calendar.then_some(true))
            .show(ui, |ui| self.calendar_rules_block(ui));
        egui::CollapsingHeader::new("План сессий ленты")
            .show(ui, |ui| self.legacy_plan_block(ui));
        egui::CollapsingHeader::new("План на сегодня")
            .show(ui, |ui| self.plan_today_block(ui));
        ui.add_space(6.);
        self.queue_extras_page(ui);
        self.recent_jobs_block(ui);
        self.feed_extras_page(ui);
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
