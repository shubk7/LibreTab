//! End-to-end daemon flow against a simulated tablet and a mock ADB server.
//!
//! This exercises the real Noise handshake, framing, FFmpeg encoder, display
//! pipeline, IPC protocol and trust store together. It is the closest thing to
//! the M1 Linux vertical slice that CI can run without a tablet or evdi.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use libretab_core::{
    AdbClient, ConnectionState, DeviceTarget, IpcClient, IpcRequest, IpcResponse, Session, Settings,
};
use libretab_daemon::{DaemonConfig, DisplayKind};
use libretab_proto::framing::{Channel, FrameFlags};
use libretab_proto::input::{
    InputEvent, InputFrame, PenEvent, PenPhase, PenTool, TouchEvent, TouchPhase, TouchPoint,
};
use libretab_proto::messages::{DisplayMode, Message, Ping, Pong};
use libretab_simclient::SimTablet;

const SERIAL: &str = "SERIAL123";

fn temp_dir(name: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    let dir = std::env::temp_dir().join(format!("libretab-daemon-test-{name}-{nanos}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn wait_for(mut predicate: impl FnMut() -> bool, timeout: Duration, what: &str) {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if predicate() {
            return;
        }
        thread::sleep(Duration::from_millis(10));
    }
    panic!("timed out waiting for {what}");
}

fn read_request(stream: &mut TcpStream) -> String {
    let mut prefix = [0u8; 4];
    stream.read_exact(&mut prefix).expect("adb length prefix");
    let len = usize::from_str_radix(std::str::from_utf8(&prefix).expect("hex prefix"), 16)
        .expect("hex length");
    let mut payload = vec![0u8; len];
    stream.read_exact(&mut payload).expect("adb request");
    String::from_utf8(payload).expect("utf-8 request")
}

fn write_okay(stream: &mut TcpStream) {
    stream.write_all(b"OKAY").expect("adb OKAY");
}

fn write_length_prefixed(stream: &mut TcpStream, payload: &[u8]) {
    stream
        .write_all(format!("{:04x}", payload.len()).as_bytes())
        .expect("adb length");
    stream.write_all(payload).expect("adb payload");
}

/// Minimal ADB server: answers `host:devices` and hands app sockets to the
/// simulated tablet over a channel.
fn start_mock_adb() -> (SocketAddr, mpsc::Receiver<TcpStream>) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind mock adb");
    let address = listener.local_addr().expect("mock adb address");
    let (streams_tx, streams_rx) = mpsc::channel();

    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let streams_tx = streams_tx.clone();
            thread::spawn(move || handle_adb_connection(&mut stream, &streams_tx));
        }
    });

    (address, streams_rx)
}

fn handle_adb_connection(stream: &mut TcpStream, streams: &mpsc::Sender<TcpStream>) {
    let request = read_request(stream);
    if request == "host:devices" {
        write_okay(stream);
        write_length_prefixed(stream, format!("{SERIAL}\tdevice\n").as_bytes());
        return;
    }
    if let Some(serial) = request.strip_prefix("host:transport:") {
        assert_eq!(serial, SERIAL);
        write_okay(stream);
        let service = read_request(stream);
        if service == "localabstract:libretab" {
            write_okay(stream);
            let app_socket = stream.try_clone().expect("clone app socket");
            streams.send(app_socket).expect("hand off app socket");
        }
    }

    // Any other request is a bug in the daemon; dropping the connection makes
    // the ADB client report it.
}

fn host_public_key(path: &Path) -> [u8; 32] {
    let bytes = std::fs::read(path).expect("read host.key");
    assert_eq!(bytes.len(), 64, "host.key must hold private || public");
    let mut key = [0u8; 32];
    key.copy_from_slice(&bytes[32..64]);
    key
}

fn tablet_mode() -> DisplayMode {
    DisplayMode {
        width: 320,
        height: 240,
        refresh_mhz: 60_000,
    }
}

