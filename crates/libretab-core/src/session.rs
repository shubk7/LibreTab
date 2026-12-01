//! Handshake and framed session over a byte stream.
//!
//! Wire framing on top of a transport:
//!
//! ```text
//! u16 length (LE) | Noise handshake message   (during the handshake)
//! u16 length (LE) | Noise transport message   (after the handshake)
//! ```
//!
//! The length prefix is 2 bytes because a Noise message can never exceed
//! 65535 bytes (the protocol limit). Every transport record contains exactly one
//! chunk (see [`libretab_proto::framing`]).
//!
//! The handshake is driven synchronously: whichever side opened the stream calls
//! [`pair`] or [`reconnect`] and both sides run the same loop, writing when it
//! is their turn and reading otherwise.

use core::fmt;
use std::sync::{Arc, Mutex, PoisonError};

use libretab_proto::framing::{
    Channel, Chunk, Chunker, Frame, FrameFlags, HEADER_LEN, MAX_CHUNK_PAYLOAD, Reassembler,
};
use libretab_proto::messages::{Hello, Message};
use libretab_proto::noise::{
    LocalKeypair, MAX_NOISE_MESSAGE, NOISE_TAG_LEN, Pairing, Reconnect, SasCode, SessionKeys,
    Transport,
};

use crate::error::{Error, Result};
use crate::outbound::{OutgoingQueue, QueuedFrame};
use crate::transport::BoxedStream;

/// Length of the record length prefix, in bytes.
pub const RECORD_LENGTH_PREFIX: usize = 2;

/// Which side opened the connection.
///
/// The side that opened the stream is the Noise initiator (see PROTOCOL.md).
/// Either side may initiate because both store each other's static keys after
/// pairing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// Opened the connection and speaks first.
    Initiator,
    /// Accepted the connection and answers.
    Responder,
}

/// First-time pairing over `stream`.
///
/// This performs the `XX` handshake and stops. The caller must show
/// [`PendingPairing::sas`] on both screens, and only call
/// [`PendingPairing::confirm`] after the user confirmed that the codes match.
/// Dropping the value is the reject path: the peer's key is not returned for
/// storage.
///
/// This call blocks until the peer answers. The caller owns timeouts and rate
/// limiting: set a read timeout on the transport (and bound the whole call) so
/// a silent peer cannot hold the thread forever, and limit attempts before
/// calling this.
///
/// # Errors
/// Returns an error if the stream fails, the handshake is invalid, or the peer
/// speaks an incompatible protocol version.
pub fn pair(
    stream: BoxedStream,
    role: Role,
    local: &LocalKeypair,
    hello: Hello,
) -> Result<PendingPairing> {
    let mut pairing = match role {
        Role::Initiator => Pairing::initiator(local, hello)?,
        Role::Responder => Pairing::responder(local, hello)?,
    };
    let mut stream = stream;
    drive(&mut pairing, stream.as_mut())?;
    let outcome = pairing.finish()?;
    let session_keys = outcome.session;
    Ok(PendingPairing {
        sas: outcome.sas,
        peer_hello: session_keys.peer_hello,
        peer_static: session_keys.peer_static,
        stream,
        transport: session_keys.transport,
    })
}

