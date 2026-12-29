use base64::{engine::general_purpose::STANDARD, Engine};
use rustls::{pki_types, ServerConfig, ServerConnection, StreamOwned};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    io,
    net::{Shutdown, SocketAddr, TcpListener, TcpStream},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;
use tungstenite::{
    handshake::server::{Request, Response},
    protocol::WebSocketConfig,
    Message, WebSocket,
};

const FILE: &str = "network.json";
const PATH: &str = "/phonehub";
const MAX_FRAME: usize = 16384;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(4);
const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(10);
type TlsStream = StreamOwned<ServerConnection, TcpStream>;

#[derive(Serialize, Deserialize)]
struct Pair {
    port: String,
    token: [u8; 32],
}

#[derive(Serialize, Deserialize)]
struct Configuration {
    address: SocketAddr,
    certificate: Vec<u8>,
    key: Vec<u8>,
    devices: BTreeMap<String, Pair>,
}

impl Configuration {
    fn new(address: SocketAddr) -> io::Result<Self> {
        let cert = rcgen::generate_simple_self_signed(vec![address.ip().to_string()])
            .map_err(io::Error::other)?;
        Ok(Self {
            address,
            certificate: cert.cert.der().to_vec(),
            key: cert.signing_key.serialize_der(),
            devices: BTreeMap::new(),
        })
    }

    #[allow(deprecated)]
    fn tls(&self) -> io::Result<Arc<ServerConfig>> {
        let provider = rustls::crypto::ring::default_provider();
        let tls = ServerConfig::builder_with_provider(Arc::new(provider))
            .with_safe_default_protocol_versions()
            .map_err(io::Error::other)?
            .with_no_client_auth()
            .with_single_cert(
                vec![pki_types::CertificateDer::from(self.certificate.clone())],
                pki_types::PrivatePkcs8KeyDer::from(self.key.clone()).into(),
            )
            .map_err(io::Error::other)?;
        Ok(Arc::new(tls))
    }

    fn save(&self) -> io::Result<()> {
        self.save_at(&crate::prefs::data_path(FILE)?)
    }

    fn save_at(&self, path: &std::path::Path) -> io::Result<()> {
        let data = serde_json::to_vec(self)?;
        crate::prefs::write_at(path, &crate::prefs::protect(&data, true)?)
    }
}

#[derive(Default)]
struct State {
    configuration: Option<Configuration>,
    server: Option<Listener>,
    online: BTreeMap<String, Arc<Channel>>,
}

struct Listener {
    running: Arc<AtomicBool>,
    worker: thread::JoinHandle<()>,
}

#[derive(Clone, Default)]
pub struct Network(Arc<Mutex<State>>);

impl Network {
    pub fn load(&self) -> io::Result<()> {
        let sealed: Vec<u8> = crate::prefs::read(FILE)?;
        if sealed.is_empty() {
            return Ok(());
        }
        let decoded = crate::prefs::protect(&sealed, false)?;
        let config: Configuration = serde_json::from_slice(&decoded)?;
        self.0.lock().unwrap().configuration = Some(config);
        Ok(())
    }

    pub fn address(&self) -> Option<SocketAddr> {
        self.0
            .lock()
            .unwrap()
            .configuration
            .as_ref()
            .map(|config| config.address)
    }

    pub fn running(&self) -> bool {
        self.0.lock().unwrap().server.is_some()
    }

    pub fn start(&self, address: SocketAddr) -> io::Result<()> {
        if !allowed_address(address) {
            return Err(io::Error::other(
                "Укажите конкретный IPv4-адрес локальной сети или VPN и порт",
            ));
        }
        let mut state = self.0.lock().unwrap();
        if state.server.is_some() {
            return Err(io::Error::other("Сначала остановите сетевое подключение"));
        }
        let listener = TcpListener::bind(address)?;
        listener.set_nonblocking(true)?;
        if !state
            .configuration
            .as_ref()
            .is_some_and(|config| config.address == address)
        {
            let config = Configuration::new(address)?;
            config.save()?;
            state.configuration = Some(config);
        }
        let tls = state.configuration.as_ref().unwrap().tls()?;
        state.server = Some(self.launch(listener, tls, KEEPALIVE_INTERVAL)?);
        Ok(())
    }

