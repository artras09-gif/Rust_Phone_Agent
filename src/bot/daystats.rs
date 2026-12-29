//! Дневная сводка и отчёт об алгоритме ленты для Telegram.
//!
//! Модуль только читает локальные данные: очередь заданий (`jobs.sqlite`),
//! хранилище разбора кадров (`feed-content.sqlite`) и настройки бота. Модель и
//! сеть не используются — отправка вынесена в отдельные функции с внешним
//! отправителем, поэтому её легко проверить без Telegram.

// Команды и расписание подключаются из main.rs; до этого публичный API ждёт вызова.
#![allow(dead_code)]

use crate::bot::SendError;
use crate::content::FrameStat;
use crate::jobs::{Job, Status};
use chrono::{Datelike, Days, Local, Months, NaiveDate, TimeZone};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Период сводки. Границы — календарные, в локальном времени.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Period {
    Day,
    Week,
    Month,
}

impl Period {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_lowercase().as_str() {
            "сутки" | "день" | "дня" => Some(Self::Day),
            "неделя" | "неделю" => Some(Self::Week),
            "месяц" => Some(Self::Month),
            _ => None,
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Day => "сутки",
            Self::Week => "неделю",
            Self::Month => "месяц",
        }
    }

    /// Границы текущего календарного периода: `[начало, следующее начало)`.
    pub fn bounds(self, now: u64) -> (u64, u64) {
        let Some(date) = date_of(now) else {
            return (now, now);
        };
        let (first, next) = match self {
            Self::Day => (date, date.checked_add_days(Days::new(1))),
            Self::Week => {
                let offset = u64::from(date.weekday().num_days_from_monday());
                let first = date
                    .checked_sub_days(Days::new(offset))
                    .unwrap_or(date);
                let next = first.checked_add_days(Days::new(7));
                (first, next)
            }
            Self::Month => {
                let first = date.with_day(1).unwrap_or(date);
                let next = first.checked_add_months(Months::new(1));
                (first, next)
            }
        };
        let end = next.map_or(now, midnight);
        (midnight(first), end)
    }

    /// Границы предыдущего завершённого периода (для ежедневной отправки).
    pub fn previous_bounds(self, now: u64) -> (u64, u64) {
        let (start, _) = self.bounds(now);
        if start == 0 {
            return (0, 0);
        }
        let (previous, _) = self.bounds(start - 1);
        (previous, start)
    }
}

fn date_of(now: u64) -> Option<NaiveDate> {
    i64::try_from(now)
        .ok()
        .and_then(|seconds| Local.timestamp_opt(seconds, 0).single())
        .map(|clock| clock.date_naive())
}

fn midnight(date: NaiveDate) -> u64 {
    date.and_hms_opt(0, 0, 0)
        .and_then(|naive| Local.from_local_datetime(&naive).earliest())
        .and_then(|clock| u64::try_from(clock.timestamp()).ok())
        .unwrap_or(0)
}

/// Публикации одной площадки в разбивке по статусам.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PublicationStat {
    pub platform: String,
    pub done: usize,
    pub failed: usize,
    pub pending: usize,
    pub cancelled: usize,
}

/// Серия кадров подряд с почти одинаковой темой.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stuck {
    pub phone: String,
    pub platform: crate::feed::Platform,
    pub frames: usize,
    pub topic: String,
}

/// Итоги периода, собранные только из локальных данных.
#[derive(Clone, Debug, PartialEq)]
pub struct Summary {
    pub sessions: usize,
    pub session_seconds: u64,
    pub median_session_seconds: Option<f64>,
    pub viewed: u32,
    pub skipped: u32,
    pub on_topic: u32,
    pub excluded: u32,
    pub other: u32,
    pub unknown: u32,
    pub frames: usize,
    pub analyzed: usize,
    pub pending_frames: usize,
    pub failed_frames: usize,
    pub publications: Vec<PublicationStat>,
    pub publication_done: usize,
    pub publication_failed: usize,
    pub session_failures: usize,
    pub stuck: Vec<Stuck>,
    pub median_view_seconds: Option<f64>,
    pub skip_share: Option<f64>,
    pub model_total: u32,
    pub model_failures: u32,
    pub model_failure_share: Option<f64>,
}

impl Summary {
    pub fn is_empty(&self) -> bool {
        self.sessions == 0
            && self.publications.is_empty()
            && self.frames == 0
            && self.viewed == 0
            && self.skipped == 0
    }
}

pub fn median(values: &[f64]) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let mid = sorted.len() / 2;
    Some(if sorted.len() % 2 == 0 {
        (sorted[mid - 1] + sorted[mid]) / 2.0
    } else {
        sorted[mid]
    })
}

fn platform_key(platform: crate::feed::Platform) -> u8 {
    match platform {
        crate::feed::Platform::TikTok => 0,
        crate::feed::Platform::Shorts => 1,
        crate::feed::Platform::Reels => 2,
    }
}

fn feed_failed(job: &Job) -> bool {
    if matches!(job.status, Status::Failed | Status::Uncertain) {
        return true;
    }
    job.feed_report.as_ref().is_some_and(|report| {
        let outcome = report.outcome.trim();
        !outcome.is_empty() && outcome != "Завершено" && !outcome.starts_with("Остановлено")
    })
}