/// Reconnect to a previously paired peer over `stream` using Noise `IK`.
///
/// The initiator must pass the stored `peer_static`; the responder learns the
/// initiator's key from the handshake. A responder that already knows the
/// expected key should pass it too, so this function can reject a mismatch.
/// **The responder must otherwise check the returned session's
/// [`Session::peer_static`] against its pairing store and reject unknown
/// peers.** `IK` authenticates the key, it does not authorize it.
///
/// As with [`pair`], the caller owns timeout and rate limiting; the transport
/// should have a read timeout so an unresponsive peer cannot block forever.
///
/// # Errors
/// Returns an error if the stream fails, the peer is unknown to the initiator
/// (no key supplied), or the handshake is invalid.
pub fn reconnect(
    stream: BoxedStream,
    role: Role,
    local: &LocalKeypair,
    peer_static: Option<&[u8; 32]>,
    hello: Hello,
) -> Result<Session> {
    let mut reconnect = match role {
        Role::Initiator => {
            let peer_static = peer_static.ok_or(Error::MissingPeerKey)?;
            Reconnect::initiator(local, peer_static, hello)?
        }
        Role::Responder => Reconnect::responder(local, hello)?,
    };
    let mut stream = stream;
    drive(&mut reconnect, stream.as_mut())?;
    let session_keys = reconnect.finish()?;

    if let Some(expected) = peer_static {
        if &session_keys.peer_static != expected {
            return Err(Error::PeerKeyMismatch);
        }
    }

    Ok(Session::new(stream, session_keys))
}

/// A completed `XX` pairing, waiting for the user to compare the codes.
pub struct PendingPairing {
    sas: SasCode,
    peer_hello: Hello,
    peer_static: [u8; 32],
    stream: BoxedStream,
    transport: Transport,
}

impl PendingPairing {
    /// The six-digit code to display on both screens.
    #[must_use]
    pub const fn sas(&self) -> SasCode {
        self.sas
    }

    /// The peer's authenticated hello payload.
    #[must_use]
    pub const fn peer_hello(&self) -> &Hello {
        &self.peer_hello
    }

    /// The peer's authenticated static key. Store it only after
    /// [`PendingPairing::confirm`].
    #[must_use]
    pub const fn peer_static(&self) -> &[u8; 32] {
        &self.peer_static
    }

    /// The user confirmed the codes match; open the session.
    #[must_use]
    pub fn confirm(self) -> Session {
        Session::new(
            self.stream,
            SessionKeys {
                transport: self.transport,
                peer_static: self.peer_static,
                peer_hello: self.peer_hello,
            },
        )
    }
}

impl fmt::Debug for PendingPairing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The SAS is a secret in the log sense: never print it.
        f.debug_struct("PendingPairing")
            .field("sas", &"******")
            .field("peer_hello", &self.peer_hello)
            .field("peer_static", &hex_prefix(&self.peer_static))
            .finish_non_exhaustive()
    }
}

/// An authenticated, encrypted session with framed channels.
pub struct Session {
    stream: BoxedStream,
    transport: Transport,
    reassembler: Reassembler,
    next_frame_id: [u32; Channel::COUNT],
    peer_static: [u8; 32],
    peer_hello: Hello,
    /// Reused plaintext buffer for outgoing chunks (header + payload).
    write_buf: Vec<u8>,
    /// Reused ciphertext buffer for outgoing records.
    record_buf: Vec<u8>,
    /// Reused ciphertext buffer for incoming records.
    in_cipher_buf: Vec<u8>,
    /// Reused plaintext buffer for incoming records.
    in_plain_buf: Vec<u8>,
}

impl Session {
    fn new(stream: BoxedStream, keys: SessionKeys) -> Self {
        Self {
            stream,
            transport: keys.transport,
            reassembler: Reassembler::new(),
            next_frame_id: [0; Channel::COUNT],
            peer_static: keys.peer_static,
            peer_hello: keys.peer_hello,
            write_buf: vec![0u8; HEADER_LEN + MAX_CHUNK_PAYLOAD],
            record_buf: Vec::with_capacity(HEADER_LEN + MAX_CHUNK_PAYLOAD + NOISE_TAG_LEN),
            in_cipher_buf: Vec::with_capacity(MAX_CHUNK_PAYLOAD + NOISE_TAG_LEN),
            in_plain_buf: Vec::with_capacity(HEADER_LEN + MAX_CHUNK_PAYLOAD),
        }
    }

    /// The peer's authenticated static key.
    #[must_use]
    pub const fn peer_static(&self) -> &[u8; 32] {
        &self.peer_static
    }

    /// The peer's authenticated hello payload.
    #[must_use]
    pub const fn peer_hello(&self) -> &Hello {
        &self.peer_hello
    }

