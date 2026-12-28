use crate::posting::{Platform, PLATFORMS};
use chrono::{Datelike, Duration, Local, NaiveDate, NaiveTime, TimeZone, Weekday};
use std::collections::{BTreeMap, BTreeSet};

pub struct Spec {
    pub targets: BTreeSet<Platform>,
    pub when: u64,
    pub caption: String,
    pub captions: BTreeMap<Platform, String>,
}

fn platform(word: &str) -> Option<Platform> {
    [
        (Platform::TikTok, &["tiktok", "тикток", "тик-ток", "тт"][..]),
        (
            Platform::Reels,
            &[
                "reels",
                "рилс",
                "рилз",
                "instagram",
                "инстаграм",
                "инст",
                "ig",
            ][..],
        ),
        (
            Platform::Shorts,
            &["shorts", "шорт", "youtube", "ютуб", "yt"][..],
        ),
        (
            Platform::Facebook,
            &["facebook", "фейсбук", "фэйсбук", "fb", "фб"][..],
        ),
        (
            Platform::Threads,
            &["threads", "тредс", "тредз", "трэдс", "тред"][..],
        ),
    ]
    .into_iter()
    .find_map(|(platform, names)| {
        names
            .iter()
            .any(|name| {
                word.strip_prefix(name).is_some_and(|tail| {
                    tail.is_empty()
                        || (name.chars().count() > 2
                            && tail.chars().count() <= 3
                            && tail.chars().all(|c| ('а'..='я').contains(&c) || c == 'ё'))
                })
            })
            .then_some(platform)
    })
}

fn network_list(text: &str) -> Option<BTreeSet<Platform>> {
    let mut matched = BTreeSet::new();
    for token in text.split(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | '/')) {
        let word = token.trim_matches(['.', '!', '?', '#']);
        if matches!(word, "" | "и" | "в" | "на" | "или" | "and" | "or") {
            continue;
        }
        if matches!(word, "все" | "всё" | "all" | "везде") {
            matched.extend(PLATFORMS);
        } else {
            matched.insert(platform(word)?);
        }
    }
    (!matched.is_empty()).then_some(matched)
}

fn exclusions(text: &str) -> Option<BTreeSet<Platform>> {
    [
        "без ",
        "кроме ",
        "минус ",
        "не в ",
        "не на ",
        "except ",
        "without ",
        "skip ",
    ]
    .into_iter()
    .find_map(|prefix| text.strip_prefix(prefix))
    .or_else(|| text.strip_prefix(['-', '—', '–', '−']))
    .and_then(|list| network_list(list.trim()))
}

fn scope(text: &str) -> Option<(BTreeSet<Platform>, BTreeSet<Platform>)> {
    if let Some(excluded) = exclusions(text) {
        return Some((PLATFORMS.into_iter().collect(), excluded));
    }
    if let Some((included, excluded)) = text.split_once(" кроме ") {
        return Some((network_list(included)?, network_list(excluded)?));
    }
    Some((network_list(text)?, BTreeSet::new()))
}

fn weekday(text: &str) -> Option<Weekday> {
    match text {
        "пн" | "понедельник" => Some(Weekday::Mon),
        "вт" | "вторник" => Some(Weekday::Tue),
        "ср" | "среда" | "среду" => Some(Weekday::Wed),
        "чт" | "четверг" => Some(Weekday::Thu),
        "пт" | "пятница" | "пятницу" => Some(Weekday::Fri),
        "сб" | "суббота" | "субботу" => Some(Weekday::Sat),
        "вс" | "воскресенье" => Some(Weekday::Sun),
        _ => None,
    }
}

fn parse_clock(text: &str) -> Option<NaiveTime> {
    ["%H:%M", "%H.%M"]
        .into_iter()
        .find_map(|format| NaiveTime::parse_from_str(text, format).ok())
}