fn view_gaps(frames: &[&FrameStat]) -> Vec<f64> {
    let mut sorted = frames.to_vec();
    sorted.sort_by(|a, b| {
        (a.phone.as_str(), platform_key(a.platform), a.at).cmp(&(
            b.phone.as_str(),
            platform_key(b.platform),
            b.at,
        ))
    });
    let mut gaps = Vec::new();
    for pair in sorted.windows(2) {
        let (previous, current) = (pair[0], pair[1]);
        if previous.phone != current.phone || previous.platform != current.platform {
            continue;
        }
        let gap = current.at.saturating_sub(previous.at);
        if gap > 0 && gap < 120 {
            gaps.push(gap as f64);
        }
    }
    gaps
}

fn topic_words(topic: &str) -> BTreeSet<String> {
    topic
        .split(|character: char| !character.is_alphanumeric())
        .map(|word| word.to_lowercase())
        .filter(|word| word.chars().count() > 3)
        .collect()
}

fn overlap(first: &BTreeSet<String>, second: &BTreeSet<String>) -> f64 {
    if first.is_empty() {
        return 0.0;
    }
    first.intersection(second).count() as f64 / first.len() as f64
}

fn stuck_streaks(frames: &[&FrameStat]) -> Vec<Stuck> {
    let mut sorted = frames
        .iter()
        .copied()
        .filter(|frame| frame.topic.is_some())
        .collect::<Vec<_>>();
    sorted.sort_by(|a, b| {
        (a.phone.as_str(), platform_key(a.platform), a.at).cmp(&(
            b.phone.as_str(),
            platform_key(b.platform),
            b.at,
        ))
    });
    let mut found = Vec::new();
    let mut streak: Vec<(&FrameStat, BTreeSet<String>)> = Vec::new();
    let flush = |streak: &mut Vec<(&FrameStat, BTreeSet<String>)>, found: &mut Vec<Stuck>| {
        if streak.len() >= 3 {
            if let Some((first, _)) = streak.first() {
                found.push(Stuck {
                    phone: first.phone.clone(),
                    platform: first.platform,
                    frames: streak.len(),
                    topic: first.topic.clone().unwrap_or_default(),
                });
            }
        }
        streak.clear();
    };
    for frame in sorted {
        let words = topic_words(frame.topic.as_deref().unwrap_or_default());
        let continues = streak.last().is_some_and(|(previous, previous_words)| {
            previous.phone == frame.phone
                && previous.platform == frame.platform
                && frame.at.saturating_sub(previous.at) <= 120
                && !words.is_empty()
                && overlap(&words, previous_words) >= 0.5
        });
        if continues {
            streak.push((frame, words));
        } else {
            flush(&mut streak, &mut found);
            streak.push((frame, words));
        }
    }
    flush(&mut streak, &mut found);
    found
}

/// Сбор сводки на уже загруженных данных: очередь заданий и кадры разбора.
/// Полезно для тестов и для вызовов из UI, когда данные уже под рукой.
pub fn summarize(
    start: u64,
    end: u64,
    jobs: &[Job],
    frames: &[FrameStat],
    phone: Option<&str>,
) -> Summary {
    let in_range = |at: u64| at >= start && at < end;
    let belongs = |job: &Job| phone.is_none_or(|value| job.phone == value);
    let mut sessions = 0usize;
    let mut session_seconds = 0u64;
    let mut durations = Vec::new();
    let mut viewed = 0u32;
    let mut skipped = 0u32;
    let mut on_topic = 0u32;
    let mut excluded = 0u32;
    let mut other = 0u32;
    let mut unknown = 0u32;
    let mut session_failures = 0usize;
    let mut vision_total = 0u32;
    let mut vision_failures = 0u32;
    let mut publications: BTreeMap<String, PublicationStat> = BTreeMap::new();
    let mut publication_done = 0usize;
    let mut publication_failed = 0usize;

    for job in jobs.iter().filter(|job| belongs(job)) {
        let at = job.result.as_ref().map_or(job.at, |result| result.at);
        if !in_range(at) {
            continue;
        }
        if job.feed.is_some() {
            sessions += 1;
            let elapsed = job
                .result
                .as_ref()
                .map_or(0, |result| result.at.saturating_sub(job.at));
            let seconds = job
                .feed_report
                .as_ref()
                .map_or(elapsed, |report| if report.seconds > 0 { report.seconds } else { elapsed });
            session_seconds += seconds;
            durations.push(seconds as f64);
            if let Some(report) = &job.feed_report {
                viewed += report.samples;
                skipped += report.swipes;
                on_topic += report.relevant;
                excluded += report.excluded;
                other += report.other;
                unknown += report.unknown;
                vision_total +=
                    report.vision_checks + report.vision_misses + report.vision_vetoes;
                vision_failures += report.vision_misses + report.vision_vetoes;
            }
            if feed_failed(job) {
                session_failures += 1;
            }
        }
        if let Some(plan) = &job.publication {
            if crate::posting::is_check(job) {
                continue;
            }
            let label = plan.platform.detail().0.to_owned();
            let entry = publications
                .entry(label.clone())
                .or_insert_with(|| PublicationStat {
                    platform: label,
                    done: 0,
                    failed: 0,
                    pending: 0,
                    cancelled: 0,
                });
            match job.status {
                Status::Done => {
                    entry.done += 1;
                    publication_done += 1;
                }
                Status::Failed | Status::Uncertain => {
                    entry.failed += 1;
                    publication_failed += 1;
                }
                Status::Cancelled => entry.cancelled += 1,
                Status::Waiting | Status::Running => entry.pending += 1,
            }
        }
    }

    let selected = frames
        .iter()
        .filter(|frame| in_range(frame.at) && phone.is_none_or(|value| frame.phone == value))
        .collect::<Vec<_>>();
    let frame_count = selected.len();
    let analyzed = selected.iter().filter(|frame| frame.topic.is_some()).count();
    let pending_frames = selected.iter().filter(|frame| frame.pending).count();
    let failed_frames = selected.iter().filter(|frame| frame.problem.is_some()).count();
    let stuck = stuck_streaks(&selected);
    let median_view_seconds = median(&view_gaps(&selected));
    let median_session_seconds = median(&durations);
    let skip_share = (viewed > 0).then(|| f64::from(skipped) / f64::from(viewed));
    let model_total = vision_total + frame_count as u32;
    let model_failures = vision_failures + failed_frames as u32;
    let model_failure_share =
        (model_total > 0).then(|| f64::from(model_failures) / f64::from(model_total));

    Summary {
        sessions,
        session_seconds,
        median_session_seconds,
        viewed,
        skipped,
        on_topic,
        excluded,
        other,
        unknown,
        frames: frame_count,
        analyzed,
        pending_frames,
        failed_frames,
        publications: publications.into_values().collect(),
        publication_done,
        publication_failed,
        session_failures,
        stuck,
        median_view_seconds,
        skip_share,
        model_total,
        model_failures,
        model_failure_share,
    }
}

