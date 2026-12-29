use super::{scan, worker, Capabilities, Event, Phone, Result};
use crate::{jobs, network::Network, prefs};
use std::{
    net::SocketAddr,
    sync::{
        atomic::AtomicU64,
        mpsc::{self, Receiver, Sender},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};

const READY_TIMEOUT: Duration = Duration::from_secs(30);
const COMMAND_TIMEOUT: Duration = Duration::from_secs(18);
const APP_PACKAGE: &str = "io.phonehub.usb";

pub fn run(address: SocketAddr) -> Result<()> {
    prefs::open_profile()?;
    let mut phones = scan()?;
    if phones.len() != 1 {
        return Err("Для пилота подключите по USB ровно один тестовый Android".into());
    }
    let mut phone = phones.remove(0);
    if !phone.aoa {
        phone.switch()?;
        phone = scan()?
            .into_iter()
            .find(|candidate| candidate.aoa && candidate.key == phone.key)
            .ok_or("AOA-интерфейс исчез после переключения режима")?;
    }
    let network = Network::default();
    network.load()?;
    if let Some(previous) = network.address() {
        if previous != address {
            return Err("Адрес пилота отличается от сохранённой привязки PhoneHub".into());
        }
    }

    let pilot = Pilot::start(phone, network)?;
    let (model, identity, features) = pilot.ready(false)?;
    if !features.receipts {
        return Err(
            "Телефон не подтвердил журнал команд. Для пилота нужен APK 0.16 или новее".into(),
        );
    }
    let version = pilot.message("agent_version")?;
    println!("USB AOA: {model}, APK {version}");
    pilot.check_screen()?;

    pilot.network.start(address)?;
    if pilot.network.paired_port(&identity).is_none() {
        pilot.message("pair-network")?;
    } else {
        println!("WebSocket: использую сохранённое сопряжение");
    }
    let (_, online_id, _) = pilot.ready(true)?;
    if online_id != identity {
        return Err("Сетевой канал указал другой телефон".into());
    }
    println!("WebSocket: телефон подтвердил ту же установку APK");
    pilot.check_fixture(&identity, "Проверка WebSocket", 0)?;

    let interrupted = Instant::now();
    pilot.network.stop();
    let (_, fallback_id, _) = pilot.ready(false)?;
    if fallback_id != identity {
        return Err("USB после обрыва указал другой телефон".into());
    }
    println!("Переход WebSocket → USB AOA: {:.2?}", interrupted.elapsed());
    pilot.check_fixture(&identity, "Проверка USB AOA", 1)?;

    pilot.network.start(address)?;
    let (_, restored_id, _) = pilot.ready(true)?;
    if restored_id != identity || pilot.message("agent_version")? != version {
        return Err("После восстановления не совпала версия или установка APK".into());
    }
    println!("Возврат USB AOA → WebSocket подтверждён без нового сопряжения");
    Ok(())
}

struct Pilot {
    network: Network,
    input: Option<Sender<String>>,
    events: Receiver<Event>,
    worker: Option<thread::JoinHandle<()>>,
}

impl Pilot {
    fn start(phone: Phone, network: Network) -> Result<Self> {
        let (input, rx) = mpsc::channel();
        let (tx, events) = mpsc::channel();
        let worker_network = network.clone();
        let worker = thread::Builder::new()
            .name("PhoneHub hardware pilot".into())
            .spawn(move || {
                if let Err(error) = worker(
                    phone,
                    rx,
                    tx.clone(),
                    Arc::new(AtomicU64::new(0)),
                    Default::default(),
                    worker_network,
                ) {
                    let _ = tx.send(Event::Message(format!("Ошибка пилота · {error}")));
                }
            })?;
        Ok(Self {
            network,
            input: Some(input),
            events,
            worker: Some(worker),
        })
    }

    fn send(&self, command: impl Into<String>) -> Result<()> {
        self.input
            .as_ref()
            .ok_or("Пилот завершён")?
            .send(command.into())?;
        Ok(())
    }

    fn wait<T>(
        &self,
        description: &str,
        timeout: Duration,
        select: impl Fn(Event) -> Option<T>,
    ) -> Result<T> {
        let deadline = Instant::now() + timeout;
        loop {
            let time_left = deadline.saturating_duration_since(Instant::now());
            let event = self
                .events
                .recv_timeout(time_left)
                .map_err(|error| format!("{description} · {error}"))?;
            if let Event::Message(text) = &event {
                if text.starts_with("Ошибка") {
                    return Err(text.clone().into());
                }
            }
            if let Some(value) = select(event) {
                return Ok(value);
            }
        }
    }

    fn ready(&self, network: bool) -> Result<(String, String, Capabilities)> {
        let label = if network {
            "Нет ответа по WebSocket"
        } else {
            "Нет ответа по USB AOA"
        };
        self.wait(label, READY_TIMEOUT, |event| match event {
            Event::Ready(model, Some(id), capabilities, via_network) if via_network == network => {
                Some((model, id, capabilities))
            }
            _ => None,
        })
    }

    fn message(&self, command: &str) -> Result<String> {
        self.send(command)?;
        self.wait(command, COMMAND_TIMEOUT, |event| match event {
            Event::Message(text) if !text.starts_with("Подтверждения с телефона") => {
                Some(text)
            }
            _ => None,
        })
    }

    fn check_screen(&self) -> Result<()> {
        self.send("state")?;
        let state = self.wait(
            "Не получено состояние экрана",
            COMMAND_TIMEOUT,
            |event| match event {
                Event::Diagnostic(kind, raw) if kind == "state" => Some(raw),
                _ => None,
            },
        )?;
        let state: serde_json::Value = serde_json::from_str(&state)?;
        if state["screen"] != true || state["locked"] != false {
            return Err("Для проверки управления нужен включённый и разблокированный экран".into());
        }
        Ok(())
    }

    fn check_fixture(&self, phone: &str, label: &str, id: usize) -> Result<()> {
        self.check_screen()?;
        self.message("fixture")?;
        let request: jobs::Run = serde_json::from_value(serde_json::json!({
            "id":id, "generation":0,
            "job":{
                "phone":phone, "model":"Пилот", "path":"", "at":0,
                "status":"Running", "caption":label,
                "scenario": {
                    "name":"Локальный тест PhoneHub",
                    "steps":[
                        {"op":"wait_for","selector":{"package":APP_PACKAGE,"text":"Проверить ввод"}},
                        {"op":"fill_field","field":"caption","selectors":[{"package":APP_PACKAGE,"class_contains":"EditText"}]},
                        {"op":"click","selector":{"package":APP_PACKAGE,"text":"Проверить ввод"}},
                        {"op":"wait_for","selector":{"package":APP_PACKAGE,"text":format!("Результат: {label}")}}
                    ]
                }
            }
        }))?;
        self.send(format!("job-json {}", serde_json::to_string(&request)?))?;
        let (outcome, detail) = self.wait(
            "Не получен результат тестового сценария",
            READY_TIMEOUT,
            |event| match event {
                Event::Job(reply, outcome, detail) if reply == id => Some((outcome, detail)),
                _ => None,
            },
        )?;
        if outcome != jobs::Outcome::Done {
            return Err(detail.into());
        }
        self.send("shot")?;
        let (size, bytes) = self.wait(
            "Не получен тестовый скриншот",
            COMMAND_TIMEOUT,
            |event| match event {
                Event::Screen(image, bytes, false) => Some((image.size, bytes.len())),
                _ => None,
            },
        )?;
        println!(
            "{label}: ввод, нажатие, проверка надписи и JPEG {}×{} ({bytes} байт)",
            size[0], size[1]
        );
        Ok(())
    }
}

impl Drop for Pilot {
    fn drop(&mut self) {
        self.input.take();
        self.network.stop();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
