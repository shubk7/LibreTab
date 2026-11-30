//! Transport abstraction: ordered, reliable byte streams.
//!
//! ADB forwarding, AOA bulk endpoints and TCP (USB tethering and Wi-Fi) all
//! provide the same thing: an ordered, reliable, bidirectional byte stream.
//! Keeping the interface this small is what lets one protocol implementation
//! serve every transport (ADR-0005).
//!
//! This trait is intentionally blocking. The capture/encode path is not an
//! async workload, and a dedicated reader/writer thread per session is the
//! simplest thing that meets the latency target. The daemon can still use tokio
//! everywhere else.

use std::io::{self, Read, Write};

/// An ordered, reliable, bidirectional byte stream.
pub trait ByteStream: Send {
    /// Read some bytes, blocking until at least one is available.
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize>;

    /// Write all bytes, blocking until they are handed to the OS.
    fn write_all(&mut self, buf: &[u8]) -> io::Result<()>;

    /// Flush buffered bytes, if the transport buffers.
    fn flush(&mut self) -> io::Result<()>;
}

/// Blanket implementation for the standard `Read + Write` types (`TcpStream`,
/// `UnixStream`, `File`, in-memory test doubles, ...).
impl<T: Read + Write + Send> ByteStream for T {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        Read::read(self, buf)
    }

    fn write_all(&mut self, buf: &[u8]) -> io::Result<()> {
        Write::write_all(self, buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        Write::flush(self)
    }
}

/// A boxed stream, as handed around by the transport layer.
pub type BoxedStream = Box<dyn ByteStream>;
