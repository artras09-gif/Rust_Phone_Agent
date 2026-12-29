use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{self, Read},
    time::{Duration, Instant},
};
use url::Url;

const GRAPH: &str = "https://graph.microsoft.com/";
const DEVICES: &str = "v1.0/deviceManagement/managedDevices";
const FIELDS: &str = "id,deviceName,model,operatingSystem,managedDeviceOwnerType,managementState,deviceEnrollmentType,lastSyncDateTime";
const BINDINGS_FILE: &str = "intune-bindings.json";
const INVENTORY_TIMEOUT: Duration = Duration::from_secs(120);
const MAX_RESPONSE: u64 = 2 * 1024 * 1024;

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Device {
    #[serde(deserialize_with = "null_default")]
    pub id: String,
    #[serde(deserialize_with = "null_default")]
    pub device_name: String,
    #[serde(deserialize_with = "null_default")]
    pub model: String,
    #[serde(deserialize_with = "null_default")]
    operating_system: String,
    #[serde(deserialize_with = "null_default")]
    managed_device_owner_type: String,
    #[serde(deserialize_with = "null_default")]
    management_state: String,
    #[serde(deserialize_with = "null_default")]
    device_enrollment_type: String,
    #[serde(deserialize_with = "null_default")]
    pub last_sync_date_time: String,
    #[serde(deserialize_with = "null_default")]
    pub device_action_results: Vec<ActionResult>,
}

impl Device {
    fn corporate_android(&self) -> bool {
        valid_id(&self.id)
            && self.operating_system.eq_ignore_ascii_case("Android")
            && self
                .managed_device_owner_type
                .eq_ignore_ascii_case("company")
            && self.management_state.eq_ignore_ascii_case("managed")
    }

    fn supports_reboot(&self) -> bool {
        matches!(
            self.device_enrollment_type.as_str(),
            "androidEnterpriseFullyManaged" | "androidEnterpriseDedicatedDevice"
        )
    }

    pub fn label(&self) -> String {
        let name: String = self.device_name.trim().chars().take(80).collect();
        let model: String = self.model.trim().chars().take(60).collect();
        [
            name,
            model,
            self.id
                .get(self.id.len().saturating_sub(8)..)
                .unwrap_or_default()
                .into(),
        ]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ActionResult {
    #[serde(deserialize_with = "null_default")]
    pub action_name: String,
    #[serde(deserialize_with = "null_default")]
    pub action_state: String,
    #[serde(deserialize_with = "null_default")]
    pub last_updated_date_time: String,
}

fn null_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de> + Default,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

#[derive(Deserialize)]
struct DevicePage {
    value: Vec<Device>,
    #[serde(rename = "@odata.nextLink")]
    next: Option<String>,
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(transparent)]
pub struct Bindings(pub BTreeMap<String, Binding>);

#[derive(Clone, Deserialize, Serialize)]
pub struct Binding {
    pub device: String,
    pub label: String,
    pub phone_label: String,
}

impl Bindings {
    pub fn load() -> io::Result<Self> {
        let bindings: Self = crate::prefs::read(BINDINGS_FILE)?;
        let mut ids = BTreeSet::new();
        if bindings.0.iter().any(|(phone, binding)| {
            !valid_id(phone) || !valid_id(&binding.device) || !ids.insert(&binding.device)
        }) {
            return Err(io::Error::other("Некорректные привязки Intune"));
        }
        Ok(bindings)
    }

    pub fn bind(&mut self, phone: &str, label: &str, target: &Device) -> Result<(), String> {
        if !valid_id(phone) || !target.corporate_android() {
            return Err("Для привязки нужен корпоративный Android из Intune".into());
        }
        if self
            .0
            .iter()
            .any(|(owner, binding)| owner != phone && binding.device == target.id)
        {
            return Err("Устройство Intune уже привязано к другому телефону".into());
        }
        let mut next = self.clone();
        next.0.insert(
            phone.into(),
            Binding {
                device: target.id.clone(),
                label: target.label(),
                phone_label: label.chars().take(80).collect(),
            },
        );
        self.commit(next)
    }

    pub fn unbind(&mut self, phone: &str) -> Result<(), String> {
        let mut next = self.clone();
        next.0.remove(phone);
        self.commit(next)
    }

    fn commit(&mut self, next: Self) -> Result<(), String> {
        crate::prefs::write(BINDINGS_FILE, &next).map_err(|error| error.to_string())?;
        *self = next;
        Ok(())
    }
}

fn valid_id(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(index, byte)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                byte == b'-'
            } else {
                byte.is_ascii_hexdigit()
            }
        })
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Sync,
    Reboot,
}

impl Action {
    fn endpoint(self) -> &'static str {
        match self {
            Self::Sync => "syncDevice",
            Self::Reboot => "rebootNow",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Sync => "Синхронизация",
            Self::Reboot => "Перезагрузка",
        }
    }
}

pub struct Client {
    root: Url,
    token: String,
    http: ureq::Agent,
}

impl Client {
    pub fn new(token: &str) -> Result<Self, String> {
        Self::at(Url::parse(GRAPH).expect("constant Intune API URL"), token)
    }

