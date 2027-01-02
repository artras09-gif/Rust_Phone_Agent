#![windows_subsystem = "windows"]
mod analytics;
mod api;
mod autostart;
mod backup;
mod bot;
mod bot_fleet;
mod bot_post;
mod bot_more;
mod bot_ops;
mod calendar;
mod content;
mod cover;
mod digest;
mod escape;
mod feed;
mod inbox;
mod jobs;
mod journal;
mod legacy;
mod library;
mod mdm;
mod mdm_ui;
mod media;
mod network;
mod personality;
mod posting;
mod postspec;
mod prefs;
mod receipts;
mod scenario;
mod shelf;
mod ui;
mod usb;
mod watch;
mod winusb;
use eframe::egui::{self};
use jobs::{Job, Status};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc,
};
use std::time::{Duration, Instant};
use ui::Page;
use usb::{Capabilities, Event, Phone};

/// Справка бота: команды, которые повторяют возможности программы.
const BOT_HELP: &str = "Телефон
/status · /phones · /state · /health · /shot · /tree · /harvest
/wake · /lock · /unlock · /home · /back · /open <пакет> · /text <текст> · /swipe <вверх|вниз|влево|вправо>
/files · /get <имя> · /put <путь> · /share <имя> · /record <start|stop|status>

Очередь
/queue · /recent [N] · /cancel N · /retry N · /first
/stop [all] · /resume [all]

Лента
/feed <площадка> <минуты> [человек] [фон] [безмодели] [безоткрытия] [безвосстановления]
/feed topics|exclude|langs <текст> · /feed interests|tuning|report

Публикации и статистика
/post — ответ на видео · /check <площадка> [маршрут] · /measure <площадка> [период]
/stats [период] · /stats каждый день ЧЧ:ММ · /stats export <путь.csv> [дней]

Маршруты
/routes · /route <площадка> · /rollback <площадка> да
/route <площадка> export <путь> · import <путь> да · use <ссылка> да
/route <площадка> add [N] <операция> · move N M · del N да
/recipes <файл> · /route <площадка> recipe <файл> <ключ> да
Шаги для add: wait <мс>, open, wait_for_app, back, home, wake, lock, hide_keyboard, text <значение>, click id|text <значение>, wait_for id|text <значение> [мс], tap x y [мс], swipe x1 y1 x2 y2

Расписание
/rules · /rule <feed|measure|check> <площадка> [минуты] <время> <дни> [название] · /rule on|off N · /rule delete N да
/plans · /plan <площадка> <окно> <минуты> <дни> [название] · /plan on|off N · /plan delete N да

Копии и профили
/backup [папка] · /backups [папка] · /restore N да · /profiles · /profile next N да

Настройки
/settings · /name <имя> · /group <группа> · /network [start <адрес>|stop|pair|forget]
/set <очередь|автозапуск|переподключение|анализ|уведомления|публикации|команды> <вкл|выкл>

Папка с видео, разбор ленты, ссылки
/watch · /watch set <папка> [площадки] [авто|проба] [дети|недети] · /watch on|off
/summary [дней] · /analyze · /links [N] · /saved [N] · /link <адрес> [заметка]

Журнал и темы
/journal [N] · /here [дело] · /everywhere [дело]";

/// Путь без служебного префикса Windows: «\\?\C:\…» → «C:\…».
fn plain_path(path: &std::path::Path) -> String {
    let text = path.display().to_string();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{rest}");
    }
    text.strip_prefix(r"\\?\").unwrap_or(&text).to_owned()
}

/// Общий вход для `usb.rs`/`main.rs`: умеет ли агент закрывать приложение
/// командой `close <package>` (см. `feed::agent_has_close`).
#[allow(dead_code)]
pub(crate) fn agent_has_close(features: &str) -> bool {
    feed::agent_has_close(features)
}
#[derive(serde::Deserialize)]
struct RemoteFile {
    name: String,
    size: u64,
}
struct Row {
    phone: Phone,
    network: network::Network,
    via_network: bool,
    usb_notice: String,
    selected: bool,
    present: bool,
    vision: api::VisionSlot,
    ready: bool,
    control_state: Option<usb::ControlState>,
    status: String,
    model: String,
    identity: Option<String>,
    capabilities: Capabilities,
    health: usb::SessionHealth,
    projected_frame: bool,
    projection_active: bool,
    next_capture_check: Option<Instant>,
    generation: Arc<AtomicU64>,
    diagnostic: Option<(String, String)>,
    remote_files: Vec<RemoteFile>,
    phone_links: Option<Vec<library::PhoneLink>>,
    shot_pending: bool,
    retry_at: Option<Instant>,
    pipe: Option<(SyncSender<String>, Receiver<Event>)>,
    probe: Option<bot_more::Probe>,
    /// Команды бота, ждущие ответа телефона: подпись, вид ответа и команда.
    probe_queue: std::collections::VecDeque<(String, Option<String>, String)>,
    frame: Option<(egui::TextureHandle, Vec<u8>)>,
}
impl Row {
    fn new(phone: Phone) -> Self {
        Self {
            phone,
            network: network::Network::default(),
            via_network: false,
            usb_notice: String::new(),
            selected: false,
            present: true,
            vision: api::VisionSlot::default(),
            ready: false,
            control_state: None,
            status: "Ожидает подключения".into(),
            model: String::new(),
            identity: None,
            capabilities: Capabilities::default(),
            health: usb::SessionHealth::default(),
            projected_frame: false,
            projection_active: false,
            next_capture_check: None,
            generation: Arc::new(AtomicU64::new(0)),
            diagnostic: None,
            remote_files: Vec::new(),
            phone_links: None,
            shot_pending: false,
            retry_at: None,
            pipe: None,
            probe: None,
            probe_queue: std::collections::VecDeque::new(),
            frame: None,
        }
    }
    fn connect(&mut self) {
        let (tx, rx) = mpsc::sync_channel(8);
        let (out, events) = mpsc::channel();
        let p = self.phone.clone();
        let generation = self.generation.clone();
        let vision = self.vision.clone();
        let network = self.network.clone();
        self.capabilities = Capabilities::default();
        self.usb_notice.clear();
        self.projection_active = false;
        self.status = "Подключение…".into();
        self.retry_at = Some(Instant::now() + Duration::from_secs(8));
        self.ready = false;
        self.control_state = None;
        self.pipe = Some((tx, events));
        std::thread::Builder::new()
            .name(p.key.clone())
            .spawn(move || {
                if let Err(e) = usb::worker(p, rx, out.clone(), generation, vision, network) {
                    out.send(Event::Message(format!("Ошибка • {e}"))).ok();
                }
            })
            .unwrap();
    }
    fn update(&mut self, ctx: &egui::Context, jobs: &mut Vec<Job>) -> bool {
        let mut changed = false;
        if let Some((_, rx)) = &self.pipe {
            loop {
                match rx.try_recv() {
                    Ok(Event::Heartbeat(latency)) => self.health.ping(latency, Instant::now()),
                    Ok(Event::UsbStandby(message)) => self.usb_notice = message,
                    Ok(Event::Recovering) => {
                        self.health.lost(Instant::now());
                        self.ready = false;
                        self.status = "Восстановление связи…".into();
                    }
                    Ok(Event::Ready(model, identity, capabilities, via_network)) => {
                        self.via_network = via_network;
                        if self.identity.is_some() && self.identity != identity {
                            self.health = usb::SessionHealth::default();
                        }
                        self.health.connected(Instant::now());
                        self.model = model;
                        self.identity = identity;
                        self.capabilities = capabilities;
                        self.ready = true;
                        self.control_state =
                            (!capabilities.control_lifecycle).then_some(usb::ControlState::Ready);
                        self.status = if self.control_state.is_some() {
                            "На связи".into()
                        } else {
                            "На связи · проверяю службу управления".into()
                        };
                    }
                    Ok(Event::Control(state)) => {
                        if self.control_state != Some(state) {
                            self.control_state = Some(state);
                            self.status = state.status().into();
                            let _ = journal::add("Служба Android", &self.phone.key, state.status());
                        }
                    }
                    Ok(Event::Diagnostic(kind, data)) => {
                        if let Some(probe) = &mut self.probe {
                            if probe.answer.is_none() && probe.kind.as_deref() == Some(kind.as_str())
                            {
                                probe.answer =
                                    Some(bot_more::ProbeAnswer::Text(data.clone()));
                            }
                        }
                        if kind == "capture_status" {
                            self.projection_active =
                                serde_json::from_str::<serde_json::Value>(&data)
                                    .is_ok_and(|state| state["mode"] == "preview");
                        }
                        if kind == "files" {
                            self.remote_files = serde_json::from_str(&data).unwrap_or_default();
                        }
                        if kind == "links" {
                            self.phone_links = serde_json::from_str(&data).ok();
                        } else {
                            self.diagnostic = Some((kind, data));
                        }
                    }
                    Ok(Event::Progress(text)) => {
                        self.status = text;
                    }
                    Ok(Event::Message(s)) => {
                        if let Some(probe) = &mut self.probe {
                            if probe.answer.is_none()
                                && (probe.kind.is_none() || s.starts_with("Ошибка"))
                            {
                                probe.answer =
                                    Some(bot_more::ProbeAnswer::Text(s.clone()));
                            }
                        }
                        self.status = s;
                        self.shot_pending = false;
                    }
                    Ok(Event::FeedReport(id, report)) => {
                        if let Some(job) = jobs.get_mut(id) {
                            job.feed_report = Some(report);
                            changed = true;
                        }
                    }
                    Ok(Event::Analytics(id, snapshot)) => {
                        if let Some(job) = jobs.get_mut(id) {
                            job.snapshot = Some(snapshot);
                            changed = true;
                        }
                    }
                    Ok(Event::JobDeferred(id)) => {
                        changed |= jobs::defer(jobs, id);
                    }
                    Ok(Event::Job(id, outcome, detail)) => {
                        let time = jobs::now();
                        if let Some(job) = jobs.get_mut(id) {
                            if job.status == Status::Running {
                                job.result = Some(posting::ResultInfo {
                                    at: time,
                                    text: detail,
                                });
                            }
                        }
                        changed |= jobs::complete(jobs, id, outcome, time);
                    }
                    Ok(Event::Screen(img, bytes, projected)) => {
                        if let Some(probe) = &mut self.probe {
                            if probe.answer.is_none() && probe.kind.as_deref() == Some("shot")
                            {
                                probe.answer =
                                    Some(bot_more::ProbeAnswer::Shot(bytes.clone()));
                            }
                        }
                        self.projected_frame = projected;
                        self.frame = Some((
                            ctx.load_texture(&self.phone.key, img, Default::default()),
                            bytes,
                        ))
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(_) => {
                        self.health.lost(Instant::now());
                        self.pipe = None;
                        self.ready = false;
                        self.shot_pending = false;
                        self.probe_queue.clear();
                        if let Some(probe) = &mut self.probe {
                            probe.answer = Some(bot_more::ProbeAnswer::Text(
                                "Связь с телефоном прервалась".into(),
                            ));
                        }
                        break;
                    }
                }
            }
        }
        changed
    }
}
#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum CalendarKind {
    /// Правила «файл или сценарий» из прежних версий продолжают выполняться,
    /// но новые больше не создаются.
    #[allow(dead_code)]
    Queue,
    #[default]
    Feed,
    Analytics,
    RouteCheck,
}

