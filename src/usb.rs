use crate::network::{Channel, Network};
use crate::receipts::Store;
use rusb::{Device, DeviceHandle, Direction, GlobalContext, TransferType};
use std::{
    fs::File,
    io::{Read, Write},
    path::Path,
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc::{Receiver, Sender},
        Arc,
    },
    time::{Duration, Instant},
};
pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

/// Ответ агента с ошибкой: команда получена и отклонена, экран не изменён.
/// Отказ «нажать нельзя» — обычный исход шага, а не неизвестное состояние
/// телефона: канал после него продолжает работать.
#[derive(Debug)]
struct Rejected(String);

impl std::fmt::Display for Rejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Rejected {}
type Handle = DeviceHandle<GlobalContext>;
const TIME: Duration = Duration::from_secs(12);
const PROBE_TIMEOUT: Duration = Duration::from_secs(4);

#[derive(Clone, Copy)]
enum CheckObstacle {
    Navigation,
    MissingMedia,
}

impl CheckObstacle {
    fn summary(self) -> &'static str {
        match self {
            Self::Navigation => "До передачи тестового файла не найден ожидаемый экран",
            Self::MissingMedia => "Свежий ролик в галерее не совпал с тестовым",
        }
    }
}
#[derive(Clone)]
pub struct Phone {
    pub key: String,
    pub aoa: bool,
    pub initial_idle: bool,
    device: Option<Device<GlobalContext>>,
    pub paired: Option<String>,
}
pub fn scan() -> Result<Vec<Phone>> {
    let mut list = Vec::new();
    for device in rusb::devices()?.iter() {
        let Ok(d) = device.device_descriptor() else {
            continue;
        };
        let aoa =
            d.vendor_id() == 0x18d1 && matches!(d.product_id(), 0x2d00 | 0x2d01 | 0x2d04 | 0x2d05);
        let initial_idle = (d.vendor_id(), d.product_id()) == (0x18d1, 0x4ee7);
        let initial_mode = d.vendor_id() == 0x2717 || initial_idle;
        if !aoa && !initial_mode {
            continue;
        }
        let ports = device.port_numbers().unwrap_or_default();
        let route = if ports.is_empty() {
            format!("addr {}", device.address())
        } else {
            ports
                .iter()
                .map(u8::to_string)
                .collect::<Vec<_>>()
                .join(".")
        };
        list.push(Phone {
            key: format!("USB {} / {}", device.bus_number(), route),
            aoa,
            initial_idle,
            device: Some(device),
            paired: None,
        });
    }
    list.sort_by_key(|p| p.key.clone());
    Ok(list)
}
pub fn with_network(mut phones: Vec<Phone>, network: &Network) -> Vec<Phone> {
    for (port, id) in network.phones() {
        if let Some(phone) = phones.iter_mut().find(|phone| phone.key == port) {
            phone.paired = Some(id);
        } else {
            phones.push(Phone {
                key: port,
                aoa: false,
                initial_idle: false,
                device: None,
                paired: Some(id),
            });
        }
    }
    phones
}

