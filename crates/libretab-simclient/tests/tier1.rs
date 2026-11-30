//! Tier 1 integration tests: a real host session against the simulated tablet.
//!
//! These run over TCP loopback, exercising the same code paths as a real
//! transport: Noise handshake, record framing, chunking and reassembly. They do
//! not need a tablet, a VM or any hardware, so they run in CI.
//!
//! Run with `just sim` (enables the `simclient-tests` feature).

#![cfg(feature = "simclient-tests")]

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::thread;
use std::time::Duration;

use libretab_core::{
    ANDROID_ABSTRACT_SERVICE, AdbClient, BoxedStream, OutgoingQueue, QueuedFrame, Role, Session,
};
use libretab_proto::framing::{Channel, FrameFlags};
use libretab_proto::messages::{
    Capabilities, DisplayMode, Goodbye, GoodbyeReason, Hello, InputCapabilities, MediaCapabilities,
    Message, PROTOCOL_VERSION, Ping, Pong,
};
use libretab_proto::noise::LocalKeypair;
use libretab_simclient::SimTablet;

const TIMEOUT: Duration = Duration::from_secs(10);

fn host_hello() -> Hello {
    Hello {
        version: PROTOCOL_VERSION,
        device_name: "test host".into(),
        capabilities: Capabilities {
            display_modes: vec![DisplayMode {
                width: 2000,
                height: 1200,
                refresh_mhz: 60_000,
            }],
            decoders: Vec::new(),
            input: InputCapabilities {
                touch_points: 0,
                pen: None,
            },
            media: MediaCapabilities {
                camera: false,
                camera_count: 0,
                microphone: false,
                speakers: false,
            },
            app_version: "test".into(),
        },
    }
}

/// A connected loopback pair with timeouts, so a broken test fails instead of
/// hanging CI forever.
fn loopback_pair() -> (TcpStream, TcpStream) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind loopback");
    let addr = listener.local_addr().expect("local addr");
    let client = TcpStream::connect(addr).expect("connect");
    let (server, _) = listener.accept().expect("accept");
    for stream in [&server, &client] {
        stream
            .set_read_timeout(Some(TIMEOUT))
            .expect("read timeout");
        stream
            .set_write_timeout(Some(TIMEOUT))
            .expect("write timeout");
        stream.set_nodelay(true).expect("no delay");
    }
    (server, client)
}

fn patterned_payload(len: usize) -> Vec<u8> {
    (0..len).map(|i| (i % 251) as u8).collect()
}

/// Pair a host keypair with the simulated tablet, with the given roles, and
/// check both sides learned the other's static key.
///
/// Returns both sessions plus the host keypair, which is moved through the
/// worker thread so a test can reconnect with the same identity.
fn pair_sessions(
    host_key: LocalKeypair,
    tablet: &SimTablet,
    host_role: Role,
    tablet_role: Role,
) -> (Session, Session, LocalKeypair) {
    let host_public = host_key.public_key();
    let tablet_public = tablet.public_key();
    let (server, client) = loopback_pair();

    let host_thread = thread::spawn(move || {
        let pending = libretab_core::session::pair(
            Box::new(server) as BoxedStream,
            host_role,
            &host_key,
            host_hello(),
        )
        .expect("host pairing");
        let sas = pending.sas();
        let peer = *pending.peer_static();
        (pending, sas, peer, host_key)
    });

    let tablet_pending = tablet
        .pair(Box::new(client) as BoxedStream, tablet_role)
        .expect("tablet pairing");

    let (host_pending, host_sas, host_peer, host_key) = host_thread.join().expect("host thread");

    assert_eq!(tablet_pending.sas(), host_sas, "codes must match");
    assert_eq!(host_peer, tablet_public, "host learned the tablet key");
    assert_eq!(
        *tablet_pending.peer_static(),
        host_public,
        "tablet learned the host key"
    );

    (host_pending.confirm(), tablet_pending.confirm(), host_key)
}

