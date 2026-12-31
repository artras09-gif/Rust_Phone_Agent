use super::super::{packet, run_worker, ControlState, Event, Link, Peer, Phone, Transport, UsbProbe};
use crate::{
    jobs::{self, Outcome, Run, Status},
    network::{tests::Loopback, Network},
    receipts::Store,
};
use std::{
    collections::HashSet,
    net::Shutdown,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, Receiver},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};
use tungstenite::Message;

const PHONE: &str = "01010101-0101-4101-8101-010101010101";
const PORT: &str = "USB test";

#[derive(Default)]
struct Fixture {
    taps: Vec<String>,
    confirmed: HashSet<String>,
}

fn command(frame: &[u8]) -> &str {
    assert_eq!(frame[0], b'C');
    let len = u16::from_be_bytes([frame[1], frame[2]]) as usize;
    std::str::from_utf8(&frame[3..3 + len]).unwrap()
}

// A missing response simulates a disconnect after an action, with or without a saved result.
fn response(command: &str, fixture: &mut Fixture, drop_ack: Option<bool>) -> Option<String> {
    match command {
        "ping" => return Some("PhoneHub/1 Redmi".into()),
        "identity" => return Some(PHONE.into()),
        "features" => return Some("scenario,receipts_v1".into()),
        _ => {}
    }
    if let Some(ids) = command.strip_prefix("command_results ") {
        let known: Vec<&str> = ids
            .split(',')
            .filter(|id| fixture.confirmed.contains(*id))
            .collect();
        return Some(serde_json::to_string(&known).unwrap());
    }
    let (id, gesture) = command
        .strip_prefix("run_once ")
        .unwrap()
        .split_once(' ')
        .unwrap();
    assert!(gesture.starts_with("tap "));
    fixture.taps.push(gesture.to_owned());
    if drop_ack != Some(false) {
        fixture.confirmed.insert(id.to_owned());
    }
    drop_ack.is_none().then(|| format!("{id} OK"))
}

fn next_event<T>(events: &Receiver<Event>, select: impl Fn(Event) -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        let time_left = deadline.saturating_duration_since(Instant::now());
        let event = events
            .recv_timeout(time_left)
            .expect("PhoneHub event did not arrive");
        if let Some(result) = select(event) {
            return result;
        }
    }
}

fn phone() -> Phone {
    Phone {
        key: PORT.into(),
        aoa: true,
        initial_idle: false,
        device: None,
        paired: Some(PHONE.into()),
    }
}

fn run_request() -> Run {
    serde_json::from_value(serde_json::json!({
        "id": 0, "generation": 0,
        "job": {
            "phone": PHONE, "model": "Redmi", "path": "", "at": 0, "status": "Running",
            "scenario": {
                "name": "Проверка канала",
                "steps": [
                    {"op": "tap", "x": 1200, "y": 1200},
                    {"op": "tap", "x": 9500, "y": 9500}
                ]
            }
        }
    }))
    .unwrap()
}

