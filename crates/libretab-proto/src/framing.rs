//! Frame chunking: channel multiplexing over Noise records.
//!
//! Every Noise transport record carries exactly one [`Chunk`]. A logical frame
//! that is larger than [`MAX_CHUNK_PAYLOAD`] is split into consecutive chunks
//! marked with [`FrameFlags::FIRST`] and [`FrameFlags::LAST`]. Chunks from
//! different logical frames are never interleaved on a channel; the sender's
//! scheduler interleaves *channels* instead, so a large keyframe cannot block
//! input or control (see `docs/PROTOCOL.md`).
//!
//! The wire layout of a chunk, all integers little-endian:
//!
//! ```text
//! channel   u8     channel id
//! flags     u8     bit flags
//! chunk_len u16    payload bytes in this chunk (<= 65000)
//! frame_id  u32    increases per logical frame on this channel
//! pts_us    u64    sender-clock media timestamp (0 on non-media channels)
//! payload   bytes
//! ```

use crate::error::{Error, FramingError, Result};

/// Length of a serialized chunk header in bytes.
pub const HEADER_LEN: usize = 16;

/// Maximum payload carried by one chunk.
///
/// A Noise transport message is at most 65535 bytes including its 16-byte AEAD
/// tag, so the plaintext (header + payload) must stay below 65519 bytes.
/// 65000 leaves room for the header and for future extensions such as slice
/// metadata without ever having to re-chunk.
pub const MAX_CHUNK_PAYLOAD: usize = 65_000;

/// Largest logical frame the reassembler will buffer.
///
/// 16 MiB is comfortably above a 4K keyframe at any sane bitrate and bounds the
/// memory a malicious peer can make us hold.
pub const MAX_FRAME_LEN: usize = 16 * 1024 * 1024;

/// A logical channel inside one Noise session.
///
/// Channel ids are part of the wire format. Never renumber them; add new ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(u8)]
pub enum Channel {
    /// Session setup, capability exchange, mode changes, ping/pong, disconnect.
    Control = 0,
    /// Touch and pen events (tablet to host).
    Input = 1,
    /// PC audio to the tablet speakers.
    AudioOut = 2,
    /// Tablet microphone audio.
    AudioIn = 3,
    /// Encoded display frames.
    Video = 4,
    /// Encoded camera frames (tablet to host).
    Camera = 5,
    /// Stream deck layout and button events.
    Deck = 6,
}

impl Channel {
    /// Number of channels defined by protocol v0.
    ///
    /// Useful for fixed-size per-channel state (frame ids, queues).
    pub const COUNT: usize = 7;

    /// The wire id of this channel.
    #[must_use]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    /// Priority used by the sender's scheduler; lower numbers go first.
    ///
    /// This mirrors the channel ids today, but it is a separate concept so that
    /// priorities can change (or be configurable) without touching the wire
    /// format.
    #[must_use]
    pub const fn priority(self) -> u8 {
        match self {
            Self::Control => 0,
            Self::Input => 1,
            Self::AudioOut => 2,
            Self::AudioIn => 3,
            Self::Video => 4,
            Self::Camera => 5,
            Self::Deck => 6,
        }
    }

    /// Whether payloads on this channel are media (and therefore carry `pts_us`).
    #[must_use]
    pub const fn is_media(self) -> bool {
        matches!(
            self,
            Self::AudioOut | Self::AudioIn | Self::Video | Self::Camera
        )
    }
}

impl TryFrom<u8> for Channel {
    type Error = Error;

    fn try_from(value: u8) -> Result<Self> {
        match value {
            0 => Ok(Self::Control),
            1 => Ok(Self::Input),
            2 => Ok(Self::AudioOut),
            3 => Ok(Self::AudioIn),
            4 => Ok(Self::Video),
            5 => Ok(Self::Camera),
            6 => Ok(Self::Deck),
            other => Err(FramingError::UnknownChannel(other).into()),
        }
    }
}

/// Per-chunk flags.
///
/// Unknown bits are preserved but ignored by this version, as the protocol
/// requires: that is what makes additive flag bits a compatible change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FrameFlags(u8);

impl FrameFlags {
    /// First chunk of a logical frame.
    pub const FIRST: Self = Self(0b0000_0001);
    /// Last chunk of a logical frame.
    pub const LAST: Self = Self(0b0000_0010);
    /// The frame contains a keyframe (or an equivalent decoder entry point).
    pub const KEYFRAME: Self = Self(0b0000_0100);
    /// The frame may be dropped without requesting a new keyframe.
    pub const DISCARDABLE: Self = Self(0b0000_1000);

