use crate::scenario::{FindAction, Scenario, Selector, Step};
use serde_json::{json, Value};

const TIKTOK: &str = "com.zhiliaoapp.musically";
const VIDEO: &str = "phonehub-qa.mp4";
const CAPTION: &str = "Тест маршрута через USB";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Screen {
    Contacts,
    Home,
    Camera,
    Gallery,
    Selected,
    Edit,
    Details,
}

struct Node {
    id: &'static str,
    text: &'static str,
    description: &'static str,
    clickable: bool,
}

impl Node {
    fn matches(&self, selector: &Selector) -> bool {
        selector.package == TIKTOK
            && selector.id.as_deref().is_none_or(|id| {
                id == self.id || id.strip_prefix("com.zhiliaoapp.musically:id/") == Some(self.id)
            })
            && selector.clickable.is_none_or(|clickable| clickable == self.clickable)
            && selector.text.as_deref().is_none_or(|text| {
                text.eq_ignore_ascii_case(self.text) || text.eq_ignore_ascii_case(self.description)
            })
            && selector.description.as_deref().is_none_or(|value| {
                value.eq_ignore_ascii_case(self.description)
            })
            && selector.contains.as_deref().is_none_or(|value| {
                let value = value.to_lowercase();
                self.text.to_lowercase().contains(&value)
                    || self.description.to_lowercase().contains(&value)
            })
            && selector.description_contains.as_deref().is_none_or(|value| {
                self.description.to_lowercase().contains(&value.to_lowercase())
            })
    }

    fn json(&self) -> Value {
        json!({
            "package": TIKTOK,
            "id": if self.id.is_empty() { String::new() } else { format!("{TIKTOK}:id/{}", self.id) },
            "text": self.text, "description": self.description, "clickable": self.clickable
        })
    }
}

struct Phone {
    screen: Screen,
    named_media: bool,
    foreign_newest: bool,
    opened: bool,
    caption_entered: bool,
    keyboard_hidden: bool,
    sound_removed: bool,
    final_checks: usize,
    clicks: Vec<&'static str>,
}

impl Phone {
    fn new(screen: Screen, named_media: bool) -> Self {
        Self {
            screen,
            named_media,
            foreign_newest: false,
            opened: false,
            caption_entered: false,
            keyboard_hidden: false,
            sound_removed: false,
            final_checks: 0,
            clicks: Vec::new(),
        }
    }

    fn nodes(&self) -> Vec<Node> {
        let node = |id, text, description, clickable| Node { id, text, description, clickable };
        match self.screen {
            Screen::Contacts => vec![
                node("csi", "Разрешите приложению доступ к контактам", "", false),
                node("", "Не разрешать", "", true),
            ],
            Screen::Home => vec![
                node("ipy", "", "Главная", true),
                node("ipv", "", "Создать", true),
            ],
            Screen::Camera => vec![
                node("lsq", "", "Снять видео", true),
                node("bib", "", "", true),
            ],
            Screen::Gallery => vec![
                node("qti", "Видео", "", true),
                node("eve", "", if self.named_media { VIDEO } else { "" }, true),
                node("dp3", if self.foreign_newest { "00:15" } else { "00:08" }, "", false),
                node("gs5", "00:08", "", false),
            ],
            Screen::Selected => vec![node("ojk", "Далее (1)", "", true)],
            Screen::Edit => {
                let mut nodes = vec![node("btn_next", "Далее", "", true)];
                if !self.sound_removed {
                    nodes.push(node("sound", "", "Удалить звук", true));
                }
                nodes
            }
            Screen::Details => {
                let mut nodes = vec![node("caption_edit", "", "Добавьте описание", true)];
                if self.caption_entered && self.keyboard_hidden {
                    nodes.push(node("btn_post", "Опубликовать", "", true));
                }
                nodes
            }
        }
    }