/// Read until the peer says goodbye or closes. Signals `ready` after the first
/// Pong and the first video frame, so the test can query status while the
/// session is still alive.
/// A touch and a pen sample, encoded as the app would send them.
///
/// The daemon runs the fake display in these tests, so the sink is a no-op;
/// what is being tested is that input on its own channel never disturbs the
/// session and that a follow-up ping still gets a pong.
fn input_probe() -> Vec<u8> {
    InputFrame {
        seq: 0,
        events: vec![
            InputEvent::Touch(TouchEvent {
                phase: TouchPhase::Down,
                points: vec![TouchPoint {
                    id: 0,
                    x: 1_000,
                    y: 2_000,
                    pressure: 65_535,
                    size: 10,
                }],
                event_us: 1,
            }),
            InputEvent::Pen(PenEvent {
                phase: PenPhase::Hover,
                x: 100,
                y: 200,
                pressure: 0,
                tilt_x: 100,
                tilt_y: -200,
                distance: 80,
                tool: PenTool::Pen,
                buttons: 0b01,
                event_us: 2,
            }),
        ],
    }
    .encode()
    .expect("encode the input probe")
}

fn run_tablet_session(mut session: Session, host_public: &[u8; 32], ready: &mpsc::Sender<()>) {
    assert_eq!(
        session.peer_static(),
        host_public,
        "tablet must authenticate the host key"
    );
    session
        .send_message(&Message::Ping(Ping {
            nonce: 0xC0FFEE,
            sent_us: 1,
        }))
        .expect("send ping");

    let mut saw_pong = false;
    let mut saw_video = false;
    let mut sent_input = false;
    let mut saw_pong_after_input = false;
    let mut announced = false;
    while let Ok(frame) = session.recv_frame() {
        match frame.channel {
            Channel::Control => match Message::decode(&frame.payload) {
                Ok(Message::Pong(Pong { nonce, .. })) => {
                    if sent_input {
                        assert_eq!(nonce, 0x1A11CE, "the ping after input must be answered");
                        saw_pong_after_input = true;
                    } else {
                        assert_eq!(nonce, 0xC0FFEE, "pong must echo the ping nonce");
                        saw_pong = true;
                    }
                }
                Ok(Message::Goodbye(_)) => break,
                Ok(_) => {}
                Err(err) => panic!("tablet received an invalid control message: {err}"),
            },
            Channel::Video => {
                assert!(!frame.payload.is_empty(), "video packet must not be empty");
                saw_video = true;
            }
            _ => {}
        }
        if saw_pong && saw_video && !sent_input {
            session
                .send_frame(Channel::Input, FrameFlags::empty(), 0, &input_probe())
                .expect("send an input frame");
            // Garbage must be dropped, not end the session.
            session
                .send_frame(Channel::Input, FrameFlags::empty(), 0, &[0xff, 0xff, 0xff])
                .expect("send a malformed input frame");
            session
                .send_message(&Message::Ping(Ping {
                    nonce: 0x1A11CE,
                    sent_us: 2,
                }))
                .expect("send a ping after input");
            sent_input = true;
        }
        if saw_pong && saw_video && saw_pong_after_input && !announced {
            ready.send(()).expect("signal session ready");
            announced = true;
        }
    }
}