    /// No flags set.
    #[must_use]
    pub const fn empty() -> Self {
        Self(0)
    }

    /// Wrap raw bits, keeping unknown ones so they survive a re-encode.
    #[must_use]
    pub const fn from_bits(bits: u8) -> Self {
        Self(bits)
    }

    /// The raw bits.
    #[must_use]
    pub const fn bits(self) -> u8 {
        self.0
    }

    /// Whether *all* bits in `other` are set.
    #[must_use]
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    /// Set the bits in `other`.
    pub const fn insert(&mut self, other: Self) {
        self.0 |= other.0;
    }

    /// Return a copy with the bits in `other` set.
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Return a copy without the bits in `other`.
    #[must_use]
    pub const fn difference(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }

    /// Whether this chunk starts a logical frame.
    #[must_use]
    pub const fn is_first(self) -> bool {
        self.contains(Self::FIRST)
    }

    /// Whether this chunk ends a logical frame.
    #[must_use]
    pub const fn is_last(self) -> bool {
        self.contains(Self::LAST)
    }

    /// Whether this frame is a keyframe.
    #[must_use]
    pub const fn is_keyframe(self) -> bool {
        self.contains(Self::KEYFRAME)
    }

    /// Whether this frame is discardable under back-pressure.
    #[must_use]
    pub const fn is_discardable(self) -> bool {
        self.contains(Self::DISCARDABLE)
    }
}

/// The fixed-size header at the start of every chunk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChunkHeader {
    /// Logical channel.
    pub channel: Channel,
    /// Chunk flags.
    pub flags: FrameFlags,
    /// Number of payload bytes following the header.
    pub chunk_len: u16,
    /// Logical frame id, increasing per frame on this channel.
    pub frame_id: u32,
    /// Media timestamp on the sender's clock; 0 on non-media channels.
    pub pts_us: u64,
}

impl ChunkHeader {
    /// Serialize the header into the first [`HEADER_LEN`] bytes of `out`.
    ///
    /// # Errors
    /// Returns [`FramingError::ChunkTooLarge`] if `chunk_len` exceeds the
    /// protocol limit, or [`Error::BufferTooSmall`] if `out` is too short.
    pub fn encode(&self, out: &mut [u8]) -> Result<()> {
        let len = usize::from(self.chunk_len);
        if len > MAX_CHUNK_PAYLOAD {
            return Err(FramingError::ChunkTooLarge {
                len,
                max: MAX_CHUNK_PAYLOAD,
            }
            .into());
        }
        if out.len() < HEADER_LEN {
            return Err(Error::BufferTooSmall {
                need: HEADER_LEN,
                have: out.len(),
            });
        }
        out[0] = self.channel.as_u8();
        out[1] = self.flags.bits();
        out[2..4].copy_from_slice(&self.chunk_len.to_le_bytes());
        out[4..8].copy_from_slice(&self.frame_id.to_le_bytes());
        out[8..16].copy_from_slice(&self.pts_us.to_le_bytes());
        Ok(())
    }

    /// Parse a header from the beginning of `record`, returning it and the
    /// payload that follows.
    ///
    /// # Errors
    /// Rejects truncated records, unknown channels, payloads above
    /// [`MAX_CHUNK_PAYLOAD`], and headers whose length disagrees with the bytes
    /// actually present.
    pub fn decode(record: &[u8]) -> Result<(Self, &[u8])> {
        if record.len() < HEADER_LEN {
            return Err(FramingError::TruncatedHeader.into());
        }
        let channel = Channel::try_from(record[0])?;
        let flags = FrameFlags::from_bits(record[1]);
        let chunk_len = u16::from_le_bytes([record[2], record[3]]);
        let frame_id = u32::from_le_bytes([record[4], record[5], record[6], record[7]]);
        let pts_us = u64::from_le_bytes([
            record[8], record[9], record[10], record[11], record[12], record[13], record[14],
            record[15],
        ]);

        let declared = usize::from(chunk_len);
        if declared > MAX_CHUNK_PAYLOAD {
            return Err(FramingError::ChunkTooLarge {
                len: declared,
                max: MAX_CHUNK_PAYLOAD,
            }
            .into());
        }
        let actual = record.len() - HEADER_LEN;
        if declared != actual {
            return Err(FramingError::LengthMismatch { declared, actual }.into());
        }

        Ok((
            Self {
                channel,
                flags,
                chunk_len,
                frame_id,
                pts_us,
            },
            &record[HEADER_LEN..],
        ))
    }
}

