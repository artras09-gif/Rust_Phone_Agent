use crate::feed::Rng;
use crate::jobs::{Job, Status};
use chrono::{
    DateTime, Datelike, Duration, Local, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Utc,
    Weekday,
};
use serde::{Deserialize, Serialize};
use std::io;

pub const DAYS: &[&str] = &["Пн", "Вт", "Ср", "Чт", "Пт", "Сб", "Вс"];
pub const RUN_WINDOW_SECONDS: u64 = 1800;

const PLAN_OVERHEAD_SECONDS: u64 = 40;
const PLAN_MIX_MIN_CHUNK_MINUTES: f64 = 6.0;
const PLAN_MIX_MAX_CHUNKS: usize = 3;
const PLAN_MIX_GAP_SECONDS: (u64, u64) = (10, 60);
pub const PLAN_RULE_FLAG: u64 = 1 << 63;

#[derive(Clone, Serialize, Deserialize)]
pub struct Rule {
    pub id: u64,
    pub name: String,
    pub days: [bool; 7],
    pub time: String,
    pub enabled: bool,
    pub created: u64,
    pub template: Job,
}

pub fn load() -> io::Result<Vec<Rule>> {
    crate::prefs::read("calendar.json")
}
pub fn save(rules: &[Rule]) -> io::Result<()> {
    crate::prefs::write("calendar.json", &rules)
}

pub fn parse_time(text: &str) -> Result<NaiveTime, String> {
    NaiveTime::parse_from_str(text.trim(), "%H:%M")
        .map_err(|_| "Укажите время в формате ЧЧ:ММ".into())
}

fn active_on(days: &[bool; 7], day: Weekday) -> bool {
    days[day.num_days_from_monday() as usize]
}

fn scheduled<T: TimeZone>(zone: &T, date: NaiveDateTime) -> Option<u64> {
    u64::try_from(zone.from_local_datetime(&date).single()?.timestamp()).ok()
}

fn eligible<T: TimeZone>(rule: &Rule, now: DateTime<T>) -> Option<u64> {
    let time = parse_time(&rule.time).ok()?;
    let timestamp = u64::try_from(now.timestamp()).ok()?;
    for days_ago in 0..=1 {
        let date = now
            .date_naive()
            .checked_sub_signed(Duration::days(days_ago))?;
        if !active_on(&rule.days, date.weekday()) {
            continue;
        }
        let Some(at) = scheduled(&now.timezone(), date.and_time(time)) else {
            continue;
        };
        if at <= timestamp && timestamp - at <= RUN_WINDOW_SECONDS && at >= rule.created {
            return Some(at);
        }
    }
    None
}

pub fn next(rule: &Rule, now: DateTime<Local>) -> Option<u64> {
    let time = parse_time(&rule.time).ok()?;
    let now_unix = u64::try_from(now.timestamp()).ok()?;
    (0..=7).find_map(|day| {
        let date = now.date_naive().checked_add_signed(Duration::days(day))?;
        if !active_on(&rule.days, date.weekday()) {
            return None;
        }
        scheduled(&Local, date.and_time(time)).filter(|at| *at > now_unix)
    })
}

