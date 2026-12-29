use super::{file_info, save_media, Item, Message, Settings};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::Path};

const WAIT_SECONDS: u64 = 3;
pub(super) const RETAIN_SECONDS: u64 = 15 * 60;

#[derive(Default, Serialize, Deserialize)]
pub(super) struct Album {
    updated: u64,
    image: Option<Image>,
    caption: String,
    cover: Option<crate::cover::Asset>,
    pub pending: BTreeMap<i64, Pending>,
}

#[derive(Serialize, Deserialize)]
struct Image {
    update: i64,
    file_id: String,
    size: Option<u64>,
    extension: String,
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Pending {
    pub item: Item,
    pub request: Option<Request>,
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Request {
    pub owner: i64,
    pub phone: String,
    pub thread: Option<i64>,
}

pub(super) fn key(message: &Message) -> Option<String> {
    let group = message.media_group_id.as_deref()?;
    if group.is_empty()
        || group.len() > 100
        || !group
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return None;
    }
    let part = |value: Option<i64>| value.map(|value| value.to_string()).unwrap_or_default();
    Some(format!(
        "{}:{}:{group}",
        part(message.message_thread_id),
        part(message.sender_id())
    ))
}

pub(super) fn is_photo(message: &Message) -> bool {
    !message.photo.is_empty()
        || message.document.as_ref().is_some_and(|doc| {
            image_extension(doc.file_name.as_deref(), doc.mime_type.as_deref()).is_some()
        })
}

impl Album {
    pub fn hold(&mut self, pending: Pending, now: u64) {
        self.note_caption(&pending.item.caption);
        self.updated = now;
        self.pending.insert(pending.item.id, pending);
    }

    pub fn note_image(&mut self, message: &Message, update: i64, now: u64) {
        self.updated = now;
        self.note_caption(message.caption.as_deref().unwrap_or_default());
        if self.image.is_some() || self.cover.is_some() {
            return;
        }
        self.image = if !message.photo.is_empty() {
            message
                .photo
                .iter()
                .filter(|photo| {
                    photo
                        .file_size
                        .is_none_or(|size| size <= super::bot::CLOUD_LIMIT)
                })
                .max_by_key(|photo| u64::from(photo.width) * u64::from(photo.height))
                .map(|photo| Image {
                    update,
                    file_id: photo.file_id.clone(),
                    size: photo.file_size,
                    extension: "jpg".into(),
                })
        } else {
            message.document.as_ref().and_then(|doc| {
                let extension =
                    image_extension(doc.file_name.as_deref(), doc.mime_type.as_deref())?;
                Some(Image {
                    update,
                    file_id: doc.file_id.clone(),
                    size: doc.file_size,
                    extension: extension.into(),
                })
            })
        };
    }

    fn note_caption(&mut self, caption: &str) {
        if self.caption.trim().is_empty() && !caption.trim().is_empty() {
            self.caption = caption.chars().take(4000).collect();
        }
    }

    pub fn ready(&self, now: u64) -> bool {
        !self.pending.is_empty()
            && (self.cover.is_some()
                || self.image.is_some()
                || now.saturating_sub(self.updated) >= WAIT_SECONDS)
    }

    pub fn expired(&self, now: u64) -> bool {
        self.pending.is_empty() && now.saturating_sub(self.updated) > RETAIN_SECONDS
    }

    pub fn apply(&self, item: &mut Item) {
        if item.caption.trim().is_empty() {
            item.caption = self.caption.clone();
        }
        if item.cover.is_none() {
            item.cover = self.cover.clone();
        }
    }

    pub fn receive_cover(
        &mut self,
        client: &ureq::Agent,
        api: &str,
        file_api: &str,
        dir: &Path,
        settings: &Settings,
        local: bool,
    ) -> Result<(), String> {
        let Some(image) = self.image.take() else {
            return Ok(());
        };
        let limit = super::bot::CLOUD_LIMIT;
        if image.size.is_some_and(|size| size > limit) {
            return Err("Обложка превышает 20 МБ".into());
        }
        let remote = file_info(client, api, &image.file_id)?;
        let size = remote.file_size.or(image.size);
        if size.is_some_and(|size| size > limit) {
            return Err("Обложка превышает 20 МБ".into());
        }
        let incoming = remote
            .file_path
            .as_deref()
            .ok_or("Bot API не вернул путь к обложке")?;
        let path = dir.join(format!(
            "telegram-cover-{}.{}",
            image.update, image.extension
        ));
        save_media(
            client, file_api, &path, incoming, size, limit, settings, local,
        )?;
        match crate::cover::Asset::from_path(&path) {
            Ok(asset) => self.cover = Some(asset),
            Err(error) => {
                let _ = std::fs::remove_file(&path);
                return Err(error.to_string());
            }
        }
        Ok(())
    }
}

fn image_extension(name: Option<&str>, mime: Option<&str>) -> Option<&'static str> {
    let extension = name
        .and_then(|name| Path::new(name).extension()?.to_str())
        .map(str::to_ascii_lowercase);
    match (extension.as_deref(), mime) {
        (Some("jpg" | "jpeg"), _) | (_, Some("image/jpeg")) => Some("jpg"),
        (Some("png"), _) | (_, Some("image/png")) => Some("png"),
        (Some("webp"), _) | (_, Some("image/webp")) => Some("webp"),
        _ => None,
    }
}
