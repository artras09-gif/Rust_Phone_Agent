use crate::{
    mdm::{Action, Bindings, Client, Device},
    ui::Page,
    Hub, Status,
};
use eframe::egui;
use std::sync::mpsc::{self, Receiver, TryRecvError};

#[derive(Default)]
pub(crate) struct Panel {
    bindings: Option<Bindings>,
    token: String,
    devices: Vec<Device>,
    phone: Option<String>,
    followed: Option<String>,
    target: Option<String>,
    details: Option<Device>,
    confirmation: Option<(String, String)>,
    pending: Option<Receiver<Result<Output, String>>>,
    notice: String,
    expand: bool,
}

enum Output {
    Devices(Vec<Device>),
    Details(Device),
    Accepted {
        phone: String,
        label: String,
        action: Action,
    },
}

impl Panel {
    pub fn load(&mut self) {
        match Bindings::load() {
            Ok(bindings) => self.bindings = Some(bindings),
            Err(error) => self.notice = format!("Не удалось открыть привязки Intune · {error}"),
        }
    }

    fn client(&self) -> Result<Client, String> {
        if self.token.trim().is_empty() {
            Client::new(&std::env::var("PHONEHUB_INTUNE_ACCESS_TOKEN").unwrap_or_default())
        } else {
            Client::new(&self.token)
        }
    }

    fn start(&mut self, work: impl FnOnce(Client) -> Result<Output, String> + Send + 'static) {
        match self.client() {
            Ok(client) => self.submit(client, work),
            Err(error) => self.notice = error,
        }
    }

    fn submit(
        &mut self,
        client: Client,
        work: impl FnOnce(Client) -> Result<Output, String> + Send + 'static,
    ) {
        let (tx, rx) = mpsc::channel();
        match std::thread::Builder::new()
            .name("PhoneHub Intune".into())
            .spawn(move || {
                let _ = tx.send(work(client));
            }) {
            Ok(_) => {
                self.pending = Some(rx);
                self.notice = "Ожидаю ответ Intune…".into();
            }
            Err(_) => self.notice = "Не удалось запустить запрос Intune".into(),
        }
    }
}

impl Hub {
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn open_mdm(&mut self, phone: Option<String>) {
        self.mdm.phone = phone;
        self.mdm.target = None;
        self.mdm.details = None;
        self.mdm.confirmation = None;
        self.mdm.expand = true;
        self.page = Page::Settings;
    }

