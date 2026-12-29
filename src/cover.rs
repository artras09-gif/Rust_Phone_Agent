use crate::scenario::Selector;
use image::{imageops, DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits, RgbImage};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::{Cursor, Read};
use std::path::Path;
use std::time::{Duration, Instant};

#[path = "cover/studio.rs"]
pub mod studio;

type Error = Box<dyn std::error::Error>;
type Result<T> = std::result::Result<T, Error>;
const MAX_SOURCE: u64 = 20 * 1024 * 1024;
const MATCH_LIMIT: f32 = 19.0;
const MIN_MARGIN: f32 = 6.0;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Asset {
    pub path: String,
    pub fingerprint: String,
    pub size: u64,
}

pub struct Prepared {
    pub jpeg: Vec<u8>,
    image: RgbImage,
}

impl Asset {
    pub fn from_path(path: &Path) -> Result<Self> {
        let path = path.canonicalize()?;
        let bytes = read_source(&path)?;
        decode(&bytes)?;
        Ok(Self {
            path: path.to_string_lossy().into_owned(),
            size: bytes.len() as u64,
            fingerprint: format!("{:x}", Sha256::digest(&bytes)),
        })
    }

    pub fn prepare(&self) -> Result<Prepared> {
        let bytes = read_source(Path::new(&self.path))?;
        if bytes.len() as u64 != self.size
            || format!("{:x}", Sha256::digest(&bytes)) != self.fingerprint
        {
            return Err("Исходная обложка изменилась после постановки в очередь".into());
        }
        let source = decode(&bytes)?
            .resize(1920, 1920, imageops::FilterType::Lanczos3)
            .to_rgb8();
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 94).encode_image(&source)?;
        let image = DynamicImage::ImageRgb8(source)
            .thumbnail(320, 320)
            .to_rgb8();
        Ok(Prepared { jpeg, image })
    }
}

