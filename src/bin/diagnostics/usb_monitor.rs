use super::{scan, Link, Peer, Phone, Result};
use serde::Serialize;
use std::{
    fs::OpenOptions,
    io::{BufWriter, Write},
    path::Path,
    thread,
    time::{Duration, Instant},
};

const INTERVAL: Duration = Duration::from_secs(3);
const MODE_WAIT: Duration = Duration::from_secs(600);

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum State {
    NotEnumerated,
    InitialMode,
    AgentUnavailable,
    VersionUnconfirmed,
    Connected,
}

#[derive(Default, Serialize)]
struct Totals {
    windows_misses: u64,
    non_aoa_samples: u64,
    unanswered: u64,
    replies: u64,
    interrupted_episodes: u64,
    recoveries: u64,
    max_round_trip_ms: u64,
}

impl Totals {
    fn sample(&mut self, state: State, previous: State, latency_ms: Option<u64>) {
        match state {
            State::NotEnumerated => self.windows_misses += 1,
            State::InitialMode => self.non_aoa_samples += 1,
            State::AgentUnavailable | State::VersionUnconfirmed => self.unanswered += 1,
            State::Connected => {
                self.replies += 1;
                self.max_round_trip_ms = self.max_round_trip_ms.max(latency_ms.unwrap_or_default());
            }
        }
        match (previous, state) {
            (State::Connected, state) if state != State::Connected => {
                self.interrupted_episodes += 1
            }
            (previous, State::Connected) if previous != State::Connected => self.recoveries += 1,
            _ => {}
        }
    }
}

fn report(writer: &mut impl Write, value: serde_json::Value) -> Result<()> {
    serde_json::to_writer(&mut *writer, &value)?;
    writeln!(writer)?;
    writer.flush()?;
    Ok(())
}

pub fn run(report_path: &Path, minutes: u64) -> Result<()> {
    if !(1..=1440).contains(&minutes) {
        return Err("Длительность должна быть от 1 минуты до 24 часов".into());
    }
    let file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(report_path)?;
    let mut writer = BufWriter::new(file);
    let started = Instant::now();
    let mut port = None;
    let mut device_identity = None;
    let mut run_started = None;
    let mut link: Option<Link> = None;
    let mut previous = State::NotEnumerated;
    let mut totals = Totals::default();
    let mut next_switch = Instant::now();
    report(
        &mut writer,
        serde_json::json!({"event":"waiting","unix":crate::jobs::now(),"minutes":minutes}),
    )?;
    loop {
        let observed_at = Instant::now();
        if run_started
            .is_some_and(|start: Instant| start.elapsed() >= Duration::from_secs(minutes * 60))
        {
            break;
        }
        if run_started.is_none() && started.elapsed() >= MODE_WAIT {
            report(
                &mut writer,
                serde_json::json!({"event":"not_started","why":"Нет подтверждённого AOA-сеанса APK 0.11+","unix":crate::jobs::now()}),
            )?;
            return Err("Длительный тест не начался: агент APK 0.11+ не ответил через AOA".into());
        }
        let phones = scan().unwrap_or_default();
        let target: Option<&Phone> = match port.as_ref() {
            Some(port) => phones.iter().find(|phone| &phone.key == port),
            None => {
                if phones.len() == 1 {
                    port = Some(phones[0].key.clone());
                    phones.first()
                } else {
                    None
                }
            }
        };
        let mut detail = None;
        let mut latency = None;
        let state = match target {
            None => {
                link = None;
                State::NotEnumerated
            }
            Some(phone) if !phone.aoa => {
                link = None;
                if run_started.is_none() && Instant::now() >= next_switch {
                    next_switch = Instant::now() + Duration::from_secs(35);
                    if let Err(error) = phone.switch() {
                        detail = Some(error.to_string());
                    }
                }
                State::InitialMode
            }
            Some(phone) => {
                let pulse = Instant::now();
                match link.take() {
                    Some(open) => match open.ping() {
                        Ok(_) => {
                            latency = Some(pulse.elapsed().as_millis() as u64);
                            link = Some(open);
                            State::Connected
                        }
                        Err(error) => {
                            detail = Some(error.to_string());
                            State::AgentUnavailable
                        }
                    },
                    None => match phone.open().and_then(|link| Peer::connect(link, None)) {
                        Ok(peer) if !peer.capabilities.usb_watch || peer.identity.is_none() => {
                            detail =
                                Some("Агент не подтвердил версию с восстановлением USB".into());
                            State::VersionUnconfirmed
                        }
                        Ok(peer) => {
                            if device_identity.is_some() && device_identity != peer.identity {
                                report(
                                    &mut writer,
                                    serde_json::json!({"event":"stopped","why":"На порту появился другой телефон","unix":crate::jobs::now()}),
                                )?;
                                return Err("На USB-порту появился другой телефон".into());
                            }
                            if run_started.is_none() {
                                run_started = Some(Instant::now());
                                previous = State::Connected;
                                report(
                                    &mut writer,
                                    serde_json::json!({"event":"started","phone":peer.model,"port":phone.key,"unix":crate::jobs::now(),"minutes":minutes}),
                                )?;
                                println!("Проверенный сеанс AOA запущен. Продолжительность {minutes} мин.");
                            }
                            device_identity = peer.identity;
                            latency = Some(pulse.elapsed().as_millis() as u64);
                            link = Some(peer.link);
                            State::Connected
                        }
                        Err(error) => {
                            detail = Some(error.to_string());
                            State::AgentUnavailable
                        }
                    },
                }
            }
        };
        if run_started.is_some() {
            totals.sample(state, previous, latency);
        }
        report(
            &mut writer,
            serde_json::json!({
                "event": "sample",
                "unix": crate::jobs::now(),
                "run_ms": run_started.map(|time| time.elapsed().as_millis()),
                "state": state,
                "latency_ms": latency,
                "error": detail,
            }),
        )?;
        previous = state;
        thread::sleep(INTERVAL.saturating_sub(observed_at.elapsed()));
    }
    report(
        &mut writer,
        serde_json::json!({
            "event":"completed","unix":crate::jobs::now(),
            "duration_secs":run_started.unwrap().elapsed().as_secs(),"totals":totals,
        }),
    )?;
    writer.get_ref().sync_all()?;
    println!(
        "Длительный тест завершён. Журнал: {}",
        report_path.display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distinguishes_missing_interface_from_unanswered_agent_and_counts_recovery() {
        let mut totals = Totals::default();
        for (next, prior) in [
            (State::Connected, State::Connected),
            (State::AgentUnavailable, State::Connected),
            (State::NotEnumerated, State::AgentUnavailable),
            (State::InitialMode, State::NotEnumerated),
            (State::Connected, State::InitialMode),
        ] {
            totals.sample(next, prior, Some(21));
        }
        assert_eq!(totals.replies, 2);
        assert_eq!(totals.windows_misses, 1);
        assert_eq!(totals.non_aoa_samples, 1);
        assert_eq!(totals.unanswered, 1);
        assert_eq!(totals.interrupted_episodes, 1);
        assert_eq!(totals.recoveries, 1);
        assert_eq!(totals.max_round_trip_ms, 21);
    }
}