    /// Split this session into an independent reader and writer using a cloned
    /// handle to the underlying transport (for example `TcpStream::try_clone()`).
    ///
    /// Handshake reads always stop on an exact record boundary with no buffered
    /// leftovers, so `reader_stream` starts cleanly at the first transport
    /// record. Neither half holds the Noise cipher lock during blocking I/O.
    #[must_use]
    pub fn into_split(self, reader_stream: BoxedStream) -> (SessionReader, SessionWriter) {
        let transport = Arc::new(Mutex::new(self.transport));
        let peer_hello = self.peer_hello;
        let reader = SessionReader {
            stream: reader_stream,
            transport: Arc::clone(&transport),
            reassembler: self.reassembler,
            peer_static: self.peer_static,
            peer_hello: peer_hello.clone(),
            in_cipher_buf: self.in_cipher_buf,
            in_plain_buf: self.in_plain_buf,
        };
        let writer = SessionWriter {
            stream: self.stream,
            transport,
            next_frame_id: self.next_frame_id,
            peer_static: self.peer_static,
            peer_hello,
            write_buf: self.write_buf,
            record_buf: self.record_buf,
        };
        (reader, writer)
    }

    /// Send one logical frame on `channel`, splitting it into chunks as needed.
    ///
    /// The frame id is allocated per channel, starting at zero.
    ///
    /// # Errors
    /// Fails if the payload exceeds the protocol's frame limit or the stream
    /// fails. The session is unusable after an I/O error.
    pub fn send_frame(
        &mut self,
        channel: Channel,
        flags: FrameFlags,
        pts_us: u64,
        payload: &[u8],
    ) -> Result<()> {
        let Session {
            stream,
            transport,
            next_frame_id,
            write_buf,
            record_buf,
            ..
        } = self;
        let frame_id = alloc_frame_id(next_frame_id, channel)?;
        let chunker = Chunker::new(channel, flags, frame_id, pts_us, payload, MAX_CHUNK_PAYLOAD)?;
        send_chunks(
            stream.as_mut(),
            write_buf.as_mut_slice(),
            record_buf,
            chunker,
            |plain, cipher| transport.encrypt(plain, cipher),
        )
    }

    /// Send a control message.
    ///
    /// # Errors
    /// See [`Session::send_frame`] and [`Message::encode`].
    pub fn send_message(&mut self, message: &Message) -> Result<()> {
        let encoded = message.encode()?;
        self.send_frame(Channel::Control, FrameFlags::empty(), 0, &encoded)
    }

    /// Send one frame that was waiting in an [`OutgoingQueue`].
    ///
    /// # Errors
    /// See [`Session::send_frame`].
    pub fn send_queued(&mut self, frame: QueuedFrame) -> Result<()> {
        self.send_frame(frame.channel, frame.flags, frame.pts_us, &frame.payload)
    }

    /// Send every frame currently queued, highest priority first.
    ///
    /// Returns the number of frames sent. A writer thread can call this after
    /// its queue is filled; it still has to send a `KeyframeRequest` itself
    /// when [`OutgoingQueue::take_keyframe_request`] reports a drop.
    ///
    /// # Errors
    /// See [`Session::send_frame`].
    pub fn flush_queue(&mut self, queue: &mut OutgoingQueue) -> Result<usize> {
        let mut sent = 0;
        while let Some(frame) = queue.pop() {
            self.send_queued(frame)?;
            sent += 1;
        }
        Ok(sent)
    }

    /// Receive the next completed logical frame, from any channel.
    ///
    /// Frames arrive in completion order, which may differ from the order the
    /// sender started them in (channels are interleaved on purpose). Dispatch on
    /// [`Frame::channel`]; do not assume only control messages arrive here.
    ///
    /// # Errors
    /// Fails on I/O errors and on malformed chunks, which per protocol close the
    /// connection.
    pub fn recv_frame(&mut self) -> Result<Frame> {
        let Session {
            stream,
            transport,
            reassembler,
            in_cipher_buf,
            in_plain_buf,
            ..
        } = self;
        recv_frame_with(
            stream.as_mut(),
            reassembler,
            in_cipher_buf,
            in_plain_buf,
            |cipher, plain| transport.decrypt(cipher, plain),
        )
    }