impl Phone {
    pub fn switch(&self) -> Result<()> {
        let h = self.device.as_ref().ok_or("USB не подключён")?.open()?;
        let mut ver = [0; 2];
        if h.read_control(0xc0, 51, 0, 0, &mut ver, TIME)? != 2 || u16::from_le_bytes(ver) == 0 {
            return Err("AOA unavailable".into());
        }
        for (i, s) in [
            "PhoneHub",
            "PhoneHub USB",
            "USB control",
            "1",
            "",
            "PhoneHub01",
        ]
        .iter()
        .enumerate()
        {
            let v = format!("{s}\0");
            if h.write_control(0x40, 52, 0, i as u16, v.as_bytes(), TIME)? != v.len() {
                return Err("AOA setup".into());
            }
        }
        h.write_control(0x40, 53, 0, 0, &[], TIME)?;
        drop(h);
        let deadline = Instant::now() + Duration::from_secs(8);
        while Instant::now() < deadline {
            if scan()?
                .iter()
                .any(|phone| phone.aoa && phone.key == self.key)
            {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        Err("Телефон не перешёл в AOA после запроса".into())
    }
    fn open_winusb(&self) -> Result<Link> {
        let device = self.device.as_ref().ok_or("USB не подключён")?;
        let config = device.config_descriptor(0)?;
        let descriptor = device.device_descriptor()?;
        let vid = descriptor.vendor_id();
        let pid = descriptor.product_id();
        let ports = device.port_numbers()?;
        let endpoint = (device.bus_number(), device.address());
        let mut candidates = Vec::new();
        for candidate in rusb::devices()?.iter() {
            let id = candidate.device_descriptor()?;
            if (id.vendor_id(), id.product_id()) == (vid, pid)
                && candidate.port_numbers()? == ports
            {
                candidates.push((candidate.bus_number(), candidate.address()));
            }
        }
        // SetupAPI port chains are relative to the controller. An unlisted WinUSB
        // node on another controller must not make an ambiguous libusb route unique.
        if ports.is_empty() || candidates.as_slice() != [endpoint] {
            return Err("Цепочка портов аксессуара не уникальна".into());
        }
        let accessory = config
            .interfaces()
            .flat_map(|i| i.descriptors())
            .find(|d| (d.class_code(), d.sub_class_code(), d.protocol_code()) == (0xff, 0xff, 0x00))
            .ok_or("Нет интерфейса аксессуара ff/ff/00")?;
        let h = crate::winusb::open(vid, pid, &ports, accessory.interface_number())?;
        let (input, output) = (h.input, h.output);
        Ok(Link::new(Transport::Usb {
            h: Wire::WinUsb(h),
            input,
            output,
        }))
    }

    fn open_libusb(&self) -> Result<Link> {
        let device = self.device.as_ref().ok_or("USB не подключён")?;
        let config = device.config_descriptor(0)?;
        let h = device.open()?;
        let alt = config
            .interfaces()
            .flat_map(|i| i.descriptors())
            .find(|d| (d.class_code(), d.sub_class_code(), d.protocol_code()) == (0xff, 0xff, 0x00))
            .ok_or("Нет интерфейса аксессуара ff/ff/00")?;
        let ep = |dir| {
            alt.endpoint_descriptors()
                .find(|e| e.direction() == dir && e.transfer_type() == TransferType::Bulk)
                .map(|e| e.address())
                .ok_or("Bulk endpoint")
        };
        h.claim_interface(alt.interface_number())?;
        Ok(Link::new(Transport::Usb {
            h: Wire::Libusb(h),
            input: ep(Direction::In)?,
            output: ep(Direction::Out)?,
        }))
    }

    fn open_usb_with<T>(&self, check: impl Fn(Link) -> Result<T>) -> Result<T> {
        try_usb_paths(
            || check(self.open_winusb()?),
            || check(self.open_libusb()?),
        )
    }
}

// Only connection checks belong here. Commands that change phone state must
// never be sent again just because their transport did not return an answer.
fn try_usb_paths<T>(
    winusb: impl FnOnce() -> Result<T>,
    libusb: impl FnOnce() -> Result<T>,
) -> Result<T> {
    match winusb() {
        Ok(connection) => Ok(connection),
        Err(direct) => libusb().map_err(|fallback| {
            format!("USB AOA: WinUSB · {direct}; libusb · {fallback}").into()
        }),
    }
}
struct Link {
    medium: Transport,
    receipt_target: std::cell::OnceCell<(String, Store)>,
    attempted_change: std::cell::Cell<bool>,
    unconfirmed_change: std::cell::Cell<bool>,
}

/// Канал USB: прямой доступ к интерфейсу аксессуара через WinUSB или
/// прежний путь через libusb.
enum Wire {
    Libusb(Handle),
    WinUsb(crate::winusb::WinUsb),
}

impl Wire {
    fn write_bulk(&self, endpoint: u8, data: &[u8], timeout: Duration) -> Result<usize> {
        match self {
            Self::Libusb(h) => Ok(h.write_bulk(endpoint, data, timeout)?),
            Self::WinUsb(h) => h.write(data, timeout),
        }
    }

    fn read_bulk(&self, endpoint: u8, buffer: &mut [u8], timeout: Duration) -> Result<usize> {
        match self {
            Self::Libusb(h) => Ok(h.read_bulk(endpoint, buffer, timeout)?),
            Self::WinUsb(h) => h.read(buffer, timeout),
        }
    }

    fn write_control(
        &self,
        request_type: u8,
        request: u8,
        value: u16,
        index: u16,
        data: &[u8],
        timeout: Duration,
    ) -> Result<usize> {
        match self {
            Self::Libusb(h) => Ok(h.write_control(request_type, request, value, index, data, timeout)?),
            Self::WinUsb(h) => {
                let mut buffer = data.to_vec();
                h.control(request_type, request, value, index, &mut buffer)
            }
        }
    }

    #[allow(dead_code)]
    fn clear_halt(&self, endpoint: u8) -> Result<()> {
        match self {
            Self::Libusb(h) => Ok(h.clear_halt(endpoint)?),
            Self::WinUsb(h) => h.clear_halt(endpoint),
        }
    }
}

enum Transport {
    Usb {
        h: Wire,
        input: u8,
        output: u8,
    },
    Network(Arc<Channel>),
    #[cfg(test)]
    MockUsb(Sender<Vec<u8>>, Receiver<Vec<u8>>),
}
#[derive(serde::Deserialize)]
struct DisplayState {
    screen: bool,
    locked: bool,
    package: String,
}

fn packet(tag: u8, data: &[u8]) -> Vec<u8> {
    let mut v = vec![tag, (data.len() >> 8) as u8, data.len() as u8];
    v.extend(data);
    if v.len() % 2 == 0 {
        v.push(0)
    }
    v
}

fn may_change_phone(tag: u8, data: &[u8]) -> bool {
    if tag != b'C' {
        return false;
    }
    let command = data.split(|byte| *byte == b' ').next().unwrap_or_default();
    !matches!(
        command,
        b"ping"
            | b"identity"
            | b"features"
            | b"state"
            | b"tree"
            | b"tree_full"
            | b"exists"
            | b"shot"
            | b"preview"
            | b"cover_tree"
            | b"files"
            | b"links"
            | b"get"
            | b"command_results"
            | b"control_status"
            | b"agent_version"
            | b"capture_status"
            | b"health"
    )
}
impl Link {
    fn new(medium: Transport) -> Self {
        Self {
            medium,
            receipt_target: std::cell::OnceCell::new(),
            attempted_change: std::cell::Cell::new(false),
            unconfirmed_change: std::cell::Cell::new(false),
        }
    }

    fn network_channel(&self) -> Option<&Arc<Channel>> {
        match &self.medium {
            Transport::Network(channel) => Some(channel),
            Transport::Usb { .. } => None,
            #[cfg(test)]
            Transport::MockUsb(..) => None,
        }
    }

    fn reconcile_commands(&self) -> Result<usize> {
        let Some((phone, store)) = self.receipt_target.get() else {
            return Ok(0);
        };
        let ids = store.unconfirmed(phone)?;
        if ids.is_empty() {
            return Ok(0);
        }
        let query = format!("command_results {}", ids.join(","));
        let response = self.probe(&query)?;
        let applied = serde_json::from_str::<Vec<String>>(&response)?;
        Ok(store.confirm(phone, &ids, &applied)?)
    }

    fn send(&self, tag: u8, data: &[u8]) -> Result<()> {
        self.send_timeout(tag, data, TIME)
    }
    fn send_timeout(&self, tag: u8, data: &[u8], timeout: Duration) -> Result<()> {
        if data.len() > 16000 {
            return Err("Packet size".into());
        }
        let v = packet(tag, data);
        if may_change_phone(tag, data) {
            self.attempted_change.set(true);
        }
        match &self.medium {
            Transport::Usb { h, output, .. } => {
                if h.write_bulk(*output, &v, timeout)? != v.len() {
                    return Err("Short write".into());
                }
            }
            Transport::Network(channel) => channel.send(v, timeout)?,
            #[cfg(test)]
            Transport::MockUsb(tx, _) => tx.send(v)?,
        }
        Ok(())
    }
    fn request(&self, cmd: &str, sink: &mut dyn Write) -> Result<String> {
        self.send(b'C', cmd.as_bytes())?;
        self.receive(cmd, sink)
    }
    fn ping(&self) -> Result<String> {
        self.ping_with(PROBE_TIMEOUT)
    }
    fn ping_with(&self, timeout: Duration) -> Result<String> {
        self.send_timeout(b'C', b"ping", timeout)?;
        Ok(self
            .receive_timeout("ping", &mut std::io::sink(), timeout)?
            .strip_prefix("PhoneHub/1 ")
            .ok_or("Unexpected USB peer")?
            .to_owned())
    }
    fn probe(&self, cmd: &str) -> Result<String> {
        self.send_timeout(b'C', cmd.as_bytes(), PROBE_TIMEOUT)?;
        self.receive_timeout(cmd, &mut std::io::sink(), PROBE_TIMEOUT)
    }
    fn receive(&self, cmd: &str, sink: &mut dyn Write) -> Result<String> {
        self.receive_timeout(cmd, sink, TIME)
    }
    fn receive_timeout(
        &self,
        cmd: &str,
        sink: &mut dyn Write,
        timeout: Duration,
    ) -> Result<String> {
        let mut v = [0; 16384];
        let mut total = 0usize;
        loop {
            let n = match &self.medium {
                Transport::Usb { h, input, .. } => h.read_bulk(*input, &mut v, timeout)?,
                Transport::Network(channel) => channel.receive(&mut v, timeout)?,
                #[cfg(test)]
                Transport::MockUsb(_, rx) => {
                    let packet = rx.recv_timeout(timeout)?;
                    v[..packet.len()].copy_from_slice(&packet);
                    packet.len()
                }
            };
            let len = u16::from_be_bytes([v[1], v[2]]) as usize;
            if len > 16000 || n != 3 + len + len % 2 {
                return Err("Invalid frame".into());
            }
            let payload = &v[3..3 + len];
            match v[0] {
                b'O' => return Ok(String::from_utf8_lossy(payload).into_owned()),
                b'E' => {
                    return Err(Box::new(Rejected(
                        String::from_utf8_lossy(payload).into_owned(),
                    )))
                }
                b'D' => {
                    total += len;
                    if matches!(cmd, "ping" | "identity" | "features") {
                        return Err("Неожиданный поток данных во время проверки связи".into());
                    }
                    if matches!(
                        cmd,
                        "shot" | "tree" | "tree_full" | "preview" | "files" | "links" | "cover_tree"
                    ) && total > 32000000
                    {
                        return Err("Image too large".into());
                    }
                    sink.write_all(payload)?
                }
                _ => return Err("Unknown packet".into()),
            }
        }
    }
    fn command(&self, cmd: &str) -> Result<String> {
        let kind = cmd.split_once(' ').map_or(cmd, |(kind, _)| kind);
        if let Some((phone, store)) = self
            .receipt_target
            .get()
            .filter(|_| crate::receipts::tracked(kind))
        {
            let id = store.record(phone, kind)?;
            let wire = format!("run_once {id} {cmd}");
            let previous = self.unconfirmed_change.replace(true);
            let response = match self.request(&wire, &mut std::io::sink()) {
                Ok(response) => response,
                Err(error) if error.downcast_ref::<Rejected>().is_some() => {
                    self.unconfirmed_change.set(previous);
                    return Err(error);
                }
                Err(error) => {
                    return Err(format!("Проверьте телефон · команда {id} · {error}").into())
                }
            };
            let result = response
                .strip_prefix(id.as_str())
                .and_then(|value| value.strip_prefix(' '))
                .ok_or_else(|| {
                    format!("Проверьте телефон · команда {id} · не совпал идентификатор ответа")
                })?;
            store.confirm(phone, std::slice::from_ref(&id), std::slice::from_ref(&id))?;
            self.unconfirmed_change.set(previous);
            return Ok(result.to_owned());
        }
        let result = self.request(cmd, &mut std::io::sink());
        let rejected = result
            .as_ref()
            .err()
            .is_some_and(|error| error.downcast_ref::<Rejected>().is_some());
        if result.is_err() && !rejected && may_change_phone(b'C', cmd.as_bytes()) {
            self.unconfirmed_change.set(true);
        }
        result
    }
    fn display_state(&self) -> Result<DisplayState> {
        Ok(serde_json::from_str(&self.probe("state")?)?)
    }

    fn wake_display(&self) -> Result<String> {
        match self.display_state().map(|state| state.screen) {
            Ok(true) => return Ok("Экран включён".into()),
            Ok(false) => {}
            Err(_) => return self.command("wake"),
        }
        let _ = self.probe("wake");
        std::thread::sleep(Duration::from_millis(450));
        if self.display_state()?.screen {
            return Ok("Экран включён".into());
        }

        self.send_hid_wake()?;
        for _ in 0..5 {
            std::thread::sleep(Duration::from_millis(200));
            if self.display_state()?.screen {
                return Ok("Экран включён".into());
            }
        }
        Err("Android принял команду пробуждения, но экран не включился".into())
    }

    fn unlock_by_swipe(&self) -> Result<String> {
        self.wake_display()?;
        let state = self.display_state()?;
        if state.screen && !state.locked {
            return Ok("Экран разблокирован".into());
        }
        if !state.screen || state.package != "com.android.systemui" {
            return Err("Не удалось подтвердить системный экран блокировки".into());
        }

        // A single normal lock-screen swipe. Android handles any authentication prompt.
        self.probe("swipe 5000 8600 5000 2400")?;
        for _ in 0..5 {
            std::thread::sleep(Duration::from_millis(200));
            let state = self.display_state()?;
            if state.screen && !state.locked {
                return Ok("Экран разблокирован".into());
            }
        }
        Err("После свайпа Android не снял блокировку".into())
    }

    fn send_hid_wake(&self) -> Result<()> {
        // AOA 2.0 HID requests use the control endpoint; this device has one wake key.
        const HID_ID: u16 = 0x5048;
        const REGISTER: u8 = 54;
        const UNREGISTER: u8 = 55;
        const DESCRIPTOR: u8 = 56;
        const EVENT: u8 = 57;
        const WAKE_KEY: &[u8] = &[
            0x05, 0x01, // Generic Desktop usage page
            0x09, 0x80, // System Control
            0xa1, 0x01, // Application collection
            0x09, 0x83, // System Wake Up
            0x15, 0x00, 0x25, 0x01, // Logical values 0..1
            0x75, 0x01, 0x95, 0x01, 0x81, 0x02, // One input bit
            0x75, 0x07, 0x95, 0x01, 0x81, 0x03, // Seven padding bits
            0xc0, // End collection
        ];
        let Transport::Usb { h, .. } = &self.medium else {
            return Err("Телефон не подтвердил пробуждение по сети".into());
        };
        let control = |request, index, data: &[u8]| -> Result<()> {
            let count = h.write_control(0x40, request, HID_ID, index, data, PROBE_TIMEOUT)?;
            if count != data.len() {
                return Err("Неполная команда USB HID".into());
            }
            Ok(())
        };

        self.attempted_change.set(true);
        control(REGISTER, WAKE_KEY.len() as u16, &[])?;
        let result = (|| {
            control(DESCRIPTOR, 0, WAKE_KEY)?;
            // Android registers the input device asynchronously.
            std::thread::sleep(Duration::from_millis(500));
            control(EVENT, 0, &[1])?;
            std::thread::sleep(Duration::from_millis(80));
            control(EVENT, 0, &[0])
        })();
        let cleanup = control(UNREGISTER, 0, &[]);
        result.and(cleanup)
    }

    fn identity(&self) -> Option<String> {
        self.probe("identity").ok().filter(|value| {
            value.len() == 36 && value.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
        })
    }
    fn capabilities(&self) -> Capabilities {
        let response = self.probe("features").unwrap_or_default();
        let mut result = Capabilities::default();
        for feature in response.split(',') {
            match feature {
                "scenario" => result.scenarios = true,
                "projection" => result.projection = true,
                "selectors_v2" => result.selectors_v2 = true,
                "feed_v1" => result.feed = true,
                "feed_guard_v2" => result.feed_guard = true,
                "usb_watch_v1" => result.usb_watch = true,
                "usb_background_v1" => result.usb_background = true,
                "link_inbox" => result.links = true,
                "health_v1" => result.health = true,
                "control_lifecycle_v1" => result.control_lifecycle = true,
                "editor_v1" => result.editor = true,
                "receipts_v1" => result.receipts = true,
                "route_check_v1" => result.route_check = true,
                "cover_v1" => result.cover = true,
                "studio_cover_v1" => result.studio_cover = true,
                "close" => result.close = true,
                "tap_node_v1" => result.tap_node = true,
                "tree_full_v1" => result.tree_full = true,
                "tap_point_v1" => result.tap_point = true,
                "gesture_ms_v1" => result.gesture_ms = true,
                _ => {}
            }
        }
        result
    }
    fn upload(&self, path: &str, cancelled: impl Fn() -> bool) -> Result<String> {
        self.upload_checked(path, None, cancelled)
    }

    fn upload_checked(
        &self,
        path: &str,
        plan: Option<&crate::posting::Plan>,
        cancelled: impl Fn() -> bool,
    ) -> Result<String> {
        let mut file = File::open(path)?;
        if let Some(plan) = plan {
            if file.metadata()?.len() != plan.size {
                return Err("Размер видео изменился после постановки в очередь".into());
            }
        }
        let name = Path::new(path).file_name().ok_or("File")?.to_string_lossy();
        self.upload_data("put", &name, &mut file, plan, cancelled)
    }

    fn upload_data(
        &self,
        operation: &str,
        name: &str,
        file: &mut impl Read,
        plan: Option<&crate::posting::Plan>,
        cancelled: impl Fn() -> bool,
    ) -> Result<String> {
        use sha2::{Digest, Sha256};
        if cancelled() {
            return Err("Отправка остановлена".into());
        }
        self.command(&format!("{operation} {name}"))?;
        let sent = (|| -> Result<()> {
            let mut checksum = plan.map(|_| Sha256::new());
            let mut buffer = [0; 16000];
            loop {
                if cancelled() {
                    return Err("Отправка остановлена".into());
                }
                let n = file.read(&mut buffer)?;
                if n == 0 {
                    break;
                }
                if let Some(digest) = &mut checksum {
                    digest.update(&buffer[..n]);
                }
                self.send(b'D', &buffer[..n])?;
                self.receive("chunk", &mut std::io::sink())?;
            }
            if let Some((hash, plan)) = checksum.zip(plan) {
                if format!("{:x}", hash.finalize()) != plan.fingerprint {
                    return Err("Видео изменилось после постановки в очередь".into());
                }
            }
            if cancelled() {
                return Err("Отправка остановлена".into());
            }
            Ok(())
        })();
        if let Err(error) = sent {
            let _ = self.command("abort_put");
            return Err(error);
        }
        let response = self.command("end")?;
        Ok(response.strip_prefix("FILE ").unwrap_or(name).to_owned())
    }

    fn route_check_media(
        &self,
        plan: &crate::posting::Plan,
        cancelled: impl Fn() -> bool,
    ) -> Result<String> {
        use crate::posting::{CHECK_CLIP, CHECK_NAME};
        if cancelled() {
            return Err("Проверка остановлена".into());
        }
        self.command("clear_route_check")?;
        let name = self.upload_data(
            "put",
            CHECK_NAME,
            &mut &CHECK_CLIP[..],
            Some(plan),
            cancelled,
        )?;
        if name != CHECK_NAME {
            return Err("Android изменил имя тестового ролика".into());
        }
        Ok(name)
    }

    fn upload_cover(
        &self,
        prepared: &crate::cover::Prepared,
        cancelled: &impl Fn() -> bool,
    ) -> Result<String> {
        use sha2::{Digest, Sha256};
        let hash = format!("{:x}", Sha256::digest(&prepared.jpeg));
        let name = format!("phonehub-cover-{hash}.jpg");
        if cancelled() {
            return Err("Отправка остановлена".into());
        }
        self.command(&format!("drop_cover {name}"))?;
        let actual =
            self.upload_data("put_cover", &name, &mut &prepared.jpeg[..], None, cancelled)?;
        if actual != name {
            return Err("Android изменил имя обложки".into());
        }
        Ok(name)
    }

    fn read_tree_command(&self, command: &str) -> Result<String> {
        if command == "unlock-swipe" {
            return self.unlock_by_swipe();
        }
        if let Some(package) = command.strip_prefix("open ") {
            return self.open_app(package);
        }
        if let Some(payload) = command.strip_prefix("share_to ") {
            let args: serde_json::Value = serde_json::from_str(payload)?;
            let target = args["package"].as_str().ok_or("Не указано приложение для видео")?;
            if !crate::scenario::package_valid(target) {
                return Err("Некорректное имя приложения для видео".into());
            }
            // MIUI can accept ACTION_SEND without opening its target when the agent is in the background.
            self.open_app("io.phonehub.usb")?;
            let response = self.command(command)?;
            self.wait_for_share_target(target)?;
            return Ok(response);
        }
        if matches!(command, "tree" | "cover_tree" | "tree_full" | "files") {
            let mut content = Vec::new();
            self.request(command, &mut content)?;
            Ok(String::from_utf8(content)?)
        } else {
            self.command(command)
        }
    }

    fn wait_for_package(&self, package: &str, timeout: Duration) -> Result<bool> {
        let deadline = Instant::now() + timeout;
        loop {
            let state = self.display_state()?;
            if !state.screen || state.locked {
                return Err("Экран выключен или телефон заблокирован".into());
            }
            if state.package == package {
                return Ok(true);
            }
            if Instant::now() >= deadline {
                return Ok(false);
            }
            std::thread::sleep(Duration::from_millis(180));
        }
    }

    fn wait_for_share_target(&self, package: &str) -> Result<()> {
        const INSTAGRAM: &str = "com.instagram.android";
        let deadline = Instant::now() + Duration::from_secs(8);
        let mut selected_reels = false;
        loop {
            let state = self.display_state()?;
            if !state.screen || state.locked {
                return Err("Экран выключен или телефон заблокирован".into());
            }
            if state.package == package {
                return Ok(());
            }
            if !selected_reels && package == INSTAGRAM && state.package == "android" {
                let resolver = serde_json::json!({"package":"android","id":"android.miui:id/resolver_grid"});
                let reels = serde_json::json!({"package":"android","id":"android:id/text1","text":"Reels"});
                if self.command(&format!("exists {resolver}"))? == "yes"
                    && self.command(&format!("exists {reels}"))? == "yes"
                {
                    self.command(&format!("click {reels}"))?;
                    selected_reels = true;
                }
            }
            if Instant::now() >= deadline {
                return Err("После передачи видео редактор не открылся. Проверьте экран телефона".into());
            }
            std::thread::sleep(Duration::from_millis(180));
        }
    }

    fn open_app(&self, package: &str) -> Result<String> {
        const LAUNCHER: &str = "com.miui.home";
        const PHONEHUB: &str = "io.phonehub.usb";
        let command = format!("open {package}");
        let label = match package {
            "com.zhiliaoapp.musically" => "TikTok",
            "com.google.android.youtube" => "YouTube",
            "com.instagram.android" => "Instagram",
            PHONEHUB => "PhoneHub USB",
            _ => return self.open_other_app(package),
        };
        self.unlock_by_swipe()?;
        if self.display_state()?.package == package {
            return Ok("Приложение уже открыто".into());
        }
        self.command(&command)?;
        if self.wait_for_package(package, Duration::from_secs(3))? {
            return Ok("Приложение открыто".into());
        }

        let mut cards = (None, None);
        if self.display_state()?.package == LAUNCHER {
            let tree = self.read_tree_command("tree")?;
            cards = (
                recent_card(&tree, label)?,
                recent_card(&tree, "PhoneHub USB")?,
            );
        }
        if cards.0.is_none() && cards.1.is_none() {
            self.command("recent")?;
            if self.wait_for_package(LAUNCHER, Duration::from_secs(2))? {
                std::thread::sleep(Duration::from_millis(550));
                let tree = self.read_tree_command("tree")?;
                cards = (
                    recent_card(&tree, label)?,
                    recent_card(&tree, "PhoneHub USB")?,
                );
            }
        }
        if let Some(selector) = cards.0 {
            self.command(&format!("click {selector}"))?;
            if self.wait_for_package(package, Duration::from_secs(5))? {
                return Ok("Приложение открыто из недавних".into());
            }
        } else if let Some(selector) = cards.1 {
            self.command(&format!("click {selector}"))?;
            if self.wait_for_package(PHONEHUB, Duration::from_secs(3))? {
                self.command(&command)?;
                if self.wait_for_package(package, Duration::from_secs(6))? {
                    return Ok("Приложение открыто из PhoneHub".into());
                }
            }
        }

        self.command("home")?;
        if self.wait_for_package(LAUNCHER, Duration::from_secs(2))? {
            let shortcut =
                |text| serde_json::json!({"package": LAUNCHER, "id": "icon_title", "text": text});
            let target = shortcut(label);
            let mut found = self.command(&format!("exists {target}"))? == "yes";
            if !found && label == "YouTube" {
                let folder = shortcut("Google");
                if self.command(&format!("exists {folder}"))? == "yes" {
                    self.command(&format!("click {folder}"))?;
                    std::thread::sleep(Duration::from_millis(500));
                    found = self.command(&format!("exists {target}"))? == "yes";
                }
            }
            if found {
                self.command(&format!("click {target}"))?;
                if self.wait_for_package(package, Duration::from_secs(6))? {
                    return Ok("Приложение открыто с рабочего стола".into());
                }
            }
        }

        Err(
            format!("Android не открыл {label}. Откройте приложение на телефоне и повторите")
                .into(),
        )
    }

    /// Приложение, которого нет в списке площадок: MIUI отклоняет фоновый
    /// запуск, пока сам агент не на переднем плане. Сначала выводим агента,
    /// потом открываем цель и ждём её на экране.
    fn open_other_app(&self, package: &str) -> Result<String> {
        const PHONEHUB: &str = "io.phonehub.usb";
        const LAUNCHER: &str = "com.miui.home";
        let command = format!("open {package}");
        self.unlock_by_swipe()?;
        if self.display_state()?.package == package {
            return Ok("Приложение уже открыто".into());
        }
        self.command(&command)?;
        if self.wait_for_package(package, Duration::from_secs(3))? {
            return Ok("Приложение открыто".into());
        }
        // Сам агент тоже может быть запущен только из недавних или с рабочего
        // стола — поэтому он выходит на передний план через open_app.
        self.open_app(PHONEHUB)?;
        self.command(&command)?;
        if self.wait_for_package(package, Duration::from_secs(10))? {
            return Ok("Приложение открыто из PhoneHub".into());
        }
        for title in other_app_titles(package) {
            self.command("recent")?;
            if !self.wait_for_package(LAUNCHER, Duration::from_secs(2))? {
                break;
            }
            std::thread::sleep(Duration::from_millis(550));
            let tree = self.read_tree_command("tree")?;
            if let Some(selector) = recent_card(&tree, title)? {
                self.command(&format!("click {selector}"))?;
                if self.wait_for_package(package, Duration::from_secs(5))? {
                    return Ok("Приложение открыто из недавних".into());
                }
            }
        }
        Err(format!(
            "Android не открыл {package}. Откройте приложение на телефоне и повторите"
        )
        .into())
    }

    fn review_feed_frame(
        &self,
        config: &crate::feed::Config,
        caption: &str,
        vision: &crate::api::VisionSlot,
        cancelled: &impl Fn() -> bool,
    ) -> Result<Option<crate::feed::VisionReview>> {
        let client = vision.read().ok().and_then(|value| value.clone());
        let Some(client) = client.filter(|client| client.active()) else {
            return Ok(None);
        };
        if cancelled() {
            return Ok(None);
        }
        let started = Instant::now();
        let deadline = started + FRAME_BUDGET;
        let mut stages: Vec<(&str, u128)> = Vec::new();
        // Модель отвечает на каждый ролик: слот ждём, но не дольше бюджета.
        let Some(request) = client.wait_for_frame(SLOT_WAIT, cancelled) else {
            stages.push(("no_slot", started.elapsed().as_millis()));
            trace_feed_frame(&stages, 0, false);
            return Ok(None);
        };
        stages.push(("slot", started.elapsed().as_millis()));
        let mut frame = Vec::new();
        self.request("shot", &mut frame)?;
        let bytes = frame.len();
        stages.push(("shot", started.elapsed().as_millis()));
        if cancelled() || !client.active() {
            return Ok(None);
        }
        let (sender, receiver) = std::sync::mpsc::channel();
        let preferences = config.preferences.clone();
        let platform = config.platform;
        let owned_caption = caption.to_owned();
        std::thread::spawn(move || {
            let _ = sender.send(request.review_once(
                &frame,
                platform,
                &preferences,
                &owned_caption,
            ));
        });
        // Ответ ждём до конца бюджета. Не успела — кадр идёт по локальной
        // оценке, а следующий ролик модель снова разбирает.
        let Some(result) = wait_within(&receiver, deadline, &|| cancelled() || !client.active())
        else {
            stages.push(("no_answer", started.elapsed().as_millis()));
            trace_feed_frame(&stages, bytes, false);
            return Ok(None);
        };
        stages.push(("model", started.elapsed().as_millis()));
        // Пока модель думала, ролик мог смениться: ответ относится к другому кадру.
        let current_caption =
            || crate::feed::frame_context(config.platform, |cmd| self.read_tree_command(cmd));
        if cancelled() || !client.active() || current_caption()?.as_deref() != Some(caption) {
            return Ok(None);
        }
        stages.push(("caption_after", started.elapsed().as_millis()));
        trace_feed_frame(&stages, bytes, result.is_ok());
        result.map(Some).map_err(Into::into)
    }

    fn record_feed_frame(
        &self,
        config: &crate::feed::Config,
        phone: &str,
        caption: &str,
        cancelled: &impl Fn() -> bool,
    ) -> Result<bool> {
        let current_caption =
            || crate::feed::frame_context(config.platform, |cmd| self.read_tree_command(cmd));
        if cancelled() || current_caption()?.as_deref() != Some(caption) {
            return Ok(false);
        }
        let mut frame = Vec::new();
        self.request("shot", &mut frame)?;
        if cancelled() || current_caption()?.as_deref() != Some(caption) {
            return Ok(false);
        }
        let jpeg = crate::api::compact_jpeg(&frame)?;
        if cancelled() {
            return Ok(false);
        }
crate::content::Store::profile()?.enqueue(phone, config.platform, caption, &jpeg)?;
        Ok(true)
    }

    /// Вернуть ленту, когда экран не распознан или закрыт помехой: модель
    /// видит снимок и может закрыть только то, что мешает.
    fn rescue_feed(
        &self,
        config: &crate::feed::Config,
        vision: &crate::api::VisionSlot,
        tx: &Sender<Event>,
        cancelled: &impl Fn() -> bool,
    ) -> Result<bool> {
        let Some(client) = vision
            .read()
            .ok()
            .and_then(|value| value.clone())
            .filter(|client| client.active())
        else {
            return Ok(false);
        };
        let platform = config.platform;
        let tree = self.read_tree_command("tree")?;
        let nodes: Vec<crate::escape::Node> = serde_json::from_str(&tree).unwrap_or_default();
        let blocked = crate::feed::blocked_selectors(platform, &nodes);
        let mut send = |command: &str| self.read_tree_command(command);
        let mut shot = || -> Result<Vec<u8>> {
            let mut jpeg = Vec::new();
            self.request("shot", &mut jpeg)?;
            Ok(jpeg)
        };
        let mut ask = |instructions: &str, question: &str, image: Option<&[u8]>| match image {
            Some(jpeg) => client.suggest_with_image(instructions, question, jpeg),
            None => client.suggest(instructions, question),
        };
        let plan = crate::escape::Guide {
            mode: crate::escape::Mode::Dismiss,
            package: platform.package(),
            target: "лента роликов: вкладка ленты выбрана, ролик на весь экран",
            error: "",
            full: false,
            blocked: &blocked,
            visible: &|nodes: &[crate::escape::Node]| crate::feed::feed_visible(platform, nodes),
        };
        let outcome = crate::escape::guide(
            &plan,
            &mut send,
            &mut shot,
            &mut ask,
            cancelled,
            |line| {
                let _ = tx.send(Event::Progress(line.to_owned()));
            },
        )?;
        let _ = tx.send(Event::Progress(format!("Лента • {}", outcome.reason)));
        Ok(outcome.escaped)
    }

    fn attempt_job(
        &self,
        request: &crate::jobs::Run,
        tx: &Sender<Event>,
        vision: &crate::api::VisionSlot,
        cancelled: impl Fn() -> bool,
    ) -> (crate::jobs::Outcome, Result<String>) {
        use crate::jobs::Outcome;
        self.attempted_change.set(false);
        self.unconfirmed_change.set(false);
        let result = if cancelled() {
            Err("Задание отменено до отправки".into())
        } else {
            self.run_job(request, tx, vision, &cancelled)
        };
        let attempted = self.attempted_change.replace(false);
        let outcome = if result.is_ok() {
            Outcome::Done
        } else if attempted {
            Outcome::Uncertain
        } else if cancelled() {
            Outcome::Cancelled
        } else {
            Outcome::Failed
        };
        (outcome, result)
    }

    fn run_job(
        &self,
        request: &crate::jobs::Run,
        tx: &Sender<Event>,
        vision: &crate::api::VisionSlot,
        cancelled: impl Fn() -> bool,
    ) -> Result<String> {
        self.run_job_route(request, tx, vision, &cancelled, None)
    }

    fn select_check_backup(
        &self,
        platform: crate::posting::Platform,
        primary: &crate::scenario::Scenario,
        obstacle: CheckObstacle,
        tx: &Sender<Event>,
        vision: &crate::api::VisionSlot,
        cancelled: &impl Fn() -> bool,
    ) -> Result<Option<(&'static str, crate::scenario::Scenario)>> {
        let Some(client) = vision.read().ok().and_then(|value| value.clone()).filter(|client| client.active()) else {
            return Ok(None);
        };
        let safe_screen = |route: &crate::scenario::Scenario| -> Result<bool> {
            let package = platform.detail().1;
            let state = self.display_state()?;
            if !state.screen || state.locked || state.package != package {
                return Ok(false);
            }
            let nodes = serde_json::from_str::<Vec<crate::escape::Node>>(&self.read_tree_command("tree")?)?;
            Ok(check_backup_screen(package, &nodes, &route.blocked_targets()))
        };
        if !safe_screen(primary)? {
            return Err("Экран телефона не подходит для повторной проверки".into());
        }
        let _ = tx.send(Event::Progress("DeepSeek • подбираю запасной маршрут".into()));
        let selected = crate::posting::pick_check_backup(
            platform,
            primary,
            obstacle.summary(),
            |instructions, request| client.suggest(instructions, request),
        )?;
        let Some((id, route)) = selected else {
            return Err("Модель не предложила допустимый запасной маршрут".into());
        };
        if cancelled() || !safe_screen(&route)? {
            return Err("После ответа модели состояние телефона не позволяет начать проверку".into());
        }
        let _ = tx.send(Event::Progress(format!("DeepSeek выбрал {id} • проверяю до кнопки публикации")));
        Ok(Some((id, route)))
    }

    fn run_job_route(
        &self,
        request: &crate::jobs::Run,
        tx: &Sender<Event>,
        vision: &crate::api::VisionSlot,
        cancelled: &impl Fn() -> bool,
        backup: Option<(&crate::scenario::Scenario, &str)>,
    ) -> Result<String> {
        let task = &request.job;
        let route = backup.map(|(route, _)| route).or(task.scenario.as_ref());
        let cover_asset = task
            .publication
            .as_ref()
            .and_then(|plan| plan.cover.as_ref());
        let job_id = request.id;
        if self.identity().as_deref() != Some(task.phone.as_str()) {
            return Err("Подключён другой телефон".into());
        }
        if let Some(config) = &task.analytics {
            if !self.capabilities().selectors_v2 {
                return Err("Для аналитики нужен APK 0.5 или новее".into());
            }
            let _ = tx.send(Event::Progress(format!(
                "{} • Сбор статистики",
                config.platform.detail().0
            )));
            // Команды идут через общий обработчик: «открыть» и «разблокировать»
            // он доводит до конца, а не просто отправляет агенту.
            let send = |cmd: &str| -> Result<String> { Ok(self.read_tree_command(cmd)?) };
            let shot = || -> Result<Vec<u8>> {
                let mut jpeg = Vec::new();
                self.request("shot", &mut jpeg)?;
                Ok(jpeg)
            };
            let destination =
                |jpeg: &[u8]| -> Result<std::path::PathBuf> {
                    Ok(crate::analytics::save_shot(
                        &task.phone,
                        config.platform,
                        jpeg,
                    )?)
                };
            let snapshot = match config
                .period
                .as_deref()
                .and_then(crate::analytics::StatsPeriod::parse)
            {
                Some(period) => crate::analytics::collect_period_with_vision(
                    config,
                    period,
                    &cancelled,
                    send,
                    shot,
                    destination,
                    vision,
                )?,
                None => crate::analytics::collect_with_vision(
                    config,
                    &cancelled,
                    send,
                    shot,
                    destination,
                    vision,
                )?,
            };
            let shown = snapshot.count();
            let _ = tx.send(Event::Analytics(job_id, snapshot));
            // Работа с приложением закончена: убираем его из памяти.
            let capabilities = self.capabilities();
            crate::escape::forget_app(
                crate::analytics::package(config),
                capabilities.close,
                capabilities.tree_full,
                &mut |cmd| self.read_tree_command(cmd),
            );
            return Ok(format!(
                "{} • Снимок сохранён · подтверждено показателей: {shown}",
                config.platform.detail().0
            ));
        }
        if let Some(config) = &task.feed {
            let capabilities = self.capabilities();
            if !capabilities.feed {
                return Err("Для просмотра лент нужен APK 0.6".into());
            }
            let profile = crate::personality::Store::profile()
                .and_then(|store| store.load_or_create(&task.phone))
                .ok();
            let mut tuned = config.clone();
            if let Some(profile) = &profile {
                tuned.preferences.behavior = profile.behavior(&tuned.preferences.behavior);
            }
            let seed = profile
                .as_ref()
                .map(|profile| profile.session_seed(task.at, job_id as u64));
            let report = crate::feed::run_with_seed_and_rescue(
                &tuned,
                seed,
                &cancelled,
                |report| {
                    let _ = tx.send(Event::Progress(format!(
                        "{} • Снимков интерфейса {} · свайпов {} · возвратов {}",
                        config.platform.title(),
                        report.samples,
                        report.swipes,
                        report.recoveries
                    )));
                },
                |cmd| self.read_tree_command(cmd),
                &request.feed_history,
                capabilities.feed_guard,
                |config, caption| self.review_feed_frame(config, caption, vision, &cancelled),
                |config, caption| self.record_feed_frame(config, &task.phone, caption, &cancelled),
                |config| self.rescue_feed(config, vision, tx, &cancelled),
            );
            let outcome = report.outcome.clone();
            let success = outcome == "Завершено";
            let _ = tx.send(Event::FeedReport(job_id, report));
            return if success {
                Ok(format!("{} • {outcome}", config.platform.title()))
            } else {
                Err(outcome.into())
            };
        }
        if let Some(scenario) = route {
            if scenario.needs_review() {
                return Err("В сценарии есть неперенесённые шаги".into());
            }
            let capabilities = self.capabilities();
            if !capabilities.scenarios {
                return Err("Для сценариев нужен APK 0.3".into());
            }
            if scenario.needs_editor_agent() && !capabilities.editor {
                return Err("Для проверки полей редактора нужен APK 0.9".into());
            }
            if scenario.needs_extended_agent() && !capabilities.selectors_v2 {
                return Err("Для этого сценария нужен APK 0.5".into());
            }
            if crate::posting::is_check(task) && !capabilities.route_check {
                return Err("Для проверки маршрута нужен APK 0.18".into());
            }
        }
        if let Some(plan) = &task.publication {
            let route = route.ok_or("Маршрут публикации не задан")?;
            crate::posting::validate_route(route, plan.platform, plan.mode)?;
            if cover_asset.is_some() {
                crate::posting::validate_cover_route(
                    route,
                    plan.platform,
                    plan.mode,
                    &task.caption,
                )?;
                if !self.capabilities().can_cover(plan.platform) {
                    return Err("Обновите APK на телефоне для работы с обложкой".into());
                }
            }
        }
        let check_plan = task
            .publication
            .as_ref()
            .filter(|plan| plan.mode == crate::posting::Mode::Check);
        if check_plan.is_some() {
            if cancelled() {
                return Err("Проверка остановлена".into());
            }
            self.unlock_by_swipe()?;
        }
        let file = if let Some((_, file)) = backup {
            Some(file.to_owned())
        } else if let Some(plan) = check_plan {
            Some(self.route_check_media(plan, &cancelled)?)
        } else if task.path.is_empty() {
            None
        } else {
            Some(self.upload_checked(&task.path, task.publication.as_ref(), &cancelled)?)
        };
        if let Some(scenario) = route {
            use crate::scenario::Step;
            use std::cell::Cell;

            let may_try_backup = check_plan.is_some() && backup.is_none() && cover_asset.is_none();
            let media_handed_off = Cell::new(false);
            let obstacle = Cell::new(None);
            let current_step = Cell::new(0);
            let opened = Cell::new(false);
            let final_pressed = Cell::new(false);
            let press_frames: PressFrames = std::cell::RefCell::new(Vec::new());
            let press_at = Cell::new(None::<Instant>);
            let final_targets = scenario.blocked_targets();
            let latest_route = std::cell::RefCell::new(None::<crate::scenario::Scenario>);
            let blocked = if check_plan.is_some() || cover_asset.is_some() {
                match scenario.steps.last() {
                    Some(Step::Publish { target, .. }) => vec![target],
                    Some(Step::PublishAny {
                        targets,
                        confirm_targets,
                        ..
                    }) => targets.iter().chain(confirm_targets).collect(),
                    _ => return Err("Нет кнопки публикации для проверки".into()),
                }
            } else {
                Vec::new()
            };
            let guarded = |command: &str| {
                if self.unconfirmed_change.get() {
                    return Err("Проверьте телефон · предыдущая команда не подтверждена".into());
                }
                if let Some(selector) = command
                    .strip_prefix("click ")
                    .filter(|_| check_plan.is_some())
                {
                    let selector: serde_json::Value = serde_json::from_str(selector)?;
                    return self.command(&format!(
                        "check_click {}",
                        serde_json::json!({ "selector": selector, "blocked": blocked })
                    ));
                }
                self.read_tree_command(command)
            };
            let send = |command: &str| guarded(command);
            let mut evidence = |failure: &crate::scenario::Failure<'_>| {
                if may_try_backup && !media_handed_off.get()
                    && failure.operation == "wait_for"
                    && failure.error.contains("Элемент не найден")
                {
                    obstacle.set(Some(CheckObstacle::Navigation));
                }
                let platform = task
                    .publication
                    .as_ref()
                    .map_or("route", |plan| plan.platform.detail().0);
                let (tree, shot) = if self.unconfirmed_change.get() {
                    (String::new(), Vec::new())
                } else {
                    let tree = guarded("tree").unwrap_or_default();
                    let mut shot = Vec::new();
                    if self.request("shot", &mut shot).is_err() {
                        shot.clear();
                    }
                    (tree, shot)
                };
                match crate::scenario::save_failure(
                    platform,
                    failure.step,
                    failure.operation,
                    failure.error,
                    &tree,
                    &shot,
                ) {
                    Ok(folder) => {
                        let _ = tx.send(Event::Progress(format!(
                            "Улики сбоя сохранены · {}",
                            folder.display()
                        )));
                    }
                    Err(error) => {
                        let _ = tx.send(Event::Progress(format!(
                            "Улики сбоя не сохранены · {error}"
                        )));
                    }
                }
            };
            let mut recover = |failure: &crate::scenario::Failure<'_>|
             -> std::result::Result<crate::scenario::Recovery, Box<dyn std::error::Error>> {
                if self.unconfirmed_change.get() {
                    return Ok(crate::scenario::Recovery::Unrecovered);
                }
                let Some(goal) = failure.goal else {
                    return Ok(crate::scenario::Recovery::Unrecovered);
                };
                let client = vision
                    .read()
                    .ok()
                    .and_then(|value| value.clone())
                    .filter(|client| client.active());
                let Some(client) = client else {
                    return Ok(crate::scenario::Recovery::Unrecovered);
                };
                let mut send = |command: &str| guarded(command);
                let mut shot = || -> Result<Vec<u8>> {
                    let mut jpeg = Vec::new();
                    self.request("shot", &mut jpeg)?;
                    Ok(jpeg)
                };
                let mut ask =
                    |instructions: &str, question: &str, image: Option<&[u8]>| match image {
                        Some(jpeg) => client.suggest_with_image(instructions, question, jpeg),
                        None => client.suggest(instructions, question),
                    };
                let editable = failure
                    .route
                    .steps
                    .get(failure.step - 1)
                    .is_some_and(crate::escape::editable);
                // Приложение на экране, а цель не видна: модель решает, помеха это
                // или приложение обновилось. Помеху убирает обход, устаревший шаг
                // исправляет починка маршрута.
                let state: serde_json::Value = serde_json::from_str(&guarded("state")?)?;
                let on_app = state["screen"] != false
                    && state["locked"] != true
                    && state["package"].as_str() == Some(goal.package.as_str());
                let mut changed = false;
                if editable && on_app {
                    let tree = guarded("tree")?;
                    let nodes: Vec<crate::escape::Node> =
                        serde_json::from_str(&tree).unwrap_or_default();
                    if !crate::escape::loading(&nodes) {
                        let entries = crate::escape::menu(&nodes, goal, failure.blocked);
                        let mut frame = Vec::new();
                        if self.request("shot", &mut frame).is_err() {
                            frame.clear();
                        }
                        let answer = ask(
                            crate::escape::VERDICT_INSTRUCTIONS,
                            &crate::escape::verdict_prompt(goal, failure.error, &entries),
                            if frame.is_empty() {
                                None
                            } else {
                                Some(frame.as_slice())
                            },
                        );
                        changed = matches!(
                            answer
                                .ok()
                                .and_then(|text| crate::escape::parse_verdict(&text).ok()),
                            Some(crate::escape::Verdict::Changed)
                        );
                        let _ = tx.send(Event::Progress(format!(
                            "DeepSeek • {}",
                            if changed {
                                "шаг маршрута устарел, исправляю"
                            } else {
                                "на экране помеха, обхожу"
                            }
                        )));
                    }
                }
                if !changed {
                    let plan = crate::escape::Guide {
                        mode: failure.mode,
                        package: &goal.package,
                        target: failure.target,
                        error: failure.error,
                        full: self.capabilities().tree_full,
                        blocked: failure.blocked,
                        visible: &|nodes: &[crate::escape::Node]| crate::escape::visible(nodes, goal),
                    };
                    let outcome = crate::escape::guide(
                        &plan,
                        &mut send,
                        &mut shot,
                        &mut ask,
                        &cancelled,
                        |line| {
                            let _ = tx.send(Event::Progress(line.to_owned()));
                        },
                    )?;
                    if outcome.escaped {
                        return Ok(crate::scenario::Recovery::Escaped);
                    }
                    let _ = tx.send(Event::Progress(format!(
                        "Обход не выполнен · {}",
                        outcome.reason
                    )));
                }
                if !editable {
                    return Ok(crate::scenario::Recovery::Unrecovered);
                }
                // Починка маршрута возможна только на экране самого приложения:
                // если на экране чужая программа, дело не в маршруте.
                let state: serde_json::Value = serde_json::from_str(&guarded("state")?)?;
                if state["package"].as_str() != Some(goal.package.as_str()) {
                    return Ok(crate::scenario::Recovery::Unrecovered);
                }
                let tree = guarded("tree")?;
                let nodes: Vec<crate::escape::Node> =
                    serde_json::from_str(&tree).unwrap_or_default();
                let entries = crate::escape::repair_menu(&nodes, goal, failure.blocked);
                let route_json = serde_json::to_string(failure.route)?;
                let mut frame = Vec::new();
                if self.request("shot", &mut frame).is_err() {
                    frame.clear();
                }
                let mut ask_repair =
                    |instructions: &str, question: &str, image: Option<&[u8]>| match image {
                        Some(jpeg) => client.suggest_with_image(instructions, question, jpeg),
                        None => client.suggest(instructions, question),
                    };
                match crate::escape::repair(
                    &route_json,
                    failure.step,
                    failure.error,
                    goal,
                    &entries,
                    if frame.is_empty() {
                        None
                    } else {
                        Some(frame.as_slice())
                    },
                    &mut ask_repair,
                ) {
                    Ok(fixed) => {
                        let _ = tx.send(Event::Progress(
                            "Маршрут исправлен моделью • пробный прогон с упавшего шага".into(),
                        ));
                        Ok(crate::scenario::Recovery::Repaired(fixed))
                    }
                    Err(reason) => {
                        let _ = tx.send(Event::Progress(format!(
                            "Исправление маршрута отклонено · {reason}"
                        )));
                        Ok(crate::scenario::Recovery::Unrecovered)
                    }
                }
            };
            let mut commit = |fixed: &crate::scenario::Scenario|
             -> std::result::Result<String, Box<dyn std::error::Error>> {
                latest_route.replace(Some(fixed.clone()));
                if check_plan.is_some() {
                    return Ok("на время проверки".to_owned());
                }
                let platform = task
                    .publication
                    .as_ref()
                    .ok_or("Нет площадки публикации для ревизии маршрута")?
                    .platform;
                let mut prefs: crate::prefs::Preferences =
                    crate::prefs::read("preferences.json").unwrap_or_default();
                crate::posting::save_route_revision(fixed, platform, &mut prefs)
            };
            let live = task
                .publication
                .as_ref()
                .is_some_and(|plan| plan.mode == crate::posting::Mode::Publish);
            let studio_cover = task.publication.as_ref().is_some_and(|plan| {
                live && plan.platform == crate::posting::Platform::Shorts && plan.cover.is_some()
            });
            let mut uploaded_cover = None;
            let mut cover_result = None;
            let studio = if let Some(asset) = cover_asset.filter(|_| studio_cover) {
                let _ = tx.send(Event::Progress(
                    "Значок Shorts • проверяю список в Studio".into(),
                ));
                let prepare = || -> Result<_> {
                    let image = asset.prepare()?;
                    self.unlock_by_swipe()?;
                    let target =
                        crate::cover::studio::before_upload(self, &task.caption, &cancelled)?;
                    Ok((target, image))
                };
                match prepare() {
                    Ok(prepared) => Some(prepared),
                    Err(error) => {
                        let detail = format!("Значок Shorts пропущен · {error}");
                        let _ = tx.send(Event::Progress(detail.clone()));
                        cover_result = Some(detail);
                        None
                    }
                }
            } else {
                None
            };
            let used = task
                .publication
                .as_ref()
                .map(|plan| plan.platform.detail().1);
            // Закрывать приложение и гасить экран после публикации можно только при
            // подтверждённой реальной публикации: в остальных случаях в редакторе
            // может остаться черновик владельца, а после сбоя телефон нужен для проверки.
            let cleanup = check_plan.is_none() && used.is_some() && live;
            let finish_session = |package: &str| {
                let capabilities = self.capabilities();
                crate::escape::forget_app(
                    package,
                    capabilities.close,
                    capabilities.tree_full,
                    &mut |cmd| self.read_tree_command(cmd),
                );
                let _ = self.command("lock");
            };
            let mut cover_run = |flow: &crate::cover::Flow| -> Result<()> {
                if let Some(asset) = cover_asset {
                    let _ = tx.send(Event::Progress("Обложка • проверяю изображение".into()));
                    let message = match asset.prepare() {
                        Ok(image) => match self.upload_cover(&image, &cancelled) {
                            Ok(name) => {
                                uploaded_cover = Some(name);
                                crate::cover::apply(self, flow, &image, &blocked, &cancelled)?
                            }
                            Err(error)
                                if crate::cover::caption_ready(self, flow, &cancelled)? =>
                            {
                                format!("Без обложки · {error}")
                            }
                            Err(error) => return Err(error),
                        },
                        Err(error) => format!("Без обложки · {error}"),
                    };
                    let _ = tx.send(Event::Progress(message.clone()));
                    cover_result = Some(message);
                }
                Ok(())
            };
            let mut file = file;
            // Проверка маршрута: в редакторе мог остаться наш тестовый ролик
            // (прерванный прогон или старая версия). Выходим из редактора,
            // иначе маршрут упрётся в защиту от чужого черновика.
            if let (Some(_), Some(package)) = (check_plan, used) {
                let ready = self
                    .display_state()
                    .is_ok_and(|state| state.screen && !state.locked);
                if ready && !cancelled() && !task.caption.is_empty() {
                    let _ = guarded(&format!("open {package}"));
                    std::thread::sleep(Duration::from_millis(1500));
                    let tree = guarded("tree").unwrap_or_default();
                    let nodes: Vec<crate::escape::Node> =
                        serde_json::from_str(&tree).unwrap_or_default();
                    let ours = draft_is_ours(&nodes, &task.caption);
                    if ours {
                        let _ = tx.send(Event::Progress(
                            "В редакторе остался тестовый ролик • выхожу из редактора".into(),
                        ));
                        leave_editor(package, |cmd| guarded(cmd));
                    }
                }
            }
            let mut attempt = 0;
            let mut model_confirmed: Option<(String, bool)> = None;
            let (count, stopped_before_publish) = loop {
                attempt += 1;
                let current: crate::scenario::Scenario = latest_route
                    .borrow()
                    .clone()
                    .unwrap_or_else(|| scenario.clone());
                let result = current.run_with_recovery(
                    &task.caption,
                    file.as_deref(),
                    live,
                    &cancelled,
                    |index, total, operation| {
                        current_step.set(index.saturating_sub(1));
                        let _ = tx.send(Event::Progress(format!("{index}/{total} • {operation}")));
                    },
                    |cmd| {
                        if let Some(payload) = cmd.strip_prefix("click ") {
                            if serde_json::from_str::<crate::scenario::Selector>(payload)
                                .is_ok_and(|selector| final_targets.contains(&selector))
                            {
                                final_pressed.set(true);
                                // Кадры сразу после нажатия: подтверждение может
                                // появиться на несколько секунд и исчезнуть. Первый
                                // кадр снимется на первом же опросе экрана после
                                // нажатия; если нажатие отклонено, кадров не будет.
                                press_frames.borrow_mut().clear();
                                press_at.set(Instant::now().checked_sub(PRESS_FRAME_GAP));
                            }
                        }
                        if final_pressed.get()
                            && (cmd.starts_with("exists ") || cmd == "tree")
                            && press_frames.borrow().len() < PRESS_FRAMES
                            && press_at
                                .get()
                                .is_some_and(|at| at.elapsed() >= PRESS_FRAME_GAP)
                        {
                            press_at.set(Some(Instant::now()));
                            capture_press_frame(self, &press_frames);
                        }
                        if may_try_backup {
                        if cmd == "select_recent_tiktok_video" {
                            let Some(cell) = tiktok_first_video(
                                &send("cover_tree")?,
                                crate::posting::CHECK_SECONDS,
                            )?
                            else {
                                if !media_handed_off.get() {
                                    obstacle.set(Some(CheckObstacle::MissingMedia));
                                }
                                return Err("Свежий ролик в галерее не совпал с тестовым".into());
                            };
                            media_handed_off.set(true);
                            return send(&format!(
                                "cover_choose {}",
                                serde_json::json!({
                                    "package": "com.zhiliaoapp.musically",
                                    "bounds": cell,
                                    "blocked": blocked
                                })
                            ));
                        }
                        if cmd == "select_recent_instagram_video" {
                            let Some(cell) = instagram_first_video(
                                &send("cover_tree")?,
                                crate::posting::CHECK_SECONDS,
                            )?
                            else {
                                if !media_handed_off.get() {
                                    obstacle.set(Some(CheckObstacle::MissingMedia));
                                }
                                return Err("Свежий ролик в галерее не совпал с тестовым".into());
                            };
                            media_handed_off.set(true);
                            return send(&format!(
                                "cover_choose {}",
                                serde_json::json!({
                                    "package": "com.instagram.android",
                                    "bounds": cell,
                                    "blocked": blocked
                                })
                            ));
                        }
                        if cmd.starts_with("share_to ")
                            || (cmd.starts_with("click ") && matches!(scenario.steps.get(current_step.get()), Some(Step::SelectMedia { .. })))
                            || matches!(scenario.steps.get(current_step.get()), Some(Step::FillField { .. } | Step::TextIn { .. } | Step::CaptionIn { .. } | Step::SetAudience { .. }))
                        {
                            media_handed_off.set(true);
                        }
                    }
                    if cmd == "select_recent_tiktok_video" {
                        let duration = if check_plan.is_some() {
                            crate::posting::CHECK_SECONDS
                        } else {
                            crate::media::duration_seconds(Path::new(&task.path))
                                .ok_or("Не удалось прочитать длительность переданного ролика")?
                        };
                        let guard = if blocked.is_empty() {
                            serde_json::to_value(&final_targets)?
                        } else {
                            serde_json::to_value(&blocked)?
                        };
                        select_tiktok_video(duration, guard, send)
                    } else if cmd == "select_recent_instagram_video" {
                        let duration = if check_plan.is_some() {
                            crate::posting::CHECK_SECONDS
                        } else {
                            crate::media::duration_seconds(Path::new(&task.path))
                                .ok_or("Не удалось прочитать длительность переданного ролика")?
                        };
                        let guard = if blocked.is_empty() {
                            serde_json::to_value(&final_targets)?
                        } else {
                            serde_json::to_value(&blocked)?
                        };
                        select_instagram_video(duration, guard, send)
                    } else if cmd.starts_with("open ") && !opened.get() {
                        // Маршрут начинается с открытия приложения: редактор,
                        // оставшийся от прошлой работы, закрываем без удаления
                        // чужого черновика.
                        opened.set(true);
                        let answer = send(cmd)?;
                        if let Some(package) = cmd.strip_prefix("open ") {
                            let nodes: Vec<crate::escape::Node> =
                                serde_json::from_str(&guarded("tree").unwrap_or_default())
                                    .unwrap_or_default();
                            let ours = draft_is_ours(&nodes, &task.caption);
                            if !restore_fullscreen(package, Duration::from_millis(6000), &guarded, &tx) {
                                return Err(MINI_WINDOW.into());
                            }
                            if package != "io.phonehub.usb"
                                && !leave_editor_before_route(
                                    package,
                                    ours,
                                    |cmd| guarded(cmd),
                                    |line| {
                                        let _ = tx.send(Event::Progress(line.to_owned()));
                                    },
                                )
                            {
                                // В редакторе остался черновик, который нельзя закрыть, не
                                // удаляя: чужое не трогаем и останавливаемся с понятной причиной.
                                return Err(
                                    "В редакторе приложения остался черновик: программа чужие черновики не удаляет. Закройте редактор вручную и повторите задание"
                                        .into(),
                                );
                            }
                        }
                        Ok(answer)
                    } else if cmd.starts_with("open ") {
                        let answer = send(cmd)?;
                        if let Some(package) = cmd.strip_prefix("open ") {
                            if !restore_fullscreen(package, Duration::from_millis(6000), &guarded, &tx) {
                                return Err(MINI_WINDOW.into());
                            }
                        }
                        Ok(answer)
                    } else if cmd.starts_with("share_to ") {
                        let answer = send(cmd)?;
                        // Приложение могло открыться в мини-окне MIUI.
                        let payload: serde_json::Value =
                            serde_json::from_str(cmd.trim_start_matches("share_to "))
                                .unwrap_or(serde_json::Value::Null);
                        if let Some(package) = payload["package"].as_str() {
                            if !restore_fullscreen(package, Duration::from_millis(6000), &guarded, &tx) {
                                return Err(MINI_WINDOW.into());
                            }
                        }
                        Ok(answer)
                    } else {
                        send(cmd)
                    }
                },
                &mut cover_run,
                    &mut recover,
                    &mut evidence,
                    &mut commit,
                );
                match result {
                    Ok(result) => break result,
                    Err(original) => {
                        // Кнопка публикации нажата, а дерево не показало подтверждения:
                        // результат читает модель по снимку, нажимать она не может.
                        if final_pressed.get()
                            && live
                            && !cancelled()
                            && !self.unconfirmed_change.get()
                        {
                            if let Some(plan) = &task.publication {
                                let editor_fields: Vec<crate::scenario::Selector> = current
                                    .steps
                                    .iter()
                                    .filter_map(|step| match step {
                                        Step::FillField { selectors, .. } => Some(selectors.clone()),
                                        _ => None,
                                    })
                                    .flatten()
                                    .collect();
                                let gate: Vec<crate::scenario::Selector> = match current.steps.last() {
                                    Some(Step::PublishAny { confirm_gate, .. }) => confirm_gate.clone(),
                                    _ => Vec::new(),
                                };
                                let _ = tx.send(Event::Progress(
                                    "Подтверждения в дереве нет · проверяю результат публикации".into(),
                                ));
                                match self.confirm_published(
                                    plan.platform.detail().0,
                                    plan.platform.detail().1,
                                    current.steps.len(),
                                    &task.caption,
                                    &editor_fields,
                                    &gate,
                                    &press_frames.borrow(),
                                    vision,
                                    tx,
                                    cancelled,
                                ) {
                                    Ok(Some((evidence, by_model))) => {
                                        let _ = tx.send(Event::Progress(format!(
                                            "{} • публикация подтверждена: {evidence}",
                                            if by_model { "DeepSeek" } else { "Дерево экрана" }
                                        )));
                                        model_confirmed = Some((evidence, by_model));
                                        break (current.steps.len(), false);
                                    }
                                    Ok(None) => {}
                                    Err(error) => {
                                        let _ = tx.send(Event::Progress(format!(
                                            "Проверка результата не выполнена · {error}"
                                        )));
                                    }
                                }
                            }
                        }
                        if self.unconfirmed_change.get() || final_pressed.get() || cancelled() {
                            return Err(original);
                        }
                        let eligible = check_plan.zip(obstacle.get()).zip(file.as_deref());
                        if let Some(((plan, obstacle), file)) = eligible
                            .filter(|_| may_try_backup && !media_handed_off.get())
                        {
                            let chosen = self.select_check_backup(plan.platform, scenario, obstacle, tx, vision, cancelled)
                                .map_err(|error| format!("{original} · запасной маршрут: {error}"))?;
                            let Some((reference, selected)) = chosen else { return Err(original); };
                            let result = self.run_job_route(request, tx, vision, cancelled, Some((&selected, file)))
                                .map_err(|error| format!("{original} · запасной маршрут {reference}: {error}"))?;
                            return Ok(format!("DeepSeek • запасной маршрут {reference} • {result}"));
                        }
                        if attempt >= ROUTE_ATTEMPTS {
                            return Err(original);
                        }
                        let _ = tx.send(Event::Progress(format!("Маршрут не пройден · {original}")));
                        let _ = tx.send(Event::Progress(format!(
                            "Повтор маршрута с начала • попытка {}/{ROUTE_ATTEMPTS}",
                            attempt + 1
                        )));
                        if let Some(package) = task.publication.as_ref().map(|plan| plan.platform.detail().1) {
                            if check_plan.is_some() && media_handed_off.get() {
                                // В редакторе наш тестовый ролик: бросаем его.
                                leave_editor(package, |cmd| guarded(cmd));
                            } else if !media_handed_off.get() {
                                // Редактор мог остаться от прошлой работы: чужой
                                // черновик сохраняем, свой тестовый ролик удаляем.
                                let nodes: Vec<crate::escape::Node> =
                                    serde_json::from_str(&guarded("tree").unwrap_or_default())
                                        .unwrap_or_default();
                                let ours = draft_is_ours(&nodes, &task.caption);
                                leave_editor_before_route(
                                    package,
                                    ours,
                                    |cmd| guarded(cmd),
                                    |line| {
                                        let _ = tx.send(Event::Progress(line.to_owned()));
                                    },
                                );
                            }
                            let _ = if self.capabilities().close {
                                self.command(&format!("close {package}"))
                            } else {
                                self.command("home")
                            };
                        }
                        if self.unconfirmed_change.get() {
                            return Err(original);
                        }
                        let _ = self.unlock_by_swipe();
                        if self.unconfirmed_change.get() {
                            return Err(original);
                        }
                        if !media_handed_off.get() {
                            file = if let Some((_, file)) = backup {
                                Some(file.to_owned())
                            } else if let Some(plan) = check_plan {
                                Some(self.route_check_media(plan, &cancelled)?)
                            } else if task.path.is_empty() {
                                None
                            } else {
                                Some(self.upload_checked(&task.path, task.publication.as_ref(), &cancelled)?)
                            };
                        }
                        media_handed_off.set(false);
                        obstacle.set(None);
                        current_step.set(0);
                    }
                }
            };
            if let Some((target, image)) = studio.filter(|_| !stopped_before_publish) {
                let _ = tx.send(Event::Progress(
                    "Загрузка подтверждена • ищу ролик в Studio".into(),
                ));
                let mut apply = || -> Result<()> {
                    if cancelled() {
                        return Err("Задание остановлено после загрузки".into());
                    }
                    self.unlock_by_swipe()?;
                    uploaded_cover = Some(self.upload_cover(&image, &cancelled)?);
                    crate::cover::studio::after_upload(self, &target, &image, &cancelled)
                };
                let detail = match apply() {
                    Ok(()) => "Значок Shorts сохранён и подтверждён в Studio".into(),
                    Err(error) => format!("Значок Shorts · {error}"),
                };
                let _ = tx.send(Event::Progress(detail.clone()));
                cover_result = Some(detail);
                if !cancelled() {
                    // Работа со Studio закончена: убираем её из памяти.
                    let capabilities = self.capabilities();
                    crate::escape::forget_app(
                        crate::cover::studio::PACKAGE,
                        capabilities.close,
                        capabilities.tree_full,
                        &mut |cmd| self.read_tree_command(cmd),
                    );
                }
            }
            if let Some(name) = uploaded_cover.filter(|_| !cancelled()) {
                if self.command(&format!("drop_cover {name}")).is_err() {
                    let _ = tx.send(Event::Progress(
                        "Обложка осталась в папке PhoneHub на телефоне".into(),
                    ));
                }
            }
            let add_cover_result = |mut detail: String| {
                if let Some(outcome) = &cover_result {
                    detail.push_str(" · ");
                    detail.push_str(outcome);
                }
                detail
            };
            if stopped_before_publish {
                if check_plan.is_some() && !cancelled() {
                    if let Some(package) = used.filter(|_| media_handed_off.get()) {
                        if !leave_editor(package, |cmd| guarded(cmd)) {
                            let _ = tx.send(Event::Progress(
                                "Редактор остался открытым".into(),
                            ));
                        }
                    }
                    self.command("home")?;
                    if let Some(package) = used {
                        let capabilities = self.capabilities();
                        crate::escape::forget_app(
                            package,
                            capabilities.close,
                            capabilities.tree_full,
                            &mut |cmd| self.read_tree_command(cmd),
                        );
                    }
                    self.command("clear_route_check")?;
                }
                return Ok(add_cover_result(
                    "Пробный прогон • кнопка публикации найдена".into(),
                ));
            }
            if let Some(plan) = &task.publication {
                let title = plan.platform.detail().0;
                if cleanup {
                    if let Some(package) = used {
                        finish_session(package);
                    }
                }
                return Ok(add_cover_result(if live {
                    match &model_confirmed {
                        Some((evidence, true)) => {
                            format!("{title} • публикация подтверждена моделью по снимку: {evidence}")
                        }
                        Some((evidence, false)) => {
                            format!("{title} • публикация подтверждена: {evidence}")
                        }
                        None => format!("{title} • подтверждение публикации получено"),
                    }
                } else {
                    format!("{title} • видео передано в редактор")
                }));
            }
            if cleanup {
                if let Some(package) = used {
                    finish_session(package);
                }
            }
            return Ok(format!("Сценарий выполнен • {count} шагов"));
        }
        Ok(format!("Передано • {}", file.ok_or("Нужен файл")?))
    }
    /// Приложение ушло в ленту, а ролик попадает в профиль (так у TikTok):
    /// открываем профиль и первый ролик, подпись задания должна быть видна.
    /// Возвращает дерево и снимок экрана с роликом, если подпись совпала.
    fn profile_caption(
        &self,
        package: &str,
        caption: &str,
        editor_fields: &[crate::scenario::Selector],
        gate: &[crate::scenario::Selector],
    ) -> Option<(String, Vec<u8>)> {
        let tree = self.read_tree_command("tree").ok()?;
        let nodes: Vec<crate::escape::Node> = serde_json::from_str(&tree).ok()?;
        let tab = nodes.iter().find(|node| {
            node.package == package
                && node.clickable
                && matches!(
                    node.description.trim().to_lowercase().as_str(),
                    "профиль" | "profile" | "perfil"
                )
        })?;
        let selector: crate::scenario::Selector = serde_json::from_value(serde_json::json!({
            "package": package,
            "description": tab.description.trim(),
            "clickable": true
        }))
        .ok()?;
        let payload = serde_json::to_string(&selector).ok()?;
        self.command(&format!("click {payload}")).ok()?;
        std::thread::sleep(Duration::from_millis(2500));
        let full: crate::escape::FullTree =
            serde_json::from_str(&self.read_tree_command("tree_full").ok()?).ok()?;
        // Первая ячейка сетки роликов профиля — самая верхняя левая.
        let cell = full
            .nodes
            .iter()
            .filter(|node| node.package == package && node.id.ends_with(":id/cow"))
            .filter_map(|node| node.bounds)
            .filter(|bounds| bounds[2] > bounds[0] && bounds[3] > bounds[1])
            .min_by_key(|bounds| (bounds[1], bounds[0]))?;
        let x = i64::from(cell[0] + cell[2]) * 10000 / i64::from(full.screen[0].max(1)) / 2;
        let y = i64::from(cell[1] + cell[3]) * 10000 / i64::from(full.screen[1].max(1)) / 2;
        self.command(&format!("tap_point {x} {y}")).ok()?;
        std::thread::sleep(Duration::from_millis(3000));
        let after = self.read_tree_command("tree").ok()?;
        let found =
            crate::posting::published_on_screen(&after, caption, editor_fields, gate);
        let mut shot = Vec::new();
        let _ = self.request("shot", &mut shot);
        if found {
            Some((after, shot))
        } else {
            // Ролика с подписью нет: возвращаемся к сетке профиля.
            let _ = self.command("back");
            None
        }
    }
    /// Кнопка публикации нажата, но дерево доступности не показало подтверждения.
    /// Сначала программа проверяет сама: редактор закрыт, диалога подтверждения
    /// нет, а подпись задания видна на экране — это и есть опубликованный ролик.
    /// Загрузка может идти минутами, поэтому подписи ждём. Если её так и нет,
    /// спрашиваем модель: она читает снимок и отвечает, опубликован ли ролик;
    /// нажать модель ничего не может. Ответ — подтверждение с доказательством и
    /// признаком, прочитала ли его модель.
    #[allow(clippy::too_many_arguments)]
    fn confirm_published(
        &self,
        platform: &str,
        package: &str,
        step: usize,
        caption: &str,
        editor_fields: &[crate::scenario::Selector],
        gate: &[crate::scenario::Selector],
        frames: &[(Vec<u8>, String)],
        vision: &crate::api::VisionSlot,
        tx: &Sender<Event>,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Option<(String, bool)>> {
        // Проверки подтверждения живут в posting: редактор закрыт, диалога
        // подтверждения нет, загрузка не идёт, подпись задания видна на экране.
        let closed = |tree: &str| crate::posting::editor_closed(tree, editor_fields, gate);
        let signed =
            |tree: &str| crate::posting::published_on_screen(tree, caption, editor_fields, gate);
        // Кадры сразу после нажатия: подпись уже может быть на экране.
        for (shot, tree) in frames.iter().rev() {
            if closed(tree) && signed(tree) {
                let evidence = "подпись задания видна на экране сразу после публикации";
                let _ = crate::scenario::save_confirmation(platform, step, evidence, tree, shot);
                return Ok(Some((evidence.to_owned(), false)));
            }
        }
        // Текущий экран: загрузка может идти минутами, ждём подпись.
        let _ = tx.send(Event::Progress(
            "Жду завершения загрузки · подпись задания должна появиться на экране".into(),
        ));
        let deadline = Instant::now() + Duration::from_secs(240);
        let mut editor_open_since = Instant::now();
        let mut profile_checked = Instant::now()
            .checked_sub(Duration::from_secs(20))
            .unwrap_or_else(Instant::now);
        let mut current = String::new();
        let on_app = 'wait: {
            loop {
                if cancelled() {
                    return Ok(None);
                }
                let state: serde_json::Value = serde_json::from_str(&self.command("state")?)?;
                if state["screen"] != true
                    || state["locked"] == true
                    || state["package"].as_str() != Some(package)
                {
                    break 'wait false;
                }
                current = self.read_tree_command("tree").unwrap_or_default();
                if closed(&current) {
                    editor_open_since = Instant::now();
                    if signed(&current) {
                        let mut shot = Vec::new();
                        let _ = self.request("shot", &mut shot);
                        let evidence = "подпись задания видна на экране";
                        let _ = crate::scenario::save_confirmation(
                            platform, step, evidence, &current, &shot,
                        );
                        return Ok(Some((evidence.to_owned(), false)));
                    }
                    // Приложение могло уйти в ленту, а ролик попасть в профиль.
                    if profile_checked.elapsed() >= Duration::from_secs(20) {
                        profile_checked = Instant::now();
                        if let Some((tree, shot)) =
                            self.profile_caption(package, caption, editor_fields, gate)
                        {
                            let evidence = "подпись задания видна в профиле";
                            let _ = crate::scenario::save_confirmation(
                                platform, step, evidence, &tree, &shot,
                            );
                            return Ok(Some((evidence.to_owned(), false)));
                        }
                    }
                } else if !crate::posting::uploading(&current)
                    && editor_open_since.elapsed() > Duration::from_secs(20)
                {
                    // Кнопка нажата, а редактор остался открытым: публикации не было.
                    break 'wait true;
                }
                if Instant::now() >= deadline {
                    break 'wait true;
                }
                std::thread::sleep(Duration::from_millis(4000));
            }
        };
        if !on_app {
            return Ok(None);
        }
        let Some(client) = vision
            .read()
            .ok()
            .and_then(|value| value.clone())
            .filter(|client| client.active())
        else {
            return Ok(None);
        };
        let mut shots: Vec<(&[u8], &str)> = frames
            .iter()
            .filter(|(_, tree)| closed(tree))
            .map(|(shot, tree)| (shot.as_slice(), tree.as_str()))
            .collect();
        shots.reverse();
        shots.truncate(3);
        let mut now = Vec::new();
        if closed(&current) && self.request("shot", &mut now).is_ok() && !now.is_empty() {
            shots.push((now.as_slice(), current.as_str()));
        }
        let total = shots.len();
        for (index, (shot, tree)) in shots.into_iter().enumerate() {
            if cancelled() {
                return Ok(None);
            }
            let _ = tx.send(Event::Progress(format!(
                "Проверка результата по снимку {}/{total}",
                index + 1
            )));
            let answer = match client.suggest_with_image(
                crate::posting::RESULT_INSTRUCTIONS,
                &crate::posting::result_question(caption),
                shot,
            ) {
                Ok(answer) => answer,
                Err(error) => {
                    let _ = tx.send(Event::Progress(format!("Модель не ответила · {error}")));
                    return Ok(None);
                }
            };
            let reply = match crate::posting::parse_result_reply(&answer) {
                Ok(reply) => reply,
                Err(reason) => {
                    let _ = tx.send(Event::Progress(format!("Ответ модели отклонён · {reason}")));
                    return Ok(None);
                }
            };
            let _ = tx.send(Event::Progress(format!(
                "Снимок {}/{total}: {}",
                index + 1,
                reply.evidence
            )));
            let note = match crate::posting::parse_result(&answer, caption) {
                Ok(Some(evidence)) => {
                    let _ = crate::scenario::save_confirmation(platform, step, &evidence, tree, shot);
                    return Ok(Some((evidence, true)));
                }
                Ok(None) => format!("не подтверждено · {}", reply.evidence),
                Err(reason) => {
                    let _ = tx.send(Event::Progress(format!("Ответ модели отклонён · {reason}")));
                    format!("отклонено · {reason} · {}", reply.evidence)
                }
            };
            // Снимок и слова модели остаются в уликах: по ним видно, почему
            // подтверждения нет. Отказ на одном кадре не отменяет остальные.
            let _ = crate::scenario::save_confirmation(platform, step, &note, tree, shot);
        }
        Ok(None)
    }
    fn execute(&self, cmd: &str, events: &Sender<Event>) -> Result<String> {
        if cmd == "wake" {
            return self.wake_display();
        }
        if cmd == "unlock-swipe" {
            return self.unlock_by_swipe();
        }
        if let Some(path) = cmd.strip_prefix("put ") {
            return Ok(format!("Передано • {}", self.upload(path, || false)?));
        }
        if matches!(
            cmd,
            "tree" | "state" | "capture_status" | "files" | "links" | "health"
        ) {
            let data = if matches!(cmd, "tree" | "files" | "links") {
                let mut bytes = Vec::new();
                self.request(cmd, &mut bytes)?;
                String::from_utf8(bytes)?
            } else {
                self.command(cmd)?
            };
            tx_diagnostic(events, cmd, data);
            return Ok("Диагностика получена".into());
        }
        if matches!(cmd, "shot" | "preview") {
            let mut data = Vec::new();
            self.request(cmd, &mut data)?;
            let img = image::load_from_memory(&data)?.to_rgba8();
            let color = eframe::egui::ColorImage::from_rgba_unmultiplied(
                [img.width() as usize, img.height() as usize],
                &img,
            );
            events
                .send(Event::Screen(color, data, cmd == "preview"))
                .ok();
            return Ok("Снимок получен".into());
        }
        if cmd.starts_with("get ") {
            let suffix = std::path::Path::new(cmd.strip_prefix("get ").unwrap_or_default())
                .extension()
                .and_then(|s| s.to_str())
                .filter(|s| s.len() <= 12 && s.bytes().all(|b| b.is_ascii_alphanumeric()))
                .unwrap_or("bin");
            let path = destination(suffix);
            let mut f = File::create_new(&path)?;
            if let Err(e) = self.request(cmd, &mut f) {
                drop(f);
                std::fs::remove_file(&path).ok();
                return Err(e);
            }
            return Ok(path.display().to_string());
        }
        if let Some(package) = cmd.strip_prefix("open ") {
            self.open_app(package)
        } else {
            self.command(cmd)
        }
    }
}

impl crate::cover::Screen for Link {
    fn command(&self, cmd: &str) -> Result<String> {
        self.read_tree_command(cmd)
    }