/// One decoded chunk, borrowing its payload from the input record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Chunk<'a> {
    header: ChunkHeader,
    payload: &'a [u8],
}

impl<'a> Chunk<'a> {
    /// Build a chunk, checking that the payload length matches the header.
    ///
    /// # Errors
    /// Returns [`FramingError::ChunkTooLarge`] or
    /// [`FramingError::LengthMismatch`] for inconsistent input.
    pub fn new(header: ChunkHeader, payload: &'a [u8]) -> Result<Self> {
        let declared = usize::from(header.chunk_len);
        if declared > MAX_CHUNK_PAYLOAD {
            return Err(FramingError::ChunkTooLarge {
                len: declared,
                max: MAX_CHUNK_PAYLOAD,
            }
            .into());
        }
        if declared != payload.len() {
            return Err(FramingError::LengthMismatch {
                declared,
                actual: payload.len(),
            }
            .into());
        }
        Ok(Self { header, payload })
    }

    /// Parse a chunk from a plaintext record.
    ///
    /// # Errors
    /// See [`ChunkHeader::decode`].
    pub fn parse(record: &'a [u8]) -> Result<Self> {
        let (header, payload) = ChunkHeader::decode(record)?;
        Ok(Self { header, payload })
    }

    /// The chunk header.
    #[must_use]
    pub const fn header(&self) -> ChunkHeader {
        self.header
    }

    /// The chunk payload.
    #[must_use]
    pub const fn payload(&self) -> &'a [u8] {
        self.payload
    }

    /// Serialize this chunk (header and payload) into `out`, returning its length.
    ///
    /// # Errors
    /// See [`ChunkHeader::encode`]; also fails if `out` cannot hold the payload.
    pub fn encode_to(&self, out: &mut [u8]) -> Result<usize> {
        let total = HEADER_LEN + self.payload.len();
        if out.len() < total {
            return Err(Error::BufferTooSmall {
                need: total,
                have: out.len(),
            });
        }
        self.header.encode(out)?;
        out[HEADER_LEN..total].copy_from_slice(self.payload);
        Ok(total)
    }
}

/// Splits a logical frame into chunks.
///
/// The iterator always yields at least one chunk, even for an empty payload
/// (which is then marked both `FIRST` and `LAST`).
#[derive(Debug)]
pub struct Chunker<'a> {
    channel: Channel,
    base_flags: FrameFlags,
    frame_id: u32,
    pts_us: u64,
    payload: &'a [u8],
    offset: usize,
    chunk_size: usize,
    done: bool,
}

impl<'a> Chunker<'a> {
    /// Create a chunker for one logical frame.
    ///
    /// `chunk_size` is clamped to `1..=MAX_CHUNK_PAYLOAD`.
    ///
    /// # Errors
    /// Returns [`FramingError::InvalidChunkSize`] for a zero chunk size and
    /// [`FramingError::FrameTooLarge`] if the payload exceeds [`MAX_FRAME_LEN`].
    pub fn new(
        channel: Channel,
        flags: FrameFlags,
        frame_id: u32,
        pts_us: u64,
        payload: &'a [u8],
        chunk_size: usize,
    ) -> Result<Self> {
        if chunk_size == 0 || chunk_size > MAX_CHUNK_PAYLOAD {
            return Err(FramingError::InvalidChunkSize(chunk_size).into());
        }
        if payload.len() > MAX_FRAME_LEN {
            return Err(FramingError::FrameTooLarge {
                len: payload.len(),
                max: MAX_FRAME_LEN,
            }
            .into());
        }
        Ok(Self {
            channel,
            base_flags: flags
                .difference(FrameFlags::FIRST)
                .difference(FrameFlags::LAST),
            frame_id,
            pts_us,
            payload,
            offset: 0,
            chunk_size,
            done: false,
        })
    }
}

