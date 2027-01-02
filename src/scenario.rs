use serde::{Deserialize, Serialize};
use std::path::Path;
use std::time::{Duration, Instant};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Step {
    Open {
        package: String,
    },
    WaitForApp {
        package: String,
        #[serde(default = "timeout")]
        timeout_ms: u64,
    },
    Share {
        package: Option<String>,
    },
    WaitFor {
        selector: Selector,
        #[serde(default = "timeout")]
        timeout_ms: u64,
    },
    Click {
        selector: Selector,
    },
    FindAny {
        selectors: Vec<Selector>,
        action: FindAction,
        #[serde(default = "timeout")]
        timeout_ms: u64,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        skip_if: Vec<Selector>,
        /// Шаг выполняется, только если на экране есть хотя бы один из этих
        /// элементов.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        only_if: Vec<Selector>,
    },
    AdvanceEditor {
        ready: Vec<Selector>,
        next: Vec<Selector>,
        #[serde(default = "timeout")]
        timeout_ms: u64,
        max_steps: u8,
    },
    FillField {
        selectors: Vec<Selector>,
        field: MediaField,
        #[serde(default = "timeout")]
        timeout_ms: u64,
    },
    SelectMedia {
        package: String,
        #[serde(default = "timeout")]
        timeout_ms: u64,
        #[serde(default, skip_serializing_if = "is_false")]
        duration_fallback: bool,
    },
    SetAudience {
        open: Vec<Selector>,
        made_for_kids: Vec<Selector>,
        general: Vec<Selector>,
        #[serde(default)]
        choice: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        dialog: Option<AudienceDialog>,
    },
    Cover {
        flow: crate::cover::Flow,
    },
    PublishAny {
        targets: Vec<Selector>,
        confirmations: Vec<Selector>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        confirm_gate: Vec<Selector>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        confirm_targets: Vec<Selector>,
        #[serde(default = "timeout")]
        timeout_ms: u64,
    },
    Publish {
        target: Selector,
        confirmation: Selector,
        #[serde(default = "timeout")]
        timeout_ms: u64,
    },
    Review {
        reason: String,
    },
    HideKeyboard,
    TextIn {
        package: String,
        value: String,
    },
    CaptionIn {
        package: String,
    },
    Text {
        value: String,
    },
    Caption,
    Tap {
        x: u16,
        y: u16,
        /// Экраны, на которых нажимать по месту нельзя: ждём, пока они уйдут.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        unless: Vec<Selector>,
        #[serde(default = "timeout")]
        timeout_ms: u64,
    },
    Swipe {
        from: [u16; 2],
        to: [u16; 2],
    },
    Wait {
        ms: u64,
    },
    Wake,
    Lock,
    Home,
    Back,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaField {
    Caption,
    Title,
    Body,
}

pub(crate) fn field_text(value: &str, field: MediaField) -> String {
    match field {
        MediaField::Caption => value.into(),
        MediaField::Title => value
            .lines()
            .find(|line| !line.trim().is_empty())
            .map(|line| {
                let mut units = 0;
                line.trim()
                    .chars()
                    .take_while(|c| {
                        units += c.len_utf16();
                        units <= 100
                    })
                    .collect()
            })
            .unwrap_or_default(),
        MediaField::Body => value
            .lines()
            .skip(1)
            .collect::<Vec<_>>()
            .join(
                "
",
            )
            .trim()
            .to_owned(),
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FindAction {
    Wait,
    Click,
    ClickIfPresent,
    RequireAbsent,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Selector {
    pub package: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contains: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description_contains: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub class_contains: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clickable: Option<bool>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AudienceDialog {
    pub confirmed_for_kids: Vec<Selector>,
    pub confirmed_general: Vec<Selector>,
    pub close: Vec<Selector>,
    pub editor: Vec<Selector>,
}

impl AudienceDialog {
    fn groups(&self) -> [&[Selector]; 4] {
        [
            &self.confirmed_for_kids,
            &self.confirmed_general,
            &self.close,
            &self.editor,
        ]
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scenario {
    pub name: String,
    pub steps: Vec<Step>,
}

fn timeout() -> u64 {
    8_000
}

fn is_false(value: &bool) -> bool {
    !value
}

pub fn package_valid(value: &str) -> bool {
    value.len() <= 200
        && value.contains('.')
        && value.split('.').all(|segment| {
            segment.starts_with(|c: char| c.is_ascii_alphabetic())
                && segment
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'_')
        })
}

fn selector_group(values: &[Selector]) -> bool {
    !values.is_empty() && values.len() <= 40 && values.iter().all(validate_selector)
}

fn editor_next_allowed(selectors: &[Selector]) -> bool {
    const LABELS: &[&str] = &[
        "Next",
        "Далее",
        "Siguiente",
        "Continue",
        "Продолжить",
        "Continuar",
    ];
    const IDS: &[&str] = &[
        "btn_next",
        "ojk",
        "clips_right_action_button",
        "multi_select_next_button",
        "shorts_post_bottom_button",
        "next_button",
        "next_btn",
    ];
    selectors.iter().all(|selector| {
        let valid_label = |label: &str| {
            LABELS
                .iter()
                .any(|known| known.eq_ignore_ascii_case(label.trim()))
                || (selector.package == "com.google.android.youtube"
                    && ["Done", "Готово", "Listo"]
                        .iter()
                        .any(|known| known.eq_ignore_ascii_case(label.trim())))
        };
        let no_patterns = selector.contains.is_none()
            && selector.description_contains.is_none()
            && selector.class_contains.is_none();
        let checked_labels = selector.text.as_deref().is_none_or(valid_label)
            && selector.description.as_deref().is_none_or(valid_label);
        no_patterns
            && checked_labels
            && match selector.id.as_deref() {
                Some(raw) => IDS.contains(&raw.rsplit('/').next().unwrap_or(raw)),
                None => selector.text.is_some() || selector.description.is_some(),
            }
    })
}

fn validate_selector(selector: &Selector) -> bool {
    let valid_value = |value: &str| !value.trim().is_empty() && value.len() <= 400;
    package_valid(&selector.package)
        && (selector.id.is_some()
            || selector.text.is_some()
            || selector.contains.is_some()
            || selector.description.is_some()
            || selector.description_contains.is_some()
            || selector.class_contains.is_some())
        && selector.id.as_deref().is_none_or(valid_value)
        && selector.text.as_deref().is_none_or(valid_value)
        && selector.contains.as_deref().is_none_or(valid_value)
        && selector.description.as_deref().is_none_or(valid_value)
        && selector
            .description_contains
            .as_deref()
            .is_none_or(valid_value)
        && selector.class_contains.as_deref().is_none_or(valid_value)
}

pub const PRESETS: &[(&str, &str, &str)] = &[
    (
        "@selftest",
        "Самотест PhoneHub",
        include_str!("../scenarios/selftest.json"),
    ),
    (
        "@tiktok",
        "Передать в TikTok",
        include_str!("../scenarios/tiktok.json"),
    ),
    (
        "@reels",
        "Передать в Instagram",
        include_str!("../scenarios/reels.json"),
    ),
    (
        "@shorts",
        "Передать в YouTube",
        include_str!("../scenarios/shorts.json"),
    ),
    (
        "@facebook",
        "Передать в Facebook",
        include_str!("../scenarios/facebook.json"),
    ),
    (
        "@threads",
        "Передать в Threads",
        include_str!("../scenarios/threads.json"),
    ),
    (
        "@editor-tiktok",
        "TikTok • редактор",
        include_str!("../scenarios/editor-tiktok.json"),
    ),
    (
        "@editor-reels",
        "Instagram Reels • редактор",
        include_str!("../scenarios/editor-reels.json"),
    ),
    (
        "@editor-shorts",
        "YouTube Shorts • редактор",
        include_str!("../scenarios/editor-shorts.json"),
    ),
    (
        "@editor-facebook",
        "Facebook Reels • редактор",
        include_str!("../scenarios/editor-facebook.json"),
    ),
    (
        "@editor-threads",
        "Threads • редактор",
        include_str!("../scenarios/editor-threads.json"),
    ),
    (
        "@phoneagent-tiktok",
        "TikTok • с главной",
        include_str!("../scenarios/phoneagent-tiktok.json"),
    ),
    (
        "@phoneagent-reels",
        "Instagram Reels • с главной",
        include_str!("../scenarios/phoneagent-reels.json"),
    ),
    (
        "@phoneagent-shorts",
        "YouTube Shorts • с главной",
        include_str!("../scenarios/phoneagent-shorts.json"),
    ),
    (
        "@phoneagent-facebook",
        "Facebook Reels • с главной",
        include_str!("../scenarios/phoneagent-facebook.json"),
    ),
    (
        "@phoneagent-threads",
        "Threads • с главной",
        include_str!("../scenarios/phoneagent-threads.json"),
    ),
];

pub fn load_ref(value: &str) -> Result<Scenario, Box<dyn std::error::Error>> {
    if let Some((_, _, json)) = PRESETS.iter().find(|(key, _, _)| *key == value) {
        let scenario: Scenario = serde_json::from_str(json)?;
        scenario.validate()?;
        return Ok(scenario);
    }
    Scenario::load(Path::new(value.trim_matches('"')))
}

type ScenarioError = Box<dyn std::error::Error>;

fn exists(
    selector: &Selector,
    send: &mut impl FnMut(&str) -> Result<String, ScenarioError>,
) -> Result<bool, ScenarioError> {
    match send(&format!("exists {}", serde_json::to_string(selector)?))?.as_str() {
        "yes" => Ok(true),
        "no" => Ok(false),
        _ => Err("Некорректный ответ поиска".into()),
    }
}

/// Сколько дополнительно шаг ждёт, пока приложение грузит экран.
pub const LOADING_EXTRA_MS: u64 = 60_000;

/// Виден ли на экране индикатор загрузки. Нечитаемое дерево загрузкой не
/// считается: шаг тогда завершается как обычно.
fn loading_visible(
    send: &mut impl FnMut(&str) -> Result<String, ScenarioError>,
) -> Result<bool, ScenarioError> {
    let raw = send("tree")?;
    let nodes: Vec<crate::escape::Node> = serde_json::from_str(&raw).unwrap_or_default();
    Ok(crate::escape::loading(&nodes))
}

/// Ждать появления любого из селекторов. Пока на экране виден индикатор
/// загрузки, ожидание продлевается до жёсткого предела: медленная загрузка
/// редактора после передачи ролика не должна ронять шаг.
fn find<'a>(
    selectors: &'a [Selector],
    timeout_ms: u64,
    stop: &impl Fn() -> Result<(), ScenarioError>,
    pause: &impl Fn(Duration) -> Result<(), ScenarioError>,
    send: &mut impl FnMut(&str) -> Result<String, ScenarioError>,
) -> Result<Option<&'a Selector>, ScenarioError> {
    let mut deadline = Instant::now() + Duration::from_millis(timeout_ms);
    let hard = Instant::now() + Duration::from_millis(timeout_ms + LOADING_EXTRA_MS);
    loop {
        for selector in selectors {
            stop()?;
            if exists(selector, send)? {
                return Ok(Some(selector));
            }
            if Instant::now() >= deadline {
                if Instant::now() < hard && loading_visible(send).unwrap_or(false) {
                    deadline = (Instant::now() + Duration::from_millis(5000)).min(hard);
                    continue;
                }
                return Ok(None);
            }
        }
        pause(Duration::from_millis(150))?;
    }
}

/// Агент отказал нажать элемент: он найден, но нажать его пока нельзя —
/// кнопка ещё не активна или под селектор подошло несколько элементов.
fn not_clickable(error: &ScenarioError) -> bool {
    let message = error.to_string();
    [
        "Элемент нельзя нажать",
        "Нажатие отклонено",
        "Несколько подходящих элементов",
    ]
    .iter()
    .any(|mark| message.contains(mark))
}

/// Нажать элемент, дождавшись, пока он станет нажимаемым. Отказ агента
/// «нажать нельзя» — не сбой шага, а задержка интерфейса: кнопка «Далее»
/// активна только после выбора ролика. Если до конца ожидания нажать её
/// действием доступности нельзя, нажимаем по координатам центра. Возвращает
/// `None`, если элемент так и не появился.
fn click_when_ready(
    selectors: &[Selector],
    timeout_ms: u64,
    stop: &impl Fn() -> Result<(), ScenarioError>,
    pause: &impl Fn(Duration) -> Result<(), ScenarioError>,
    send: &mut impl FnMut(&str) -> Result<String, ScenarioError>,
) -> Result<Option<Selector>, ScenarioError> {
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    let mut refused = None;
    loop {
        let left = deadline
            .saturating_duration_since(Instant::now())
            .as_millis() as u64;
        let Some(selector) = find(selectors, left, stop, pause, send)? else {
            return match refused {
                Some((error, selector)) => tap_or_error(&selector, error, send),
                None => Ok(None),
            };
        };
        stop()?;
        let command = format!("click {}", serde_json::to_string(selector)?);
        match send(&command) {
            Ok(_) => return Ok(Some(selector.clone())),
            Err(error) if not_clickable(&error) => {
                if Instant::now() >= deadline {
                    return tap_or_error(selector, error, send);
                }
                refused = Some((error, selector.clone()));
                pause(Duration::from_millis(400))?;
            }
            Err(error) => return Err(error),
        }
    }
}

/// Последняя попытка нажать кнопку, которую агент нажимать отказывается:
/// нажатие по координатам её центра. Агент без такой команды вернёт ошибку,
/// и шаг завершится исходным отказом.
fn tap_or_error(
    selector: &Selector,
    error: ScenarioError,
    send: &mut impl FnMut(&str) -> Result<String, ScenarioError>,
) -> Result<Option<Selector>, ScenarioError> {
    let command = format!("tap_node {}", serde_json::to_string(selector)?);
    if send(&command).is_ok() {
        return Ok(Some(selector.clone()));
    }
    Err(error)
}

/// Точный селектор элемента дерева: пакет, идентификатор, подписи и
/// нажимаемость. Нужен, чтобы нажать конкретный элемент, когда под
/// селектор маршрута подходит несколько.
fn exact_selector(node: &crate::escape::Node) -> Selector {
    Selector {
        package: node.package.clone(),
        id: (!node.id.trim().is_empty()).then(|| node.id.clone()),
        text: (!node.text.trim().is_empty()).then(|| node.text.clone()),
        contains: None,
        description: (!node.description.trim().is_empty()).then(|| node.description.clone()),
        description_contains: None,
        class_contains: None,
        clickable: Some(node.clickable),
    }
}

/// Единственное поле ввода приложения на экране. Подпись поля меняется от версии
/// и языка приложения («Опишите» → «Добавьте описание…»), и селекторы маршрута
/// перестают находить его. Ровно одно поле — значит, это то самое поле; двух
/// полей недостаточно, чтобы решить, какое из них наше.
fn single_editable(
    package: &str,
    send: &mut impl FnMut(&str) -> Result<String, ScenarioError>,
) -> Option<Selector> {
    let tree = send("tree").ok()?;
    let nodes: Vec<crate::escape::Node> = serde_json::from_str(&tree).ok()?;
    let mut fields = nodes
        .into_iter()
        .filter(|node| node.package == package && node.editable);
    let field = fields.next()?;
    fields.next().is_none().then(|| exact_selector(&field))
}

/// Совпадает ли узел дерева с селектором по правилам агента: идентификатор
/// можно задать коротко («ojk»), подпись сравнивается без учёта регистра и
/// подходит и к тексту, и к описанию. По этим правилам агент отвечает на
/// `exists`, по ним же шаг перебирает элементы. Поле `class_contains` агент
/// проверяет по имени класса, которого в дереве нет, поэтому здесь оно не
/// учитывается: в кнопках «Далее» оно запрещено проверкой маршрута.
pub fn agent_matches(selector: &Selector, node: &crate::escape::Node) -> bool {
    if selector.package != node.package {
        return false;
    }
    if selector.clickable.is_some_and(|want| want != node.clickable) {
        return false;
    }
    let wanted = |value: &Option<String>| {
        value
            .as_deref()
            .unwrap_or_default()
            .trim()
            .to_lowercase()
    };
    let text = node.text.trim().to_lowercase();
    let description = node.description.trim().to_lowercase();
    let id = selector.id.as_deref().unwrap_or_default().trim();
    let id_ok = id.is_empty()
        || node.id == id
        || (!id.contains('/') && node.id.rsplit('/').next() == Some(id));
    let text_ok = {
        let want = wanted(&selector.text);
        want.is_empty() || text == want || description == want
    };
    let contains_ok = {
        let want = wanted(&selector.contains);
        want.is_empty() || text.contains(&want) || description.contains(&want)
    };
    let description_ok = {
        let want = wanted(&selector.description);
        want.is_empty() || description == want
    };
    let description_contains_ok = {
        let want = wanted(&selector.description_contains);
        want.is_empty() || description.contains(&want)
    };
    id_ok && text_ok && contains_ok && description_ok && description_contains_ok
}

/// Элементы дерева, подходящие под любой из селекторов, в порядке обхода.
/// В дереве остаются элементы скрытых экранов (кнопка «Далее» скрытой
/// галереи под редактором): нажатие по ним принимается, но ничего не меняет.
fn candidates(selectors: &[Selector], tree: &str) -> Vec<Selector> {
    let nodes: Vec<crate::escape::Node> = serde_json::from_str(tree).unwrap_or_default();
    let mut found: Vec<Selector> = Vec::new();
    for node in nodes
        .iter()
        .filter(|node| selectors.iter().any(|selector| agent_matches(selector, node)))
    {
        let exact = exact_selector(node);
        if !found.contains(&exact) {
            found.push(exact);
        }
    }
    found
}

/// Сколько раз на одном шаге можно обойти неожиданный экран.
pub const RECOVERY_ROUNDS: usize = 3;

/// Сколько кнопок «Далее» перебирается за один переход редактора.
const EDITOR_CANDIDATES: usize = 8;

/// Сколько ждём, пока нажатая кнопка изменит экран. Переход бывает медленным:
/// без ожидания живая кнопка выглядит нерабочей, и шаг нажимает следующую.
const EDITOR_EFFECT_MS: u64 = 2_000;

/// Изменился ли экран после нажатия.
fn screen_changed(
    before: &str,
    stop: &impl Fn() -> Result<(), ScenarioError>,
    pause: &impl Fn(Duration) -> Result<(), ScenarioError>,
    send: &mut impl FnMut(&str) -> Result<String, ScenarioError>,
) -> Result<bool, ScenarioError> {
    let deadline = Instant::now() + Duration::from_millis(EDITOR_EFFECT_MS);
    loop {
        pause(Duration::from_millis(250))?;
        stop()?;
        if send("tree")? != before {
            return Ok(true);
        }
        if Instant::now() >= deadline {
            return Ok(false);
        }
    }
}

/// Шаг, после которого видео уже в приложении: до него обход ведёт к кнопке
/// шага, после — только расчищает экран.
fn hands_off_media(step: &Step) -> bool {
    matches!(
        step,
        Step::Share { .. }
            | Step::Publish { .. }
            | Step::PublishAny { .. }
            | Step::Cover { .. }
            | Step::FillField { .. }
            | Step::TextIn { .. }
            | Step::CaptionIn { .. }
            | Step::Text { .. }
            | Step::Caption
            | Step::SelectMedia { .. }
    )
}

/// Цель, режим и слова для модели на упавшем шаге: по каким селекторам видно,
/// что маршрут снова на месте, и как можно обойти помеху. Шаги без селекторов
/// (ввод текста, жесты, открытие приложений, проверка черновика) обхода не имеют.
/// Дождаться, пока цель шага появится на экране: исправленный маршрут должен
/// приводить к тому, что ждёт следующий шаг.
fn goal_visible(
    goal: &crate::escape::Goal,
    send: &mut impl FnMut(&str) -> Result<String, ScenarioError>,
    timeout: Duration,
) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if let Ok(raw) = send("tree") {
            let nodes: Vec<crate::escape::Node> = serde_json::from_str(&raw).unwrap_or_default();
            if crate::escape::visible(&nodes, goal) {
                return true;
            }
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(400));
    }
}

fn recovery_goal(
    step: &Step,
    handed_off: bool,
    media: Option<&str>,
) -> Option<(crate::escape::Goal, crate::escape::Mode, String)> {
    use crate::escape::Mode;
    let after = if handed_off { Mode::Clear } else { Mode::Reach };
    let publish = "кнопку публикации (её нажмёт маршрут, тебе нажимать нельзя)";
    let (package, selectors, mode, target) = match step {
        Step::WaitFor { selector, .. } | Step::Click { selector } => {
            (selector.package.clone(), vec![selector.clone()], after, String::new())
        }
        Step::FindAny { selectors, action, .. } if !matches!(action, FindAction::RequireAbsent) => {
            (selectors.first()?.package.clone(), selectors.clone(), after, String::new())
        }
        Step::AdvanceEditor { ready, next, .. } => {
            let package = ready.first()?.package.clone();
            let mut all = ready.clone();
            all.extend_from_slice(next);
            (package, all, Mode::Clear, String::new())
        }
        Step::SetAudience { open, .. } => (
            open.first()?.package.clone(),
            open.clone(),
            Mode::Clear,
            String::new(),
        ),
        Step::FillField { selectors, .. } => (
            selectors.first()?.package.clone(),
            selectors.clone(),
            Mode::Clear,
            String::new(),
        ),
        Step::SelectMedia { package, .. } => {
            let name = media?;
            let selectors: Vec<Selector> = serde_json::from_value(serde_json::json!([
                {"package":package,"text":name},
                {"package":package,"description":name}
            ]))
            .ok()?;
            (
                package.clone(),
                selectors,
                Mode::Dismiss,
                format!("файл «{name}» в галерее"),
            )
        }
        Step::Publish { target, .. } => (
            target.package.clone(),
            vec![target.clone()],
            Mode::Clear,
            publish.to_owned(),
        ),
        Step::PublishAny { targets, .. } => (
            targets.first()?.package.clone(),
            targets.clone(),
            Mode::Clear,
            publish.to_owned(),
        ),
        _ => return None,
    };
    if selectors.is_empty() {
        return None;
    }
    let goal = crate::escape::Goal { package, selectors };
    let target = if target.is_empty() {
        crate::escape::wanted(&goal)
    } else {
        target
    };
    Some((goal, mode, target))
}

/// Имя шага для улик сбоя и сообщений.
pub fn step_operation(step: &Step) -> &'static str {
    match step {
        Step::Open { .. } => "open",
        Step::WaitForApp { .. } => "wait_for_app",
        Step::Share { .. } => "share",
        Step::WaitFor { .. } => "wait_for",
        Step::Click { .. } => "click",
        Step::FindAny { .. } => "find_any",
        Step::AdvanceEditor { .. } => "advance_editor",
        Step::FillField { .. } => "fill_field",
        Step::SelectMedia { .. } => "select_media",
        Step::SetAudience { .. } => "set_audience",
        Step::Cover { .. } => "cover",
        Step::PublishAny { .. } => "publish_any",
        Step::Publish { .. } => "publish",
        Step::Review { .. } => "review",
        Step::HideKeyboard => "hide_keyboard",
        Step::TextIn { .. } => "text_in",
        Step::CaptionIn { .. } => "caption_in",
        Step::Text { .. } => "text",
        Step::Caption => "caption",
        Step::Tap { .. } => "tap",
        Step::Swipe { .. } => "swipe",
        Step::Wait { .. } => "wait",
        Step::Wake => "wake",
        Step::Lock => "lock",
        Step::Home => "home",
        Step::Back => "back",
    }
}

/// Сведения об упавшем навигационном шаге, которые получают улики сбоя,
/// восстановление экрана и исправление маршрута.
pub struct Failure<'a> {
    pub step: usize,
    pub operation: &'static str,
    pub error: &'a str,
    pub route: &'a Scenario,
    pub goal: Option<&'a crate::escape::Goal>,
    /// Как можно обойти помеху на этом шаге.
    pub mode: crate::escape::Mode,
    /// Что должно снова появиться на экране, словами для модели.
    pub target: &'a str,
    pub blocked: &'a [Selector],
}

