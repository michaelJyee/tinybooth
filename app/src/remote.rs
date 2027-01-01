//! The phone remote: start and stop from a phone on the same Wi-Fi.
//!
//! While switched on, Tinybooth serves one small web page (`app/remote/`) on
//! the local network. Its address, with a secret key in it, is shown as a QR
//! code. Nothing goes over the internet, and it's off until asked for.
//!
//! What a phone can do is only this:
//!
//! | Request           | Answer                                              |
//! |-------------------|-----------------------------------------------------|
//! | `GET /`           | the page (no key needed; there's nothing secret)    |
//! | `GET /api/status` | [`PhoneView`]                                       |
//! | `POST /api/start` | `{"take": n}` from the status; answers right away   |
//! | `POST /api/stop`  | the same                                            |
//!
//! Every `/api` request needs the key in the `x-tinybooth-key` header. The key
//! is new each time the remote is switched on. In the address it comes after
//! a `#`, which browsers don't send. As other websites can't know the key or
//! set that header, they can't press the button behind the user's back.
//!
//! The connection isn't encrypted (a phone wouldn't trust a certificate made
//! by this computer), so someone able to listen in on the network could read
//! the key. That's why the remote can do so little.

use std::net::{IpAddr, Ipv4Addr, TcpListener, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use tinybooth_core::backend::KeepAwake;
use tinybooth_core::{DeviceInfo, DeviceKind, DiskStatus, HealthLevel};
use tokio::sync::oneshot;

use crate::commands::CmdResult;
use crate::recorder::{Notify, Outcome, Phase, Recorder};

/// Tried first, so the address tends to stay the same; else any free port.
const PORT: u16 = 8466;
/// A phone that asked for the status this recently counts as connected.
const CONNECTED_FOR: Duration = Duration::from_secs(4);
const KEY_HEADER: &str = "x-tinybooth-key";

/// The remote as the window shows it.
#[derive(Clone, Debug, Default, Serialize)]
pub struct RemoteView {
    pub on: bool,
    /// `None` if off, or if this computer isn't on a network right now.
    pub url: Option<String>,
    /// The QR code, line by line: `#` is a dark square, a space a light one.
    /// `ui/qr.js` draws it.
    pub qr: Option<Vec<String>>,
    pub connected: bool,
}

/// What the phone gets to see.
#[derive(Clone, Debug, Serialize)]
struct PhoneView {
    phase: Phase,
    take: u64,
    /// `None` while the recorder is too busy to say.
    elapsed_ms: Option<u64>,
    profile: String,
    /// The switched-on inputs.
    inputs: Vec<PhoneInput>,
    /// How much recording time fits on the disk, if that's known.
    disk: Option<DiskStatus>,
    last: Option<Outcome>,
}

#[derive(Clone, Debug, Serialize)]
struct PhoneInput {
    kind: DeviceKind,
    name: String,
    /// False if it's switched on but couldn't be opened (say, unplugged).
    available: bool,
    health: HealthLevel,
    /// What's wrong, if anything.
    problem: Option<String>,
    /// Frames (or sound samples) per second.
    rate: Option<f32>,
    bits_per_second: Option<u64>,
}

#[derive(Deserialize)]
struct Press {
    take: u64,
}

pub struct Remote {
    recorder: Arc<Recorder>,
    notify: Notify,
    running: Mutex<Option<Running>>,
}

struct Running {
    port: u16,
    server: Arc<Server>,
    /// Dropping this ends the server.
    _quit: oneshot::Sender<()>,
    /// A sleeping computer can't be reached.
    _awake: Option<KeepAwake>,
}

/// Shared by the requests of one "switched on".
struct Server {
    recorder: Arc<Recorder>,
    notify: Notify,
    key: String,
    /// Off as soon as the remote is, even for connections still open.
    on: AtomicBool,
    seen: Mutex<Option<Instant>>,
}

impl Remote {
    pub fn new(recorder: Arc<Recorder>, notify: Notify) -> Self {
        Remote {
            recorder,
            notify,
            running: Mutex::new(None),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Option<Running>> {
        self.running.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Start serving. Does nothing if it's on already.
    pub fn turn_on(&self) -> CmdResult<()> {
        let mut running = self.lock();
        if running.is_some() {
            return Ok(());
        }
        let problem = |e: std::io::Error| format!("couldn't switch on the phone remote: {e}");
        let listener = TcpListener::bind((Ipv4Addr::UNSPECIFIED, PORT))
            .or_else(|_| TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)))
            .map_err(problem)?;
        listener.set_nonblocking(true).map_err(problem)?;
        let port = listener.local_addr().map_err(problem)?.port();

        let server = Arc::new(Server {
            recorder: self.recorder.clone(),
            notify: self.notify.clone(),
            key: new_key()?,
            on: AtomicBool::new(true),
            seen: Mutex::new(None),
        });
        let (quit, quitting) = oneshot::channel::<()>();
        let app = routes(server.clone());
        tauri::async_runtime::spawn(async move {
            let Ok(listener) = tokio::net::TcpListener::from_std(listener) else {
                return;
            };
            let _ = axum::serve(listener, app)
                .with_graceful_shutdown(async {
                    let _ = quitting.await; // an error: `quit` was dropped
                })
                .await;
        });
        *running = Some(Running {
            port,
            server,
            _quit: quit,
            _awake: self.recorder.studio().backend().keep_awake(false),
        });
        Ok(())
    }

    /// Stop serving. A running recording carries on.
    pub fn turn_off(&self) {
        if let Some(running) = self.lock().take() {
            running.server.on.store(false, Ordering::SeqCst);
        }
    }

    pub fn view(&self) -> RemoteView {
        let running = self.lock();
        let Some(running) = running.as_ref() else {
            return RemoteView::default();
        };
        // Looked up each time: the computer may have changed networks.
        let url = lan_address().map(|ip| format!("http://{ip}:{}/#{}", running.port, running.server.key));
        let seen = *running.server.seen.lock().unwrap_or_else(|p| p.into_inner());
        RemoteView {
            on: true,
            qr: url.as_deref().and_then(qr),
            url,
            connected: seen.is_some_and(|at| at.elapsed() < CONNECTED_FOR),
        }
    }
}

// ----------------------------------------------------------------- server --

fn routes(server: Arc<Server>) -> Router {
    Router::new()
        .route(
            "/",
            get(|| async { page("text/html", include_str!("../remote/index.html")) }),
        )
        .route(
            "/remote.css",
            get(|| async { page("text/css", include_str!("../remote/remote.css")) }),
        )
        .route(
            "/remote.js",
            get(|| async { page("text/javascript", include_str!("../remote/remote.js")) }),
        )
        .route(
            "/icon.svg",
            get(|| async { page("image/svg+xml", include_str!("../ui/icon.svg")) }),
        )
        .route("/api/status", get(status))
        .route("/api/start", post(start))
        .route("/api/stop", post(stop))
        .layer(DefaultBodyLimit::max(1024))
        .with_state(server)
}

fn page(mime: &str, body: &'static str) -> Response {
    let headers = [
        (header::CONTENT_TYPE, format!("{mime}; charset=utf-8")),
        (header::CACHE_CONTROL, "no-store".into()),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff".into()),
        (header::REFERRER_POLICY, "no-referrer".into()),
        (
            header::CONTENT_SECURITY_POLICY,
            "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; \
             connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'"
                .into(),
        ),
    ];
    (headers, body).into_response()
}

fn refuse(code: StatusCode, error: impl Into<String>) -> Response {
    (code, Json(serde_json::json!({ "error": error.into() }))).into_response()
}

impl Server {
    /// `Err` with the answer to send if the key is missing, wrong or old.
    #[allow(clippy::result_large_err)] // it is the response
    fn check(&self, headers: &HeaderMap) -> Result<(), Response> {
        let given = headers.get(KEY_HEADER).map(|v| v.as_bytes()).unwrap_or_default();
        if self.on.load(Ordering::SeqCst) && same(given, self.key.as_bytes()) {
            *self.seen.lock().unwrap_or_else(|p| p.into_inner()) = Some(Instant::now());
            return Ok(());
        }
        Err(refuse(StatusCode::UNAUTHORIZED, "scan the new code on your Mac"))
    }
}

/// Compare without giving away, by the time it takes, how much was right.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0, |diff, (x, y)| diff | (x ^ y)) == 0
}

async fn status(State(server): State<Arc<Server>>, headers: HeaderMap) -> Response {
    if let Err(refused) = server.check(&headers) {
        return refused;
    }
    let recorder = server.recorder.clone();
    match tauri::async_runtime::spawn_blocking(move || phone_view(&recorder)).await {
        Ok(view) => ([(header::CACHE_CONTROL, "no-store")], Json(view)).into_response(),
        Err(_) => refuse(
            StatusCode::INTERNAL_SERVER_ERROR,
            "something went wrong on your Mac",
        ),
    }
}

// Starting and stopping can take many seconds, so these answer as soon as it's
// under way. The phone follows along (and hears of problems) by the status.

async fn start(State(server): State<Arc<Server>>, headers: HeaderMap, Json(press): Json<Press>) -> Response {
    if let Err(refused) = server.check(&headers) {
        return refused;
    }
    match server.recorder.start_and_tell(Some(press.take), &server.notify) {
        Ok(()) => StatusCode::ACCEPTED.into_response(),
        Err(e) => refuse(StatusCode::CONFLICT, e),
    }
}

async fn stop(State(server): State<Arc<Server>>, headers: HeaderMap, Json(press): Json<Press>) -> Response {
    if let Err(refused) = server.check(&headers) {
        return refused;
    }
    match server.recorder.stop_and_tell(Some(press.take), &server.notify) {
        Ok(()) => StatusCode::ACCEPTED.into_response(),
        Err(e) => refuse(StatusCode::CONFLICT, e),
    }
}

fn phone_view(recorder: &Recorder) -> PhoneView {
    let now = recorder.now();
    let status = recorder.studio().status();
    let profile = recorder.profile();
    // Match the profile's inputs to the open devices, as a recording would.
    let open: Vec<DeviceInfo> = status
        .tracks
        .iter()
        .map(|t| DeviceInfo::new(&t.id, t.kind, &t.name))
        .collect();
    let inputs = profile.iter().flat_map(|p| p.resolve(&open));
    PhoneView {
        phase: now.phase,
        take: now.take,
        elapsed_ms: status.recording.then_some(status.elapsed_ms),
        inputs: inputs
            .filter(|r| r.input.on)
            .map(|r| {
                let track = r.device.and_then(|d| status.tracks.iter().find(|t| t.id == d.id));
                PhoneInput {
                    kind: r.input.kind,
                    name: r.input.name.unwrap_or(r.input.device_name),
                    // Busy: devices are being opened, or files finished.
                    available: track.is_some() || status.busy,
                    health: track.map_or(HealthLevel::Unknown, |t| t.health.level),
                    problem: track.and_then(|t| t.health.reason.clone()),
                    rate: track.and_then(|t| t.health.rate),
                    bits_per_second: track.and_then(|t| t.health.bits_per_second),
                }
            })
            .collect(),
        profile: profile.map(|p| p.name).unwrap_or_default(),
        disk: status.disk,
        last: now.last,
    }
}

// ---------------------------------------------------------------- address --

fn new_key() -> CmdResult<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|e| format!("couldn't make a key for the phone remote: {e}"))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// This computer's address on the Wi-Fi (or cable), if it's on a network.
fn lan_address() -> Option<Ipv4Addr> {
    let all: Vec<(String, Ipv4Addr)> = if_addrs::get_if_addrs()
        .ok()?
        .into_iter()
        .filter_map(|i| match i.ip() {
            IpAddr::V4(ip) => Some((i.name, ip)),
            IpAddr::V6(_) => None,
        })
        .collect();
    pick_address(&all, default_address())
}