#[derive(Default)]
struct Hub {
    rows: Vec<Row>,
    network: network::Network,
    network_address: String,
    network_notice: String,
    mdm: mdm_ui::Panel,
    stats_targets: [bool; 5],
    stats_open: bool,
    stats_by_post: bool,
    stats_posts: std::collections::BTreeMap<posting::Platform, String>,
    stats_accounts: std::collections::BTreeMap<posting::Platform, String>,
    stats_days: u64,
    stats_period: String,
    stats_export: String,
    stats_evidence: Option<(egui::TextureHandle, std::path::PathBuf)>,
    library: Vec<library::Link>,
    library_available: bool,
    link_address: String,
    link_note: String,
    link_filter: String,
    posting_targets: [bool; 5],
    cover_path: Option<String>,
    youtube_audience: Option<bool>,
    posting_pending: Option<Receiver<Result<Vec<Job>, String>>>,
    watch_edit: watch::Rule,
    watch_identity: Option<String>,
    watch_status: std::collections::BTreeMap<String, String>,
    watch_scanner: watch::Scanner,
    watch_pending: Option<Receiver<watch::Report>>,
    last_watch_check: Option<Instant>,
    feed_platform: feed::Platform,
    feed_minutes: u32,
    feed_open_app: bool,
    feed_recover: bool,
    feed_vision: bool,
    feed_background: bool,
    vision: api::VisionSlot,
    content_worker: Option<content::Worker>,
    content_view: Option<ui::ContentView>,
    content_all_phones: bool,
    calendar_kind: CalendarKind,
    more_calendar_open: bool,
    feed_edit: feed::Interests,
    feed_editor_device: Option<String>,
    tuning: Vec<ui::TuningRow>,
    tuning_phone: Option<String>,
    tuning_updated: Option<Instant>,
    vision_settings: api::Settings,
    api_place: String,
    api_service: String,
    api_manual_model: bool,
    api_url: String,
    api_model: String,
    api_key: String,
    api_result: String,
    api_receiver: Option<Receiver<Result<String, String>>>,
    api_models: Vec<String>,
    api_models_missing: bool,
    api_models_receiver: Option<Receiver<Result<Vec<String>, String>>>,
    analysis_pending: Option<Receiver<Result<String, String>>>,
    inboxes: std::collections::BTreeMap<String, bot_fleet::Session>,
    bot_book: Option<bot_fleet::Book>,
    inbox_selected: Option<String>,
    inbox_token: String,
    inbox_chat: String,
    inbox_owner: String,
    inbox_topic_video: String,
    inbox_topic_links: String,
    inbox_topic_commands: String,
    inbox_topic_notices: String,
    inbox_topic_stock: String,
    inbox_topic_archive: String,
    inbox_digest_times: String,
    inbox_digest_topic: String,
    inbox_origin: Option<bot_fleet::Origin>,
    inbox_config: bot::Settings,
    inbox_status: String,
    bot_setup_dirty: bool,
    summary_period: u8,
    summary_shown: Option<bot::daystats::Period>,
    summary_text: String,
    page: Page,
    profile_current: String,
    profile_next: String,
    profile_selected: String,
    backup_folder: String,
    backup_notice: String,
    backup_profiles: Vec<backup::Profile>,
    backup_pending: Option<Receiver<Result<backup::Output, String>>>,
    preferences: prefs::Preferences,
    plan_from: String,
    plan_to: String,
    plan_length: String,
    plan_chip_days: [bool; 7],
    plan_platform: feed::Platform,
    plan_notice: String,
    rename_target: Option<String>,
    rename_text: String,
    group_edit: String,
    /// Площадки, которые проверяет правило «Проверка маршрута».
    check_targets: [bool; 5],
    /// Взведённая кнопка подтверждения: действие, номер строки и время.
    confirm_armed: Option<(&'static str, usize, Instant)>,
    /// Путь к файлу для страницы «Файлы»: на ПК или имя в Download/PhoneHub.
    device_file: String,
    rules: Vec<calendar::Rule>,
    calendar_available: bool,
    plan_days: [bool; 7],
    plan_time: String,
    plan_name: String,
    plan_rules: Vec<calendar::PlanRule>,
    last_plan_check: Option<Instant>,
    path: String,
    notice: String,
    focus: usize,
    drag: Option<String>,
    live: bool,
    last_shot: Option<Instant>,
    last_scan: Option<Instant>,
    command_text: String,
    jobs: Vec<Job>,
    jobs_available: bool,
    scenario_path: String,
    queue_scenario: bool,
    scenario_editor: String,
    route_platform: Option<posting::Platform>,
    legacy_path: String,
    legacy_book: Option<legacy::LegacyBook>,
    import_report: String,
    export_path: String,
    caption: String,
    date_time: String,
    delay_minutes: u32,
    repeat_minutes: u32,
    log: std::collections::VecDeque<String>,
    log_filter: String,
    fleet_log_key: String,
    autostart_on: bool,
    autostart_check: Option<Instant>,
    autostart_notice: String,
    auto_connect: bool,
}
impl Hub {
    fn log_notice(&mut self, kind: &str, port: &str, message: &str) {
        let line = journal::add(kind, port, message)
            .unwrap_or_else(|_| format!("{kind} · {port} · {message}"));
        if self.log.len() >= 200 {
            self.log.pop_front();
        }
        self.log.push_back(line);
    }

    fn refresh(&mut self) {
        match usb::scan() {
            Ok(phones) => {
                let phones = usb::with_network(phones, &self.network);
                let focused = self.rows.get(self.focus).map(|row| row.phone.key.clone());
                let previous = self
                    .rows
                    .iter()
                    .filter(|row| row.present)
                    .map(|row| (row.phone.key.clone(), row.phone.aoa))
                    .collect::<std::collections::BTreeMap<_, _>>();
                for phone in &phones {
                    match previous.get(&phone.key) {
                        None => self.log_notice(
                            "USB найден",
                            &phone.key,
                            if phone.aoa {
                                "Интерфейс AOA"
                            } else {
                                "Начальный режим"
                            },
                        ),
                        Some(old) if *old != phone.aoa => self.log_notice(
                            "USB сменил режим",
                            &phone.key,
                            if phone.aoa {
                                "Интерфейс AOA"
                            } else {
                                "Начальный режим"
                            },
                        ),
                        _ => {}
                    }
                }
                for key in previous.keys() {
                    if !phones.iter().any(|phone| phone.key == *key) {
                        self.log_notice("USB исчез", key, "Устройство пропало из опроса USB");
                    }
                }
                let mut old = std::mem::take(&mut self.rows);
                self.rows = phones
                    .into_iter()
                    .map(|p| {
                        if let Some(i) = old.iter().position(|r| r.phone.key == p.key) {
                            let mut r = old.remove(i);
                            if r.phone.aoa != p.aoa && p.paired.is_none() {
                                r.pipe = None;
                                r.ready = false;
                                r.frame = None;
                                r.status = "Готов к подключению".into();
                            }
                            if r.ready && !r.present {
                                r.status = "На связи".into();
                            }
                            r.present = true;
                            r.phone = p;
                            r
                        } else {
                            let mut row = Row::new(p);
                            row.vision = self.vision.clone();
                            row.network = self.network.clone();
                            row
                        }
                    })
                    .collect();
                self.rows.extend(old.into_iter().filter_map(|mut row| {
                    if row.phone.aoa && row.pipe.is_some() {
                        row.present = false;
                        row.status = "USB временно недоступен. Восстанавливаю связь".into();
                        Some(row)
                    } else {
                        None
                    }
                }));
                self.focus = self
                    .rows
                    .iter()
                    .position(|row| Some(&row.phone.key) == focused.as_ref())
                    .unwrap_or_default();
                self.notice = format!("Найдено устройств • {}", self.rows.len());
            }
            Err(e) => self.notice = e.to_string(),
        }
    }
    fn send(&mut self, cmd: String) {
        let mut count = 0;
        let busy = self
            .jobs
            .iter()
            .filter(|j| j.status == Status::Running && j.feed.is_some())
            .map(|job| job.phone.as_str())
            .collect::<std::collections::HashSet<_>>();
        for r in &mut self.rows {
            if r.selected
                && r.ready
                && r.present
                && !r.identity.as_deref().is_some_and(|id| busy.contains(id))
            {
                if let Some((tx, _)) = &r.pipe {
                    if tx.try_send(cmd.clone()).is_ok() {
                        count += 1;
                        r.status = "В очереди".into()
                    } else {
                        r.status = "Очередь занята".into()
                    }
                }
            }
        }
        self.notice = format!("Команда в очереди • {count} устройств");
    }
    fn save_jobs(&mut self) -> bool {
        if let Err(e) = jobs::save(&self.jobs) {
            self.notice = format!("Очередь не сохранена • {e}");
            false
        } else {
            true
        }
    }
    fn templates(&self, at: u64) -> Result<Vec<Job>, String> {
        let path = self.path.trim_matches('"');
        let source = self.scenario_path.trim();
        let scenario = if source.is_empty() {
            None
        } else {
            let loaded = if source == "@editor" {
                serde_json::from_str::<scenario::Scenario>(&self.scenario_editor)
                    .map_err(|e| -> Box<dyn std::error::Error> { Box::new(e) })
                    .and_then(|value| {
                        value.validate()?;
                        Ok(value)
                    })
            } else {
                scenario::load_ref(source)
            };
            match loaded {
                Ok(value) if !value.needs_review() => Some(value),
                Ok(_) => return Err("Замените неперенесённые шаги review перед запуском".into()),
                Err(e) => return Err(format!("Ошибка сценария • {e}")),
            }
        };
        let requires_file = scenario.as_ref().is_none_or(|value| value.needs_file());
        if (requires_file || !path.is_empty()) && !std::path::Path::new(path).is_file() {
            return Err("Укажите существующий файл на ПК".into());
        }
        let mut templates = Vec::new();
        let extended = scenario
            .as_ref()
            .is_some_and(|script| script.needs_extended_agent());
        for row in self.rows.iter().filter(|row| {
            row.selected
                && row.ready
                && (!extended || row.capabilities.selectors_v2)
                && (!scenario
                    .as_ref()
                    .is_some_and(|script| script.needs_editor_agent())
                    || row.capabilities.editor)
        }) {
            if let Some(phone) = row
                .identity
                .as_ref()
                .filter(|_| scenario.is_none() || row.capabilities.scenarios)
            {
                templates.push(Job {
                    phone: phone.clone(),
                    model: row.model.clone(),
                    path: path.into(),
                    at,
                    status: Status::Waiting,
                    scenario: scenario.clone(),
                    caption: self.caption.clone(),
                    repeat_minutes: self.repeat_minutes,
                    rule_id: None,
                    feed: None,
                    feed_report: None,
                    publication: None,
                    result: None,
                    analytics: None,
                    snapshot: None,
                });
            }
        }
        if templates.is_empty() {
            return Err(if extended {
                "Выберите подключённый телефон с APK 0.5"
            } else if scenario.is_some() {
                "Выберите подключённый телефон с APK 0.3"
            } else {
                "Выберите подключённый телефон с APK 0.2"
            }
            .into());
        }
        Ok(templates)
    }

    fn enqueue(&mut self) -> bool {
        let templates = jobs::schedule_time(&self.date_time, self.delay_minutes)
            .and_then(|at| self.templates(at));
        match templates {
            Ok(tasks) => {
                let start = self.jobs.len();
                let count = tasks.len();
                self.jobs.extend(tasks);
                if self.save_jobs() {
                    self.notice = format!("В очередь добавлено: {count}");
                    return true;
                } else {
                    self.jobs.truncate(start);
                }
            }
            Err(error) => self.notice = error,
        }
        false
    }