#[test]
fn pairing_establishes_an_authenticated_session() {
    let tablet = SimTablet::new("Galaxy Tab S6 Lite (sim)").expect("tablet");
    let host_key = LocalKeypair::generate().expect("host key");
    let host_public = host_key.public_key();
    let tablet_public = tablet.public_key();
    let (server, client) = loopback_pair();

    let host_thread = thread::spawn(move || {
        let pending = libretab_core::session::pair(
            Box::new(server) as BoxedStream,
            Role::Responder,
            &host_key,
            host_hello(),
        )
        .expect("host pairing");
        let sas = pending.sas();
        let peer = *pending.peer_static();
        (pending, sas, peer)
    });

    let tablet_pending = tablet
        .pair(Box::new(client) as BoxedStream, Role::Initiator)
        .expect("tablet pairing");
    let (host_pending, host_sas, host_peer) = host_thread.join().expect("host thread");

    assert_eq!(tablet_pending.sas(), host_sas);
    assert_eq!(host_peer, tablet_public);
    assert_eq!(*tablet_pending.peer_static(), host_public);

    let host_session = host_pending.confirm();
    let tablet_session = tablet_pending.confirm();

    assert_eq!(
        host_session.peer_hello().device_name,
        tablet.hello().device_name
    );
    assert_eq!(tablet_session.peer_hello().device_name, "test host");
}

#[test]
fn exchanges_control_messages_and_chunked_video() {
    let tablet = SimTablet::new("sim tablet").expect("tablet");
    let host_key = LocalKeypair::generate().expect("host key");
    let host_public = host_key.public_key();
    let tablet_public = tablet.public_key();
    let (server, client) = loopback_pair();

    let host_thread = thread::spawn(move || {
        let pending = libretab_core::session::pair(
            Box::new(server) as BoxedStream,
            Role::Responder,
            &host_key,
            host_hello(),
        )
        .expect("host pairing");
        let mut session = pending.confirm();

        // Wait for the tablet's ping and answer it.
        match session.recv_message().expect("ping") {
            Message::Ping(Ping { nonce, sent_us }) => {
                session
                    .send_message(&Message::Pong(Pong { nonce, sent_us }))
                    .expect("pong");
            }
            other => panic!("expected ping, got {other:?}"),
        }

        // Send a frame large enough to need several chunks.
        let payload = patterned_payload(200_000);
        session
            .send_frame(Channel::Video, FrameFlags::KEYFRAME, 1_234, &payload)
            .expect("video frame");

        session
    });

    let mut tablet_session = tablet
        .pair(Box::new(client) as BoxedStream, Role::Initiator)
        .expect("tablet pairing")
        .confirm();
    assert_eq!(*tablet_session.peer_static(), host_public);

    tablet_session
        .send_message(&Message::Ping(Ping {
            nonce: 7,
            sent_us: 42,
        }))
        .expect("ping");
    match tablet_session.recv_message().expect("pong") {
        Message::Pong(Pong { nonce, sent_us }) => {
            assert_eq!(nonce, 7);
            assert_eq!(sent_us, 42);
        }
        other => panic!("expected pong, got {other:?}"),
    }

    let frame = tablet_session.recv_frame().expect("video frame");
    assert_eq!(frame.channel, Channel::Video);
    assert_eq!(frame.frame_id, 0);
    assert_eq!(frame.pts_us, 1_234);
    assert!(frame.is_keyframe());
    assert_eq!(frame.payload, patterned_payload(200_000));

    let host_session = host_thread.join().expect("host thread");
    assert_eq!(*host_session.peer_static(), tablet_public);
}