    fn cover_snapshot(&self) -> Result<String> {
        let mut bytes = Vec::new();
        self.request("cover_tree", &mut bytes)?;
        Ok(String::from_utf8(bytes)?)
    }

    fn jpeg(&self) -> Result<Vec<u8>> {
        let mut bytes = Vec::new();
        self.request("shot", &mut bytes)?;
        Ok(bytes)
    }
}
/// Подписи карточки в недавних у приложений вне списка площадок.
fn other_app_titles(package: &str) -> &'static [&'static str] {
    match package {
        "com.google.android.apps.youtube.creator" => &["Studio", "YouTube Studio", "Творческая студия"],
        "com.facebook.pages.app" => &["Meta Business Suite", "Business Suite", "Страницы"],
        _ => &[],
    }
}

fn recent_card(tree: &str, title: &str) -> Result<Option<serde_json::Value>> {
    let nodes: Vec<serde_json::Value> = serde_json::from_str(tree)?;
    let mut matching = nodes.iter().filter_map(|node| {
        let description = node["description"].as_str()?;
        let name = description.split([',', '，']).next()?.trim();
        (node["package"] == "com.miui.home"
            && node["id"] == ""
            && node["clickable"] == true
            && name.eq_ignore_ascii_case(title))
        .then_some(description)
    });
    let first = matching.next();
    if matching.next().is_some() {
        return Ok(None);
    }
    Ok(first.map(|description| {
        serde_json::json!({"package":"com.miui.home", "description":description, "clickable":true})
    }))
}
pub fn destination(ext: &str) -> std::path::PathBuf {
    let id = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    std::env::current_exe().unwrap().with_file_name(format!(
        "Hub-{}-{id}.{ext}",
        std::thread::current()
            .name()
            .unwrap_or("usb")
            .replace(['/', ':'], "_")
    ))
}
/// Бюджет решения по кадру ленты: слот модели, снимок и ответ. Модель
/// разбирает каждый ролик; не успела в бюджет — кадр идёт по локальной оценке.
const FRAME_BUDGET: Duration = Duration::from_millis(3000);