    fn launch(
        &self,
        listener: TcpListener,
        tls: Arc<ServerConfig>,
        keepalive: Duration,
    ) -> io::Result<Listener> {
        let running = Arc::new(AtomicBool::new(true));
        let worker_running = running.clone();
        let network = self.clone();
        let worker = thread::Builder::new()
            .name("PhoneHub WSS".into())
            .spawn(move || network.listen(listener, tls, worker_running, keepalive))?;
        Ok(Listener { running, worker })
    }

    pub fn stop(&self) {
        let (server, channels) = {
            let mut state = self.0.lock().unwrap();
            let server = state.server.take();
            if let Some(server) = &server {
                server.running.store(false, Ordering::Release);
            }
            (server, std::mem::take(&mut state.online))
        };
        for channel in channels.into_values() {
            channel.close();
        }
        if let Some(server) = server {
            let _ = server.worker.join();
        }
    }

    pub fn phones(&self) -> Vec<(String, String)> {
        let state = self.0.lock().unwrap();
        state
            .configuration
            .as_ref()
            .map(|config| {
                config
                    .devices
                    .iter()
                    .map(|(id, pair)| (pair.port.clone(), id.clone()))
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn paired_port(&self, id: &str) -> Option<String> {
        self.0
            .lock()
            .unwrap()
            .configuration
            .as_ref()?
            .devices
            .get(id)
            .map(|pair| pair.port.clone())
    }

    pub fn channel(&self, id: &str) -> Option<Arc<Channel>> {
        self.0
            .lock()
            .unwrap()
            .online
            .get(id)
            .filter(|channel| channel.alive())
            .cloned()
    }

    pub fn pairing(&self, identity: &str, port: &str) -> io::Result<String> {
        self.pair_and_save(identity, port, Configuration::save)
    }

    fn pair_and_save(
        &self,
        identity: &str,
        port: &str,
        save: impl FnOnce(&Configuration) -> io::Result<()>,
    ) -> io::Result<String> {
        let mut state = self.0.lock().unwrap();
        if state.server.is_none() {
            return Err(io::Error::other("Включите сеть в настройках PhoneHub"));
        }
        let config = state.configuration.as_mut().unwrap();
        if config
            .devices
            .iter()
            .any(|(id, entry)| id != identity && entry.port == port)
        {
            return Err(io::Error::other(
                "USB-порт привязан к другому телефону. Снимите его привязку",
            ));
        }
        let mut token = [0; 32];
        getrandom::fill(&mut token).map_err(io::Error::other)?;
        let old = config.devices.insert(
            identity.to_owned(),
            Pair {
                port: port.into(),
                token,
            },
        );
        if let Err(error) = save(config) {
            config.devices.remove(identity);
            if let Some(old) = old {
                config.devices.insert(identity.into(), old);
            }
            return Err(error);
        }
        let data = serde_json::json!({
            "url": format!("wss://{}{PATH}", config.address),
            "certificate": STANDARD.encode(&config.certificate),
            "token": STANDARD.encode(token),
        });
        if let Some(channel) = state.online.remove(identity) {
            channel.close();
        }
        Ok(data.to_string())
    }

    pub fn forget(&self, port: &str) -> io::Result<()> {
        let mut state = self.0.lock().unwrap();
        let Some(config) = state.configuration.as_mut() else {
            return Ok(());
        };
        let Some(id) = config
            .devices
            .iter()
            .find(|(_, pair)| pair.port == port)
            .map(|(id, _)| id.clone())
        else {
            return Ok(());
        };
        let pair = config.devices.remove(&id).unwrap();
        if let Err(error) = config.save() {
            config.devices.insert(id, pair);
            return Err(error);
        }
        if let Some(channel) = state.online.remove(&id) {
            channel.close();
        }
        Ok(())
    }

    fn listen(
        &self,
        listener: TcpListener,
        tls: Arc<ServerConfig>,
        running: Arc<AtomicBool>,
        keepalive_interval: Duration,
    ) {
        let admitting = Arc::new(AtomicUsize::new(0));
        let mut next_ping = Instant::now() + keepalive_interval;
        while running.load(Ordering::Acquire) {
            if Instant::now() >= next_ping {
                let active: Vec<_> = self
                    .0
                    .lock()
                    .unwrap()
                    .online
                    .values()
                    .filter(|channel| channel.alive())
                    .cloned()
                    .collect();
                for channel in active {
                    if !running.load(Ordering::Acquire) {
                        break;
                    }
                    channel.keepalive();
                }
                next_ping = Instant::now() + keepalive_interval;
            }
            match listener.accept() {
                Ok((stream, _)) => {
                    if admitting.load(Ordering::Acquire) >= 8 {
                        continue;
                    }
                    admitting.fetch_add(1, Ordering::AcqRel);
                    let guard = Admission(admitting.clone());
                    let (network, tls, running) = (self.clone(), tls.clone(), running.clone());
                    let _ = thread::Builder::new()
                        .name("PhoneHub WSS handshake".into())
                        .spawn(move || {
                            let _guard = guard;
                            if let Err(_error) = network.handshake(stream, tls, &running) {
                                #[cfg(test)]
                                eprintln!("{_error}");
                            }
                        });
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(100))
                }
                Err(_) => {
                    let mut state = self.0.lock().unwrap();
                    if state
                        .server
                        .as_ref()
                        .is_some_and(|server| Arc::ptr_eq(&server.running, &running))
                    {
                        state.server = None;
                        for channel in std::mem::take(&mut state.online).into_values() {
                            channel.close();
                        }
                    }
                    break;
                }
            }
        }
    }

    fn handshake(
        &self,
        stream: TcpStream,
        tls: Arc<ServerConfig>,
        listener: &Arc<AtomicBool>,
    ) -> io::Result<()> {
        stream.set_nonblocking(false)?;
        stream.set_read_timeout(Some(HANDSHAKE_TIMEOUT))?;
        stream.set_write_timeout(Some(HANDSHAKE_TIMEOUT))?;
        stream.set_nodelay(true)?;
        let interrupt = stream.try_clone()?;
        let stream = StreamOwned::new(
            ServerConnection::new(tls).map_err(io::Error::other)?,
            stream,
        );
        let mut socket = tungstenite::accept_hdr_with_config(
            stream,
            |request: &Request, response: Response| {
                if request.uri().path() == PATH
                    && request.uri().query().is_none()
                    && !request.headers().contains_key("origin")
                {
                    Ok(response)
                } else {
                    Err(tungstenite::http::Response::builder()
                        .status(404)
                        .body(None)
                        .unwrap())
                }
            },
            Some(socket_config()),
        )
        .map_err(|error| io::Error::other(format!("Сетевое рукопожатие прервано: {error}")))?;
        let Message::Text(payload) = socket.read().map_err(io::Error::other)? else {
            return Err(io::Error::other("Ожидается подтверждение привязки"));
        };
        let hello: Hello = serde_json::from_str(payload.as_str())?;
        let mut state = self.0.lock().unwrap();
        if !state
            .server
            .as_ref()
            .is_some_and(|server| Arc::ptr_eq(&server.running, listener))
            || !state
                .configuration
                .as_ref()
                .is_some_and(|config| is_authorized(&config.devices, &hello))
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Телефон не привязан",
            ));
        }
        socket
            .send(Message::Text("PhoneHub/1".into()))
            .map_err(io::Error::other)?;
        let channel = Arc::new(Channel {
            socket: Mutex::new(socket),
            interrupt,
            alive: AtomicBool::new(true),
        });
        if let Some(old) = state.online.insert(hello.identity, channel) {
            old.close();
        }
        Ok(())
    }
}