#[test]
fn sender_queue_puts_control_and_input_before_video() {
    let tablet = SimTablet::new("sim tablet").expect("tablet");
    let host_key = LocalKeypair::generate().expect("host key");
    let (mut host, mut tablet_session, _) =
        pair_sessions(host_key, &tablet, Role::Initiator, Role::Responder);

    // Push the media frame first: priority must reorder it after control/input.
    let mut queue = OutgoingQueue::new();
    queue
        .push(QueuedFrame::new(
            Channel::Video,
            FrameFlags::KEYFRAME,
            30,
            vec![0xAA; 32],
        ))
        .expect("queue video");
    queue
        .push(QueuedFrame::new(
            Channel::Input,
            FrameFlags::empty(),
            20,
            vec![0xBB; 8],
        ))
        .expect("queue input");
    let ping = Message::Ping(Ping {
        nonce: 7,
        sent_us: 10,
    })
    .encode()
    .expect("encode ping");
    queue
        .push(QueuedFrame::new(
            Channel::Control,
            FrameFlags::empty(),
            0,
            ping,
        ))
        .expect("queue control");

    assert_eq!(host.flush_queue(&mut queue).expect("flush"), 3);

    let control = tablet_session.recv_frame().expect("control frame");
    assert_eq!(control.channel, Channel::Control);
    assert!(matches!(
        Message::decode(&control.payload).expect("control message"),
        Message::Ping(Ping {
            nonce: 7,
            sent_us: 10
        })
    ));

    let input = tablet_session.recv_frame().expect("input frame");
    assert_eq!(input.channel, Channel::Input);
    assert_eq!(input.pts_us, 20);
    assert_eq!(input.payload, vec![0xBB; 8]);

    let video = tablet_session.recv_frame().expect("video frame");
    assert_eq!(video.channel, Channel::Video);
    assert!(video.is_keyframe());
    assert_eq!(video.pts_us, 30);
    assert_eq!(video.payload, vec![0xAA; 32]);
}

#[test]
fn reconnect_after_pairing_skips_the_numeric_code() {
    let tablet = SimTablet::new("sim tablet").expect("tablet");
    let host_key = LocalKeypair::generate().expect("host key");
    let host_public = host_key.public_key();

    // First pair (and throw the sessions away), as an app restart would.
    let (host, tablet_session, host_key) =
        pair_sessions(host_key, &tablet, Role::Initiator, Role::Responder);
    assert_eq!(*host.peer_static(), tablet.public_key());
    assert_eq!(*tablet_session.peer_static(), host_public);
    drop(host);
    drop(tablet_session);

    // Reconnect with the stored keys.
    let tablet_public = tablet.public_key();
    let (server, client) = loopback_pair();

    let host_thread = thread::spawn(move || {
        libretab_core::session::reconnect(
            Box::new(server) as BoxedStream,
            Role::Initiator,
            &host_key,
            Some(&tablet_public),
            host_hello(),
        )
        .expect("host reconnect")
    });

    let mut tablet_session = tablet
        .reconnect(Box::new(client) as BoxedStream, Role::Responder, None)
        .expect("tablet reconnect");

    // The responder side learns the initiator's key and must verify it.
    assert_eq!(*tablet_session.peer_static(), host_public);
    tablet_session
        .send_message(&Message::Goodbye(Goodbye {
            reason: GoodbyeReason::UserRequested,
        }))
        .expect("goodbye");

    let mut host_session = host_thread.join().expect("host thread");
    assert_eq!(*host_session.peer_static(), tablet.public_key());
    assert_eq!(
        host_session.peer_hello().device_name,
        tablet.hello().device_name
    );
    match host_session.recv_message().expect("goodbye") {
        Message::Goodbye(_) => {}
        other => panic!("expected goodbye, got {other:?}"),
    }
}

