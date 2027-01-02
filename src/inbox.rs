use crate::bot::{self, Outbound, Settings};
use crate::{
    bot_post::{self, Action, Draft},
    jobs,
    posting::TelegramRequest,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc, Arc,
};
use std::time::{Duration, Instant};

#[path = "inbox/albums.rs"]
mod albums;

#[derive(Clone, Serialize, Deserialize)]
pub struct Item {
    pub id: i64,
    pub date: u64,
    pub title: String,
    pub caption: String,
    pub path: Option<PathBuf>,
    pub link: Option<String>,
    #[serde(default)]
    pub thread: Option<i64>,
    #[serde(default)]
    pub source: Option<crate::posting::TelegramSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover: Option<crate::cover::Asset>,
}

#[derive(Default, Serialize, Deserialize)]
pub(crate) struct State {
    offset: Option<i64>,
    pub(crate) items: Vec<Item>,
    #[serde(default)]
    archives: std::collections::BTreeMap<i64, crate::shelf::Outcome>,
    #[serde(default)]
    digest: crate::digest::Ledger,
    #[serde(default)]
    pub(crate) posts: BTreeMap<i64, Draft>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    albums: BTreeMap<String, albums::Album>,
}

impl State {
    pub(crate) fn discard_album_sessions(&mut self) {
        for (_, album) in std::mem::take(&mut self.albums) {
            for mut pending in album.pending.values().cloned() {
                album.apply(&mut pending.item);
                self.items.push(pending.item);
            }
        }
        self.items.sort_by_key(|item| std::cmp::Reverse(item.id));
        self.items.truncate(500);
    }
}
#[derive(Deserialize)]
struct Envelope<T> {
    ok: bool,
    result: Option<T>,
}

#[derive(Deserialize)]
struct Update {
    update_id: i64,
    message: Option<Message>,
    channel_post: Option<Message>,
    callback_query: Option<Callback>,
}

impl Update {
    fn permitted_message(self, chat: i64) -> Option<Message> {
        self.message
            .or(self.channel_post)
            .filter(|msg| msg.chat.id == chat)
    }
}

#[derive(Deserialize)]
struct Message {
    #[serde(default)]
    message_id: i64,
    date: u64,
    chat: Chat,
    text: Option<String>,
    caption: Option<String>,
    #[serde(rename = "from")]
    sender: Option<Chat>,
    message_thread_id: Option<i64>,
    #[serde(default)]
    entities: Vec<Entity>,
    video: Option<Video>,
    document: Option<Video>,
    animation: Option<Video>,
    reply_to_message: Option<Box<Message>>,
    media_group_id: Option<String>,
    #[serde(default)]
    photo: Vec<Photo>,
}

impl Message {
    fn sender_id(&self) -> Option<i64> {
        self.sender.as_ref().map(|user| user.id)
    }

    fn is_video(&self) -> bool {
        self.video.is_some()
            || self.animation.is_some()
            || self.document.as_ref().is_some_and(Video::is_video_document)
    }
}

#[derive(Deserialize)]
struct Callback {
    id: String,
    data: Option<String>,
    #[serde(rename = "from")]
    sender: Chat,
    message: Option<Message>,
}

#[derive(Deserialize)]
struct Entity {
    #[serde(rename = "type")]
    kind: String,
    url: Option<String>,
}
#[derive(Deserialize)]
struct BotInfo {
    username: String,
}

#[derive(Deserialize)]
struct Chat {
    id: i64,
}

#[derive(Deserialize)]
struct Photo {
    file_id: String,
    file_size: Option<u64>,
    width: u32,
    height: u32,
}

#[derive(Deserialize)]
struct Video {
    file_id: String,
    file_name: Option<String>,
    file_size: Option<u64>,
    mime_type: Option<String>,
}

impl Video {
    fn is_video_document(&self) -> bool {
        self.mime_type
            .as_deref()
            .is_some_and(|mime| mime.starts_with("video/"))
            || self
                .file_name
                .as_deref()
                .is_some_and(|name| known_extension(name).is_some())
    }
}

#[derive(Deserialize)]
struct FileInfo {
    file_path: Option<String>,
    file_size: Option<u64>,
}

pub enum Event {
    Ready(Vec<Item>),
    Added(Vec<Item>),
    Command {
        command: bot::Command,
        thread: Option<i64>,
    },
    Delivery(String),
    Digest(String),
    Archive(i64, crate::shelf::Outcome),
    Post(Box<Draft>),
    Error(String),
}

pub fn start(
    token: String,
    settings: Settings,
    quit: Arc<AtomicBool>,
    tx: mpsc::Sender<Event>,
) -> Result<mpsc::SyncSender<Outbound>, String> {
    let bot = bot_id(&token).ok_or("Укажите токен Bot API")?.to_owned();
    settings.validate()?;
    let (writer, outgoing) = mpsc::sync_channel(32);
    std::thread::Builder::new()
        .name("PhoneHub Telegram inbox".into())
        .spawn(move || {
            if let Err(message) = poll(&token, &bot, &settings, &quit, &tx, outgoing) {
                let _ = tx.send(Event::Error(message));
            }
        })
        .map_err(|_| "Не удалось запустить приём Telegram".to_string())?;
    Ok(writer)
}

pub(crate) fn valid_bot_number(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 20
        && !id.starts_with('0')
        && id.bytes().all(|byte| byte.is_ascii_digit())
}