fn schedule(text: &str, epoch: u64) -> Result<u64, &'static str> {
    let text = text.trim();
    if matches!(text, "сразу" | "сейчас" | "now" | "немедленно") {
        return Ok(epoch);
    }
    let invalid = "Укажите время как 18:30, завтра 18:30 или 25.12.2027 18:30";
    let now = Local
        .timestamp_opt(epoch.try_into().map_err(|_| invalid)?, 0)
        .single()
        .ok_or(invalid)?;
    let (day, clock) = text.rsplit_once(char::is_whitespace).unwrap_or(("", text));
    let clock = parse_clock(clock).ok_or(invalid)?;
    let day = day.trim().trim_end_matches(" в").trim();
    let today = now.date_naive();
    let plus = |days| {
        today
            .checked_add_signed(Duration::days(days))
            .ok_or(invalid)
    };
    let date = match day {
        "" | "в" => plus(i64::from(clock <= now.time()))?,
        "сегодня" => today,
        "завтра" => plus(1)?,
        "послезавтра" => plus(2)?,
        _ if weekday(day).is_some() => {
            let from = today.weekday().num_days_from_monday() as i64;
            let to = weekday(day).unwrap().num_days_from_monday() as i64;
            let delta = (to - from).rem_euclid(7);
            plus(if delta == 0 && clock <= now.time() {
                7
            } else {
                delta
            })?
        }
        _ => {
            if let Some(date) = ["%Y-%m-%d", "%d.%m.%Y", "%d.%m.%y"]
                .into_iter()
                .find_map(|format| NaiveDate::parse_from_str(day, format).ok())
            {
                date
            } else {
                let (d, m) = day.split_once('.').ok_or(invalid)?;
                let (d, m) = (
                    d.parse().map_err(|_| invalid)?,
                    m.parse().map_err(|_| invalid)?,
                );
                let current = NaiveDate::from_ymd_opt(today.year(), m, d).ok_or(invalid)?;
                if current < today {
                    NaiveDate::from_ymd_opt(today.year() + 1, m, d).ok_or(invalid)?
                } else {
                    current
                }
            }
        }
    };
    let time = Local
        .from_local_datetime(&date.and_time(clock))
        .single()
        .ok_or("Местное время отсутствует или неоднозначно")?
        .timestamp();
    let time = u64::try_from(time).map_err(|_| invalid)?;
    if time <= epoch {
        return Err("Указанное время уже прошло");
    }
    Ok(time)
}

pub fn parse(text: &str, defaults: &BTreeSet<Platform>, now: u64) -> Result<Spec, String> {
    let mut spec = Spec {
        targets: defaults.clone(),
        when: now,
        caption: String::new(),
        captions: BTreeMap::new(),
    };
    let mut excluded = BTreeSet::new();
    let mut caption_lines: Vec<&str> = Vec::new();
    let mut explicit_caption = false;
    let mut explicit_scope = false;
    let mut explicit_time = false;
    for line in text.trim_start_matches('\u{feff}').lines() {
        let lower = line.trim().to_lowercase();
        if let Some((key, _)) = lower.split_once(':') {
            let value = line.split_once(':').unwrap().1.trim_start();
            match key.trim() {
                "куда" | "сети" | "соцсети" | "где" if !explicit_caption => {
                    let (targets, omit) = scope(value.to_lowercase().trim())
                        .ok_or("Не удалось распознать площадки в строке «куда»")?;
                    spec.targets = targets;
                    excluded.extend(omit);
                    explicit_scope = true;
                    continue;
                }
                "когда" | "время" | "дата" if !explicit_caption => {
                    spec.when = schedule(&value.to_lowercase(), now)?;
                    explicit_time = true;
                    continue;
                }
                "описание" | "текст" | "подпись" if !explicit_caption => {
                    explicit_caption = true;
                    caption_lines.clear();
                    if !value.is_empty() {
                        caption_lines.push(value);
                    }
                    continue;
                }
                key => {
                    if let Some(target) = ["описание ", "текст ", "подпись "]
                        .into_iter()
                        .find_map(|prefix| key.strip_prefix(prefix))
                        .and_then(platform)
                    {
                        spec.captions.insert(target, value.trim_end().to_owned());
                        continue;
                    }
                }
            }
        }
        if let Some(items) = exclusions(&lower) {
            excluded.extend(items);
            continue;
        }
        if !explicit_caption {
            if !explicit_scope {
                if let Some(targets) = network_list(&lower) {
                    spec.targets = targets;
                    explicit_scope = true;
                    continue;
                }
            }
            if !explicit_time {
                if let Some(clock) = lower
                    .strip_prefix("в ")
                    .filter(|clock| parse_clock(clock).is_some())
                {
                    spec.when = schedule(clock, now)?;
                    explicit_time = true;
                    continue;
                }
            }
        }
        caption_lines.push(line);
    }
    spec.targets.retain(|p| !excluded.contains(p));
    if spec.targets.is_empty() {
        return Err("После исключений не осталось площадок".into());
    }
    spec.caption = caption_lines.join("\n").trim().to_owned();
    Ok(spec)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keeps_unicode_and_scopes_sidecar_metadata() {
        let defaults = BTreeSet::from([Platform::Reels]);
        let now = crate::jobs::now();
        let text = "\u{feff}куда: все кроме инсты\nкогда: завтра 18:30\nописание:\n🇷🇺 Строка #тег\nбез слов\nописание шортс: Название\nбез тредса";
        let result = parse(text, &defaults, now).unwrap();
        assert_eq!(result.caption, "🇷🇺 Строка #тег\nбез слов");
        assert_eq!(result.captions[&Platform::Shorts], "Название");
        assert_eq!(
            result.targets,
            BTreeSet::from([Platform::TikTok, Platform::Shorts, Platform::Facebook])
        );
        assert!(result.when > now);
        assert!(parse("когда: 2000-01-01 09:00", &defaults, now).is_err());
        assert!(parse(
            "куда: без тиктока, рилс, шортс, фейсбука, тредса",
            &defaults,
            now
        )
        .is_err());
    }
}