impl<'a> Iterator for Chunker<'a> {
    type Item = Chunk<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }

        let end = (self.offset + self.chunk_size).min(self.payload.len());
        let is_first = self.offset == 0;
        let is_last = end == self.payload.len();

        let mut flags = self.base_flags;
        if is_first {
            flags.insert(FrameFlags::FIRST);
        }
        if is_last {
            flags.insert(FrameFlags::LAST);
            self.done = true;
        }

        let payload = &self.payload[self.offset..end];
        self.offset = end;

        // Cannot fail: a chunk holds at most `chunk_size <= MAX_CHUNK_PAYLOAD`
        // bytes, which fits a u16.
        let chunk_len = u16::try_from(payload.len()).expect("chunk payload bounded by 65000");
        let header = ChunkHeader {
            channel: self.channel,
            flags,
            chunk_len,
            frame_id: self.frame_id,
            pts_us: self.pts_us,
        };
        Chunk::new(header, payload).ok()
    }
}

/// A fully reassembled logical frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    /// Channel the frame belongs to.
    pub channel: Channel,
    /// Frame id from the first chunk.
    pub frame_id: u32,
    /// Timestamp from the first chunk.
    pub pts_us: u64,
    /// Union of the flags seen on all chunks.
    pub flags: FrameFlags,
    /// The logical payload.
    pub payload: Vec<u8>,
}

impl Frame {
    /// Whether this frame is a keyframe.
    #[must_use]
    pub const fn is_keyframe(&self) -> bool {
        self.flags.is_keyframe()
    }

    /// Whether this frame may be dropped under back-pressure.
    #[must_use]
    pub const fn is_discardable(&self) -> bool {
        self.flags.is_discardable()
    }
}

#[derive(Debug)]
struct Partial {
    channel: Channel,
    frame_id: u32,
    pts_us: u64,
    flags: FrameFlags,
    data: Vec<u8>,
}

/// Reassembles chunks into logical frames.
///
/// The sender may interleave chunks from different channels (that is the whole
/// point of channel priorities), so one partial frame is tracked per channel.
/// Chunks on a single channel are still strictly sequential. Errors mean the
/// peer sent something malformed; the protocol says to close the connection.
#[derive(Debug)]
pub struct Reassembler {
    max_frame_len: usize,
    partials: [Option<Partial>; Channel::COUNT],
}

impl Default for Reassembler {
    fn default() -> Self {
        Self::new()
    }
}

impl Reassembler {
    /// Create a reassembler with the protocol's default frame limit.
    #[must_use]
    pub fn new() -> Self {
        Self::with_max_frame_len(MAX_FRAME_LEN)
    }

    /// Create a reassembler with a custom frame limit (for tests or tiny buffers).
    #[must_use]
    pub fn with_max_frame_len(max_frame_len: usize) -> Self {
        Self {
            max_frame_len,
            partials: std::array::from_fn(|_| None),
        }
    }