    /// Receive the next control message.
    ///
    /// Convenience for tests and simple clients that are not displaying video.
    /// A media or input frame arriving here is an error rather than something to
    /// drop silently.
    ///
    /// # Errors
    /// See [`Session::recv_frame`] and [`Message::decode`].
    pub fn recv_message(&mut self) -> Result<Message> {
        let frame = self.recv_frame()?;
        if frame.channel != Channel::Control {
            return Err(Error::UnexpectedChannel(frame.channel));
        }
        Ok(Message::decode(&frame.payload)?)
    }

    /// Rotate the session keys. Both peers must call this at the same record
    /// boundary.
    pub fn rekey(&mut self) {
        self.transport.rekey();
    }

    /// Send a `Goodbye` message and close the stream.
    ///
    /// # Errors
    /// Returns an error only if writing the goodbye fails; the connection is
    /// considered closed either way.
    pub fn goodbye(&mut self, reason: libretab_proto::messages::GoodbyeReason) -> Result<()> {
        self.send_message(&Message::Goodbye(libretab_proto::messages::Goodbye {
            reason,
        }))
    }
}

/// Reading half of a split [`Session`], safe to move to a dedicated reader thread.
pub struct SessionReader {
    stream: BoxedStream,
    transport: Arc<Mutex<Transport>>,
    reassembler: Reassembler,
    peer_static: [u8; 32],
    peer_hello: Hello,
    in_cipher_buf: Vec<u8>,
    in_plain_buf: Vec<u8>,
}

impl SessionReader {
    /// The peer's authenticated static key.
    #[must_use]
    pub const fn peer_static(&self) -> &[u8; 32] {
        &self.peer_static
    }

    /// The peer's authenticated hello payload.
    #[must_use]
    pub const fn peer_hello(&self) -> &Hello {
        &self.peer_hello
    }

    /// Receive the next completed logical frame, from any channel.
    ///
    /// # Errors
    /// See [`Session::recv_frame`].
    pub fn recv_frame(&mut self) -> Result<Frame> {
        let Self {
            stream,
            transport,
            reassembler,
            in_cipher_buf,
            in_plain_buf,
            ..
        } = self;
        recv_frame_with(
            stream.as_mut(),
            reassembler,
            in_cipher_buf,
            in_plain_buf,
            |cipher, plain| {
                transport
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .decrypt(cipher, plain)
            },
        )
    }

    /// Receive the next control message.
    ///
    /// # Errors
    /// See [`Session::recv_message`].
    pub fn recv_message(&mut self) -> Result<Message> {
        let frame = self.recv_frame()?;
        if frame.channel != Channel::Control {
            return Err(Error::UnexpectedChannel(frame.channel));
        }
        Ok(Message::decode(&frame.payload)?)
    }
}

impl fmt::Debug for SessionReader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SessionReader")
            .field("peer_device", &self.peer_hello.device_name)
            .field("peer_static", &hex_prefix(&self.peer_static))
            .finish_non_exhaustive()
    }
}

/// Writing half of a split [`Session`], safe to move to a dedicated pipeline/writer thread.
pub struct SessionWriter {
    stream: BoxedStream,
    transport: Arc<Mutex<Transport>>,
    next_frame_id: [u32; Channel::COUNT],
    peer_static: [u8; 32],
    peer_hello: Hello,
    write_buf: Vec<u8>,
    record_buf: Vec<u8>,
}

impl SessionWriter {
    /// The peer's authenticated static key.
    #[must_use]
    pub const fn peer_static(&self) -> &[u8; 32] {
        &self.peer_static
    }