/// Сбор сводки за произвольный интервал `[start, end)` из локальных файлов.
pub fn collect_range(phone: Option<&str>, start: u64, end: u64) -> Result<Summary, String> {
    let jobs = crate::jobs::snapshot()
        .map_err(|error| format!("Не удалось прочитать очередь: {error}"))?;
    let store = crate::content::Store::profile()
        .map_err(|error| format!("Не удалось открыть разбор ленты: {error}"))?;
    let frames = store
        .frames(start, end, phone)
        .map_err(|error| format!("Не удалось прочитать разбор ленты: {error}"))?;
    Ok(summarize(start, end, &jobs, &frames, phone))
}

/// Сводка за текущий календарный период.
pub fn collect(period: Period, phone: Option<&str>, now: u64) -> Result<Summary, String> {
    let (start, end) = period.bounds(now);
    collect_range(phone, start, end)
}

/// Сводка за предыдущие сутки (для ежедневной отправки).
pub fn collect_previous_day(phone: Option<&str>, now: u64) -> Result<Summary, String> {
    let (start, end) = Period::Day.previous_bounds(now);
    collect_range(phone, start, end)
}

fn number(value: f64) -> String {
    format!("{value:.1}").replace('.', ",")
}

fn percent(value: f64) -> String {
    format!("{:.0}%", (value * 100.0).round())
}

fn minutes(seconds: u64) -> String {
    if seconds >= 3600 {
        format!("{} ч {} мин", seconds / 3600, (seconds % 3600) / 60)
    } else if seconds >= 60 {
        format!("{} мин", (seconds + 30) / 60)
    } else {
        format!("{seconds} с")
    }
}