    fn at(root: Url, token: &str) -> Result<Self, String> {
        let token = token.trim();
        if token.is_empty()
            || token.len() > 16384
            || token.bytes().any(|byte| !(0x21..=0x7e).contains(&byte))
        {
            return Err("Введите действующий токен Microsoft Graph".into());
        }
        let tls = ureq::tls::TlsConfig::builder()
            .provider(ureq::tls::TlsProvider::NativeTls)
            .root_certs(ureq::tls::RootCerts::PlatformVerifier)
            .build();
        let http = ureq::Agent::new_with_config(
            ureq::Agent::config_builder()
                .tls_config(tls)
                .max_redirects(0)
                .timeout_global(Some(Duration::from_secs(8)))
                .build(),
        );
        Ok(Self {
            root,
            token: token.into(),
            http,
        })
    }

    pub fn list(&self) -> Result<Vec<Device>, String> {
        let mut address = self.url(DEVICES)?;
        address
            .query_pairs_mut()
            .append_pair("$select", FIELDS)
            .append_pair("$top", "100");
        let mut devices = BTreeMap::new();
        let mut seen = BTreeSet::new();
        let started = Instant::now();
        loop {
            if started.elapsed() >= INVENTORY_TIMEOUT {
                return Err("Истекло время получения списка Intune".into());
            }
            if !seen.insert(address.as_str().to_owned()) {
                return Err("Intune вернул зацикленную ссылку на следующую страницу".into());
            }
            let page: DevicePage = self.get(address)?;
            for device in page.value.into_iter().filter(Device::corporate_android) {
                devices.insert(device.id.clone(), device);
            }
            let Some(next) = page.next else {
                let mut devices: Vec<_> = devices.into_values().collect();
                devices.sort_by(|left, right| left.device_name.cmp(&right.device_name));
                return Ok(devices);
            };
            address = self.page_url(&next)?;
        }
    }

    fn page_url(&self, next: &str) -> Result<Url, String> {
        let next = Url::parse(next).map_err(|_| "Некорректная ссылка Intune")?;
        if next.origin() != self.root.origin()
            || !next.username().is_empty()
            || next.password().is_some()
            || next.fragment().is_some()
            || next.path() != self.url(DEVICES)?.path()
        {
            return Err("Intune вернул неподходящую ссылку на следующую страницу".into());
        }
        Ok(next)
    }

    pub fn device(&self, id: &str) -> Result<Device, String> {
        self.fetch_device(id, false)
    }

    fn fetch_device(&self, id: &str, verify_mode: bool) -> Result<Device, String> {
        if !valid_id(id) {
            return Err("Некорректный идентификатор устройства Intune".into());
        }
        let resource = if verify_mode {
            "beta/deviceManagement/managedDevices"
        } else {
            DEVICES
        };
        let mut address = self.url(&format!("{resource}/{id}"))?;
        let fields = if verify_mode {
            FIELDS.into()
        } else {
            format!("{FIELDS},deviceActionResults")
        };
        address.query_pairs_mut().append_pair("$select", &fields);
        let device: Device = self.get(address)?;
        if device.id != id || !device.corporate_android() {
            return Err("Intune не подтвердил привязанный корпоративный Android".into());
        }
        Ok(device)
    }

    pub fn issue(&self, id: &str, action: Action) -> Result<(), String> {
        let device = self.fetch_device(id, action == Action::Reboot)?;
        if action == Action::Reboot && !device.supports_reboot() {
            return Err("Intune не подтвердил режим Fully Managed или Dedicated".into());
        }
        let address = self.url(&format!("{DEVICES}/{id}/{}", action.endpoint()))?;
        let result = self
            .http
            .post(address.as_str())
            .header("Accept", "application/json")
            .header("Authorization", self.authorization())
            .send_empty()
            .map_err(|error| match error {
                ureq::Error::StatusCode(_) => request_error(error),
                _ => "Ответ на команду потерян. Проверьте Intune перед повтором.".into(),
            })?;
        if result.status() != 204 {
            return Err("Intune не подтвердил приём команды. Проверьте журнал Intune.".into());
        }
        Ok(())
    }

    fn url(&self, resource: &str) -> Result<Url, String> {
        self.root
            .join(resource)
            .map_err(|_| "Некорректный путь Intune".into())
    }

    fn authorization(&self) -> String {
        format!("Bearer {}", self.token)
    }

    fn get<T: DeserializeOwned>(&self, address: Url) -> Result<T, String> {
        let mut response = self
            .http
            .get(address.as_str())
            .header("Accept", "application/json")
            .header("Authorization", self.authorization())
            .call()
            .map_err(request_error)?;
        let mut body = Vec::new();
        response
            .body_mut()
            .as_reader()
            .take(MAX_RESPONSE + 1)
            .read_to_end(&mut body)
            .map_err(|_| "Не удалось прочитать ответ Intune")?;
        if body.len() as u64 > MAX_RESPONSE {
            return Err("Ответ Intune слишком большой".into());
        }
        serde_json::from_slice(&body).map_err(|_| "Неожиданный формат ответа Intune".into())
    }
}

fn request_error(error: ureq::Error) -> String {
    match error {
        ureq::Error::StatusCode(401) => "Microsoft Graph отклонил токен".into(),
        ureq::Error::StatusCode(403) => "Недостаточно прав Intune для операции".into(),
        ureq::Error::StatusCode(404) => "Устройство Intune не найдено".into(),
        ureq::Error::StatusCode(429) => "Intune ограничил число запросов. Повторите позже.".into(),
        ureq::Error::StatusCode(code) => format!("Intune вернул HTTP {code}"),
        _ => "Не удалось подключиться к Intune".into(),
    }
}

#[cfg(test)]
mod tests {
    include!("mdm_test.rs");
}
