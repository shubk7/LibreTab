//! ADB transport: talk to the ADB server and open the tablet's app socket.
//!
//! The Android app listens on an abstract Unix socket named `libretab`. The
//! host does not speak to the tablet directly: it speaks the ADB server protocol
//! to the local `adb` server (`127.0.0.1:5037` by default), selects the target
//! device and asks for the app's socket. From that point the TCP connection is a
//! raw, ordered byte stream and [`crate::Session`] takes over.
//!
//! We speak the server protocol ourselves instead of spawning `adb forward`
//! because it needs no child process, no port allocation and no cleanup on
//! crash, and the same client can list devices for the dashboard later.
//!
//! Protocol reference: `docs/PROTOCOL.md` and the ADB `SERVICES.TXT`. Every
//! request is `%04x` (byte length in lowercase hex) followed by the request
//! bytes; every response starts with `OKAY` or `FAIL`.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::time::Duration;

use crate::error::Result;

/// Default address of the local ADB server.
pub const DEFAULT_ADB_ADDRESS: &str = "127.0.0.1:5037";

/// Abstract socket the Android app listens on.
///
/// Kept here (not in the app) so the host and the app cannot drift. The Android
/// side must use the same string.
pub const ANDROID_ABSTRACT_SERVICE: &str = "localabstract:libretab";

/// Timeout for the ADB server control exchange (not for session traffic).
const CONTROL_TIMEOUT: Duration = Duration::from_secs(10);

/// Errors from the ADB server protocol.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum AdbError {
    /// A request or device line was longer than ADB's 4-hex-digit length allows.
    #[error("adb request too long: {0} bytes")]
    RequestTooLong(usize),

    /// The server answered `FAIL` with a reason.
    #[error("adb server rejected the request: {0}")]
    Rejected(String),

    /// The server answered with something other than `OKAY` or `FAIL`.
    #[error("adb server sent an unexpected status {0:?}")]
    BadStatus([u8; 4]),

    /// A length prefix was not four hexadecimal digits.
    #[error("adb server sent an invalid length prefix {0:?}")]
    BadLengthPrefix([u8; 4]),

    /// The server's device list contained a line we could not parse.
    #[error("adb server sent an invalid device line {0:?}")]
    BadDeviceLine(String),

    /// `ADB_SERVER_SOCKET` was not in the supported `tcp:host:port` form.
    #[error("invalid ADB_SERVER_SOCKET {0:?} (expected tcp:host:port)")]
    BadServerSocket(String),

    /// The host name in `ADB_SERVER_SOCKET` did not resolve.
    #[error("could not resolve adb server address {0:?}")]
    UnresolvedAddress(String),
}

/// State of one device as reported by `host:devices`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdbDeviceState {
    /// Ready to use.
    Device,
    /// Connected but not responding.
    Offline,
    /// The user has not accepted the host's RSA key yet.
    Unauthorized,
    /// Any state a newer ADB server reports; kept verbatim.
    Other(String),
}

impl AdbDeviceState {
    fn parse(state: &str) -> Self {
        match state {
            "device" => Self::Device,
            "offline" => Self::Offline,
            "unauthorized" => Self::Unauthorized,
            other => Self::Other(other.to_owned()),
        }
    }
}

/// One device from `host:devices`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdbDevice {
    /// Device serial (USB serial or `emulator-5554`).
    pub serial: String,
    /// Current state.
    pub state: AdbDeviceState,
}

/// A client for the local ADB server.
#[derive(Debug, Clone)]
pub struct AdbClient {
    address: SocketAddr,
    timeout: Duration,
}

impl AdbClient {
    /// Create a client for a specific server address.
    #[must_use]
    pub const fn new(address: SocketAddr) -> Self {
        Self {
            address,
            timeout: CONTROL_TIMEOUT,
        }
    }