fn read_source(path: &Path) -> Result<Vec<u8>> {
    let file = std::fs::File::open(path)?;
    if !file.metadata()?.is_file() {
        return Err("Выберите файл обложки".into());
    }
    let mut bytes = Vec::new();
    file.take(MAX_SOURCE + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_SOURCE {
        return Err("Файл обложки больше 20 МБ".into());
    }
    Ok(bytes)
}

fn decode(bytes: &[u8]) -> Result<DynamicImage> {
    let format = image::guess_format(bytes)?;
    if !matches!(
        format,
        ImageFormat::Jpeg | ImageFormat::Png | ImageFormat::WebP
    ) {
        return Err("Для обложки нужен JPG, PNG или WebP".into());
    }
    let mut limits = Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(96 * 1024 * 1024);
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    reader.limits(limits);
    let mut decoder = reader.into_decoder()?;
    let (width, height) = decoder.dimensions();
    if width < 24 || height < 24 || u64::from(width) * u64::from(height) > 24_000_000 {
        return Err("Допустимый размер обложки от 24×24 до 24 мегапикселей".into());
    }
    let orientation = decoder.orientation()?;
    let mut result = DynamicImage::from_decoder(decoder)?;
    result.apply_orientation(orientation);
    Ok(result)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Flow {
    pub entry: Vec<Selector>,
    pub upload: Vec<Selector>,
    pub save: Vec<Selector>,
    pub back_to: Vec<Selector>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub next: Vec<Selector>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub preview: Vec<Selector>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cancel: Vec<Selector>,
}

impl Flow {
    pub fn groups(&self) -> [&[Selector]; 7] {
        [
            &self.entry,
            &self.upload,
            &self.save,
            &self.back_to,
            &self.next,
            &self.preview,
            &self.cancel,
        ]
    }
}

pub fn supported(package: &str) -> bool {
    matches!(
        package,
        "com.zhiliaoapp.musically" | "com.instagram.android"
    )
}

fn allowed_picker(package: &str) -> bool {
    matches!(
        package,
        "com.google.android.providers.media.module"
            | "com.android.providers.media.module"
            | "com.google.android.documentsui"
            | "com.android.documentsui"
            | "com.miui.gallery"
    )
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct Area([u32; 4]);

impl Area {
    fn dimensions(self) -> Option<(u32, u32)> {
        let [left, top, right, bottom] = self.0;
        Some((right.checked_sub(left)?, bottom.checked_sub(top)?))
            .filter(|&(w, h)| w >= 24 && h >= 24)
    }

    fn sample(self, image: &RgbImage) -> Option<RgbImage> {
        let [x, y, right, bottom] = self.0;
        let (w, h) = self.dimensions()?;
        if right > image.width() || bottom > image.height() {
            return None;
        }
        Some(imageops::crop_imm(image, x, y, w, h).to_image())
    }

    fn same_cell(self, other: Self) -> bool {
        self.0
            .iter()
            .zip(other.0)
            .all(|(&left, right)| left.abs_diff(right) <= 7)
    }
}

fn difference(left: &RgbImage, right: &RgbImage) -> f32 {
    let left = imageops::resize(left, 12, 12, imageops::FilterType::Triangle);
    let right = imageops::resize(right, 12, 12, imageops::FilterType::Triangle);
    left.as_raw()
        .iter()
        .zip(right.as_raw())
        .map(|(&a, &b)| f32::from(a.abs_diff(b)))
        .sum::<f32>()
        / (12.0 * 12.0 * 3.0)
}

fn likeness(frame: &RgbImage, area: Area, source: &RgbImage) -> Option<f32> {
    let sample = area.sample(frame)?;
    let (w, h) = sample.dimensions();
    let scaled = DynamicImage::ImageRgb8(source.clone());
    let crop = scaled
        .resize_to_fill(w, h, imageops::FilterType::Triangle)
        .to_rgb8();
    let contained = scaled
        .resize(w, h, imageops::FilterType::Triangle)
        .to_rgb8();
    let visible = imageops::crop_imm(
        &sample,
        (w - contained.width()) / 2,
        (h - contained.height()) / 2,
        contained.width(),
        contained.height(),
    )
    .to_image();
    Some(difference(&sample, &crop).min(difference(&visible, source)))
}

fn best_cell(
    frame: &RgbImage,
    areas: impl IntoIterator<Item = Area>,
    source: &RgbImage,
) -> Option<Area> {
    let mut cells = Vec::<Area>::new();
    for area in areas {
        if !cells.iter().any(|other| other.same_cell(area)) {
            cells.push(area);
        }
        if cells.len() > 80 {
            return None;
        }
    }
    let mut ranked = cells
        .into_iter()
        .filter_map(|area| {
            let score = likeness(frame, area, source)?;
            Some((score, area))
        })
        .collect::<Vec<_>>();
    ranked.sort_by(|left, right| left.0.total_cmp(&right.0));
    let (best, area) = *ranked.first()?;
    (best <= MATCH_LIMIT
        && ranked
            .get(1)
            .is_none_or(|(second, _)| second - best >= MIN_MARGIN))
    .then_some(area)
}

#[derive(Deserialize)]
struct Node {
    bounds: Area,
    image: bool,
    id: String,
    #[serde(default)]
    text: String,
    #[serde(default)]
    description: String,
}

#[derive(Deserialize)]
struct Snapshot {
    package: String,
    nodes: Vec<Node>,
}

impl Snapshot {
    fn gallery_cells(&self, frame: &RgbImage) -> impl Iterator<Item = Area> + '_ {
        let (width, height) = frame.dimensions();
        self.nodes.iter().filter_map(move |node| {
            let bounds = node.bounds;
            let (w, h) = bounds.dimensions()?;
            let aspect = w as f64 / h as f64;
            (node.image
                && w >= width / 7
                && w <= width / 2
                && (0.65..=1.5).contains(&aspect)
                && bounds.0[1] >= height / 20
                && bounds.0[2] <= width
                && bounds.0[3] <= height)
                .then_some(bounds)
        })
    }

    fn matches_preview(&self, frame: &RgbImage, source: &RgbImage, selectors: &[Selector]) -> bool {
        let named = |node: &Node| {
            selectors.iter().any(|selector| {
                selector.id.as_ref().is_some_and(|id| {
                    &node.id == id || node.id.rsplit('/').next() == Some(id.as_str())
                }) || selector.contains.as_ref().is_some_and(|label| {
                    let label = label.to_lowercase();
                    node.text.to_lowercase().contains(&label)
                        || node.description.to_lowercase().contains(&label)
                })
            })
        };
        if self.nodes.iter().any(named) {
            return self.nodes.iter().filter(|node| named(node)).any(|node| {
                likeness(frame, node.bounds, source).is_some_and(|score| score <= MATCH_LIMIT)
            });
        }
        if !selectors.is_empty() && self.package != studio::PACKAGE {
            return false;
        }
        let mut tall = self.nodes.iter().filter_map(|node| {
            let (w, h) = node.bounds.dimensions()?;
            (node.image
                && w >= frame.width() / 3
                && h > w
                && u64::from(w) * u64::from(h)
                    < u64::from(frame.width()) * u64::from(frame.height()) * 4 / 5)
                .then_some(node.bounds)
        });
        if self.package == studio::PACKAGE {
            best_cell(frame, tall, source).is_some()
        } else {
            tall.any(|area| likeness(frame, area, source).is_some_and(|score| score <= MATCH_LIMIT))
        }
    }
}

pub trait Screen {
    fn command(&self, cmd: &str) -> Result<String>;
    fn cover_snapshot(&self) -> Result<String>;
    fn jpeg(&self) -> Result<Vec<u8>>;
}

fn checked(cancelled: &impl Fn() -> bool) -> Result<()> {
    if cancelled() {
        Err("Сценарий остановлен".into())
    } else {
        Ok(())
    }
}

fn wait(delay: Duration, cancelled: &impl Fn() -> bool) -> Result<()> {
    let end = Instant::now() + delay;
    while let Some(left) = end.checked_duration_since(Instant::now()) {
        checked(cancelled)?;
        std::thread::sleep(left.min(Duration::from_millis(50)));
    }
    checked(cancelled)
}

fn find<'a>(
    screen: &impl Screen,
    selectors: &'a [Selector],
    cancelled: &impl Fn() -> bool,
) -> Result<Option<&'a Selector>> {
    for selector in selectors {
        checked(cancelled)?;
        match screen
            .command(&format!("exists {}", serde_json::to_string(selector)?))?
            .as_str()
        {
            "yes" => return Ok(Some(selector)),
            "no" => {}
            _ => return Err("Некорректный ответ поиска".into()),
        }
    }
    Ok(None)
}