#[test]
fn daemon_pairs_streams_reconnects_and_unpairs() {
    let dir = temp_dir("flow");
    let data_dir = dir.join("data");
    let socket_path = dir.join("daemon.sock");
    let (adb_address, app_streams) = start_mock_adb();

    let config = DaemonConfig {
        data_dir: data_dir.clone(),
        socket_path: socket_path.clone(),
        adb: AdbClient::new(adb_address),
        // Wi-Fi discovery is exercised separately; keep this test off the LAN.
        wifi: false,
        display: DisplayKind::Fake,
    };
    let daemon = thread::spawn(move || libretab_daemon::run(config).expect("daemon run"));

    wait_for(
        || socket_path.exists() && data_dir.join("host.key").exists(),
        Duration::from_secs(10),
        "daemon socket and host key",
    );
    let host_public = host_public_key(&data_dir.join("host.key"));

    let tablet =
        Arc::new(SimTablet::with_modes("Test Tab", vec![tablet_mode()]).expect("simulated tablet"));
    let (sas_tx, sas_rx) = mpsc::channel();
    let (proceed_tx, proceed_rx) = mpsc::channel();
    let (ready_tx, ready_rx) = mpsc::channel();

    let tablet_for_thread = Arc::clone(&tablet);
    let tablet_thread = thread::spawn(move || {
        // First connection: numeric-comparison pairing.
        let stream = app_streams
            .recv_timeout(Duration::from_secs(10))
            .expect("pairing app socket");
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .expect("pairing timeout");
        let pending = tablet_for_thread
            .pair(Box::new(stream), libretab_core::Role::Responder)
            .expect("tablet pair");
        sas_tx
            .send(pending.sas().as_string())
            .expect("send tablet code");
        proceed_rx
            .recv_timeout(Duration::from_secs(10))
            .expect("user confirmed pairing");
        let session = pending.confirm();
        run_tablet_session(session, &host_public, &ready_tx);

        // Second connection: IK reconnect with the stored host key.
        let stream = app_streams
            .recv_timeout(Duration::from_secs(10))
            .expect("reconnect app socket");
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .expect("reconnect timeout");
        let session = tablet_for_thread
            .reconnect(Box::new(stream), libretab_core::Role::Responder, None)
            .expect("tablet reconnect");
        run_tablet_session(session, &host_public, &ready_tx);
    });

    // Idle status and device discovery before pairing.
    match call(&socket_path, IpcRequest::Status) {
        IpcResponse::Status(status) => {
            assert_eq!(status.state, ConnectionState::Idle);
            assert!(status.paired_peers.is_empty());
        }
        other => panic!("unexpected status response: {other:?}"),
    }
    // Settings: the daemon saves them, reports them and rejects bad values
    // without overwriting the file.
    let wanted = Settings {
        bitrate_mbps: 25,
        keyframe_seconds: 3,
        duplicate_idle_frames: false,
    };
    match call(&socket_path, IpcRequest::SetSettings { settings: wanted }) {
        IpcResponse::Ok { message } => assert!(message.contains("25 Mbit/s"), "{message}"),
        other => panic!("unexpected settings response: {other:?}"),
    }
    match call(&socket_path, IpcRequest::Status) {
        IpcResponse::Status(status) => assert_eq!(status.settings, wanted),
        other => panic!("unexpected status response: {other:?}"),
    }
    assert_eq!(
        Settings::load(&data_dir).expect("reload saved settings"),
        wanted,
        "the daemon must persist settings for the next start"
    );
    match call(
        &socket_path,
        IpcRequest::SetSettings {
            settings: Settings {
                bitrate_mbps: 0,
                keyframe_seconds: 2,
                ..Settings::default()
            },
        },
    ) {
        IpcResponse::Error { message } => assert!(message.contains("outside"), "{message}"),
        other => panic!("out-of-range settings must be rejected: {other:?}"),
    }
    assert_eq!(
        Settings::load(&data_dir).expect("reload settings"),
        wanted,
        "a rejected update must not change the saved file"
    );

    match call(&socket_path, IpcRequest::ListDevices) {
        IpcResponse::Devices { devices, warnings } => {
            assert_eq!(devices.len(), 1);
            assert_eq!(devices[0].id, format!("adb:{SERIAL}"));
            assert_eq!(devices[0].state, "device");
            assert!(devices[0].paired_name.is_none());
            assert!(warnings.is_empty(), "{warnings:?}");
        }
        other => panic!("unexpected devices response: {other:?}"),
    }

    // Pair: the daemon's code must match the tablet's.
    let challenge = match call(
        &socket_path,
        IpcRequest::Pair {
            target: DeviceTarget::Adb { serial: None },
        },
    ) {
        IpcResponse::PairChallenge(challenge) => challenge,
        other => panic!("unexpected pair response: {other:?}"),
    };
    let tablet_code = sas_rx
        .recv_timeout(Duration::from_secs(10))
        .expect("tablet pairing code");
    assert_eq!(
        challenge.code, tablet_code,
        "both screens must show the same code"
    );
    assert_eq!(challenge.device_name, "Test Tab");

    let connected = match call(
        &socket_path,
        IpcRequest::ConfirmPair {
            pairing_id: challenge.pairing_id,
            accept: true,
        },
    ) {
        IpcResponse::Connected(info) => info,
        other => panic!("unexpected confirm response: {other:?}"),
    };
    proceed_tx.send(()).expect("let tablet confirm");
    assert_eq!(connected.peer_name, "Test Tab");
    assert_eq!(connected.transport, format!("adb:{SERIAL}"));
    assert_eq!(
        connected.display_backend,
        DisplayKind::Fake.name(),
        "the session must report the backend that is really in use"
    );
    assert_eq!(connected.active_mode, tablet_mode());

    ready_rx
        .recv_timeout(Duration::from_secs(10))
        .expect("tablet saw pong and video");

    match call(&socket_path, IpcRequest::Status) {
        IpcResponse::Status(status) => {
            assert_eq!(status.state, ConnectionState::Connected);
            assert_eq!(status.paired_peers.len(), 1);
            assert_eq!(status.paired_peers[0].name, "Test Tab");
            let stats = status.stats.expect("stats while connected");
            assert!(stats.frames_encoded > 0, "no frames were encoded");
            assert!(
                stats.latency.frames > 0,
                "per-stage latency was not published"
            );
            assert!(
                stats.latency.encode.p50_us > 0,
                "encode timing was not recorded"
            );
            assert!(
                stats.latency.send.p50_us > 0,
                "send timing was not recorded"
            );
        }
        other => panic!("unexpected status response: {other:?}"),
    }

    // Disconnect, then reconnect with IK.
    assert_ok(call(&socket_path, IpcRequest::Disconnect));
    wait_for(
        || {
            matches!(
                call(&socket_path, IpcRequest::Status),
                IpcResponse::Status(status) if status.state == ConnectionState::Idle
            )
        },
        Duration::from_secs(10),
        "idle after disconnect",
    );

    match call(
        &socket_path,
        IpcRequest::Connect {
            target: DeviceTarget::Adb {
                serial: Some(SERIAL.to_owned()),
            },
        },
    ) {
        IpcResponse::Connected(info) => assert_eq!(info.peer_name, "Test Tab"),
        other => panic!("unexpected reconnect response: {other:?}"),
    }
    ready_rx
        .recv_timeout(Duration::from_secs(10))
        .expect("tablet saw video after reconnect");
    assert_ok(call(&socket_path, IpcRequest::Disconnect));

    // Unpair and shut down.
    assert_ok(call(
        &socket_path,
        IpcRequest::Unpair {
            selector: "Test Tab".to_owned(),
        },
    ));
    match call(&socket_path, IpcRequest::Status) {
        IpcResponse::Status(status) => assert!(status.paired_peers.is_empty()),
        other => panic!("unexpected status response: {other:?}"),
    }
    assert_ok(call(&socket_path, IpcRequest::Shutdown));

    daemon.join().expect("daemon thread");
    tablet_thread.join().expect("tablet thread");
    let _ = std::fs::remove_dir_all(&dir);
}