    /// Create a client from `ADB_SERVER_SOCKET` (`tcp:host:port`) or the default.
    ///
    /// # Errors
    /// Returns [`AdbError::BadServerSocket`] or [`AdbError::UnresolvedAddress`]
    /// if the environment variable is set but unusable.
    pub fn from_env() -> Result<Self> {
        let Some(value) = std::env::var_os("ADB_SERVER_SOCKET") else {
            return Ok(Self::new(default_address()));
        };
        let value = value.to_string_lossy();
        let address = parse_server_socket(&value)?;
        Ok(Self::new(address))
    }

    /// The server address this client talks to.
    #[must_use]
    pub const fn address(&self) -> SocketAddr {
        self.address
    }

    /// List the devices the server knows about.
    ///
    /// # Errors
    /// Returns an error if the server is unreachable, rejects the request or
    /// sends a malformed list.
    pub fn devices(&self) -> Result<Vec<AdbDevice>> {
        let mut stream = self.connect()?;
        send_request(&mut stream, "host:devices")?;
        read_status(&mut stream)?;
        let payload = read_length_prefixed(&mut stream)?;
        let text = String::from_utf8_lossy(&payload);
        parse_devices(&text)
    }

    /// Open the LibreTab app socket on `serial`.
    ///
    /// # Errors
    /// Returns an error if the server is unreachable, the device is not ready
    /// or the app is not listening. The returned stream has no read/write
    /// timeout: the session layer owns blocking behaviour.
    pub fn open(&self, serial: &str) -> Result<TcpStream> {
        self.open_service(serial, ANDROID_ABSTRACT_SERVICE)
    }

    /// Open an arbitrary service on `serial` (used by tests and future modes).
    ///
    /// # Errors
    /// See [`AdbClient::open`].
    pub fn open_service(&self, serial: &str, service: &str) -> Result<TcpStream> {
        let mut stream = self.connect()?;
        send_request(&mut stream, &format!("host:transport:{serial}"))?;
        read_status(&mut stream)?;
        send_request(&mut stream, service)?;
        read_status(&mut stream)?;

        // The connection is now raw session traffic; control timeouts would
        // break long video pauses, so clear them.
        stream.set_read_timeout(None)?;
        stream.set_write_timeout(None)?;
        stream.set_nodelay(true)?;
        Ok(stream)
    }

    fn connect(&self) -> Result<TcpStream> {
        let stream = TcpStream::connect_timeout(&self.address, self.timeout)?;
        stream.set_read_timeout(Some(self.timeout))?;
        stream.set_write_timeout(Some(self.timeout))?;
        stream.set_nodelay(true)?;
        Ok(stream)
    }
}

/// The default server address, resolving `ADB_SERVER_SOCKET` if set.
fn default_address() -> SocketAddr {
    // The default is a literal, so it always parses.
    DEFAULT_ADB_ADDRESS
        .parse()
        .expect("default ADB address is a valid SocketAddr")
}

/// Parse `tcp:host:port` (the form ADB uses for `ADB_SERVER_SOCKET`).
fn parse_server_socket(value: &str) -> Result<SocketAddr> {
    let rest = value
        .strip_prefix("tcp:")
        .ok_or_else(|| AdbError::BadServerSocket(value.to_owned()))?;
    // Split from the right so IPv6 literals in brackets keep working.
    let (host, port) = rest
        .rsplit_once(':')
        .ok_or_else(|| AdbError::BadServerSocket(value.to_owned()))?;
    let host = host.trim_start_matches('[').trim_end_matches(']');
    let port: u16 = port
        .parse()
        .map_err(|_| AdbError::BadServerSocket(value.to_owned()))?;
    let mut addresses = (host, port)
        .to_socket_addrs()
        .map_err(|_| AdbError::UnresolvedAddress(value.to_owned()))?;
    Ok(addresses
        .next()
        .ok_or_else(|| AdbError::UnresolvedAddress(value.to_owned()))?)
}