fn lost_answer(saved: bool) {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("jobs.sqlite");
    let store = Store::at(path.clone());
    let fixture = Arc::new(Mutex::new(Fixture::default()));
    let lab = Loopback::new(PHONE, PORT);
    let mut socket = lab.paired();
    let network_fixture = fixture.clone();
    let simulator = thread::spawn(move || {
        while let Ok(message) = socket.read() {
            let frame = message.into_data();
            let reply = response(
                command(&frame),
                &mut network_fixture.lock().unwrap(),
                Some(saved),
            );
            let Some(reply) = reply else {
                socket.get_ref().sock.shutdown(Shutdown::Both).unwrap();
                return;
            };
            socket
                .send(Message::Binary(packet(b'O', reply.as_bytes()).into()))
                .unwrap();
        }
        panic!("The simulated network did not receive a gesture");
    });

    let (usb_out, from_host) = mpsc::channel();
    let (to_host, usb_in) = mpsc::channel();
    let usb_device = Arc::new(Mutex::new(Some(Link::new(Transport::MockUsb(
        usb_out, usb_in,
    )))));
    let usb_fixture = fixture.clone();
    let usb = thread::spawn(move || {
        while let Ok(frame) = from_host.recv() {
            let reply = response(command(&frame), &mut usb_fixture.lock().unwrap(), None).unwrap();
            to_host.send(packet(b'O', reply.as_bytes())).unwrap();
        }
    });
    let usb_probe = move |_: &str, store: &Store, restore: bool| {
        assert!(restore, "the standby port belongs to the saved phone");
        let link = usb_device.lock().unwrap().take();
        link.and_then(|link| Peer::connect(link, Some(store)).ok())
            .map_or(UsbProbe::Pending, UsbProbe::Ready)
    };
    let (input, rx) = mpsc::channel();
    let (tx, events) = mpsc::channel();
    let network = lab.network.clone();
    let worker_store = store.clone();
    let worker = thread::spawn(move || {
        run_worker(
            phone(),
            rx,
            tx,
            Arc::new(AtomicU64::new(0)),
            Default::default(),
            network,
            worker_store,
            usb_probe,
        )
        .map_err(|error| error.to_string())
    });
    next_event(&events, |event| {
        matches!(event, Event::Ready(_, _, _, true)).then_some(())
    });

    let request = run_request();
    let mut jobs = vec![request.job.clone()];
    input
        .send(format!(
            "job-json {}",
            serde_json::to_string(&request).unwrap()
        ))
        .unwrap();
    let (id, outcome, detail) = next_event(&events, |event| match event {
        Event::Job(id, outcome, detail) => Some((id, outcome, detail)),
        _ => None,
    });
    assert!(detail.contains("Проверьте телефон"), "{detail}");
    assert_eq!(outcome, Outcome::Uncertain);
    assert!(jobs::complete(&mut jobs, id, outcome, jobs::now()));
    assert!(jobs[0].status == Status::Uncertain);
    let command_id = detail
        .split_once("команда ")
        .unwrap()
        .1
        .split_whitespace()
        .next()
        .unwrap();
    assert_eq!(command_id.len(), 32);
    next_event(&events, |event| {
        matches!(event, Event::Ready(_, _, _, false)).then_some(())
    });

    input.send("tap 4000 4000".into()).unwrap();
    next_event(&events, |event| {
        matches!(event, Event::Message(text) if text == "OK").then_some(())
    });
    assert_eq!(
        fixture.lock().unwrap().taps,
        ["tap 1200 1200", "tap 4000 4000"]
    );
    let reopened = Store::at(path);
    if saved {
        assert!(reopened.unconfirmed(PHONE).unwrap().is_empty());
    } else {
        assert_eq!(reopened.unconfirmed(PHONE).unwrap(), [command_id]);
    }

    drop(input);
    worker.join().unwrap().unwrap();
    simulator.join().unwrap();
    usb.join().unwrap();
}

#[test]
fn restores_saved_answer_over_backup_without_replaying_gesture_or_route() {
    lost_answer(true);
}

#[test]
fn leaves_missing_answer_for_review_and_runs_only_new_commands_over_backup() {
    lost_answer(false);
}

#[test]
fn defers_a_job_that_never_reached_either_transport() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::at(temp.path().join("jobs.sqlite"));
    let (input, rx) = mpsc::channel();
    let (tx, events) = mpsc::channel();
    let worker = thread::spawn(move || {
        run_worker(
            phone(),
            rx,
            tx,
            Arc::new(AtomicU64::new(0)),
            Default::default(),
            Network::default(),
            store,
            |_, _, restore| {
                assert!(!restore, "unpaired ports must not switch automatically");
                UsbProbe::Absent
            },
        )
        .map_err(|error| error.to_string())
    });
    let request = run_request();
    input
        .send(format!(
            "job-json {}",
            serde_json::to_string(&request).unwrap()
        ))
        .unwrap();
    let id = next_event(&events, |event| match event {
        Event::JobDeferred(id) => Some(id),
        _ => None,
    });
    let mut jobs = vec![request.job];
    assert!(jobs::defer(&mut jobs, id));
    assert!(jobs[0].status == Status::Waiting);
    drop(input);
    worker.join().unwrap().unwrap();
}

#[test]
fn connected_phone_defers_jobs_until_android_binds_the_control_service() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::at(temp.path().join("jobs.sqlite"));
    let control = Arc::new(AtomicBool::new(false));
    let device_control = control.clone();
    let (usb_out, from_host) = mpsc::channel();
    let (to_host, usb_in) = mpsc::channel();
    let link = Arc::new(Mutex::new(Some(Link::new(Transport::MockUsb(usb_out, usb_in)))));
    let device = thread::spawn(move || {
        let mut fixture = Fixture::default();
        while let Ok(frame) = from_host.recv() {
            let command = command(&frame);
            let reply = match command {
                "features" => "scenario,receipts_v1,control_lifecycle_v1".to_owned(),
                "control_status" if device_control.load(Ordering::Acquire) => "ready".to_owned(),
                "control_status" => "waiting".to_owned(),
                _ => {
                    if command.starts_with("run_once ") {
                        assert!(device_control.load(Ordering::Acquire));
                    }
                    response(command, &mut fixture, None).unwrap()
                }
            };
            to_host.send(packet(b'O', reply.as_bytes())).unwrap();
        }
        assert_eq!(fixture.taps, ["tap 1200 1200", "tap 9500 9500"]);
    });
    let (input, rx) = mpsc::channel();
    let (tx, events) = mpsc::channel();
    let worker = thread::spawn(move || {
        run_worker(
            phone(),
            rx,
            tx,
            Arc::new(AtomicU64::new(0)),
            Default::default(),
            Network::default(),
            store,
            move |_, store, _| {
                link.lock().unwrap().take()
                    .and_then(|link| Peer::connect(link, Some(store)).ok())
                    .map_or(UsbProbe::Pending, UsbProbe::Ready)
            },
        )
        .map_err(|error| error.to_string())
    });
    next_event(&events, |event| matches!(event, Event::Control(ControlState::Waiting)).then_some(()));

    let request = run_request();
    let command = format!("job-json {}", serde_json::to_string(&request).unwrap());
    input.send(command.clone()).unwrap();
    let id = next_event(&events, |event| match event {
        Event::JobDeferred(id) => Some(id),
        _ => None,
    });
    let mut jobs = vec![request.job];
    assert!(jobs::defer(&mut jobs, id));
    assert!(jobs[0].status == Status::Waiting);

    control.store(true, Ordering::Release);
    next_event(&events, |event| matches!(event, Event::Control(ControlState::Ready)).then_some(()));
    input.send(command).unwrap();
    let outcome = next_event(&events, |event| match event {
        Event::Job(_, outcome, _) => Some(outcome),
        _ => None,
    });
    assert_eq!(outcome, Outcome::Done);
    drop(input);
    worker.join().unwrap().unwrap();
    device.join().unwrap();
}

