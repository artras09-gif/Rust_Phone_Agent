use crate::{
    bot::{self, Settings},
    inbox::Item,
    jobs::{self, Job, Status},
    posting::{self, Mode, Platform, TelegramArchive, TelegramRequest, PLATFORMS},
};
use chrono::{Days, Local, TimeZone, Timelike};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

const DRAFT_TTL: u64 = 7 * 86400;

#[derive(Clone, Serialize, Deserialize)]
pub struct Draft {
    pub key: TelegramRequest,
    pub phone: String,
    pub owner: i64,
    pub thread: Option<i64>,
    pub message: Option<i64>,
    pub created: u64,
    pub item: Item,
    pub fingerprint: String,
    pub size: u64,
    pub targets: BTreeSet<Platform>,
    pub captions: BTreeMap<Platform, String>,
    pub audience: Option<bool>,
    pub suggested: Option<u64>,
    pub at: Option<u64>,
}

impl Draft {
    pub fn from_item(
        key: TelegramRequest,
        item: Item,
        settings: &Settings,
        owner: i64,
        now: u64,
    ) -> Result<Self, String> {
        let path = item.path.as_deref().ok_or(&item.title)?;
        let (fingerprint, size) = posting::fingerprint(path, || false)
            .map_err(|_| "Не удалось проверить скачанное видео")?;
        if size == 0
            || item
                .source
                .as_ref()
                .is_some_and(|source| source.fingerprint != fingerprint)
        {
            return Err("Не удалось подтвердить содержимое скачанного видео".into());
        }
        let mut item = item;
        let mut targets = BTreeSet::from(PLATFORMS);
        let mut captions = BTreeMap::new();
        let mut suggested = None;
        if item.caption.lines().any(|line| {
            let Some((key, _)) = line.split_once(':') else {
                return false;
            };
            let key = key.trim().to_lowercase();
            matches!(
                key.as_str(),
                "куда" | "когда" | "сети" | "соцсети" | "где" | "дата" | "время"
            ) || ["описание ", "текст ", "подпись "]
                .iter()
                .any(|begin| key.starts_with(begin))
        }) {
            let spec = crate::postspec::parse(&item.caption, &targets, now)?;
            targets = spec.targets;
            suggested = (spec.when > now).then_some(spec.when);
            item.caption = spec.caption;
            captions = spec.captions;
        }
        Ok(Self {
            key,
            phone: settings
                .phone
                .clone()
                .ok_or("Привяжите телефон в PhoneHub")?,
            owner,
            thread: settings.video_topic,
            message: None,
            created: now,
            item,
            fingerprint,
            size,
            targets,
            captions,
            audience: None,
            suggested,
            at: None,
        })
    }

    pub fn permitted(&self, settings: &Settings, bot_id: Option<&str>) -> bool {
        settings.permits_post_owner(Some(self.owner))
            && settings.chat == self.key.chat
            && settings.video_topic == self.thread
            && settings.phone.as_deref() == Some(&self.phone)
            && bot_id == Some(self.key.bot.as_str())
    }

    pub fn expired(&self, now: u64) -> bool {
        self.at.is_none() && now.saturating_sub(self.created) >= DRAFT_TTL
    }

    pub fn confirm(&mut self, time: u64) -> Result<(), &'static str> {
        if self.targets.is_empty() {
            return Err("Выберите хотя бы одну площадку");
        }
        if self.targets.contains(&Platform::Shorts) && self.audience.is_none() {
            return Err("Укажите возрастную аудиторию YouTube");
        }
        self.at = Some(time);
        Ok(())
    }

    fn caption(&self, platform: Platform) -> &str {
        self.captions
            .get(&platform)
            .filter(|text| !text.trim().is_empty())
            .map(String::as_str)
            .unwrap_or(&self.item.caption)
    }
}

pub enum Action {
    Target(Platform, bool),
    Audience(bool),
    Schedule(u64),
    Suggested,
    Exact(u64),
    Custom,
    Cancel,
}

pub fn command(text: &str, name: &str, choices: &[&str]) -> bool {
    let Some(word) = text
        .split_whitespace()
        .next()
        .and_then(|word| word.strip_prefix('/'))
    else {
        return false;
    };
    let verb = if let Some((verb, bot)) = word.split_once('@') {
        if name.is_empty() || !bot.eq_ignore_ascii_case(name) {
            return false;
        }
        verb
    } else {
        word
    };
    choices.contains(&verb.to_lowercase().as_str())
}