    fn handle(&mut self, command: &str) -> super::super::Result<String> {
        match command {
            "wake" => return Ok("OK".into()),
            "open com.zhiliaoapp.musically" => {
                self.opened = true;
                return Ok("OK".into());
            }
            "state" => {
                assert!(self.opened);
                return Ok(json!({"screen":true, "locked":false, "package":TIKTOK}).to_string());
            }
            "tree" => return Ok(Value::Array(self.nodes().iter().map(Node::json).collect()).to_string()),
            "cover_tree" => {
                let mut cells = Vec::new();
                for (index, node) in self.nodes().iter().enumerate() {
                    let left = 20 + index as i64 * 260;
                    cells.push(json!({
                        "package": TIKTOK, "id": format!("{TIKTOK}:id/{}", node.id),
                        "text": node.text, "description": node.description,
                        "bounds": [left + 150, 820, left + 240, 880], "image": false
                    }));
                    cells.push(json!({
                        "package": TIKTOK, "id": format!("{TIKTOK}:id/cell{index}"),
                        "text": "", "description": "",
                        "bounds": [left, 500, left + 250, 900], "image": true
                    }));
                }
                return Ok(json!({"package": TIKTOK, "nodes": cells}).to_string());
            }
            "select_recent_tiktok_video" => {
                let blocked = json!([{"package": TIKTOK, "text": "Опубликовать"}]);
                return super::super::select_tiktok_video(8.0, blocked, |command| self.handle(command));
            }
            "hide_keyboard" => {
                assert!(self.caption_entered);
                self.keyboard_hidden = true;
                return Ok("OK".into());
            }
            _ => {}
        }
        let (op, payload) = command.split_once(' ').ok_or("Missing USB command data")?;
        if op == "fill_field" {
            let data: Value = serde_json::from_str(payload)?;
            let selector = serde_json::from_value(data["selector"].clone())?;
            assert_eq!(self.screen, Screen::Details);
            assert!(self.nodes().iter().any(|node| node.matches(&selector)));
            assert_eq!(data["value"], CAPTION);
            self.caption_entered = true;
            return Ok("OK".into());
        }
        if op == "cover_choose" {
            let data: Value = serde_json::from_str(payload)?;
            assert_eq!(self.screen, Screen::Gallery);
            assert_eq!(data["package"], TIKTOK);
            let bounds = data["bounds"].as_array().ok_or("Нет границ ячейки")?;
            assert_eq!(bounds[0].as_i64(), Some(20 + 2 * 260));
            assert!(data["blocked"].as_array().is_some_and(|list| !list.is_empty()));
            self.clicks.push("dp3");
            self.screen = Screen::Selected;
            return Ok("OK".into());
        }
        let selector: Selector = serde_json::from_str(payload)?;
        let nodes = self.nodes();
        let matches = nodes.iter().filter(|node| node.matches(&selector)).collect::<Vec<_>>();
        if op == "exists" {
            if matches.iter().any(|node| node.id == "btn_post") {
                self.final_checks += 1;
            }
            return Ok(if matches.is_empty() { "no" } else { "yes" }.into());
        }
        assert_eq!(op, "click");
        let [target] = matches.as_slice() else {
            return Err("The test screen does not have a unique target".into());
        };
        self.clicks.push(target.id);
        self.screen = match (self.screen, target.id) {
            (Screen::Contacts, "") => Screen::Home,
            (Screen::Home, "ipy") => Screen::Home,
            (Screen::Home, "ipv") => Screen::Camera,
            (Screen::Camera, "bib") | (Screen::Gallery, "qti") => Screen::Gallery,
            (Screen::Gallery, "eve" | "dp3") => Screen::Selected,
            (Screen::Selected, "ojk") => Screen::Edit,
            (Screen::Edit, "sound") => {
                self.sound_removed = true;
                Screen::Edit
            }
            (Screen::Edit, "btn_next") => Screen::Details,
            _ => panic!("Unexpected click on {:?}: {}", self.screen, target.id),
        };
        Ok("OK".into())
    }
}

fn route() -> Scenario {
    let mut route = crate::scenario::load_ref("@phoneagent-tiktok").unwrap();
    for step in &mut route.steps {
        match step {
            Step::FindAny { action: FindAction::ClickIfPresent, timeout_ms, .. }
            | Step::SelectMedia { timeout_ms, .. } => *timeout_ms = 100,
            Step::Wait { ms } => *ms = 0,
            _ => {}
        }
    }
    route
}

fn dry_run(phone: &mut Phone) -> super::super::Result<(usize, bool)> {
    route().run_mode(CAPTION, Some(VIDEO), false, || false, |_, _, _| {}, |cmd| phone.handle(cmd))
}

#[test]
fn tiktok_reaches_publish_from_home_camera_or_gallery_without_clicking_it() {
    for (screen, by_name, initial_click) in [
        (Screen::Contacts, false, ""),
        (Screen::Camera, false, "bib"),
        (Screen::Gallery, true, "qti"),
    ] {
        let mut phone = Phone::new(screen, by_name);
        let (_, found_publish) = dry_run(&mut phone).expect("TikTok route stopped early");
        assert!(found_publish && phone.caption_entered && phone.keyboard_hidden);
        assert!(phone.sound_removed);
        assert_eq!(phone.clicks[0], initial_click);
        assert!(phone.clicks.contains(&if by_name { "eve" } else { "dp3" }));
        assert!(!phone.clicks.contains(&"btn_post"));
        assert_eq!(phone.final_checks, 1);
    }
}

#[test]
fn tiktok_stops_at_an_existing_editor_or_foreign_clip() {
    let mut phone = Phone::new(Screen::Details, false);
    assert!(dry_run(&mut phone).unwrap_err().to_string().contains("предыдущий черновик"));
    assert!(phone.clicks.is_empty() && !phone.caption_entered);

    let mut phone = Phone::new(Screen::Gallery, false);
    phone.foreign_newest = true;
    assert!(dry_run(&mut phone)
        .unwrap_err()
        .to_string()
        .contains("не совпал по длительности"));
    assert!(!phone.clicks.contains(&"dp3") && !phone.caption_entered);
}
