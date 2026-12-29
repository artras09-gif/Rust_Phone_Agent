use super::{checked, click, find, select_cover, wait, Flow, Prepared, Result, Screen};
use crate::scenario::{field_text, MediaField, Selector};
use serde::Deserialize;
use std::time::{Duration, Instant};

pub(super) const PACKAGE: &str = "com.google.android.apps.youtube.creator";
const VIEW_WAIT: Duration = Duration::from_secs(20);
const INDEX_WAIT: Duration = Duration::from_secs(360);
const CONTENT: &[&str] = &["Content", "Контент", "Contenido"];
const SHORTS: &[&str] = &["Shorts", "YouTube Shorts"];
const EDIT: &[&str] = &[
    "Edit video",
    "Изменить видео",
    "Editar vídeo",
    "Editar video",
];
const SAVE: &[&str] = &[
    "Save",
    "Сохранить",
    "Guardar",
    "Update",
    "Обновить",
    "Actualizar",
];

pub struct Target {
    title: String,
}

#[derive(Deserialize)]
struct Item {
    package: String,
    text: String,
    description: String,
    editable: bool,
    selected: bool,
}

impl Item {
    fn says(&self, label: &str) -> bool {
        self.text == label || self.description == label
    }
}

fn selectors(labels: &[&str]) -> Vec<Selector> {
    labels.iter().map(|label| selector(label)).collect()
}

fn selector(label: &str) -> Selector {
    Selector {
        package: PACKAGE.into(),
        text: Some(label.into()),
        id: None,
        contains: None,
        description: None,
        description_contains: None,
        class_contains: None,
        clickable: None,
    }
}

fn blocked() -> Vec<Selector> {
    selectors(&[
        "Upload Short",
        "Загрузить Short",
        "Subir Short",
        "Publish",
        "Опубликовать",
        "Publicar",
    ])
}

fn tree(screen: &impl Screen, cancelled: &impl Fn() -> bool) -> Result<Vec<Item>> {
    checked(cancelled)?;
    let rows: Vec<Item> = serde_json::from_str(&screen.command("tree")?)?;
    Ok(rows
        .into_iter()
        .filter(|row| row.package == PACKAGE)
        .collect())
}

fn poll<T>(
    timeout: Duration,
    cancelled: &impl Fn() -> bool,
    mut read: impl FnMut() -> Result<Option<T>>,
) -> Result<Option<T>> {
    let end = Instant::now() + timeout;
    loop {
        checked(cancelled)?;
        if let Some(value) = read()? {
            return Ok(Some(value));
        }
        if Instant::now() >= end {
            return Ok(None);
        }
        wait(Duration::from_millis(650), cancelled)?;
    }
}

fn visible<'a>(
    screen: &impl Screen,
    choices: &'a [Selector],
    cancelled: &impl Fn() -> bool,
    error: &'static str,
) -> Result<&'a Selector> {
    poll(VIEW_WAIT, cancelled, || find(screen, choices, cancelled))?.ok_or(error.into())
}

fn has_label(rows: &[Item], labels: &[&str]) -> bool {
    rows.iter()
        .any(|row| labels.iter().any(|label| row.says(label)))
}

fn shorts_selected(rows: &[Item]) -> bool {
    rows.iter()
        .any(|row| row.selected && SHORTS.iter().any(|label| row.says(label)))
}

fn open_shorts(
    screen: &impl Screen,
    blocked: &[&Selector],
    cancelled: &impl Fn() -> bool,
) -> Result<()> {
    checked(cancelled)?;
    screen.command(&format!("open {PACKAGE}"))?;
    let shorts = selectors(SHORTS);
    let rows = poll(VIEW_WAIT, cancelled, || {
        let rows = tree(screen, cancelled)?;
        Ok((!rows.is_empty()).then_some(rows))
    })?
    .ok_or("Studio не открылась")?;
    if !has_label(&rows, SHORTS) {
        let mut content = selectors(CONTENT);
        for choice in &mut content {
            choice.clickable = Some(true);
        }
        if let Some(content) = find(screen, &content, cancelled)? {
            click(screen, content, blocked, cancelled)?;
        } else {
            checked(cancelled)?;
            screen.command(&format!(
                "studio_content {}",
                serde_json::json!({"blocked":blocked})
            ))?;
        }
    }
    if !shorts_selected(&tree(screen, cancelled)?) {
        let shorts = visible(screen, &shorts, cancelled, "В Studio нет вкладки Shorts")?;
        click(screen, shorts, blocked, cancelled)?;
    }
    poll(VIEW_WAIT, cancelled, || {
        let rows = tree(screen, cancelled)?;
        Ok(shorts_selected(&rows).then_some(()))
    })?
    .ok_or_else(|| "В Studio не подтверждён список Shorts".into())
}