pub fn queue_due(
    rules: &[Rule],
    jobs: &mut Vec<Job>,
    timestamp: u64,
    routes: &std::collections::BTreeMap<crate::posting::Platform, String>,
) -> usize {
    let now = DateTime::<Utc>::from_timestamp(i64::try_from(timestamp).unwrap_or(i64::MAX), 0);
    let Some(now) = now.map(|time| time.with_timezone(&Local)) else {
        return 0;
    };
    let mut count = 0;
    for rule in rules.iter().filter(|rule| rule.enabled) {
        let Some(at) = eligible(rule, now) else {
            continue;
        };
        if jobs
            .iter()
            .any(|job| job.rule_id == Some(rule.id) && job.at == at)
        {
            continue;
        }
        let mut job = rule.template.clone();
        job.at = at;
        job.status = Status::Waiting;
        job.feed_report = None;
        job.result = None;
        job.snapshot = None;
        job.repeat_minutes = 0;
        job.rule_id = Some(rule.id);
        if let Some(plan) = job
            .publication
            .as_ref()
            .filter(|plan| plan.mode == crate::posting::Mode::Check)
        {
            match crate::posting::load_check_route(routes, plan.platform) {
                Ok(route) => job.scenario = Some(route),
                Err(text) => {
                    job.status = Status::Failed;
                    job.result = Some(crate::posting::ResultInfo {
                        at: timestamp,
                        text,
                    });
                }
            }
        }
        jobs.push(job);
        count += 1;
    }
    count
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct PlanRule {
    pub id: u64,
    pub name: String,
    pub days: [bool; 7],
    pub window: String,
    pub minutes_min: f64,
    pub minutes_max: f64,
    pub enabled: bool,
    pub created: u64,
    pub template: Option<Job>,
}

impl Default for PlanRule {
    fn default() -> Self {
        Self {
            id: 0,
            name: String::new(),
            days: [true; 7],
            window: "21:00-22:00".into(),
            minutes_min: 20.0,
            minutes_max: 40.0,
            enabled: true,
            created: 0,
            template: None,
        }
    }
}

impl PlanRule {
    pub fn duration_seconds(&self) -> Option<(f64, f64)> {
        if self.minutes_min > 0.0 && self.minutes_max >= self.minutes_min {
            Some((self.minutes_min * 60.0, self.minutes_max * 60.0))
        } else {
            None
        }
    }

    #[allow(dead_code)]
    pub fn window_spec(&self) -> Option<(u32, u32)> {
        parse_window(&self.window).ok()
    }
}

#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq)]
pub struct PlannedSlot {
    pub rule_id: u64,
    pub rule_index: usize,
    pub name: String,
    pub at: u64,
    pub offset: u64,
    pub seconds: u64,
}

#[allow(dead_code)]
pub fn plan_load() -> io::Result<Vec<PlanRule>> {
    crate::prefs::read("plan.json")
}

#[allow(dead_code)]
pub fn plan_save(rules: &[PlanRule]) -> io::Result<()> {
    crate::prefs::write("plan.json", &rules)
}

#[allow(dead_code)]
fn day_index(name: &str) -> Option<usize> {
    match name {
        "пн" | "mon" => Some(0),
        "вт" | "tue" => Some(1),
        "ср" | "wed" => Some(2),
        "чт" | "thu" => Some(3),
        "пт" | "fri" => Some(4),
        "сб" | "sat" => Some(5),
        "вс" | "sun" => Some(6),
        _ => None,
    }
}

#[allow(dead_code)]
pub fn parse_days(text: &str) -> Result<[bool; 7], String> {
    let text = text.trim().to_lowercase().replace(' ', "");
    let mut days = [false; 7];
    if matches!(
        text.as_str(),
        "каждыйдень" | "ежедневно" | "все" | "*" | "daily" | "everyday"
    ) {
        return Ok([true; 7]);
    }
    if matches!(text.as_str(), "будни" | "рабочие" | "weekdays") {
        days[..5].fill(true);
        return Ok(days);
    }
    if matches!(text.as_str(), "выходные" | "weekend") {
        days[5] = true;
        days[6] = true;
        return Ok(days);
    }
    for part in text.split(',') {
        if part.is_empty() {
            continue;
        }
        if let Some((a, b)) = part.split_once('-') {
            let (Some(a), Some(b)) = (day_index(a), day_index(b)) else {
                return Err(format!("не понял дни «{part}»"));
            };
            let end = if b >= a { b } else { b + 7 };
            for day in a..=end {
                days[day % 7] = true;
            }
        } else {
            let Some(index) = day_index(part) else {
                return Err(format!("не понял день «{part}»"));
            };
            days[index] = true;
        }
    }
    if !days.iter().any(|day| *day) {
        return Err("дни не заданы".into());
    }
    Ok(days)
}

#[allow(dead_code)]
pub fn days_text(days: &[bool; 7]) -> String {
    if days.iter().all(|day| *day) {
        return "каждый день".into();
    }
    if days[..5].iter().all(|day| *day) && !days[5] && !days[6] {
        return "будни".into();
    }
    if !days[..5].iter().any(|day| *day) && days[5] && days[6] {
        return "выходные".into();
    }
    let names = ["пн", "вт", "ср", "чт", "пт", "сб", "вс"];
    (0..7)
        .filter(|index| days[*index])
        .map(|index| names[index])
        .collect::<Vec<_>>()
        .join(",")
}

fn parse_clock(text: &str) -> Result<u32, String> {
    let (hours, minutes) = text
        .split_once(':')
        .ok_or_else(|| format!("не понял время «{text}», нужно ЧЧ:ММ"))?;
    let hours: u32 = hours
        .parse()
        .map_err(|_| format!("не понял время «{text}», нужно ЧЧ:ММ"))?;
    let minutes: u32 = minutes
        .parse()
        .map_err(|_| format!("не понял время «{text}», нужно ЧЧ:ММ"))?;
    if hours >= 24 || minutes >= 60 {
        return Err(format!("такого времени не бывает: «{text}»"));
    }
    Ok(hours * 60 + minutes)
}

pub fn parse_window(text: &str) -> Result<(u32, u32), String> {
    let text = text.trim().replace(' ', "");
    let (start_text, end_text) = match text.split_once('-') {
        Some((start, end)) => (start, Some(end)),
        None => (text.as_str(), None),
    };
    let start = parse_clock(start_text)?;
    let end = match end_text {
        Some(value) => parse_clock(value)?,
        None => start,
    };
    let span = (end + 24 * 60 - start) % (24 * 60);
    Ok((start, span))
}

fn number_value(value: &serde_json::Value) -> Option<f64> {
    match value {
        serde_json::Value::Number(number) => number.as_f64(),
        serde_json::Value::String(text) => text.trim().replace(',', ".").parse().ok(),
        _ => None,
    }
}

fn parse_minute_number(text: &str) -> Result<f64, String> {
    text.trim()
        .replace(',', ".")
        .parse::<f64>()
        .map_err(|_| format!("не понял минуты «{text}»"))
}

#[allow(dead_code)]
pub fn parse_minutes(value: &serde_json::Value) -> Result<(f64, f64), String> {
    let (low, high) = match value {
        serde_json::Value::Array(items) if items.len() == 2 => {
            let low = number_value(&items[0])
                .ok_or_else(|| "не понял минуты «от»".to_string())?;
            let high = number_value(&items[1])
                .ok_or_else(|| "не понял минуты «до»".to_string())?;
            (low, high)
        }
        serde_json::Value::String(text) => {
            let text = text.trim().replace(' ', "");
            match text.split_once('-') {
                Some((a, b)) => (parse_minute_number(a)?, parse_minute_number(b)?),
                None => {
                    let value = parse_minute_number(&text)?;
                    (value, value)
                }
            }
        }
        other => {
            let value = number_value(other)
                .ok_or_else(|| format!("не понял минуты «{other}»"))?;
            (value, value)
        }
    };
    if low <= 0.0 || high < low {
        return Err("минут: должно быть больше нуля, и «от» не больше «до»".into());
    }
    Ok((low, high))
}

/// Характеры телефонов: телефон → склонность к длительности сессий.
pub type Biases = std::collections::BTreeMap<String, crate::personality::SessionBias>;

struct PlanEntry<'a> {
    index: usize,
    start: u32,
    span: u32,
    low: f64,
    high: f64,
    id: u64,
    name: &'a str,
    bias: crate::personality::SessionBias,
}