/// Итог восстановления на упавшем навигационном шаге.
pub enum Recovery {
    /// Экран восстановлен, упавший шаг можно повторить.
    Escaped,
    /// Модель предложила исправленный маршрут: его пробуют с упавшего шага.
    Repaired(Scenario),
    /// Восстановить не удалось, вернуть исходную ошибку.
    Unrecovered,
}

/// Сохранить улики сбоя навигационного шага: дерево экрана, кадр, номер и имя
/// шага, текст ошибки. Папка с отметкой времени и площадкой создаётся в
/// каталоге данных приложения.
pub fn save_failure(
    platform: &str,
    step: usize,
    operation: &str,
    error: &str,
    tree: &str,
    shot: &[u8],
) -> std::result::Result<std::path::PathBuf, Box<dyn std::error::Error>> {
    let root = crate::prefs::data_path("failures")?;
    save_failure_at(&root, platform, step, operation, error, tree, shot)
}

/// Сохранить улики подтверждения публикации, прочитанного со снимка: дерево
/// экрана, кадр и слова модели. Папка создаётся в каталоге данных приложения.
pub fn save_confirmation(
    platform: &str,
    step: usize,
    evidence: &str,
    tree: &str,
    shot: &[u8],
) -> std::result::Result<std::path::PathBuf, Box<dyn std::error::Error>> {
    let root = crate::prefs::data_path("confirmations")?;
    save_failure_at(&root, platform, step, "publish_result", evidence, tree, shot)
}