struct Admission(Arc<AtomicUsize>);
impl Drop for Admission {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

fn allowed_address(address: SocketAddr) -> bool {
    let std::net::IpAddr::V4(ip) = address.ip() else {
        return false;
    };
    let [first, second, ..] = ip.octets();
    address.port() != 0
        && (ip.is_private() || ip.is_loopback() || (first == 100 && (64..=127).contains(&second)))
}

#[derive(Deserialize)]
struct Hello {
    identity: String,
    token: String,
}

fn is_authorized(devices: &BTreeMap<String, Pair>, hello: &Hello) -> bool {
    let Some(pair) = devices.get(&hello.identity) else {
        return false;
    };
    let Ok(candidate) = STANDARD.decode(&hello.token) else {
        return false;
    };
    bool::from(pair.token.as_slice().ct_eq(&candidate))
}

fn socket_config() -> WebSocketConfig {
    WebSocketConfig::default()
        .max_message_size(Some(MAX_FRAME))
        .max_frame_size(Some(MAX_FRAME))
}

pub struct Channel {
    socket: Mutex<WebSocket<TlsStream>>,
    interrupt: TcpStream,
    alive: AtomicBool,
}

impl Channel {
    pub fn alive(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }

    pub fn close(&self) {
        self.alive.store(false, Ordering::Release);
        let _ = self.interrupt.shutdown(Shutdown::Both);
    }

