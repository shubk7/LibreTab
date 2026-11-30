//! Encoded output packets.

/// One encoded access unit, ready for the framing layer.
///
/// H.264 from FFmpeg is in Annex B byte-stream form: the first packet starts
/// with SPS and PPS, so a receiver that joined at a keyframe can configure its
/// decoder from the stream itself (no out-of-band codec config is sent).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncodedPacket {
    /// Encoded bytes (Annex B for H.264).
    pub data: Vec<u8>,
    /// Presentation timestamp in microseconds, copied from the input frame.
    pub pts_us: u64,
    /// Whether this packet is an IDR and can be decoded without earlier frames.
    pub keyframe: bool,
}