    /// Feed one chunk.
    ///
    /// Returns `Ok(Some(frame))` when the chunk completed a frame,
    /// `Ok(None)` while more chunks are needed.
    ///
    /// # Errors
    /// Returns a [`FramingError`] for chunks that do not continue the frame in
    /// progress on their channel, or when a frame exceeds the size limit.
    pub fn push(&mut self, chunk: Chunk<'_>) -> Result<Option<Frame>> {
        let header = chunk.header();
        let payload = chunk.payload();
        let slot = usize::from(header.channel.as_u8());
        let partial_slot = self
            .partials
            .get_mut(slot)
            .ok_or(FramingError::UnknownChannel(header.channel.as_u8()))?;

        if header.flags.is_first() {
            if partial_slot.is_some() {
                tracing::warn!(
                    channel = header.channel.as_u8(),
                    frame_id = header.frame_id,
                    "dropping incomplete frame after a new FIRST chunk"
                );
            }
            *partial_slot = Some(Partial {
                channel: header.channel,
                frame_id: header.frame_id,
                pts_us: header.pts_us,
                flags: header.flags,
                data: Vec::with_capacity(payload.len().min(256 * 1024)),
            });
        }

        if let Some(partial) = partial_slot.as_ref() {
            if partial.frame_id != header.frame_id {
                let expected = partial.frame_id;
                let actual = header.frame_id;
                *partial_slot = None;
                return Err(FramingError::FrameIdChanged { expected, actual }.into());
            }
        }

        let current_len = partial_slot
            .as_ref()
            .map_or(0, |partial| partial.data.len());
        let new_len = current_len + payload.len();
        if new_len > self.max_frame_len {
            *partial_slot = None;
            return Err(FramingError::FrameTooLarge {
                len: new_len,
                max: self.max_frame_len,
            }
            .into());
        }

        let partial = partial_slot
            .as_mut()
            .ok_or(FramingError::MissingFirstChunk)?;
        partial.data.extend_from_slice(payload);
        partial.flags = partial.flags.union(header.flags);

        if !header.flags.is_last() {
            return Ok(None);
        }

        let partial = partial_slot.take().ok_or(FramingError::MissingFirstChunk)?;
        Ok(Some(Frame {
            channel: partial.channel,
            frame_id: partial.frame_id,
            pts_us: partial.pts_us,
            flags: partial.flags,
            payload: partial.data,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roundtrip(payload: &[u8], chunk_size: usize) -> Frame {
        let chunks: Vec<_> = Chunker::new(
            Channel::Video,
            FrameFlags::KEYFRAME,
            7,
            1234,
            payload,
            chunk_size,
        )
        .expect("chunker")
        .collect();
        assert!(!chunks.is_empty());
        assert!(chunks[0].header().flags.is_first());
        assert!(chunks.last().expect("chunks").header().flags.is_last());

        let mut reassembler = Reassembler::new();
        let mut out = None;
        for chunk in &chunks {
            out = reassembler.push(*chunk).expect("push");
        }
        out.expect("completed frame")
    }

    #[test]
    fn header_roundtrip() {
        let header = ChunkHeader {
            channel: Channel::Input,
            flags: FrameFlags::FIRST
                .union(FrameFlags::KEYFRAME)
                .union(FrameFlags::from_bits(0b1000_0000)),
            chunk_len: 3,
            frame_id: 0xDEAD_BEEF,
            pts_us: 42,
        };
        let mut buf = [0u8; HEADER_LEN + 3];
        header.encode(&mut buf).expect("encode");
        buf[HEADER_LEN..].copy_from_slice(b"abc");

        let (decoded, payload) = ChunkHeader::decode(&buf).expect("decode");
        assert_eq!(decoded, header);
        assert_eq!(payload, b"abc");
        // Unknown bits survive so a forward-compatible peer can re-encode them.
        assert_eq!(decoded.flags.bits() & 0b1000_0000, 0b1000_0000);
    }

    #[test]
    fn splits_and_reassembles() {
        let payload: Vec<u8> = (0..10_000u32).map(|i| (i % 251) as u8).collect();
        for chunk_size in [1, 2, 7, 1000, 4096, 9999, 10_000, 20_000] {
            let frame = roundtrip(&payload, chunk_size);
            assert_eq!(frame.payload, payload);
            assert_eq!(frame.channel, Channel::Video);
            assert_eq!(frame.frame_id, 7);
            assert_eq!(frame.pts_us, 1234);
            assert!(frame.is_keyframe());
        }
    }

    #[test]
    fn single_chunk_and_empty_payload() {
        let frame = roundtrip(b"hello", MAX_CHUNK_PAYLOAD);
        assert_eq!(frame.payload, b"hello");
        assert!(frame.flags.is_first() && frame.flags.is_last());

        let frame = roundtrip(b"", MAX_CHUNK_PAYLOAD);
        assert!(frame.payload.is_empty());
        assert!(frame.flags.is_first() && frame.flags.is_last());
    }

    #[test]
    fn rejects_bad_chunk_size() {
        assert!(matches!(
            Chunker::new(Channel::Video, FrameFlags::empty(), 0, 0, b"x", 0),
            Err(Error::Framing(FramingError::InvalidChunkSize(0)))
        ));
        assert!(matches!(
            Chunker::new(
                Channel::Video,
                FrameFlags::empty(),
                0,
                0,
                b"x",
                MAX_CHUNK_PAYLOAD + 1
            ),
            Err(Error::Framing(FramingError::InvalidChunkSize(_)))
        ));
    }

    #[test]
    fn rejects_unknown_channel() {
        let mut buf = [0u8; HEADER_LEN];
        buf[0] = 99;
        assert!(matches!(
            ChunkHeader::decode(&buf),
            Err(Error::Framing(FramingError::UnknownChannel(99)))
        ));
    }

    #[test]
    fn rejects_truncated_and_mismatched_records() {
        assert!(matches!(
            ChunkHeader::decode(&[0u8; HEADER_LEN - 1]),
            Err(Error::Framing(FramingError::TruncatedHeader))
        ));

        let mut buf = [0u8; HEADER_LEN + 1];
        buf[0] = Channel::Control.as_u8();
        buf[2..4].copy_from_slice(&5u16.to_le_bytes());
        assert!(matches!(
            ChunkHeader::decode(&buf),
            Err(Error::Framing(FramingError::LengthMismatch {
                declared: 5,
                actual: 1
            }))
        ));
    }

    #[test]
    fn rejects_chunk_above_limit() {
        let mut buf = [0u8; HEADER_LEN];
        buf[2..4].copy_from_slice(&(MAX_CHUNK_PAYLOAD as u16 + 1).to_le_bytes());
        assert!(matches!(
            ChunkHeader::decode(&buf),
            Err(Error::Framing(FramingError::ChunkTooLarge { .. }))
        ));
    }

    #[test]
    fn rejects_chunk_without_first() {
        let header = ChunkHeader {
            channel: Channel::Video,
            flags: FrameFlags::LAST,
            chunk_len: 1,
            frame_id: 1,
            pts_us: 0,
        };
        let chunk = Chunk::new(header, b"x").expect("chunk");
        assert!(matches!(
            Reassembler::new().push(chunk),
            Err(Error::Framing(FramingError::MissingFirstChunk))
        ));
    }

    #[test]
    fn interleaved_channels_reassemble_independently() {
        let mut reassembler = Reassembler::new();

        let video_first = Chunk::new(
            ChunkHeader {
                channel: Channel::Video,
                flags: FrameFlags::FIRST,
                chunk_len: 2,
                frame_id: 1,
                pts_us: 10,
            },
            b"vi",
        )
        .expect("chunk");
        let input = Chunk::new(
            ChunkHeader {
                channel: Channel::Input,
                flags: FrameFlags::FIRST.union(FrameFlags::LAST),
                chunk_len: 5,
                frame_id: 7,
                pts_us: 0,
            },
            b"touch",
        )
        .expect("chunk");
        let video_last = Chunk::new(
            ChunkHeader {
                channel: Channel::Video,
                flags: FrameFlags::LAST,
                chunk_len: 3,
                frame_id: 1,
                pts_us: 10,
            },
            b"deo",
        )
        .expect("chunk");

        assert!(reassembler.push(video_first).expect("push").is_none());
        let input_frame = reassembler.push(input).expect("push").expect("frame");
        assert_eq!(input_frame.channel, Channel::Input);
        assert_eq!(input_frame.payload, b"touch");
        let video_frame = reassembler.push(video_last).expect("push").expect("frame");
        assert_eq!(video_frame.channel, Channel::Video);
        assert_eq!(video_frame.payload, b"video");
        assert_eq!(video_frame.frame_id, 1);
        assert_eq!(video_frame.pts_us, 10);
    }

    #[test]
    fn rejects_frame_id_change_on_a_channel() {
        let mut reassembler = Reassembler::new();
        let first = Chunk::new(
            ChunkHeader {
                channel: Channel::Video,
                flags: FrameFlags::FIRST,
                chunk_len: 1,
                frame_id: 1,
                pts_us: 0,
            },
            b"a",
        )
        .expect("chunk");
        assert!(reassembler.push(first).expect("push").is_none());

        let other_id = Chunk::new(
            ChunkHeader {
                channel: Channel::Video,
                flags: FrameFlags::LAST,
                chunk_len: 1,
                frame_id: 2,
                pts_us: 0,
            },
            b"b",
        )
        .expect("chunk");
        assert!(matches!(
            reassembler.push(other_id),
            Err(Error::Framing(FramingError::FrameIdChanged { .. }))
        ));
    }

    #[test]
    fn enforces_frame_limit() {
        let payload = vec![0u8; 2048];
        let chunks: Vec<_> =
            Chunker::new(Channel::Video, FrameFlags::empty(), 1, 0, &payload, 1024)
                .expect("chunker")
                .collect();

        let mut reassembler = Reassembler::with_max_frame_len(1500);
        assert!(reassembler.push(chunks[0]).expect("push").is_none());
        assert!(matches!(
            reassembler.push(chunks[1]),
            Err(Error::Framing(FramingError::FrameTooLarge { .. }))
        ));
    }

    #[test]
    fn encoded_chunk_parses_back() {
        let chunk = Chunker::new(
            Channel::AudioOut,
            FrameFlags::DISCARDABLE,
            3,
            99,
            b"audio",
            2,
        )
        .expect("chunker")
        .next()
        .expect("chunk");

        let mut buf = [0u8; HEADER_LEN + 64];
        let len = chunk.encode_to(&mut buf).expect("encode");
        let parsed = Chunk::parse(&buf[..len]).expect("parse");
        assert_eq!(parsed, chunk);
    }
}