    pub(crate) fn poll_mdm(&mut self) {
        let Some(pending) = &self.mdm.pending else {
            return;
        };
        let result = match pending.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err("Запрос Intune прервался".into()),
        };
        self.mdm.pending = None;
        match result {
            Ok(Output::Devices(devices)) => {
                self.mdm.notice = format!("Корпоративных Android в Intune · {}", devices.len());
                self.mdm.devices = devices;
            }
            Ok(Output::Details(device)) => {
                self.mdm.notice = "Статус получен из Intune".into();
                self.mdm.details = Some(device);
            }
            Ok(Output::Accepted {
                phone,
                label,
                action,
            }) => {
                self.mdm.notice = format!("{} · Intune принял запрос для {label}", action.label());
                let port = self
                    .rows
                    .iter()
                    .find(|row| row.identity.as_deref() == Some(&phone))
                    .map_or_else(|| "Intune".into(), |row| row.phone.key.clone());
                self.log_notice("MDM", &port, &self.mdm.notice.clone());
            }
            Err(error) => self.mdm.notice = error,
        }
    }

    fn issue_mdm(&mut self, phone: &str, expected: &str, action: Action) {
        if self.mdm.pending.is_some()
            || self
                .jobs
                .iter()
                .any(|job| job.phone == phone && job.status == Status::Running)
        {
            self.mdm.notice = "Дождитесь завершения активного задания телефона".into();
            return;
        }
        let Some(binding) = self
            .mdm
            .bindings
            .as_ref()
            .and_then(|bindings| bindings.0.get(phone))
            .filter(|binding| binding.device == expected)
            .cloned()
        else {
            self.mdm.notice = "Привязка Intune изменилась".into();
            return;
        };
        let client = match self.mdm.client() {
            Ok(client) => client,
            Err(error) => {
                self.mdm.notice = error;
                return;
            }
        };
        if action == Action::Reboot {
            if let Err(error) = self.set_phone_pause(phone, true) {
                self.mdm.notice = format!("Не удалось приостановить очередь телефона · {error}");
                return;
            }
        }
        let phone = phone.to_owned();
        self.mdm.submit(client, move |client| {
            client.issue(&binding.device, action)?;
            Ok(Output::Accepted {
                phone,
                label: binding.phone_label,
                action,
            })
        });
    }

    pub(crate) fn mdm_settings(&mut self, ui: &mut egui::Ui, focused: Option<&str>) {
        let expand = std::mem::take(&mut self.mdm.expand);
        egui::CollapsingHeader::new("Обслуживание · Intune")
            .open(expand.then_some(true))
            .show(ui, |ui| self.mdm_controls(ui, focused));
    }

    fn mdm_controls(&mut self, ui: &mut egui::Ui, focused: Option<&str>) {
        let loading = self.mdm.pending.is_some();
        let mut phones = std::collections::BTreeMap::new();
        if let Some(bindings) = &self.mdm.bindings {
            for (phone, binding) in &bindings.0 {
                phones.insert(phone.clone(), binding.phone_label.clone());
            }
        }
        for row in &self.rows {
            if let Some(id) = &row.identity {
                let name = self
                    .preferences
                    .aliases
                    .get(id)
                    .filter(|name| !name.is_empty())
                    .unwrap_or(&row.model);
                phones.insert(id.clone(), name.clone());
            }
        }
        if self.mdm.followed.as_deref() != focused {
            self.mdm.followed = focused.map(str::to_owned);
            if let Some(id) = focused.filter(|id| phones.contains_key(*id)) {
                if self.mdm.phone.as_deref() != Some(id) {
                    self.mdm.phone = Some(id.to_owned());
                    self.mdm.target = None;
                    self.mdm.details = None;
                    self.mdm.confirmation = None;
                }
            }
        }
        if self.mdm.phone.is_none() {
            self.mdm.phone = focused
                .filter(|id| phones.contains_key(*id))
                .map(str::to_owned)
                .or_else(|| phones.keys().next().cloned());
        }

        ui.add_enabled_ui(!loading, |ui| {
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut self.mdm.token)
                            .password(true)
                            .hint_text("Токен Microsoft Graph")
                            .desired_width(220.),
                    )
                    .changed()
                {
                    self.mdm.devices.clear();
                    self.mdm.target = None;
                    self.mdm.details = None;
                    self.mdm.confirmation = None;
                }
                if ui.button("Обновить список").clicked() {
                    self.mdm.start(|client| client.list().map(Output::Devices));
                }
                ui.hyperlink_to("Консоль Intune", "https://intune.microsoft.com/");
            });

            let old_phone = self.mdm.phone.clone();
            egui::ComboBox::from_id_salt("mdm_phone")
                .width(240.)
                .selected_text(
                    self.mdm
                        .phone
                        .as_ref()
                        .and_then(|phone| phones.get(phone))
                        .map_or("Выбрать телефон", String::as_str),
                )
                .show_ui(ui, |ui| {
                    for (id, name) in &phones {
                        ui.selectable_value(&mut self.mdm.phone, Some(id.clone()), name);
                    }
                });
            if old_phone != self.mdm.phone {
                self.mdm.target = None;
                self.mdm.details = None;
                self.mdm.confirmation = None;
            }
            let Some(phone) = self.mdm.phone.clone() else {
                return;
            };
            let Some(bindings) = self.mdm.bindings.as_ref() else {
                return;
            };
            let running = self
                .jobs
                .iter()
                .any(|job| job.phone == phone && job.status == Status::Running);
            if let Some(binding) = bindings.0.get(&phone).cloned() {
                ui.label(&binding.label);
                if let Some(details) = self
                    .mdm
                    .details
                    .as_ref()
                    .or_else(|| {
                        self.mdm
                            .devices
                            .iter()
                            .find(|device| device.id == binding.device)
                    })
                    .filter(|details| details.id == binding.device)
                {
                    if !details.last_sync_date_time.is_empty() {
                        ui.weak(format!(
                            "Последняя синхронизация · {}",
                            details.last_sync_date_time
                        ));
                    }
                    if let Some(result) = details
                        .device_action_results
                        .iter()
                        .filter(|result| {
                            ["rebootNow", "restart", "reboot", "syncDevice"]
                                .iter()
                                .any(|name| name.eq_ignore_ascii_case(&result.action_name))
                        })
                        .max_by_key(|result| &result.last_updated_date_time)
                    {
                        ui.weak(format!(
                            "Последняя команда Intune · {} · {}",
                            result.action_state, result.last_updated_date_time
                        ));
                    }
                }
                ui.horizontal_wrapped(|ui| {
                    if ui.button("Проверить статус").clicked() {
                        let id = binding.device.clone();
                        self.mdm
                            .start(move |client| client.device(&id).map(Output::Details));
                    }
                    if ui
                        .add_enabled(!running, egui::Button::new("Синхронизировать"))
                        .clicked()
                    {
                        self.issue_mdm(&phone, &binding.device, Action::Sync);
                    }
                    if ui
                        .add_enabled(!running, egui::Button::new("Перезагрузить"))
                        .clicked()
                    {
                        self.mdm.confirmation = Some((phone.clone(), binding.device.clone()));
                    }
                    if ui.small_button("Снять привязку").clicked() {
                        let bindings = self.mdm.bindings.as_mut().unwrap();
                        self.mdm.notice = match bindings.unbind(&phone) {
                            Ok(()) => "Привязка Intune снята".into(),
                            Err(error) => error,
                        };
                        self.mdm.details = None;
                        self.mdm.confirmation = None;
                    }
                });
                if self
                    .mdm
                    .confirmation
                    .as_ref()
                    .is_some_and(|(id, target)| id == &phone && target == &binding.device)
                {
                    ui.label(format!(
                        "Перезагрузить {}? Очередь этого телефона будет поставлена на паузу.",
                        binding.phone_label
                    ));
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(!running, egui::Button::new("Подтвердить"))
                            .clicked()
                        {
                            self.mdm.confirmation = None;
                            self.issue_mdm(&phone, &binding.device, Action::Reboot);
                        }
                        if ui.button("Отмена").clicked() {
                            self.mdm.confirmation = None;
                        }
                    });
                }
                if self.preferences.paused_phones.contains(&phone)
                    && ui.small_button("Возобновить очередь телефона").clicked()
                {
                    self.mdm.notice = match self.set_phone_pause(&phone, false) {
                        Ok(()) => "Очередь телефона возобновлена".into(),
                        Err(error) => error.to_string(),
                    };
                }
            } else {
                let selected = self
                    .mdm
                    .devices
                    .iter()
                    .find(|target| Some(&target.id) == self.mdm.target.as_ref())
                    .map(Device::label);
                ui.horizontal_wrapped(|ui| {
                    egui::ComboBox::from_id_salt("mdm_device")
                        .width(260.)
                        .selected_text(
                            selected.unwrap_or_else(|| "Выбрать устройство в Intune".into()),
                        )
                        .show_ui(ui, |ui| {
                            for target in &self.mdm.devices {
                                ui.selectable_value(
                                    &mut self.mdm.target,
                                    Some(target.id.clone()),
                                    target.label(),
                                );
                            }
                        });
                    if ui
                        .add_enabled(
                            self.mdm.target.is_some() && !running,
                            egui::Button::new("Привязать"),
                        )
                        .clicked()
                    {
                        if let Some(target) = self
                            .mdm
                            .devices
                            .iter()
                            .find(|target| Some(&target.id) == self.mdm.target.as_ref())
                        {
                            let name = phones.get(&phone).map_or("Телефон", String::as_str);
                            let bindings = self.mdm.bindings.as_mut().unwrap();
                            self.mdm.notice = match bindings.bind(&phone, name, target) {
                                Ok(()) => "Телефон привязан к Intune".into(),
                                Err(error) => error,
                            };
                        }
                    }
                });
            }
        });
        if !self.mdm.notice.is_empty() {
            ui.weak(&self.mdm.notice);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mdm::Binding;

    fn displayed(shape: &egui::Shape, expected: &str) -> bool {
        match shape {
            egui::Shape::Text(text) => text.galley.text().contains(expected),
            egui::Shape::Vec(shapes) => shapes.iter().any(|shape| displayed(shape, expected)),
            _ => false,
        }
    }

    #[test]
    fn settings_expose_bound_phone_when_both_transports_are_absent() {
        let id = "11111111-2222-4333-8444-555555555555";
        let mut hub = Hub::default();
        hub.mdm.bindings = Some(Bindings(
            [(
                id.into(),
                Binding {
                    phone_label: "Redmi Pilot".into(),
                    label: "Intune test device".into(),
                    device: "22222222-3333-4444-8555-666666666666".into(),
                },
            )]
            .into(),
        ));
        hub.open_mdm(Some(id.into()));
        let context = egui::Context::default();
        context.style_mut(|style| style.animation_time = 0.0);
        let output = context.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| hub.mdm_settings(ui, None));
        });
        assert!(hub.rows.is_empty());
        assert_eq!(hub.mdm.phone.as_deref(), Some(id));
        for label in ["Intune test device", "Проверить статус", "Перезагрузить"]
        {
            assert!(
                output
                    .shapes
                    .iter()
                    .any(|item| displayed(&item.shape, label)),
                "{label}"
            );
        }
        assert!(hub.mdm.pending.is_none());
    }
}