pub fn callback(value: &str) -> Option<(i64, Action)> {
    let (id, action) = value.strip_prefix("post:")?.split_once(':')?;
    let id = id.parse::<i64>().ok().filter(|id| *id >= 0)?;
    let action = match action {
        "now" => Action::Schedule(0),
        "hour" => Action::Schedule(3600),
        value if value.starts_with("at-") => {
            Action::Exact(value.strip_prefix("at-")?.parse().ok()?)
        }
        "suggested" => Action::Suggested,
        "custom" => Action::Custom,
        "cancel" => Action::Cancel,
        "kids" => Action::Audience(true),
        "general" => Action::Audience(false),
        value => {
            let (enabled, index) = value.split_once('-')?;
            let platform = *PLATFORMS.get(index.parse::<usize>().ok()?)?;
            let enabled = match enabled {
                "add" => true,
                "remove" => false,
                _ => return None,
            };
            Action::Target(platform, enabled)
        }
    };
    Some((id, action))
}

fn card(draft: &Draft) -> Value {
    let button = |label: String, action: &str| json!({"text": label, "callback_data": format!("post:{}:{action}", draft.key.update)});
    let labels = ["TikTok", "Reels", "Shorts", "Facebook", "Threads"];
    let buttons: Vec<_> = PLATFORMS
        .into_iter()
        .enumerate()
        .map(|(index, platform)| {
            let selected = draft.targets.contains(&platform);
            let mark = if selected { "✓" } else { "○" };
            let action = if selected { "remove" } else { "add" };
            button(
                format!("{mark} {}", labels[index]),
                &format!("{action}-{index}"),
            )
        })
        .collect();
    let mut keys = vec![buttons[..3].to_vec(), buttons[3..].to_vec()];
    if draft.targets.contains(&Platform::Shorts) {
        let label = |choice, title| {
            let mark = if draft.audience == Some(choice) {
                "✓"
            } else {
                "○"
            };
            format!("{mark} {title}")
        };
        keys.push(vec![
            button(label(false, "Общая аудитория YouTube"), "general"),
            button(label(true, "Для детей"), "kids"),
        ]);
    }
    keys.push(vec![
        button("Опубликовать сейчас".into(), "now"),
        button("Через час".into(), "hour"),
    ]);
    let now = Local::now();
    let today = now.date_naive();
    if let Some(tomorrow) = today.checked_add_days(Days::new(1)) {
        let evening = if now.hour() < 18 { today } else { tomorrow };
        let hours = [(evening, 19), (tomorrow, 12)];
        let dates = hours
            .into_iter()
            .filter_map(|(day, hour)| {
                Local
                    .from_local_datetime(&day.and_hms_opt(hour, 0, 0)?)
                    .single()
            })
            .map(|time| {
                button(
                    time.format("%d.%m %H:%M").to_string(),
                    &format!("at-{}", time.timestamp()),
                )
            })
            .collect::<Vec<_>>();
        if !dates.is_empty() {
            keys.push(dates);
        }
    }
    keys.push(vec![button("Своё время".into(), "custom")]);
    if let Some(time) = draft.suggested {
        keys.push(vec![button(
            format!("По подписи • {}", jobs::display_time(time)),
            "suggested",
        )]);
    }
    keys.push(vec![button("Отмена".into(), "cancel")]);
    let caption: String = draft.item.caption.chars().take(900).collect();
    let mut text = if caption.is_empty() {
        "Видео без описания".to_owned()
    } else {
        format!("Описание видео\n{caption}")
    };
    for &platform in &draft.targets {
        if let Some(caption) = draft.captions.get(&platform) {
            let caption: String = caption.chars().take(130).collect();
            text.push_str(&format!("\n{} • {caption}", platform.detail().0));
        }
    }
    if draft.item.cover.is_some() {
        text.push_str("\nОбложка из альбома · TikTok и Instagram Reels");
    }
    text.push_str("\n\nВыберите площадки и время публикации");
    json!({"text":text,"reply_markup":{"inline_keyboard":keys}})
}

fn api(client: &ureq::Agent, base: &str, method: &str, payload: &Value) -> Result<Value, String> {
    let response = client
        .post(&format!("{base}/{method}"))
        .header("Content-Type", "application/json")
        .send(payload.to_string().as_bytes())
        .map_err(|_| "Telegram не подтвердил действие с черновиком")?;
    crate::inbox::decode(response)
}