/// Текст сводки простыми русскими фразами.
pub fn format_summary(period: Period, summary: &Summary) -> String {
    if summary.is_empty() {
        return format!("За {} событий нет.", period.title());
    }
    let mut lines = vec![format!("📊 Сводка за {}", period.title())];
    if summary.sessions == 0 {
        lines.push("Сессий ленты не было.".into());
    } else {
        let mut line = format!(
            "Сессии ленты: {} · всего {}",
            summary.sessions,
            minutes(summary.session_seconds)
        );
        if let Some(median) = summary.median_session_seconds {
            line.push_str(&format!(
                ", обычно {}",
                minutes(median.round().max(0.0) as u64)
            ));
        }
        lines.push(line);
        let mut watched = format!(
            "Роликов просмотрено: {}, пропущено: {}",
            summary.viewed, summary.skipped
        );
        if summary.viewed > 0 {
            watched.push_str(&format!(
                ", по теме: {} ({})",
                summary.on_topic,
                percent(f64::from(summary.on_topic) / f64::from(summary.viewed))
            ));
        }
        lines.push(watched);
    }
    if summary.frames == 0 {
        lines.push("Кадров для разбора ленты не было.".into());
    } else {
        let mut line = format!(
            "Разбор ленты: кадров {}, разобрано {}",
            summary.frames, summary.analyzed
        );
        if summary.analyzed > 0 {
            line.push_str(&format!(
                " ({})",
                percent(summary.analyzed as f64 / summary.frames as f64)
            ));
        }
        if summary.pending_frames > 0 {
            line.push_str(&format!(", ждут разбора {}", summary.pending_frames));
        }
        if summary.failed_frames > 0 {
            line.push_str(&format!(", с ошибкой {}", summary.failed_frames));
        }
        lines.push(line);
    }
    if summary.publications.is_empty() {
        lines.push("Публикаций не было.".into());
    } else {
        let items = summary
            .publications
            .iter()
            .map(|item| {
                let mut parts = Vec::new();
                if item.done > 0 {
                    parts.push(format!("отправлено {}", item.done));
                }
                if item.failed > 0 {
                    parts.push(format!("ошибок {}", item.failed));
                }
                if item.pending > 0 {
                    parts.push(format!("в работе {}", item.pending));
                }
                if item.cancelled > 0 {
                    parts.push(format!("отменено {}", item.cancelled));
                }
                format!("{} — {}", item.platform, parts.join(", "))
            })
            .collect::<Vec<_>>();
        lines.push(format!("Публикации: {}.", items.join("; ")));
    }
    let mut failures = Vec::new();
    if summary.session_failures > 0 {
        failures.push(format!("сессий {}", summary.session_failures));
    }
    if summary.publication_failed > 0 {
        failures.push(format!("публикаций {}", summary.publication_failed));
    }
    if summary.failed_frames > 0 {
        failures.push(format!("кадров {}", summary.failed_frames));
    }
    if failures.is_empty() {
        lines.push("Сбоев не было.".into());
    } else {
        lines.push(format!("Сбои: {}.", failures.join(", ")));
    }
    if summary.stuck.is_empty() {
        lines.push("Застреваний не было.".into());
    } else {
        let first = &summary.stuck[0];
        lines.push(format!(
            "Застревания: {} (например, {} кадров подряд «{}»).",
            summary.stuck.len(),
            first.frames,
            first.topic
        ));
    }
    lines.push("Отчёт об алгоритме:".into());
    match summary.median_view_seconds {
        Some(seconds) => lines.push(format!(
            "  Ролик обычно держится на экране {} с — это медиана по кадрам.",
            number(seconds)
        )),
        None => lines.push("  Время на ролик: данных пока нет.".into()),
    }
    match summary.skip_share {
        Some(share) => lines.push(format!(
            "  Пропускается {} роликов ({} из {}).",
            percent(share),
            summary.skipped,
            summary.viewed
        )),
        None => lines.push("  Пропусков не было.".into()),
    }
    match summary.model_failure_share {
        Some(share) => lines.push(format!(
            "  Модель ошибается в {} случаев ({} из {} обращений).",
            percent(share),
            summary.model_failures,
            summary.model_total
        )),
        None => lines.push("  Сбоев модели не было.".into()),
    }
    lines.join("\n")
}

/// Готовый текст сводки по локальным данным за текущий период.
pub fn summary_text(period: Period, phone: Option<&str>, now: u64) -> String {
    match collect(period, phone, now) {
        Ok(summary) => format_summary(period, &summary),
        Err(error) => format!(
            "📊 Сводка за {}\nНе удалось собрать сводку: {error}",
            period.title()
        ),
    }
}

/// Команды `/stats` с периодом и настройкой ежедневной отправки.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StatsCommand {
    Summary(Period),
    /// Аргумент после «каждый день»: время, «выкл» или ничего (включить).
    Schedule(Option<String>),
}

pub fn parse_stats_command(text: &str, bot_name: &str) -> Option<StatsCommand> {
    let mut args = text.split_whitespace();
    let command = args.next()?.strip_prefix('/')?;
    let raw = if let Some((verb, address)) = command.split_once('@') {
        if bot_name.is_empty() || !address.eq_ignore_ascii_case(bot_name) {
            return None;
        }
        verb
    } else {
        command
    };
    let verb = raw.to_lowercase();
    if !matches!(verb.as_str(), "stats" | "статистика" | "стата") {
        return None;
    }
    let rest = args.collect::<Vec<_>>();
    if rest.is_empty() {
        return Some(StatsCommand::Summary(Period::Day));
    }
    if is_daily(&rest) {
        return Some(StatsCommand::Schedule(schedule_argument(&rest)));
    }
    if rest.len() == 1 {
        if let Some(period) = Period::parse(&rest[0].to_lowercase()) {
            return Some(StatsCommand::Summary(period));
        }
    }
    None
}

/// Слова, которыми просят ежедневную отправку: «каждый день», «каждого дня»,
/// «ежедневно», «daily», «every day».
fn is_daily(words: &[&str]) -> bool {
    let joined = words.join(" ").to_lowercase();
    let mut parts = joined.split_whitespace();
    let first = parts.next().unwrap_or_default();
    let second = parts.next().unwrap_or_default();
    (first.starts_with("кажд") && (second.starts_with("день") || second.starts_with("дня")))
        || joined.contains("ежедневн")
        || joined.contains("daily")
        || joined.contains("every day")
}

/// Что именно просят: время, «выкл» или ничего (показать текущее).
fn schedule_argument(words: &[&str]) -> Option<String> {
    if let Some(time) = words.iter().find(|word| parse_hour(word).is_some()) {
        return Some((*time).to_owned());
    }
    if words.join(" ").to_lowercase().contains("не надо") {
        return Some("выкл".into());
    }
    words
        .iter()
        .find(|word| is_off(word))
        .map(|word| (*word).to_owned())
}

/// Обработка разобранной команды `/stats`: готовит текст сводки или меняет
/// настройки ежедневной отправки. Второй элемент — были ли изменены настройки
/// (их нужно сохранить штатным способом, которым сохраняются настройки бота).
pub fn apply_stats_command(
    command: StatsCommand,
    settings: &mut Settings,
    phone: Option<&str>,
    now: u64,
) -> (String, bool) {
    match command {
        StatsCommand::Summary(period) => (summary_text(period, phone, now), false),
        StatsCommand::Schedule(argument) => {
            let argument = argument
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty());
            match settings.apply(argument) {
                Ok(message) => (message, argument.is_some()),
                Err(error) => (
                    format!("Не удалось изменить ежедневную сводку: {error}"),
                    false,
                ),
            }
        }
    }
}