fn until<'a>(
    screen: &impl Screen,
    selectors: &'a [Selector],
    cancelled: &impl Fn() -> bool,
) -> Result<Option<&'a Selector>> {
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        let found = find(screen, selectors, cancelled)?;
        if found.is_some() || Instant::now() >= end {
            return Ok(found);
        }
        wait(Duration::from_millis(250), cancelled)?;
    }
}

fn click(
    screen: &impl Screen,
    selector: &Selector,
    blocked: &[&Selector],
    cancelled: &impl Fn() -> bool,
) -> Result<()> {
    checked(cancelled)?;
    screen.command(&format!(
        "check_click {}",
        serde_json::json!({"selector":selector, "blocked":blocked})
    ))?;
    Ok(())
}

fn snapshot(screen: &impl Screen) -> Result<Snapshot> {
    Ok(serde_json::from_str(&screen.cover_snapshot()?)?)
}

pub fn caption_ready(
    screen: &impl Screen,
    flow: &Flow,
    cancelled: &impl Fn() -> bool,
) -> Result<bool> {
    Ok(until(screen, &flow.back_to, cancelled)?.is_some())
}

fn select_cover(
    screen: &impl Screen,
    flow: &Flow,
    entry: &Selector,
    prepared: &Prepared,
    blocked: &[&Selector],
    cancelled: &impl Fn() -> bool,
) -> Result<()> {
    click(screen, entry, blocked, cancelled)?;
    let upload =
        until(screen, &flow.upload, cancelled)?.ok_or("Кнопка выбора изображения не найдена")?;
    click(screen, upload, blocked, cancelled)?;

    let mut chosen = false;
    for _ in 0..3 {
        wait(Duration::from_millis(550), cancelled)?;
        let state = snapshot(screen)?;
        if state.package != entry.package && !allowed_picker(&state.package) {
            return Err("Открылась неизвестная галерея".into());
        }
        let frame = decode(&screen.jpeg()?)?.to_rgb8();
        if let Some(bounds) = best_cell(&frame, state.gallery_cells(&frame), &prepared.image) {
            checked(cancelled)?;
            screen.command(&format!(
                "cover_choose {}",
                serde_json::json!({
                    "package":state.package,"bounds":bounds,"blocked":blocked
                })
            ))?;
            chosen = true;
            break;
        }
    }
    if !chosen {
        return Err("В галерее нет однозначного совпадения с обложкой".into());
    }

    for _ in 0..3 {
        wait(Duration::from_millis(400), cancelled)?;
        let state = snapshot(screen)?;
        if state.package == entry.package {
            if let Some(save) = find(screen, &flow.save, cancelled)? {
                let frame = decode(&screen.jpeg()?)?.to_rgb8();
                if state.matches_preview(&frame, &prepared.image, &flow.preview) {
                    click(screen, save, blocked, cancelled)?;
                    return Ok(());
                }
            }
        }
        if let Some(next) = find(screen, &flow.next, cancelled)? {
            click(screen, next, blocked, cancelled)?;
        }
    }
    Err("Предпросмотр не подтвердил обложку".into())
}