    fn queue_publication(&mut self) {
        if !self.jobs_available || self.posting_pending.is_some() {
            return;
        }
        let result = (|| -> Result<Vec<Job>, String> {
            let path = std::path::Path::new(self.path.trim().trim_matches('"'))
                .canonicalize()
                .map_err(|_| "Укажите доступный видеофайл на ПК")?;
            if !path.is_file() {
                return Err("Укажите доступный видеофайл на ПК".into());
            }
            let valid = path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| {
                    ["mp4", "mov", "mkv", "webm", "m4v"]
                        .iter()
                        .any(|allowed| ext.eq_ignore_ascii_case(allowed))
                });
            if !valid {
                return Err("Поддерживаются MP4, MOV, MKV, WebM и M4V".into());
            }
            let at = jobs::schedule_time(&self.date_time, self.delay_minutes)?;
            let manual_start = self.date_time.trim().is_empty() && self.delay_minutes == 0;
            let mode = posting::Mode::Publish;

            let origin = self
                .inbox_origin
                .as_ref()
                .filter(|origin| origin.path.canonicalize().ok().as_ref() == Some(&path));
            let telegram = origin.and_then(|origin| {
                let settings = &self.inboxes.get(&origin.bot)?.settings;
                if settings.phone != origin.phone {
                    return None;
                }
                let source = origin.source.as_ref()?;
                let destination = settings.archive_topic?;
                let tag = posting::TelegramArchive {
                    source: source.clone(),
                    destination,
                    platforms: posting::PLATFORMS
                        .iter()
                        .copied()
                        .enumerate()
                        .filter_map(|(index, platform)| {
                            self.posting_targets[index].then_some(platform)
                        })
                        .collect(),
                    remove_source: settings.archive_delete,
                };
                shelf::permits(settings, &tag).then_some(tag)
            });

            let mut result = Vec::new();
            for (index, platform) in posting::PLATFORMS.iter().copied().enumerate() {
                if !self.posting_targets[index] {
                    continue;
                }
                let name = platform.detail().0;
                let needs_cover = self.cover_path.is_some() && platform.supports_cover();
                let route_name = self
                    .preferences
                    .routes
                    .get(&platform)
                    .map_or(platform.default_route(), String::as_str);
                let mut route =
                    scenario::load_ref(route_name).map_err(|e| format!("{name} • {e}"))?;
                for step in &mut route.steps {
                    if let scenario::Step::SetAudience { choice, .. } = step {
                        if self.youtube_audience.is_some() {
                            *choice = self.youtube_audience;
                        }
                    }
                }
                posting::validate_route(&route, platform, mode)
                    .map_err(|e| format!("{name} • {e}"))?;
                let caption = &self.caption;
                if needs_cover {
                    posting::validate_cover_route(&route, platform, mode, caption)
                        .map_err(|error| format!("{name} • {error}"))?;
                }
                if caption.len() > 8000 {
                    return Err(format!("{name} • Описание слишком длинное"));
                }
                let mut selected = 0;
                for row in self
                    .rows
                    .iter()
                    .filter(|row| row.selected && row.ready && row.capabilities.scenarios)
                {
                    if (route.needs_extended_agent() && !row.capabilities.selectors_v2)
                        || (route.needs_editor_agent() && !row.capabilities.editor)
                        || (needs_cover && !row.capabilities.can_cover(platform))
                    {
                        continue;
                    }
                    let Some(phone) = row.identity.clone() else {
                        continue;
                    };
                    if origin
                        .and_then(|origin| origin.phone.as_deref())
                        .is_some_and(|assigned| assigned != phone)
                    {
                        return Err("Для материала из Telegram выберите привязанный телефон".into());
                    }
                    selected += 1;
                    result.push(Job {
                        phone,
                        model: row.model.clone(),
                        path: path.display().to_string(),
                        at,
                        status: Status::Waiting,
                        scenario: Some(route.clone()),
                        caption: caption.clone(),
                        repeat_minutes: 0,
                        rule_id: None,
                        feed: None,
                        feed_report: None,
                        publication: Some(posting::Plan {
                            platform,
                            mode,
                            fingerprint: String::new(),
                            size: 0,
                            manual_start,
                            telegram: telegram.clone(),
                            telegram_request: None,
                            cover: None,
                        }),
                        result: None,
                        analytics: None,
                        snapshot: None,
                    });
                }
                if selected == 0 {
                    return Err(if needs_cover {
                        format!(
                            "{name} • Для обложки выберите телефон с APK {}",
                            if platform == posting::Platform::Shorts {
                                "0.20"
                            } else {
                                "0.19"
                            }
                        )
                    } else {
                        format!("{name} • Выберите телефон с подходящей версией APK")
                    });
                }
            }
            if result.is_empty() {
                return Err("Выберите хотя бы одну площадку".into());
            }
            if self.cover_path.is_some()
                && !result.iter().any(|job| {
                    job.publication
                        .as_ref()
                        .is_some_and(|plan| plan.platform.supports_cover())
                })
            {
                return Err(
                    "Для обложки выберите TikTok, Instagram Reels или YouTube Shorts".into(),
                );
            }
            Ok(result)
        })();
        match result {
            Ok(mut tasks) => {
                let cover_path = self.cover_path.clone();
                let expected_cover = self.inbox_origin.as_ref().and_then(|origin| {
                    if std::path::Path::new(&tasks[0].path) == origin.path {
                        origin
                            .cover
                            .as_ref()
                            .filter(|asset| cover_path.as_deref() == Some(&asset.path))
                            .cloned()
                    } else {
                        None
                    }
                });
                let (tx, rx) = mpsc::channel();
                self.posting_pending = Some(rx);
                self.notice = "Проверяю видео и очередь…".into();
                std::thread::spawn(move || {
                    let path = std::path::Path::new(&tasks[0].path);
                    let result = posting::fingerprint(path, || false)
                        .map_err(|e| e.to_string())
                        .and_then(|(hash, size)| {
                            let asset = cover_path
                                .as_deref()
                                .map(std::path::Path::new)
                                .map(cover::Asset::from_path)
                                .transpose()
                                .map_err(|error| error.to_string())?;
                            if let Some(expected) = &expected_cover {
                                if asset.as_ref().is_none_or(|asset| {
                                    asset.fingerprint != expected.fingerprint
                                        || asset.size != expected.size
                                }) {
                                    return Err("Содержимое обложки из Telegram изменилось".into());
                                }
                            }
                            for task in &mut tasks {
                                if let Some(plan) = &mut task.publication {
                                    if plan
                                        .telegram
                                        .as_ref()
                                        .is_some_and(|tag| tag.source.fingerprint != hash)
                                    {
                                        return Err(
                                            "Содержимое видео из Telegram изменилось".into()
                                        );
                                    }
                                    plan.fingerprint = hash.clone();
                                    plan.size = size;
                                    if plan.platform.supports_cover() {
                                        plan.cover = asset.clone();
                                    }
                                }
                            }
                            Ok(tasks)
                        });
                    let _ = tx.send(result);
                });
            }
            Err(error) => self.notice = error,
        }
    }

    fn first_publication_ready(&self) -> bool {
        self.jobs_available
            && !self.preferences.queue_paused
            && self
                .rows
                .get(self.focus)
                .filter(|row| row.ready)
                .and_then(|row| row.identity.as_deref())
                .is_some_and(|phone| {
                    !self
                        .jobs
                        .iter()
                        .any(|job| job.phone == phone && job.status == Status::Running)
                        && self
                            .jobs
                            .iter()
                            .any(|job| job.phone == phone && posting::awaits_start(job))
                        && !self.preferences.paused_phones.contains(phone)
                })
    }

    fn publish_first(&mut self) {
        if !self.first_publication_ready() {
            return;
        }
        let Some(phone) = self
            .rows
            .get(self.focus)
            .and_then(|row| row.identity.as_deref())
        else {
            return;
        };
        let mut next = self.jobs.clone();
        let count = posting::release_first(&mut next, phone, jobs::now());
        match jobs::save(&next) {
            Ok(()) => {
                self.jobs = next;
                self.notice = format!("Запуск публикации · площадок {count}");
            }
            Err(error) => self.notice = format!("Не удалось сохранить очередь • {error}"),
        }
    }

    fn harvest_links(&mut self) {
        if !self.library_available {
            return;
        }
        let mut batch = Vec::new();
        for row in &mut self.rows {
            if let Some(items) = row.phone_links.take() {
                batch.push((row.phone.key.clone(), row.model.clone(), items));
            }
        }
        if batch.is_empty() {
            return;
        }
        let mut items = self.library.clone();
        let mut changed = false;
        for (_, source, links) in &batch {
            for link in links {
                changed |= library::insert(
                    &mut items,
                    &link.address,
                    &link.note,
                    &format!("Телефон {source}"),
                    jobs::now(),
                )
                .unwrap_or_default();
            }
        }
        if changed {
            if let Err(e) = library::save(&items) {
                self.notice = format!("Подборка не сохранена • {e}");
                return;
            }
            self.library = items;
        }
        for (port, _, links) in batch {
            let ids = links
                .iter()
                .filter(|link| {
                    link.id.len() == 36
                        && link
                            .id
                            .bytes()
                            .all(|byte| byte.is_ascii_hexdigit() || byte == b'-')
                })
                .map(|link| link.id.as_str())
                .collect::<Vec<_>>();
            if !ids.is_empty() {
                if let Some((tx, _)) = self
                    .rows
                    .iter()
                    .find(|row| row.phone.key == port)
                    .and_then(|row| row.pipe.as_ref())
                {
                    if let Ok(value) = serde_json::to_string(&ids) {
                        let _ = tx.try_send(format!("ack_links {value}"));
                    }
                }
            }
        }
    }

    fn harvest_telegram_links(&mut self, received: &[inbox::Item]) {
        if !self.library_available {
            return;
        }
        let mut items = self.library.clone();
        let mut changed = false;
        for item in received {
            if let Some(link) = &item.link {
                changed |= library::insert(&mut items, link, &item.caption, "Telegram", item.date)
                    .unwrap_or_default();
            }
        }
        if changed {
            match library::save(&items) {
                Ok(()) => self.library = items,
                Err(e) => self.notice = format!("Подборка Telegram не сохранена • {e}"),
            }
        }
    }

/// Взять маршруты с диска: их мог сохранить рабочий поток, когда модель
    /// исправила маршрут. Иначе запись настроек из окна вернёт прежний маршрут.
    pub(crate) fn refresh_routes(&mut self) {
        if let Ok(fresh) = prefs::read::<prefs::Preferences>("preferences.json") {
            self.preferences.routes = fresh.routes;
        }
    }

    /// Записать настройки, не затирая маршруты, сохранённые рабочим потоком.
    pub(crate) fn save_preferences(&mut self) -> std::io::Result<()> {
        self.refresh_routes();
        prefs::write("preferences.json", &self.preferences)
    }

    fn set_queue_pause(&mut self, paused: bool) {
        let previous = self.preferences.queue_paused;
        self.preferences.queue_paused = paused;
        if let Err(error) = self.save_preferences() {
            self.preferences.queue_paused = previous || paused;
            self.notice = format!("Не удалось сохранить состояние очереди • {error}");
        }
    }

    fn refresh_profiles(&mut self) {
        let base = prefs::app_root();
        self.backup_profiles = match base
            .as_ref()
            .map_err(|error| error.to_string())
            .and_then(|path| backup::profiles(path).map_err(|error| error.to_string()))
        {
            Ok(profiles) => profiles,
            Err(error) => {
                self.backup_notice = format!("Профили недоступны • {error}");
                Vec::new()
            }
        };
        self.profile_next = base
            .and_then(|path| prefs::next_profile(&path))
            .unwrap_or_default();
    }

    fn run_backup(&mut self, restore: bool) {
        let folder = std::path::PathBuf::from(self.backup_folder.trim().trim_matches('"'));
        self.run_backup_in(folder, restore);
    }

    /// Создать копию или подготовить профиль из копии в указанной папке.
    fn run_backup_in(&mut self, folder: std::path::PathBuf, restore: bool) {
        if self.backup_pending.is_some() {
            return;
        }
        if !folder.is_absolute() || !folder.is_dir() {
            self.backup_notice = "Укажите полный путь к существующей папке".into();
            return;
        }
        if !restore && !(self.jobs_available && self.library_available && self.calendar_available) {
            self.backup_notice =
                "Сначала исправьте ошибку чтения очереди, расписания или ссылок".into();
            return;
        }
        let data = (!restore).then(|| backup::Data::from_hub(self));
        let root = if restore {
            prefs::app_root()
        } else {
            prefs::data_path(".")
        };
        let root = match root {
            Ok(root) => root,
            Err(error) => {
                self.backup_notice = error.to_string();
                return;
            }
        };
        let (sender, receiver) = mpsc::channel();
        self.backup_pending = Some(receiver);
        self.backup_notice = "Проверяю и копирую файлы…".into();
        std::thread::spawn(move || {
            let result = if let Some(data) = data {
                backup::create(&folder, &root, data).map(backup::Output::Created)
            } else {
                backup::restore(&folder, &root)
                    .map(|(profile, report)| backup::Output::Restored(profile, report))
            };
            let _ = sender.send(result.map_err(|error| error.to_string()));
        });
    }