    /// The peer's authenticated hello payload.
    #[must_use]
    pub const fn peer_hello(&self) -> &Hello {
        &self.peer_hello
    }

    /// Send one logical frame on `channel`.
    ///
    /// # Errors
    /// See [`Session::send_frame`].
    pub fn send_frame(
        &mut self,
        channel: Channel,
        flags: FrameFlags,
        pts_us: u64,
        payload: &[u8],
    ) -> Result<()> {
        let Self {
            stream,
            transport,
            next_frame_id,
            write_buf,
            record_buf,
            ..
        } = self;
        let frame_id = alloc_frame_id(next_frame_id, channel)?;
        let chunker = Chunker::new(channel, flags, frame_id, pts_us, payload, MAX_CHUNK_PAYLOAD)?;
        send_chunks(
            stream.as_mut(),
            write_buf.as_mut_slice(),
            record_buf,
            chunker,
            |plain, cipher| {
                transport
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .encrypt(plain, cipher)
            },
        )
    }

    /// Send a control message.
    ///
    /// # Errors
    /// See [`Session::send_message`].
    pub fn send_message(&mut self, message: &Message) -> Result<()> {
        let encoded = message.encode()?;
        self.send_frame(Channel::Control, FrameFlags::empty(), 0, &encoded)
    }

    /// Send one queued frame.
    ///
    /// # Errors
    /// See [`Session::send_queued`].
    pub fn send_queued(&mut self, frame: QueuedFrame) -> Result<()> {
        self.send_frame(frame.channel, frame.flags, frame.pts_us, &frame.payload)
    }

    /// Send every frame currently queued in `queue`, highest priority first.
    ///
    /// # Errors
    /// See [`Session::flush_queue`].
    pub fn flush_queue(&mut self, queue: &mut OutgoingQueue) -> Result<usize> {
        let mut sent = 0;
        while let Some(frame) = queue.pop() {
            self.send_queued(frame)?;
            sent += 1;
        }
        Ok(sent)
    }

    /// Send a `Goodbye` message.
    ///
    /// # Errors
    /// See [`Session::goodbye`].
    pub fn goodbye(&mut self, reason: libretab_proto::messages::GoodbyeReason) -> Result<()> {
        self.send_message(&Message::Goodbye(libretab_proto::messages::Goodbye {
            reason,
        }))
    }
}

impl fmt::Debug for SessionWriter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SessionWriter")
            .field("peer_device", &self.peer_hello.device_name)
            .field("peer_static", &hex_prefix(&self.peer_static))
            .field("next_frame_id", &self.next_frame_id)
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for Session {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Session")
            .field("peer_device", &self.peer_hello.device_name)
            .field("peer_static", &hex_prefix(&self.peer_static))
            .field("next_frame_id", &self.next_frame_id)
            .finish_non_exhaustive()
    }
}

/// The common control flow of `Pairing` and `Reconnect`.
trait HandshakeFlow {
    fn is_my_turn(&self) -> bool;
    fn is_finished(&self) -> bool;
    fn write_next(&mut self) -> Result<Vec<u8>>;
    fn read(&mut self, message: &[u8]) -> Result<()>;
}

impl HandshakeFlow for Pairing {
    fn is_my_turn(&self) -> bool {
        Pairing::is_my_turn(self)
    }

    fn is_finished(&self) -> bool {
        Pairing::is_finished(self)
    }

    fn write_next(&mut self) -> Result<Vec<u8>> {
        Ok(Pairing::write_next(self)?)
    }

    fn read(&mut self, message: &[u8]) -> Result<()> {
        Ok(Pairing::read(self, message)?)
    }
}

impl HandshakeFlow for Reconnect {
    fn is_my_turn(&self) -> bool {
        Reconnect::is_my_turn(self)
    }

    fn is_finished(&self) -> bool {
        Reconnect::is_finished(self)
    }

    fn write_next(&mut self) -> Result<Vec<u8>> {
        Ok(Reconnect::write_next(self)?)
    }