    fn keepalive(&self) {
        let Ok(mut socket) = self.socket.try_lock() else {
            return;
        };
        let result = socket
            .get_ref()
            .sock
            .set_write_timeout(Some(Duration::from_millis(100)))
            .and_then(|_| {
                socket
                    .send(Message::Ping(Vec::new().into()))
                    .map_err(io::Error::other)
            });
        if result.is_err() {
            self.close();
        }
    }

    pub fn send(&self, frame: Vec<u8>, timeout: Duration) -> io::Result<()> {
        let mut socket = self.socket.lock().unwrap();
        let result = socket
            .get_ref()
            .sock
            .set_write_timeout(Some(timeout))
            .and_then(|_| {
                socket
                    .send(Message::Binary(frame.into()))
                    .map_err(io::Error::other)
            });
        if result.is_err() {
            self.close();
        }
        result
    }

    pub fn receive(&self, buffer: &mut [u8], timeout: Duration) -> io::Result<usize> {
        let mut socket = self.socket.lock().unwrap();
        let result = (|| {
            socket.get_ref().sock.set_read_timeout(Some(timeout))?;
            loop {
                match socket.read().map_err(io::Error::other)? {
                    Message::Binary(frame) if frame.len() <= buffer.len() => {
                        buffer[..frame.len()].copy_from_slice(&frame);
                        return Ok(frame.len());
                    }
                    Message::Ping(_) | Message::Pong(_) => {
                        socket.flush().map_err(io::Error::other)?
                    }
                    _ => return Err(io::Error::other("Неожиданный пакет WebSocket")),
                }
            }
        })();
        if result.is_err() {
            self.close();
        }
        result
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use rustls::{ClientConfig, ClientConnection, RootCertStore};

    #[allow(deprecated)]
    fn client(
        address: SocketAddr,
        cert: Vec<u8>,
    ) -> tungstenite::Result<WebSocket<StreamOwned<ClientConnection, TcpStream>>> {
        let mut anchors = RootCertStore::empty();
        anchors.add(pki_types::CertificateDer::from(cert)).unwrap();
        let tls =
            ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_root_certificates(anchors)
                .with_no_client_auth();
        let stream = TcpStream::connect_timeout(&address, HANDSHAKE_TIMEOUT).unwrap();
        stream.set_read_timeout(Some(HANDSHAKE_TIMEOUT)).unwrap();
        stream.set_write_timeout(Some(HANDSHAKE_TIMEOUT)).unwrap();
        let peer = ClientConnection::new(Arc::new(tls), pki_types::ServerName::from(address.ip()))
            .unwrap();
        tungstenite::client(
            format!("wss://{address}{PATH}"),
            StreamOwned::new(peer, stream),
        )
        .map(|(socket, _)| socket)
        .map_err(|error| match error {
            tungstenite::HandshakeError::Failure(error) => error,
            tungstenite::HandshakeError::Interrupted(_) => {
                io::Error::other("Test handshake interrupted").into()
            }
        })
    }

    fn announce(socket: &mut ClientSocket, identity: &str, token: [u8; 32]) {
        let payload = serde_json::json!({"identity": identity, "token": STANDARD.encode(token)});
        socket
            .send(Message::Text(payload.to_string().into()))
            .unwrap();
    }

    pub(crate) type ClientSocket = WebSocket<StreamOwned<ClientConnection, TcpStream>>;

    pub(crate) struct Loopback {
        pub network: Network,
        address: SocketAddr,
        identity: String,
        certificate: Vec<u8>,
    }

    impl Loopback {
        pub fn new(identity: &str, port: &str) -> Self {
            Self::with_phones(
                [(identity.into(), port.into(), [7; 32])],
                KEEPALIVE_INTERVAL,
            )
        }

        fn with_phones(
            phones: impl IntoIterator<Item = (String, String, [u8; 32])>,
            keepalive_interval: Duration,
        ) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            let address = listener.local_addr().unwrap();
            let mut config = Configuration::new(address).unwrap();
            let certificate = config.certificate.clone();
            let tls = config.tls().unwrap();
            for (identity, port, token) in phones {
                config.devices.insert(identity, Pair { token, port });
            }
            let identity = config.devices.keys().next().unwrap().clone();
            let network = Network::default();
            {
                let mut state = network.0.lock().unwrap();
                state.configuration = Some(config);
                state.server = Some(network.launch(listener, tls, keepalive_interval).unwrap());
            }
            Self {
                network,
                address,
                identity,
                certificate,
            }
        }

        fn connect(&self, token: [u8; 32]) -> ClientSocket {
            self.connect_as(&self.identity, token)
        }

        fn connect_as(&self, identity: &str, token: [u8; 32]) -> ClientSocket {
            let mut socket = client(self.address, self.certificate.clone()).unwrap();
            announce(&mut socket, identity, token);
            socket
        }

        pub fn paired(&self) -> ClientSocket {
            let mut socket = self.connect([7; 32]);
            assert_eq!(socket.read().unwrap().into_text().unwrap(), "PhoneHub/1");
            socket
        }
    }