    fn poll_backup(&mut self) {
        let Some(receiver) = &self.backup_pending else {
            return;
        };
        let result = match receiver.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Disconnected) => Err("Операция прервалась".into()),
            Err(mpsc::TryRecvError::Empty) => return,
        };
        self.backup_pending = None;
        self.backup_notice = match result {
            Ok(backup::Output::Created(info)) => {
                format!(
                    "Копия сохранена • {} · вложенных файлов {}, отсутствовало {}",
                    plain_path(&info.folder),
                    info.files,
                    info.missing
                )
            }
            Ok(backup::Output::Restored(profile, info)) => {
                self.refresh_profiles();
                self.profile_selected = profile.id;
                format!("Профиль подготовлен • вложенных файлов {}, отсутствовало {}. Выберите его для следующего запуска.", info.files, info.missing)
            }
            Err(error) => format!("Операция не завершена • {error}"),
        };
        self.notify_backup();
    }

    /// Сообщить ботам об итоге резервного копирования.
    fn notify_backup(&mut self) {
        let text = format!("Резервная копия\n{}", self.backup_notice);
        self.notify_bots(&text);
    }

    /// Сообщить всем ботам с включёнными уведомлениями.
    fn notify_bots(&mut self, text: &str) {
        for session in self.inboxes.values_mut() {
            if session.settings.notifications {
                let thread = session.settings.notices_topic;
                session.send(bot::Outbound::Reply(bot::Reply {
                    text: text.to_owned(),
                    thread,
                    buttons: Vec::new(),
                }));
            }
        }
    }

    /// Ответы телефонов на команды бота: отправляем, когда пришли.
    fn deliver_probes(&mut self) {
        let mut ready: Vec<(String, String, Option<String>, bot_more::ProbeAnswer)> = Vec::new();
        for row in &mut self.rows {
            let Some(mut probe) = row.probe.take() else {
                continue;
            };
            let phone = row.identity.clone().unwrap_or_default();
            if let Some(answer) = probe.answer.take() {
                ready.push((phone.clone(), probe.label, probe.kind, answer));
            } else if probe.started.elapsed() > Duration::from_secs(25) {
                ready.push((
                    phone.clone(),
                    probe.label,
                    None,
                    bot_more::ProbeAnswer::Text("Телефон не ответил".into()),
                ));
            } else {
                row.probe = Some(probe);
                continue;
            }
            // Телефон выполняет команды бота по одной: следующая отправляется
            // только после ответа на предыдущую, иначе ответы перепутаются.
            while let Some((label, kind, command)) = row.probe_queue.pop_front() {
                let sent = row
                    .pipe
                    .as_ref()
                    .is_some_and(|(tx, _)| tx.try_send(command).is_ok());
                if sent {
                    row.probe = Some(bot_more::Probe {
                        label,
                        kind,
                        started: Instant::now(),
                        answer: None,
                    });
                    break;
                }
                ready.push((
                    phone.clone(),
                    label,
                    None,
                    bot_more::ProbeAnswer::Text("Очередь устройства занята".into()),
                ));
            }
        }
        for (phone, label, kind, answer) in ready {
            for session in self.inboxes.values_mut() {
                if session.settings.phone.as_deref() != Some(phone.as_str())
                    || session.writer().is_none()
                {
                    continue;
                }
                let thread = session.settings.commands_topic;
                let outbound = match &answer {
                    bot_more::ProbeAnswer::Shot(bytes) => bot::Outbound::Photo(
                        bot::Reply {
                            text: format!("{label} · {}", jobs::display_time(jobs::now())),
                            thread,
                            buttons: Vec::new(),
                        },
                        bytes.clone(),
                    ),
                    bot_more::ProbeAnswer::Text(text) => bot::Outbound::Reply(bot::Reply {
                        text: bot_more::probe_text(&label, kind.as_deref(), text),
                        thread,
                        buttons: Vec::new(),
                    }),
                };
                session.send(outbound);
            }
        }
    }

    /// «/set уведомления|публикации|команды …»: настройки самого бота.
    fn apply_bot_toggle(
        &mut self,
        id: &str,
        session: &mut bot_fleet::Session,
        name: &str,
        value: bool,
    ) -> String {
        let mut settings = session.settings.clone();
        let (title, restart) = match name {
            "уведомления" | "notifications" => {
                settings.notifications = value;
                ("Уведомления", false)
            }
            "публикации" | "posting" => {
                settings.posting = value;
                ("Публикации из бота", true)
            }
            "команды" | "commands" => {
                settings.commands = value;
                ("Команды владельца", true)
            }
            _ => return "Настройка не найдена".into(),
        };
        if let Err(error) = settings.validate() {
            return format!("Настройка не изменена • {error}");
        }
        let Some(mut book) = self.bot_book.clone() else {
            return "Привязки Telegram недоступны — настройка не сохранена".into();
        };
        let Some(binding) = book.0.get_mut(id) else {
            return "Привязка не найдена — настройка не сохранена".into();
        };
        binding.settings = settings.clone();
        let token = if restart {
            binding.token(id).ok()
        } else {
            None
        };
        if let Err(error) = book.save() {
            return format!("Настройка не сохранена • {error}");
        }
        self.bot_book = Some(book);
        session.settings = settings.clone();
        if self.inbox_selected.as_deref() == Some(id) {
            self.set_bot_data(settings);
        }
        // Приём перезапускается после ответа, чтобы новая настройка вступила в силу.
        session.restart = token;
        format!(
            "{title}: {}{}",
            if value { "включено" } else { "выключено" },
            if restart {
                " · приём бота перезапускается"
            } else {
                ""
            }
        )
    }

    fn set_next_profile(&mut self) {
        let id = self.profile_selected.clone();
        let result = prefs::app_root().and_then(|root| prefs::choose_profile(&root, &id));
        self.backup_notice = match result {
            Ok(()) => {
                self.profile_next = id;
                "Профиль выбран. Он откроется при следующем запуске PhoneHub.".into()
            }
            Err(error) => format!("Профиль не выбран • {error}"),
        };
    }

    fn save_watch_rule(&mut self, phone: &str, rule: watch::Rule) -> Result<(), String> {
        if rule.enabled {
            let path = std::path::Path::new(&rule.folder);
            if !path.is_absolute() || !path.is_dir() {
                return Err("Укажите полный путь к существующей папке".into());
            }
            if rule.targets.is_empty() {
                return Err("Выберите площадки для видео с обычной подписью".into());
            }
            let managed = prefs::data_path("watch-media").map_err(|error| error.to_string())?;
            if let (Ok(input), Ok(managed)) = (path.canonicalize(), managed.canonicalize()) {
                if input == managed || input.starts_with(&managed) {
                    return Err("Выберите входную папку вне хранилища PhoneHub".into());
                }
            }
        }
        let previous = self.preferences.watch.insert(phone.to_owned(), rule);
        if let Err(error) = self.save_preferences() {
            if let Some(previous) = previous {
                self.preferences.watch.insert(phone.to_owned(), previous);
            } else {
                self.preferences.watch.remove(phone);
            }
            return Err(error.to_string());
        }
        self.watch_scanner.forget(phone);
        self.watch_status.remove(phone);
        self.last_watch_check = None;
        Ok(())
    }

    fn poll_watch(&mut self) {
        if let Some(receiver) = &self.watch_pending {
            match receiver.try_recv() {
                Ok((mut scanner, scan, rules, routes)) => {
                    self.watch_pending = None;
                    if routes != self.preferences.routes {
                        self.last_watch_check = None;
                        return;
                    }
                    for (phone, rule) in &rules {
                        if self.preferences.watch.get(phone) != Some(rule) {
                            scanner.forget(phone);
                        }
                    }
                    let mut accepted = Vec::new();
                    let mut receipts = Vec::new();
                    for batch in scan.batches {
                        let phone = &batch.candidate.phone;
                        if self.preferences.watch.get(phone) != rules.get(phone) {
                            continue;
                        }
                        let mut added = 0;
                        let mut duplicate = 0;
                        for task in batch.jobs {
                            if watch::already_imported(&self.jobs, &task)
                                || watch::already_imported(&accepted, &task)
                            {
                                duplicate += 1;
                            } else {
                                accepted.push(task);
                                added += 1;
                            }
                        }
                        receipts.push((batch.candidate, added, duplicate));
                    }
                    let start = self.jobs.len();
                    self.jobs.extend(accepted);
                    if start == self.jobs.len() || self.save_jobs() {
                        for (candidate, added, duplicate) in receipts {
                            scanner.acknowledge(&candidate);
                            let name = candidate
                                .source
                                .file_name()
                                .unwrap_or_default()
                                .to_string_lossy();
                            let message =
                                format!("{name} • заданий: {added}, совпадений: {duplicate}");
                            self.watch_status
                                .insert(candidate.phone.clone(), message.clone());
                            if added > 0 {
                                self.log_notice("Видео из папки", &candidate.phone, &message);
                            }
                        }
                    } else {
                        self.jobs.truncate(start);
                    }
                    for (phone, message) in scan.messages {
                        if self.preferences.watch.get(&phone) == rules.get(&phone) {
                            self.watch_status.insert(phone, message);
                        }
                    }
                    self.watch_scanner = scanner;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.watch_pending = None;
                    self.notice = "Проверка папок прервалась".into();
                }
                Err(mpsc::TryRecvError::Empty) => return,
            }
        }
        if !self.jobs_available
            || !self.preferences.watch.values().any(|rule| rule.enabled)
            || self
                .last_watch_check
                .is_some_and(|time| time.elapsed() < Duration::from_secs(5))
        {
            return;
        }
        self.last_watch_check = Some(Instant::now());
        let media = match prefs::data_path("watch-media") {
            Ok(path) => path,
            Err(error) => {
                self.notice = format!("Хранилище папок недоступно • {error}");
                return;
            }
        };
        let mut scanner = std::mem::take(&mut self.watch_scanner);
        let rules = self.preferences.watch.clone();
        let routes = self.preferences.routes.clone();
        let (sender, receiver) = mpsc::channel();
        self.watch_pending = Some(receiver);
        std::thread::spawn(move || {
            let scan = scanner.scan(&rules, &routes, &media, Instant::now(), jobs::now());
            let _ = sender.send((scanner, scan, rules, routes));
        });
    }

    fn poll_posting(&mut self) {
        let Some(rx) = &self.posting_pending else {
            return;
        };
        match rx.try_recv() {
            Ok(Ok(tasks)) => {
                self.posting_pending = None;
                let submitted = tasks.first().map(|job| job.path.clone());
                let start = self.jobs.len();
                for task in tasks {
                    if !posting::duplicate(&self.jobs, &task, jobs::now())
                        && !shelf::duplicate(&self.jobs, &task)
                    {
                        self.jobs.push(task);
                    }
                }
                let count = self.jobs.len() - start;
                if count == 0 || self.save_jobs() {
                    self.notice = if count == 0 {
                        "Видео уже в очереди или ранее обработано".into()
                    } else {
                        format!("Видео в очереди · площадок {count}")
                    };
                    if count > 0
                        && submitted.is_some_and(|path| {
                            std::path::Path::new(self.path.trim().trim_matches('"'))
                                .canonicalize()
                                .is_ok_and(|current| current == std::path::Path::new(&path))
                        })
                    {
                        self.path.clear();
                        self.cover_path = None;
                        self.date_time.clear();
                        self.delay_minutes = 0;
                        self.inbox_origin = None;
                    }
                } else {
                    self.jobs.truncate(start);
                }
            }
            Ok(Err(e)) => {
                self.posting_pending = None;
                self.notice = format!("Проверка видео • {e}");
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                self.posting_pending = None;
                self.notice = "Проверка файла прервалась".into();
            }
            Err(mpsc::TryRecvError::Empty) => {}
        }
    }

    fn feed_templates(&self, at: u64) -> Result<Vec<Job>, String> {
        if !(1..=240).contains(&self.feed_minutes) {
            return Err("Укажите длительность от 1 до 240 минут".into());
        }
        let targets = self
            .rows
            .iter()
            .filter(|row| row.selected && row.ready && row.capabilities.feed);
        let templates = targets
            .filter_map(|row| {
                let phone = row.identity.as_ref()?;
                Some(Job {
                    phone: phone.clone(),
                    model: row.model.clone(),
                    path: String::new(),
                    at,
                    status: Status::Waiting,
                    scenario: None,
                    caption: String::new(),
                    repeat_minutes: 0,
                    rule_id: None,
                    feed: Some(feed::Config {
                        platform: self.feed_platform,
                        minutes: self.feed_minutes,
                        preferences: self
                            .preferences
                            .interests
                            .get(phone)
                            .cloned()
                            .unwrap_or_default(),
                        lock_after: true,
                        open_app: self.feed_open_app,
                        recover: self.feed_recover,
                        vision: self.feed_vision,
                        background: self.feed_background,
                    }),
                    feed_report: None,
                    publication: None,
                    result: None,
                    analytics: None,
                    snapshot: None,
                })
            })
            .collect::<Vec<_>>();
        if templates.is_empty() {
            Err("Отметьте подключённые телефоны с APK 0.6".into())
        } else {
            Ok(templates)
        }
    }

    fn enqueue_feed(&mut self) {
        if !self.jobs_available {
            return;
        }
        match self.feed_templates(jobs::now()) {
            Ok(tasks) => {
                let start = self.jobs.len();
                let count = tasks.len();
                self.jobs.extend(tasks);
                if self.save_jobs() {
                    self.notice = format!("Сессий в очереди: {count}");
                } else {
                    self.jobs.truncate(start);
                }
            }
            Err(error) => self.notice = error,
        }
    }

    fn analytics_templates(&self, at: u64) -> Result<Vec<Job>, String> {
        let period = self.stats_period.trim();
        if !period.is_empty() && analytics::StatsPeriod::parse(period).is_none() {
            return Err("Период снятия: вчера, неделя, месяц, год или дата ДД.ММ.ГГГГ".into());
        }
        let mut jobs = Vec::new();
        for row in self
            .rows
            .iter()
            .filter(|row| row.selected && row.ready && row.capabilities.selectors_v2)
        {
            let Some(phone) = row.identity.as_ref() else {
                continue;
            };
            for (index, platform) in posting::PLATFORMS.iter().copied().enumerate() {
                if !self.stats_targets[index] {
                    continue;
                }
                let expected_account = self
                    .stats_accounts
                    .get(&platform)
                    .map(|name| name.trim().to_owned())
                    .unwrap_or_default();
                if expected_account.encode_utf16().count() > 250 {
                    return Err("Слишком длинное имя аккаунта".into());
                }

                let titles = if self.stats_by_post {
                    if expected_account.is_empty() {
                        return Err(format!(
                            "{} • укажите точное имя аккаунта",
                            platform.detail().0
                        ));
                    }
                    let mut unique = std::collections::BTreeSet::new();
                    let titles = self
                        .stats_posts
                        .get(&platform)
                        .into_iter()
                        .flat_map(|text| text.lines())
                        .map(str::trim)
                        .filter(|text| !text.is_empty() && unique.insert(text.to_lowercase()))
                        .map(|text| Some(text.to_owned()))
                        .collect::<Vec<_>>();
                    if titles.is_empty()
                        || titles
                            .iter()
                            .flatten()
                            .any(|text| text.encode_utf16().count() > 250)
                    {
                        return Err(format!(
                            "{} • укажите заголовки или видимые ID публикаций, по одному в строке",
                            platform.detail().0
                        ));
                    }
                    titles
                } else {
                    vec![None]
                };
                for expected_post in titles {
                    jobs.push(Job {
                        phone: phone.clone(),
                        model: row.model.clone(),
                        path: String::new(),
                        at,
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
                            open_dashboard: self.stats_open,
                            expected_account: expected_account.clone(),
                            expected_post,
                            period: (!period.is_empty()).then(|| period.to_owned()),
                        }),
                        snapshot: None,
                    });
                }
            }
        }
        if jobs.is_empty() {
            Err("Отметьте площадку и подключённый телефон с APK 0.5 или новее".into())
        } else {
            Ok(jobs)
        }
    }

    fn enqueue_analytics(&mut self) {
        if !self.jobs_available {
            return;
        }
        match self.analytics_templates(jobs::now()) {
            Ok(tasks) => {
                let start = self.jobs.len();
                let count = tasks.len();
                self.jobs.extend(tasks);
                if self.save_jobs() {
                    self.notice = format!("В очередь поставлено замеров: {count}");
                } else {
                    self.jobs.truncate(start);
                }
            }
            Err(error) => self.notice = error,
        }
    }

    fn route_check_templates(&self) -> Result<Vec<Job>, String> {
        let mut tasks = Vec::new();
        for (index, platform) in posting::PLATFORMS.iter().copied().enumerate() {
            if !self.check_targets[index] {
                continue;
            }
            let name = platform.detail().0;
            let route = posting::load_check_route(&self.preferences.routes, platform)
                .map_err(|error| format!("{name} • {error}"))?;
            let before = tasks.len();
            for row in self.rows.iter().filter(|row| row.selected && row.ready) {
                let Some(phone) = row.identity.clone() else {
                    continue;
                };
                if !row.capabilities.route_check
                    || !row.capabilities.scenarios
                    || (route.needs_editor_agent() && !row.capabilities.editor)
                    || (route.needs_extended_agent() && !row.capabilities.selectors_v2)
                {
                    continue;
                }
                tasks.push(Job {
                    phone,
                    model: row.model.clone(),
                    path: String::new(),
                    at: 0,
                    status: Status::Waiting,
                    scenario: Some(route.clone()),
                    caption: "Проверка маршрута PhoneHub".into(),
                    repeat_minutes: 0,
                    rule_id: None,
                    feed: None,
                    feed_report: None,
                    publication: Some(posting::check_plan(platform)),
                    result: None,
                    analytics: None,
                    snapshot: None,
                });
            }
            if before == tasks.len() {
                return Err(format!("{name} • Выберите подключённый телефон с APK 0.18"));
            }
        }
        if tasks.is_empty() {
            return Err("Выберите хотя бы одну площадку для проверки".into());
        }
        Ok(tasks)
    }

    /// План сессий считается отдельно для каждого телефона: свои окна,
    /// своё чередование и свои задания.
    fn queue_session_plan(&mut self, now: u64) -> usize {
        if self.plan_rules.is_empty() {
            return 0;
        }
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
        let store = crate::personality::Store::profile().ok();
        let mut biases: calendar::Biases = calendar::Biases::new();
        if let Some(store) = &store {
            for phone in by_phone.keys() {
                if let Ok(profile) = store.load_or_create(phone) {
                    biases.insert(phone.clone(), profile.session_bias);
                }
            }
        }
        let mut total = 0;
        for (_, rules) in by_phone {
            total += calendar::queue_due_plan_with(
                &rules,
                &mut self.jobs,
                now,
                &self.preferences.routes,
                &biases,
            );
        }
        total
    }

    /// Правило плана сессий ленты из готовых полей: форма «Расписания»
    /// собирает окно, минуты, дни и ленту, а механизм остаётся прежним.
    fn create_session_plan(
        &mut self,
        name: &str,
        window: &str,
        minutes: &str,
        days: &str,
        platform: feed::Platform,
        skip: &[String],
    ) -> Result<(), String> {
        let name = name.trim().to_owned();
        if name.is_empty() {
            return Err("Укажите название плана".into());
        }
        let window = window.trim().to_owned();
        calendar::parse_window(&window)?;
        let (low, high) = calendar::parse_minutes(&serde_json::Value::String(
            minutes.trim().to_owned(),
        ))?;
        let days = calendar::parse_days(days)?;
        let targets = self
            .rows
            .iter()
            .filter(|row| row.selected && row.ready && row.capabilities.feed)
            .filter_map(|row| row.identity.clone().map(|phone| (phone, row.model.clone())))
            .filter(|(phone, _)| !skip.iter().any(|item| item == phone))
            .collect::<Vec<_>>();
        if targets.is_empty() {
            return Err("Отметьте подключённый телефон с поддержкой ленты".into());
        }
        let base = self
            .plan_rules
            .iter()
            .map(|rule| rule.id)
            .max()
            .unwrap_or(jobs::now())
            + 1;
        let created = jobs::now();
        for (offset, (phone, model)) in targets.into_iter().enumerate() {
            self.plan_rules.push(calendar::PlanRule {
                id: base + offset as u64,
                name: name.clone(),
                days,
                window: window.clone(),
                minutes_min: low,
                minutes_max: high,
                enabled: true,
                created,
                template: Some(Job {
                    phone: phone.clone(),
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
                        preferences: self
                            .preferences
                            .interests
                            .get(&phone)
                            .cloned()
                            .unwrap_or_default(),
                        lock_after: true,
                        open_app: self.feed_open_app,
                        recover: self.feed_recover,
                        vision: self.feed_vision,
                        background: self.feed_background,
                    }),
                    feed_report: None,
                    publication: None,
                    result: None,
                    analytics: None,
                    snapshot: None,
                }),
            });
        }
        Ok(())
    }

    /// Повторить задание, завершившееся ошибкой. «Проверьте телефон» не
    /// повторяется: действие могло выполниться, а ответа не было.
    fn retry_job(&mut self, index: usize) -> Result<String, String> {
        let Some(job) = self.jobs.get(index) else {
            return Err("Задания с таким номером нет".into());
        };
        if job.status == Status::Uncertain {
            return Err(
                "Это задание требует проверки на телефоне — повторять его нельзя".into(),
            );
        }
        if job.status != Status::Failed {
            return Err("Повторить можно только задание, которое завершилось ошибкой".into());
        }
        let mut next = job.clone();
        next.at = jobs::now();
        next.status = Status::Waiting;
        next.result = None;
        next.feed_report = None;
        next.snapshot = None;
        let previous = std::mem::replace(&mut self.jobs[index], next);
        if self.save_jobs() {
            Ok(format!("Задание #{} поставлено в очередь ещё раз", index + 1))
        } else {
            self.jobs[index] = previous;
            Err("Не удалось сохранить очередь PhoneHub".into())
        }
    }

    fn add_calendar_rules(&mut self) {
        if !self.calendar_available {
            return;
        }
        let result = (|| -> Result<(), String> {
            let time = calendar::parse_time(&self.plan_time)?;
            if self.plan_name.trim().is_empty() {
                return Err("Укажите название правила".into());
            }
            if !self.plan_days.iter().any(|day| *day) {
                return Err("Выберите дни недели".into());
            }
            let templates = match self.calendar_kind {
                CalendarKind::Feed => self.feed_templates(0)?,
                CalendarKind::Analytics => self.analytics_templates(0)?,
                CalendarKind::Queue => self.templates(0)?,
                CalendarKind::RouteCheck => self.route_check_templates()?,
            };
            let previous_count = self.rules.len();
            let base = self
                .rules
                .iter()
                .map(|rule| rule.id)
                .max()
                .unwrap_or_default();
            base.checked_add(templates.len() as u64)
                .ok_or("Слишком много правил")?;
            for (index, template) in templates.into_iter().enumerate() {
                let id = base + index as u64 + 1;
                self.rules.push(calendar::Rule {
                    id,
                    name: self.plan_name.trim().into(),
                    days: self.plan_days,
                    time: time.format("%H:%M").to_string(),
                    enabled: true,
                    created: jobs::now(),
                    template,
                });
            }
            if let Err(e) = calendar::save(&self.rules) {
                self.rules.truncate(previous_count);
                return Err(format!("План не сохранён • {e}"));
            }
            self.notice = "Расписание сохранено".into();
            Ok(())
        })();
        if let Err(error) = result {
            self.notice = error;
        }
    }
    fn load_bots(&mut self) {
        let book = match bot_fleet::Book::load() {
            Ok(book) => book,
            Err(error) => {
                self.inbox_status = format!("Не удалось открыть привязки Telegram • {error}");
                return;
            }
        };
        for (id, binding) in &book.0 {
            let mut session = bot_fleet::Session {
                settings: binding.settings.clone(),
                status: "Приём остановлен".into(),
                ..Default::default()
            };
            if binding.enabled {
                if let Err(error) = binding
                    .token(id)
                    .and_then(|token| session.start(token, &self.jobs))
                {
                    session.status = error;
                }
            }
            self.inboxes.insert(id.clone(), session);
        }
        let first = book.0.keys().next().cloned();
        self.bot_book = Some(book);
        self.select_bot(first);
        if self.inbox_selected.is_none() {
            if let Ok(legacy) = prefs::read("telegram-settings.json") {
                self.set_bot_data(legacy);
            }
        }
    }

    fn select_bot(&mut self, id: Option<String>) {
        let settings = id
            .as_ref()
            .and_then(|id| self.inboxes.get(id))
            .map(|session| session.settings.clone())
            .unwrap_or_default();
        self.inbox_selected = id;
        self.inbox_token.clear();
        self.inbox_status.clear();
        self.bot_setup_dirty = false;
        self.set_bot_data(settings);
    }

    fn start_bot(&mut self, settings: bot::Settings) -> Result<(), String> {
        let book = self
            .bot_book
            .as_ref()
            .ok_or("Привязки Telegram недоступны")?;
        let token = if !self.inbox_token.trim().is_empty() {
            self.inbox_token.trim().to_owned()
        } else if let Some(id) = self.inbox_selected.as_deref() {
            book.0.get(id).ok_or("Привязка не найдена")?.token(id)?
        } else if book.0.is_empty() {
            std::env::var("PHONEHUB_TELEGRAM_TOKEN").unwrap_or_default()
        } else {
            return Err("Введите токен нового бота".into());
        };
        let id = inbox::bot_id(&token)
            .ok_or("Укажите токен Bot API")?
            .to_owned();
        if self
            .inbox_selected
            .as_deref()
            .is_some_and(|selected| selected != id)
            || (self.inbox_selected.is_none() && book.0.contains_key(&id))
        {
            return Err("Этот токен относится к другой записи. Выберите бота в списке".into());
        }
        if self
            .inboxes
            .get(&id)
            .is_some_and(|session| session.connection.is_some())
        {
            return Err("Приём этого бота уже работает".into());
        }
        book.allow(&id, &settings)?;
        let mut next = book.clone();
        let entry = bot_fleet::Binding::new(settings.clone(), &token)
            .map_err(|error| format!("Windows не сохранил токен • {error}"))?;
        next.0.insert(id.clone(), entry);
        next.save()
            .map_err(|error| format!("Привязка Telegram не сохранена • {error}"))?;
        self.bot_book = Some(next);
        let session = self.inboxes.entry(id.clone()).or_default();
        if session.settings.chat != settings.chat {
            session.items.clear();
        }
        session.settings = settings;
        let result = session.start(token, &self.jobs);
        if let Err(error) = &result {
            session.status = error.clone();
        }
        self.select_bot(Some(id));
        result
    }

    fn stop_bot(&mut self, id: &str) -> Result<(), String> {
        let mut next = self
            .bot_book
            .clone()
            .ok_or("Привязки Telegram недоступны")?;
        next.0.get_mut(id).ok_or("Привязка не найдена")?.enabled = false;
        next.save()
            .map_err(|error| format!("Параметры запуска не сохранены • {error}"))?;
        self.bot_book = Some(next);
        if let Some(session) = self.inboxes.get_mut(id) {
            session.stop();
        }
        Ok(())
    }

    fn remove_bot(&mut self, id: &str) -> Result<(), String> {
        if self
            .inboxes
            .get(id)
            .is_some_and(|session| session.connection.is_some())
        {
            return Err("Сначала остановите приём этого бота".into());
        }
        let mut next = self
            .bot_book
            .clone()
            .ok_or("Привязки Telegram недоступны")?;
        next.0.remove(id);
        next.save()
            .map_err(|error| format!("Не удалось снять привязку • {error}"))?;
        let selected = next.0.keys().next().cloned();
        self.bot_book = Some(next);
        self.inboxes.remove(id);
        self.select_bot(selected);
        Ok(())
    }

    fn tick_inboxes(&mut self) {
        let mut inboxes = std::mem::take(&mut self.inboxes);
        for (id, session) in &mut inboxes {
            self.tick_inbox(id, session);
        }
        self.inboxes = inboxes;
    }

    fn tick_inbox(&mut self, id: &str, session: &mut bot_fleet::Session) {
        let mut commands = Vec::new();
        let mut posts = Vec::new();
        for _ in 0..64 {
            let Some(connection) = &session.connection else {
                break;
            };
            match connection.events.try_recv() {
                Ok(inbox::Event::Ready(items)) => {
                    if session.writer().is_some() {
                        session.status = "Приём включён".into();
                    }
                    self.harvest_telegram_links(&items);
                    session.items = items;
                }
                Ok(inbox::Event::Added(items)) => {
                    self.harvest_telegram_links(&items);
                    session.items = items;
                }
                Ok(inbox::Event::Command { command, thread }) => commands.push((command, thread)),
                Ok(inbox::Event::Post(draft)) => posts.push(draft),
                Ok(inbox::Event::Archive(item, outcome)) => {
                    session.archive_pending.remove(&item);
                    session.archived.insert(item, outcome);
                }
                Ok(inbox::Event::Delivery(message) | inbox::Event::Error(message)) => {
                    session.status = message;
                }
                Ok(inbox::Event::Digest(message)) => {
                    session.digest_pending = false;
                    session.digest_status = message;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    if connection.quit.load(Ordering::Acquire) {
                        session.status = "Приём остановлен".into();
                    }
                    session.connection = None;
                    session.digest_pending = false;
                    if let Some(token) = session.restart.take() {
                        // Итог дня за уже отправленный слот повторно не уходит.
                        let slot = session.daystats_slot;
                        if let Err(error) = session.start(token, &self.jobs) {
                            session.status = error;
                        }
                        session.daystats_slot = slot;
                    }
                    break;
                }
                Err(mpsc::TryRecvError::Empty) => break,
            }
        }
        for (command, thread) in commands {
            if session.writer().is_none() {
                break;
            }
            let text = match command {
                bot::Command::Links | bot::Command::LinkHistory(_) => {
                    let mode = match command {
                        bot::Command::LinkHistory(limit) => digest::Mode::History(limit),
                        _ => digest::Mode::CommandNew,
                    };
                    let library = self.library_available.then_some(self.library.as_slice());
                    if session.queue_digest(mode, thread, library) {
                        continue;
                    }
                    "Подборка недоступна или уже готовится".to_owned()
                }
                bot::Command::Saved(limit) => {
                    if !self.library_available {
                        "Подборка ссылок недоступна".to_owned()
                    } else if session.digest_pending || session.writer().is_none() {
                        "Подборка недоступна или уже готовится".to_owned()
                    } else {
                        let request = crate::digest::Request {
                            mode: crate::digest::Mode::History(limit),
                            thread,
                            links: self.library.clone(),
                        };
                        session.digest_pending = session.send(bot::Outbound::Digest(request));
                        continue;
                    }
                }
                bot::Command::StatsSchedule(argument) => {
                    self.apply_stats_schedule(id, session, argument)
                }
                bot::Command::Here(role) => {
                    self.apply_topic_command(id, session, thread, role, true)
                }
                bot::Command::Everywhere(role) => {
                    self.apply_topic_command(id, session, thread, role, false)
                }
                bot::Command::Unknown(verb) => {
                    if matches!(verb.as_str(), "post" | "пост") {
                        "Ответьте командой /post на видео в теме публикаций".to_owned()
                    } else {
                        format!("Команда «/{verb}» не понята. Список команд: /help")
                    }
                }
                other => self.bot_reply(id, session, other),
            };
            if !text.trim().is_empty() {
                session.send(bot::Outbound::Reply(bot::Reply {
                    text,
                    thread,
                    buttons: Vec::new(),
                }));
            }
        }
        for draft in posts {
            if session.writer().is_none() {
                break;
            }
            let result = self.queue_bot_post(&session.settings, id, &draft);
            session.send(bot::Outbound::PostResult(draft.key, result));
        }
        // Перезапуск приёма — после всего пакета: остальные команды и посты
        // из того же пакета не теряются.
        if session.restart.is_some() {
            session.stop();
        }
        self.notify_bot(session);
        session.archive_ready(id, &self.jobs);
        session.schedule_digest(self.library_available.then_some(self.library.as_slice()));
        self.deliver_daystats(session);
    }

    /// Ежедневный итог дня: отправляет один раз в настроенный час.
    fn deliver_daystats(&mut self, session: &mut bot_fleet::Session) {
        if session.writer().is_none()
            || session
                .daystats_check
                .is_some_and(|at| at.elapsed() < Duration::from_secs(60))
        {
            return;
        }
        session.daystats_check = Some(Instant::now());
        let settings = session.settings.daystats.clone();
        if session.daystats_slot.is_none() {
            // Слоты прошлых дней не досылаются: открыли программу утром —
            // вчерашний итог уже не новость.
            let (start, _) = bot::daystats::Period::Day.bounds(jobs::now());
            session.daystats_slot = start
                .checked_sub(1)
                .and_then(|edge| bot::daystats::latest_slot(edge, &settings.hour));
        }
        let phone = session.settings.phone.clone();
        let thread = session
            .settings
            .notices_topic
            .or(session.settings.commands_topic);
        let mut slot = session.daystats_slot.take();
        let result = bot::daystats::deliver_due_telegram(
            &settings,
            jobs::now(),
            &mut slot,
            phone.as_deref(),
            |text| {
                if session.send(bot::Outbound::Reply(bot::Reply {
                text,
                thread,
                buttons: Vec::new(),
            })) {
                    Ok(())
                } else {
                    Err(bot::SendError::Unconfirmed)
                }
            },
        );
        session.daystats_slot = slot;
        if result.is_err() {
            self.notice = "Итог дня не отправлен — Telegram не подтвердил сообщение".into();
        }
    }

    /// Команды «/here» и «/everywhere»: привязка дел бота к темам Telegram.
    fn apply_topic_command(
        &mut self,
        id: &str,
        session: &mut bot_fleet::Session,
        thread: Option<i64>,
        role: Option<bot::Role>,
        here: bool,
    ) -> String {
        let mut settings = session.settings.clone();
        let roles = match role {
            Some(role) => vec![role],
            None => vec![
                bot::Role::Video,
                bot::Role::Links,
                bot::Role::Commands,
                bot::Role::Stats,
            ],
        };
        let target = here.then_some(thread).flatten();
        for role in &roles {
            match role {
                bot::Role::Video => settings.video_topic = target,
                bot::Role::Links => {
                    settings.links_topic = target;
                    settings.digest.topic = target;
                }
                bot::Role::Commands => settings.commands_topic = target,
                bot::Role::Stats => settings.notices_topic = target,
                bot::Role::Stock => settings.stock_topic = target,
                bot::Role::Archive => settings.archive_topic = target,
            }
        }
        if let Err(error) = settings.validate() {
            return format!("Не удалось перенастроить темы • {error}");
        }
        let Some(mut book) = self.bot_book.clone() else {
            return "Привязки Telegram недоступны — темы не сохранены".into();
        };
        let Some(binding) = book.0.get_mut(id) else {
            return "Привязка не найдена — темы не сохранены".into();
        };
        binding.settings = settings.clone();
        if let Err(error) = book.save() {
            return format!("Темы не сохранены • {error}");
        }
        self.bot_book = Some(book);
        session.settings = settings.clone();
        if self.inbox_selected.as_deref() == Some(id) {
            self.set_bot_data(settings);
        }
        // Поток опроса держит копию настроек: приём перезапускается после ответа.
        session.restart = self
            .bot_book
            .as_ref()
            .and_then(|book| book.0.get(id))
            .and_then(|binding| binding.token(id).ok());
        if !here {
            return match role {
                Some(role) => format!("Готово: {} — во всех темах", role.title()),
                None => "Готово: бот снова работает во всех темах".into(),
            };
        }
        let place = match thread {
            Some(topic) => format!("в теме {topic}"),
            None => "во всём чате".to_owned(),
        };
        match role {
            Some(role) => format!(
                "Готово: {} — {place}. В других темах бот этим не занимается. Вернуть как было — /everywhere {}",
                role.title(),
                role.title()
            ),
            None => format!(
                "Готово: видео, ссылки, команды и статистика — {place}. В других темах бот молчит. Вернуть как было — /everywhere"
            ),
        }
    }

    /// Команда «/stats каждый день …»: меняет расписание итога дня и сохраняет его.
    fn apply_stats_schedule(
        &mut self,
        id: &str,
        session: &mut bot_fleet::Session,
        argument: Option<String>,
    ) -> String {
        let mut settings = session.settings.daystats.clone();
        let (text, changed) = bot::daystats::apply_stats_command(
            bot::daystats::StatsCommand::Schedule(argument),
            &mut settings,
            session.settings.phone.as_deref(),
            jobs::now(),
        );
        if !changed {
            return text;
        }
        let Some(mut book) = self.bot_book.clone() else {
            return format!("{text}\nПривязки Telegram недоступны — настройка не сохранена");
        };
        let Some(binding) = book.0.get_mut(id) else {
            return format!("{text}\nПривязка не найдена — настройка не сохранена");
        };
        binding.settings.daystats = settings.clone();
        if let Err(error) = book.save() {
            return format!("{text}\nНастройка не сохранена • {error}");
        }
        self.bot_book = Some(book);
        session.settings.daystats = settings.clone();
        if self.inbox_selected.as_deref() == Some(id) {
            self.inbox_config.daystats = settings;
        }
        text
    }

    fn set_bot_data(&mut self, settings: bot::Settings) {
        let number = |value: Option<i64>| value.map_or(String::new(), |n| n.to_string());
        self.inbox_chat = if settings.chat == 0 {
            String::new()
        } else {
            settings.chat.to_string()
        };
        self.inbox_owner = number(settings.owner);
        self.inbox_topic_video = number(settings.video_topic);
        self.inbox_topic_links = number(settings.links_topic);
        self.inbox_topic_commands = number(settings.commands_topic);
        self.inbox_topic_notices = number(settings.notices_topic);
        self.inbox_topic_stock = number(settings.stock_topic);
        self.inbox_topic_archive = number(settings.archive_topic);
        self.inbox_digest_times = settings.digest.times.join(", ");
        self.inbox_digest_topic = number(settings.digest.topic);
        self.inbox_config = settings;
    }

    fn set_phone_pause(&mut self, phone: &str, value: bool) -> Result<(), std::io::Error> {
        let was = self.preferences.paused_phones.contains(phone);
        if value {
            self.preferences.paused_phones.insert(phone.to_owned());
        } else {
            self.preferences.paused_phones.remove(phone);
        }
        if let Err(e) = self.save_preferences() {
            if was {
                self.preferences.paused_phones.insert(phone.to_owned());
            } else {
                self.preferences.paused_phones.remove(phone);
            }
            return Err(e);
        }
        if value {
            for row in &self.rows {
                if row.identity.as_deref() == Some(phone) {
                    row.generation.fetch_add(1, Ordering::AcqRel);
                }
            }
        }
        Ok(())
    }

    fn bot_reply(
        &mut self,
        id: &str,
        session: &mut bot_fleet::Session,
        command: bot::Command,
    ) -> String {
        use bot::Command;
        let settings = session.settings.clone();
        let Some(phone) = settings.phone.clone() else {
            return "В настройках PhoneHub не привязан телефон".into();
        };
        match command{
            Command::Help => BOT_HELP.into(),
            Command::Status=>{
                let ready=self.rows.iter().any(|row| row.identity.as_deref()==Some(phone.as_str())&&row.ready);
                let wait=self.jobs.iter().filter(|job|job.phone==phone&&job.status==Status::Waiting).count();
                let active=self.jobs.iter().filter(|job|job.phone==phone&&job.status==Status::Running).count();
                format!("Телефон {}. Ожидают: {wait}. Выполняются: {active}. {}",
                    if ready{"на связи"}else{"не на связи"},
                    if self.preferences.paused_phones.contains(&phone){"Пауза включена."}else{"Пауза снята."})
            }
            Command::Queue=>{
                let lines=self.jobs.iter().enumerate().filter(|(_,job)|job.phone==phone &&
                    matches!(job.status,Status::Waiting|Status::Running|Status::Uncertain))
                    .take(20).map(|(index,job)|format!("#{} · {} · {}",index+1,Self::bot_job_title(job),job.status.label()))
                    .collect::<Vec<_>>();
                if lines.is_empty(){"Заданий нет".into()}else{lines.join("
")}
            }
            Command::Stats=>{
                let records=self.jobs.iter().filter(|job|job.phone==phone)
                    .filter_map(|job|job.snapshot.as_ref().map(|shot|(job.phone.as_str(),shot)))
                    .collect::<Vec<_>>();
                let text=analytics::report_text(&records,jobs::now());
                if text.is_empty(){"Замеров по этому телефону пока нет".into()}else{text}
            }
            Command::StatsPeriod(argument)=>{
                let Some(period)=analytics::StatsPeriod::parse(&argument) else{
                    return "Период не понял: вчера, неделя, месяц, год или дата ДД.ММ.ГГГГ".into();
                };
                let records=self.jobs.iter().filter(|job|job.phone==phone)
                    .filter_map(|job|job.snapshot.as_ref().map(|shot|(job.phone.as_str(),shot)))
                    .collect::<Vec<_>>();
                let text=analytics::period_report_text(&records,period,jobs::now());
                if text.is_empty(){"Замеров по этому телефону пока нет".into()}else{text}
            }
            Command::StatsHint=>"Пока понимаю только /stats, /stats <период> (вчера, неделя, месяц, год, дата) и /stats каждый день ЧЧ:ММ (или выкл)".into(),
            Command::StatsSchedule(_)=>"Расписание итога дня меняется командой /stats каждый день ЧЧ:ММ".into(),
            Command::Here(_)|Command::Everywhere(_)=>"Темы меняются командами /here и /everywhere".into(),
            Command::Retry(index)=>{
                let Some(job)=self.jobs.get(index).filter(|job|job.phone==phone) else{
                    return "У этого телефона нет задания с таким номером".into();
                };
                let title=Self::bot_job_title(job);
                match self.retry_job(index){
                    Ok(message)=>format!("{message} · {title}"),
                    Err(error)=>error,
                }
            }
            Command::Set { name, value }
                if matches!(
                    name.as_str(),
                    "уведомления"
                        | "notifications"
                        | "публикации"
                        | "posting"
                        | "команды"
                        | "commands"
                ) =>
            {
                self.apply_bot_toggle(id, session, &name, value)
            }
            Command::Links | Command::LinkHistory(_) => "Подборка ссылок готовится".into(),
            Command::Stop|Command::Resume=>{
                let value=matches!(command,Command::Stop);
                match self.set_phone_pause(&phone,value){
                    Ok(()) if value=>"Телефон поставлен на паузу. Текущий сценарий остановится между командами.".into(),
                    Ok(())=>"Очередь телефона возобновлена".into(),
                    Err(_)=>"Не удалось сохранить состояние паузы".into(),
                }
            }
            Command::Cancel(index)=>{
                let Some(job)=self.jobs.get_mut(index).filter(|job|job.phone==phone&&job.status==Status::Waiting)
                    else{return "У этого телефона нет ожидающего задания с таким номером".into()};
                job.status=Status::Cancelled;
                if self.save_jobs(){format!("Задание #{} отменено",index+1)}
                else{self.jobs[index].status=Status::Waiting;"Не удалось отменить задание".into()}
            }
            _ => self.bot_ops(&settings, command),
        }
    }

    fn queue_bot_post(
        &mut self,
        settings: &bot::Settings,
        id: &str,
        draft: &bot_post::Draft,
    ) -> Result<String, String> {
        if !self.jobs_available || !draft.permitted(settings, Some(id)) {
            return Err(
                "Публикации недоступны. Проверьте очередь и привязку телефона в PhoneHub".into(),
            );
        }
        let receipt = self
            .jobs
            .iter()
            .enumerate()
            .filter_map(|(index, job)| {
                (job.publication.as_ref()?.telegram_request.as_ref() == Some(&draft.key))
                    .then(|| format!("#{}", index + 1))
            })
            .collect::<Vec<_>>();
        if !receipt.is_empty() {
            return Ok(format!("Задания уже в очереди · {}", receipt.join(", ")));
        }
        let model = self
            .rows
            .iter()
            .find(|row| row.identity.as_deref() == Some(&draft.phone))
            .map(|row| row.model.as_str())
            .unwrap_or("Телефон");
        let tasks = bot_post::jobs_for(
            draft,
            settings,
            &self.preferences.routes,
            jobs::now(),
            model,
            &self.jobs,
        )?;
        let start = self.jobs.len();
        let count = tasks.len();
        let at = tasks[0].at;
        self.jobs.extend(tasks);
        if !self.save_jobs() {
            self.jobs.truncate(start);
            return Err("Не удалось сохранить очередь PhoneHub. Подтвердите время ещё раз".into());
        }
        let ids = (start + 1..=start + count)
            .map(|id| format!("#{id}"))
            .collect::<Vec<_>>();
        Ok(format!(
            "В очереди на {} · {}",
            jobs::display_time(at),
            ids.join(", ")
        ))
    }

    fn bot_job_title(job: &Job) -> &'static str {
        if let Some(plan) = &job.publication {
            return plan.platform.detail().0;
        }
        if let Some(plan) = &job.feed {
            return plan.platform.title();
        }
        if let Some(plan) = &job.analytics {
            return plan.platform.detail().0;
        }
        if job.scenario.is_some() {
            "Сценарий"
        } else {
            "Передача файла"
        }
    }

    fn notify_bot(&self, session: &mut bot_fleet::Session) {
        if !session.settings.notifications
            || session.writer().is_none()
            || session
                .last_notice
                .is_some_and(|time| time.elapsed() < Duration::from_secs(2))
        {
            return;
        }
        session.last_notice = Some(Instant::now());
        let Some(phone) = session.settings.phone.as_deref() else {
            return;
        };
        let messages = self
            .jobs
            .iter()
            .enumerate()
            .filter_map(|(id, job)| {
                let result = job.result.as_ref()?;
                if job.phone != phone || session.sent.contains(&(id, result.at)) {
                    return None;
                }
                if posting::is_check(job) {
                    let manual = job.rule_id.is_none();
                    if !(manual || matches!(job.status, Status::Failed | Status::Uncertain)) {
                        return None;
                    }
                    let status = match job.status {
                        Status::Done => "маршрут работает",
                        Status::Failed => "ошибка",
                        _ => "требует проверки",
                    };
                    return Some((
                        id,
                        result.at,
                        format!(
                            "Проверка маршрута • {} · {status}\n{}",
                            Self::bot_job_title(job),
                            result.text
                        ),
                    ));
                }
                if !matches!(job.status, Status::Done | Status::Uncertain) {
                    return None;
                }
                let status = if job.status == Status::Done {
                    "завершено"
                } else {
                    "требует проверки"
                };
                Some((
                    id,
                    result.at,
                    format!("#{} · {} · {status}", id + 1, Self::bot_job_title(job)),
                ))
            })
            .take(8)
            .collect::<Vec<_>>();
        for (id, at, message) in messages {
            let thread = session.settings.notices_topic;
            if session.send(bot::Outbound::Reply(bot::Reply {
                text: message,
                thread,
                buttons: Vec::new(),
            })) {
                session.sent.insert((id, at));
            }
        }
    }

    fn dispatch_jobs(&mut self) {
        if !self.jobs_available || self.preferences.queue_paused {
            return;
        }
        let mut active = std::collections::HashSet::new();
        for job in &self.jobs {
            if job.status == Status::Running {
                active.insert(job.phone.clone());
            }
        }
        let now = jobs::now();
        let mut expired = Vec::new();
        for (index, job) in self.jobs.iter_mut().enumerate() {
            if job.status == Status::Waiting
                && posting::is_check(job)
                && now.saturating_sub(job.at) > calendar::RUN_WINDOW_SECONDS
            {
                expired.push((index, job.result.take()));
                job.status = Status::Cancelled;
                job.result = Some(posting::ResultInfo {
                    at: now,
                    text: "Пропущено окно проверки маршрута".into(),
                });
            }
        }
        if !expired.is_empty() && !self.save_jobs() {
            for (index, result) in expired {
                self.jobs[index].status = Status::Waiting;
                self.jobs[index].result = result;
            }
            return;
        }
        let (regular, checks): (Vec<_>, Vec<_>) =
            (0..self.jobs.len()).partition(|&index| !posting::is_check(&self.jobs[index]));
        for i in regular.into_iter().chain(checks) {
            let job = &self.jobs[i];
            if job.status != Status::Waiting
                || posting::awaits_start(job)
                || job.at > now
                || active.contains(&job.phone)
                || self.preferences.paused_phones.contains(&job.phone)
                || (posting::is_check(job)
                    && job.rule_id.is_some()
                    && !self
                        .rules
                        .iter()
                        .any(|rule| Some(rule.id) == job.rule_id && rule.enabled))
            {
                continue;
            }
            let Some((tx, generation)) = self
                .rows
                .iter()
                .find(|row| {
                    row.ready
                        && row.present
                        && row.control_state == Some(usb::ControlState::Ready)
                        && row.identity.as_ref() == Some(&job.phone)
                        && (job.scenario.is_none() || row.capabilities.scenarios)
                        && (job.feed.is_none() || row.capabilities.feed)
                        && (job.analytics.is_none() || row.capabilities.selectors_v2)
                        && (!posting::is_check(job) || row.capabilities.route_check)
                        && (job.publication.as_ref().is_none_or(|plan| {
                            plan.cover.is_none() || row.capabilities.can_cover(plan.platform)
                        }))
                        && (!job
                            .scenario
                            .as_ref()
                            .is_some_and(|script| script.needs_editor_agent())
                            || row.capabilities.editor)
                        && (!job
                            .scenario
                            .as_ref()
                            .is_some_and(|script| script.needs_extended_agent())
                            || row.capabilities.selectors_v2)
                })
                .and_then(|row| {
                    row.pipe
                        .as_ref()
                        .map(|(tx, _)| (tx.clone(), row.generation.load(Ordering::Acquire)))
                })
            else {
                continue;
            };
            let phone = job.phone.clone();
            let request = jobs::Run {
                id: i,
                job: job.clone(),
                feed_history: job
                    .feed
                    .as_ref()
                    .filter(|config| config.recover)
                    .map_or_else(feed::History::new, |config| {
                        feed::known_methods(&self.jobs, &job.phone, config.platform)
                    }),
                generation,
            };
            let command = match serde_json::to_string(&request) {
                Ok(raw) => format!("job-json {raw}"),
                Err(e) => {
                    self.notice = format!("Ошибка задания • {e}");
                    break;
                }
            };
            self.jobs[i].status = Status::Running;
            if !self.save_jobs() {
                self.jobs[i].status = Status::Waiting;
                break;
            }
            if tx.try_send(command).is_ok() {
                active.insert(phone);
            } else {
                self.jobs[i].status = Status::Waiting;
                self.save_jobs();
            }
        }
    }
}
impl eframe::App for Hub {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        ctx.request_repaint_after(std::time::Duration::from_millis(150));
        self.poll_posting();
        self.poll_watch();
        self.poll_backup();
        self.poll_mdm();
        if let Some(rx) = &self.api_receiver {
            match rx.try_recv() {
                Ok(Ok(reply)) => {
                    self.api_result = reply;
                    self.api_receiver = None;
                }
                Ok(Err(message)) => {
                    self.api_result = message;
                    self.api_receiver = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.api_result = "Тест API прервался".into();
                    self.api_receiver = None;
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        if let Some(rx) = &self.api_models_receiver {
            match rx.try_recv() {
                Ok(Ok(models)) => {
                    self.api_result = format!("Моделей с картинкой: {}", models.len());
                    self.api_models = models;
                    self.api_models_missing = self.api_models.is_empty();
                    self.api_models_receiver = None;
                }
                Ok(Err(message)) => {
                    self.api_result = message;
                    self.api_models_missing = true;
                    self.api_models_receiver = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.api_result = "Список моделей не получен".into();
                    self.api_models_missing = true;
                    self.api_models_receiver = None;
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        if let Some(rx) = &self.analysis_pending {
            match rx.try_recv() {
                Ok(result) => {
                    self.analysis_pending = None;
                    let text = match result {
                        Ok(text) => text,
                        Err(error) => error,
                    };
                    self.notify_bots(&format!("Разбор кадров\n{text}"));
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.analysis_pending = None;
                    self.notify_bots("Разбор кадров\nОперация прервалась");
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        self.tick_inboxes();
        let mut changed = false;
        let mut notices = Vec::new();
        for r in &mut self.rows {
            let before = r.status.clone();
            let ready = r.ready;
            let via_network = r.via_network;
            changed |= r.update(ctx, &mut self.jobs);
            if ready != r.ready || (r.ready && via_network != r.via_network) {
                notices.push((
                    match (r.ready, r.via_network) {
                        (true, true) => "Сеть подключена",
                        (true, false) => "AOA соединён",
                        (false, _) => "Связь прервана",
                    },
                    r.phone.key.clone(),
                    r.status.clone(),
                ));
            } else if before != r.status {
                if self.log.len() >= 200 {
                    self.log.pop_front();
                }
                self.log
                    .push_back(format!("{} • {}", r.phone.key, r.status));
                if r.status.starts_with("Ошибка") {
                    notices.push(("Ошибка команды", r.phone.key.clone(), r.status.clone()));
                }
            }
        }
        for (kind, port, detail) in notices {
            self.log_notice(kind, &port, &detail);
        }
        self.deliver_probes();
        self.harvest_links();
        for job in &mut self.jobs {
            if job.status == Status::Running
                && !self
                    .rows
                    .iter()
                    .any(|r| r.ready && r.identity.as_ref() == Some(&job.phone))
            {
                job.status = Status::Uncertain;
                if job.result.is_none() {
                    job.result = Some(posting::ResultInfo {
                        at: jobs::now(),
                        text: "Сеанс связи прервался".into(),
                    });
                }

                changed = true;
            }
        }
        if changed {
            self.save_jobs();
        }
        if self
            .last_scan
            .is_none_or(|t| t.elapsed() >= Duration::from_secs(3))
        {
            self.last_scan = Some(Instant::now());
            let previous_notice = self.notice.clone();
            self.refresh();
            if !previous_notice.is_empty() {
                self.notice = previous_notice;
            }
        }
        for row in &mut self.rows {
            if row.present
                && (row.phone.aoa
                    || row.phone.paired.is_some()
                    || (self.auto_connect && row.selected && row.phone.initial_idle))
                && row.pipe.is_none()
                && row.retry_at.is_none_or(|t| t <= Instant::now())
            {
                row.connect();
            }
        }
        if let Some(row) = self.rows.get_mut(self.focus) {
            if row.ready
                && row.control_state == Some(usb::ControlState::Ready)
                && row
                    .next_capture_check
                    .is_some_and(|at| at <= Instant::now())
            {
                if let Some((tx, _)) = &row.pipe {
                    if tx.try_send("capture_status".into()).is_ok() {
                        row.next_capture_check = Some(Instant::now() + Duration::from_secs(3));
                    }
                }
            }
        }
        if self.jobs_available
            && self.calendar_available
            && !self.preferences.queue_paused
            && self
                .last_plan_check
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(10))
        {
            self.last_plan_check = Some(Instant::now());
            let start = self.jobs.len();
            let now = jobs::now();
            let added = calendar::queue_due(
                &self.rules,
                &mut self.jobs,
                now,
                &self.preferences.routes,
            ) + self.queue_session_plan(now);
            if added > 0 && !self.save_jobs() {
                self.jobs.truncate(start);
            }
        }

        self.dispatch_jobs();
        if self.live
            && self.last_shot.is_none_or(|t| {
                t.elapsed()
                    >= Duration::from_millis(
                        if self
                            .rows
                            .get(self.focus)
                            .is_some_and(|row| row.projection_active)
                        {
                            200
                        } else {
                            850
                        },
                    )
            })
        {
            if let Some(r) = self
                .rows
                .get_mut(self.focus)
                .filter(|r| r.ready && !r.shot_pending)
            {
                if let Some((tx, _)) = &r.pipe {
                    if r.status != "В очереди" {
                        r.shot_pending = tx
                            .try_send(
                                if r.projection_active {
                                    "preview"
                                } else {
                                    "shot"
                                }
                                .into(),
                            )
                            .is_ok();
                    }
                }
            }
            self.last_shot = Some(Instant::now());
        }
        self.render_workspace(ctx);
    }
}
#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateMutexW(
        attributes: *const std::ffi::c_void,
        owner: i32,
        name: *const u16,
    ) -> *mut std::ffi::c_void;
    fn GetLastError() -> u32;
}
#[cfg(windows)]
mod window_chrome {
    use std::ffi::c_void;

    #[link(name = "user32")]
    extern "system" {
        fn FindWindowW(class: *const u16, title: *const u16) -> *mut c_void;
    }

    #[link(name = "dwmapi")]
    extern "system" {
        fn DwmSetWindowAttribute(
            window: *mut c_void,
            attribute: u32,
            value: *const c_void,
            size: u32,
        ) -> i32;
    }

    /// Тёмная полоса заголовка: в светлой теме Windows она белая и слепит на тёмном окне.
    pub fn dark_title_bar(title: &str) {
        let wide: Vec<u16> = title.encode_utf16().chain([0]).collect();
        let window = unsafe { FindWindowW(std::ptr::null(), wide.as_ptr()) };
        if window.is_null() {
            return;
        }
        let enabled: i32 = 1;
        for attribute in [20_u32, 19_u32] {
            let result = unsafe {
                DwmSetWindowAttribute(
                    window,
                    attribute,
                    &enabled as *const i32 as *const c_void,
                    std::mem::size_of::<i32>() as u32,
                )
            };
            if result == 0 {
                break;
            }
        }
    }
}

fn main() -> eframe::Result {
    let name: Vec<u16> = "Local\\PhoneHubUsbApp".encode_utf16().chain([0]).collect();
    // Windows releases the named mutex handle when this process exits.
    if unsafe {
        CreateMutexW(std::ptr::null(), 0, name.as_ptr()).is_null() || GetLastError() == 183
    } {
        return Ok(());
    }
    let opened = prefs::open_profile();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1320., 830.])
            .with_min_inner_size([1024., 640.]),
        ..Default::default()
    };
    eframe::run_native(
        "PhoneHub USB",
        options,
        Box::new(move |cc| {
            ui::apply_theme(&cc.egui_ctx);
            #[cfg(windows)]
            window_chrome::dark_title_bar("PhoneHub USB");
            let mut hub = Hub {
                plan_days: [true, true, true, true, true, false, false],
                plan_time: "09:00".into(),
                plan_from: "21:00".into(),
                plan_to: "22:00".into(),
                plan_length: "20-40".into(),
                plan_chip_days: [true; 7],
                plan_platform: feed::Platform::TikTok,
                feed_minutes: 10,
                summary_period: 1,
                feed_open_app: true,
                feed_recover: true,
                api_place: "api".into(),
                api_service: "deepseek".into(),
                api_url: api::DEEPSEEK_URL.into(),
                api_model: api::DEEPSEEK_VISION_MODEL.into(),
                posting_targets: [true, false, false, false, false],
                check_targets: [true, true, true, false, false],
                stats_targets: [false, false, true, false, false],
                stats_days: 7,
                ..Hub::default()
            };
            match opened {
                Ok(profile) => {
                    hub.profile_current = profile;
                }
                Err(error) => {
                    hub.profile_current = prefs::DEFAULT_PROFILE.into();
                    hub.backup_notice = format!("Открыт основной профиль • {error}");
                }
            }
            hub.profile_selected = hub.profile_current.clone();
            match api::Settings::load() {
                Ok(mut settings) => {
                    hub.api_place = settings.place.clone();
                    hub.api_service = settings.service.clone();
                    hub.api_url = settings.address();
                    hub.api_model = settings.model.clone();
                    let preset_model = api::preset(&settings.service)
                        .map_or("", |entry| entry.2);
                    hub.api_manual_model = !settings.model.trim().is_empty()
                        && settings.model.trim() != preset_model;
                    if settings.analysis {
                        match settings.frames_client() {
                            Ok(client) => {
                                if let Ok(mut slot) = hub.vision.write() {
                                    *slot = Some(Arc::new(client));
                                }
                            }
                            Err(error) => {
                                settings.analysis = false;
                                hub.api_result = format!("Анализ кадров не запущен • {error}");
                            }
                        }
                    }
                    hub.vision_settings = settings;
                }
                Err(error) => {
                    hub.api_result = format!("Настройки нейросети не прочитаны • {error}");
                }
            }
            match content::Worker::start(hub.vision.clone()) {
                Ok(worker) => hub.content_worker = Some(worker),
                Err(error) => hub.notice = format!("Фоновый разбор не запустился • {error}"),
            }
            hub.refresh_profiles();
            hub.mdm.load();
            match prefs::read("preferences.json") {
                Ok(value) => {
                    hub.preferences = value;
                    hub.auto_connect = hub.preferences.reconnect;
                    let feed = hub.preferences.feed;
                    hub.feed_platform = feed.platform;
                    hub.feed_minutes = feed.minutes.clamp(1, 240);
                    hub.feed_open_app = feed.open_app;
                    hub.feed_recover = feed.recover;
                    hub.feed_vision = feed.vision;
                    hub.feed_background = feed.background;
                }
                Err(e) => hub.notice = format!("Ошибка чтения настроек • {e}"),
            }
            match calendar::load() {
                Ok(rules) => {
                    hub.rules = rules;
                    hub.calendar_available = true;
                }
                Err(e) => hub.notice = format!("Ошибка чтения расписания • {e}"),
            }
            match calendar::plan_load() {
                Ok(rules) => hub.plan_rules = rules,
                Err(e) => hub.notice = format!("Ошибка чтения плана сессий • {e}"),
            }
            if let Ok(entries) = journal::load() {
                hub.log = entries;
            }
            match library::load() {
                Ok(items) => {
                    hub.library = items;
                    hub.library_available = true;
                }
                Err(e) => hub.notice = format!("Подборка не открылась • {e}"),
            }
            match jobs::restore() {
                Ok(list) => {
                    hub.jobs = list;
                    hub.jobs_available = true;
                }
                Err(e) => hub.notice = format!("Ошибка чтения очереди • {e}"),
            }
            match hub.network.load() {
                Ok(()) => {
                    if let Some(address) = hub.network.address() {
                        hub.network_address = address.to_string();
                        if hub.preferences.network_enabled {
                            if let Err(error) = hub.network.start(address) {
                                hub.network_notice = format!("Сеть не запустилась • {error}");
                            }
                        }
                    }
                }
                Err(error) => {
                    hub.network_notice = format!("Сетевые привязки не открылись • {error}")
                }
            }
            hub.load_bots();
            hub.refresh();
            Ok(Box::new(hub))
        }),
    )
}

#[cfg(test)]
mod hardware_tests {
    use super::*;
    #[test]
    #[ignore = "Requires one authorized PhoneHub USB device and isolated LOCALAPPDATA"]
    fn scheduled_transfer_over_usb() {
        let sandbox =
            std::env::var("PHONEHUB_TEST_SANDBOX").expect("Pass isolated storage explicitly");
        assert_eq!(std::env::var("LOCALAPPDATA").unwrap(), sandbox);
        assert!(jobs::snapshot().unwrap().is_empty());
        let target = usb::scan()
            .unwrap()
            .into_iter()
            .filter(|phone| phone.aoa)
            .collect::<Vec<_>>();
        assert_eq!(target.len(), 1);
        let mut row = Row::new(target.into_iter().next().unwrap());
        row.selected = true;
        row.connect();
        let egui = egui::Context::default();
        let deadline = Instant::now() + Duration::from_secs(14);
        while !row.ready && Instant::now() < deadline {
            row.update(&egui, &mut Vec::new());
            std::thread::sleep(Duration::from_millis(40));
        }
        assert!(row.ready, "{}", row.status);
        let identity = row.identity.clone().expect("APK 0.2 is required");
        let file = std::env::var("PHONEHUB_TEST_FILE").unwrap();
        let mut hub = Hub {
            rows: vec![row],
            jobs_available: true,
            path: file.clone(),
            delay_minutes: 1,
            ..Hub::default()
        };
        hub.enqueue();
        assert_eq!(hub.jobs.len(), 1);
        let mut persisted = jobs::snapshot().unwrap();
        assert_eq!(persisted[0].phone, identity);
        assert_eq!(persisted[0].path, file);
        assert!(persisted[0].at > jobs::now());
        hub.dispatch_jobs();
        assert!(hub.jobs[0].status == Status::Waiting);
        persisted[0].at = jobs::now() + 3;
        let mut other = persisted[0].clone();
        other.at = 0;
        other.phone = "different-test-phone".into();
        persisted.push(other);
        jobs::save(&persisted).unwrap();
        hub.jobs = jobs::snapshot().unwrap();
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline {
            hub.dispatch_jobs();
            if hub.rows[0].update(&egui, &mut hub.jobs) {
                assert!(hub.save_jobs());
            }
            assert!(hub.jobs[1].status == Status::Waiting);
            if hub.jobs[0].status == Status::Done {
                assert!(jobs::snapshot().unwrap()[0].status == Status::Done);
                hub.rows[0].pipe = None;
                return;
            }
            assert!(
                hub.jobs[0].status != Status::Uncertain,
                "{}",
                hub.rows[0].status
            );
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!(
            "Scheduled transfer did not complete: {}",
            hub.rows[0].status
        );
    }
}