pub(crate) fn bot_id(token: &str) -> Option<&str> {
    let (id, secret) = token.split_once(':')?;
    (valid_bot_number(id)
        && (20..=100).contains(&secret.len())
        && secret
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-'))
    .then_some(id)
}

struct Storage {
    state: PathBuf,
    media: PathBuf,
}

/// Перед выходом досылаем ответы, которые уже стоят в очереди: владелец
/// должен получить подтверждение, даже если приём остановлен сразу после него.
fn finish(
    outgoing: &mpsc::Receiver<Outbound>,
    client: &ureq::Agent,
    api: &str,
    chat: i64,
) -> Result<(), String> {
    for command in outgoing.try_iter().take(6) {
        match command {
            Outbound::Reply(reply) => {
                let _ = bot::send_reply(client, api, chat, reply);
            }
            Outbound::Photo(reply, bytes) => {
                let _ = bot::send_photo(client, api, chat, reply, &bytes);
            }
            _ => {}
        }
    }
    Ok(())
}

fn poll(
    token: &str,
    bot: &str,
    settings: &Settings,
    quit: &AtomicBool,
    tx: &mpsc::Sender<Event>,
    outgoing: mpsc::Receiver<Outbound>,
) -> Result<(), String> {
    let state = crate::prefs::data_path(&format!("telegram-{bot}-{}.json", settings.chat))
        .map_err(|_| "Папка Telegram недоступна")?;
    let media = crate::prefs::data_path(&format!("telegram-{bot}-{}", settings.chat))
        .map_err(|_| "Папка Telegram недоступна")?;
    poll_at(
        token,
        settings,
        quit,
        tx,
        outgoing,
        Storage { state, media },
    )
}

fn poll_at(
    token: &str,
    settings: &Settings,
    quit: &AtomicBool,
    tx: &mpsc::Sender<Event>,
    outgoing: mpsc::Receiver<Outbound>,
    storage: Storage,
) -> Result<(), String> {
    let chat = settings.chat;
    let (base, local) = bot::endpoint(&settings.endpoint)?;
    let dir = storage.media;
    let state_file = storage.state;
    let mut state: State = match std::fs::read(&state_file) {
        Ok(bytes) => {
            serde_json::from_slice(&bytes).map_err(|_| "Повреждён журнал входящих Telegram")?
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => State::default(),
        Err(_) => return Err("Не удалось прочитать входящие Telegram".into()),
    };
    std::fs::create_dir_all(&dir).map_err(|_| "Не удалось создать папку входящих Telegram")?;
    let config = ureq::Agent::config_builder()
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .provider(ureq::tls::TlsProvider::NativeTls)
                .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                .build(),
        )
        .timeout_global(Some(Duration::from_secs(30)))
        .max_redirects(0)
        .https_only(!local)
        .build();
    let client = ureq::Agent::new_with_config(config);
    let api = format!("{base}/bot{token}");
    let file_api = format!("{base}/file/bot{token}");
    let bot_name = if settings.commands {
        let response = client
            .get(&format!("{api}/getMe"))
            .call()
            .map_err(|_| "Не удалось проверить имя бота")?;
        decode::<BotInfo>(response)?.username
    } else {
        String::new()
    };
    let _ = tx.send(Event::Ready(state.items.clone()));
    for (&id, outcome) in &state.archives {
        let _ = tx.send(Event::Archive(id, outcome.clone()));
    }
    let mut retries = 0;
    let bot_number = bot_id(token);
    let mut offered = BTreeMap::<i64, Instant>::new();
    while !quit.load(Ordering::Acquire) {
        for command in outgoing.try_iter().take(6) {
            if quit.load(Ordering::Acquire) {
                return finish(&outgoing, &client, &api, chat);
            }

            match command {
                Outbound::Reply(reply) => {
                    if let Err(error) = bot::send_reply(&client, &api, chat, reply) {
                        let _ = tx.send(Event::Delivery(error));
                    }
                }
                Outbound::Photo(reply, bytes) => {
                    if let Err(error) = bot::send_photo(&client, &api, chat, reply, &bytes) {
                        let _ = tx.send(Event::Delivery(match error {
                            bot::SendError::Rejected => "Telegram отклонил снимок".into(),
                            bot::SendError::Unconfirmed => {
                                "Telegram не подтвердил отправку снимка".into()
                            }
                        }));
                    }
                }

                Outbound::Digest(request) => {
                    let allowed = match request.mode {
                        crate::digest::Mode::Scheduled(slot) => {
                            settings.digest.share_saved
                                && slot >= settings.digest.since
                                && request.thread == settings.digest.topic.or(settings.links_topic)
                        }
                        crate::digest::Mode::SendNow => {
                            settings.digest.share_saved
                                && request.thread == settings.digest.topic.or(settings.links_topic)
                        }
                        crate::digest::Mode::CommandNew | crate::digest::Mode::History(_) => {
                            settings.commands
                                && bot::belongs(settings.commands_topic, request.thread)
                        }
                    };
                    if !allowed {
                        let _ =
                            tx.send(Event::Digest("Подборка для этой темы не разрешена".into()));
                        continue;
                    }
                    let key = request.thread.unwrap_or(0);
                    let route = state.digest.get(&key).cloned().unwrap_or_default();
                    let outcome = crate::digest::deliver(
                        &request,
                        route,
                        settings.digest.valid_minimum(),
                        |progress| {
                            state.digest.insert(key, progress.clone());
                            crate::prefs::write_at(&state_file, &state)
                                .map_err(|_| "Не удалось записать журнал подборки".to_owned())
                        },
                        |reply| bot::send_reply_checked(&client, &api, chat, reply),
                        || quit.load(Ordering::Acquire),
                    )?;
                    let _ = tx.send(Event::Digest(outcome.label()));
                }

                Outbound::PostResult(key, result) => {
                    let Some(draft) = state
                        .posts
                        .get_mut(&key.update)
                        .filter(|draft| draft.key == key && draft.at.is_some())
                    else {
                        continue;
                    };
                    offered.remove(&key.update);
                    let mut done = draft.clone();
                    if result.is_err() {
                        draft.at = None;
                        done.at = None;
                    } else {
                        state.posts.remove(&key.update);
                    }
                    save_posts(&state_file, &state)?;
                    match result {
                        Ok(text) => bot_post::edit_card(&client, &api, &done, Some(&text)),
                        Err(text) => {
                            bot_post::edit_card(&client, &api, &done, None);
                            bot_post::send_text(&client, &api, settings, text);
                        }
                    }
                }

                Outbound::Archive(tag) => {
                    let id = tag.source.message;
                    if state.archives.contains_key(&id) || !crate::shelf::permits(settings, &tag) {
                        continue;
                    }
                    let Some(bot) = bot_id(token).filter(|bot| *bot == tag.source.bot) else {
                        continue;
                    };
                    crate::shelf::apply(&client, &api, settings, bot, &tag, |outcome| {
                        state.archives.insert(id, outcome.clone());
                        crate::prefs::write_at(&state_file, &state).map_err(|_| {
                            "Не удалось записать состояние архива Telegram".to_owned()
                        })?;
                        let _ = tx.send(Event::Archive(id, outcome));
                        Ok(())
                    })?;
                }
            }
        }
        state.posts.retain(|_, draft| !draft.expired(jobs::now()));
        for (&id, draft) in &state.posts {
            if draft.at.is_some()
                && draft.permitted(settings, bot_number)
                && offered
                    .get(&id)
                    .is_none_or(|instant| instant.elapsed() >= Duration::from_secs(30))
            {
                offered.insert(id, Instant::now());
                if tx.send(Event::Post(Box::new(draft.clone()))).is_err() {
                    return Ok(());
                }
            }
        }
        let mut query = client
            .get(&format!("{api}/getUpdates"))
            .query("limit", "20")
            .query(
                "timeout",
                if state.albums.values().any(|album| !album.pending.is_empty()) {
                    "1"
                } else {
                    "5"
                },
            )
            .query(
                "allowed_updates",
                r#"["message","channel_post","callback_query"]"#,
            );
        if let Some(offset) = state.offset {
            query = query.query("offset", offset.to_string());
        }
        let mut updates: Vec<Update> = match query.call() {
            Ok(response) => {
                retries = 0;
                decode(response)?
            }
            Err(ureq::Error::StatusCode(code)) if code == 401 || code == 403 || code == 409 => {
                return Err(
                    "Bot API отклонил запрос. Проверьте токен и единственный процесс приёма".into(),
                );
            }
            Err(_) if retries < 3 => {
                retries += 1;
                for _ in 0..retries * 8 {
                    if quit.load(Ordering::Acquire) {
                        return finish(&outgoing, &client, &api, chat);
                    }
                    std::thread::sleep(Duration::from_millis(250));
                }
                continue;
            }
            Err(_) => return Err("Связь с Bot API недоступна".into()),
        };
        updates.sort_by_key(|update| update.update_id);
        let mut changed = false;
        for mut update in updates {
            if quit.load(Ordering::Acquire) {
                return finish(&outgoing, &client, &api, chat);
            }
            if state.offset.is_some_and(|offset| update.update_id < offset) {
                continue;
            }
            let id = update.update_id;
            let next = id.checked_add(1).ok_or("Некорректный ID Telegram")?;
            if let Some(callback) = update.callback_query.take() {
                state.offset = Some(next);
                handle_post_callback(
                    &client,
                    &api,
                    settings,
                    bot_number,
                    &state_file,
                    &mut state,
                    callback,
                )?;
                continue;
            }
            if let Some(mut message) = update.permitted_message(chat) {
                let thread = message.message_thread_id;
                let now = jobs::now();
                let text = message.text.as_deref().unwrap_or_default();
                let post = bot_post::command(text, &bot_name, &["post", "пост"]);
                let custom_time = bot_post::command(text, &bot_name, &["time"]);
                let from_stock = settings.stock_topic.is_some() && settings.stock_topic == thread;
                let from_archive =
                    settings.archive_topic.is_some() && settings.archive_topic == thread;
                let video_topic = settings.video_topic == thread && !from_stock && !from_archive;
                let fresh = now.abs_diff(message.date) <= 900;
                let owner = message
                    .sender_id()
                    .filter(|id| settings.permits_post_owner(Some(*id)));
                if fresh
                    && !from_archive
                    && (from_stock || bot::belongs(settings.video_topic, thread))
                    && !message.is_video()
                    && albums::is_photo(&message)
                {
                    if let Some(key) = albums::key(&message) {
                        state
                            .albums
                            .entry(key)
                            .or_default()
                            .note_image(&message, id, now);
                        state.offset = Some(next);
                        save_posts(&state_file, &state)?;
                        continue;
                    }
                }
                let normal_post = owner.is_some() && fresh && video_topic && message.is_video();
                if custom_time {
                    if owner.is_some() && fresh && video_topic {
                        state.offset = Some(next);
                        handle_post_time(
                            &client,
                            &api,
                            settings,
                            bot_number,
                            &state_file,
                            &mut state,
                            &message,
                        )?;
                        continue;
                    }
                } else if post || normal_post {
                    if let Some((owner, bot)) = owner
                        .zip(bot_number)
                        .filter(|_| fresh && (from_stock || video_topic))
                    {
                        let origin = if post {
                            let reply = message.reply_to_message.take().map(|reply| *reply);
                            reply.filter(|origin| {
                                origin.chat.id == chat
                                    && origin.message_thread_id == thread
                                    && origin.message_id > 0
                                    && origin.is_video()
                            })
                        } else {
                            Some(message)
                        };
                        state.offset = Some(next);
                        if let Some(origin) = origin {
                            let album = albums::key(&origin);
                            let key = TelegramRequest {
                                bot: bot.to_owned(),
                                chat,
                                update: id,
                            };
                            let result = if state.posts.len() >= 100 {
                                Err("Слишком много черновиков. Отмените ненужные черновики"
                                    .to_owned())
                            } else {
                                receive(
                                    &client,
                                    &api,
                                    &file_api,
                                    &dir,
                                    id,
                                    origin,
                                    settings,
                                    local,
                                    Some(bot),
                                )
                                .and_then(|mut items| {
                                    items.pop().ok_or("Не удалось получить видео".to_owned())
                                })
                            };
                            let draft = match result {
                                Ok(mut item) => {
                                    copy_stock_cover(&state.items, &mut item);
                                    if let (Some(album), Some(phone), Some(_)) = (
                                        album.filter(|_| item.cover.is_none()),
                                        settings.phone.as_ref(),
                                        item.path.as_ref(),
                                    ) {
                                        state.albums.entry(album).or_default().hold(
                                            albums::Pending {
                                                item,
                                                request: Some(albums::Request {
                                                    owner,
                                                    phone: phone.clone(),
                                                    thread: settings.video_topic,
                                                }),
                                            },
                                            jobs::now(),
                                        );
                                        save_posts(&state_file, &state)?;
                                        continue;
                                    }
                                    Draft::from_item(key, item, settings, owner, now)
                                }
                                Err(error) => Err(error),
                            };
                            match draft {
                                Ok(draft) => {
                                    add_draft(&client, &api, &state_file, &mut state, draft, tx)?;
                                    changed = true;
                                }
                                Err(error) => bot_post::send_text(&client, &api, settings, error),
                            }
                        } else {
                            bot_post::send_text(
                                &client,
                                &api,
                                settings,
                                "Ответьте командой /post на видео в этой теме".into(),
                            );
                        }
                        save_posts(&state_file, &state)?;
                        continue;
                    }
                }
                let parsed = message
                    .text
                    .as_deref()
                    .and_then(|text| bot::parse_command(text, &bot_name));
                if parsed.is_none() {
                    // Команда с ошибкой в аргументах: подсказать владельцу, а не
                    // сохранять её как ссылку.
                    let word = message
                        .text
                        .as_deref()
                        .and_then(|text| text.trim().split_whitespace().next())
                        .filter(|word| word.starts_with('/') && !word.contains('@'));
                    if let Some(word) = word.filter(|_| {
                        settings.permits_command(
                            message.sender.as_ref().map(|user| user.id),
                            thread,
                        )
                    }) {
                        state.offset = Some(next);
                        crate::prefs::write_at(&state_file, &state)
                            .map_err(|_| "Не удалось сохранить позицию команд Telegram")?;
                        if changed {
                            let _ = tx.send(Event::Added(state.items.clone()));
                            changed = false;
                        }
                        let _ = tx.send(Event::Command {
                            command: bot::Command::Unknown(
                                word.trim_start_matches('/').to_owned(),
                            ),
                            thread,
                        });
                        continue;
                    }
                }
                if let Some(command) = parsed {
                    if settings.permits_command(message.sender.as_ref().map(|user| user.id), thread)
                        && (!command.mutates()
                            || crate::jobs::now().saturating_sub(message.date) <= 900)
                    {
                        // Claim state-changing updates before dispatch to avoid repeating on restart.
                        state.offset = Some(next);
                        crate::prefs::write_at(&state_file, &state)
                            .map_err(|_| "Не удалось сохранить позицию команд Telegram")?;
                        if changed {
                            let _ = tx.send(Event::Added(state.items.clone()));
                            changed = false;
                        }
                        let _ = tx.send(Event::Command { command, thread });
                        continue;
                    }
                } else {
                    let is_video = message.is_video();
                    let topic = if is_video {
                        settings.video_topic
                    } else {
                        settings.links_topic
                    };
                    let from_stock = is_video
                        && settings.stock_topic.is_some()
                        && settings.stock_topic == thread;
                    let from_archive =
                        settings.archive_topic.is_some() && settings.archive_topic == thread;
                    if !from_archive && (from_stock || bot::belongs(topic, thread)) {
                        let album = if is_video && fresh {
                            albums::key(&message)
                        } else {
                            None
                        };
                        for item in receive(
                            &client,
                            &api,
                            &file_api,
                            &dir,
                            id,
                            message,
                            settings,
                            local,
                            bot_id(token),
                        )? {
                            if let Some(key) = album.as_ref().filter(|_| item.path.is_some()) {
                                state.albums.entry(key.clone()).or_default().hold(
                                    albums::Pending {
                                        item,
                                        request: None,
                                    },
                                    jobs::now(),
                                );
                            } else {
                                add_item(&mut state, item);
                                changed = true;
                            }
                        }
                    }
                }
            }
            state.offset = Some(next);
            crate::prefs::write_at(&state_file, &state)
                .map_err(|_| "Не удалось сохранить входящее сообщение Telegram")?;
        }
        changed |= finish_albums(
            &client,
            &api,
            &file_api,
            &dir,
            &state_file,
            settings,
            local,
            bot_number,
            &mut state,
            tx,
        )?;
        if changed {
            let _ = tx.send(Event::Added(state.items.clone()));
        }
    }
    finish(&outgoing, &client, &api, chat)
}

fn add_item(state: &mut State, item: Item) {
    state.items.insert(0, item);
    state.items.truncate(500);
}

fn copy_stock_cover(items: &[Item], item: &mut Item) {
    let Some(source) = &item.source else { return };
    if let Some(old) = items
        .iter()
        .find(|old| old.source.as_ref() == Some(source) && old.cover.is_some())
    {
        item.cover = old.cover.clone();
        if item.caption.trim().is_empty() {
            item.caption = old.caption.clone();
        }
    }
}

fn add_draft(
    client: &ureq::Agent,
    api: &str,
    state_file: &Path,
    state: &mut State,
    draft: Draft,
    tx: &mpsc::Sender<Event>,
) -> Result<(), String> {
    let id = draft.key.update;
    add_item(state, draft.item.clone());
    state.posts.insert(id, draft);
    save_posts(state_file, state)?;
    match bot_post::send_card(client, api, &state.posts[&id]) {
        Ok(message) => state.posts.get_mut(&id).unwrap().message = Some(message),
        Err(error) => {
            state.posts.remove(&id);
            let _ = tx.send(Event::Delivery(error));
        }
    }
    save_posts(state_file, state)
}

fn finish_albums(
    client: &ureq::Agent,
    api: &str,
    file_api: &str,
    media: &Path,
    state_file: &Path,
    settings: &Settings,
    local: bool,
    bot: Option<&str>,
    state: &mut State,
    tx: &mpsc::Sender<Event>,
) -> Result<bool, String> {
    let now = jobs::now();
    let ready: Vec<_> = state
        .albums
        .iter()
        .filter(|(_, album)| album.ready(now))
        .map(|(key, _)| key.clone())
        .collect();
    let mut changed = false;
    for key in ready {
        if let Err(error) = state
            .albums
            .get_mut(&key)
            .unwrap()
            .receive_cover(client, api, file_api, media, settings, local)
        {
            let _ = tx.send(Event::Delivery(format!(
                "Обложка из Telegram пропущена · {error}"
            )));
        }
        while let Some((id, mut pending)) = state.albums.get_mut(&key).unwrap().pending.pop_first()
        {
            state.albums[&key].apply(&mut pending.item);
            let request = pending.request.filter(|request| {
                settings.phone.as_deref() == Some(&request.phone)
                    && settings.video_topic == request.thread
                    && settings.permits_post_owner(Some(request.owner))
            });
            if let Some((request, bot)) = request.zip(bot) {
                if state.posts.len() >= 100 {
                    bot_post::send_text(
                        client,
                        api,
                        settings,
                        "Слишком много черновиков. Отмените ненужные черновики".into(),
                    );
                    add_item(state, pending.item);
                } else {
                    let request_key = TelegramRequest {
                        bot: bot.to_owned(),
                        chat: settings.chat,
                        update: id,
                    };
                    match Draft::from_item(
                        request_key,
                        pending.item.clone(),
                        settings,
                        request.owner,
                        now,
                    ) {
                        Ok(draft) => add_draft(client, api, state_file, state, draft, tx)?,
                        Err(error) => {
                            bot_post::send_text(client, api, settings, error);
                            add_item(state, pending.item);
                        }
                    }
                }
            } else {
                add_item(state, pending.item);
            }
            changed = true;
            save_posts(state_file, state)?;
        }
    }
    let previous = state.albums.len();
    state.albums.retain(|_, album| !album.expired(now));
    if changed || state.albums.len() != previous {
        save_posts(state_file, state)?;
    }
    Ok(changed)
}

fn save_posts(path: &Path, state: &State) -> Result<(), String> {
    crate::prefs::write_at(path, state)
        .map_err(|_| "Не удалось сохранить черновики Telegram".to_owned())
}

fn parse_link_callback(value: &str) -> Option<(String, i8)> {
    let (id, mark) = value.strip_prefix("link:")?.rsplit_once(':')?;
    let mark = match mark {
        "1" => 1,
        "-1" => -1,
        _ => return None,
    };
    (id.len() == 16 && id.chars().all(|character| character.is_ascii_hexdigit()))
        .then(|| (id.to_owned(), mark))
}

/// Кнопки оценки ссылок в подборке: «👍» и «👎» снимаются повторным нажатием.
fn handle_link_callback(
    client: &ureq::Agent,
    api: &str,
    settings: &Settings,
    callback: Callback,
) -> Result<(), String> {
    let Some((id, value)) = callback.data.as_deref().and_then(parse_link_callback) else {
        bot_post::answer(client, api, &callback.id, "Кнопка устарела");
        return Ok(());
    };
    if !settings.is_owner(Some(callback.sender.id)) {
        bot_post::answer(client, api, &callback.id, "Оценивать ссылки может владелец");
        return Ok(());
    }
    let mut items = match crate::library::load() {
        Ok(items) => items,
        Err(_) => {
            bot_post::answer(client, api, &callback.id, "Подборка ссылок недоступна");
            return Ok(());
        }
    };
    let answer = match crate::library::rate(&mut items, &id, value) {
        Ok(true) => "Оценка сохранена",
        Ok(false) => "Оценка снята",
        Err(error) => {
            bot_post::answer(client, api, &callback.id, &error);
            return Ok(());
        }
    };
    if crate::library::save(&items).is_err() {
        bot_post::answer(client, api, &callback.id, "Оценка не сохранена");
        return Ok(());
    }
    bot_post::answer(client, api, &callback.id, answer);
    Ok(())
}

fn handle_post_callback(
    client: &ureq::Agent,
    api: &str,
    settings: &Settings,
    bot_id: Option<&str>,
    path: &Path,
    state: &mut State,
    callback: Callback,
) -> Result<(), String> {
    if callback
        .data
        .as_deref()
        .is_some_and(|data| data.starts_with("link:"))
    {
        return handle_link_callback(client, api, settings, callback);
    }
    let Some((id, action)) = callback.data.as_deref().and_then(bot_post::callback) else {
        return save_posts(path, state);
    };
    let respond = |text| bot_post::answer(client, api, &callback.id, text);
    if !settings.permits_post_owner(Some(callback.sender.id)) {
        save_posts(path, state)?;
        respond("Черновик может подтвердить владелец");
        return Ok(());
    }
    let Some(draft) = state.posts.get_mut(&id).filter(|draft| {
        draft.permitted(settings, bot_id)
            && draft.owner == callback.sender.id
            && callback.message.as_ref().is_some_and(|message| {
                message.chat.id == draft.key.chat
                    && message.message_thread_id == draft.thread
                    && draft.message == Some(message.message_id)
            })
    }) else {
        save_posts(path, state)?;
        respond("Черновик уже обработан или недоступен");
        return Ok(());
    };
    if draft.at.is_some() {
        save_posts(path, state)?;
        respond("Черновик уже подтверждён");
        return Ok(());
    }
    let now = jobs::now();
    if draft.expired(now) || matches!(action, Action::Cancel) {
        let cancelled = matches!(action, Action::Cancel);
        if let Some(draft) = state.posts.remove(&id) {
            save_posts(path, state)?;
            let status = if cancelled {
                "Черновик отменён"
            } else {
                "Срок черновика истёк"
            };
            respond(status);
            bot_post::edit_card(client, api, &draft, Some(status));
        }
        return Ok(());
    }
    let (answer, edit) = match action {
        Action::Target(platform, true) => ("", draft.targets.insert(platform)),
        Action::Target(platform, false) => ("", draft.targets.remove(&platform)),
        Action::Audience(choice) => {
            let changed = draft.audience != Some(choice);
            draft.audience = Some(choice);
            ("", changed)
        }
        Action::Schedule(delay) => match draft.confirm(now + delay) {
            Ok(()) => ("Добавляю в очередь", false),
            Err(error) => (error, false),
        },
        Action::Exact(at) if at > now && at - now <= 2 * 86400 => match draft.confirm(at) {
            Ok(()) => ("Добавляю в очередь", false),
            Err(error) => (error, false),
        },
        Action::Exact(_) => ("Это время уже недоступно", false),
        Action::Suggested => match draft.suggested.filter(|time| *time > now) {
            Some(time) => match draft.confirm(time) {
                Ok(()) => ("Добавляю в очередь", false),
                Err(error) => (error, false),
            },
            None => ("Время из подписи уже прошло", false),
        },
        Action::Custom => (
            "Ответьте на черновик: /time ГГГГ-ММ-ДД ЧЧ:ММ. Используется местное время Windows.",
            false,
        ),
        Action::Cancel => return Ok(()),
    };
    save_posts(path, state)?;
    respond(answer);
    if edit {
        bot_post::edit_card(client, api, &state.posts[&id], None);
    }
    Ok(())
}

fn handle_post_time(
    client: &ureq::Agent,
    api: &str,
    settings: &Settings,
    bot_id: Option<&str>,
    path: &Path,
    state: &mut State,
    message: &Message,
) -> Result<(), String> {
    let draft = message.reply_to_message.as_ref().and_then(|origin| {
        if origin.chat.id != settings.chat || origin.message_thread_id != settings.video_topic {
            return None;
        }
        state.posts.values_mut().find(|draft| {
            draft.permitted(settings, bot_id)
                && draft.at.is_none()
                && !draft.expired(jobs::now())
                && draft.message == Some(origin.message_id)
        })
    });
    let text = if let Some(draft) = draft {
        let time = message
            .text
            .as_deref()
            .unwrap_or_default()
            .trim()
            .split_once(char::is_whitespace)
            .map_or("", |(_, rest)| rest.trim());
        match jobs::schedule_time(time, 0).and_then(|at| {
            if time.is_empty() {
                return Err("Укажите местное время Windows в формате ГГГГ-ММ-ДД ЧЧ:ММ".into());
            }
            draft.confirm(at).map_err(str::to_owned)
        }) {
            Ok(()) => "Добавляю в очередь".to_owned(),
            Err(error) => error,
        }
    } else {
        "Ответьте командой /time ГГГГ-ММ-ДД ЧЧ:ММ на активный черновик".to_owned()
    };
    save_posts(path, state)?;
    bot_post::send_text(client, api, settings, text);
    Ok(())
}

pub(crate) fn decode<T: serde::de::DeserializeOwned>(
    mut response: ureq::http::Response<ureq::Body>,
) -> Result<T, String> {
    let mut data = Vec::new();
    response
        .body_mut()
        .as_reader()
        .take(2_000_001)
        .read_to_end(&mut data)
        .map_err(|_| "Не удалось прочитать ответ Bot API")?;
    if data.len() > 2_000_000 {
        return Err("Слишком большой ответ Bot API".into());
    }
    let decoded: Envelope<T> =
        serde_json::from_slice(&data).map_err(|_| "Некорректный ответ Bot API")?;
    if !decoded.ok {
        return Err("Bot API вернул ошибку".into());
    }
    decoded.result.ok_or("В ответе Bot API нет данных".into())
}

fn receive(
    client: &ureq::Agent,
    api: &str,
    file_api: &str,
    dir: &Path,
    id: i64,
    message: Message,
    settings: &Settings,
    local: bool,
    bot: Option<&str>,
) -> Result<Vec<Item>, String> {
    let caption = message.caption.unwrap_or_default();
    let thread = message.message_thread_id;
    let video = message
        .video
        .or(message.animation)
        .or_else(|| message.document.filter(Video::is_video_document));
    if let Some(video) = video {
        let limit = if local {
            bot::LOCAL_LIMIT
        } else {
            bot::CLOUD_LIMIT
        };
        let rejected = || {
            vec![Item {
                id,
                date: message.date,
                title: format!("Видео превышает {} МБ", limit / (1024 * 1024)),
                caption: caption.clone(),
                path: None,
                link: None,
                thread,
                source: None,
                cover: None,
            }]
        };
        if video.file_size.is_some_and(|size| size > limit) {
            return Ok(rejected());
        }
        let remote = file_info(client, api, &video.file_id)?;
        if remote.file_size.is_some_and(|size| size > limit) {
            return Ok(rejected());
        }
        let remote_path = remote
            .file_path
            .as_deref()
            .ok_or("Bot API не вернул путь к файлу")?;
        let ext = extension(video.file_name.as_deref().unwrap_or(remote_path));
        let path = dir.join(format!("telegram-{id}.{ext}"));
        save_media(
            client,
            file_api,
            &path,
            remote_path,
            remote.file_size.or(video.file_size),
            limit,
            settings,
            local,
        )?;
        let source = if settings.stock_topic.is_some()
            && settings.stock_topic == thread
            && message.message_id > 0
        {
            if let Some((bot, topic)) = bot.zip(thread) {
                let (fingerprint, _) = crate::posting::fingerprint(&path, || false)
                    .map_err(|_| "Не удалось проверить видео из запасов Telegram")?;
                Some(crate::posting::TelegramSource {
                    bot: bot.to_owned(),
                    chat: message.chat.id,
                    message: message.message_id,
                    topic,
                    posted: message.date,
                    fingerprint,
                })
            } else {
                None
            }
        } else {
            None
        };
        Ok(vec![Item {
            id,
            date: message.date,
            title: video.file_name.unwrap_or_else(|| format!("Видео {id}")),
            caption,
            path: Some(path),
            link: None,
            thread,
            source,
            cover: None,
        }])
    } else {
        let text = message.text.as_deref().unwrap_or_default();
        let hidden = message
            .entities
            .into_iter()
            .filter(|entity| entity.kind == "text_link")
            .filter_map(|entity| entity.url);
        let mut unique = std::collections::BTreeSet::new();
        let note = text
            .split_whitespace()
            .filter(|word| !word.contains("://"))
            .collect::<Vec<_>>()
            .join(" ");
        Ok(plain_links(text)
            .map(str::to_owned)
            .chain(hidden)
            .filter(|link| is_web_link(link))
            .filter(|link| unique.insert(link.clone()))
            .take(20)
            .map(|link| Item {
                id,
                date: message.date,
                title: "Ссылка".into(),
                caption: note.clone(),
                path: None,
                link: Some(link),
                thread,
                source: None,
                cover: None,
            })
            .collect())
    }
}

fn file_info(client: &ureq::Agent, api: &str, file_id: &str) -> Result<FileInfo, String> {
    let response = client
        .get(&format!("{api}/getFile"))
        .query("file_id", file_id)
        .call()
        .map_err(|_| "Bot API не выдал путь к файлу")?;
    decode(response)
}

fn save_media(
    client: &ureq::Agent,
    file_api: &str,
    path: &Path,
    remote: &str,
    size: Option<u64>,
    limit: u64,
    settings: &Settings,
    local: bool,
) -> Result<(), String> {
    if local && Path::new(remote).is_absolute() {
        if settings.media_root.trim().is_empty() {
            return Err("Укажите разрешённую папку файлов локального Bot API".into());
        }
        let actual = bot::local_media(Path::new(settings.media_root.trim()), Path::new(remote))?;
        let file = std::fs::File::open(actual)
            .map_err(|_| "Не удалось открыть файл локального Bot API")?;
        return store(path, file, size, limit)
            .map_err(|_| "Не удалось сохранить полное вложение Telegram".into());
    }
    if !safe_remote(remote) {
        return Err("Неподдерживаемый путь файла Bot API".into());
    }
    let mut response = client
        .get(&format!("{file_api}/{remote}"))
        .call()
        .map_err(|_| "Не удалось скачать вложение Telegram")?;
    store(path, response.body_mut().as_reader(), size, limit)
        .map_err(|_| "Не удалось сохранить полное вложение Telegram".into())
}

fn plain_links(text: &str) -> impl Iterator<Item = &str> {
    text.split_whitespace()
        .map(|word| word.trim_matches(|ch: char| "()[]<>,!".contains(ch) || ch == '"'))
        .filter(|word| is_web_link(word))
}

fn is_web_link(word: &str) -> bool {
    word.len() <= 2048 && (word.starts_with("https://") || word.starts_with("http://"))
}

fn known_extension(name: &str) -> Option<&str> {
    Path::new(name)
        .extension()
        .and_then(|ext| ext.to_str())
        .filter(|ext| {
            ["mp4", "mov", "m4v", "mkv", "webm", "avi", "3gp"]
                .iter()
                .any(|allowed| ext.eq_ignore_ascii_case(allowed))
        })
}

fn extension(name: &str) -> &str {
    known_extension(name).unwrap_or("mp4")
}

fn safe_remote(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 512
        && value.split('/').all(|segment| {
            !segment.is_empty()
                && segment != "."
                && segment != ".."
                && segment
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.')
        })
}

fn store(path: &Path, source: impl Read, expected: Option<u64>, limit: u64) -> io::Result<()> {
    let temporary = path.with_extension("part");
    let mut target = std::fs::File::create(&temporary)?;
    let result = (|| -> io::Result<()> {
        let count = io::copy(&mut source.take(limit + 1), &mut target)?;
        if count == 0 || count > limit || expected.is_some_and(|length| length != count) {
            return Err(io::Error::other("Incomplete or oversized Telegram file"));
        }
        target.flush()?;
        target.sync_all()
    })();
    drop(target);
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
        return result;
    }
    std::fs::rename(temporary, path)
}