/// Длительность сессии: усечённая экспонента внутри диапазона правила.
/// Среднее задаёт характер телефона, в выходные сессии длиннее.
fn session_seconds(
    rng: &mut Rng,
    low: f64,
    high: f64,
    bias: crate::personality::SessionBias,
    weekend: bool,
) -> f64 {
    if !low.is_finite() || !high.is_finite() || low <= 0.0 || high <= low {
        return low.max(0.0);
    }
    let mut mean = low + (high - low) * bias.share();
    if weekend {
        mean *= 1.25;
    }
    let mean = mean.clamp(low, high);
    let a = (-low / mean).exp();
    let b = (-high / mean).exp();
    let u = rng.unit();
    let value = -mean * (a - u * (a - b)).ln();
    if value.is_finite() {
        value.clamp(low, high)
    } else {
        mean
    }
}

struct RawSlot {
    offset: f64,
    seconds: f64,
    index: usize,
    rule_id: u64,
    name: String,
}

fn split_pieces(seconds: f64, rng: &mut Rng) -> Vec<f64> {
    let least = PLAN_MIX_MIN_CHUNK_MINUTES * 60.0;
    let most = ((seconds / least) as usize).clamp(1, PLAN_MIX_MAX_CHUNKS);
    let count = rng.integer(1, most as u64) as usize;
    let weights: Vec<f64> = (0..count).map(|_| rng.unit() + 0.3).collect();
    let total: f64 = weights.iter().sum();
    let rest = seconds - least * count as f64;
    weights
        .into_iter()
        .map(|weight| least + rest * weight / total.max(f64::EPSILON))
        .collect()
}

fn interleave_parts(parts: Vec<(usize, f64)>, rng: &mut Rng) -> Vec<(usize, f64)> {
    let mut pools: std::collections::BTreeMap<usize, Vec<f64>> =
        std::collections::BTreeMap::new();
    for (index, seconds) in parts {
        pools.entry(index).or_default().push(seconds);
    }
    let keys: Vec<usize> = pools.keys().copied().collect();
    let mut order: Vec<(usize, f64)> = Vec::new();
    let mut last: Option<usize> = None;
    loop {
        let left: Vec<usize> = keys
            .iter()
            .copied()
            .filter(|key| pools.get(key).is_some_and(|pool| !pool.is_empty()))
            .collect();
        if left.is_empty() {
            break;
        }
        let preferred: Vec<usize> = left
            .iter()
            .copied()
            .filter(|key| Some(*key) != last)
            .collect();
        let candidates = if preferred.is_empty() {
            &left
        } else {
            &preferred
        };
        let total: u64 = candidates
            .iter()
            .map(|key| pools[key].len() as u64)
            .sum();
        let mut roll = rng.integer(1, total.max(1));
        let mut chosen = candidates[0];
        for &key in candidates {
            let weight = pools[&key].len() as u64;
            if roll <= weight {
                chosen = key;
                break;
            }
            roll -= weight;
        }
        let pool = pools.get_mut(&chosen).expect("chosen pool exists");
        let position = rng.integer(0, pool.len().saturating_sub(1) as u64) as usize;
        let seconds = pool.remove(position);
        if let Some(last_slot) = order.last_mut() {
            if last_slot.0 == chosen {
                last_slot.1 += seconds;
            } else {
                order.push((chosen, seconds));
            }
        } else {
            order.push((chosen, seconds));
        }
        last = Some(chosen);
    }
    order
}