fn title_count(rows: &[Item], title: &str) -> usize {
    rows.iter().filter(|row| row.says(title)).count()
}

pub fn before_upload(
    screen: &impl Screen,
    caption: &str,
    cancelled: &impl Fn() -> bool,
) -> Result<Target> {
    let title = field_text(caption, MediaField::Title);
    if title.is_empty() {
        return Err("Для обложки Shorts нужно название ролика".into());
    }
    let guards = blocked();
    let guards = guards.iter().collect::<Vec<_>>();
    open_shorts(screen, &guards, cancelled)?;
    screen.command("studio_refresh")?;
    let rows = poll(VIEW_WAIT, cancelled, || {
        let rows = tree(screen, cancelled)?;
        let has_videos = rows.iter().any(|row| {
            [&row.text, &row.description].into_iter().any(|value| {
                value.chars().any(|ch| ch.is_ascii_digit())
                    && ["view", "просмотр", "visualiz", "vista"]
                        .iter()
                        .any(|marker| value.to_lowercase().contains(marker))
            })
        });
        let empty = has_label(
            &rows,
            &[
                "No Shorts",
                "No videos",
                "Нет Shorts",
                "Нет видео",
                "No hay Shorts",
            ],
        );
        Ok((shorts_selected(&rows) && (has_videos || empty)).then_some(rows))
    })?
    .ok_or("Studio не показала загрузившийся список Shorts")?;
    if !shorts_selected(&rows) || title_count(&rows, &title) > 0 {
        return Err("В Studio уже есть Short с таким названием или список изменился".into());
    }
    Ok(Target { title })
}

fn require_title(rows: &[Item], title: &str, editable: bool) -> Result<()> {
    if rows
        .iter()
        .filter(|row| row.editable == editable && row.says(title))
        .count()
        != 1
    {
        return Err("Studio не подтвердила точное название ролика".into());
    }
    Ok(())
}