fn send_request(stream: &mut TcpStream, request: &str) -> Result<()> {
    let len = request.len();
    if len > 0xFFFF {
        return Err(AdbError::RequestTooLong(len).into());
    }
    // `{:04x}` is exactly four lowercase hex digits for 0..=0xFFFF.
    stream.write_all(format!("{len:04x}").as_bytes())?;
    stream.write_all(request.as_bytes())?;
    stream.flush()?;
    Ok(())
}

fn read_status(stream: &mut TcpStream) -> Result<()> {
    let mut status = [0u8; 4];
    stream.read_exact(&mut status)?;
    match &status {
        b"OKAY" => Ok(()),
        b"FAIL" => {
            let payload = read_length_prefixed(stream)?;
            Err(AdbError::Rejected(String::from_utf8_lossy(&payload).into_owned()).into())
        }
        _ => Err(AdbError::BadStatus(status).into()),
    }
}

fn read_length_prefixed(stream: &mut TcpStream) -> Result<Vec<u8>> {
    let mut prefix = [0u8; 4];
    stream.read_exact(&mut prefix)?;
    let len = parse_length_prefix(prefix)?;
    let mut payload = vec![0u8; len];
    stream.read_exact(&mut payload)?;
    Ok(payload)
}

fn parse_length_prefix(prefix: [u8; 4]) -> Result<usize> {
    let text = std::str::from_utf8(&prefix).map_err(|_| AdbError::BadLengthPrefix(prefix))?;
    usize::from_str_radix(text, 16).map_err(|_| AdbError::BadLengthPrefix(prefix).into())
}