#[cfg(test)]
#[path = "inbox_post_test.rs"]
mod post_tests;

#[cfg(test)]
mod tests {
    #[test]
    fn rejects_paths_and_preserves_links_for_manual_review() {
        assert!(!super::safe_remote("../private"));
        assert!(!super::safe_remote("https://example.test/a"));
        assert!(!super::safe_remote("video/%2e%2e"));
        assert!(super::safe_remote("videos/file_123.mp4"));
        assert_eq!(
            super::plain_links("Пример (https://example.test/a)").next(),
            Some("https://example.test/a")
        );
        assert_eq!(super::extension("unsafe.exe"), "mp4");
    }
    #[test]
    fn chat_allowlist_ignores_other_sources() {
        let sample = r#"[
            {"update_id":23,"message":{"date":100,"chat":{"id":17},"text":"https://example.test/a"}},
            {"update_id":24,"channel_post":{"date":101,"chat":{"id":-20},"caption":"Пример","video":{"file_id":"fixture","file_size":150}}}
        ]"#;
        let mut updates: Vec<super::Update> = serde_json::from_str(sample).unwrap();
        let video = updates.pop().unwrap().permitted_message(-20).unwrap();
        assert_eq!(video.video.unwrap().file_size, Some(150));
        assert!(updates.pop().unwrap().permitted_message(-20).is_none());
    }
    #[test]
    fn loopback_poll_routes_topics_and_answers_only_owner() {
        use super::*;
        use std::{net::TcpListener, time::Instant};
        let address = TcpListener::bind("127.0.0.1:0").unwrap();
        address.set_nonblocking(true).unwrap();
        let base = format!("http://{}", address.local_addr().unwrap());
        let root = std::env::temp_dir().join(format!(
            "phonehub-bot-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&root).unwrap();
        let storage = Storage {
            state: root.join("state.json"),
            media: root.join("media"),
        };
        let quit = Arc::new(AtomicBool::new(false));
        let running = quit.clone();
        let server = std::thread::spawn(move || {
            let end = Instant::now() + Duration::from_secs(8);
            let mut observed = false;
            let mut digest = false;
            while Instant::now() < end && !running.load(Ordering::Acquire) {
                let (mut socket, _) = match address.accept() {
                    Ok(pair) => pair,
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(20));
                        continue;
                    }
                    Err(e) => panic!("{e}"),
                };
                socket.set_nonblocking(false).unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut data = Vec::new();
                let mut buffer = [0; 512];
                let start = loop {
                    let n = socket.read(&mut buffer).unwrap();
                    assert!(n > 0);
                    data.extend_from_slice(&buffer[..n]);
                    if let Some(i) = data.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&data[..i]).to_ascii_lowercase();
                        let count = head
                            .lines()
                            .find_map(|line| line.strip_prefix("content-length:"))
                            .map_or(0, |v| v.trim().parse::<usize>().unwrap());
                        if data.len() >= i + 4 + count {
                            break i + 4;
                        }
                    }
                };
                let head = String::from_utf8_lossy(&data[..start]);
                let now = crate::jobs::now();
                let result = if head.contains("/getMe ") {
                    serde_json::json!({"username":"FixtureBot"})
                } else if head.contains("/getUpdates") && !head.contains("offset=104") {
                    serde_json::json!([
                        {"update_id":100,"message":{"date":now,"chat":{"id":-50},"from":{"id":42},"message_thread_id":7,"text":"/status@fixturebot"}},
                        {"update_id":101,"message":{"date":now,"chat":{"id":-50},"from":{"id":99},"message_thread_id":7,"text":"/stop"}},
                        {"update_id":102,"message":{"date":now,"chat":{"id":-50},"from":{"id":42},"message_thread_id":11,"text":"https://example.test/one note","entities":[{"type":"text_link","url":"https://example.test/hidden"}]}},
                        {"update_id":103,"message":{"date":now,"chat":{"id":-50},"from":{"id":42},"message_thread_id":13,"text":"https://example.test/ignored"}}
                    ])
                } else if head.contains("/sendMessage ") {
                    let answer: serde_json::Value = serde_json::from_slice(&data[start..]).unwrap();
                    assert_eq!(answer["chat_id"], -50);
                    if answer["message_thread_id"] == 7 {
                        assert_eq!(answer["text"], "Ответ локального стенда");
                        observed = true;
                    } else {
                        assert_eq!(answer["message_thread_id"], 19);
                        assert_eq!(answer["link_preview_options"]["is_disabled"], true);
                        assert!(answer["text"]
                            .as_str()
                            .unwrap()
                            .contains("https://example.test/one"));
                        assert!(answer["text"]
                            .as_str()
                            .unwrap()
                            .contains("https://example.test/hidden"));
                        digest = true;
                    }
                    serde_json::json!({"message_id":19})
                } else {
                    std::thread::sleep(Duration::from_millis(70));
                    serde_json::json!([])
                };
                let body = serde_json::json!({"ok":true,"result":result}).to_string();
                write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
                if observed && digest {
                    break;
                }
            }
            observed && digest
        });
        let (events, rx) = mpsc::channel();
        let (writer, outgoing) = mpsc::sync_channel(4);
        let settings = Settings {
            chat: -50,
            owner: Some(42),
            commands: true,
            phone: Some("fixture".into()),
            commands_topic: Some(7),
            links_topic: Some(11),
            endpoint: base,
            digest: crate::digest::Settings {
                share_saved: true,
                topic: Some(19),
                minimum: 1,
                since: 200,
                times: vec!["21:00".into()],
            },
            ..Settings::default()
        };
        let stop = quit.clone();
        let client = std::thread::spawn(move || {
            poll_at("fixture", &settings, &stop, &events, outgoing, storage)
        });
        let mut commands = 0;
        let mut links = Vec::new();
        for _ in 0..5 {
            match rx.recv_timeout(Duration::from_secs(2)) {
                Ok(Event::Command { command, thread }) => {
                    assert_eq!(command, bot::Command::Status);
                    commands += 1;
                    writer
                        .send(Outbound::Reply(bot::Reply {
                            text: "Ответ локального стенда".into(),
                            thread,
                            buttons: Vec::new(),
                        }))
                        .unwrap();
                }
                Ok(Event::Added(items)) => {
                    links = items;
                    break;
                }
                Ok(_) => {}
                Err(_) => break,
            }
        }
        let selection = links
            .iter()
            .map(|item| crate::library::Link {
                address: item.link.as_ref().unwrap().clone(),
                network: "Fixture".into(),
                note: item.caption.clone(),
                source: "fixture".into(),
                first_seen: item.date,
                rating: 0,
            })
            .collect::<Vec<_>>();
        writer
            .send(Outbound::Digest(crate::digest::Request {
                mode: crate::digest::Mode::Scheduled(300),
                thread: Some(19),
                links: selection,
            }))
            .unwrap();
        let delivered = server.join().unwrap();
        quit.store(true, Ordering::Release);
        let _ = client.join().unwrap();
        assert!(delivered);
        assert_eq!(commands, 1);
        assert_eq!(links.len(), 2);
        let persisted: State =
            serde_json::from_slice(&std::fs::read(root.join("state.json")).unwrap()).unwrap();
        assert_eq!(persisted.offset, Some(104));
        assert_eq!(persisted.digest[&19].delivered.len(), 2);
        assert_eq!(persisted.digest[&19].last_slot, Some(300));
        std::fs::remove_file(root.join("state.json")).unwrap();
        std::fs::remove_dir(root.join("media")).unwrap();
        std::fs::remove_dir(root).unwrap();
    }

    #[test]
    fn validates_bot_id_without_accepting_url_delimiters() {
        assert_eq!(super::bot_id("123:AbCdEf_123-LongSecret01"), Some("123"));
        assert!(super::bot_id("123:AbCdEf_123-LongSecret01/path").is_none());
    }
}