fn mix_group(entries: &[&PlanEntry<'_>], rng: &mut Rng, weekend: bool) -> Vec<RawSlot> {
    let first = entries.iter().map(|entry| entry.start).min().unwrap_or(0);
    let last_end = entries
        .iter()
        .map(|entry| entry.start + entry.span)
        .max()
        .unwrap_or(first);
    let span_sec = f64::from(last_end.saturating_sub(first)) * 60.0;
    let mut want: Vec<(usize, f64)> = entries
        .iter()
        .map(|entry| {
            (
                entry.index,
                session_seconds(rng, entry.low, entry.high, entry.bias, weekend),
            )
        })
        .collect();
    let total: f64 = want.iter().map(|(_, seconds)| *seconds).sum();
    if span_sec > 0.0 && total > span_sec {
        let squeeze = span_sec / total;
        for item in &mut want {
            item.1 *= squeeze;
        }
    }
    let mut parts: Vec<(usize, f64)> = Vec::new();
    for (index, seconds) in want {
        for piece in split_pieces(seconds, rng) {
            parts.push((index, piece));
        }
    }
    let mut order = interleave_parts(parts, rng);
    let gaps: Vec<f64> = (1..order.len())
        .map(|_| {
            rng.range(
                PLAN_MIX_GAP_SECONDS.0 as f64,
                PLAN_MIX_GAP_SECONDS.1 as f64,
            )
        })
        .collect();
    let breath = PLAN_OVERHEAD_SECONDS as f64 * order.len() as f64;
    let extra = gaps.iter().sum::<f64>() + breath;
    let sum_secs: f64 = order.iter().map(|(_, seconds)| *seconds).sum();
    if span_sec > 0.0 && sum_secs + extra > span_sec {
        let k = ((span_sec - extra) / sum_secs.max(1.0)).max(0.05);
        for item in &mut order {
            item.1 *= k;
        }
    }
    let busy: f64 = order.iter().map(|(_, seconds)| *seconds).sum::<f64>() + extra;
    let room = (span_sec - busy).max(0.0);
    let mut when = (f64::from(first) * 60.0 + rng.range(0.0, room)) % 86400.0;
    let mut out = Vec::new();
    for (n, (index, seconds)) in order.into_iter().enumerate() {
        let entry = entries
            .iter()
            .find(|entry| entry.index == index)
            .expect("entry exists");
        out.push(RawSlot {
            offset: when,
            seconds,
            index,
            rule_id: entry.id,
            name: entry.name.to_string(),
        });
        when += seconds + gaps.get(n).copied().unwrap_or(0.0);
    }
    out
}

fn local_epoch(day: NaiveDate, offset_seconds: f64) -> Option<u64> {
    if !offset_seconds.is_finite() {
        return None;
    }
    let base = day.and_hms_opt(0, 0, 0)?;
    let shifted = base.checked_add_signed(Duration::seconds(offset_seconds.floor() as i64))?;
    let local = Local
        .from_local_datetime(&shifted)
        .single()
        .or_else(|| Local.from_local_datetime(&shifted).earliest())?;
    u64::try_from(local.timestamp()).ok()
}

fn day_seed(day: NaiveDate) -> u64 {
    (day.num_days_from_ce() as i64 as u64)
        .wrapping_mul(0xBF58_476D_1CE4_E5B9)
        ^ 0x94D0_49BB_1331_11EB
}

pub fn day_plan(day: NaiveDate, rules: &[PlanRule]) -> Vec<PlannedSlot> {
    day_plan_with(day, rules, &Biases::new())
}

/// План дня с учётом характеров телефонов.
pub fn day_plan_with(day: NaiveDate, rules: &[PlanRule], biases: &Biases) -> Vec<PlannedSlot> {
    let mut rng = Rng::new(day_seed(day));
    plan_for_date_with(day, rules, &mut rng, biases)
}

#[allow(dead_code)]
pub fn plan_for_date(
    day: NaiveDate,
    rules: &[PlanRule],
    rng: &mut Rng,
) -> Vec<PlannedSlot> {
    plan_for_date_with(day, rules, rng, &Biases::new())
}

pub fn plan_for_date_with(
    day: NaiveDate,
    rules: &[PlanRule],
    rng: &mut Rng,
    biases: &Biases,
) -> Vec<PlannedSlot> {
    let weekend = matches!(day.weekday(), Weekday::Sat | Weekday::Sun);
    let mut entries: Vec<PlanEntry<'_>> = Vec::new();
    for (index, rule) in rules.iter().enumerate() {
        if !rule.enabled || !active_on(&rule.days, day.weekday()) {
            continue;
        }
        let Some((start, span)) = parse_window(&rule.window).ok() else {
            continue;
        };
        let Some((low, high)) = rule.duration_seconds() else {
            continue;
        };
        let phone = rule.template.as_ref().map(|job| job.phone.as_str());
        entries.push(PlanEntry {
            index,
            start,
            span,
            low,
            high,
            id: rule.id,
            name: &rule.name,
            bias: phone
                .and_then(|phone| biases.get(phone))
                .copied()
                .unwrap_or(crate::personality::SessionBias::Medium),
        });
    }
    entries.sort_by_key(|entry| entry.start);
    let mut groups: Vec<(Vec<&PlanEntry<'_>>, u32)> = Vec::new();
    for entry in &entries {
        if let Some(last) = groups.last_mut() {
            if entry.start <= last.1 {
                last.0.push(entry);
                last.1 = last.1.max(entry.start + entry.span);
                continue;
            }
        }
        groups.push((vec![entry], entry.start + entry.span));
    }
    let mut raw: Vec<RawSlot> = Vec::new();
    for (group, _) in groups {
        if group.len() > 1 {
            raw.extend(mix_group(&group, rng, weekend));
            continue;
        }
        let entry = group[0];
        let duration = session_seconds(rng, entry.low, entry.high, entry.bias, weekend);
        let span_sec = f64::from(entry.span) * 60.0;
        let room = (span_sec - (duration + PLAN_OVERHEAD_SECONDS as f64)).max(0.0);
        let offset = (f64::from(entry.start) * 60.0 + rng.range(0.0, room)) % 86400.0;
        raw.push(RawSlot {
            offset,
            seconds: duration,
            index: entry.index,
            rule_id: entry.id,
            name: entry.name.to_string(),
        });
    }
    let mut slots: Vec<PlannedSlot> = raw
        .into_iter()
        .filter_map(|item| {
            let at = local_epoch(day, item.offset)?;
            Some(PlannedSlot {
                rule_id: item.rule_id,
                rule_index: item.index,
                name: item.name,
                at,
                offset: item.offset.floor().max(0.0) as u64,
                seconds: item.seconds.round().max(0.0) as u64,
            })
        })
        .collect();
    slots.sort_by_key(|slot| (slot.offset, slot.rule_index));
    slots
}

#[allow(dead_code)]
pub fn queue_due_plan(
    plan: &[PlanRule],
    jobs: &mut Vec<Job>,
    timestamp: u64,
    routes: &std::collections::BTreeMap<crate::posting::Platform, String>,
) -> usize {
    queue_due_plan_with(plan, jobs, timestamp, routes, &Biases::new())
}

pub fn queue_due_plan_with(
    plan: &[PlanRule],
    jobs: &mut Vec<Job>,
    timestamp: u64,
    routes: &std::collections::BTreeMap<crate::posting::Platform, String>,
    biases: &Biases,
) -> usize {
    let Some(local) = Utc
        .timestamp_opt(i64::try_from(timestamp).unwrap_or(i64::MAX), 0)
        .single()
        .map(|time| time.with_timezone(&Local))
    else {
        return 0;
    };
    let slots = day_plan_with(local.date_naive(), plan, biases);
    let mut count = 0;
    for slot in slots {
        let Some(rule) = plan.get(slot.rule_index) else {
            continue;
        };
        if slot.at > timestamp || timestamp - slot.at > RUN_WINDOW_SECONDS {
            continue;
        }
        if slot.at < rule.created {
            continue;
        }
        let Some(template) = &rule.template else {
            continue;
        };
        let rule_key = (rule.id & !PLAN_RULE_FLAG) | PLAN_RULE_FLAG;
        if jobs
            .iter()
            .any(|job| job.rule_id == Some(rule_key) && job.at == slot.at)
        {
            continue;
        }
        let mut job = template.clone();
        job.at = slot.at;
        job.status = Status::Waiting;
        job.feed_report = None;
        job.result = None;
        job.snapshot = None;
        job.repeat_minutes = 0;
        job.rule_id = Some(rule_key);
        if let Some(feed) = &mut job.feed {
            let minutes = ((slot.seconds as f64) / 60.0).round().max(1.0) as u32;
            feed.minutes = minutes.clamp(1, 240);
        }
        if let Some(check) = job
            .publication
            .as_ref()
            .filter(|plan| plan.mode == crate::posting::Mode::Check)
        {
            match crate::posting::load_check_route(routes, check.platform) {
                Ok(route) => job.scenario = Some(route),
                Err(text) => {
                    job.status = Status::Failed;
                    job.result = Some(crate::posting::ResultInfo { at: timestamp, text });
                }
            }
        }
        jobs.push(job);
        count += 1;
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;
    fn rule() -> Rule {
        Rule {
            id: 12,
            name: "Test".into(),
            days: [true; 7],
            time: "23:55".into(),
            enabled: true,
            created: 0,
            template: Job {
                phone: "test".into(),
                model: "test".into(),
                path: "video.mp4".into(),
                at: 0,
                status: Status::Waiting,
                scenario: None,
                caption: String::new(),
                repeat_minutes: 0,
                rule_id: None,
                feed: None,
                feed_report: None,
                publication: None,
                result: None,
                analytics: None,
                snapshot: None,
            },
        }
    }
    #[test]
    fn schedule_at_midnight_checks_previous_day() {
        let now = Utc.with_ymd_and_hms(2026, 1, 6, 0, 7, 0).unwrap();
        let event = eligible(&rule(), now).unwrap();
        assert_eq!(
            event,
            Utc.with_ymd_and_hms(2026, 1, 5, 23, 55, 0)
                .unwrap()
                .timestamp() as u64
        );
    }
    #[test]
    fn expired_and_predating_creation_are_ignored() {
        let now = Utc.with_ymd_and_hms(2026, 1, 6, 0, 40, 0).unwrap();
        assert!(eligible(&rule(), now).is_none());
        let near = Utc.with_ymd_and_hms(2026, 1, 6, 0, 2, 0).unwrap();
        let mut newer = rule();
        newer.created = near.timestamp() as u64;
        assert!(eligible(&newer, near).is_none());
    }
    #[test]
    fn queue_stores_only_one_copy_per_occurrence() {
        let now = Local::now();
        let mut current = rule();
        current.time = now.format("%H:%M").to_string();
        let mut queue = Vec::new();
        assert_eq!(
            queue_due(
                std::slice::from_ref(&current),
                &mut queue,
                now.timestamp() as u64,
                &Default::default(),
            ),
            1
        );
        assert_eq!(
            queue_due(
                &[current],
                &mut queue,
                now.timestamp() as u64,
                &Default::default()
            ),
            0
        );
        assert_eq!(queue[0].rule_id, Some(12));
    }

    #[test]
    fn scheduled_check_uses_assigned_route_and_records_invalid_revision() {
        use crate::posting::{self, Platform};
        let now = Local::now();
        let mut current = rule();
        current.time = now.format("%H:%M").to_string();
        current.template.publication = Some(posting::check_plan(Platform::Shorts));
        current.template.path.clear();
        let mut queue = Vec::new();
        let routes = [(Platform::Shorts, Platform::Shorts.phoneagent().to_owned())].into();
        let timestamp = now.timestamp() as u64;
        assert_eq!(
            queue_due(&[current.clone()], &mut queue, timestamp, &routes),
            1
        );
        assert!(posting::is_check(&queue[0]));
        assert!(queue[0].path.is_empty());
        assert_eq!(
            queue[0].scenario.as_ref().unwrap().name,
            crate::scenario::load_ref(Platform::Shorts.phoneagent())
                .unwrap()
                .name
        );
        assert_eq!(
            queue_due(&[current.clone()], &mut queue, timestamp, &routes),
            0
        );

        current.id += 1;
        let invalid = [(Platform::Shorts, "@selftest".to_owned())].into();
        assert_eq!(queue_due(&[current], &mut queue, timestamp, &invalid), 1);
        assert!(queue[1].status == Status::Failed);
        assert!(queue[1].result.is_some());
    }

    #[test]
    fn session_seconds_stay_in_range_and_follow_bias_and_weekend() {
        use crate::personality::SessionBias;
        let (low, high) = (20.0 * 60.0, 40.0 * 60.0);
        let average = |bias: SessionBias, weekend: bool| {
            let mut rng = Rng::new(77);
            let mut sum = 0.0;
            for _ in 0..400 {
                let value = session_seconds(&mut rng, low, high, bias, weekend);
                assert!(value >= low && value <= high);
                sum += value;
            }
            sum / 400.0
        };
        let short = average(SessionBias::Short, false);
        let medium = average(SessionBias::Medium, false);
        let long = average(SessionBias::Long, false);
        assert!(short < medium && medium < long);
        assert!(average(SessionBias::Medium, true) > medium);
    }

    #[test]
    fn day_plan_without_profiles_matches_day_plan_with_profiles() {
        let rules = vec![PlanRule::default()];
        let day = NaiveDate::from_ymd_opt(2026, 3, 4).unwrap();
        assert_eq!(
            day_plan(day, &rules),
            day_plan_with(day, &rules, &Biases::new())
        );
    }

    #[test]
    fn plan_days_parse_ranges_aliases_and_wrap() {
        let weekdays = parse_days("пн-пт").unwrap();
        assert_eq!(weekdays, [true, true, true, true, true, false, false]);
        assert_eq!(days_text(&weekdays), "будни");
        assert_eq!(parse_days("будни").unwrap(), weekdays);
        assert_eq!(parse_days("MON-FRI").unwrap(), weekdays);
        let weekend = parse_days("выходные").unwrap();
        assert_eq!(weekend, [false, false, false, false, false, true, true]);
        assert_eq!(days_text(&weekend), "выходные");
        let all = parse_days("каждый день").unwrap();
        assert_eq!(all, [true; 7]);
        assert_eq!(days_text(&all), "каждый день");
        let wrap = parse_days("сб-вт").unwrap();
        assert_eq!(wrap, [true, true, false, false, false, true, true]);
        assert_eq!(days_text(&wrap), "пн,вт,сб,вс");
        assert!(parse_days("пн-нечто").is_err());
        assert!(parse_days("").is_err());
    }

    #[test]
    fn plan_window_and_minutes_parse_variants() {
        assert_eq!(parse_window("21:00-22:00").unwrap(), (1260, 60));
        assert_eq!(parse_window("21:00").unwrap(), (1260, 0));
        assert_eq!(parse_window("23:00-01:00").unwrap(), (1380, 120));
        assert!(parse_window("25:00-26:00").is_err());
        assert!(parse_window("21:70").is_err());
        assert_eq!(
            parse_minutes(&serde_json::json!(30)).unwrap(),
            (30.0, 30.0)
        );
        assert_eq!(
            parse_minutes(&serde_json::json!([20, 40])).unwrap(),
            (20.0, 40.0)
        );
        assert_eq!(
            parse_minutes(&serde_json::json!("20-40")).unwrap(),
            (20.0, 40.0)
        );
        assert!(parse_minutes(&serde_json::json!([40, 20])).is_err());
        assert!(parse_minutes(&serde_json::json!(0)).is_err());
        assert!(parse_minutes(&serde_json::json!("abc")).is_err());
    }

    #[test]
    fn plan_rule_defaults_fill_missing_fields() {
        let parsed: PlanRule = serde_json::from_str(
            r#"{"id":3,"name":"вечер","window":"21:00-22:00","minutes_min":20,"minutes_max":40}"#,
        )
        .unwrap();
        assert_eq!(parsed.id, 3);
        assert_eq!(parsed.days, [true; 7]);
        assert!(parsed.enabled);
        assert_eq!(parsed.created, 0);
        assert!(parsed.template.is_none());
        assert_eq!(parsed.duration_seconds(), Some((1200.0, 2400.0)));
        let legacy: Rule = serde_json::from_str(
            r#"{"id":1,"name":"old","days":[true,true,true,true,true,false,false],"time":"09:15","enabled":true,"created":0,"template":{"phone":"p","model":"m","path":"","at":0,"status":"Waiting"}}"#,
        )
        .unwrap();
        assert_eq!(legacy.time, "09:15");
    }

    #[test]
    fn single_rule_starts_inside_window_and_varies_by_seed() {
        let day = NaiveDate::from_ymd_opt(2026, 9, 30).unwrap();
        let rule = PlanRule {
            id: 7,
            name: "лента".into(),
            window: "21:00-22:00".into(),
            minutes_min: 20.0,
            minutes_max: 40.0,
            template: None,
            ..Default::default()
        };
        let mut offsets = std::collections::BTreeSet::new();
        for seed in 1..=40u64 {
            let mut rng = Rng::new(seed);
            let slots = plan_for_date(day, std::slice::from_ref(&rule), &mut rng);
            assert_eq!(slots.len(), 1);
            let slot = &slots[0];
            assert_eq!(slot.rule_id, 7);
            assert!((20 * 60..=40 * 60).contains(&slot.seconds));
            assert!(slot.offset >= 21 * 3600);
            assert!(
                slot.offset + slot.seconds + PLAN_OVERHEAD_SECONDS <= 22 * 3600,
                "offset {} seconds {}",
                slot.offset,
                slot.seconds
            );
            offsets.insert(slot.offset);
        }
        assert!(offsets.len() > 1, "смещение должно быть случайным");
        let first = day_plan(day, std::slice::from_ref(&rule));
        let second = day_plan(day, std::slice::from_ref(&rule));
        assert_eq!(first, second, "план на день воспроизводим");
        let next = day_plan(NaiveDate::from_ymd_opt(2026, 10, 1).unwrap(), &[rule]);
        assert_ne!(
            first.iter().map(|s| s.offset).collect::<Vec<_>>(),
            next.iter().map(|s| s.offset).collect::<Vec<_>>()
        );
    }

    #[test]
    fn single_time_window_starts_exactly_and_midnight_wrap_stays_in_window() {
        let day = NaiveDate::from_ymd_opt(2026, 9, 30).unwrap();
        let exact = PlanRule {
            id: 1,
            window: "21:00".into(),
            minutes_min: 15.0,
            minutes_max: 15.0,
            ..Default::default()
        };
        let slots = day_plan(day, &[exact]);
        assert_eq!(slots.len(), 1);
        assert_eq!(slots[0].offset, 21 * 3600);
        assert_eq!(slots[0].seconds, 15 * 60);
        let wrap = PlanRule {
            id: 2,
            window: "23:00-01:00".into(),
            minutes_min: 20.0,
            minutes_max: 30.0,
            ..Default::default()
        };
        for seed in 1..=20u64 {
            let mut rng = Rng::new(seed);
            let slots = plan_for_date(day, std::slice::from_ref(&wrap), &mut rng);
            let slot = &slots[0];
            let offset = slot.offset % 86400;
            assert!(
                offset >= 23 * 3600 || offset < 3600,
                "offset {} вне окна через полночь",
                offset
            );
            assert!((20 * 60..=30 * 60).contains(&slot.seconds));
        }
    }

    #[test]
    fn overlapping_rules_are_chunked_and_alternated_within_window() {
        let day = NaiveDate::from_ymd_opt(2026, 9, 30).unwrap();
        let rules = vec![
            PlanRule {
                id: 1,
                name: "tiktok".into(),
                window: "21:00-23:00".into(),
                minutes_min: 30.0,
                minutes_max: 30.0,
                ..Default::default()
            },
            PlanRule {
                id: 2,
                name: "reels".into(),
                window: "21:00-23:00".into(),
                minutes_min: 25.0,
                minutes_max: 25.0,
                ..Default::default()
            },
        ];
        let mut split = false;
        for seed in 1..=30u64 {
            let mut rng = Rng::new(seed);
            let slots = plan_for_date(day, &rules, &mut rng);
            assert!(slots.len() >= 2);
            if slots.len() > 2 {
                split = true;
            }
            let mut first = 0u64;
            let mut second = 0u64;
            for slot in &slots {
                if slot.rule_id == 1 {
                    first += slot.seconds;
                } else {
                    second += slot.seconds;
                }
                assert!(
                    slot.offset >= 21 * 3600 && slot.offset + slot.seconds <= 23 * 3600 + 2,
                    "слот {} вне окна",
                    slot.offset
                );
            }
            assert!(first.abs_diff(30 * 60) <= 5, "первая лента: {first}");
            assert!(second.abs_diff(25 * 60) <= 5, "вторая лента: {second}");
            for pair in slots.windows(2) {
                assert_ne!(
                    pair[0].rule_id, pair[1].rule_id,
                    "правила должны чередоваться"
                );
            }
        }
        assert!(split, "пересекающиеся правила режутся на куски");
    }

    #[test]
    fn mixed_block_is_squeezed_into_short_window() {
        let day = NaiveDate::from_ymd_opt(2026, 9, 30).unwrap();
        let rules = vec![
            PlanRule {
                id: 1,
                name: "a".into(),
                window: "21:00-21:20".into(),
                minutes_min: 30.0,
                minutes_max: 30.0,
                ..Default::default()
            },
            PlanRule {
                id: 2,
                name: "b".into(),
                window: "21:00-21:20".into(),
                minutes_min: 30.0,
                minutes_max: 30.0,
                ..Default::default()
            },
        ];
        for seed in 1..=20u64 {
            let mut rng = Rng::new(seed);
            let slots = plan_for_date(day, &rules, &mut rng);
            assert!(!slots.is_empty());
            let window_end = 21 * 3600 + 20 * 60;
            let mut total = 0u64;
            for slot in &slots {
                assert!(slot.offset >= 21 * 3600);
                assert!(
                    slot.offset + slot.seconds <= window_end + 3,
                    "блок вылез за окно: {} > {}",
                    slot.offset + slot.seconds,
                    window_end
                );
                total += slot.seconds;
            }
            assert!(total <= 20 * 60);
        }
    }

    #[test]
    fn plan_queue_enqueues_once_and_skips_expired() {
        use crate::feed::{Config as FeedConfig, Platform as FeedPlatform};
        let now = Local::now();
        let base = rule().template;
        let template = Job {
            feed: Some(FeedConfig {
                platform: FeedPlatform::Shorts,
                minutes: 30,
                preferences: Default::default(),
                lock_after: false,
                open_app: false,
                recover: false,
                vision: false,
                background: false,
            }),
            ..base
        };
        let rules = vec![PlanRule {
            id: 5,
            name: "лента".into(),
            window: "12:00-12:30".into(),
            minutes_min: 10.0,
            minutes_max: 10.0,
            enabled: true,
            created: 0,
            template: Some(template),
            ..Default::default()
        }];
        let slots = day_plan(now.date_naive(), &rules);
        assert_eq!(slots.len(), 1);
        let at = slots[0].at;
        let mut jobs = Vec::new();
        assert_eq!(
            queue_due_plan(&rules, &mut jobs, at.saturating_sub(1), &Default::default()),
            0
        );
        assert_eq!(
            queue_due_plan(&rules, &mut jobs, at + 5, &Default::default()),
            1
        );
        assert_eq!(
            queue_due_plan(&rules, &mut jobs, at + 5, &Default::default()),
            0
        );
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].rule_id, Some(5 | PLAN_RULE_FLAG));
        assert_eq!(jobs[0].at, at);
        assert_eq!(jobs[0].feed.as_ref().unwrap().minutes, 10);
        assert!(jobs[0].status == Status::Waiting);
        let mut expired = Vec::new();
        assert_eq!(
            queue_due_plan(
                &rules,
                &mut expired,
                at + RUN_WINDOW_SECONDS + 1,
                &Default::default()
            ),
            0
        );
    }
}