/// Сколько ждать свободный слот модели: входит в бюджет кадра.
const SLOT_WAIT: Duration = Duration::from_secs(2);

/// Ждать значение до конца бюджета, без опроса с шагом.
fn wait_within<T>(
    receiver: &std::sync::mpsc::Receiver<T>,
    deadline: Instant,
    cancelled: &impl Fn() -> bool,
) -> Option<T> {
    loop {
        if cancelled() {
            return None;
        }
        let left = deadline.checked_duration_since(Instant::now())?;
        match receiver.recv_timeout(left) {
            Ok(value) => return Some(value),
            Err(_) => return None,
        }
    }
}

/// Этапы оценки кадра ленты: только при PHONEHUB_TRACE, без ключа и снимка.
fn trace_feed_frame(stages: &[(&str, u128)], bytes: usize, answered: bool) {
    let Some(path) = std::env::var_os("PHONEHUB_TRACE") else {
        return;
    };
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |value| value.as_millis());
    let stages: Vec<serde_json::Value> = stages
        .iter()
        .map(|(name, ms)| serde_json::json!([name, ms]))
        .collect();
    let entry = serde_json::json!({
        "at": stamp,
        "kind": "feed_frame",
        "stages": stages,
        "bytes": bytes,
        "answered": answered
    });
    use std::io::Write;
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(file, "{entry}");
    }
}