    fn read(&mut self, message: &[u8]) -> Result<()> {
        Ok(Reconnect::read(self, message)?)
    }
}

fn drive(
    handshake: &mut impl HandshakeFlow,
    stream: &mut dyn crate::transport::ByteStream,
) -> Result<()> {
    while !handshake.is_finished() {
        if handshake.is_my_turn() {
            let message = handshake.write_next()?;
            write_handshake_message(stream, &message)?;
        } else {
            let message = read_handshake_message(stream)?;
            handshake.read(&message)?;
        }
    }
    Ok(())
}

fn write_handshake_message(
    stream: &mut dyn crate::transport::ByteStream,
    message: &[u8],
) -> Result<()> {
    if message.len() > MAX_NOISE_MESSAGE {
        return Err(Error::HandshakeMessageTooLarge(message.len()));
    }
    // Cannot fail: the length was just checked against MAX_NOISE_MESSAGE, which
    // is u16::MAX.
    let len =
        u16::try_from(message.len()).map_err(|_| Error::HandshakeMessageTooLarge(message.len()))?;
    stream.write_all(&len.to_le_bytes())?;
    stream.write_all(message)?;
    stream.flush()?;
    Ok(())
}

fn read_handshake_message(stream: &mut dyn crate::transport::ByteStream) -> Result<Vec<u8>> {
    let len = read_length_prefix(stream)?;
    if len == 0 || len > MAX_NOISE_MESSAGE {
        return Err(Error::InvalidRecordLength(len));
    }
    let mut message = vec![0u8; len];
    read_exact(stream, &mut message)?;
    Ok(message)
}

fn alloc_frame_id(next_frame_id: &mut [u32; Channel::COUNT], channel: Channel) -> Result<u32> {
    let slot = usize::from(channel.as_u8());
    let frame_id = next_frame_id
        .get(slot)
        .copied()
        .ok_or(Error::UnexpectedChannel(channel))?;
    if let Some(next) = next_frame_id.get_mut(slot) {
        *next = next.wrapping_add(1);
    }
    Ok(frame_id)
}

fn send_chunks(
    stream: &mut dyn crate::transport::ByteStream,
    write_buf: &mut [u8],
    record_buf: &mut Vec<u8>,
    chunker: Chunker<'_>,
    mut encrypt: impl FnMut(&[u8], &mut [u8]) -> libretab_proto::Result<usize>,
) -> Result<()> {
    for chunk in chunker {
        let plain_len = chunk.encode_to(write_buf)?;
        let plaintext = &write_buf[..plain_len];
        record_buf.clear();
        record_buf.resize(plaintext.len() + NOISE_TAG_LEN, 0);
        let len = encrypt(plaintext, record_buf)?;
        // Cannot fail: a Noise message is at most 65535 bytes.
        let prefix = u16::try_from(len).map_err(|_| Error::InvalidRecordLength(len))?;
        stream.write_all(&prefix.to_le_bytes())?;
        stream.write_all(&record_buf[..len])?;
        stream.flush()?;
    }
    Ok(())
}

fn recv_frame_with(
    stream: &mut dyn crate::transport::ByteStream,
    reassembler: &mut Reassembler,
    in_cipher_buf: &mut Vec<u8>,
    in_plain_buf: &mut Vec<u8>,
    mut decrypt: impl FnMut(&[u8], &mut [u8]) -> libretab_proto::Result<usize>,
) -> Result<Frame> {
    loop {
        let len = read_length_prefix(stream)?;
        if !(NOISE_TAG_LEN..=MAX_NOISE_MESSAGE).contains(&len) {
            return Err(Error::InvalidRecordLength(len));
        }

        in_cipher_buf.resize(len, 0);
        read_exact(stream, in_cipher_buf)?;

        in_plain_buf.resize(len - NOISE_TAG_LEN, 0);
        let plaintext_len = decrypt(in_cipher_buf, in_plain_buf)?;
        in_plain_buf.truncate(plaintext_len);

        let chunk = Chunk::parse(in_plain_buf)?;
        if let Some(frame) = reassembler.push(chunk)? {
            return Ok(frame);
        }
    }
}