/// The address used to reach the internet. "Connecting" a UDP socket only
/// looks up the route; nothing is sent.
fn default_address() -> Option<Ipv4Addr> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    socket.connect((Ipv4Addr::new(192, 0, 2, 1), 9)).ok()?;
    match socket.local_addr().ok()?.ip() {
        IpAddr::V4(ip) => Some(ip),
        IpAddr::V6(_) => None,
    }
}

/// The default address, unless that's a VPN's or a virtual machine's: a phone
/// in the room can't reach those.
fn pick_address(all: &[(String, Ipv4Addr)], default: Option<Ipv4Addr>) -> Option<Ipv4Addr> {
    const VIRTUAL: [&str; 11] = [
        "lo", "utun", "tun", "tap", "ppp", "ipsec", "bridge", "vmnet", "docker", "awdl", "llw",
    ];
    let mut real: Vec<_> = all
        .iter()
        .filter(|(name, ip)| {
            !VIRTUAL.iter().any(|v| name.starts_with(v)) && !ip.is_loopback() && !ip.is_link_local()
        })
        .collect();
    real.sort();
    real.iter()
        .find(|(_, ip)| Some(*ip) == default)
        .or(real.first())
        .map(|(_, ip)| *ip)
}

fn qr(text: &str) -> Option<Vec<String>> {
    let code = qrcodegen::QrCode::encode_text(text, qrcodegen::QrCodeEcc::Medium).ok()?;
    let line = |y| {
        (0..code.size())
            .map(|x| if code.get_module(x, y) { '#' } else { ' ' })
            .collect()
    };
    Some((0..code.size()).map(line).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recorder::tests::recorder_with;
    use std::io::{Read, Write};
    use std::net::TcpStream;
    use tinybooth_core::SoundWarning;
    use tinybooth_core::fake::FakeBackend;

    struct Phone {
        _dir: tempfile::TempDir,
        remote: Remote,
        events: Arc<Mutex<Vec<String>>>,
        port: u16,
        key: String,
    }

    fn phone(inputs: &[&str]) -> Phone {
        phone_with(FakeBackend::demo(), inputs)
    }

    fn phone_with(backend: FakeBackend, inputs: &[&str]) -> Phone {
        let (dir, recorder) = recorder_with(backend, inputs);
        let events = Arc::new(Mutex::new(Vec::new()));
        let log = events.clone();
        let notify = move |event| {
            let json = serde_json::to_value(&event).unwrap();
            log.lock()
                .unwrap()
                .push(json["kind"].as_str().unwrap().to_owned());
        };
        let remote = Remote::new(recorder, Arc::new(notify));
        remote.turn_on().unwrap();
        let (port, key) = {
            let running = remote.lock();
            let r = running.as_ref().unwrap();
            (r.port, r.server.key.clone())
        };
        Phone {
            _dir: dir,
            remote,
            events,
            port,
            key,
        }
    }

    /// Send a request; returns the status code and the whole answer.
    fn ask(port: u16, method: &str, path: &str, key: &str, body: &str) -> (u16, String) {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        write!(
            stream,
            "{method} {path} HTTP/1.1\r\nhost: x\r\nconnection: close\r\n{KEY_HEADER}: {key}\r\n\
             content-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).unwrap();
        (answer[9..12].parse().unwrap(), answer)
    }

    impl Phone {
        fn status(&self) -> serde_json::Value {
            let (code, answer) = ask(self.port, "GET", "/api/status", &self.key, "");
            assert_eq!(code, 200, "{answer}");
            serde_json::from_str(answer.split_once("\r\n\r\n").unwrap().1).unwrap()
        }

        fn press(&self, what: &str, take: u64) -> u16 {
            let body = format!("{{\"take\":{take}}}");
            ask(self.port, "POST", &format!("/api/{what}"), &self.key, &body).0
        }

        fn wait_for(&self, phase: &str) -> serde_json::Value {
            for _ in 0..200 {
                let status = self.status();
                if status["phase"] == phase {
                    return status;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            panic!("never got to {phase}");
        }
    }

    #[test]
    fn records_a_take() {
        let p = phone(&["fake-cam-0", "fake-mic-0"]);
        let status = p.status();
        assert_eq!((&status["phase"], &status["take"]), (&"idle".into(), &0.into()));
        assert_eq!(status["inputs"].as_array().unwrap().len(), 2);
        assert!(p.remote.view().connected);

        assert_eq!(p.press("start", 0), 202);
        assert_eq!(p.wait_for("recording")["take"], 1);
        assert_eq!(p.press("start", 1), 409);
        assert_eq!(p.press("stop", 0), 409, "a stop meant for an earlier take");
        assert_eq!(p.press("stop", 1), 202);
        assert_eq!(p.wait_for("idle")["last"]["files"], 2);
        // The last event is sent just after the phase changes.
        for _ in 0..100 {
            if p.events.lock().unwrap().len() == 4 {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            *p.events.lock().unwrap(),
            ["starting", "recording", "finishing", "saved"]
        );
    }

    /// The browser tests of the phone's page (`app/ui-tests`) use a pretend Mac.
    /// Its answers must have the same fields as the real ones.
    #[test]
    fn the_browser_tests_know_the_real_status() {
        fn fields(value: &serde_json::Value) -> Vec<&String> {
            value.as_object().unwrap().keys().collect()
        }
        let p = phone(&["fake-cam-0"]);
        p.press("start", 0);
        p.wait_for("recording");
        p.press("stop", 1);
        let real = p.wait_for("idle");
        let pretend: serde_json::Value =
            serde_json::from_str(include_str!("../ui-tests/status.json")).unwrap();
        assert_eq!(fields(&real), fields(&pretend));
        assert_eq!(fields(&real["inputs"][0]), fields(&pretend["inputs"][0]));
        assert_eq!(fields(&real["last"]), fields(&pretend["last"]));
    }

    #[test]
    fn passes_on_warnings_about_the_sound_and_the_disk() {
        let backend = FakeBackend::demo()
            .with_sound("fake-mic-0", SoundWarning::NoSound)
            .with_sound("fake-mic-1", SoundWarning::TooLoud)
            .with_free_space(100_000_000);
        let p = phone_with(backend, &["fake-cam-0", "fake-mic-0", "fake-mic-1"]);
        p.press("start", 0);
        let status = p.wait_for("recording");
        let inputs = status["inputs"].as_array().unwrap();
        let problems: Vec<_> = inputs.iter().map(|i| i["problem"].as_str()).collect();
        assert_eq!(problems, [None, Some("no sound"), Some("too loud")]);
        assert_eq!(status["disk"]["level"], "critical");
        // Neither ends the recording, or counts as lost data.
        p.press("stop", 1);
        let last = &p.wait_for("idle")["last"];
        assert_eq!((&last["files"], &last["lossy"]), (&3.into(), &false.into()));
    }

    #[test]
    fn tells_why_it_could_not_start() {
        let p = phone(&[]);
        assert_eq!(p.press("start", 0), 202);
        for _ in 0..200 {
            if p.status()["last"]["error"].is_string() {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("no error reported");
    }

    #[test]
    fn needs_the_key() {
        let p = phone(&["fake-mic-0"]);
        for key in ["", "wrong", &"0".repeat(32)] {
            assert_eq!(ask(p.port, "GET", "/api/status", key, "").0, 401);
            assert_eq!(ask(p.port, "POST", "/api/start", key, "{\"take\":0}").0, 401);
            assert_eq!(ask(p.port, "POST", "/api/stop", key, "{\"take\":0}").0, 401);
        }
        assert!(p.events.lock().unwrap().is_empty());
        assert!(!p.remote.view().connected);
    }

    #[test]
    fn serves_the_page_without_giving_away_the_key() {
        let p = phone(&[]);
        for path in ["/", "/remote.css", "/remote.js", "/icon.svg"] {
            let (code, answer) = ask(p.port, "GET", path, "", "");
            assert_eq!(code, 200, "{path}");
            assert!(!answer.contains(&p.key));
        }
        assert_eq!(ask(p.port, "GET", "/session.json", &p.key, "").0, 404);
    }

    #[test]
    fn switching_off_ends_it_and_the_next_key_is_new() {
        let p = phone(&["fake-mic-0"]);
        // A connection opened before switching off can't be used after.
        let mut open = TcpStream::connect(("127.0.0.1", p.port)).unwrap();
        write!(open, "GET /api/status HTTP/1.1\r\nhost: x\r\n").unwrap();
        std::thread::sleep(Duration::from_millis(50));
        p.remote.turn_off();
        let _ = write!(open, "{KEY_HEADER}: {}\r\nconnection: close\r\n\r\n", p.key);
        let mut answer = String::new();
        let _ = open.read_to_string(&mut answer);
        assert!(!answer.contains("200 OK"), "{answer}");

        assert!(!p.remote.view().on);
        p.remote.turn_on().unwrap();
        assert_ne!(p.remote.lock().as_ref().unwrap().server.key, p.key);
    }

    #[test]
    fn picks_an_address_a_phone_can_reach() {
        let ip = |s: &str| s.parse::<Ipv4Addr>().unwrap();
        let on = |list: &[(&str, &str)]| -> Vec<(String, Ipv4Addr)> {
            list.iter().map(|(n, a)| (n.to_string(), ip(a))).collect()
        };
        let all = on(&[
            ("lo0", "127.0.0.1"),
            ("utun3", "10.8.0.2"),
            ("en0", "192.168.1.23"),
            ("en7", "10.0.0.5"),
        ]);
        assert_eq!(pick_address(&all, Some(ip("10.0.0.5"))), Some(ip("10.0.0.5")));
        // A VPN has the default route.
        assert_eq!(pick_address(&all, Some(ip("10.8.0.2"))), Some(ip("192.168.1.23")));
        assert_eq!(pick_address(&all, None), Some(ip("192.168.1.23")));
        // Not on any network.
        let none = on(&[("lo0", "127.0.0.1"), ("en0", "169.254.3.4")]);
        assert_eq!(pick_address(&none, None), None);
    }

    #[test]
    fn makes_a_qr_code() {
        let code = qr("http://192.168.1.23:8466/#0123456789abcdef0123456789abcdef").unwrap();
        assert!(code.len() >= 21 && code.iter().all(|line| line.len() == code.len()));
        assert!(code[0].starts_with("####### ") && code[0].ends_with(" #######"));
    }
}