fn tx_diagnostic(events: &Sender<Event>, kind: &str, data: String) {
    events.send(Event::Diagnostic(kind.to_owned(), data)).ok();
}
#[derive(Default, Clone, Copy)]
pub struct Capabilities {
    pub scenarios: bool,
    pub projection: bool,
    pub selectors_v2: bool,
    pub feed: bool,
    pub feed_guard: bool,
    pub usb_watch: bool,
    pub usb_background: bool,
    pub links: bool,
    pub health: bool,
    pub control_lifecycle: bool,
    pub editor: bool,
    pub receipts: bool,
    pub route_check: bool,
    pub cover: bool,
    pub studio_cover: bool,
    pub close: bool,
    pub tap_node: bool,
    /// Полное дерево всех окон с границами.
    pub tree_full: bool,
    /// Нажатие по координатам с проверкой под точкой.
    pub tap_point: bool,
    /// Длительность жеста в команде свайпа.
    pub gesture_ms: bool,
}

impl Capabilities {
    pub fn can_cover(self, platform: crate::posting::Platform) -> bool {
        if platform == crate::posting::Platform::Shorts {
            self.cover && self.studio_cover
        } else {
            self.cover
        }
    }
}

/// Сколько раз маршрут можно пройти с начала, пока финальная кнопка не нажата.
const ROUTE_ATTEMPTS: usize = 3;

fn check_backup_screen(
    package: &str,
    nodes: &[crate::escape::Node],
    blocked: &[crate::scenario::Selector],
) -> bool {
    let relevant = |node: &&crate::escape::Node| node.package == package;
    nodes.iter().any(|node| node.package == package)
        && !nodes.iter().filter(relevant).any(|node| {
            let editor = match package {
                "com.zhiliaoapp.musically" => &["dzp", "lj5", "lk5", "dlm", "caption_edit"][..],
                "com.google.android.youtube" => &["upload_bottom_button", "custom_confirm_dialog_confirm_button"][..],
                "com.instagram.android" => &["save_draft_button", "caption_input_text_view"][..],
                _ => &[][..],
            };
            editor.contains(&node.id.rsplit('/').next().unwrap_or_default())
                || blocked.iter().any(|selector| crate::escape::matches(selector, node))
                || [&node.text, &node.description].iter().any(|label| {
                    matches!(label.trim().to_lowercase().as_str(),
                        "опубликовать" | "publish" | "post" | "сохранить черновик" | "сохранить в черновики" | "save draft")
                })
        })
}

/// Вкладка «Главная» площадки: с этого экрана маршрут стартует чисто.
fn home_tab(nodes: &[crate::escape::Node]) -> bool {
    nodes.iter().any(|node| {
        ["главная", "дом", "home", "inicio", "startseite"]
            .iter()
            .any(|word| {
                node.text.trim().to_lowercase() == *word
                    || node.description.trim().to_lowercase() == *word
            })
    })
}

/// Подпись узла: текст, а если его нет — описание.
fn node_label(node: &crate::escape::Node) -> &str {
    let text = node.text.trim();
    if text.is_empty() {
        node.description.trim()
    } else {
        text
    }
}

