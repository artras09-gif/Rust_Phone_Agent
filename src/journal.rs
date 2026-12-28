use serde::{Deserialize, Serialize};
use std::io::{self, BufRead, Write};

#[derive(Serialize, Deserialize)]
struct Entry {
    at: u64,
    kind: String,
    port: String,
    message: String,
}

fn print(entry: &Entry) -> String {
    let time = i64::try_from(entry.at)
        .ok()
        .and_then(|seconds| chrono::DateTime::<chrono::Utc>::from_timestamp(seconds, 0))
        .map(|date| {
            date.with_timezone(&chrono::Local)
                .format("%d.%m %H:%M:%S")
                .to_string()
        })
        .unwrap_or_default();
    format!(
        "{time} · {} · {} · {}",
        entry.kind, entry.port, entry.message
    )
}

pub fn load() -> io::Result<std::collections::VecDeque<String>> {
    let mut result = std::collections::VecDeque::new();
    for file in ["usb-history.previous.jsonl", "usb-history.jsonl"] {
        let path = crate::prefs::data_path(file)?;
        if let Ok(source) = std::fs::File::open(path) {
            for line in io::BufReader::new(source).lines() {
                let line = line?;
                if let Ok(entry) = serde_json::from_str::<Entry>(&line) {
                    if result.len() >= 200 {
                        result.pop_front();
                    }
                    result.push_back(print(&entry));
                }
            }
        }
    }
    Ok(result)
}

pub fn add(kind: &str, port: &str, message: &str) -> io::Result<String> {
    let entry = Entry {
        at: crate::jobs::now(),
        kind: kind.into(),
        port: port.into(),
        message: message.chars().take(360).collect(),
    };
    let path = crate::prefs::data_path("usb-history.jsonl")?;
    if std::fs::metadata(&path).is_ok_and(|meta| meta.len() >= 2_000_000) {
        let previous = crate::prefs::data_path("usb-history.previous.jsonl")?;
        std::fs::rename(&path, &previous)?;
    }
    let mut bytes = serde_json::to_vec(&entry)?;
    bytes.push(b'\n');
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    file.write_all(&bytes)?;
    Ok(print(&entry))
}