pub fn apply(
    screen: &impl Screen,
    flow: &Flow,
    prepared: &Prepared,
    blocked: &[&Selector],
    cancelled: &impl Fn() -> bool,
) -> Result<String> {
    if !caption_ready(screen, flow, cancelled)? {
        return Err("Экран описания не подтверждён перед выбором обложки".into());
    }
    let Some(entry) = until(screen, &flow.entry, cancelled)? else {
        return Ok("Без обложки · кнопка редактора не найдена".into());
    };
    let result = select_cover(screen, flow, entry, prepared, blocked, cancelled);
    if result.is_ok() {
        if caption_ready(screen, flow, cancelled)? {
            return Ok("Обложка подтверждена".into());
        }
        return Err("После сохранения обложки экран описания не вернулся".into());
    }
    let why = result.unwrap_err();
    for _ in 0..3 {
        if find(screen, &flow.back_to, cancelled)?.is_some() {
            return Ok(format!("Без обложки · {why}"));
        }
        let package = snapshot(screen)?.package;
        if package != entry.package && !allowed_picker(&package) {
            break;
        }
        checked(cancelled)?;
        if let Some(cancel) = find(screen, &flow.cancel, cancelled)? {
            click(screen, cancel, blocked, cancelled)?;
        } else {
            screen.command("back")?;
        }
        wait(Duration::from_millis(500), cancelled)?;
    }
    if find(screen, &flow.back_to, cancelled)?.is_some() {
        return Ok(format!("Без обложки · {why}"));
    }
    Err(format!("Обложка · {why}. Экран описания не вернулся").into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    fn pattern() -> RgbImage {
        RgbImage::from_fn(160, 240, |x, y| {
            let colors = [[232, 10, 5], [12, 210, 26], [23, 33, 219], [231, 210, 19]];
            image::Rgb(colors[usize::from(x > 75) + 2 * usize::from(y > 100)])
        })
    }

    fn paint(frame: &mut RgbImage, area: Area, source: &RgbImage) {
        let (w, h) = area.dimensions().unwrap();
        let scaled = DynamicImage::ImageRgb8(source.clone()).resize_to_fill(
            w,
            h,
            imageops::FilterType::Triangle,
        );
        imageops::replace(frame, &scaled.to_rgb8(), area.0[0].into(), area.0[1].into());
    }

    #[test]
    fn image_matching_rejects_duplicate_and_unrelated_gallery_photos() {
        let source = pattern();
        let other = RgbImage::from_pixel(160, 240, image::Rgb([17, 44, 80]));
        let wrong = Area([0, 100, 120, 220]);
        let right = Area([120, 100, 240, 220]);
        let mut frame = RgbImage::new(480, 900);
        paint(&mut frame, wrong, &other);
        paint(&mut frame, right, &source);
        assert!(best_cell(&frame, [wrong, right], &source) == Some(right));
        paint(&mut frame, wrong, &source);
        assert!(best_cell(&frame, [wrong, right], &source).is_none());
    }

    #[test]
    fn queued_png_is_normalized_and_rejects_later_file_changes() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("cover.png");
        pattern().save(&path).unwrap();
        let asset = Asset::from_path(&path).unwrap();
        assert_eq!(
            image::guess_format(&asset.prepare().unwrap().jpeg).unwrap(),
            ImageFormat::Jpeg
        );
        let changed = RgbImage::from_pixel(160, 240, image::Rgb([50, 80, 120]));
        changed.save(&path).unwrap();
        assert!(asset.prepare().is_err());
    }

    struct Editor {
        phase: Cell<u8>,
        passed: RefCell<Vec<String>>,
        wrong_preview: bool,
    }

    const PACKAGE: &str = "com.zhiliaoapp.musically";
    const WRONG: Area = Area([0, 100, 120, 220]);
    const RIGHT: Area = Area([120, 100, 240, 220]);
    const PREVIEW: Area = Area([70, 180, 400, 710]);

    impl Screen for Editor {
        fn command(&self, cmd: &str) -> Result<String> {
            let (op, payload) = cmd.split_once(' ').unwrap_or((cmd, ""));
            if op == "back" {
                self.phase.set(0);
                return Ok("OK".into());
            }
            let value: serde_json::Value = serde_json::from_str(payload)?;
            if op == "exists" {
                let expected = match self.phase.get() {
                    0 => ["Caption", "Edit"],
                    1 => ["Upload", ""],
                    3 => ["Save", ""],
                    _ => ["", ""],
                };
                return Ok(
                    if expected.contains(&value["text"].as_str().unwrap_or("-")) {
                        "yes".into()
                    } else {
                        "no".into()
                    },
                );
            }
            assert_eq!(value["blocked"][0]["text"], "Post");
            let action = if op == "cover_choose" {
                assert_eq!(value["bounds"], serde_json::json!(RIGHT));
                assert_eq!(self.phase.get(), 2);
                self.phase.set(3);
                "Photo"
            } else {
                let label = value["selector"]["text"].as_str().unwrap();
                match (self.phase.get(), label) {
                    (0, "Edit") => self.phase.set(1),
                    (1, "Upload") => self.phase.set(2),
                    (3, "Save") => {
                        assert!(!self.wrong_preview);
                        self.phase.set(0);
                    }
                    _ => panic!("unexpected click {label}"),
                }
                label
            };
            self.passed.borrow_mut().push(action.to_owned());
            Ok("OK".into())
        }

        fn cover_snapshot(&self) -> Result<String> {
            let nodes = match self.phase.get() {
                2 => vec![WRONG, RIGHT],
                3 => vec![PREVIEW],
                _ => Vec::new(),
            }
            .into_iter()
            .map(|bounds| serde_json::json!({"bounds": bounds, "image": true, "id": ""}))
            .collect::<Vec<_>>();
            Ok(serde_json::json!({"package":PACKAGE,"nodes":nodes}).to_string())
        }

        fn jpeg(&self) -> Result<Vec<u8>> {
            let mut frame = RgbImage::new(480, 900);
            let other = RgbImage::from_pixel(160, 240, image::Rgb([17, 44, 80]));
            if self.phase.get() == 2 {
                paint(&mut frame, WRONG, &other);
                paint(&mut frame, RIGHT, &pattern());
            } else {
                let image = if self.wrong_preview { other } else { pattern() };
                paint(&mut frame, PREVIEW, &image);
            }
            let mut jpeg = Vec::new();
            image::codecs::jpeg::JpegEncoder::new(&mut jpeg).encode_image(&frame)?;
            Ok(jpeg)
        }
    }

    #[test]
    fn saves_verified_cover_and_cancels_when_preview_shows_another_image() {
        let selector = |text| {
            serde_json::from_value(serde_json::json!({"package": PACKAGE, "text": text})).unwrap()
        };
        let flow = Flow {
            entry: vec![selector("Edit")],
            upload: vec![selector("Upload")],
            save: vec![selector("Save")],
            back_to: vec![selector("Caption")],
            next: vec![],
            preview: vec![],
            cancel: vec![],
        };
        let prepared = Prepared {
            image: pattern(),
            jpeg: Vec::new(),
        };
        for wrong_preview in [false, true] {
            let editor = Editor {
                phase: Cell::new(0),
                passed: RefCell::default(),
                wrong_preview,
            };
            let result = apply(&editor, &flow, &prepared, &[&selector("Post")], &|| false).unwrap();
            let mut expected = vec!["Edit", "Upload", "Photo"];
            if !wrong_preview {
                expected.push("Save");
            }
            assert_eq!(*editor.passed.borrow(), expected);
            assert!(result.starts_with(if wrong_preview {
                "Без обложки"
            } else {
                "Обложка подтверждена"
            }));
            assert_eq!(editor.phase.get(), 0);
        }
    }
}