/// Селектор по подписи узла: по тексту, а без текста — по описанию.
fn node_selector(
    node: &crate::escape::Node,
    package: &str,
) -> Option<crate::scenario::Selector> {
    let selector = if node.text.trim().is_empty() {
        serde_json::json!({"package": package, "description": node.description.trim()})
    } else {
        serde_json::json!({"package": package, "text": node.text.trim()})
    };
    serde_json::from_value(selector).ok()
}

/// Нажать выбранный узел. Нажимаемый узел жмём действием доступности, а пункт
/// меню без признака нажимаемости (так бывает у TikTok) — по координатам его
/// центра: действие доступности на таком пункте только закрывает меню.
fn press_node(
    nodes: &[crate::escape::Node],
    selector: &crate::scenario::Selector,
    send: &mut impl FnMut(&str) -> Result<String>,
) -> bool {
    let Ok(payload) = serde_json::to_string(selector) else {
        return false;
    };
    let label = selector
        .text
        .as_deref()
        .or(selector.description.as_deref())
        .unwrap_or_default()
        .trim();
    let clickable = nodes
        .iter()
        .find(|node| node.package == selector.package && node_label(node) == label)
        .map_or(true, |node| node.clickable);
    let (first, second) = if clickable {
        ("click", "tap_node")
    } else {
        ("tap_node", "click")
    };
    send(&format!("{first} {payload}")).is_ok() || send(&format!("{second} {payload}")).is_ok()
}

/// Кнопка приложения с точной подписью: селектор по тексту или описанию узла.
fn button_with_label(
    nodes: &[crate::escape::Node],
    package: &str,
    wanted: impl Fn(&str) -> bool,
) -> Option<crate::scenario::Selector> {
    nodes.iter().find_map(|node| {
        if node.package != package || !wanted(&node_label(node).to_lowercase()) {
            return None;
        }
        node_selector(node, package)
    })
}

/// Есть ли на экране приложения подпись, подходящая под правило.
fn has_label(
    nodes: &[crate::escape::Node],
    package: &str,
    wanted: impl Fn(&str) -> bool,
) -> bool {
    nodes
        .iter()
        .any(|node| node.package == package && wanted(&node_label(node).to_lowercase()))
}

/// Меню «назад» редактора: на странице ролика «назад» не выходит, а открывает
/// выбор — удалить черновик или сохранить его. Пара «удалить» + «черновик» и
/// означает это меню; кнопка «Удалить звук» в редакторе под него не подходит.
/// У Instagram тот же лист называется «Сохранить черновик?» и вместо удаления
/// предлагает «Начать сначала»: наш тестовый ролик бросаем и там.
fn discard_draft(
    nodes: &[crate::escape::Node],
    package: &str,
) -> Option<crate::scenario::Selector> {
    let menu = nodes.iter().any(|node| {
        node.package == package
            && [node.text.trim(), node.description.trim()].iter().any(|label| {
                ["черновик", "draft", "borrador"]
                    .iter()
                    .any(|word| label.to_lowercase().contains(word))
            })
    });
    if !menu {
        return None;
    }
    button_with_label(nodes, package, |label| {
        [
            "удалить",
            "delete",
            "eliminar",
            "начать сначала",
            "start over",
            "empezar de nuevo",
            "не сохранять",
            "don't save",
            "descartar",
            "отменить черновик",
            "discard draft",
        ]
        .contains(&label)
    })
}

/// Кнопка «Закрыть» на экране камеры: возвращает на вкладку «Главная». «Назад»
/// с камеры закрывает приложение, а не камеру.
fn close_button(
    nodes: &[crate::escape::Node],
    package: &str,
) -> Option<crate::scenario::Selector> {
    button_with_label(nodes, package, |label| {
        ["закрыть", "close", "cerrar"].contains(&label)
    })
}

/// Кнопка возврата с экрана выбора медиа: у Instagram на галерее Reels она
/// подписана «Вернуться на главный экран», а не «Закрыть». Назначение видно по
/// идентификатору; подписи «сохранить», «удалить», «опубликовать» и
/// «подписаться» на выходе из редактора не нажимаются никогда.
fn leave_button(
    nodes: &[crate::escape::Node],
    package: &str,
) -> Option<crate::scenario::Selector> {
    nodes.iter().find_map(|node| {
        if node.package != package || !node.clickable {
            return None;
        }
        let id = node.id.rsplit('/').next().unwrap_or_default().to_lowercase();
        if !["cancel", "close", "dismiss", "exit", "quit"]
            .iter()
            .any(|word| id.contains(word))
        {
            return None;
        }
        let label = node_label(node).to_lowercase();
        if ["сохран", "удалить", "опублик", "подписат", "поделит", "отправит"]
            .iter()
            .any(|word| label.contains(word))
        {
            return None;
        }
        serde_json::from_value(serde_json::json!({
            "package": package,
            "id": node.id,
            "clickable": true
        }))
        .ok()
    })
}

/// Диалог «Прервать загрузку?»: «назад» его только закрывает, и редактор
/// остаётся открытым. Наш тестовый ролик бросаем — чужой черновик сюда не
/// попадает, выход вызывается только для своей проверки. Заголовок диалога
/// начинается с того же слова, поэтому сначала берём нажимаемую кнопку.
fn abort_upload(
    nodes: &[crate::escape::Node],
    package: &str,
) -> Option<crate::scenario::Selector> {
    let about_upload = has_label(nodes, package, |label| {
        ["загрузк", "upload"].iter().any(|word| label.contains(word))
    });
    if !about_upload {
        return None;
    }
    let pressable = nodes.iter().find_map(|node| {
        if node.package != package || !node.clickable {
            return None;
        }
        let label = node_label(node).to_lowercase();
        if !["прервать", "прекратить", "abort"]
            .iter()
            .any(|word| label.starts_with(word))
        {
            return None;
        }
        node_selector(node, package)
    });
    pressable.or_else(|| {
        button_with_label(nodes, package, |label| {
            ["прервать", "прекратить", "abort"].contains(&label)
        })
    })
}

/// Диалог «Не удалось загрузить последнюю версию»: одна кнопка «ОК», и без неё
/// «назад» упирается в то же окно. «ОК» нажимается только на окне про загрузку.
fn upload_error(
    nodes: &[crate::escape::Node],
    package: &str,
) -> Option<crate::scenario::Selector> {
    let failed = has_label(nodes, package, |label| {
        ["не удалось", "failed", "ошибка"]
            .iter()
            .any(|word| label.contains(word))
            && ["загруз", "upload", "верси", "version"]
                .iter()
                .any(|word| label.contains(word))
    });
    if !failed {
        return None;
    }
    button_with_label(nodes, package, |label| {
        ["ок", "ok", "okay", "понятно", "got it"].contains(&label)
    })
}

/// Сколько шагов даётся на выход из редактора: страница ролика, диалог
/// «Прервать загрузку?», диалог ошибки, снова страница ролика, галерея и камера
/// с разрешениями — это уже восемь переходов.
const EDITOR_LEAVE_ATTEMPTS: usize = 14;
/// Одинаковый экран подряд: действие не сработало. Три таких подряд — выход
/// останавливается, чтобы не жать «назад» до конца лимита.
const EDITOR_LEAVE_STUCK: usize = 3;

/// Что сейчас на экране приложения: для сравнения соседних шагов выхода.
fn editor_signature(nodes: &[crate::escape::Node], package: &str) -> String {
    nodes
        .iter()
        .filter(|node| node.package == package)
        .map(|node| format!("{}|{}|{}", node.id, node.text, node.description))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Кадры сразу после нажатия кнопки публикации: снимок и дерево экрана.
type PressFrames = std::cell::RefCell<Vec<(Vec<u8>, String)>>;
const PRESS_FRAMES: usize = 8;
const PRESS_FRAME_GAP: Duration = Duration::from_millis(1500);
const MINI_WINDOW: &str = "Приложение открыто в мини-окне MIUI: развернуть не удалось. Закройте мини-окно вручную и повторите задание";

fn capture_press_frame(link: &Link, frames: &PressFrames) {
    let mut shot = Vec::new();
    if link.request("shot", &mut shot).is_err() || shot.is_empty() {
        return;
    }
    let tree = link.read_tree_command("tree").unwrap_or_default();
    frames.borrow_mut().push((shot, tree));
}

/// Приложение открылось не на весь экран: MIUI держит его в мини-окне.
/// Ждём окно приложения и возвращаем его на весь экран. Закрывать мини-окно
/// программа не берётся: в нём может быть черновик владельца. Ответ `false` —
/// мини-окно развернуть не удалось.
fn restore_fullscreen(
    package: &str,
    wait: Duration,
    send: &impl Fn(&str) -> Result<String>,
    tx: &Sender<Event>,
) -> bool {
    if package == "io.phonehub.usb" {
        return true;
    }
    let deadline = Instant::now() + wait;
    loop {
        match crate::escape::expand_window(package, &mut |cmd| send(cmd)) {
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(400));
            }
            Ok(Some(false)) => {
                let _ = tx.send(Event::Progress(
                    "Приложение открыто в мини-окне · развернуть не удалось".into(),
                ));
                return false;
            }
            _ => return true,
        }
    }
}
/// Чей черновик открыт в редакторе: наш тестовый ролик (подпись задания или
/// подпись проверки маршрута) удаляется, любой другой черновик сохраняется.
fn draft_is_ours(nodes: &[crate::escape::Node], caption: &str) -> bool {
    let caption = caption.trim();
    !caption.is_empty()
        && nodes.iter().any(|node| {
            [node.text.as_str(), node.description.as_str()].iter().any(|label| {
                label.contains(caption) || label.contains(crate::posting::CHECK_CAPTION)
            })
        })
}

/// Выйти из редактора площадки: «назад», пока не покажется вкладка «Главная»
/// или приложение не уйдёт с экрана. После проверки в редакторе остаётся
/// тестовый ролик, и следующий запуск блокирует защита от чужого черновика;
/// закрытие приложения не помогает — редактор восстанавливается. На странице
/// ролика «назад» открывает меню: наш черновик из него удаляем. Диалоги
/// «Прервать загрузку?» и «Не удалось загрузить последнюю версию» «назад»
/// только закрывают, поэтому их кнопки нажимаем сами.
fn leave_editor(package: &str, mut send: impl FnMut(&str) -> Result<String>) -> bool {
    let mut previous = String::new();
    let mut stuck = 0;
    for _ in 0..EDITOR_LEAVE_ATTEMPTS {
        let nodes: Vec<crate::escape::Node> =
            serde_json::from_str(&send("tree").unwrap_or_default()).unwrap_or_default();
        if !nodes.iter().any(|node| node.package == package) || home_tab(&nodes) {
            return true;
        }
        let current = editor_signature(&nodes, package);
        stuck = if current == previous { stuck + 1 } else { 0 };
        if stuck >= EDITOR_LEAVE_STUCK {
            return false;
        }
        previous = current;
        let choice = discard_draft(&nodes, package)
            .or_else(|| discard_dialog(&nodes, package))
            .or_else(|| abort_upload(&nodes, package))
            .or_else(|| upload_error(&nodes, package))
            .or_else(|| close_button(&nodes, package))
            .or_else(|| leave_button(&nodes, package));
        if let Some(selector) = choice {
            if !press_node(&nodes, &selector, &mut send) {
                return false;
            }
            std::thread::sleep(Duration::from_millis(900));
            continue;
        }
        if send("back").is_err() {
            return false;
        }
        std::thread::sleep(Duration::from_millis(700));
    }
    false
}

/// Диалог «Сохранить черновик?»: сохраняем черновик и выходим из редактора.
fn save_draft(
    nodes: &[crate::escape::Node],
    package: &str,
) -> Option<crate::scenario::Selector> {
    const SAVE: &[&str] = &[
        "сохранить черновик",
        "сохранить в черновики",
        "save draft",
        "save to drafts",
        "guardar borrador",
        "guardar en borradores",
    ];
    let dialog = has_label(nodes, package, |label| SAVE.iter().any(|word| label.contains(word)));
    if !dialog {
        return None;
    }
    button_with_label(nodes, package, |label| SAVE.contains(&label))
}

/// Диалог «Сохранить черновик?»: «Да» — не сохранять и выйти из редактора.
/// Так удаляется только свой тестовый ролик.
fn discard_dialog(
    nodes: &[crate::escape::Node],
    package: &str,
) -> Option<crate::scenario::Selector> {
    let dialog = has_label(nodes, package, |label| {
        ["сохранить черновик", "save draft", "guardar borrador"]
            .iter()
            .any(|word| label.contains(word))
    });
    if !dialog {
        return None;
    }
    button_with_label(nodes, package, |label| {
        ["да", "yes", "sí", "si"].contains(&label)
    })
}

/// Перед маршрутом, который начинается с открытия приложения, редактор должен
/// быть закрыт. Чужой черновик не удаляется: его сохраняют и выходят. Свой
/// тестовый ролик удаляет leave_editor, когда он опознан по подписи.
pub(crate) fn leave_editor_before_route(
    package: &str,
    ours: bool,
    mut send: impl FnMut(&str) -> Result<String>,
    mut log: impl FnMut(&str),
) -> bool {
    let mut previous = String::new();
    let mut stuck = 0;
    let mut announced = false;
    for _ in 0..EDITOR_LEAVE_ATTEMPTS {
        let nodes: Vec<crate::escape::Node> =
            serde_json::from_str(&send("tree").unwrap_or_default()).unwrap_or_default();
        if !nodes.iter().any(|node| node.package == package) || home_tab(&nodes) {
            return true;
        }
        if !announced {
            announced = true;
            log(if ours {
                "В приложении остался тестовый ролик • выхожу из редактора"
            } else {
                "В приложении открыт редактор с прошлой работы • выхожу, не удаляя черновик"
            });
        }
        let current = editor_signature(&nodes, package);
        stuck = if current == previous { stuck + 1 } else { 0 };
        if stuck >= EDITOR_LEAVE_STUCK {
            return false;
        }
        previous = current;
        let choice = upload_error(&nodes, package)
            .or_else(|| {
                if ours {
                    discard_draft(&nodes, package).or_else(|| discard_dialog(&nodes, package))
                } else {
                    save_draft(&nodes, package)
                }
            })
            .or_else(|| if ours { abort_upload(&nodes, package) } else { None })
            .or_else(|| close_button(&nodes, package))
            .or_else(|| leave_button(&nodes, package));
        if let Some(selector) = choice {
            if !press_node(&nodes, &selector, &mut send) {
                return false;
            }
            std::thread::sleep(Duration::from_millis(900));
            continue;
        }
        if send("back").is_err() {
            return false;
        }
        std::thread::sleep(Duration::from_millis(700));
    }
    false
}
/// Самый свежий ролик галереи TikTok: переданный на телефон ролик встаёт
/// первым в сетку. Старые ролики похожей длительности не мешают выбору —
/// иначе после нескольких публикаций галерея перестаёт проходить проверку.
/// Возвращает границы ячейки: одинаковые подписи длительности у разных
/// роликов делают выбор по селектору неоднозначным.
fn tiktok_first_video(cover: &str, duration: f64) -> Result<Option<[i64; 4]>> {
    const TIKTOK: &str = "com.zhiliaoapp.musically";
    let tree: serde_json::Value = serde_json::from_str(cover)?;
    if tree["package"] != TIKTOK {
        return Ok(None);
    }
    let nodes = tree["nodes"].as_array().cloned().unwrap_or_default();
    let bounds = |node: &serde_json::Value| -> Option<[i64; 4]> {
        let list = node["bounds"].as_array()?;
        if list.len() != 4 {
            return None;
        }
        Some([
            list[0].as_i64()?,
            list[1].as_i64()?,
            list[2].as_i64()?,
            list[3].as_i64()?,
        ])
    };
    let newest = nodes.iter().find_map(|node| {
        let id = node["id"].as_str()?;
        let label = node["text"].as_str()?;
        if !matches!(id.rsplit('/').next()?, "gtc" | "dp3" | "gs5") {
            return None;
        }
        let (minutes, seconds) = label.split_once(':')?;
        let minutes = minutes.parse::<u32>().ok()?;
        let seconds = seconds.parse::<u32>().ok()?;
        if seconds >= 60 {
            return None;
        }
        Some((bounds(node)?, f64::from(minutes) * 60. + f64::from(seconds)))
    });
    let Some((badge, seconds)) = newest else {
        return Ok(None);
    };
    if (seconds - duration).abs() >= 1. {
        return Ok(None);
    }
    let center = [(badge[0] + badge[2]) / 2, (badge[1] + badge[3]) / 2];
    Ok(nodes
        .iter()
        .filter(|node| node["image"] == true)
        .filter_map(|node| bounds(node))
        .filter(|cell| {
            cell[0] <= center[0] && cell[2] >= center[0] && cell[1] <= center[1] && cell[3] >= center[1]
        })
        .min_by_key(|cell| (cell[2] - cell[0]) * (cell[3] - cell[1])))
}
#[derive(Default)]
pub struct SessionHealth {
    pub last_reply: Option<Instant>,
    pub last_round_trip: Option<Duration>,
    pub answered: u64,
    pub missed: u64,
    pub recoveries: u64,
    pub lost_at: Option<Instant>,
}

fn select_tiktok_video(
    duration: f64,
    blocked: serde_json::Value,
    mut send: impl FnMut(&str) -> Result<String>,
) -> Result<String> {
    let cell = tiktok_first_video(&send("cover_tree")?, duration)?
        .ok_or("Свежий ролик TikTok не совпал по длительности")?;
    send(&format!(
        "cover_choose {}",
        serde_json::json!({"package":"com.zhiliaoapp.musically","bounds":cell,"blocked":blocked})
    ))
}