/// То же с явным каталогом улик (для проверок без рабочего профиля).
pub fn save_failure_at(
    root: &Path,
    platform: &str,
    step: usize,
    operation: &str,
    error: &str,
    tree: &str,
    shot: &[u8],
) -> std::result::Result<std::path::PathBuf, Box<dyn std::error::Error>> {
    std::fs::create_dir_all(root)?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_millis();
    let clean: String = platform
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    let label = if clean.is_empty() {
        "route".to_owned()
    } else {
        clean
    };
    let mut folder = None;
    for attempt in 0..16u32 {
        let name = if attempt == 0 {
            format!("{label}-{stamp}")
        } else {
            format!("{label}-{stamp}-{attempt}")
        };
        let candidate = root.join(name);
        match std::fs::create_dir(&candidate) {
            Ok(()) => {
                folder = Some(candidate);
                break;
            }
            Err(candidate_error)
                if candidate_error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(candidate_error) => return Err(candidate_error.into()),
        }
    }
    let folder = folder.ok_or("Не удалось создать папку улик")?;
    std::fs::write(folder.join("tree.json"), tree)?;
    if !shot.is_empty() {
        std::fs::write(folder.join("shot.jpg"), shot)?;
    }
    let info = serde_json::json!({
        "platform": platform,
        "step": step,
        "operation": operation,
        "error": error,
        "at": stamp,
    });
    std::fs::write(folder.join("step.json"), serde_json::to_vec_pretty(&info)?)?;
    Ok(folder)
}

impl Scenario {
    pub fn load(path: &Path) -> Result<Self, Box<dyn std::error::Error>> {
        let bytes = std::fs::read(path)?;
        if bytes.len() > 262_144 {
            return Err("Сценарий слишком большой".into());
        }
        let scenario: Self = serde_json::from_slice(&bytes)?;
        scenario.validate()?;
        Ok(scenario)
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.name.trim().is_empty()
            || self.name.len() > 200
            || self.steps.is_empty()
            || self.steps.len() > 100
        {
            return Err("Нужно название и от 1 до 100 шагов".into());
        }
        let valid_point = |point: &[u16; 2]| point.iter().all(|v| *v <= 10_000);
        for (index, step) in self.steps.iter().enumerate() {
            let valid = match step {
                Step::Open { package } => package_valid(package),
                Step::WaitForApp {
                    package,
                    timeout_ms,
                } => package_valid(package) && (100..=30_000).contains(timeout_ms),
                Step::Share { package } => package.as_deref().is_none_or(package_valid),
                Step::Click { selector } => validate_selector(selector),
                Step::WaitFor {
                    selector,
                    timeout_ms,
                } => validate_selector(selector) && (100..=30_000).contains(timeout_ms),
                Step::FindAny {
                    selectors,
                    timeout_ms,
                    action,
                    skip_if,
                    only_if,
                } => {
                    selector_group(selectors)
                        && (100..=60_000).contains(timeout_ms)
                        && (skip_if.is_empty()
                            || (matches!(action, FindAction::Click | FindAction::ClickIfPresent)
                                && selector_group(skip_if)))
                        && (only_if.is_empty() || selector_group(only_if))
                }
                Step::AdvanceEditor {
                    ready,
                    next,
                    timeout_ms,
                    max_steps,
                } => {
                    selector_group(ready)
                        && selector_group(next)
                        && editor_next_allowed(next)
                        && (1..=5).contains(max_steps)
                        && (100..=30_000).contains(timeout_ms)
                        && ready
                            .iter()
                            .chain(next)
                            .all(|s| s.package == ready[0].package)
                }
                Step::FillField {
                    selectors,
                    timeout_ms,
                    ..
                } => {
                    selector_group(selectors)
                        && (100..=30_000).contains(timeout_ms)
                        && selectors.iter().all(|s| s.package == selectors[0].package)
                }
                Step::SelectMedia {
                    package,
                    timeout_ms,
                    duration_fallback,
                } => {
                    package_valid(package)
                        && (100..=30_000).contains(timeout_ms)
                        && (!duration_fallback
                            || matches!(
                                package.as_str(),
                                "com.zhiliaoapp.musically" | "com.instagram.android"
                            ))
                }
                Step::SetAudience {
                    open,
                    made_for_kids,
                    general,
                    dialog,
                    ..
                } => {
                    selector_group(open)
                        && selector_group(made_for_kids)
                        && selector_group(general)
                        && open
                            .iter()
                            .chain(made_for_kids)
                            .chain(general)
                            .all(|s| s.package == open[0].package)
                        && dialog.as_ref().is_none_or(|dialog| {
                            dialog.groups().into_iter().all(|group| {
                                selector_group(group)
                                    && group.iter().all(|s| s.package == open[0].package)
                            })
                        })
                }
                Step::Cover { flow } => {
                    let groups = flow.groups();
                    groups[..4].iter().all(|group| selector_group(group))
                        && groups[4..]
                            .iter()
                            .all(|group| group.is_empty() || selector_group(group))
                        && crate::cover::supported(&flow.entry[0].package)
                        && groups
                            .into_iter()
                            .flatten()
                            .all(|selector| selector.package == flow.entry[0].package)
                }
                Step::PublishAny {
                    targets,
                    confirmations,
                    confirm_gate,
                    confirm_targets,
                    timeout_ms,
                } => {
                    selector_group(targets)
                        && selector_group(confirmations)
                        && (confirm_gate.is_empty() && confirm_targets.is_empty()
                            || selector_group(confirm_gate) && selector_group(confirm_targets))
                        && targets
                            .iter()
                            .chain(confirmations)
                            .chain(confirm_gate)
                            .chain(confirm_targets)
                            .all(|s| s.package == targets[0].package)
                        && (100..=180_000).contains(timeout_ms)
                }
                Step::Publish {
                    target,
                    confirmation,
                    timeout_ms,
                } => {
                    validate_selector(target)
                        && validate_selector(confirmation)
                        && target.package == confirmation.package
                        && (100..=60_000).contains(timeout_ms)
                }
                Step::Review { reason } => !reason.trim().is_empty() && reason.len() <= 500,
                Step::TextIn { package, value } => package_valid(package) && value.len() <= 8_000,
                Step::CaptionIn { package } => package_valid(package),
                Step::Text { value } => value.len() <= 8_000,
                Step::Tap {
                    x,
                    y,
                    unless,
                    timeout_ms,
                } => {
                    valid_point(&[*x, *y])
                        && (unless.is_empty() || selector_group(unless))
                        && (100..=60_000).contains(timeout_ms)
                }
                Step::Swipe { from, to } => valid_point(from) && valid_point(to),
                Step::Wait { ms } => *ms <= 30_000,
                _ => true,
            };
            if !valid {
                return Err(format!("Недопустимый шаг {}", index + 1));
            }
        }
        Ok(())
    }

    pub fn needs_file(&self) -> bool {
        self.steps
            .iter()
            .any(|s| matches!(s, Step::Share { .. } | Step::SelectMedia { .. }))
    }

    pub fn needs_review(&self) -> bool {
        self.steps
            .iter()
            .any(|step| matches!(step, Step::Review { .. }))
    }

    pub fn has_cover(&self) -> bool {
        self.steps
            .iter()
            .any(|step| matches!(step, Step::Cover { .. }))
    }

    pub fn needs_extended_agent(&self) -> bool {
        self.steps.iter().any(|step| match step {
            Step::FindAny { .. }
            | Step::WaitForApp { .. }
            | Step::Publish { .. }
            | Step::PublishAny { .. }
            | Step::AdvanceEditor { .. }
            | Step::FillField { .. }
            | Step::SelectMedia { .. }
            | Step::SetAudience { .. }
            | Step::Review { .. }
            | Step::HideKeyboard
            | Step::TextIn { .. }
            | Step::CaptionIn { .. } => true,
            Step::Click { selector } | Step::WaitFor { selector, .. } => {
                selector.contains.is_some()
                    || selector.description.is_some()
                    || selector.description_contains.is_some()
                    || selector.class_contains.is_some()
                    || selector.clickable.is_some()
            }
            Step::Tap { unless, .. } => !unless.is_empty(),
            _ => false,
        })
    }

    pub fn needs_editor_agent(&self) -> bool {
        self.steps
            .iter()
            .any(|step| matches!(step, Step::FillField { .. }))
    }

    #[allow(dead_code)]
    pub fn run(
        &self,
        caption: &str,
        media: Option<&str>,
        cancelled: impl Fn() -> bool,
        progress: impl FnMut(usize, usize, &str),
        send: impl FnMut(&str) -> Result<String, ScenarioError>,
    ) -> Result<usize, ScenarioError> {
        self.run_mode(caption, media, true, cancelled, progress, send)
            .map(|result| result.0)
    }

    pub fn run_mode(
        &self,
        caption: &str,
        media: Option<&str>,
        allow_publish: bool,
        cancelled: impl Fn() -> bool,
        progress: impl FnMut(usize, usize, &str),
        send: impl FnMut(&str) -> Result<String, ScenarioError>,
    ) -> Result<(usize, bool), ScenarioError> {
        self.run_with_cover(
            caption,
            media,
            allow_publish,
            cancelled,
            progress,
            send,
            |_| Ok(()),
        )
    }

    pub fn run_with_cover(
        &self,
        caption: &str,
        media: Option<&str>,
        allow_publish: bool,
        cancelled: impl Fn() -> bool,
        progress: impl FnMut(usize, usize, &str),
        send: impl FnMut(&str) -> Result<String, ScenarioError>,
        cover: impl FnMut(&crate::cover::Flow) -> Result<(), ScenarioError>,
    ) -> Result<(usize, bool), Box<dyn std::error::Error>> {
        self.run_with_recovery(
            caption,
            media,
            allow_publish,
            cancelled,
            progress,
            send,
            cover,
            &mut |_: &Failure<'_>| Ok(Recovery::Unrecovered),
            &mut |_: &Failure<'_>| {},
            &mut |_: &Scenario| Err("Ревизия маршрута не сохраняется".into()),
        )
    }