fn parse_devices(text: &str) -> Result<Vec<AdbDevice>> {
    let mut devices = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let Some((serial, state)) = line.split_once('\t') else {
            return Err(AdbError::BadDeviceLine(line.to_owned()).into());
        };
        let (serial, state) = (serial.trim(), state.trim());
        if serial.is_empty() || state.is_empty() {
            return Err(AdbError::BadDeviceLine(line.to_owned()).into());
        }
        devices.push(AdbDevice {
            serial: serial.to_owned(),
            state: AdbDeviceState::parse(state),
        });
    }
    Ok(devices)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::thread::{self, JoinHandle};

    /// Start a one-shot mock ADB server and return its address and thread.
    fn mock_server<F>(handler: F) -> (SocketAddr, JoinHandle<()>)
    where
        F: FnOnce(TcpStream) + Send + 'static,
    {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind");
        let address = listener.local_addr().expect("addr");
        let handle = thread::spawn(move || {
            let (stream, _) = listener.accept().expect("accept");
            handler(stream);
        });
        (address, handle)
    }

    fn read_request(stream: &mut TcpStream) -> String {
        let mut prefix = [0u8; 4];
        stream.read_exact(&mut prefix).expect("length prefix");
        let len = parse_length_prefix(prefix).expect("hex length");
        let mut payload = vec![0u8; len];
        stream.read_exact(&mut payload).expect("request payload");
        String::from_utf8(payload).expect("utf-8 request")
    }

    fn write_okay(stream: &mut TcpStream) {
        stream.write_all(b"OKAY").expect("okay");
    }

    fn write_length_prefixed(stream: &mut TcpStream, payload: &[u8]) {
        stream
            .write_all(format!("{:04x}", payload.len()).as_bytes())
            .expect("length");
        stream.write_all(payload).expect("payload");
    }

    #[test]
    fn opens_the_app_socket_and_returns_a_raw_stream() {
        let (address, handle) = mock_server(|mut stream| {
            assert_eq!(read_request(&mut stream), "host:transport:SERIAL");
            write_okay(&mut stream);
            assert_eq!(read_request(&mut stream), ANDROID_ABSTRACT_SERVICE);
            write_okay(&mut stream);
            // Echo one payload to prove the stream is raw afterwards.
            let mut buf = [0u8; 5];
            stream.read_exact(&mut buf).expect("echo");
            stream.write_all(&buf).expect("echo back");
        });

        let client = AdbClient::new(address);
        let mut stream = client.open("SERIAL").expect("open");
        stream.write_all(b"hello").expect("write");
        let mut buf = [0u8; 5];
        stream.read_exact(&mut buf).expect("read");
        assert_eq!(&buf, b"hello");
        handle.join().expect("server thread");
    }

    #[test]
    fn lists_devices_with_their_states() {
        let (address, handle) = mock_server(|mut stream| {
            assert_eq!(read_request(&mut stream), "host:devices");
            write_okay(&mut stream);
            write_length_prefixed(
                &mut stream,
                b"emulator-5554\tdevice\nR58M12345\tunauthorized\nold\t offline\n",
            );
        });

        let devices = AdbClient::new(address).devices().expect("devices");
        assert_eq!(devices.len(), 3);
        assert_eq!(devices[0].serial, "emulator-5554");
        assert_eq!(devices[0].state, AdbDeviceState::Device);
        assert_eq!(devices[1].state, AdbDeviceState::Unauthorized);
        assert_eq!(devices[2].state, AdbDeviceState::Offline);
        handle.join().expect("server thread");
    }

    #[test]
    fn reports_a_rejected_request() {
        let (address, handle) = mock_server(|mut stream| {
            assert_eq!(read_request(&mut stream), "host:transport:nope");
            stream.write_all(b"FAIL").expect("fail");
            write_length_prefixed(&mut stream, b"device not found");
        });

        let err = AdbClient::new(address).open("nope").expect_err("must fail");
        let text = err.to_string();
        assert!(
            text.contains("device not found"),
            "unexpected error: {text}"
        );
        handle.join().expect("server thread");
    }

    #[test]
    fn rejects_an_unexpected_status() {
        let (address, handle) = mock_server(|mut stream| {
            let _ = read_request(&mut stream);
            stream.write_all(b"NOPE").expect("status");
        });

        let err = AdbClient::new(address)
            .open("SERIAL")
            .expect_err("must fail");
        assert!(matches!(
            err,
            crate::Error::Adb(AdbError::BadStatus(status)) if &status == b"NOPE"
        ));
        handle.join().expect("server thread");
    }

    #[test]
    fn rejects_a_bad_device_line() {
        let (address, handle) = mock_server(|mut stream| {
            let _ = read_request(&mut stream);
            write_okay(&mut stream);
            write_length_prefixed(&mut stream, b"serial-without-state\n");
        });

        let err = AdbClient::new(address).devices().expect_err("must fail");
        assert!(matches!(err, crate::Error::Adb(AdbError::BadDeviceLine(_))));
        handle.join().expect("server thread");
    }

    #[test]
    fn parses_tcp_server_sockets() {
        let address = parse_server_socket("tcp:127.0.0.1:5037").expect("parse");
        assert_eq!(address, "127.0.0.1:5037".parse().expect("addr"));

        assert!(matches!(
            parse_server_socket("127.0.0.1:5037"),
            Err(crate::Error::Adb(AdbError::BadServerSocket(_)))
        ));
        assert!(matches!(
            parse_server_socket("tcp:127.0.0.1:not-a-port"),
            Err(crate::Error::Adb(AdbError::BadServerSocket(_)))
        ));
    }

    #[test]
    fn rejects_oversized_requests_before_writing() {
        let (address, handle) = mock_server(|_| {});
        let mut stream = TcpStream::connect(address).expect("connect");
        let request = "x".repeat(0x1_0000);
        assert!(matches!(
            send_request(&mut stream, &request),
            Err(crate::Error::Adb(AdbError::RequestTooLong(_)))
        ));
        // The mock server sees a closed connection and the thread exits.
        drop(stream);
        handle.join().expect("server thread");
    }
}