/// Самый свежий ролик галереи Instagram: имя файла в дереве не видно, поэтому
/// берём первую ячейку видео и сверяем её длительность с переданным роликом.
fn instagram_first_video(cover: &str, duration: f64) -> Result<Option<[i64; 4]>> {
    const INSTAGRAM: &str = "com.instagram.android";
    let tree: serde_json::Value = serde_json::from_str(cover)?;
    if tree["package"] != INSTAGRAM {
        return Ok(None);
    }
    let nodes = tree["nodes"].as_array().cloned().unwrap_or_default();
    let bounds = |node: &serde_json::Value| -> Option<[i64; 4]> {
        let list = node["bounds"].as_array()?;
        if list.len() != 4 {
            return None;
        }
        Some([
            list[0].as_i64()?,
            list[1].as_i64()?,
            list[2].as_i64()?,
            list[3].as_i64()?,
        ])
    };
    let id_of = |node: &serde_json::Value| {
        node["id"]
            .as_str()
            .and_then(|id| id.rsplit('/').next())
            .unwrap_or_default()
            .to_owned()
    };
    let mut cells: Vec<[i64; 4]> = nodes
        .iter()
        .filter(|node| id_of(node) == "gallery_grid_item_thumbnail")
        .filter(|node| {
            node["description"].as_str().is_some_and(|text| {
                let low = text.to_lowercase();
                low.contains("видео") || low.contains("video")
            })
        })
        .filter_map(|node| bounds(node))
        .collect();
    cells.sort_by_key(|cell| (cell[1], cell[0]));
    for cell in cells {
        let label = nodes
            .iter()
            .filter(|node| id_of(node) == "gallery_grid_item_label")
            .filter_map(|node| Some((bounds(node)?, node["text"].as_str()?.to_owned())))
            .find(|(b, _)| b[0] >= cell[0] && b[2] <= cell[2] && b[1] >= cell[1] && b[3] <= cell[3]);
        let Some((_, text)) = label else {
            continue;
        };
        let Some((minutes, seconds)) = text.split_once(':') else {
            continue;
        };
        let (Ok(minutes), Ok(seconds)) = (minutes.parse::<u32>(), seconds.parse::<u32>()) else {
            continue;
        };
        if seconds >= 60 {
            continue;
        }
        let total = f64::from(minutes) * 60. + f64::from(seconds);
        if (total - duration).abs() < 1. {
            return Ok(Some(cell));
        }
    }
    Ok(None)
}

fn select_instagram_video(
    duration: f64,
    blocked: serde_json::Value,
    mut send: impl FnMut(&str) -> Result<String>,
) -> Result<String> {
    let cell = instagram_first_video(&send("cover_tree")?, duration)?
        .ok_or("Свежий ролик Instagram не совпал по длительности")?;
    send(&format!(
        "cover_choose {}",
        serde_json::json!({"package":"com.instagram.android","bounds":cell,"blocked":blocked})
    ))
}

impl SessionHealth {
    pub fn connected(&mut self, now: Instant) {
        if self.lost_at.take().is_some() {
            self.recoveries += 1;
            self.last_round_trip = None;
        }
        self.last_reply = Some(now);
    }

    pub fn lost(&mut self, now: Instant) {
        if self.last_reply.is_some() {
            self.lost_at.get_or_insert(now);
        }
    }

    pub fn ping(&mut self, latency: Option<Duration>, now: Instant) {
        if let Some(duration) = latency {
            self.answered += 1;
            self.last_reply = Some(now);
            self.last_round_trip = Some(duration);
        } else {
            self.missed += 1;
        }
    }
}

pub enum Event {
    Recovering,
    Heartbeat(Option<Duration>),
    Ready(String, Option<String>, Capabilities, bool),
    Control(ControlState),
    Diagnostic(String, String),
    UsbStandby(String),
    Progress(String),
    Job(usize, crate::jobs::Outcome, String),
    JobDeferred(usize),
    FeedReport(usize, crate::feed::Report),
    Analytics(usize, crate::analytics::Snapshot),
    Message(String),
    Screen(eframe::egui::ColorImage, Vec<u8>, bool),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ControlState {
    Ready,
    Waiting,
    Disabled,
    Unknown,
}

impl ControlState {
    pub fn status(self) -> &'static str {
        match self {
            Self::Ready => "На связи",
            Self::Waiting => "На связи · Android не запустил службу управления",
            Self::Disabled => "На связи · служба управления выключена",
            Self::Unknown => "На связи · служба управления недоступна",
        }
    }
}

struct Peer {
    session: u64,
    link: Link,
    model: String,
    identity: Option<String>,
    capabilities: Capabilities,
}

impl Peer {
    fn connect(link: Link, receipts: Option<&Store>) -> Result<Self> {
        static NEXT_SESSION: AtomicU64 = AtomicU64::new(1);
        let model = link.ping()?;
        let identity = link.identity();
        let capabilities = link.capabilities();
        if let Some((id, receipts)) = identity
            .as_ref()
            .filter(|_| capabilities.receipts)
            .zip(receipts)
        {
            let _ = link.receipt_target.set((id.clone(), receipts.clone()));
        }
        Ok(Self {
            session: NEXT_SESSION.fetch_add(1, Ordering::Relaxed),
            link,
            model,
            identity,
            capabilities,
        })
    }

    fn announce(&self, tx: &Sender<Event>) {
        let _ = tx.send(Event::Ready(
            self.model.clone(),
            self.identity.clone(),
            self.capabilities,
            self.link.network_channel().is_some(),
        ));
    }

    fn check_control(&self, tx: &Sender<Event>) -> Result<bool> {
        if !self.capabilities.control_lifecycle {
            return Ok(true);
        }
        let state = match self.link.probe("control_status")?.as_str() {
            "ready" => ControlState::Ready,
            "waiting" => ControlState::Waiting,
            "disabled" => ControlState::Disabled,
            "unknown" => ControlState::Unknown,
            _ => return Err("Неизвестный ответ службы управления Android".into()),
        };
        let _ = tx.send(Event::Control(state));
        Ok(state == ControlState::Ready)
    }

    fn heartbeat(&self, tx: &Sender<Event>) -> Result<()> {
        let start = Instant::now();
        let reply = self.link.ping();
        let latency = reply.as_ref().ok().map(|_| start.elapsed());
        let _ = tx.send(Event::Heartbeat(latency));
        reply?;
        self.check_control(tx)?;
        Ok(())
    }
}

fn accept_reconnection(expected: Option<&str>, observed: Option<&str>) -> bool {
    expected.is_none() || expected == observed
}

fn defer_pending(command: &str, tx: &Sender<Event>) {
    if let Some(raw) = command.strip_prefix("job-json ") {
        if let Ok(request) = serde_json::from_str::<crate::jobs::Run>(raw) {
            let _ = tx.send(Event::JobDeferred(request.id));
        }
    }
}
pub fn worker(
    p: Phone,
    rx: Receiver<String>,
    tx: Sender<Event>,
    generation: Arc<AtomicU64>,
    vision: crate::api::VisionSlot,
    network: Network,
) -> Result<()> {
    run_worker(
        p,
        rx,
        tx,
        generation,
        vision,
        network,
        Store::profile()?,
        open_usb,
    )
}

enum UsbProbe {
    Absent,
    Pending,
    SwitchFailed(String),
    Ready(Peer),
}

fn should_restore_accessory(phone: &Phone, restore: bool) -> bool {
    restore && phone.initial_idle && !phone.aoa
}

fn open_usb(port: &str, receipts: &Store, restore: bool) -> UsbProbe {
    let Some(phone) = scan()
        .unwrap_or_default()
        .into_iter()
        .find(|phone| phone.key == port)
    else {
        return UsbProbe::Absent;
    };
    if should_restore_accessory(&phone, restore) {
        return match phone.switch() {
            Ok(()) => UsbProbe::Pending,
            Err(error) => UsbProbe::SwitchFailed(error.to_string()),
        };
    }
    if !phone.aoa {
        return UsbProbe::Pending;
    }
    match phone.open_usb_with(|link| Peer::connect(link, Some(receipts))) {
        Ok(peer) => UsbProbe::Ready(peer),
        Err(_) => UsbProbe::Pending,
    }
}