    /// Кнопки, которые маршруту нажимать нельзя: публикация и её подтверждение.
    pub fn blocked_targets(&self) -> Vec<Selector> {
        let mut blocked = Vec::new();
        for step in &self.steps {
            match step {
                Step::Publish {
                    target,
                    confirmation,
                    ..
                } => {
                    blocked.push(target.clone());
                    blocked.push(confirmation.clone());
                }
                Step::PublishAny {
                    targets,
                    confirmations,
                    confirm_gate,
                    confirm_targets,
                    ..
                } => {
                    blocked.extend(targets.iter().cloned());
                    blocked.extend(confirmations.iter().cloned());
                    blocked.extend(confirm_gate.iter().cloned());
                    blocked.extend(confirm_targets.iter().cloned());
                }
                _ => {}
            }
        }
        blocked
    }

/// Маршрут с обходом неожиданного экрана и исправлением навигационных
    /// шагов. `recover` вызывается на каждом шаге, у которого есть цель, до
    /// трёх раз на шаг и только до нажатия финальной кнопки: нажатие публикации
    /// не повторяется. `on_failure` получает улики сбоя, а `commit` сохраняет
    /// исправленный маршрут как новую ревизию.
    #[allow(clippy::too_many_arguments)]
    pub fn run_with_recovery(
        &self,
        caption: &str,
        media: Option<&str>,
        allow_publish: bool,
        cancelled: impl Fn() -> bool,
        mut progress: impl FnMut(usize, usize, &str),
        mut send: impl FnMut(&str) -> Result<String, ScenarioError>,
        mut cover: impl FnMut(&crate::cover::Flow) -> Result<(), ScenarioError>,
        recover: &mut dyn FnMut(&Failure<'_>) -> Result<Recovery, Box<dyn std::error::Error>>,
        on_failure: &mut dyn FnMut(&Failure<'_>),
        commit: &mut dyn FnMut(&Scenario) -> Result<String, Box<dyn std::error::Error>>,
    ) -> Result<(usize, bool), Box<dyn std::error::Error>> {
        self.run_recovering(
            0,
            false,
            caption,
            media,
            allow_publish,
            &cancelled,
            &mut progress,
            &mut send,
            &mut cover,
            recover,
            on_failure,
            commit,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn run_recovering(
        &self,
        start: usize,
        mut handed_off: bool,
        caption: &str,
        media: Option<&str>,
        allow_publish: bool,
        cancelled: &dyn Fn() -> bool,
        progress: &mut dyn FnMut(usize, usize, &str),
        mut send: &mut dyn FnMut(&str) -> Result<String, ScenarioError>,
        mut cover: &mut dyn FnMut(&crate::cover::Flow) -> Result<(), ScenarioError>,
        recover: &mut dyn FnMut(&Failure<'_>) -> Result<Recovery, Box<dyn std::error::Error>>,
        on_failure: &mut dyn FnMut(&Failure<'_>),
        commit: &mut dyn FnMut(&Scenario) -> Result<String, Box<dyn std::error::Error>>,
    ) -> Result<(usize, bool), Box<dyn std::error::Error>> {
        self.validate()?;
        if caption.len() > 8_000 {
            return Err("Описание слишком длинное".into());
        }
        if self.needs_file() && media.is_none() {
            return Err("Нужен отправленный файл".into());
        }
        let stop = || {
            if cancelled() {
                Err::<(), Box<dyn std::error::Error>>("Сценарий остановлен".into())
            } else {
                Ok(())
            }
        };
        let pause = |duration: Duration| -> Result<(), Box<dyn std::error::Error>> {
            let end = Instant::now() + duration;
            while let Some(left) = end.checked_duration_since(Instant::now()) {
                stop()?;
                std::thread::sleep(left.min(Duration::from_millis(50)));
            }
            Ok(())
        };
let mut route = self.clone();
        let mut blocked = route.blocked_targets();
        let mut i = start;
        'steps: while i < route.steps.len() {
            let step = route.steps[i].clone();
            let dry = if !allow_publish {
                match &step {
                    Step::Publish {
                        target, timeout_ms, ..
                    } => Some((vec![target.clone()], *timeout_ms)),
                    Step::PublishAny {
                        targets,
                        timeout_ms,
                        ..
                    } => Some((targets.clone(), *timeout_ms)),
                    _ => None,
                }
            } else {
                None
            };
            stop()?;
            let pressed = std::cell::Cell::new(false);
            let halted = std::cell::Cell::new(false);
            let mut rounds = 0;
            let mut noted = false;
            let result = loop {
                let attempt = (|| -> Result<(), Box<dyn std::error::Error>> {
                if let Some((targets, time)) = &dry {
                    progress(i + 1, route.steps.len(), "Пробный прогон • проверка кнопки");
                    find(targets, (*time).min(25_000), &stop, &pause, &mut send)?
                        .ok_or("Кнопка публикации не найдена в пробном прогоне")?;
                    return Ok(());
                }
                let cmd = match &step {
                    Step::Open { package } => format!("open {package}"),
                    Step::WaitForApp {
                        package,
                        timeout_ms,
                    } => {
                        progress(i + 1, route.steps.len(), "Проверка открытого приложения");
                        let deadline = Instant::now() + Duration::from_millis(*timeout_ms);
                        loop {
                            stop()?;
                            let state: serde_json::Value = serde_json::from_str(&send("state")?)?;
                            if state["screen"] == true
                                && state["locked"] == false
                                && state["package"] == package.as_str()
                            {
                                return Ok(());
                            }
                            if Instant::now() >= deadline {
                                return Err(
                                    if state["screen"] == false || state["locked"] == true {
                                        "Экран выключен или телефон заблокирован"
                                    } else {
                                        "Целевое приложение не открылось. Проверьте экран телефона"
                                    }
                                    .into(),
                                );
                            }
                            pause(Duration::from_millis(250))?;
                        }
                    }
                    Step::Share { package } => {
                        let name = media.ok_or("Нужен отправленный файл")?;
                        if let Some(pkg) = package {
                            format!(
                                "share_to {}",
                                serde_json::json!({"package":pkg,"name":name,"caption":caption})
                            )
                        } else {
                            format!("share {name}")
                        }
                    }
                    Step::Click { selector } => {
                        format!("click {}", serde_json::to_string(selector)?)
                    }
                    Step::WaitFor {
                        selector,
                        timeout_ms,
                    } => {
                        progress(i + 1, route.steps.len(), "Поиск элемента");
                        find(
                            std::slice::from_ref(selector),
                            *timeout_ms,
                            &stop,
                            &pause,
                            &mut send,
                        )?
                        .ok_or("Элемент не найден до истечения времени")?;
                        return Ok(());
                    }
                    Step::FindAny {
                        selectors,
                        action,
                        timeout_ms,
                        skip_if,
                        only_if,
                    } => {
                        progress(i + 1, route.steps.len(), "Поиск подходящего элемента");
                        if !only_if.is_empty() {
                            let mut allowed = false;
                            for guard in only_if {
                                stop()?;
                                if exists(guard, &mut send)? {
                                    allowed = true;
                                    break;
                                }
                            }
                            if !allowed {
                                return Ok(());
                            }
                        }
                        for screen in skip_if {
                            stop()?;
                            if exists(screen, &mut send)? {
                                return Ok(());
                            }
                        }
                        if matches!(action, FindAction::RequireAbsent) {
                            for selector in selectors {
                                stop()?;
                                if exists(selector, &mut send)? {
                                    return Err("Открыт предыдущий черновик. Завершите его перед новым заданием".into());
                                }
                            }
                            return Ok(());
                        }
                        if matches!(action, FindAction::Wait) {
                            find(selectors, *timeout_ms, &stop, &pause, &mut send)?
                                .ok_or("Элемент не найден до истечения времени")?;
                            return Ok(());
                        }
                        let clicked =
                            click_when_ready(selectors, *timeout_ms, &stop, &pause, &mut send)?;
                        if clicked.is_none() && !matches!(action, FindAction::ClickIfPresent) {
                            return Err("Элемент не найден до истечения времени".into());
                        }
                        return Ok(());
                    }
                    Step::AdvanceEditor {
                        ready,
                        next,
                        timeout_ms,
                        max_steps,
                    } => {
                        progress(i + 1, route.steps.len(), "Редактор • переход к описанию");
                        let mut choices = ready.clone();
                        choices.extend_from_slice(next);
                        for count in 0..=*max_steps {
                            let Some(found) =
                                find(&choices, *timeout_ms, &stop, &pause, &mut send)?
                            else {
                                // Подпись поля описания меняется от версии и языка
                                // приложения. Если на экране ровно одно поле ввода,
                                // это страница описания, даже если селекторы маршрута
                                // её не узнали.
                                let package = ready
                                    .first()
                                    .map_or("", |selector| selector.package.as_str());
                                if single_editable(package, &mut send).is_some() {
                                    return Ok(());
                                }
                                return Err(
                                    "Ни поле описания, ни кнопка «Далее» не найдены".into(),
                                );
                            };
                            if choices[..ready.len()]
                                .iter()
                                .any(|candidate| std::ptr::eq(candidate, found))
                            {
                                return Ok(());
                            }
                            if count == *max_steps {
                                return Err("Редактор не перешёл к описанию".into());
                            }
                            stop()?;
                            let screen = send("tree")?;
                            // Кнопок «Далее» в дереве бывает несколько: одна
                            // остаётся от скрытой галереи и нажатие по ней
                            // ничего не меняет. Перебираем подходящие элементы,
                            // пока экран не изменится. Если дерево не показывает
                            // ни одной кнопки, нажимаем по селекторам маршрута.
                            let mut targets = candidates(next, &screen);
                            if targets.is_empty() {
                                targets.extend(next.iter().cloned());
                            }
                            let mut advanced = false;
                            let mut refusal = None;
                            for target in targets.iter().take(EDITOR_CANDIDATES) {
                                stop()?;
                                match click_when_ready(
                                    std::slice::from_ref(target),
                                    (*timeout_ms).min(3000),
                                    &stop,
                                    &pause,
                                    &mut send,
                                ) {
                                    Ok(Some(_)) => {}
                                    Ok(None) => continue,
                                    Err(error) if not_clickable(&error) => {
                                        refusal = Some(error);
                                        continue;
                                    }
                                    Err(error) => return Err(error),
                                }
                                if screen_changed(&screen, &stop, &pause, &mut send)? {
                                    advanced = true;
                                    break;
                                }
                            }
                            if !advanced {
                                return Err(refusal.unwrap_or_else(|| {
                                    "После «Далее» экран не изменился. Повторное нажатие остановлено".into()
                                }));
                            }
                        }
                        return Err("Исчерпаны переходы редактора".into());
                    }
                    Step::FillField {
                        selectors,
                        field,
                        timeout_ms,
                    } => {
                        progress(i + 1, route.steps.len(), "Проверка поля и ввод");
                        let value = field_text(caption, *field);
                        let chosen =
                            match find(selectors, *timeout_ms, &stop, &pause, &mut send)? {
                                Some(selector) => selector.clone(),
                                None => {
                                    let package = selectors
                                        .first()
                                        .map_or("", |selector| selector.package.as_str());
                                    single_editable(package, &mut send)
                                        .ok_or("Поле редактора не найдено")?
                                }
                            };
                        stop()?;
                        format!(
                            "fill_field {}",
                            serde_json::json!({"selector":chosen,"value":value})
                        )
                    }
                    Step::SelectMedia {
                        package,
                        timeout_ms,
                        duration_fallback,
                    } => {
                        progress(i + 1, route.steps.len(), "Выбор файла по точному имени");
                        let name = media.ok_or("Нужен отправленный файл")?;
                        let selectors: [Selector; 2] = serde_json::from_value(serde_json::json!([
                            {"package":package,"text":name},
                            {"package":package,"description":name}
                        ]))?;
                        let time = if *duration_fallback {
                            (*timeout_ms).min(3000)
                        } else {
                            *timeout_ms
                        };
                        let Some(selector) = find(&selectors, time, &stop, &pause, &mut send)?
                        else {
                            if *duration_fallback {
                                progress(
                                    i + 1,
                                    route.steps.len(),
                                    "Сверка длительности первого видео",
                                );
                                send(if package == "com.zhiliaoapp.musically" {
                                    "select_recent_tiktok_video"
                                } else {
                                    "select_recent_instagram_video"
                                })?;
                                return Ok(());
                            }
                            return Err(
                                "В галерее не найдено точное имя отправленного файла".into()
                            );
                        };
                        stop()?;
                        format!("click {}", serde_json::to_string(selector)?)
                    }
                    Step::SetAudience {
                        open,
                        made_for_kids,
                        general,
                        choice,
                        dialog,
                    } => {
                        let Some(value) = choice else {
                            if allow_publish {
                                return Err("Укажите возрастную аудиторию YouTube".into());
                            }
                            return Ok(());
                        };
                        progress(i + 1, route.steps.len(), "Настройка аудитории YouTube");
                        let field = find(open, 8000, &stop, &pause, &mut send)?
                            .ok_or("Настройка аудитории не найдена")?;
                        stop()?;
                        send(&format!("click {}", serde_json::to_string(field)?))?;
                        let chosen = find(
                            if *value { made_for_kids } else { general },
                            8000,
                            &stop,
                            &pause,
                            &mut send,
                        )?
                        .ok_or("Вариант аудитории не найден")?;
                        stop()?;
                        send(&format!("click {}", serde_json::to_string(chosen)?))?;
                        if let Some(dialog) = dialog {
                            let confirmed = if *value {
                                &dialog.confirmed_for_kids
                            } else {
                                &dialog.confirmed_general
                            };
                            let mut outcomes = dialog.editor.clone();
                            outcomes.extend_from_slice(confirmed);
                            let shown = find(&outcomes, 8000, &stop, &pause, &mut send)?
                                .ok_or("YouTube не подтвердил выбор аудитории")?;
                            if outcomes[..dialog.editor.len()]
                                .iter()
                                .any(|entry| std::ptr::eq(entry, shown))
                            {
                                return Ok(());
                            }
                            let close = find(&dialog.close, 8000, &stop, &pause, &mut send)?
                                .ok_or("Кнопка возврата из выбора аудитории не найдена")?;
                            if !exists(shown, &mut send)? {
                                return Err("Подтверждение выбора аудитории ушло с экрана".into());
                            }
                            stop()?;
                            send(&format!("click {}", serde_json::to_string(close)?))?;
                        }
                        let editor = dialog
                            .as_ref()
                            .map_or(open.as_slice(), |dialog| dialog.editor.as_slice());
                        find(editor, 8000, &stop, &pause, &mut send)?
                            .ok_or("Редактор не вернулся после выбора аудитории")?;
                        return Ok(());
                    }
                    Step::PublishAny {
                        targets,
                        confirmations,
                        confirm_gate,
                        confirm_targets,
                        timeout_ms,
                    } => {
                        progress(i + 1, route.steps.len(), "Отправка и ожидание подтверждения");
                        // A success marker from an earlier post must never confirm this job.
                        for selector in confirmations.iter().chain(confirm_gate) {
                            if exists(selector, &mut send)? {
                                halted.set(true);
                                return Err(
                                    "На экране уже есть подтверждение другой публикации".into()
                                );
                            }
                        }
                        let target =
                            find(targets, (*timeout_ms).min(25_000), &stop, &pause, &mut send)?
                                .ok_or("Кнопка публикации не найдена")?;
                        stop()?;
                        pressed.set(true);
                        send(&format!("click {}", serde_json::to_string(target)?))?;
                        let mut outcomes = confirmations.clone();
                        outcomes.extend_from_slice(confirm_gate);
                        let found = find(&outcomes, *timeout_ms, &stop, &pause, &mut send)?
                            .ok_or("Результат публикации не подтверждён. Нажатие не повторяется")?;
                        if outcomes[..confirmations.len()]
                            .iter()
                            .any(|entry| std::ptr::eq(entry, found))
                        {
                            return Ok(());
                        }
                        stop()?;
                        let follow = find(confirm_targets, 8000, &stop, &pause, &mut send)?
                            .ok_or("Не найдена кнопка на отдельном экране подтверждения")?;
                        // Recheck the distinct dialog immediately before its own button.
                        if !exists(found, &mut send)? {
                            return Err("Диалог подтверждения ушёл с экрана".into());
                        }
                        stop()?;
                        send(&format!("click {}", serde_json::to_string(follow)?))?;
                        find(confirmations, *timeout_ms, &stop, &pause, &mut send)?
                            .ok_or("Результат публикации после подтверждения неизвестен")?;
                        return Ok(());
                    }
                    Step::Publish {
                        target,
                        confirmation,
                        timeout_ms,
                    } => {
                        progress(i + 1, route.steps.len(), "Публикация с проверкой результата");
                        if exists(confirmation, &mut send)? {
                            halted.set(true);
                            return Err(
                                "Экран подтверждения уже открыт. Действие остановлено".into()
                            );
                        }
                        stop()?;
                        find(
                            std::slice::from_ref(target),
                            *timeout_ms,
                            &stop,
                            &pause,
                            &mut send,
                        )?
                        .ok_or("Кнопка публикации не найдена")?;
                        stop()?;
                        pressed.set(true);
                        send(&format!("click {}", serde_json::to_string(target)?))?;
                        find(
                            std::slice::from_ref(confirmation),
                            *timeout_ms,
                            &stop,
                            &pause,
                            &mut send,
                        )?
                        .ok_or(
                            "Результат публикации не подтверждён. Проверьте вручную перед повтором",
                        )?;
                        return Ok(());
                    }
                    Step::Review { reason } => {
                        return Err(format!("Требуется доработка импорта: {reason}").into())
                    }
                    Step::Cover { flow } => return cover(flow),
                    Step::HideKeyboard => "hide_keyboard".into(),
                    Step::TextIn { package, value } => format!(
                        "text_in {}",
                        serde_json::json!({"package":package,"value":value})
                    ),
                    Step::CaptionIn { package } => format!(
                        "text_in {}",
                        serde_json::json!({"package":package,"value":caption})
                    ),
                    Step::Tap {
                        x,
                        y,
                        unless,
                        timeout_ms,
                    } => {
                        if !unless.is_empty() {
                            progress(i + 1, route.steps.len(), "Ожидание смены экрана");
                            let deadline = Instant::now() + Duration::from_millis(*timeout_ms);
                            loop {
                                stop()?;
                                let mut blocked = false;
                                for selector in unless {
                                    stop()?;
                                    if exists(selector, &mut send)? {
                                        blocked = true;
                                        break;
                                    }
                                }
                                if !blocked {
                                    break;
                                }
                                if Instant::now() >= deadline {
                                    return Err(
                                        "Экран не сменился — нажатие по месту отменено".into(),
                                    );
                                }
                                pause(Duration::from_millis(500))?;
                            }
                        }
                        format!("tap {x} {y}")
                    }
                    Step::Swipe { from, to } => {
                        format!("swipe {} {} {} {}", from[0], from[1], to[0], to[1])
                    }
                    Step::Text { value } => format!("text {value}"),
                    Step::Caption => format!("text {caption}"),
                    Step::Wait { ms } => {
                        progress(i + 1, route.steps.len(), "Пауза");
                        return pause(Duration::from_millis(*ms));
                    }
                    Step::Wake => "wake".into(),
                    Step::Lock => "lock".into(),
                    Step::Home => "home".into(),
                    Step::Back => "back".into(),
                };
                progress(
                    i + 1,
                    route.steps.len(),
                    cmd.split_once(' ').map_or(cmd.as_str(), |(op, _)| op),
                );
                send(&cmd)?;
                Ok(())
                })();
match attempt {
                    Ok(()) => break Ok(()),
                    Err(error) => {
                        let recovery = recovery_goal(&step, handed_off, media);
                        let error_text = error.to_string();
                        // После нажатия финальной кнопки и при неясном состоянии
                        // экрана обход не выполняется: нажатие не повторяется.
                        let safe = !pressed.get() && !halted.get();
                        let recoverable = safe && recovery.is_some() && rounds < RECOVERY_ROUNDS;
                        let failure = Failure {
                            step: i + 1,
                            operation: step_operation(&step),
                            error: &error_text,
                            route: &route,
                            goal: recovery.as_ref().map(|(goal, _, _)| goal),
                            mode: recovery
                                .as_ref()
                                .map_or(crate::escape::Mode::Clear, |(_, mode, _)| *mode),
                            target: recovery
                                .as_ref()
                                .map_or("", |(_, _, target)| target.as_str()),
                            blocked: &blocked,
                        };
                        // Улики сбоя нужны при любой остановке до нажатия
                        // финальной кнопки, даже если обойти экран нельзя.
                        if !noted && safe {
                            noted = true;
                            on_failure(&failure);
                        }
                        if !recoverable {
                            break Err(error);
                        }
                        rounds += 1;
                        progress(
                            i + 1,
                            route.steps.len(),
                            "Неожиданный экран • обход по подсказке модели",
                        );
                        let outcome = recover(&failure);
                        match outcome {
                            Ok(Recovery::Escaped) => continue,
                            Ok(Recovery::Unrecovered) => break Err(error),
                            Ok(Recovery::Repaired(fixed)) => {
                                if i >= fixed.steps.len() {
                                    break Err(error);
                                }
                                let total = fixed.steps.len();
                                let boundary = (i..total)
                                    .find(|&index| {
                                        let step = &fixed.steps[index];
                                        !crate::escape::editable(step)
                                            && !matches!(step, Step::Wait { .. } | Step::WaitForApp { .. })
                                    })
                                    .unwrap_or(total);
                                if boundary == i {
                                    break Err(error);
                                }
let sub = Scenario {
                                    name: fixed.name.clone(),
                                    steps: fixed.steps[i..boundary].to_vec(),
                                };
                                let trial = sub.run_with_cover(
                                    caption,
                                    media,
                                    false,
                                    cancelled,
                                    |index, _total, operation| progress(i + index, total, operation),
                                    &mut send,
                                    &mut cover,
                                );
                                if let Err(trial) = trial {
                                    progress(i + 1, total, &format!(
                                        "Пробный прогон исправленного маршрута не удался · {trial}"
                                    ));
                                    break Err(error);
                                }
                                // Исправленные шаги должны привести к тому, что ждёт
                                // следующий шаг: иначе модель «починила» маршрут впустую.
                                if let Some(step) = fixed.steps.get(boundary) {
                                    // Галерея сама проверит ролик по имени или длительности.
                                    if !matches!(step, Step::SelectMedia { .. }) {
                                        if let Some((goal, _, _)) =
                                            recovery_goal(step, handed_off, media)
                                        {
                                            if !goal_visible(&goal, &mut send, Duration::from_secs(3))
                                            {
                                                progress(
                                                    i + 1,
                                                    total,
                                                    "Пробный прогон исправленного маршрута не привёл к следующему шагу",
                                                );
                                                break Err(error);
                                            }
                                        }
                                    }
                                }
                                stop()?;
                                let name = commit(&fixed).map_err(|save| {
                                    format!("Пробный прогон прошёл, ревизия маршрута не сохранена · {save}")
                                })?;
                                progress(i + 1, total, &format!("Маршрут исправлен моделью • ревизия {name}"));
                                if boundary == total {
                                    return Ok((total, false));
                                }
                                route = fixed;
                                blocked = route.blocked_targets();
                                i = boundary;
                                continue 'steps;
                            }
Err(detail) => {
                                break Err(format!("{error} · обход не выполнен: {detail}").into())
                            }
                        }
                    }
                }
            };
            if let Err(e) = result {
                return Err(format!("Шаг {}: {e}", i + 1).into());
            }
            if dry.is_some() {
                return Ok((i, true));
            }
            if hands_off_media(&step) {
                handed_off = true;
            }
            i += 1;
        }
        Ok((route.steps.len(), false))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn existing_draft_stops_the_route_without_model_recovery() {
        let route: Scenario = serde_json::from_value(serde_json::json!({
            "name": "Проверка черновика",
            "steps": [{
                "op": "find_any",
                "action": "require_absent",
                "selectors": [{"package": "com.zhiliaoapp.musically", "id": "caption_edit"}]
            }]
        }))
        .unwrap();
        let error = route
            .run_with_recovery(
                "",
                None,
                false,
                || false,
                |_, _, _| {},
                |cmd| {
                    assert!(cmd.starts_with("exists "));
                    Ok("yes".into())
                },
                |_| Ok(()),
                &mut |_: &Failure<'_>| panic!("a draft check must not trigger recovery"),
                &mut |failure: &Failure<'_>| {
                    assert!(failure.goal.is_none());
                },
                &mut |_: &Scenario| panic!("a draft check must not save a route"),
            )
            .unwrap_err();
        assert!(error.to_string().contains("Открыт предыдущий черновик"));
    }

    #[test]
    fn shorts_audience_dialog_returns_to_upload_after_confirming_the_choice() {
        let mut route = load_ref("@editor-shorts").unwrap();
        route.steps.retain(|step| matches!(step, Step::SetAudience { .. } | Step::PublishAny { .. }));
        if let Step::SetAudience { choice, .. } = &mut route.steps[0] {
            *choice = Some(false);
        }
        let mut phase = 0;
        let result = route.run_mode("", None, false, || false, |_, _, _| {}, |cmd| {
            let (action, data) = cmd.split_once(' ').unwrap();
            let selector: serde_json::Value = serde_json::from_str(data)?;
            let visible = match phase {
                0 => selector["text"] == "Укажите аудиторию",
                1 => selector["text"] == "Видео не для детей",
                2 => selector["text"] == "Это видео отмечено как не предназначенное для детей"
                    || selector["description"] == "Назад",
                3 => selector["id"] == "upload_bottom_button",
                _ => unreachable!(),
            };
            if action == "exists" {
                return Ok(if visible { "yes" } else { "no" }.into());
            }
            assert!(visible && phase < 3, "unexpected click: {data}");
            assert_eq!(action, "click");
            phase += 1;
            Ok("OK".into())
        }).unwrap();
        assert_eq!(phase, 3);
        assert_eq!(result, (1, true));
    }

    #[test]
    fn recovery_retries_a_navigation_step_before_side_effects() {
        let recipe: Scenario = serde_json::from_str(
            r#"{"name":"Тест","steps":[{"op":"wait_for","selector":{"package":"io.phonehub.usb","text":"Готово"},"timeout_ms":100}]}"#,
        )
        .unwrap();
        let recovered = std::cell::Cell::new(false);
        let attempts = std::cell::Cell::new(0);
        let result = recipe
            .run_with_recovery(
                "",
                None,
                true,
                || false,
                |_, _, _| {},
                |cmd| {
                    if cmd == "tree" {
                        return Ok("[]".into());
                    }
                    assert!(cmd.starts_with("exists "));
                    Ok(if recovered.get() { "yes".into() } else { "no".into() })
                },
                |_| Ok(()),
                &mut |failure: &Failure<'_>| {
                    attempts.set(attempts.get() + 1);
                    let goal = failure.goal.expect("цель шага");
                    assert_eq!(goal.package, "io.phonehub.usb");
                    assert_eq!(goal.selectors.len(), 1);
                    assert!(failure.blocked.is_empty());
                    assert_eq!(failure.step, 1);
                    assert_eq!(failure.operation, "wait_for");
                    recovered.set(true);
                    Ok(Recovery::Escaped)
                },
                &mut |_: &Failure<'_>| {},
                &mut |_: &Scenario| panic!("без исправления ревизия не сохраняется"),
            )
            .unwrap();
        assert_eq!(attempts.get(), 1);
        assert_eq!(result, (1, false));
    }

#[test]
    fn recovery_is_attempted_after_the_media_is_handed_off() {
        let recipe: Scenario = serde_json::from_str(
            r#"{"name":"Тест","steps":[{"op":"text","value":"описание"},{"op":"wait_for","selector":{"package":"io.phonehub.usb","text":"Готово"},"timeout_ms":100}]}"#,
        )
        .unwrap();
        let attempts = std::cell::Cell::new(0);
        let evidence = std::cell::Cell::new(0);
        let modes = std::cell::RefCell::new(Vec::new());
        let error = recipe
            .run_with_recovery(
                "",
                None,
                true,
                || false,
                |_, _, _| {},
                |cmd| {
                    if cmd.starts_with("exists ") {
                        return Ok("no".into());
                    }
                    Ok("OK".into())
                },
                |_| Ok(()),
                &mut |failure: &Failure<'_>| {
                    attempts.set(attempts.get() + 1);
                    modes.borrow_mut().push(failure.mode);
                    Ok(Recovery::Escaped)
                },
                &mut |_: &Failure<'_>| {
                    evidence.set(evidence.get() + 1);
                },
                &mut |_: &Scenario| panic!("после побочного эффекта ревизия не сохраняется"),
            )
            .unwrap_err()
            .to_string();
        assert_eq!(attempts.get(), RECOVERY_ROUNDS);
        assert_eq!(evidence.get(), 1);
        assert!(modes
            .borrow()
            .iter()
            .all(|mode| *mode == crate::escape::Mode::Clear));
        assert!(error.contains("Шаг 2"));
    }

    #[test]
    fn recovery_runs_several_rounds_on_one_step() {
        let recipe: Scenario = serde_json::from_str(
            r#"{"name":"Тест","steps":[{"op":"wait_for","selector":{"package":"io.phonehub.usb","text":"Готово"},"timeout_ms":100}]}"#,
        )
        .unwrap();
        let recoveries = std::cell::Cell::new(0);
        let result = recipe
            .run_with_recovery(
                "",
                None,
                true,
                || false,
                |_, _, _| {},
                |cmd| {
                    if cmd == "tree" {
                        return Ok("[]".into());
                    }
                    assert!(cmd.starts_with("exists "));
                    Ok(if recoveries.get() >= 2 { "yes" } else { "no" }.into())
                },
                |_| Ok(()),
                &mut |_: &Failure<'_>| {
                    recoveries.set(recoveries.get() + 1);
                    Ok(Recovery::Escaped)
                },
                &mut |_: &Failure<'_>| {},
                &mut |_: &Scenario| panic!("ревизия не сохраняется"),
            )
            .unwrap();
        assert_eq!(recoveries.get(), 2);
        assert_eq!(result, (1, false));
    }

    #[test]
    fn the_final_button_is_never_repeated_or_recovered() {
        let recipe: Scenario = serde_json::from_str(
            r#"{"name":"Тест","steps":[{"op":"publish","target":{"package":"io.phonehub.usb","text":"Submit"},"confirmation":{"package":"io.phonehub.usb","text":"Confirmed"},"timeout_ms":100}]}"#,
        )
        .unwrap();
        let clicks = std::cell::Cell::new(0);
        let error = recipe
            .run_with_recovery(
                "",
                None,
                true,
                || false,
                |_, _, _| {},
                |cmd| {
                    if cmd.starts_with("click ") {
                        clicks.set(clicks.get() + 1);
                        return Ok("OK".into());
                    }
                    Ok(if cmd.contains("Submit") { "yes" } else { "no" }.into())
                },
                |_| Ok(()),
                &mut |_: &Failure<'_>| panic!("после нажатия финальной кнопки обхода нет"),
                &mut |_: &Failure<'_>| panic!("после нажатия финальной кнопки улики не нужны"),
                &mut |_: &Scenario| panic!("ревизия не сохраняется"),
            )
            .unwrap_err()
            .to_string();
        assert_eq!(clicks.get(), 1);
        assert!(error.contains("не подтверждён"));
    }

    #[test]
    fn dry_run_recovers_before_the_publish_button() {
        let recipe: Scenario = serde_json::from_str(
            r#"{"name":"Тест","steps":[{"op":"publish","target":{"package":"io.phonehub.usb","text":"Submit"},"confirmation":{"package":"io.phonehub.usb","text":"Confirmed"},"timeout_ms":100}]}"#,
        )
        .unwrap();
        let recovered = std::cell::Cell::new(false);
        let attempts = std::cell::Cell::new(0);
        let result = recipe
            .run_with_recovery(
                "",
                None,
                false,
                || false,
                |_, _, _| {},
                |cmd| {
                    if cmd == "tree" {
                        return Ok("[]".into());
                    }
                    assert!(cmd.starts_with("exists "), "пробный прогон не нажимает");
                    Ok(if recovered.get() { "yes" } else { "no" }.into())
                },
                |_| Ok(()),
                &mut |failure: &Failure<'_>| {
                    attempts.set(attempts.get() + 1);
                    assert_eq!(failure.mode, crate::escape::Mode::Clear);
                    assert_eq!(failure.blocked.len(), 2);
                    recovered.set(true);
                    Ok(Recovery::Escaped)
                },
                &mut |_: &Failure<'_>| {},
                &mut |_: &Scenario| panic!("ревизия не сохраняется"),
            )
            .unwrap();
        assert_eq!(attempts.get(), 1);
        assert_eq!(result, (0, true));
    }