    impl Drop for Loopback {
        fn drop(&mut self) {
            self.network.stop();
        }
    }

    #[test]
    fn sixty_four_saved_pairings_receive_independent_messages() {
        let lab = Loopback::with_phones(
            [("initial".into(), "USB initial".into(), [7; 32])],
            Duration::from_millis(300),
        );
        let profile = tempfile::tempdir().unwrap();
        let path = profile.path().join(FILE);
        let mut peers = Vec::new();
        for index in 0..64 {
            let id = format!("redmi-{index:02}");
            let port = format!("USB port {index}");
            let pairing = lab
                .network
                .pair_and_save(&id, &port, |config| config.save_at(&path))
                .unwrap();
            let pairing: serde_json::Value = serde_json::from_str(&pairing).unwrap();
            let token: [u8; 32] = STANDARD
                .decode(pairing["token"].as_str().unwrap())
                .unwrap()
                .try_into()
                .unwrap();
            peers.push((id, port, token));
        }
        let sealed: Vec<u8> = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let stored: Configuration =
            serde_json::from_slice(&crate::prefs::protect(&sealed, false).unwrap()).unwrap();
        assert_eq!(stored.devices.len(), 65);
        for (id, port, token) in &peers {
            assert_eq!(stored.devices[id].port, *port);
            assert_eq!(stored.devices[id].token, *token);
        }
        let mut sockets = Vec::new();
        for (id, _, token) in &peers {
            let mut phone = lab.connect_as(id, *token);
            assert_eq!(phone.read().unwrap().into_text().unwrap(), "PhoneHub/1");
            sockets.push(phone);
        }

        assert!(matches!(sockets[0].read().unwrap(), Message::Ping(_)));
        sockets[0].flush().unwrap();
        let mut wrong_phone = lab.connect_as(&peers[0].0, peers[1].2);
        assert!(wrong_phone.read().is_err());

        let channels: Vec<_> = peers
            .iter()
            .map(|(id, _, _)| lab.network.channel(id).unwrap())
            .collect();
        for (index, channel) in channels.iter().enumerate() {
            channel.send(vec![index as u8], HANDSHAKE_TIMEOUT).unwrap();
        }
        for (index, socket) in sockets.iter_mut().enumerate() {
            loop {
                match socket.read().unwrap() {
                    Message::Ping(_) => socket.flush().unwrap(),
                    Message::Binary(frame) => {
                        assert_eq!(frame.as_ref(), [index as u8]);
                        socket
                            .send(Message::Binary(vec![index as u8 + 1].into()))
                            .unwrap();
                        break;
                    }
                    message => panic!("Unexpected frame: {message:?}"),
                }
            }
        }
        for (index, channel) in channels.iter().enumerate() {
            let mut reply = [0; 8];
            let count = channel.receive(&mut reply, HANDSHAKE_TIMEOUT).unwrap();
            assert_eq!(&reply[..count], [index as u8 + 1]);
        }

        sockets[0].get_ref().sock.shutdown(Shutdown::Both).unwrap();
        assert!(channels[0].receive(&mut [0; 8], HANDSHAKE_TIMEOUT).is_err());
        assert!(channels[1..].iter().all(|channel| channel.alive()));
    }