/// Настройки ежедневной отправки: включена/выключена и час отправки.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Settings {
    pub enabled: bool,
    pub hour: String,
}

/// Час, на который включается ежедневная сводка по умолчанию.
pub const DEFAULT_HOUR: &str = "21:00";

impl Default for Settings {
    fn default() -> Self {
        Self {
            // Как в образце: сама итог дня не присылает, пока её не включили.
            enabled: false,
            hour: DEFAULT_HOUR.into(),
        }
    }
}

/// Час и минута из «ЧЧ:ММ» или «ЧЧ.ММ».
fn parse_hour(value: &str) -> Option<(u32, u32)> {
    let (hour, minute) = value.trim().split_once([':', '.'])?;
    if hour.is_empty()
        || hour.len() > 2
        || minute.len() != 2
        || !hour.chars().all(|character| character.is_ascii_digit())
        || !minute.chars().all(|character| character.is_ascii_digit())
    {
        return None;
    }
    let hour = hour.parse::<u32>().ok()?;
    let minute = minute.parse::<u32>().ok()?;
    (hour < 24 && minute < 60).then_some((hour, minute))
}

fn is_off(value: &str) -> bool {
    let value = value.trim().to_lowercase();
    value.starts_with("выкл")
        || value.starts_with("отключ")
        || matches!(
            value.as_str(),
            "off" | "стоп" | "нет" | "не надо" | "не нужно"
        )
}

impl Settings {
    pub fn validate(&self) -> Result<(), String> {
        if parse_hour(&self.hour).is_none() {
            return Err("Укажите час ежедневной сводки в формате ЧЧ:ММ".into());
        }
        Ok(())
    }

    /// Применить аргумент команды «/stats каждый день …». Без аргумента
    /// настройки не меняются — возвращается текущее состояние.
    pub fn apply(&mut self, argument: Option<&str>) -> Result<String, String> {
        match argument.map(str::trim).filter(|value| !value.is_empty()) {
            None => Ok(self.status()),
            Some(value) if is_off(value) => {
                self.enabled = false;
                Ok(format!(
                    "Ежедневная сводка отключена. Включить снова — /stats каждый день {DEFAULT_HOUR}"
                ))
            }
            Some(value) => {
                let (hour, minute) = parse_hour(value)
                    .ok_or("Укажите время ежедневной сводки в формате ЧЧ:ММ или «выкл»")?;
                self.hour = format!("{hour:02}:{minute:02}");
                self.enabled = true;
                Ok(format!(
                    "Ежедневная сводка включена в {}. Пришлю итог за вчерашние сутки.",
                    self.hour
                ))
            }
        }
    }

    /// Что настроено сейчас — ответ на команду без времени.
    pub fn status(&self) -> String {
        if self.enabled {
            format!(
                "Ежедневная сводка приходит в {}. Другое время — /stats каждый день 10:00, выключить — /stats каждый день выкл",
                self.hour
            )
        } else {
            format!("Ежедневная сводка выключена. Включить — /stats каждый день {DEFAULT_HOUR}")
        }
    }
}

