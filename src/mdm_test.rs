use super::*;
use std::{
    io::Write,
    net::{SocketAddr, TcpListener, TcpStream},
    thread,
    time::Instant,
};

const REDMI: &str = "11111111-2222-4333-8444-555555555555";
const SECOND: &str = "22222222-3333-4444-8555-666666666666";
const PERSONAL: &str = "33333333-4444-4555-8666-777777777777";

struct Request {
    verb: String,
    path: String,
}

struct Response {
    status: u16,
    body: String,
}

fn json(body: serde_json::Value) -> Option<Response> {
    Some(Response {
        status: 200,
        body: body.to_string(),
    })
}

fn local_api(
    mut rounds: Vec<Box<dyn FnOnce(Request, SocketAddr) -> Option<Response> + Send>>,
) -> (Client, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();
    let join = thread::spawn(move || {
        for handler in rounds.drain(..) {
            let deadline = Instant::now() + Duration::from_secs(8);
            let mut socket = loop {
                match listener.accept() {
                    Ok((socket, _)) => break socket,
                    Err(error)
                        if error.kind() == io::ErrorKind::WouldBlock
                            && Instant::now() < deadline =>
                    {
                        thread::sleep(Duration::from_millis(10))
                    }
                    Err(error) => panic!("Local Intune fixture: {error}"),
                }
            };
            socket.set_nonblocking(false).unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let request = read_request(&mut socket);
            if let Some(response) = handler(request, address) {
                write!(socket, "HTTP/1.1 {} Test\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    response.status, response.body.len(), response.body).unwrap();
            }
        }
        // Confirm that failed and forbidden commands are never sent a second time.
        thread::sleep(Duration::from_millis(40));
        assert!(listener.accept().is_err());
    });
    let client = Client::at(
        Url::parse(&format!("http://{address}/")).unwrap(),
        "fixture-credential",
    )
    .unwrap();
    (client, join)
}

fn read_request(socket: &mut TcpStream) -> Request {
    let mut buffer = [0; 512];
    let mut data = Vec::new();
    while !data.windows(4).any(|chunk| chunk == b"\r\n\r\n") {
        let n = socket.read(&mut buffer).unwrap();
        assert_ne!(n, 0);
        data.extend_from_slice(&buffer[..n]);
    }
    let request = String::from_utf8(data).unwrap();
    assert!(request
        .to_ascii_lowercase()
        .contains("authorization: bearer fixture-credential"));
    let first = request.lines().next().unwrap();
    let mut parts = first.split_whitespace();
    let verb = parts.next().unwrap();
    let path = parts.next().unwrap();
    if verb == "POST" {
        assert_eq!(request.split_once("\r\n\r\n").unwrap().1, "");
        assert!(!request.to_ascii_lowercase().contains("content-length: 1"));
    }
    Request {
        verb: verb.into(),
        path: path.into(),
    }
}

fn android(id: &str, owner: &str, enrollment: &str) -> serde_json::Value {
    serde_json::json!({
        "id": id, "deviceName": "Redmi Pilot", "model": null, "operatingSystem": "Android",
        "managedDeviceOwnerType": owner, "managementState": "managed", "deviceEnrollmentType": enrollment,
        "lastSyncDateTime": "2026-12-28T15:00:00Z", "deviceActionResults": null
    })
}

#[test]
fn lists_bound_corporate_devices_across_pages_and_reads_offline_status() {
    let (api, server) = local_api(vec![
        Box::new(|request, address| {
            assert_eq!(request.verb, "GET");
            assert!(request.path.starts_with(&format!("/{DEVICES}?")));
            assert!(request.path.contains("lastSyncDateTime"));
            json(serde_json::json!({
                "value": [
                    android(REDMI,"company","androidEnterpriseFullyManaged"),
                    android(PERSONAL,"personal","userEnrollment"),
                    {"id":SECOND,"operatingSystem":"Windows","managedDeviceOwnerType":"company","managementState":"managed"}
                ],
                "@odata.nextLink": format!("http://{address}/{DEVICES}?page=2")
            }))
        }),
        Box::new(|request, _| {
            assert_eq!(request.path, format!("/{DEVICES}?page=2"));
            json(
                serde_json::json!({"value":[android(SECOND,"company","androidEnterpriseDedicatedDevice")]}),
            )
        }),
        Box::new(|request, _| {
            assert_eq!(request.verb, "GET");
            assert!(request.path.starts_with(&format!("/{DEVICES}/{REDMI}?")));
            assert!(request.path.contains("deviceActionResults"));
            json(android(REDMI, "company", "unknown"))
        }),
    ]);
    let list = api.list().unwrap();
    assert_eq!(list.len(), 2);
    assert!(list.iter().all(|device| device.id != PERSONAL));
    let online = api.device(REDMI).unwrap();
    assert_eq!(online.last_sync_date_time, "2026-12-28T15:00:00Z");
    server.join().unwrap();
}

#[test]
fn inventory_continues_past_sixteen_pages() {
    let responses = (1..=22)
        .map(|page| {
            let handler: Box<dyn FnOnce(Request, SocketAddr) -> Option<Response> + Send> =
                Box::new(move |request, address| {
                    assert_eq!(request.verb, "GET");
                    if page > 1 {
                        assert_eq!(request.path, format!("/{DEVICES}?page={page}"));
                    }
                    let id = format!("11111111-2222-4333-8444-{page:012}");
                    let mut payload = serde_json::json!({
                        "value": [android(&id, "company", "androidEnterpriseFullyManaged")]
                    });
                    if page < 22 {
                        payload["@odata.nextLink"] =
                            format!("http://{address}/{DEVICES}?page={}", page + 1).into();
                    }
                    json(payload)
                });
            handler
        })
        .collect();
    let (api, server) = local_api(responses);
    assert_eq!(api.list().unwrap().len(), 22);
    server.join().unwrap();
}

#[test]
fn refuses_a_cross_origin_next_page() {
    let (api, server) = local_api(vec![Box::new(|_, _| {
        json(serde_json::json!({
            "value": [], "@odata.nextLink": "https://outside.invalid/v1.0/deviceManagement/managedDevices"
        }))
    })]);
    assert!(api.list().unwrap_err().contains("неподходящую ссылку"));
    server.join().unwrap();
}

#[test]
fn checks_enrollment_before_reboot_and_sends_only_supported_actions() {
    let (api, server) = local_api(vec![
        Box::new(|request, _| {
            assert_eq!(request.verb, "GET");
            assert!(request
                .path
                .starts_with(&format!("/beta/deviceManagement/managedDevices/{REDMI}?")));
            json(android(REDMI, "company", "androidEnterpriseFullyManaged"))
        }),
        Box::new(|request, _| {
            assert_eq!(request.verb, "POST");
            assert_eq!(request.path, format!("/{DEVICES}/{REDMI}/rebootNow"));
            Some(Response {
                status: 204,
                body: String::new(),
            })
        }),
        Box::new(|request, _| {
            assert_eq!(request.verb, "GET");
            assert!(request.path.starts_with(&format!("/{DEVICES}/{REDMI}?")));
            json(android(REDMI, "company", "unknown"))
        }),
        Box::new(|request, _| {
            assert_eq!(request.verb, "POST");
            assert_eq!(request.path, format!("/{DEVICES}/{REDMI}/syncDevice"));
            Some(Response {
                status: 204,
                body: String::new(),
            })
        }),
    ]);
    api.issue(REDMI, Action::Reboot).unwrap();
    api.issue(REDMI, Action::Sync).unwrap();
    server.join().unwrap();
}

#[test]
fn blocks_reboot_for_work_profile_and_does_not_retry_lost_reboot_response() {
    let (api, server) = local_api(vec![
        Box::new(|_, _| {
            json(android(
                REDMI,
                "company",
                "androidEnterpriseCorporateWorkProfile",
            ))
        }),
        Box::new(|request, _| {
            assert!(request.path.starts_with("/beta/"));
            json(android(
                SECOND,
                "company",
                "androidEnterpriseDedicatedDevice",
            ))
        }),
        Box::new(|request, _| {
            assert_eq!(request.path, format!("/{DEVICES}/{SECOND}/rebootNow"));
            None
        }),
    ]);
    assert!(api
        .issue(REDMI, Action::Reboot)
        .unwrap_err()
        .contains("не подтвердил режим"));
    assert!(api
        .issue(SECOND, Action::Reboot)
        .unwrap_err()
        .contains("Ответ на команду потерян"));
    server.join().unwrap();
}