pub fn send_card(client: &ureq::Agent, base: &str, draft: &Draft) -> Result<i64, String> {
    let mut data = card(draft);
    data["chat_id"] = draft.key.chat.into();
    if let Some(thread) = draft.thread {
        data["message_thread_id"] = thread.into();
    }
    api(client, base, "sendMessage", &data)?["message_id"]
        .as_i64()
        .filter(|id| *id > 0)
        .ok_or_else(|| "Telegram не вернул номер черновика".to_owned())
}

pub fn edit_card(client: &ureq::Agent, base: &str, draft: &Draft, terminal: Option<&str>) {
    let Some(message) = draft.message else { return };
    let mut data = if let Some(text) = terminal {
        json!({"text": text, "reply_markup":{"inline_keyboard":[]}})
    } else {
        card(draft)
    };
    data["chat_id"] = draft.key.chat.into();
    data["message_id"] = message.into();
    let _ = api(client, base, "editMessageText", &data);
}

pub fn answer(client: &ureq::Agent, base: &str, id: &str, text: &str) {
    let _ = api(
        client,
        base,
        "answerCallbackQuery",
        &json!({"callback_query_id": id, "text": text}),
    );
}

pub fn send_text(client: &ureq::Agent, api: &str, settings: &Settings, text: String) {
    let _ = bot::send_reply(
        client,
        api,
        settings.chat,
        bot::Reply {
            text,
            thread: settings.video_topic,
            buttons: Vec::new(),
        },
    );
}

pub fn jobs_for(
    draft: &Draft,
    settings: &Settings,
    routes: &BTreeMap<Platform, String>,
    now: u64,
    model: &str,
    existing: &[Job],
) -> Result<Vec<Job>, String> {
    let at = draft.at.ok_or("Черновик ещё не подтверждён")?;
    let path = draft.item.path.as_deref().ok_or("Видео недоступно")?;
    let archive = draft.item.source.as_ref().and_then(|source| {
        let tag = TelegramArchive {
            source: source.clone(),
            destination: settings.archive_topic?,
            platforms: draft.targets.clone(),
            remove_source: settings.archive_delete,
        };
        crate::shelf::permits(settings, &tag).then_some(tag)
    });
    let mut result = Vec::new();
    let mut complete_batch = true;
    for platform in draft.targets.iter().copied() {
        let name = platform.detail().0;
        let reference = routes
            .get(&platform)
            .map_or(platform.default_route(), String::as_str);
        let mut route =
            crate::scenario::load_ref(reference).map_err(|error| format!("{name} • {error}"))?;
        for step in &mut route.steps {
            if let crate::scenario::Step::SetAudience { choice, .. } = step {
                if platform == Platform::Shorts {
                    *choice = draft.audience;
                }
            }
        }
        posting::validate_route(&route, platform, Mode::Publish)
            .map_err(|error| format!("{name} • {error}"))?;
        let cover = draft
            .item
            .cover
            .clone()
            .filter(|_| platform.supports_cover());
        let caption = draft.caption(platform);
        if cover.is_some() {
            posting::validate_cover_route(&route, platform, Mode::Publish, caption)
                .map_err(|error| format!("{name} • {error}"))?;
        }
        if caption.len() > 8000 {
            return Err(format!("{name} • Описание слишком длинное"));
        }
        let job = Job {
            phone: draft.phone.clone(),
            model: model.to_owned(),
            path: path.display().to_string(),
            at,
            status: Status::Waiting,
            scenario: Some(route),
            caption: caption.to_owned(),
            repeat_minutes: 0,
            rule_id: None,
            feed: None,
            feed_report: None,
            publication: Some(posting::Plan {
                platform,
                mode: Mode::Publish,
                fingerprint: draft.fingerprint.clone(),
                size: draft.size,
                manual_start: false,
                telegram: archive.clone(),
                telegram_request: Some(draft.key.clone()),
                cover,
            }),
            result: None,
            analytics: None,
            snapshot: None,
        };
        if posting::duplicate(existing, &job, now) || crate::shelf::duplicate(existing, &job) {
            complete_batch = false;
        } else {
            result.push(job);
        }
    }
    if !complete_batch {
        for job in &mut result {
            if let Some(plan) = &mut job.publication {
                plan.telegram = None;
            }
        }
    }
    if result.is_empty() {
        return Err("Это видео уже в очереди или опубликовано на выбранных площадках".into());
    }
    Ok(result)
}