fn run_worker(
    p: Phone,
    rx: Receiver<String>,
    tx: Sender<Event>,
    generation: Arc<AtomicU64>,
    vision: crate::api::VisionSlot,
    network: Network,
    receipts: Store,
    open_usb: impl Fn(&str, &Store, bool) -> UsbProbe + Clone + Send + 'static,
) -> Result<()> {
    if !p.aoa && p.paired.is_none() {
        p.switch()?;
        tx.send(Event::Message(
            "AOA включён • разрешите сеанс на телефоне".into(),
        ))
        .ok();
        return Ok(());
    }

    let mut expected = p.paired.clone();
    let mut usb = None::<Peer>;
    let mut ws = None::<Peer>;
    let mut last_session = None;
    let mut network_probe: Option<(Arc<Channel>, Receiver<Option<Peer>>)> = None;
    let mut next_usb = Instant::now();
    let mut probing: Option<Receiver<UsbProbe>> = None;
    let mut retry_switch = Instant::now();
    let mut heartbeat_at = Instant::now() + Duration::from_secs(4);
    let mut missing_since = None::<Instant>;

    loop {
        if ws.as_ref().is_some_and(|peer| {
            peer.link
                .network_channel()
                .is_some_and(|channel| !channel.alive())
        }) {
            ws = None;
        }
        if let Some(result) = network_probe.as_ref().and_then(|(channel, pending)| {
            if !channel.alive() {
                return Some(None);
            }
            match pending.try_recv() {
                Ok(peer) => Some(peer),
                Err(std::sync::mpsc::TryRecvError::Disconnected) => Some(None),
                Err(std::sync::mpsc::TryRecvError::Empty) => None,
            }
        }) {
            if let Some((channel, _)) = network_probe.take() {
                if result.is_none() {
                    channel.close();
                }
            }
            ws = result;
        }
        if ws.is_none() && network_probe.is_none() {
            if let Some((id, channel)) = expected
                .as_deref()
                .filter(|id| network.paired_port(id).as_deref() == Some(p.key.as_str()))
                .and_then(|id| network.channel(id).map(|channel| (id.to_owned(), channel)))
            {
                let (probe_tx, probe_rx) = std::sync::mpsc::channel();
                let candidate = channel.clone();
                let receipts = receipts.clone();
                std::thread::Builder::new()
                    .name("PhoneHub network probe".into())
                    .spawn(move || {
                        let peer = Peer::connect(
                            Link::new(Transport::Network(candidate)),
                            Some(&receipts),
                        )
                        .ok()
                        .filter(|peer| peer.identity.as_deref() == Some(id.as_str()));
                        let _ = probe_tx.send(peer);
                    })?;
                network_probe = Some((channel, probe_rx));
            }
        }
        if let Some(result) = probing
            .as_ref()
            .and_then(|pending| match pending.try_recv() {
                Ok(probe) => Some(probe),
                Err(std::sync::mpsc::TryRecvError::Disconnected) => Some(UsbProbe::Pending),
                Err(std::sync::mpsc::TryRecvError::Empty) => None,
            })
        {
            probing = None;
            if !matches!(result, UsbProbe::Absent) {
                missing_since = None;
            } else if p.paired.is_none()
                && ws.is_none()
                && missing_since.get_or_insert_with(Instant::now).elapsed()
                    >= Duration::from_secs(30)
            {
                return Err("Интерфейс AOA исчез с USB-порта".into());
            }
            if let UsbProbe::SwitchFailed(ref error) = result {
                retry_switch = Instant::now() + Duration::from_secs(30);
                let _ = tx.send(Event::UsbStandby(error.clone()));
            }
            if let UsbProbe::Ready(peer) = result {
                if peer
                    .identity
                    .as_deref()
                    .and_then(|id| network.paired_port(id))
                    .is_some_and(|port| port != p.key)
                {
                    return Err(
                        "Телефон использует другой USB-порт. Снимите его старую сетевую привязку."
                            .into(),
                    );
                }
                if accept_reconnection(expected.as_deref(), peer.identity.as_deref()) {
                    if expected.is_none() {
                        expected.clone_from(&peer.identity);
                    }
                    let _ = tx.send(Event::UsbStandby("USB AOA готов".into()));
                    usb = Some(peer);
                } else if ws.is_none() && peer.identity.is_some() {
                    return Err("На USB-порту ответил другой телефон. Проверьте привязку.".into());
                }
            }
        }
        if usb.is_none() && probing.is_none() && Instant::now() >= next_usb {
            next_usb = Instant::now() + Duration::from_secs(3);
            let (probe_tx, probe_rx) = std::sync::mpsc::channel();
            let port = p.key.clone();
            let restore = Instant::now() >= retry_switch
                && expected
                    .as_deref()
                    .is_some_and(|id| network.paired_port(id).as_deref() == Some(port.as_str()));
            let open_usb = open_usb.clone();
            let receipts = receipts.clone();
            std::thread::Builder::new()
                .name("PhoneHub USB probe".into())
                .spawn(move || {
                    let _ = probe_tx.send(open_usb(&port, &receipts, restore));
                })?;
            probing = Some(probe_rx);
        }
        let preferred = ws
            .as_ref()
            .map(|peer| (true, peer))
            .or(usb.as_ref().map(|peer| (false, peer)));
        let selected = preferred.map(|(_, peer)| peer.session);
        if last_session != selected {
            if let Some((_, peer)) = preferred {
                peer.announce(&tx);
                let _ = peer.check_control(&tx);
                if let Ok(count) = peer.link.reconcile_commands() {
                    if count > 0 {
                        let _ = tx.send(Event::Message(format!(
                            "Подтверждения с телефона восстановлены · {count}"
                        )));
                    }
                }
            } else {
                let _ = tx.send(Event::Recovering);
            }
            last_session = selected;
        }
        let cmd = match rx.recv_timeout(Duration::from_millis(300)) {
            Ok(cmd) => cmd,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                if Instant::now() >= heartbeat_at {
                    heartbeat_at = Instant::now() + Duration::from_secs(4);
                    if let Some(peer) = &ws {
                        if peer.heartbeat(&tx).is_err() {
                            if let Some(channel) = peer.link.network_channel() {
                                channel.close();
                            }
                            ws = None;
                        }
                        // If the network is in use, also keep the USB connection ready.
                        if usb.as_ref().is_some_and(|peer| {
                            peer.link.ping_with(Duration::from_secs(1)).is_err()
                        }) {
                            usb = None;
                            let _ = tx.send(Event::UsbStandby("USB AOA не отвечает".into()));
                        }
                    } else if usb
                        .as_ref()
                        .is_some_and(|peer| peer.heartbeat(&tx).is_err())
                    {
                        usb = None;
                        let _ = tx.send(Event::UsbStandby("USB AOA не отвечает".into()));
                    }
                }
                continue;
            }
        };
        let Some((via_network, peer)) = preferred else {
            defer_pending(&cmd, &tx);
            continue;
        };
        let response = if cmd == "pair-network" {
            let result: Result<String> = usb
                .as_ref()
                .ok_or_else(|| {
                    Box::<dyn std::error::Error>::from("Для привязки нужен рабочий USB-сеанс")
                })
                .and_then(|peer| {
                    let id = peer
                        .identity
                        .as_deref()
                        .ok_or("Телефон не подтвердил идентификатор")?;
                    let features = peer.link.probe("features")?;
                    if !features.split(',').any(|feature| feature == "wss_v1") {
                        return Err("Для подключения по сети нужен APK 0.16".into());
                    }
                    let data = network.pairing(id, &p.key)?;
                    peer.link
                        .command(&format!("network_setup {data}"))
                        .map_err(|_| "Телефон не подтвердил сохранение привязки".into())
                });
            match result {
                Ok(message) => {
                    let _ = tx.send(Event::Message(message));
                }
                Err(error) => {
                    let _ = tx.send(Event::Message(format!("Ошибка привязки • {error}")));
                }
            }
            continue;
        } else if let Some(raw) = cmd.strip_prefix("job-json ") {
            let request: crate::jobs::Run = serde_json::from_str(raw)?;
            match peer.check_control(&tx) {
                Ok(true) => {
                    let cancelled = || generation.load(Ordering::Acquire) != request.generation;
                    let (outcome, result) = peer.link.attempt_job(&request, &tx, &vision, cancelled);
                    let detail = result
                        .as_ref()
                        .map(String::clone)
                        .unwrap_or_else(|error| error.to_string());
                    let _ = tx.send(Event::Job(request.id, outcome, detail));
                    result
                }
                Ok(false) => {
                    let _ = tx.send(Event::JobDeferred(request.id));
                    continue;
                }
                Err(error) => {
                    let _ = tx.send(Event::JobDeferred(request.id));
                    Err(error)
                }
            }
        } else {
            peer.link.execute(&cmd, &tx)
        };

        match response {
            Ok(text) => {
                let _ = tx.send(Event::Message(text));
            }
            Err(error) => {
                let _ = tx.send(Event::Message(format!("Ошибка команды • {error}")));
                if peer.heartbeat(&tx).is_err() {
                    if via_network {
                        if let Some(channel) = peer.link.network_channel() {
                            channel.close();
                        }
                        ws = None;
                    } else {
                        usb = None;
                        let _ = tx.send(Event::UsbStandby("USB AOA не отвечает".into()));
                    }
                }
            }
        }
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn frame_wait_ends_with_the_budget() {
        use std::sync::mpsc;
        use std::time::{Duration, Instant};
        let started = Instant::now();
        let (_sender, receiver) = mpsc::channel::<u8>();
        assert!(super::wait_within(&receiver, started + Duration::from_millis(60), &|| false).is_none());
        assert!(started.elapsed() < Duration::from_secs(5));
        let (sender, receiver) = mpsc::channel::<u8>();
        sender.send(7).unwrap();
        assert_eq!(
            super::wait_within(&receiver, started + Duration::from_secs(5), &|| false),
            Some(7)
        );
        let (_sender, receiver) = mpsc::channel::<u8>();
        assert!(super::wait_within(&receiver, started + Duration::from_secs(5), &|| true).is_none());
    }

    #[test]
    fn backup_check_requires_the_target_app_and_rejects_an_existing_editor() {
        const PACKAGE: &str = "com.zhiliaoapp.musically";
        let nodes: Vec<crate::escape::Node> = serde_json::from_value(serde_json::json!([
            {"package":PACKAGE,"id":"com.zhiliaoapp.musically:id/qve","text":"Все"}
        ])).unwrap();
        assert!(super::check_backup_screen(PACKAGE, &nodes, &[]));
        assert!(!super::check_backup_screen("com.instagram.android", &nodes, &[]));
        let editor: Vec<crate::escape::Node> = serde_json::from_value(serde_json::json!([
            {"package":PACKAGE,"id":"com.zhiliaoapp.musically:id/dzp","clickable":true}
        ])).unwrap();
        assert!(!super::check_backup_screen(PACKAGE, &editor, &[]));
    }

    #[test]
    fn a_confirmed_winusb_connection_does_not_open_libusb() {
        let model = super::try_usb_paths(|| Ok("Redmi"), || panic!("Лишнее подключение"));
        assert_eq!(model.unwrap(), "Redmi");
    }

    mod network_failover {
        include!("network_failover_test.rs");
    }

    mod tiktok_route {
        include!("tiktok_route_test.rs");
    }

    #[test]
    fn tiktok_takes_the_newest_clip_when_its_duration_matches() {
        let cover = |badges: &[&str]| {
            let mut nodes = Vec::new();
            for (index, text) in badges.iter().enumerate() {
                let left = 40 + index as i64 * 360;
                nodes.push(serde_json::json!({
                    "package": "com.zhiliaoapp.musically",
                    "id": "com.zhiliaoapp.musically:id/dp3",
                    "text": text,
                    "bounds": [left + 200, 800, left + 320, 860],
                    "image": false
                }));
                nodes.push(serde_json::json!({
                    "package": "com.zhiliaoapp.musically",
                    "id": "com.zhiliaoapp.musically:id/thumb",
                    "text": "",
                    "bounds": [left, 500, left + 340, 900],
                    "image": true
                }));
            }
            serde_json::json!({"package": "com.zhiliaoapp.musically", "nodes": nodes}).to_string()
        };
        let chosen = super::tiktok_first_video(&cover(&["00:08", "00:05"]), 8.0)
            .unwrap()
            .unwrap();
        assert_eq!(chosen, [40, 500, 380, 900]);
        assert!(
            super::tiktok_first_video(&cover(&["00:08", "00:05"]), 5.0)
                .unwrap()
                .is_none(),
            "чужой ролик не подходит, даже если он один такой в галерее"
        );
        let chosen = super::tiktok_first_video(&cover(&["00:07", "00:08", "00:08"]), 7.24)
            .unwrap()
            .unwrap();
        assert_eq!(chosen, [40, 500, 380, 900]);
        assert!(
            super::tiktok_first_video(&cover(&["00:05", "00:07"]), 7.24)
                .unwrap()
                .is_none(),
            "свежий ролик не совпал — более старый брать нельзя"
        );
    }

    #[test]
    fn leave_editor_before_route_saves_a_foreign_draft() {
        let package = "com.google.android.youtube";
        let dialog = serde_json::json!([
            {"package": package, "text": "Сохранить черновик?", "clickable": false},
            {"package": package, "text": "Да", "clickable": true},
            {"package": package, "text": "Сохранить черновик", "clickable": true}
        ])
        .to_string();
        let home = serde_json::json!([
            {"package": package, "text": "Главная", "clickable": true}
        ])
        .to_string();
        let stage = std::cell::Cell::new(0);
        let clicks = std::cell::RefCell::new(Vec::new());
        let send = |cmd: &str| -> super::Result<String> {
            if cmd == "tree" {
                return Ok(if stage.get() == 0 {
                    dialog.clone()
                } else {
                    home.clone()
                });
            }
            if let Some(payload) = cmd.strip_prefix("click ") {
                clicks.borrow_mut().push(payload.to_owned());
                stage.set(1);
                return Ok("OK".into());
            }
            Err(format!("unexpected {cmd}").into())
        };
        assert!(super::leave_editor_before_route(package, false, send, |_| {}));
        assert_eq!(clicks.borrow().len(), 1);
        assert!(clicks.borrow()[0].contains("Сохранить черновик"));
        assert!(!clicks.borrow()[0].contains("\"Да\""));
    }
    #[test]
    fn leave_editor_before_route_discards_our_own_draft() {
        let package = "com.google.android.youtube";
        let dialog = serde_json::json!([
            {"package": package, "text": "Сохранить черновик?", "clickable": false},
            {"package": package, "text": "Да", "clickable": true},
            {"package": package, "text": "Сохранить черновик", "clickable": true}
        ])
        .to_string();
        let home = serde_json::json!([
            {"package": package, "text": "Главная", "clickable": true}
        ])
        .to_string();
        let stage = std::cell::Cell::new(0);
        let clicks = std::cell::RefCell::new(Vec::new());
        let send = |cmd: &str| -> super::Result<String> {
            if cmd == "tree" {
                return Ok(if stage.get() == 0 {
                    dialog.clone()
                } else {
                    home.clone()
                });
            }
            if let Some(payload) = cmd.strip_prefix("click ") {
                clicks.borrow_mut().push(payload.to_owned());
                stage.set(1);
                return Ok("OK".into());
            }
            Err(format!("unexpected {cmd}").into())
        };
        assert!(super::leave_editor_before_route(package, true, send, |_| {}));
        assert_eq!(clicks.borrow().len(), 1);
        assert!(clicks.borrow()[0].contains("\"Да\""));
    }
    #[test]
    fn leave_editor_presses_back_until_the_home_tab_or_another_app() {
        let screens = std::cell::RefCell::new(vec![
            serde_json::json!([{"package":"com.zhiliaoapp.musically","id":"com.zhiliaoapp.musically:id/caption_edit","text":"Описание"}]),
            serde_json::json!([{"package":"com.zhiliaoapp.musically","id":"com.zhiliaoapp.musically:id/jkn","text":"Далее"}]),
            serde_json::json!([{"package":"com.zhiliaoapp.musically","id":"com.zhiliaoapp.musically:id/ipy","description":"Главная","clickable":true}]),
        ]);
        let backs = std::cell::Cell::new(0);
        let closed = super::leave_editor("com.zhiliaoapp.musically", |cmd| {
            if cmd == "back" {
                backs.set(backs.get() + 1);
                return Ok("OK".into());
            }
            Ok(screens.borrow_mut().remove(0).to_string())
        });
        assert!(closed);
        assert_eq!(backs.get(), 2);
        assert!(super::leave_editor("com.zhiliaoapp.musically", |_| {
            Ok(serde_json::json!([{"package":"com.miui.home","id":"","text":""}]).to_string())
        }));
    }

    #[test]
    fn leave_editor_discards_the_draft_from_the_back_menu() {
        let screens = std::cell::RefCell::new(vec![
            serde_json::json!([
                {"package":"com.zhiliaoapp.musically","text":"Удалить"},
                {"package":"com.zhiliaoapp.musically","text":"Сохранить в черновики"},
                {"package":"com.zhiliaoapp.musically","description":"Назад","clickable":true}
            ]),
            serde_json::json!([
                {"package":"com.zhiliaoapp.musically","text":"Далее (1)","clickable":true},
                {"package":"com.zhiliaoapp.musically","text":"Закрыть","clickable":true}
            ]),
            serde_json::json!([{"package":"com.zhiliaoapp.musically","description":"Главная","clickable":true}]),
        ]);
        let commands = std::cell::RefCell::new(Vec::<String>::new());
        let closed = super::leave_editor("com.zhiliaoapp.musically", |cmd| {
            if cmd == "tree" {
                return Ok(screens.borrow_mut().remove(0).to_string());
            }
            commands.borrow_mut().push(cmd.to_owned());
            Ok("OK".into())
        });
        assert!(closed);
        // Пункт меню без признака нажимаемости жмём по координатам: действие
        // доступности на нём только закрывает меню.
        assert_eq!(
            *commands.borrow(),
            [
                "tap_node {\"package\":\"com.zhiliaoapp.musically\",\"text\":\"Удалить\"}",
                "click {\"package\":\"com.zhiliaoapp.musically\",\"text\":\"Закрыть\"}"
            ]
        );
        // Кнопка «Удалить звук» без меню черновика черновиком не считается.
        let sound = serde_json::json!([
            {"package":"com.zhiliaoapp.musically","description":"Удалить звук","clickable":true}
        ]);
        assert!(super::discard_draft(
            &serde_json::from_str::<Vec<crate::escape::Node>>(&sound.to_string()).unwrap(),
            "com.zhiliaoapp.musically"
        )
        .is_none());
    }

#[test]
    fn leave_editor_aborts_the_upload_dialogs_and_closes_the_gallery() {
        let page = serde_json::json!([
            {"package":"com.google.android.youtube","text":"Добавьте информацию"},
            {"package":"com.google.android.youtube","id":"com.google.android.youtube:id/shorts_post_bottom_button","text":"Далее","clickable":true}
        ]);
        let abort = serde_json::json!([
            {"package":"com.google.android.youtube","text":"Прервать загрузку?"},
            {"package":"com.google.android.youtube","text":"Отмена","clickable":true},
            {"package":"com.google.android.youtube","text":"Прервать","clickable":true}
        ]);
        let failed = serde_json::json!([
            {"package":"com.google.android.youtube","text":"Не удалось загрузить последнюю версию"},
            {"package":"com.google.android.youtube","text":"ОК","clickable":true}
        ]);
        let editor = serde_json::json!([
            {"package":"com.google.android.youtube","id":"com.google.android.youtube:id/shorts_edit_back","description":"Выйти из редактора","clickable":true},
            {"package":"com.google.android.youtube","id":"com.google.android.youtube:id/shorts_post_bottom_button","text":"Далее","clickable":true}
        ]);
        let gallery = serde_json::json!([
            {"package":"com.google.android.youtube","text":"Загрузить из галереи"},
            {"package":"com.google.android.youtube","id":"com.google.android.youtube:id/gallery_header_close_button","description":"Закрыть","clickable":true}
        ]);
        let camera = serde_json::json!([
            {"package":"com.google.android.youtube","id":"com.google.android.youtube:id/unified_permissions_close_button","description":"Закрыть","clickable":true}
        ]);
        let screens = std::cell::RefCell::new(vec![
            page,
            abort.clone(),
            failed.clone(),
            editor,
            abort,
            failed,
            gallery,
            camera,
            serde_json::json!([{"package":"com.miui.home","id":"","text":""}]),
        ]);
        let commands = std::cell::RefCell::new(Vec::<String>::new());
        let closed = super::leave_editor("com.google.android.youtube", |cmd| {
            if cmd == "tree" {
                return Ok(screens.borrow_mut().remove(0).to_string());
            }
            commands.borrow_mut().push(cmd.to_owned());
            Ok("OK".into())
        });
        assert!(closed);
        assert_eq!(
            *commands.borrow(),
            [
                "back",
                "click {\"package\":\"com.google.android.youtube\",\"text\":\"Прервать\"}",
                "click {\"package\":\"com.google.android.youtube\",\"text\":\"ОК\"}",
                "back",
                "click {\"package\":\"com.google.android.youtube\",\"text\":\"Прервать\"}",
                "click {\"package\":\"com.google.android.youtube\",\"text\":\"ОК\"}",
                "click {\"package\":\"com.google.android.youtube\",\"description\":\"Закрыть\"}",
                "click {\"package\":\"com.google.android.youtube\",\"description\":\"Закрыть\"}"
            ]
        );
        // Заголовок диалога начинается с того же слова, что и кнопка: нажимается
        // кнопка, а не заголовок.
        let title_only = serde_json::json!([
            {"package":"com.google.android.youtube","text":"Прервать загрузку?"},
            {"package":"com.google.android.youtube","text":"Отмена","clickable":true}
        ]);
        let nodes: Vec<crate::escape::Node> = serde_json::from_str(&title_only.to_string()).unwrap();
        assert!(super::abort_upload(&nodes, "com.google.android.youtube").is_none());
        // Окно без слов про загрузку «ОК» не нажимается.
        let other = serde_json::json!([
            {"package":"com.google.android.youtube","text":"Не удалось сохранить изменения"},
            {"package":"com.google.android.youtube","text":"ОК","clickable":true}
        ]);
        let nodes: Vec<crate::escape::Node> = serde_json::from_str(&other.to_string()).unwrap();
        assert!(super::upload_error(&nodes, "com.google.android.youtube").is_none());
    }

#[test]
    fn leave_editor_starts_over_from_the_instagram_draft_sheet() {
        let editor = serde_json::json!([
            {"package":"com.instagram.android","text":"Reels","clickable":true},
            {"package":"com.instagram.android","id":"com.instagram.android:id/next_button","text":"Далее","clickable":true}
        ]);
        let sheet = serde_json::json!([
            {"package":"com.instagram.android","id":"com.instagram.android:id/action_sheet_header_text_view","text":"Сохранить черновик?"},
            {"package":"com.instagram.android","id":"com.instagram.android:id/action_sheet_subheader_text_view","text":"Если вы выйдете сейчас, этот черновик будет потерян."},
            {"package":"com.instagram.android","id":"com.instagram.android:id/action_sheet_row_text_view","text":"Начать сначала","clickable":true},
            {"package":"com.instagram.android","id":"com.instagram.android:id/action_sheet_row_text_view","text":"Сохранить черновик","clickable":true},
            {"package":"com.instagram.android","id":"com.instagram.android:id/action_sheet_row_text_view","text":"Продолжить редактирование","clickable":true}
        ]);
        let gallery = serde_json::json!([
            {"package":"com.instagram.android","id":"com.instagram.android:id/gallery_title_text","text":"Новое видео Reels"},
            {"package":"com.instagram.android","id":"com.instagram.android:id/gallery_cancel_button","description":"Вернуться на главный экран","clickable":true},
            {"package":"com.instagram.android","id":"com.instagram.android:id/button_name","text":"Черновики · 8"}
        ]);
        let feed = serde_json::json!([
            {"package":"com.instagram.android","id":"com.instagram.android:id/feed_tab","description":"Дом","clickable":true},
            {"package":"com.instagram.android","id":"com.instagram.android:id/title_logo","description":"Главная лента Instagram"}
        ]);
        let screens = std::cell::RefCell::new(vec![editor, sheet, gallery, feed]);
        let commands = std::cell::RefCell::new(Vec::<String>::new());
        let closed = super::leave_editor("com.instagram.android", |cmd| {
            if cmd == "tree" {
                return Ok(screens.borrow_mut().remove(0).to_string());
            }
            commands.borrow_mut().push(cmd.to_owned());
            Ok("OK".into())
        });
        assert!(closed);
        assert_eq!(
            *commands.borrow(),
            [
                "back",
                "click {\"package\":\"com.instagram.android\",\"text\":\"Начать сначала\"}",
                "click {\"package\":\"com.instagram.android\",\"id\":\"com.instagram.android:id/gallery_cancel_button\",\"clickable\":true}"
            ]
        );
        // Кнопка с понятным идентификатором, но с подписью «Сохранить черновик»
        // на выходе не нажимается.
        let saving = serde_json::json!([
            {"package":"com.instagram.android","id":"com.instagram.android:id/save_cancel_button","text":"Сохранить черновик","clickable":true}
        ]);
        let nodes: Vec<crate::escape::Node> = serde_json::from_str(&saving.to_string()).unwrap();
        assert!(super::leave_button(&nodes, "com.instagram.android").is_none());
    }    #[test]
    fn recent_card_uses_unique_task_label_and_ignores_app_info() {
        let tree = serde_json::json!([
            {"package":"com.miui.home","id":"","description":"TikTok Lite,Откреплено","clickable":true},
            {"package":"com.miui.home","id":"com.miui.home:id/icon","description":"Открыть сведения о приложении TikTok","clickable":true},
            {"package":"com.miui.home","id":"","description":"TikTok,Откреплено","clickable":true},
            {"package":"com.miui.home","id":"","description":"TikTok,Закреплено","clickable":false}
        ]);
        let card = super::recent_card(&tree.to_string(), "TikTok")
            .unwrap()
            .unwrap();
        assert_eq!(card["description"], "TikTok,Откреплено");
        let mut duplicate = tree.as_array().unwrap().clone();
        duplicate.push(duplicate[2].clone());
        assert!(
            super::recent_card(&serde_json::to_string(&duplicate).unwrap(), "TikTok")
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn restores_paired_usb_only_from_charge_only_mode() {
        let mut phone = super::Phone {
            key: "port".into(),
            aoa: false,
            initial_idle: false,
            device: None,
            paired: None,
        };
        assert!(!super::should_restore_accessory(&phone, true));
        phone.initial_idle = true;
        assert!(!super::should_restore_accessory(&phone, false));
        assert!(super::should_restore_accessory(&phone, true));
        phone.aoa = true;
        assert!(!super::should_restore_accessory(&phone, true));
    }

    #[test]
    fn reconnect_requires_the_previous_phone_when_identity_is_known() {
        assert!(super::accept_reconnection(Some("same"), Some("same")));
        assert!(!super::accept_reconnection(Some("same"), Some("other")));
        assert!(!super::accept_reconnection(Some("same"), None));
        assert!(super::accept_reconnection(None, Some("same")));
    }

    #[test]
    fn health_distinguishes_missed_ping_from_a_reconnected_session() {
        let start = super::Instant::now();
        let mut health = super::SessionHealth::default();
        health.lost(start);
        assert!(health.lost_at.is_none());
        health.connected(start);
        health.ping(None, start);
        assert_eq!(health.missed, 1);
        assert!(health.lost_at.is_none());
        health.lost(start);
        health.lost(start + super::Duration::from_secs(2));
        assert_eq!(health.lost_at, Some(start));
        health.connected(start + super::Duration::from_secs(3));
        assert_eq!(health.recoveries, 1);
        assert!(health.lost_at.is_none());
        health.ping(Some(super::Duration::from_millis(10)), start);
        assert_eq!(health.answered, 1);
        assert_eq!(
            health.last_round_trip,
            Some(super::Duration::from_millis(10))
        );
    }

    #[test]
    fn framing() {
        for n in 0..=16000 {
            let p = super::packet(68, &vec![1; n]);
            assert_eq!(p.len() % 2, 1);
            assert_eq!(u16::from_be_bytes([p[1], p[2]]) as usize, n);
            assert_eq!(&p[3..3 + n], vec![1; n]);
        }
    }
}
