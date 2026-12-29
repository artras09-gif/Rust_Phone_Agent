use serde::{Deserialize, Serialize};
use std::io;

#[derive(Clone, Serialize, Deserialize)]
pub struct Link {
    pub address: String,
    pub network: String,
    pub note: String,
    pub source: String,
    pub first_seen: u64,
    pub rating: i8,
}

#[derive(Clone, Deserialize)]
pub struct PhoneLink {
    pub id: String,
    pub address: String,
    #[serde(default)]
    pub note: String,
}

/// Короткий идентификатор ссылки для кнопок Telegram (16 символов).
pub fn link_id(address: &str) -> String {
    use sha2::{Digest, Sha256};
    let full = format!("{:x}", Sha256::digest(address.as_bytes()));
    full[..16].to_owned()
}

/// Оценить ссылку: 1 — нравится, -1 — не нравится. Повторное нажатие той же
/// оценки снимает её. Возвращает, осталась ли оценка.
pub fn rate(items: &mut [Link], id: &str, value: i8) -> Result<bool, String> {
    if !matches!(value, 1 | -1) {
        return Err("Оценка может быть только «нравится» или «не нравится»".into());
    }
    let Some(link) = items
        .iter_mut()
        .find(|link| link_id(&link.address) == id)
    else {
        return Err("Ссылка уже не в подборке".into());
    };
    link.rating = if link.rating == value { 0 } else { value };
    Ok(link.rating != 0)
}

pub fn load() -> io::Result<Vec<Link>> {
    crate::prefs::read("links.json")
}
pub fn save(items: &[Link]) -> io::Result<()> {
    crate::prefs::write("links.json", &items)
}

pub fn normalize(address: &str) -> Result<(String, String), String> {
    let address = address.trim();
    if address.len() > 4096 {
        return Err("Ссылка слишком длинная".into());
    }
    let mut url = url::Url::parse(address).map_err(|_| "Укажите полный HTTP-адрес".to_string())?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err("Ссылка должна быть HTTP или HTTPS без логина и пароля".into());
    }
    let network = network(url.host_str().ok_or("У ссылки отсутствует домен")?);
    url.set_fragment(None);
    let params = url
        .query_pairs()
        .filter(|(key, _)| {
            let key = key.to_ascii_lowercase();
            !key.starts_with("utm_")
                && !matches!(
                    key.as_str(),
                    "igshid" | "fbclid" | "gclid" | "is_from_webapp" | "is_copy_url"
                )
                && !(key == "si" && network == "YouTube")
        })
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect::<Vec<_>>();
    url.set_query(None);
    if !params.is_empty() {
        url.query_pairs_mut().extend_pairs(params);
    }
    let path = url.path().trim_end_matches('/').to_owned();
    if !path.is_empty() && path != url.path() {
        url.set_path(&path);
    }
    Ok((url.to_string(), network.into()))
}

fn network(host: &str) -> &'static str {
    for (name, domains) in [
        ("TikTok", &["tiktok.com"][..]),
        ("YouTube", &["youtube.com", "youtu.be"]),
        ("Instagram", &["instagram.com"]),
        ("Facebook", &["facebook.com", "fb.watch"]),
        ("Threads", &["threads.net", "threads.com"]),
        ("Telegram", &["t.me", "telegram.me"]),
        ("VK", &["vk.com", "vkvideo.ru"]),
        ("X", &["x.com", "twitter.com"]),
        ("Rutube", &["rutube.ru"]),
        ("Reddit", &["reddit.com"]),
        ("Pinterest", &["pinterest.com", "pin.it"]),
        ("Twitch", &["twitch.tv"]),
        ("Vimeo", &["vimeo.com"]),
        ("Дзен", &["dzen.ru"]),
        ("OK", &["ok.ru"]),
    ] {
        if domains.iter().any(|d| {
            host == *d
                || host
                    .strip_suffix(d)
                    .is_some_and(|prefix| prefix.ends_with('.'))
        }) {
            return name;
        }
    }
    "Другая площадка"
}

pub fn insert(
    items: &mut Vec<Link>,
    url: &str,
    note: &str,
    source: &str,
    timestamp: u64,
) -> Result<bool, String> {
    let (address, network) = normalize(url)?;
    if let Some(old) = items.iter_mut().find(|item| item.address == address) {
        if old.note.is_empty() && !note.trim().is_empty() {
            old.note = note.trim().chars().take(1000).collect();
            return Ok(true);
        }
        return Ok(false);
    }
    items.insert(
        0,
        Link {
            address,
            network,
            note: note.trim().chars().take(1000).collect(),
            source: source.chars().take(80).collect(),
            first_seen: timestamp,
            rating: 0,
        },
    );
    Ok(true)
}

#[cfg(test)]
mod tests {
    #[test]
    fn normalizes_without_losing_video_or_timestamp() {
        let (url, network) = super::normalize(
            "https://www.youtube.com/watch/?v=abc&t=22&si=track&utm_source=copy#note",
        )
        .unwrap();
        assert_eq!(url, "https://www.youtube.com/watch?v=abc&t=22");
        assert_eq!(network, "YouTube");
    }
    #[test]
    fn keeps_unique_links_and_rejects_non_web_urls() {
        let mut items = Vec::new();
        assert!(super::insert(&mut items, "https://tiktok.com/p/", "", "Telegram", 1).unwrap());
        assert!(!super::insert(
            &mut items,
            "https://tiktok.com/p?utm_source=x",
            "",
            "Телефон",
            2
        )
        .unwrap());
        assert!(
            super::insert(&mut items, "https://tiktok.com/p", "Заметка", "Телефон", 2).unwrap()
        );
        assert_eq!(items.len(), 1);
        assert!(super::normalize("file:///C:/Users").is_err());
        assert_eq!(super::network("notyoutube.com"), "Другая площадка");
    }

    #[test]
    fn toggles_link_rating_by_short_id() {
        let mut items = Vec::new();
        super::insert(&mut items, "https://tiktok.com/p/one", "", "Telegram", 1).unwrap();
        let id = super::link_id(&items[0].address);
        assert_eq!(id.len(), 16);
        assert!(super::rate(&mut items, &id, 1).unwrap());
        assert_eq!(items[0].rating, 1);
        assert!(!super::rate(&mut items, &id, 1).unwrap());
        assert_eq!(items[0].rating, 0);
        assert!(super::rate(&mut items, &id, -1).unwrap());
        assert_eq!(items[0].rating, -1);
        assert!(super::rate(&mut items, "0000000000000000", 1).is_err());
        assert!(super::rate(&mut items, &id, 0).is_err());
    }
}