#[test]
fn either_side_can_be_the_noise_initiator() {
    let tablet = SimTablet::new("sim tablet").expect("tablet");
    let host_key = LocalKeypair::generate().expect("host key");
    let host_public = host_key.public_key();

    // Pair first so both sides have a stored identity.
    let (host, tablet_session, host_key) =
        pair_sessions(host_key, &tablet, Role::Responder, Role::Initiator);
    assert_eq!(*host.peer_static(), tablet.public_key());
    assert_eq!(*tablet_session.peer_static(), host_public);
    drop(host);
    drop(tablet_session);

    // This time the tablet opens the stream and is the Noise initiator.
    let (server, client) = loopback_pair();
    let host_thread = thread::spawn(move || {
        libretab_core::session::reconnect(
            Box::new(server) as BoxedStream,
            Role::Responder,
            &host_key,
            None,
            host_hello(),
        )
        .expect("host reconnect")
    });

    let tablet_session = tablet
        .reconnect(
            Box::new(client) as BoxedStream,
            Role::Initiator,
            Some(&host_public),
        )
        .expect("tablet reconnect");
    assert_eq!(*tablet_session.peer_static(), host_public);

    let host_session = host_thread.join().expect("host thread");
    assert_eq!(*host_session.peer_static(), tablet.public_key());
}

/// Read one length-prefixed ADB request (`%04x` length + bytes).
fn read_adb_request(stream: &mut TcpStream) -> String {
    let mut prefix = [0u8; 4];
    stream.read_exact(&mut prefix).expect("adb length prefix");
    let text = std::str::from_utf8(&prefix).expect("hex prefix");
    let len = usize::from_str_radix(text, 16).expect("hex length");
    let mut payload = vec![0u8; len];
    stream.read_exact(&mut payload).expect("adb request");
    String::from_utf8(payload).expect("utf-8 request")
}

#[test]
fn adb_transport_opens_the_app_socket_and_pairs() {
    let tablet = SimTablet::new("sim tablet over adb").expect("tablet");
    let tablet_public = tablet.public_key();
    let host_key = LocalKeypair::generate().expect("host key");
    let host_public = host_key.public_key();

    // Stand up a mock ADB server on loopback. After the two control exchanges
    // it becomes the tablet's end of the session.
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind");
    let adb_address = listener.local_addr().expect("addr");
    let tablet_thread = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        assert_eq!(read_adb_request(&mut stream), "host:transport:SERIAL");
        stream.write_all(b"OKAY").expect("okay");

        assert_eq!(read_adb_request(&mut stream), ANDROID_ABSTRACT_SERVICE);
        stream.write_all(b"OKAY").expect("okay");

        stream
            .set_read_timeout(Some(TIMEOUT))
            .expect("read timeout");
        stream
            .set_write_timeout(Some(TIMEOUT))
            .expect("write timeout");
        stream.set_nodelay(true).expect("no delay");

        let pending = tablet
            .pair(Box::new(stream) as BoxedStream, Role::Initiator)
            .expect("tablet pairing");
        let sas = pending.sas();
        let peer = *pending.peer_static();
        (pending, sas, peer)
    });

    let host_stream = AdbClient::new(adb_address)
        .open("SERIAL")
        .expect("open app socket");
    let host_pending = libretab_core::session::pair(
        Box::new(host_stream) as BoxedStream,
        Role::Responder,
        &host_key,
        host_hello(),
    )
    .expect("host pairing");

    let (tablet_pending, tablet_sas, host_peer) = tablet_thread.join().expect("tablet thread");
    assert_eq!(host_pending.sas(), tablet_sas, "codes must match");
    assert_eq!(host_peer, host_public, "tablet learned the host key");
    assert_eq!(*host_pending.peer_static(), tablet_public);

    let mut host_session = host_pending.confirm();
    let mut tablet_session = tablet_pending.confirm();
    host_session
        .send_message(&Message::Ping(Ping {
            nonce: 1,
            sent_us: 2,
        }))
        .expect("ping");
    match tablet_session.recv_message().expect("ping") {
        Message::Ping(Ping { nonce, sent_us }) => {
            assert_eq!(nonce, 1);
            assert_eq!(sent_us, 2);
        }
        other => panic!("expected ping, got {other:?}"),
    }
}