fn call(socket: &Path, request: IpcRequest) -> IpcResponse {
    let mut client = IpcClient::connect(socket).expect("connect to daemon");
    client.call(&request).expect("IPC call")
}

fn assert_ok(response: IpcResponse) {
    match response {
        IpcResponse::Ok { .. } => {}
        other => panic!("expected Ok, got {other:?}"),
    }
}

/// Signal readiness after the first Pong and video frame, then drop the
/// session without a goodbye: the host sees the same abrupt end as a killed
/// tablet app or a lost Wi-Fi link.
fn run_tablet_session_until_ready(
    mut session: Session,
    host_public: &[u8; 32],
    ready: &mpsc::Sender<()>,
) -> Session {
    assert_eq!(
        session.peer_static(),
        host_public,
        "tablet must authenticate the host key"
    );
    session
        .send_message(&Message::Ping(Ping {
            nonce: 0xCAFE,
            sent_us: 1,
        }))
        .expect("send ping");

    let mut saw_pong = false;
    let mut saw_video = false;
    while let Ok(frame) = session.recv_frame() {
        match frame.channel {
            Channel::Control => match Message::decode(&frame.payload) {
                Ok(Message::Pong(Pong { nonce, .. })) => {
                    assert_eq!(nonce, 0xCAFE, "pong must echo the ping nonce");
                    saw_pong = true;
                }
                Ok(Message::Goodbye(_)) => break,
                Ok(_) => {}
                Err(err) => panic!("tablet received an invalid control message: {err}"),
            },
            Channel::Video => {
                assert!(!frame.payload.is_empty(), "video packet must not be empty");
                saw_video = true;
            }
            _ => {}
        }
        if saw_pong && saw_video {
            ready.send(()).expect("signal session ready");
            break;
        }
    }
    // The caller decides when to close: dropping the returned session closes
    // the socket without a Goodbye frame.
    session
}