    #[test]
    fn stopped_listener_releases_port_immediately_and_keeps_existing_pairing() {
        let lab = Loopback::new("redmi", "USB test");
        let _phone = lab.paired();
        for _ in 0..3 {
            lab.network.stop();
            lab.network.start(lab.address).unwrap();
            let _phone = lab.paired();
            assert!(lab.network.channel("redmi").is_some());
        }
    }

    #[test]
    fn wss_checks_certificate_and_pairing_then_transfers_binary_frames() {
        let lab = Loopback::new("redmi", "USB test");
        let wrong_cert = Configuration::new(lab.address).unwrap().certificate;
        assert!(client(lab.address, wrong_cert).is_err());
        let mut stranger = lab.connect([9; 32]);
        assert!(stranger.read().is_err());
        assert!(lab.network.channel("redmi").is_none());

        let mut phone = lab.paired();
        let channel = lab.network.channel("redmi").unwrap();
        let ping = b"C\x00\x04ping".to_vec();
        channel.send(ping.clone(), HANDSHAKE_TIMEOUT).unwrap();
        assert_eq!(phone.read().unwrap().into_data().as_ref(), ping);
        phone
            .send(Message::Binary(b"O\x00\x02OK".to_vec().into()))
            .unwrap();
        let mut reply = [0; 16];
        let count = channel.receive(&mut reply, HANDSHAKE_TIMEOUT).unwrap();
        assert_eq!(&reply[..count], b"O\x00\x02OK");

        lab.network.stop();
        assert!(!channel.alive());
        assert!(lab.network.channel("redmi").is_none());
    }
}