/// Последний наступивший слот отправки в заданный час (сегодня или вчера).
pub fn latest_slot(now: u64, hour: &str) -> Option<u64> {
    let (hour, minute) = parse_hour(hour)?;
    let date = date_of(now)?;
    [Some(date), date.pred_opt()]
        .into_iter()
        .flatten()
        .filter_map(|day| day.and_hms_opt(hour, minute, 0))
        .filter_map(|naive| Local.from_local_datetime(&naive).earliest())
        .filter_map(|clock| u64::try_from(clock.timestamp()).ok())
        .filter(|slot| *slot <= now)
        .max()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivery {
    Disabled,
    NotDue,
    AlreadySent(u64),
    Sent(u64),
}

/// Отправить сводку, если ежедневная отправка включена и слот наступил.
/// Отправитель передаётся снаружи, поэтому Telegram в тестах не нужен.
pub fn deliver_due(
    settings: &Settings,
    now: u64,
    last_slot: &mut Option<u64>,
    build: impl FnOnce(u64) -> String,
    mut send: impl FnMut(String) -> Result<(), SendError>,
) -> Result<Delivery, SendError> {
    if !settings.enabled {
        return Ok(Delivery::Disabled);
    }
    let Some(slot) = latest_slot(now, &settings.hour) else {
        return Ok(Delivery::NotDue);
    };
    if last_slot.is_some_and(|last| last >= slot) {
        return Ok(Delivery::AlreadySent(slot));
    }
    let text = build(slot);
    send(text)?;
    *last_slot = Some(slot);
    Ok(Delivery::Sent(slot))
}

/// Сводка за вчера — то, что приходит ежедневно.
pub fn daily_text(phone: Option<&str>, now: u64) -> String {
    match collect_previous_day(phone, now) {
        Ok(summary) => format_summary(Period::Day, &summary),
        Err(error) => format!("📊 Сводка за сутки\nНе удалось собрать сводку: {error}"),
    }
}

/// Ежедневная отправка с готовым текстом за предыдущие сутки.
pub fn deliver_due_telegram(
    settings: &Settings,
    now: u64,
    last_slot: &mut Option<u64>,
    phone: Option<&str>,
    mut send: impl FnMut(String) -> Result<(), SendError>,
) -> Result<Delivery, SendError> {
    deliver_due(settings, now, last_slot, |_| daily_text(phone, now), &mut send)
}

/// Тонкая обёртка отправки в Telegram через уже настроенный Bot API.
pub fn send_to_telegram(
    client: &ureq::Agent,
    api: &str,
    chat: i64,
    thread: Option<i64>,
    text: String,
) -> Result<(), SendError> {
    crate::bot::send_reply_checked(
        client,
        api,
        chat,
        crate::bot::Reply {
            text,
            thread,
            buttons: Vec::new(),
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::feed::{Config as FeedConfig, Interests, Platform as FeedPlatform, Report};
    use crate::posting::{Mode, Plan, Platform as PostingPlatform, ResultInfo};
    use chrono::TimeZone;
    use std::cell::Cell;

    fn local(day: u32, hour: u32, minute: u32) -> u64 {
        Local
            .with_ymd_and_hms(2026, 12, day, hour, minute, 0)
            .single()
            .unwrap()
            .timestamp() as u64
    }

    fn job(mut value: serde_json::Value) -> Job {
        serde_json::from_value(value.take()).unwrap()
    }

    fn feed_job(phone: &str, at: u64, done_at: u64, report: Report, status: Status) -> Job {
        let mut job = job(serde_json::json!({
            "phone": phone,
            "model": "test",
            "path": "",
            "at": at,
            "status": status,
            "feed": {"platform":"tik_tok","minutes":30,"preferences":{},"lock_after":false,"vision":true}
        }));
        job.feed = Some(FeedConfig {
            platform: FeedPlatform::TikTok,
            minutes: 30,
            preferences: Interests::default(),
            lock_after: false,
            open_app: false,
            recover: false,
            vision: true,
            background: false,
        });
        job.feed_report = Some(report);
        job.result = Some(ResultInfo {
            at: done_at,
            text: "OK".into(),
        });
        job
    }

    fn report(seconds: u64, samples: u32, swipes: u32, relevant: u32, outcome: &str) -> Report {
        Report {
            samples,
            swipes,
            relevant,
            seconds,
            outcome: outcome.into(),
            vision_checks: 10,
            vision_misses: 1,
            vision_vetoes: 1,
            ..Report::default()
        }
    }

    fn publication_job(phone: &str, at: u64, platform: PostingPlatform, status: Status) -> Job {
        let mut job = job(serde_json::json!({
            "phone": phone,
            "model": "test",
            "path": "a.mp4",
            "at": at,
            "status": status
        }));
        job.publication = Some(Plan {
            platform,
            mode: Mode::Publish,
            fingerprint: "f".into(),
            size: 1,
            manual_start: false,
            telegram: None,
            telegram_request: None,
            cover: None,
        });
        job.result = Some(ResultInfo {
            at,
            text: "отправлено".into(),
        });
        job
    }

    fn frame(phone: &str, platform: FeedPlatform, at: u64, topic: Option<&str>) -> FrameStat {
        FrameStat {
            phone: phone.into(),
            platform,
            at,
            topic: topic.map(str::to_owned),
            pending: topic.is_none(),
            problem: None,
        }
    }

    #[test]
    fn period_bounds_follow_local_calendar_and_half_open_ranges() {
        let now = local(29, 13, 0);
        let day_start = local(29, 0, 0);
        let day_end = local(30, 0, 0);
        assert_eq!(Period::Day.bounds(now), (day_start, day_end));
        let next_monday = Local
            .with_ymd_and_hms(2027, 1, 4, 0, 0, 0)
            .single()
            .unwrap()
            .timestamp() as u64;
        assert_eq!(Period::Week.bounds(now), (local(28, 0, 0), next_monday));
        let new_year = Local
            .with_ymd_and_hms(2027, 1, 1, 0, 0, 0)
            .single()
            .unwrap()
            .timestamp() as u64;
        assert_eq!(Period::Month.bounds(now), (local(1, 0, 0), new_year));
        assert_eq!(Period::Day.previous_bounds(now), (local(28, 0, 0), day_start));
        let jobs = [feed_job(
            "phone",
            day_start,
            day_start,
            report(60, 2, 1, 1, "Завершено"),
            Status::Done,
        )];
        let inside = summarize(day_start, day_end, &jobs, &[], Some("phone"));
        assert_eq!(inside.sessions, 1);
        let at_end = day_end;
        let ended = [feed_job(
            "phone",
            at_end,
            at_end,
            report(60, 2, 1, 1, "Завершено"),
            Status::Done,
        )];
        let outside = summarize(day_start, day_end, &ended, &[], Some("phone"));
        assert_eq!(outside.sessions, 0);
        assert!(outside.is_empty());
        assert_eq!(
            format_summary(Period::Day, &outside),
            "За сутки событий нет."
        );
    }

    #[test]
    fn summarizes_sessions_publications_frames_and_failures_from_local_data() {
        let start = local(29, 0, 0);
        let end = local(30, 0, 0);
        let inside = local(29, 10, 0);
        let jobs = vec![
            feed_job(
                "phone",
                inside - 600,
                inside,
                report(600, 10, 2, 6, "Завершено"),
                Status::Done,
            ),
            feed_job(
                "phone",
                inside + 600,
                inside + 1800,
                report(1200, 30, 8, 15, "Не удалось распознать экран ленты"),
                Status::Failed,
            ),
            feed_job(
                "other",
                inside,
                inside,
                report(60, 5, 0, 5, "Завершено"),
                Status::Done,
            ),
            publication_job("phone", inside, PostingPlatform::TikTok, Status::Done),
            publication_job("phone", inside, PostingPlatform::TikTok, Status::Failed),
            publication_job("phone", inside, PostingPlatform::Shorts, Status::Waiting),
        ];
        let mut frames = vec![
            frame("phone", FeedPlatform::TikTok, inside, Some("Лепка вазы из глины")),
            frame("phone", FeedPlatform::TikTok, inside + 8, Some("Лепка вазы из глины")),
            frame("phone", FeedPlatform::TikTok, inside + 16, Some("Лепка вазы из глины")),
            frame("phone", FeedPlatform::TikTok, inside + 60, Some("Ремонт двигателя")),
            frame("phone", FeedPlatform::TikTok, inside + 200, None),
        ];
        frames[4].problem = Some("API недоступен".into());
        let summary = summarize(start, end, &jobs, &frames, Some("phone"));
        assert_eq!(summary.sessions, 2);
        assert_eq!(summary.session_seconds, 1800);
        assert_eq!(summary.median_session_seconds, Some(900.0));
        assert_eq!(summary.viewed, 40);
        assert_eq!(summary.skipped, 10);
        assert_eq!(summary.on_topic, 21);
        assert_eq!(summary.session_failures, 1);
        assert_eq!(summary.frames, 5);
        assert_eq!(summary.analyzed, 4);
        assert_eq!(summary.pending_frames, 1);
        assert_eq!(summary.failed_frames, 1);
        assert_eq!(summary.stuck.len(), 1);
        assert_eq!(summary.stuck[0].frames, 3);
        assert_eq!(summary.stuck[0].topic, "Лепка вазы из глины");
        assert_eq!(summary.median_view_seconds, Some(8.0));
        assert_eq!(summary.skip_share, Some(0.25));
        assert_eq!(summary.model_total, 2 * 12 + 5);
        assert_eq!(summary.model_failures, 2 * 2 + 1);
        assert_eq!(summary.publications.len(), 2);
        let tiktok = summary
            .publications
            .iter()
            .find(|item| item.platform == "TikTok")
            .unwrap();
        assert_eq!((tiktok.done, tiktok.failed), (1, 1));
        let shorts = summary
            .publications
            .iter()
            .find(|item| item.platform == "YouTube Shorts")
            .unwrap();
        assert_eq!(shorts.pending, 1);
        assert_eq!(summary.publication_done, 1);
        assert_eq!(summary.publication_failed, 1);
    }

    #[test]
    fn formats_report_and_skips_empty_period() {
        let start = local(29, 0, 0);
        let end = local(30, 0, 0);
        let inside = local(29, 12, 0);
        let jobs = vec![feed_job(
            "phone",
            inside - 600,
            inside,
            report(600, 20, 5, 10, "Завершено"),
            Status::Done,
        )];
        let frames = vec![
            frame("phone", FeedPlatform::TikTok, inside, Some("Лепка вазы из глины")),
            frame("phone", FeedPlatform::TikTok, inside + 10, Some("Лепка вазы из глины")),
            frame("phone", FeedPlatform::TikTok, inside + 20, Some("Лепка вазы из глины")),
            frame("phone", FeedPlatform::TikTok, inside + 30, None),
        ];
        let summary = summarize(start, end, &jobs, &frames, Some("phone"));
        let text = format_summary(Period::Day, &summary);
        assert!(text.starts_with("📊 Сводка за сутки"), "{text}");
        assert!(text.contains("Сессии ленты: 1 · всего 10 мин"), "{text}");
        assert!(text.contains("Роликов просмотрено: 20, пропущено: 5, по теме: 10 (50%)"), "{text}");
        assert!(text.contains("Разбор ленты: кадров 4, разобрано 3 (75%), ждут разбора 1"), "{text}");
        assert!(text.contains("Публикаций не было."), "{text}");
        assert!(text.contains("Застревания: 1 (например, 3 кадров подряд «Лепка вазы из глины»)."), "{text}");
        assert!(text.contains("Ролик обычно держится на экране 10,0 с"), "{text}");
        assert!(text.contains("Пропускается 25% роликов (5 из 20)."), "{text}");
        assert!(text.contains("Модель ошибается в 13% случаев (2 из 16 обращений)."), "{text}");
        let empty = summarize(start, end, &[], &[], None);
        assert_eq!(format_summary(Period::Week, &empty), "За неделю событий нет.");
    }

    #[test]
    fn parses_stats_periods_and_daily_schedule_commands() {
        assert_eq!(
            parse_stats_command("/stats", "phonehubbot"),
            Some(StatsCommand::Summary(Period::Day))
        );
        assert_eq!(
            parse_stats_command("/stats неделя", "phonehubbot"),
            Some(StatsCommand::Summary(Period::Week))
        );
        assert_eq!(
            parse_stats_command("/stats@PhoneHubBot месяц", "phonehubbot"),
            Some(StatsCommand::Summary(Period::Month))
        );
        assert_eq!(
            parse_stats_command("/stats каждый день 10:00", "phonehubbot"),
            Some(StatsCommand::Schedule(Some("10:00".into())))
        );
        assert_eq!(
            parse_stats_command("/stats каждый день выкл", "phonehubbot"),
            Some(StatsCommand::Schedule(Some("выкл".into())))
        );
        assert_eq!(
            parse_stats_command("/stats каждый день", "phonehubbot"),
            Some(StatsCommand::Schedule(None))
        );
        assert_eq!(parse_stats_command("/stats xyz", "phonehubbot"), None);
        assert_eq!(parse_stats_command("/stats@other неделя", "phonehubbot"), None);
        let mut schedule = Settings::default();
        let (message, changed) = apply_stats_command(
            StatsCommand::Schedule(Some("выкл".into())),
            &mut schedule,
            Some("phone"),
            local(29, 12, 0),
        );
        assert!(changed);
        assert!(!schedule.enabled);
        assert!(message.contains("отключена"));
    }

    #[test]
    fn daily_delivery_can_be_disabled_and_runs_once_per_slot() {
        let due = local(29, 21, 5);
        let before = local(29, 12, 0);
        assert!(!Settings::default().enabled);
        let mut settings = Settings {
            enabled: true,
            hour: DEFAULT_HOUR.into(),
        };
        assert!(settings.validate().is_ok());
        let mut sent = Vec::new();
        let mut last = None;
        let delivery = deliver_due(
            &settings,
            due,
            &mut last,
            |slot| format!("слот {slot}"),
            |text| {
                sent.push(text);
                Ok(())
            },
        )
        .unwrap();
        let slot = latest_slot(due, &settings.hour).unwrap();
        assert_eq!(delivery, Delivery::Sent(slot));
        assert_eq!(last, Some(slot));
        assert_eq!(sent.len(), 1);
        let second = deliver_due(
            &settings,
            due + 60,
            &mut last,
            |slot| format!("слот {slot}"),
            |_| panic!("повторная отправка не нужна"),
        )
        .unwrap();
        assert_eq!(second, Delivery::AlreadySent(slot));
        let next_day = deliver_due(
            &settings,
            local(30, 21, 1),
            &mut last,
            |slot| format!("слот {slot}"),
            |text| {
                sent.push(text);
                Ok(())
            },
        )
        .unwrap();
        assert!(matches!(next_day, Delivery::Sent(_)));
        assert_eq!(sent.len(), 2);

        let message = settings.apply(Some("выкл")).unwrap();
        assert!(!settings.enabled);
        assert!(message.contains("отключена"));
        let called = Cell::new(false);
        let disabled = deliver_due_telegram(
            &settings,
            local(31, 21, 5),
            &mut last,
            Some("phone"),
            |_| {
                called.set(true);
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(disabled, Delivery::Disabled);
        assert!(!called.get());

        let enabled = settings.apply(Some("10:30")).unwrap();
        assert!(settings.enabled);
        assert_eq!(settings.hour, "10:30");
        assert!(enabled.contains("10:30"));
        assert!(settings.apply(Some("25:00")).is_err());
        assert!(settings.apply(None).unwrap().contains("10:30"));
        assert_eq!(latest_slot(before, "21:00"), Some(local(28, 21, 0)));
    }

    #[test]
    fn schedule_command_accepts_daily_words_and_reports_status_without_changes() {
        assert_eq!(
            parse_stats_command("/stats каждого дня 9.30", "phonehubbot"),
            Some(StatsCommand::Schedule(Some("9.30".into())))
        );
        assert_eq!(
            parse_stats_command("/stats ежедневно 08:15", "phonehubbot"),
            Some(StatsCommand::Schedule(Some("08:15".into())))
        );
        assert_eq!(
            parse_stats_command("/stats daily off", "phonehubbot"),
            Some(StatsCommand::Schedule(Some("off".into())))
        );
        assert_eq!(
            parse_stats_command("/stats каждый день не надо", "phonehubbot"),
            Some(StatsCommand::Schedule(Some("выкл".into())))
        );
        assert_eq!(parse_stats_command("/stats выкл", "phonehubbot"), None);
        assert_eq!(parse_stats_command("/stats 1", "phonehubbot"), None);
        let mut settings = Settings {
            enabled: false,
            hour: "07:45".into(),
        };
        let (message, changed) = apply_stats_command(
            StatsCommand::Schedule(None),
            &mut settings,
            None,
            local(29, 12, 0),
        );
        assert!(!changed);
        assert!(!settings.enabled);
        assert_eq!(settings.hour, "07:45");
        assert!(message.contains("выключена"), "{message}");
        let (message, changed) = apply_stats_command(
            StatsCommand::Schedule(Some("9.30".into())),
            &mut settings,
            None,
            local(29, 12, 0),
        );
        assert!(changed);
        assert!(settings.enabled);
        assert_eq!(settings.hour, "09:30");
        assert!(message.contains("09:30"), "{message}");
        assert!(settings.validate().is_ok());
        assert_eq!(parse_hour("25:00"), None);
        assert_eq!(parse_hour("10:0"), None);
        assert_eq!(parse_hour("9:30"), Some((9, 30)));
    }
}