pub fn after_upload(
    screen: &impl Screen,
    target: &Target,
    prepared: &Prepared,
    cancelled: &impl Fn() -> bool,
) -> Result<()> {
    let guards = blocked();
    let guards = guards.iter().collect::<Vec<_>>();
    open_shorts(screen, &guards, cancelled)?;
    let title = selector(&target.title);
    let mut refresh_at = Instant::now() + Duration::from_secs(12);
    poll(INDEX_WAIT, cancelled, || {
        let rows = tree(screen, cancelled)?;
        if !shorts_selected(&rows) {
            return Err("Список Shorts больше не открыт".into());
        }
        match title_count(&rows, &target.title) {
            1 => return Ok(Some(())),
            0 => {}
            _ => return Err("В Studio несколько роликов с одинаковым названием".into()),
        }
        if Instant::now() >= refresh_at {
            screen.command("studio_refresh")?;
            refresh_at = Instant::now() + Duration::from_secs(12);
        }
        Ok(None)
    })?
    .ok_or("Ролик не появился в списке Shorts")?;

    click(screen, &title, &guards, cancelled)?;
    let edit = selectors(EDIT);
    let edit_button = visible(
        screen,
        &edit,
        cancelled,
        "В Studio нет кнопки изменения видео",
    )?;
    require_title(&tree(screen, cancelled)?, &target.title, false)?;
    click(screen, edit_button, &guards, cancelled)?;
    let flow = Flow {
        entry: selectors(&["Edit thumbnail", "Изменить значок", "Editar miniatura"]),
        upload: selectors(&[
            "Upload",
            "Загрузить",
            "Custom thumbnail",
            "Свой значок",
            "Subir",
            "Miniatura personalizada",
        ]),
        save: selectors(&["Select", "Выбрать", "Seleccionar"]),
        back_to: Vec::new(),
        next: selectors(&["Done", "Готово", "Listo"]),
        preview: [
            "thumbnail preview",
            "предпросмотр значка",
            "vista previa de la miniatura",
        ]
        .into_iter()
        .map(|label| Selector {
            text: None,
            contains: Some(label.into()),
            ..selector(label)
        })
        .collect(),
        cancel: Vec::new(),
    };
    let entry = visible(
        screen,
        &flow.entry,
        cancelled,
        "В Studio нет редактора значка",
    )?;
    require_title(&tree(screen, cancelled)?, &target.title, true)?;
    select_cover(screen, &flow, entry, prepared, &guards, cancelled)?;

    let save = selectors(SAVE);
    let save_button = visible(screen, &save, cancelled, "В Studio нет кнопки сохранения")?;
    require_title(&tree(screen, cancelled)?, &target.title, true)?;
    checked(cancelled)?;
    click(screen, save_button, &guards, cancelled)
        .map_err(|error| format!("Проверьте значок Shorts в Studio · {error}"))?;
    let confirmed = poll(VIEW_WAIT, cancelled, || {
        let rows = tree(screen, cancelled)?;
        let details = has_label(&rows, EDIT) && require_title(&rows, &target.title, false).is_ok();
        let notice = has_label(
            &rows,
            &["Changes saved", "Изменения сохранены", "Cambios guardados"],
        );
        let editing = has_label(&rows, SAVE);
        Ok((!editing && (details || notice)).then_some(()))
    });
    if !matches!(confirmed, Ok(Some(()))) {
        return Err("Проверьте в Studio, сохранился ли значок Shorts".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cover::Area;
    use image::{Rgb, RgbImage};
    use serde_json::{json, Value};
    use std::cell::{Cell, RefCell};

    const TITLE: &str = "Проверяемый Short";
    const GALLERY: &str = "com.google.android.documentsui";
    const PHOTO: [u32; 4] = [32, 180, 160, 308];
    const PREVIEW: [u32; 4] = [60, 110, 340, 620];

    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    enum Page {
        Dashboard,
        Content,
        Shorts,
        Details,
        Edit,
        Thumbnails,
        Gallery,
        Preview,
    }

    struct Studio {
        page: Cell<Page>,
        matches: Cell<usize>,
        wrong_preview: bool,
        clicks: RefCell<Vec<String>>,
    }

    impl Studio {
        fn new(wrong_preview: bool) -> Self {
            Self {
                page: Cell::new(Page::Dashboard),
                matches: Cell::new(0),
                wrong_preview,
                clicks: RefCell::new(Vec::new()),
            }
        }

        fn item(label: &str, editable: bool, selected: bool) -> Value {
            json!({"package":PACKAGE,"text":label,"description":"","editable":editable,"selected":selected})
        }

        fn rows(&self) -> Vec<Value> {
            let item = |label| Self::item(label, false, false);
            match self.page.get() {
                Page::Dashboard => vec![item("Dashboard")],
                Page::Content => vec![item("Shorts")],
                Page::Shorts => {
                    let mut visible = vec![Self::item("Shorts", false, true), item("1 view")];
                    visible.extend((0..self.matches.get()).map(|_| item(TITLE)));
                    visible
                }
                Page::Details => vec![item(TITLE), item("Edit video")],
                Page::Edit => vec![
                    Self::item(TITLE, true, false),
                    item("Edit thumbnail"),
                    item("Save"),
                ],
                Page::Thumbnails => vec![item("Upload")],
                Page::Preview => vec![item("Select")],
                Page::Gallery => Vec::new(),
            }
        }

        fn prepared() -> Prepared {
            Prepared {
                jpeg: Vec::new(),
                image: RgbImage::from_fn(160, 240, |x, y| {
                    Rgb([
                        if x > 80 { 250 } else { 23 },
                        if y > 120 { 208 } else { 58 },
                        203,
                    ])
                }),
            }
        }
    }

    impl Screen for Studio {
        fn command(&self, command: &str) -> Result<String> {
            let (op, payload) = command.split_once(' ').unwrap_or((command, ""));
            match op {
                "open" => assert_eq!(payload, PACKAGE),
                "studio_refresh" => assert_eq!(self.page.get(), Page::Shorts),
                "studio_content" => {
                    assert_eq!(self.page.get(), Page::Dashboard);
                    self.page.set(Page::Content);
                }
                "tree" => return Ok(serde_json::to_string(&self.rows())?),
                "exists" => {
                    let selector: Value = serde_json::from_str(payload)?;
                    let exists = self
                        .rows()
                        .iter()
                        .any(|row| row["text"] == selector["text"]);
                    return Ok(if exists { "yes" } else { "no" }.into());
                }
                "cover_choose" => {
                    let request: Value = serde_json::from_str(payload)?;
                    assert_eq!(self.page.get(), Page::Gallery);
                    assert_eq!(request["package"], GALLERY);
                    assert_eq!(request["bounds"], json!(PHOTO));
                    self.page.set(Page::Preview);
                }
                "check_click" => {
                    let request: Value = serde_json::from_str(payload)?;
                    assert_eq!(request["blocked"][0]["text"], "Upload Short");
                    assert_eq!(request["selector"]["package"], PACKAGE);
                    let label = request["selector"]["text"].as_str().unwrap();
                    self.clicks.borrow_mut().push(label.into());
                    self.page.set(match (self.page.get(), label) {
                        (Page::Content, "Shorts") => Page::Shorts,
                        (Page::Shorts, TITLE) => Page::Details,
                        (Page::Details, "Edit video") => Page::Edit,
                        (Page::Edit, "Edit thumbnail") => Page::Thumbnails,
                        (Page::Thumbnails, "Upload") => Page::Gallery,
                        (Page::Preview, "Select") => Page::Edit,
                        (Page::Edit, "Save") => Page::Details,
                        other => panic!("unexpected click {other:?}"),
                    });
                }
                _ => panic!("unexpected command {op}"),
            }
            Ok("OK".into())
        }

        fn cover_snapshot(&self) -> Result<String> {
            let (package, bounds) = match self.page.get() {
                Page::Gallery => (GALLERY, PHOTO),
                Page::Preview => (PACKAGE, PREVIEW),
                other => panic!("unexpected snapshot {other:?}"),
            };
            let description = if self.page.get() == Page::Preview {
                "thumbnail preview"
            } else {
                ""
            };
            Ok(json!({"package":package,"nodes":[{"bounds":bounds,"image":true,"id":"","description":description}]}).to_string())
        }

        fn jpeg(&self) -> Result<Vec<u8>> {
            let prepared = Self::prepared();
            let bounds = if self.page.get() == Page::Gallery {
                PHOTO
            } else {
                PREVIEW
            };
            let (w, h) = Area(bounds).dimensions().unwrap();
            let sample = if self.page.get() == Page::Preview && self.wrong_preview {
                RgbImage::from_pixel(w, h, Rgb([20, 250, 11]))
            } else {
                image::DynamicImage::ImageRgb8(prepared.image)
                    .resize_to_fill(w, h, image::imageops::FilterType::Triangle)
                    .to_rgb8()
            };
            let mut frame = RgbImage::new(400, 800);
            image::imageops::replace(&mut frame, &sample, bounds[0].into(), bounds[1].into());
            let mut jpeg = Vec::new();
            image::codecs::jpeg::JpegEncoder::new(&mut jpeg).encode_image(&frame)?;
            Ok(jpeg)
        }
    }

    #[test]
    fn studio_saves_only_a_verified_preview_for_the_new_title() {
        for wrong_preview in [false, true] {
            let studio = Studio::new(wrong_preview);
            let target = before_upload(&studio, &format!("{TITLE}\nОписание"), &|| false).unwrap();
            studio.matches.set(1);
            let result = after_upload(&studio, &target, &Studio::prepared(), &|| false);
            let mut expected = vec!["Shorts", TITLE, "Edit video", "Edit thumbnail", "Upload"];
            if !wrong_preview {
                expected.extend(["Select", "Save"]);
            }
            assert_eq!(result.is_ok(), !wrong_preview);
            assert_eq!(*studio.clicks.borrow(), expected);
        }
    }

    #[test]
    fn studio_rejects_an_existing_title_and_duplicate_result_without_opening_a_video() {
        let studio = Studio::new(false);
        studio.matches.set(1);
        assert!(before_upload(&studio, TITLE, &|| false).is_err());
        studio.matches.set(0);
        let target = before_upload(&studio, TITLE, &|| false).unwrap();
        studio.matches.set(2);
        assert!(after_upload(&studio, &target, &Studio::prepared(), &|| false).is_err());
        assert_eq!(*studio.clicks.borrow(), ["Shorts"]);
    }
}