    #[test]
    fn failed_recovery_keeps_the_original_error() {
        let recipe: Scenario = serde_json::from_str(
            r#"{"name":"Тест","steps":[{"op":"wait_for","selector":{"package":"io.phonehub.usb","text":"Готово"},"timeout_ms":100}]}"#,
        )
        .unwrap();
        let evidence = std::cell::Cell::new(0);
        let error = recipe
            .run_with_recovery(
                "",
                None,
                true,
                || false,
                |_, _, _| {},
                |cmd| {
                    if cmd == "tree" {
                        return Ok("[]".into());
                    }
                    assert!(cmd.starts_with("exists "));
                    Ok("no".into())
                },
                |_| Ok(()),
                &mut |_: &Failure<'_>| Ok(Recovery::Unrecovered),
                &mut |_: &Failure<'_>| {
                    evidence.set(evidence.get() + 1);
                },
                &mut |_: &Scenario| panic!("ревизия не сохраняется"),
            )
            .unwrap_err()
            .to_string();
        assert_eq!(evidence.get(), 1, "улики сбоя сохраняются и без исправления");
        assert!(error.contains("Элемент не найден"));
    }

    #[test]
    fn recovery_receives_blocked_publication_targets() {
        let recipe: Scenario = serde_json::from_str(
            r#"{"name":"Тест","steps":[{"op":"wait_for","selector":{"package":"io.phonehub.usb","text":"Редактор"},"timeout_ms":100},{"op":"publish","target":{"package":"io.phonehub.usb","text":"Post"},"confirmation":{"package":"io.phonehub.usb","text":"Done"},"timeout_ms":100}]}"#,
        )
        .unwrap();
        assert_eq!(recipe.blocked_targets().len(), 2);
        let guards = std::cell::RefCell::new(Vec::new());
        let _ = recipe.run_with_recovery(
            "",
            None,
            true,
            || false,
            |_, _, _| {},
            |cmd| Ok(if cmd.starts_with("exists ") { "no".into() } else { "OK".into() }),
            |_| Ok(()),
            &mut |failure: &Failure<'_>| {
                guards.replace(failure.blocked.to_vec());
                Ok(Recovery::Unrecovered)
            },
            &mut |_: &Failure<'_>| {},
            &mut |_: &Scenario| panic!("ревизия не сохраняется"),
        );
        assert_eq!(guards.borrow().len(), 2);
    }

    #[test]
    fn dry_run_stops_at_publication_without_click() {
        let recipe:Scenario=serde_json::from_str(r#"{"name":"Тест","steps":[{"op":"publish","target":{"package":"io.phonehub.usb","text":"Post"},"confirmation":{"package":"io.phonehub.usb","text":"Done"},"timeout_ms":100}]}"#).unwrap();
        let result = recipe
            .run_mode(
                "",
                None,
                false,
                || false,
                |_, _, _| {},
                |cmd| {
                    assert!(cmd.starts_with("exists "));
                    Ok("yes".into())
                },
            )
            .unwrap();
        assert_eq!(result, (0, true));
    }

    #[test]
    fn publish_requires_confirmation_and_never_repeats_click() {
        let recipe:Scenario=serde_json::from_str(r#"{"name":"Локальный тест","steps":[{"op":"publish","target":{"package":"io.phonehub.usb","text":"Submit"},"confirmation":{"package":"io.phonehub.usb","text":"Confirmed"},"timeout_ms":100}]}"#).unwrap();
        let mut clicks = 0;
        let result = recipe.run(
            "",
            None,
            || false,
            |_, _, _| {},
            |cmd| {
                if cmd.starts_with("click ") {
                    clicks += 1;
                    return Ok("OK".into());
                }
                Ok(if cmd.contains("Submit") { "yes" } else { "no" }.into())
            },
        );
        assert_eq!(clicks, 1);
        assert!(result.unwrap_err().to_string().contains("не подтверждён"));
    }

    #[test]
    fn embedded_scenarios_are_valid() {
        for (key, _, _) in PRESETS {
            let scenario = load_ref(key).unwrap();
            assert_eq!(scenario.needs_file(), *key != "@selftest");
        }
    }

    #[test]
    fn selector_and_caption_keep_unicode() {
        let recipe:Scenario=serde_json::from_str(r#"{"name":"Тест","steps":[{"op":"wait_for","selector":{"package":"io.phonehub.usb","text":"Готово"}},{"op":"caption"},{"op":"home"}]}"#).unwrap();
        let mut commands = Vec::new();
        recipe
            .run(
                "Привет\nмир",
                None,
                || false,
                |_, _, _| {},
                |cmd| {
                    commands.push(cmd.to_owned());
                    Ok(if cmd.starts_with("exists") {
                        "yes"
                    } else {
                        "OK"
                    }
                    .into())
                },
            )
            .unwrap();
        assert!(commands[0].contains("Готово"));
        assert_eq!(commands[1], "text Привет\nмир");
        assert_eq!(commands[2], "home");
    }
    #[test]
    fn abort_stops_subsequent_actions() {
        let recipe = Scenario {
            name: "Test".into(),
            steps: vec![Step::Home, Step::Back],
        };
        let result = recipe.run(
            "",
            None,
            || false,
            |_, _, _| {},
            |cmd| {
                assert_eq!(cmd, "home");
                Err("USB lost".into())
            },
        );
        assert!(result.unwrap_err().to_string().contains("Шаг 1"));
    }
    #[test]
    fn missing_file_prevents_all_steps() {
        let recipe = Scenario {
            name: "Test".into(),
            steps: vec![Step::Home, Step::Share { package: None }],
        };
        assert!(recipe
            .run(
                "",
                None,
                || false,
                |_, _, _| {},
                |_| panic!("must not send")
            )
            .is_err());
    }

    #[test]
    fn step_operations_are_named_for_evidence() {
        assert_eq!(step_operation(&Step::WaitFor {
            selector: Selector {
                package: "p".into(),
                id: None,
                text: Some("a".into()),
                contains: None,
                description: None,
                description_contains: None,
                class_contains: None,
                clickable: None,
            },
            timeout_ms: 8_000,
        }), "wait_for");
        assert_eq!(step_operation(&Step::Publish {
            target: Selector {
                package: "p".into(),
                id: None,
                text: Some("a".into()),
                contains: None,
                description: None,
                description_contains: None,
                class_contains: None,
                clickable: None,
            },
            confirmation: Selector {
                package: "p".into(),
                id: None,
                text: Some("b".into()),
                contains: None,
                description: None,
                description_contains: None,
                class_contains: None,
                clickable: None,
            },
            timeout_ms: 8_000,
        }), "publish");
        assert_eq!(step_operation(&Step::Home), "home");
        assert_eq!(step_operation(&Step::Lock), "lock");
        assert_eq!(step_operation(&Step::Back), "back");
    }

    #[test]
    fn failure_evidence_is_saved_in_a_timestamped_platform_folder() {
        let root = std::env::temp_dir().join(format!("phonehub-failures-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let folder = save_failure_at(
            &root,
            "TikTok",
            3,
            "wait_for",
            "Элемент не найден",
            "[{\"package\":\"com.zhiliaoapp.musically\"}]",
            &[1, 2, 3],
        )
        .unwrap();
        let name = folder.file_name().unwrap().to_string_lossy().to_string();
        assert!(name.starts_with("TikTok-"), "{name}");
        assert!(name.len() > "TikTok-".len());
        assert_eq!(
            std::fs::read_to_string(folder.join("tree.json")).unwrap(),
            "[{\"package\":\"com.zhiliaoapp.musically\"}]"
        );
        assert_eq!(std::fs::read(folder.join("shot.jpg")).unwrap(), vec![1, 2, 3]);
        let info: serde_json::Value =
            serde_json::from_slice(&std::fs::read(folder.join("step.json")).unwrap()).unwrap();
        assert_eq!(info["step"], 3);
        assert_eq!(info["operation"], "wait_for");
        assert_eq!(info["error"], "Элемент не найден");
        assert_eq!(info["platform"], "TikTok");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn repaired_route_runs_from_the_failed_step_and_commits_a_revision() {
        let recipe: Scenario = serde_json::from_str(
            r#"{"name":"Тест","steps":[{"op":"click","selector":{"package":"io.phonehub.usb","text":"Шаг 1"}},{"op":"wait_for","selector":{"package":"io.phonehub.usb","text":"Старый"},"timeout_ms":100}]}"#,
        )
        .unwrap();
        let fixed: Scenario = serde_json::from_str(
            r#"{"name":"Тест","steps":[{"op":"click","selector":{"package":"io.phonehub.usb","text":"Шаг 1"}},{"op":"wait_for","selector":{"package":"io.phonehub.usb","text":"Новый"},"timeout_ms":100}]}"#,
        )
        .unwrap();
        let clicks = std::cell::Cell::new(0);
        let evidence = std::cell::Cell::new(0);
        let committed = std::cell::RefCell::new(Vec::new());
        let result = recipe
            .run_with_recovery(
                "",
                None,
                true,
                || false,
                |_, _, _| {},
                |cmd| {
                    if cmd == "tree" {
                        return Ok("[]".into());
                    }
                    if cmd.starts_with("click ") {
                        clicks.set(clicks.get() + 1);
                        return Ok("OK".into());
                    }
                    assert!(cmd.starts_with("exists "));
                    Ok(if cmd.contains("Новый") {
                        "yes".into()
                    } else {
                        "no".into()
                    })
                },
                |_| Ok(()),
                &mut |failure: &Failure<'_>| {
                    assert_eq!(failure.step, 2);
                    assert_eq!(failure.operation, "wait_for");
                    assert!(failure.error.contains("Элемент не найден"));
                    Ok(Recovery::Repaired(fixed.clone()))
                },
                &mut |failure: &Failure<'_>| {
                    assert_eq!(failure.step, 2);
                    evidence.set(evidence.get() + 1);
                },
                &mut |route: &Scenario| {
                    committed.borrow_mut().push(route.clone());
                    Ok("route-test-revision.json".to_owned())
                },
            )
            .unwrap();
        assert_eq!(result, (2, false));
        assert_eq!(clicks.get(), 1, "шаг 1 не повторяется");
        assert_eq!(evidence.get(), 1);
        assert_eq!(committed.borrow().len(), 1);
        assert!(matches!(
            &committed.borrow()[0].steps[1],
            Step::WaitFor { selector, .. } if selector.text.as_deref() == Some("Новый")
        ));
    }

    #[test]
    fn failed_repair_trial_keeps_the_original_error_and_route() {
        let recipe: Scenario = serde_json::from_str(
            r#"{"name":"Тест","steps":[{"op":"wait_for","selector":{"package":"io.phonehub.usb","text":"Старый"},"timeout_ms":100}]}"#,
        )
        .unwrap();
        let fixed: Scenario = serde_json::from_str(
            r#"{"name":"Тест","steps":[{"op":"wait_for","selector":{"package":"io.phonehub.usb","text":"Новый"},"timeout_ms":100}]}"#,
        )
        .unwrap();
        let commits = std::cell::Cell::new(0);
        let error = recipe
            .run_with_recovery(
                "",
                None,
                true,
                || false,
                |_, _, _| {},
                |cmd| {
                    if cmd == "tree" {
                        return Ok("[]".into());
                    }
                    assert!(cmd.starts_with("exists "));
                    Ok("no".into())
                },
                |_| Ok(()),
                &mut |_: &Failure<'_>| Ok(Recovery::Repaired(fixed.clone())),
                &mut |_: &Failure<'_>| {},
                &mut |_: &Scenario| {
                    commits.set(commits.get() + 1);
                    Ok("route-test-revision.json".to_owned())
                },
            )
            .unwrap_err()
            .to_string();
        assert!(error.contains("Шаг 1"));
        assert!(error.contains("Элемент не найден"));
        assert_eq!(commits.get(), 0, "при неудаче маршрут не сохраняется");
    }

    #[test]
    fn repair_that_does_not_reach_the_next_step_is_not_committed() {
        let recipe: Scenario = serde_json::from_str(
            r#"{"name":"Тест","steps":[{"op":"click","selector":{"package":"io.phonehub.usb","text":"Шаг 1"}},{"op":"wait_for","selector":{"package":"io.phonehub.usb","text":"Старый"},"timeout_ms":100},{"op":"fill_field","selectors":[{"package":"io.phonehub.usb","id":"title"}],"field":"title","timeout_ms":100}]}"#,
        )
        .unwrap();
        let fixed: Scenario = serde_json::from_str(
            r#"{"name":"Тест","steps":[{"op":"click","selector":{"package":"io.phonehub.usb","text":"Шаг 1"}},{"op":"click","selector":{"package":"io.phonehub.usb","text":"Новый"}},{"op":"fill_field","selectors":[{"package":"io.phonehub.usb","id":"title"}],"field":"title","timeout_ms":100}]}"#,
        )
        .unwrap();
        let commits = std::cell::Cell::new(0);
        let error = recipe
            .run_with_recovery(
                "",
                None,
                true,
                || false,
                |_, _, _| {},
                |cmd| {
                    if cmd == "tree" {
                        return Ok("[]".into());
                    }
                    if cmd.starts_with("click ") {
                        return Ok("OK".into());
                    }
                    assert!(cmd.starts_with("exists "));
                    Ok("no".into())
                },
                |_| Ok(()),
                &mut |_: &Failure<'_>| Ok(Recovery::Repaired(fixed.clone())),
                &mut |_: &Failure<'_>| {},
                &mut |_: &Scenario| {
                    commits.set(commits.get() + 1);
                    Ok("route-test-revision.json".to_owned())
                },
            )
            .unwrap_err()
            .to_string();
        assert!(error.contains("Шаг 2"));
        assert_eq!(commits.get(), 0, "маршрут, не ведущий к следующему шагу, не сохраняется");
    }

    #[test]
    fn repaired_route_does_not_send_the_video_before_saving_the_revision() {
        let recipe: Scenario = serde_json::from_value(serde_json::json!({"name":"Тест","steps":[
            {"op":"wait_for","selector":{"package":"io.phonehub.usb","text":"Старый"},"timeout_ms":100},
            {"op":"share","package":"io.phonehub.usb"}
        ]})).unwrap();
        let mut fixed = recipe.clone();
        fixed.steps[0] = serde_json::from_value(serde_json::json!({
            "op":"wait_for","selector":{"package":"io.phonehub.usb","text":"Новый"},"timeout_ms":100
        })).unwrap();
        for can_save in [true, false] {
            let events = std::cell::RefCell::new(Vec::new());
            let outcome = recipe.run_with_recovery(
                "",
                Some("test.mp4"),
                true,
                || false,
                |_, _, _| {},
                |cmd| {
                    if cmd == "tree" {
                        return Ok("[]".into());
                    }
                    if cmd.starts_with("exists ") {
                        return Ok(if cmd.contains("Новый") { "yes" } else { "no" }.into());
                    }
                    assert!(cmd.starts_with("share_to "), "{cmd}");
                    events.borrow_mut().push("передача");
                    Ok("OK".into())
                },
                |_| Ok(()),
                &mut |_| Ok(Recovery::Repaired(fixed.clone())),
                &mut |_| {},
                &mut |_| {
                    events.borrow_mut().push("ревизия");
                    if can_save { Ok("test.json".into()) } else { Err("Диск недоступен".into()) }
                },
            );
            if can_save {
                assert_eq!(outcome.unwrap(), (2, false));
                assert_eq!(*events.borrow(), vec!["ревизия", "передача"]);
            } else {
                assert!(outcome.unwrap_err().to_string().contains("ревизия маршрута не сохранена"));
                assert_eq!(*events.borrow(), vec!["ревизия"]);
            }
        }
    }

    #[test]
    fn loading_screen_extends_the_wait_instead_of_failing_the_step() {
        let recipe: Scenario = serde_json::from_str(
            r#"{"name":"Тест","steps":[{"op":"wait_for","selector":{"package":"io.phonehub.usb","text":"Готово"},"timeout_ms":100}]}"#,
        )
        .unwrap();
        let probes = std::cell::Cell::new(0);
        let result = recipe
            .run_with_recovery(
                "",
                None,
                true,
                || false,
                |_, _, _| {},
                |cmd| {
                    if cmd == "tree" {
                        probes.set(probes.get() + 1);
                        return Ok(serde_json::json!([{
                            "package": "com.google.android.youtube",
                            "id": "id/load_progress",
                            "clickable": false
                        }])
                        .to_string());
                    }
                    assert!(cmd.starts_with("exists "));
                    Ok(if probes.get() > 0 { "yes".into() } else { "no".into() })
                },
                |_| Ok(()),
                &mut |_: &Failure<'_>| panic!("загрузка не должна запускать обход"),
                &mut |_: &Failure<'_>| {},
                &mut |_: &Scenario| panic!("ревизия не сохраняется"),
            )
            .unwrap();
        assert_eq!(probes.get(), 1);
        assert_eq!(result, (1, false));
    }

    #[test]
    fn a_refused_click_waits_until_the_button_becomes_clickable() {
        let recipe: Scenario = serde_json::from_str(
            r#"{"name":"Тест","steps":[{"op":"find_any","selectors":[{"package":"io.phonehub.usb","text":"Далее"}],"action":"click","timeout_ms":2000}]}"#,
        )
        .unwrap();
        let attempts = std::cell::Cell::new(0);
        recipe
            .run_mode(
                "",
                None,
                false,
                || false,
                |_, _, _| {},
                |cmd| {
                    if cmd.starts_with("click ") {
                        attempts.set(attempts.get() + 1);
                        if attempts.get() < 3 {
                            return Err(
                                "java.lang.IllegalStateException: Элемент нельзя нажать".into(),
                            );
                        }
                        return Ok("OK".into());
                    }
                    Ok(if cmd.starts_with("exists ") { "yes".into() } else { "[]".into() })
                },
            )
            .unwrap();
        assert_eq!(attempts.get(), 3);
    }

    #[test]
    fn a_permanently_unclickable_element_fails_the_step() {
        let recipe: Scenario = serde_json::from_str(
            r#"{"name":"Тест","steps":[{"op":"find_any","selectors":[{"package":"io.phonehub.usb","text":"Далее"}],"action":"click","timeout_ms":100}]}"#,
        )
        .unwrap();
        let error = recipe
            .run_mode(
                "",
                None,
                false,
                || false,
                |_, _, _| {},
                |cmd| {
                    if cmd.starts_with("click ") {
                        return Err("Элемент нельзя нажать".into());
                    }
                    if cmd.starts_with("tap_node ") {
                        return Err("Unknown command".into());
                    }
                    Ok(if cmd.starts_with("exists ") { "yes".into() } else { "[]".into() })
                },
            )
            .unwrap_err()
            .to_string();
        assert!(error.contains("нельзя нажать"), "{error}");
    }

    #[test]
    fn an_unclickable_button_is_tapped_by_coordinates_after_the_wait() {
        let recipe: Scenario = serde_json::from_str(
            r#"{"name":"Тест","steps":[{"op":"find_any","selectors":[{"package":"io.phonehub.usb","text":"Далее"}],"action":"click","timeout_ms":300}]}"#,
        )
        .unwrap();
        let taps = std::cell::Cell::new(0);
        recipe
            .run_mode(
                "",
                None,
                false,
                || false,
                |_, _, _| {},
                |cmd| {
                    if cmd.starts_with("click ") {
                        return Err("Элемент нельзя нажать".into());
                    }
                    if cmd.starts_with("tap_node ") {
                        taps.set(taps.get() + 1);
                        return Ok("OK".into());
                    }
                    Ok(if cmd.starts_with("exists ") { "yes".into() } else { "[]".into() })
                },
            )
            .unwrap();
        assert_eq!(taps.get(), 1);
    }

    #[test]
    fn editor_advance_tries_another_matching_button_when_the_first_has_no_effect() {
        let recipe: Scenario = serde_json::from_str(
            r#"{"name":"Тест","steps":[{"op":"advance_editor","ready":[{"package":"io.phonehub.usb","id":"caption_edit"}],"next":[{"package":"io.phonehub.usb","id":"ojk"},{"package":"io.phonehub.usb","text":"Далее"}],"timeout_ms":1000,"max_steps":3}]}"#,
        )
        .unwrap();
        let editor = serde_json::json!([
            {"package":"io.phonehub.usb","id":"io.phonehub.usb:id/ojk","text":"Далее","clickable":true},
            {"package":"io.phonehub.usb","id":"io.phonehub.usb:id/jkd","text":"Далее","clickable":true}
        ]);
        let description = serde_json::json!([
            {"package":"io.phonehub.usb","id":"io.phonehub.usb:id/caption_edit","text":"Описание"}
        ]);
        let clicks = std::cell::RefCell::new(Vec::<String>::new());
        let screen = |clicks: &std::cell::RefCell<Vec<String>>| {
            if clicks.borrow().len() >= 2 {
                description.clone()
            } else {
                editor.clone()
            }
        };
        recipe
            .run_mode(
                "",
                None,
                false,
                || false,
                |_, _, _| {},
                |cmd| {
                    if let Some(payload) = cmd.strip_prefix("click ") {
                        let selector: serde_json::Value = serde_json::from_str(payload)?;
                        clicks
                            .borrow_mut()
                            .push(selector["id"].as_str().unwrap_or_default().to_owned());
                        return Ok("OK".into());
                    }
                    if cmd == "tree" {
                        return Ok(screen(&clicks).to_string());
                    }
                    if let Some(payload) = cmd.strip_prefix("exists ") {
                        let selector: serde_json::Value = serde_json::from_str(payload)?;
                        let nodes = screen(&clicks);
                        let hit = nodes.as_array().is_some_and(|nodes| {
                            nodes.iter().any(|node| {
                                selector["id"].as_str().is_none_or(|id| {
                                    let node_id = node["id"].as_str().unwrap_or_default();
                                    node_id == id || node_id.rsplit('/').next() == Some(id)
                                }) && selector["text"]
                                    .as_str()
                                    .is_none_or(|text| node["text"].as_str() == Some(text))
                                    && selector["contains"].as_str().is_none_or(|part| {
                                        node["text"].as_str().unwrap_or_default().contains(part)
                                    })
                                    && selector["clickable"]
                                        .as_bool()
                                        .is_none_or(|want| node["clickable"].as_bool() == Some(want))
                            })
                        });
                        return Ok(if hit { "yes".into() } else { "no".into() });
                    }
                    Ok("[]".into())
                },
            )
            .unwrap();
        assert_eq!(
            *clicks.borrow(),
            ["io.phonehub.usb:id/ojk", "io.phonehub.usb:id/jkd"]
        );
    }

    #[test]
    fn editor_advance_skips_a_button_the_agent_refuses() {
        let recipe: Scenario = serde_json::from_str(
            r#"{"name":"Тест","steps":[{"op":"advance_editor","ready":[{"package":"io.phonehub.usb","id":"caption_edit"}],"next":[{"package":"io.phonehub.usb","id":"ojk"},{"package":"io.phonehub.usb","text":"Далее"}],"timeout_ms":1000,"max_steps":3}]}"#,
        )
        .unwrap();
        let editor = serde_json::json!([
            {"package":"io.phonehub.usb","id":"io.phonehub.usb:id/ojk","text":"Далее","clickable":true},
            {"package":"io.phonehub.usb","id":"io.phonehub.usb:id/jkd","text":"Далее","clickable":true}
        ]);
        let description = serde_json::json!([
            {"package":"io.phonehub.usb","id":"io.phonehub.usb:id/caption_edit","text":"Описание"}
        ]);
        let clicks = std::cell::RefCell::new(Vec::<String>::new());
        recipe
            .run_mode(
                "",
                None,
                false,
                || false,
                |_, _, _| {},
                |cmd| {
                    let nodes = if clicks.borrow().is_empty() {
                        &editor
                    } else {
                        &description
                    };
                    if let Some(payload) = cmd.strip_prefix("click ") {
                        let selector: serde_json::Value = serde_json::from_str(payload)?;
                        let id = selector["id"].as_str().unwrap_or_default().to_owned();
                        if id.ends_with("/ojk") {
                            return Err(
                                "java.lang.IllegalStateException: Элемент нельзя нажать".into(),
                            );
                        }
                        clicks.borrow_mut().push(id);
                        return Ok("OK".into());
                    }
                    if cmd == "tree" {
                        return Ok(nodes.to_string());
                    }
                    if let Some(payload) = cmd.strip_prefix("exists ") {
                        let selector: serde_json::Value = serde_json::from_str(payload)?;
                        let hit = nodes.as_array().is_some_and(|nodes| {
                            nodes.iter().any(|node| {
                                selector["id"].as_str().is_none_or(|id| {
                                    let node_id = node["id"].as_str().unwrap_or_default();
                                    node_id == id || node_id.rsplit('/').next() == Some(id)
                                }) && selector["text"]
                                    .as_str()
                                    .is_none_or(|text| node["text"].as_str() == Some(text))
                                    && selector["clickable"]
                                        .as_bool()
                                        .is_none_or(|want| node["clickable"].as_bool() == Some(want))
                            })
                        });
                        return Ok(if hit { "yes".into() } else { "no".into() });
                    }
                    Ok("[]".into())
                },
            )
            .unwrap();
        assert_eq!(*clicks.borrow(), ["io.phonehub.usb:id/jkd"]);
    }

    #[test]
    fn editor_advance_waits_for_a_slow_transition_instead_of_trying_another_button() {
        let recipe: Scenario = serde_json::from_str(
            r#"{"name":"Тест","steps":[{"op":"advance_editor","ready":[{"package":"io.phonehub.usb","id":"caption_edit"}],"next":[{"package":"io.phonehub.usb","text":"Далее"}],"timeout_ms":1000,"max_steps":3}]}"#,
        )
        .unwrap();
        let editor = serde_json::json!([
            {"package":"io.phonehub.usb","id":"io.phonehub.usb:id/jkd","text":"Далее","clickable":true}
        ]);
        let description = serde_json::json!([
            {"package":"io.phonehub.usb","id":"io.phonehub.usb:id/caption_edit","text":"Описание"}
        ]);
        let clicked_at = std::cell::Cell::new(None::<std::time::Instant>);
        let clicks = std::cell::Cell::new(0usize);
        recipe
            .run_mode(
                "",
                None,
                false,
                || false,
                |_, _, _| {},
                |cmd| {
                    if cmd.starts_with("click ") {
                        clicks.set(clicks.get() + 1);
                        clicked_at.set(Some(std::time::Instant::now()));
                        return Ok("OK".into());
                    }
                    // Экран меняется только через 1,2 с после нажатия.
                    let moved = clicked_at
                        .get()
                        .is_some_and(|at| at.elapsed() >= std::time::Duration::from_millis(1200));
                    let nodes = if moved { &description } else { &editor };
                    if cmd == "tree" {
                        return Ok(nodes.to_string());
                    }
                    if let Some(payload) = cmd.strip_prefix("exists ") {
                        let selector: serde_json::Value = serde_json::from_str(payload)?;
                        let hit = nodes.as_array().is_some_and(|nodes| {
                            nodes.iter().any(|node| {
                                selector["id"].as_str().is_none_or(|id| {
                                    let node_id = node["id"].as_str().unwrap_or_default();
                                    node_id == id || node_id.rsplit('/').next() == Some(id)
                                }) && selector["text"]
                                    .as_str()
                                    .is_none_or(|text| node["text"].as_str() == Some(text))
                            })
                        });
                        return Ok(if hit { "yes".into() } else { "no".into() });
                    }
                    Ok("[]".into())
                },
            )
            .unwrap();
        assert_eq!(clicks.get(), 1);
    }

    #[test]
    fn editor_advance_accepts_the_only_input_field_when_the_route_label_is_outdated() {
        let recipe: Scenario = serde_json::from_str(
            r#"{"name":"Тест","steps":[{"op":"advance_editor","ready":[{"package":"io.phonehub.usb","id":"caption_edit"}],"next":[{"package":"io.phonehub.usb","text":"Далее"}],"timeout_ms":500,"max_steps":3}]}"#,
        )
        .unwrap();
        let editor = serde_json::json!([
            {"package":"io.phonehub.usb","id":"io.phonehub.usb:id/jkd","text":"Далее","clickable":true}
        ]);
        let description = serde_json::json!([
            {"package":"io.phonehub.usb","id":"io.phonehub.usb:id/dzp","text":"Добавьте описание...","clickable":true,"editable":true},
            {"package":"io.phonehub.usb","id":"io.phonehub.usb:id/lj5","description":"Опубликовать","clickable":true}
        ]);
        let clicks = std::cell::Cell::new(0);
        recipe
            .run_mode(
                "",
                None,
                false,
                || false,
                |_, _, _| {},
                |cmd| {
                    if cmd.starts_with("click ") {
                        clicks.set(clicks.get() + 1);
                        return Ok("OK".into());
                    }
                    let nodes = if clicks.get() == 0 { &editor } else { &description };
                    if cmd == "tree" {
                        return Ok(nodes.to_string());
                    }
                    if let Some(payload) = cmd.strip_prefix("exists ") {
                        let selector: serde_json::Value = serde_json::from_str(payload)?;
                        let hit = nodes.as_array().is_some_and(|nodes| {
                            nodes.iter().any(|node| {
                                selector["id"].as_str().is_none_or(|id| {
                                    let node_id = node["id"].as_str().unwrap_or_default();
                                    node_id == id || node_id.rsplit('/').next() == Some(id)
                                }) && selector["text"]
                                    .as_str()
                                    .is_none_or(|text| node["text"].as_str() == Some(text))
                                    && selector["clickable"]
                                        .as_bool()
                                        .is_none_or(|want| node["clickable"].as_bool() == Some(want))
                            })
                        });
                        return Ok(if hit { "yes".into() } else { "no".into() });
                    }
                    Ok("[]".into())
                },
            )
            .unwrap();
        assert_eq!(clicks.get(), 1);
    }

    #[test]
    fn editor_advance_fails_when_two_input_fields_appear_without_the_route_label() {
        let recipe: Scenario = serde_json::from_str(
            r#"{"name":"Тест","steps":[{"op":"advance_editor","ready":[{"package":"io.phonehub.usb","id":"caption_edit"}],"next":[{"package":"io.phonehub.usb","text":"Далее"}],"timeout_ms":300,"max_steps":3}]}"#,
        )
        .unwrap();
        let description = serde_json::json!([
            {"package":"io.phonehub.usb","id":"io.phonehub.usb:id/dzp","text":"Добавьте описание...","editable":true},
            {"package":"io.phonehub.usb","id":"io.phonehub.usb:id/title","text":"Название","editable":true}
        ]);
        let error = recipe
            .run_mode(
                "",
                None,
                false,
                || false,
                |_, _, _| {},
                |cmd| {
                    if cmd == "tree" {
                        return Ok(description.to_string());
                    }
                    Ok(if cmd.starts_with("exists ") { "no".into() } else { "[]".into() })
                },
            )
            .unwrap_err()
            .to_string();
        assert!(error.contains("не найдены"), "{error}");
    }

    #[test]
    fn fill_field_uses_the_only_input_field_when_the_route_label_is_outdated() {
        let recipe: Scenario = serde_json::from_str(
            r#"{"name":"Тест","steps":[{"op":"fill_field","selectors":[{"package":"io.phonehub.usb","id":"caption_edit"}],"field":"caption","timeout_ms":300}]}"#,
        )
        .unwrap();
        let description = serde_json::json!([
            {"package":"io.phonehub.usb","id":"io.phonehub.usb:id/dzp","text":"Добавьте описание...","clickable":true,"editable":true},
            {"package":"io.phonehub.usb","id":"io.phonehub.usb:id/lj5","description":"Опубликовать","clickable":true}
        ]);
        let filled = std::cell::RefCell::new(String::new());
        recipe
            .run_mode(
                "Подпись",
                None,
                false,
                || false,
                |_, _, _| {},
                |cmd| {
                    if let Some(payload) = cmd.strip_prefix("fill_field ") {
                        *filled.borrow_mut() = payload.to_owned();
                        return Ok("OK".into());
                    }
                    if cmd == "tree" {
                        return Ok(description.to_string());
                    }
                    Ok(if cmd.starts_with("exists ") { "no".into() } else { "[]".into() })
                },
            )
            .unwrap();
        let payload: serde_json::Value =
            serde_json::from_str(filled.borrow().as_str()).unwrap();
        assert_eq!(payload["value"], "Подпись");
        assert_eq!(payload["selector"]["id"], "io.phonehub.usb:id/dzp");
        assert_eq!(payload["selector"]["text"], "Добавьте описание...");
    }
}