#[test]
fn daemon_pairs_and_reconnects_over_wifi_tcp() {
    let dir = temp_dir("wifi");
    let data_dir = dir.join("data");
    let socket_path = dir.join("daemon.sock");

    let config = DaemonConfig {
        data_dir: data_dir.clone(),
        socket_path: socket_path.clone(),
        // No usable ADB server: Wi-Fi must stand on its own. Device listing
        // reports this as a warning rather than failing the request.
        adb: AdbClient::new("127.0.0.1:1".parse().expect("literal address")),
        // Dial a known address directly, so mDNS is not needed for this test.
        wifi: false,
        display: DisplayKind::Fake,
    };
    let daemon = thread::spawn(move || libretab_daemon::run(config).expect("daemon run"));

    wait_for(
        || socket_path.exists() && data_dir.join("host.key").exists(),
        Duration::from_secs(10),
        "daemon socket and host key",
    );
    let host_public = host_public_key(&data_dir.join("host.key"));

    // An unreachable ADB server must not stop device listing on a Wi-Fi-only
    // setup; it becomes a warning next to the (empty) ADB section.
    match call(&socket_path, IpcRequest::ListDevices) {
        IpcResponse::Devices { devices, warnings } => {
            assert!(devices.is_empty(), "no ADB or discovered devices expected");
            assert_eq!(warnings.len(), 1, "{warnings:?}");
            assert!(warnings[0].starts_with("adb:"), "{warnings:?}");
        }
        other => panic!("unexpected devices response: {other:?}"),
    }

    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind the tablet listener");
    let address = listener.local_addr().expect("tablet address");
    let transport = format!("wifi:{address}");

    let tablet = Arc::new(
        SimTablet::with_modes("Wi-Fi Tab", vec![tablet_mode()]).expect("simulated tablet"),
    );
    let (sas_tx, sas_rx) = mpsc::channel();
    let (proceed_tx, proceed_rx) = mpsc::channel();
    let (ready_tx, ready_rx) = mpsc::channel();

    let tablet_for_thread = Arc::clone(&tablet);
    let tablet_thread = thread::spawn(move || {
        let (stream, _) = listener.accept().expect("pairing connection");
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .expect("pairing timeout");
        let pending = tablet_for_thread
            .pair(Box::new(stream), libretab_core::Role::Responder)
            .expect("tablet pair");
        sas_tx
            .send(pending.sas().as_string())
            .expect("send tablet code");
        proceed_rx
            .recv_timeout(Duration::from_secs(10))
            .expect("user confirmed pairing");
        run_tablet_session(pending.confirm(), &host_public, &ready_tx);

        let (stream, _) = listener.accept().expect("reconnect connection");
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .expect("reconnect timeout");
        let session = tablet_for_thread
            .reconnect(Box::new(stream), libretab_core::Role::Responder, None)
            .expect("tablet reconnect");
        run_tablet_session(session, &host_public, &ready_tx);
    });

    let target = DeviceTarget::Wifi {
        address: address.to_string(),
    };
    let challenge = match call(
        &socket_path,
        IpcRequest::Pair {
            target: target.clone(),
        },
    ) {
        IpcResponse::PairChallenge(challenge) => challenge,
        other => panic!("unexpected pair response: {other:?}"),
    };
    let tablet_code = sas_rx
        .recv_timeout(Duration::from_secs(10))
        .expect("tablet pairing code");
    assert_eq!(challenge.code, tablet_code);
    assert_eq!(challenge.device_name, "Wi-Fi Tab");

    let connected = match call(
        &socket_path,
        IpcRequest::ConfirmPair {
            pairing_id: challenge.pairing_id,
            accept: true,
        },
    ) {
        IpcResponse::Connected(info) => info,
        other => panic!("unexpected confirm response: {other:?}"),
    };
    assert_eq!(connected.transport, transport);
    proceed_tx.send(()).expect("let tablet confirm");
    ready_rx
        .recv_timeout(Duration::from_secs(10))
        .expect("tablet saw pong and video over Wi-Fi");

    // A Wi-Fi pairing stores the key but no ADB serial.
    match call(&socket_path, IpcRequest::Status) {
        IpcResponse::Status(status) => {
            assert_eq!(status.paired_peers.len(), 1);
            assert!(
                status.paired_peers[0].adb_serial.is_none(),
                "a DHCP address is not an ADB serial"
            );
        }
        other => panic!("unexpected status response: {other:?}"),
    }

    assert_ok(call(&socket_path, IpcRequest::Disconnect));
    wait_for(
        || {
            matches!(
                call(&socket_path, IpcRequest::Status),
                IpcResponse::Status(status) if status.state == ConnectionState::Idle
            )
        },
        Duration::from_secs(10),
        "idle after Wi-Fi disconnect",
    );

    // Discovery is off, so this exercises the "one stored peer" fallback: the
    // address alone cannot name the key before the handshake.
    match call(&socket_path, IpcRequest::Connect { target }) {
        IpcResponse::Connected(info) => assert_eq!(info.transport, transport),
        other => panic!("unexpected reconnect response: {other:?}"),
    }
    ready_rx
        .recv_timeout(Duration::from_secs(10))
        .expect("tablet saw video after the Wi-Fi reconnect");
    assert_ok(call(&socket_path, IpcRequest::Disconnect));

    assert_ok(call(&socket_path, IpcRequest::Shutdown));
    daemon.join().expect("daemon thread");
    tablet_thread.join().expect("tablet thread");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A session that ends without an IPC `disconnect` (the tablet app was killed,
/// Wi-Fi dropped, or the cable came out) must free the daemon to start a new
/// one. `status` reported idle but `connect` used to answer "already connected"
/// until the daemon restarted (B-063).
#[test]
fn daemon_reaps_a_session_that_ends_by_itself() {
    let dir = temp_dir("reap");
    let data_dir = dir.join("data");
    let socket_path = dir.join("daemon.sock");

    let config = DaemonConfig {
        data_dir: data_dir.clone(),
        socket_path: socket_path.clone(),
        adb: AdbClient::new("127.0.0.1:1".parse().expect("literal address")),
        wifi: false,
        display: DisplayKind::Fake,
    };
    let daemon = thread::spawn(move || libretab_daemon::run(config).expect("daemon run"));

    wait_for(
        || socket_path.exists() && data_dir.join("host.key").exists(),
        Duration::from_secs(10),
        "daemon socket and host key",
    );
    let host_public = host_public_key(&data_dir.join("host.key"));

    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind the tablet listener");
    let address = listener.local_addr().expect("tablet address");
    let transport = format!("wifi:{address}");
    let target = DeviceTarget::Wifi {
        address: address.to_string(),
    };

    let tablet = Arc::new(
        SimTablet::with_modes("Wi-Fi Tab", vec![tablet_mode()]).expect("simulated tablet"),
    );
    let (sas_tx, sas_rx) = mpsc::channel();
    let (proceed_tx, proceed_rx) = mpsc::channel();
    let (ready_tx, ready_rx) = mpsc::channel();
    let (again_tx, again_rx) = mpsc::channel();

    let tablet_for_thread = Arc::clone(&tablet);
    let tablet_thread = thread::spawn(move || {
        let (stream, _) = listener.accept().expect("pairing connection");
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .expect("pairing timeout");
        let pending = tablet_for_thread
            .pair(Box::new(stream), libretab_core::Role::Responder)
            .expect("tablet pair");
        sas_tx
            .send(pending.sas().as_string())
            .expect("send tablet code");
        proceed_rx
            .recv_timeout(Duration::from_secs(10))
            .expect("user confirmed pairing");
        run_tablet_session_until_ready(pending.confirm(), &host_public, &ready_tx);

        // The socket is closed now. The host must notice on its own and let
        // the stored peer reconnect.
        let (stream, _) = listener.accept().expect("reconnect after the drop");
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .expect("reconnect timeout");
        let session = tablet_for_thread
            .reconnect(Box::new(stream), libretab_core::Role::Responder, None)
            .expect("tablet reconnect");
        run_tablet_session(session, &host_public, &again_tx);
    });

    let challenge = match call(
        &socket_path,
        IpcRequest::Pair {
            target: target.clone(),
        },
    ) {
        IpcResponse::PairChallenge(challenge) => challenge,
        other => panic!("unexpected pair response: {other:?}"),
    };
    let tablet_code = sas_rx
        .recv_timeout(Duration::from_secs(10))
        .expect("tablet pairing code");
    assert_eq!(challenge.code, tablet_code);
    let connected = match call(
        &socket_path,
        IpcRequest::ConfirmPair {
            pairing_id: challenge.pairing_id,
            accept: true,
        },
    ) {
        IpcResponse::Connected(info) => info,
        other => panic!("unexpected confirm response: {other:?}"),
    };
    assert_eq!(connected.transport, transport);
    proceed_tx.send(()).expect("let tablet confirm");
    ready_rx
        .recv_timeout(Duration::from_secs(10))
        .expect("tablet saw pong and video");

    wait_for(
        || {
            matches!(
                call(&socket_path, IpcRequest::Status),
                IpcResponse::Status(status) if status.state == ConnectionState::Idle
            )
        },
        Duration::from_secs(10),
        "idle after the tablet vanished",
    );

    // Before the fix this answered "already connected; disconnect first".
    match call(&socket_path, IpcRequest::Connect { target }) {
        IpcResponse::Connected(info) => assert_eq!(info.transport, transport),
        other => panic!("unexpected reconnect response: {other:?}"),
    }
    again_rx
        .recv_timeout(Duration::from_secs(10))
        .expect("tablet saw video after the session was reaped");

    assert_ok(call(&socket_path, IpcRequest::Disconnect));
    assert_ok(call(&socket_path, IpcRequest::Shutdown));
    daemon.join().expect("daemon thread");
    tablet_thread.join().expect("tablet thread");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A tablet that stops reading (radio off, out of range, asleep) must not leave
/// the daemon claiming a live stream for the kernel's multi-minute TCP
/// retransmission window. The session socket's write timeout ends it, and the
/// reaper then allows a new connection (B-064).
#[test]
fn daemon_ends_a_session_when_the_peer_stops_reading() {
    let dir = temp_dir("stalled");
    let data_dir = dir.join("data");
    let socket_path = dir.join("daemon.sock");

    let config = DaemonConfig {
        data_dir: data_dir.clone(),
        socket_path: socket_path.clone(),
        adb: AdbClient::new("127.0.0.1:1".parse().expect("literal address")),
        wifi: false,
        display: DisplayKind::Fake,
    };
    let daemon = thread::spawn(move || libretab_daemon::run(config).expect("daemon run"));

    wait_for(
        || socket_path.exists() && data_dir.join("host.key").exists(),
        Duration::from_secs(10),
        "daemon socket and host key",
    );
    let host_public = host_public_key(&data_dir.join("host.key"));

    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind the tablet listener");
    let address = listener.local_addr().expect("tablet address");
    let transport = format!("wifi:{address}");
    let target = DeviceTarget::Wifi {
        address: address.to_string(),
    };

    let tablet = Arc::new(
        SimTablet::with_modes("Wi-Fi Tab", vec![tablet_mode()]).expect("simulated tablet"),
    );
    let (sas_tx, sas_rx) = mpsc::channel();
    let (proceed_tx, proceed_rx) = mpsc::channel();
    let (ready_tx, ready_rx) = mpsc::channel();
    let (stall_tx, stall_rx) = mpsc::channel();
    let (again_tx, again_rx) = mpsc::channel();

    let tablet_for_thread = Arc::clone(&tablet);
    let tablet_thread = thread::spawn(move || {
        let (stream, _) = listener.accept().expect("pairing connection");
        // A tiny receive buffer fills the host's send path in well under a
        // second instead of leaving the test at the mercy of buffer autotuning.
        socket2::SockRef::from(&stream)
            .set_recv_buffer_size(4096)
            .expect("small receive buffer");
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .expect("pairing timeout");
        let pending = tablet_for_thread
            .pair(Box::new(stream), libretab_core::Role::Responder)
            .expect("tablet pair");
        sas_tx
            .send(pending.sas().as_string())
            .expect("send tablet code");
        proceed_rx
            .recv_timeout(Duration::from_secs(10))
            .expect("user confirmed pairing");
        let stalled = run_tablet_session_until_ready(pending.confirm(), &host_public, &ready_tx);
        // Keep the socket open but stop reading: the host's writes fill the
        // buffers and block, exactly like a tablet whose Wi-Fi vanished.
        stall_rx
            .recv_timeout(Duration::from_secs(120))
            .expect("test observed the session end");
        drop(stalled);

        let (stream, _) = listener.accept().expect("reconnect after the timeout");
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .expect("reconnect timeout");
        let session = tablet_for_thread
            .reconnect(Box::new(stream), libretab_core::Role::Responder, None)
            .expect("tablet reconnect");
        run_tablet_session(session, &host_public, &again_tx);
    });

    let challenge = match call(
        &socket_path,
        IpcRequest::Pair {
            target: target.clone(),
        },
    ) {
        IpcResponse::PairChallenge(challenge) => challenge,
        other => panic!("unexpected pair response: {other:?}"),
    };
    let tablet_code = sas_rx
        .recv_timeout(Duration::from_secs(10))
        .expect("tablet pairing code");
    assert_eq!(challenge.code, tablet_code);
    let connected = match call(
        &socket_path,
        IpcRequest::ConfirmPair {
            pairing_id: challenge.pairing_id,
            accept: true,
        },
    ) {
        IpcResponse::Connected(info) => info,
        other => panic!("unexpected confirm response: {other:?}"),
    };
    assert_eq!(connected.transport, transport);
    proceed_tx.send(()).expect("let tablet confirm");
    ready_rx
        .recv_timeout(Duration::from_secs(10))
        .expect("tablet saw pong and video");

    wait_for(
        || {
            matches!(
                call(&socket_path, IpcRequest::Status),
                IpcResponse::Status(status) if status.state == ConnectionState::Idle
            )
        },
        // The kernel buffers can hold around fifteen seconds of this
        // compressible test pattern before the write blocks; without the write
        // timeout the session would instead hang for the kernel's
        // retransmission window, which is minutes.
        Duration::from_secs(60),
        "idle after the tablet stopped reading",
    );

    stall_tx.send(()).expect("release the stalled tablet");
    match call(&socket_path, IpcRequest::Connect { target }) {
        IpcResponse::Connected(info) => assert_eq!(info.transport, transport),
        other => panic!("unexpected reconnect response: {other:?}"),
    }
    again_rx
        .recv_timeout(Duration::from_secs(10))
        .expect("tablet saw video after the timeout");

    assert_ok(call(&socket_path, IpcRequest::Disconnect));
    assert_ok(call(&socket_path, IpcRequest::Shutdown));
    daemon.join().expect("daemon thread");
    tablet_thread.join().expect("tablet thread");
    let _ = std::fs::remove_dir_all(&dir);
}