fn read_length_prefix(stream: &mut dyn crate::transport::ByteStream) -> Result<usize> {
    let mut prefix = [0u8; RECORD_LENGTH_PREFIX];
    read_exact(stream, &mut prefix)?;
    Ok(usize::from(u16::from_le_bytes(prefix)))
}

fn read_exact(stream: &mut dyn crate::transport::ByteStream, buf: &mut [u8]) -> Result<()> {
    let mut filled = 0;
    while filled < buf.len() {
        match stream.read(&mut buf[filled..]) {
            Ok(0) => return Err(Error::Closed),
            Ok(n) => filled += n,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {}
            Err(err) => return Err(err.into()),
        }
    }
    Ok(())
}

fn hex_prefix(bytes: &[u8]) -> String {
    // Public keys are not secret, but a short prefix is enough for logs.
    let take = bytes.len().min(4);
    let mut out = String::with_capacity(take * 2 + 3);
    for byte in &bytes[..take] {
        use core::fmt::Write as _;
        // Writing into a String cannot fail.
        let _ = write!(out, "{byte:02x}");
    }
    out.push_str("...");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_prefix_is_short_and_stable() {
        assert_eq!(hex_prefix(&[0xDE, 0xAD, 0xBE, 0xEF, 0x00]), "deadbeef...");
        assert_eq!(hex_prefix(&[0x01]), "01...");
    }

    #[test]
    fn split_session_exchanges_messages_full_duplex() {
        use libretab_proto::messages::{
            Capabilities, InputCapabilities, MediaCapabilities, PROTOCOL_VERSION, Ping, Pong,
        };
        use std::net::{TcpListener, TcpStream};
        use std::thread;

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("addr");
        let client_tcp = TcpStream::connect(addr).expect("connect");
        let (server_tcp, _) = listener.accept().expect("accept");

        let client_read = client_tcp.try_clone().expect("clone client");
        let server_read = server_tcp.try_clone().expect("clone server");

        let hello = |name: &str| Hello {
            version: PROTOCOL_VERSION,
            device_name: name.into(),
            capabilities: Capabilities {
                display_modes: vec![libretab_proto::messages::DisplayMode {
                    width: 2000,
                    height: 1200,
                    refresh_mhz: 60_000,
                }],
                decoders: vec![],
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
                app_version: "0.1.0".into(),
            },
        };

        let k_host = LocalKeypair::generate().expect("k_host");
        let k_tab = LocalKeypair::generate().expect("k_tab");

        let host_hello = hello("host");
        let tab_hello = hello("tablet");

        let server_thread = thread::spawn(move || {
            let sess = pair(Box::new(server_tcp), Role::Responder, &k_host, host_hello)
                .expect("pair server")
                .confirm();
            let (mut reader, mut writer) = sess.into_split(Box::new(server_read));
            writer
                .send_message(&Message::Ping(Ping {
                    nonce: 99,
                    sent_us: 123,
                }))
                .expect("ping");
            match reader.recv_message().expect("pong") {
                Message::Pong(Pong { nonce, sent_us }) => {
                    assert_eq!(nonce, 99);
                    assert_eq!(sent_us, 123);
                }
                other => panic!("unexpected {other:?}"),
            }
        });

        let sess = pair(Box::new(client_tcp), Role::Initiator, &k_tab, tab_hello)
            .expect("pair client")
            .confirm();
        let (mut reader, mut writer) = sess.into_split(Box::new(client_read));
        match reader.recv_message().expect("ping") {
            Message::Ping(Ping { nonce, sent_us }) => {
                writer
                    .send_message(&Message::Pong(Pong { nonce, sent_us }))
                    .expect("pong");
            }
            other => panic!("unexpected {other:?}"),
        }
        server_thread.join().expect("server thread");
    }
}