#[test]
fn missing_local_file_after_read_only_checks_is_retryable() {
    let temp = tempfile::tempdir().unwrap();
    let (usb_out, from_host) = mpsc::channel();
    let (to_host, usb_in) = mpsc::channel();
    let link = Link::new(Transport::MockUsb(usb_out, usb_in));
    let usb = thread::spawn(move || {
        assert_eq!(command(&from_host.recv().unwrap()), "identity");
        to_host.send(packet(b'O', PHONE.as_bytes())).unwrap();
        assert!(from_host.recv().is_err());
    });
    let mut request = run_request();
    request.job.scenario = None;
    request.job.path = temp.path().join("missing.mp4").display().to_string();
    let (tx, _) = mpsc::channel();
    let vision = Default::default();
    let (outcome, result) = link.attempt_job(&request, &tx, &vision, || false);
    assert!(result.is_err());
    assert_eq!(outcome, Outcome::Failed);
    let mut jobs = vec![request.job.clone()];
    assert!(jobs::complete(&mut jobs, request.id, outcome, jobs::now()));
    assert!(jobs[0].status == Status::Failed);
    let (outcome, _) = link.attempt_job(&request, &tx, &vision, || true);
    assert_eq!(outcome, Outcome::Cancelled);
    drop(link);
    usb.join().unwrap();
}

#[test]
fn video_is_shared_once_after_phonehub_comes_to_the_foreground() {
    check_video_share("com.google.android.youtube", false);
}

#[test]
fn instagram_video_share_selects_only_reels_in_the_android_chooser() {
    check_video_share("com.instagram.android", true);
}

fn check_video_share(target: &'static str, use_chooser: bool) {
    let (usb_out, from_host) = mpsc::channel();
    let (to_host, usb_in) = mpsc::channel();
    let link = Link::new(Transport::MockUsb(usb_out, usb_in));
    let usb = thread::spawn(move || {
        let mut active = "com.zhiliaoapp.musically";
        let mut shared = 0;
        let mut selected = 0;
        while let Ok(frame) = from_host.recv() {
            let command = command(&frame);
            let reply = if command == "state" {
                serde_json::json!({"screen":true,"locked":false,"package":active}).to_string()
            } else if command == "open io.phonehub.usb" {
                active = "io.phonehub.usb";
                "OK".into()
            } else if command.starts_with("share_to ") {
                assert_eq!(active, "io.phonehub.usb");
                shared += 1;
                active = if use_chooser { "android" } else { target };
                "OK".into()
            } else {
                assert_eq!(active, "android");
                let (action, data) = command.split_once(' ').unwrap();
                let selector: serde_json::Value = serde_json::from_str(data).unwrap();
                assert_eq!(selector["package"], "android");
                match action {
                    "exists" if selector["id"] == "android.miui:id/resolver_grid" => "yes".into(),
                    "exists" if selector["text"] == "Reels" => "yes".into(),
                    "click" if selector["text"] == "Reels" && selector["id"] == "android:id/text1" => {
                        active = target;
                        selected += 1;
                        "OK".into()
                    }
                    other => panic!("unexpected chooser action: {other} {data}"),
                }
            };
            to_host.send(packet(b'O', reply.as_bytes())).unwrap();
        }
        assert_eq!(shared, 1);
        assert_eq!(selected, usize::from(use_chooser));
    });
    let payload = serde_json::json!({"package":target,"name":"fixture.mp4","caption":""});
    assert_eq!(
        link.read_tree_command(&format!("share_to {payload}")).unwrap(),
        "OK"
    );
    drop(link);
    usb.join().unwrap();
}
