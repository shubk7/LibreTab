//! Sender-side queue with channel priorities and bounded memory.
//!
//! The session's [`Session::send_frame`](crate::Session::send_frame) writes one
//! frame at a time and blocks on the transport. A daemon that has several
//! producers (input reader, capture thread, audio callback) must not let a large
//! video keyframe block input or control, so frames go through this queue:
//!
//! - [`OutgoingQueue::pop`] always returns the highest-priority channel first
//!   (control, input, audio-out, audio-in, video, camera, deck), FIFO within a
//!   channel.
//! - Memory is bounded per channel. Control, input and deck are never dropped:
//!   a full queue is an error the caller must handle (slow down or disconnect).
//!   Video and camera drop the oldest non-keyframe and set a keyframe request;
//!   audio drops the oldest frame.
//!
//! Dropping a video frame can invalidate the frames that follow it, so any video
//! or camera drop sets [`OutgoingQueue::take_keyframe_request`]. The writer sends
//! a `KeyframeRequest` control message when it sees that flag; being
//! conservative costs one extra keyframe but never leaves the decoder with a
//! broken reference chain.
//!
//! Payloads are `Arc<[u8]>` so moving a frame between threads is cheap. The
//! queue is not `Sync`: one writer owns it, producers push through a
//! `Mutex`-guarded handle or a bounded channel that feeds this type.

use std::collections::VecDeque;
use std::sync::Arc;

use libretab_proto::framing::{Channel, FrameFlags, MAX_FRAME_LEN};

/// A frame waiting to be sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueuedFrame {
    /// Channel to send on.
    pub channel: Channel,
    /// Frame flags (keyframe, end-of-stream, ...).
    pub flags: FrameFlags,
    /// Sender-clock media timestamp; zero for non-media channels.
    pub pts_us: u64,
    /// Frame payload. Shared so queueing does not copy the pixels.
    pub payload: Arc<[u8]>,
}

impl QueuedFrame {
    /// Build a frame from an owned payload.
    #[must_use]
    pub fn new(
        channel: Channel,
        flags: FrameFlags,
        pts_us: u64,
        payload: impl Into<Arc<[u8]>>,
    ) -> Self {
        Self {
            channel,
            flags,
            pts_us,
            payload: payload.into(),
        }
    }
}

/// Result of pushing a frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PushOutcome {
    /// The frame was queued and nothing else was dropped.
    Queued,
    /// The frame was queued after older frames were dropped to make room.
    QueuedAfterDrop {
        /// How many older frames were dropped.
        dropped: usize,
    },
    /// The new frame did not fit and was dropped.
    Dropped,
}

/// Why a frame could not be queued at all.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum PushError {
    /// A non-droppable channel is full.
    #[error("channel {channel:?} is full: {queued} of {limit} bytes queued")]
    Full {
        /// Channel that is full.
        channel: Channel,
        /// Bytes currently queued on that channel.
        queued: usize,
        /// Byte limit for that channel.
        limit: usize,
    },

    /// The frame is larger than the protocol allows.
    #[error("frame too large: {len} bytes (max {max})")]
    TooLarge {
        /// Frame size.
        len: usize,
        /// Protocol frame limit.
        max: usize,
    },
}

/// Byte limits used by the default queue.
///
/// Video is allowed more memory than the other channels because one 4K keyframe
/// is large, but it is still bounded: the encoder must keep up or frames are
/// dropped, never queued indefinitely.
pub const DEFAULT_LIMITS: [usize; Channel::COUNT] = [
    1024 * 1024,     // Control
    1024 * 1024,     // Input
    4 * 1024 * 1024, // AudioOut
    4 * 1024 * 1024, // AudioIn
    8 * 1024 * 1024, // Video
    8 * 1024 * 1024, // Camera
    1024 * 1024,     // Deck
];

/// Channels in the order [`OutgoingQueue::pop`] serves them.
///
/// Kept explicit instead of sorting on [`Channel::priority`] so the hot path has
/// no comparison at all. A unit test checks that the two agree.
const PRIORITY_ORDER: [Channel; Channel::COUNT] = [
    Channel::Control,
    Channel::Input,
    Channel::AudioOut,
    Channel::AudioIn,
    Channel::Video,
    Channel::Camera,
    Channel::Deck,
];

/// A bounded, priority-aware queue of outgoing frames.
#[derive(Debug)]
pub struct OutgoingQueue {
    channels: [ChannelQueue; Channel::COUNT],
    needs_keyframe: bool,
    dropped: [u64; Channel::COUNT],
}

impl Default for OutgoingQueue {
    fn default() -> Self {
        Self::new()
    }
}

impl OutgoingQueue {
    /// Create a queue with [`DEFAULT_LIMITS`].
    #[must_use]
    pub fn new() -> Self {
        Self::with_limits(DEFAULT_LIMITS)
    }

    /// Create a queue with custom per-channel byte limits (for tests or small
    /// memory budgets). Limits of zero make a channel refuse every frame.
    #[must_use]
    pub fn with_limits(limits: [usize; Channel::COUNT]) -> Self {
        Self {
            channels: std::array::from_fn(|index| ChannelQueue::new(limits[index])),
            needs_keyframe: false,
            dropped: [0; Channel::COUNT],
        }
    }

    /// Queue a frame, applying the channel's back-pressure policy.
    ///
    /// # Errors
    /// Returns [`PushError::Full`] for control, input and deck when their queue
    /// is full, and [`PushError::TooLarge`] for a frame above the protocol limit.
    /// Media and audio channels never return an error for a full queue: they
    /// drop instead, which is reported in the returned [`PushOutcome`].
    pub fn push(&mut self, frame: QueuedFrame) -> Result<PushOutcome, PushError> {
        let slot = usize::from(frame.channel.as_u8());
        let len = frame.payload.len();
        if len > MAX_FRAME_LEN {
            return Err(PushError::TooLarge {
                len,
                max: MAX_FRAME_LEN,
            });
        }

        let channel_id = frame.channel;
        let limit = self.channels[slot].limit;
        if limit == 0 {
            // A zero limit is a deliberate "drop everything" setting.
            self.dropped[slot] += 1;
            return Ok(PushOutcome::Dropped);
        }

        if len > limit {
            // The frame can never fit, so do not evict everything for nothing.
            self.dropped[slot] += 1;
            self.note_drop(channel_id);
            return Ok(PushOutcome::Dropped);
        }

        let mut dropped = 0;
        while self.channels[slot].bytes + len > limit {
            if !is_droppable(channel_id) {
                return Err(PushError::Full {
                    channel: channel_id,
                    queued: self.channels[slot].bytes,
                    limit,
                });
            }
            if !self.channels[slot].drop_one(is_video_like(channel_id)) {
                // Cannot happen while `bytes + len > limit` and `len <= limit`,
                // but treat an empty queue as "let the push below succeed".
                break;
            }
            dropped += 1;
        }

        self.channels[slot].push(frame);
        self.dropped[slot] += dropped as u64;
        if dropped > 0 {
            self.note_drop(channel_id);
        }

        if dropped == 0 {
            Ok(PushOutcome::Queued)
        } else {
            Ok(PushOutcome::QueuedAfterDrop { dropped })
        }
    }

    /// Remove and return the next frame to send, highest priority first.
    #[must_use]
    pub fn pop(&mut self) -> Option<QueuedFrame> {
        for channel in PRIORITY_ORDER {
            let slot = usize::from(channel.as_u8());
            let queue = self
                .channels
                .get_mut(slot)
                .expect("Channel::COUNT covers every channel id");
            if let Some(frame) = queue.pop_front() {
                return Some(frame);
            }
        }
        None
    }

    /// Whether a video or camera frame was dropped and the sender should ask
    /// for a keyframe. Reading it clears the flag.
    pub fn take_keyframe_request(&mut self) -> bool {
        std::mem::take(&mut self.needs_keyframe)
    }

    /// Number of frames dropped on `channel` since the queue was created.
    #[must_use]
    pub fn dropped(&self, channel: Channel) -> u64 {
        self.dropped[usize::from(channel.as_u8())]
    }

    /// Bytes currently queued on `channel`.
    #[must_use]
    pub fn queued_bytes(&self, channel: Channel) -> usize {
        self.channels[usize::from(channel.as_u8())].bytes
    }

    /// Total number of frames queued across all channels.
    #[must_use]
    pub fn len(&self) -> usize {
        self.channels.iter().map(ChannelQueue::len).sum()
    }

    /// Whether the queue is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn note_drop(&mut self, channel: Channel) {
        // A dropped video/camera frame can break later references, so ask for a
        // fresh keyframe. Being conservative is cheap; a broken reference chain
        // shows up as artefacts on the tablet. Audio drops do not matter here.
        if is_video_like(channel) {
            self.needs_keyframe = true;
        }
    }
}

/// Channels whose frames may be dropped when their queue is full.
fn is_droppable(channel: Channel) -> bool {
    matches!(
        channel,
        Channel::AudioOut | Channel::AudioIn | Channel::Video | Channel::Camera
    )
}

/// Channels whose frames reference earlier frames (and so need a keyframe after
/// a drop).
fn is_video_like(channel: Channel) -> bool {
    matches!(channel, Channel::Video | Channel::Camera)
}

/// Per-channel storage. Split out so the hot path borrows one queue, not the
/// whole struct.
#[derive(Debug)]
struct ChannelQueue {
    frames: VecDeque<QueuedFrame>,
    bytes: usize,
    limit: usize,
}

impl ChannelQueue {
    fn new(limit: usize) -> Self {
        Self {
            frames: VecDeque::new(),
            bytes: 0,
            limit,
        }
    }

    fn push(&mut self, frame: QueuedFrame) {
        self.bytes += frame.payload.len();
        self.frames.push_back(frame);
    }

    fn pop_front(&mut self) -> Option<QueuedFrame> {
        let frame = self.frames.pop_front()?;
        self.bytes -= frame.payload.len();
        Some(frame)
    }

    fn len(&self) -> usize {
        self.frames.len()
    }

    /// Drop one frame and report whether anything was removed.
    ///
    /// For media channels prefer the oldest non-keyframe, per the protocol
    /// back-pressure rule. If every frame is a keyframe, drop the oldest one.
    fn drop_one(&mut self, media: bool) -> bool {
        let index = if media {
            self.frames
                .iter()
                .position(|frame| !frame.flags.is_keyframe())
                .unwrap_or(0)
        } else {
            0
        };
        let Some(frame) = self.frames.remove(index) else {
            return false;
        };
        self.bytes -= frame.payload.len();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(channel: Channel, pts_us: u64, len: usize) -> QueuedFrame {
        QueuedFrame::new(channel, FrameFlags::empty(), pts_us, vec![0u8; len])
    }

    fn keyframe(channel: Channel, pts_us: u64, len: usize) -> QueuedFrame {
        QueuedFrame::new(channel, FrameFlags::KEYFRAME, pts_us, vec![0u8; len])
    }

    fn limits(control: usize, video: usize, audio: usize) -> [usize; Channel::COUNT] {
        let mut limits = [usize::MAX; Channel::COUNT];
        limits[usize::from(Channel::Control.as_u8())] = control;
        limits[usize::from(Channel::Video.as_u8())] = video;
        limits[usize::from(Channel::AudioOut.as_u8())] = audio;
        limits
    }

    #[test]
    fn priority_order_matches_channel_priorities() {
        let mut sorted = PRIORITY_ORDER;
        sorted.sort_by_key(|channel| channel.priority());
        assert_eq!(sorted, PRIORITY_ORDER);
    }

    #[test]
    fn pops_in_priority_order_not_push_order() {
        let mut queue = OutgoingQueue::new();
        queue.push(frame(Channel::Video, 4, 1)).expect("push");
        queue.push(frame(Channel::AudioOut, 3, 1)).expect("push");
        queue.push(frame(Channel::Input, 2, 1)).expect("push");
        queue.push(frame(Channel::Control, 1, 1)).expect("push");

        let order: Vec<_> = std::iter::from_fn(|| queue.pop())
            .map(|frame| frame.channel)
            .collect();
        assert_eq!(
            order,
            [
                Channel::Control,
                Channel::Input,
                Channel::AudioOut,
                Channel::Video
            ]
        );
    }

    #[test]
    fn preserves_fifo_order_within_a_channel() {
        let mut queue = OutgoingQueue::new();
        for pts in [10, 20, 30] {
            queue.push(frame(Channel::Input, pts, 1)).expect("push");
        }

        let timestamps: Vec<_> = std::iter::from_fn(|| queue.pop())
            .map(|frame| frame.pts_us)
            .collect();
        assert_eq!(timestamps, [10, 20, 30]);
    }

    #[test]
    fn video_drops_the_oldest_non_keyframe() {
        // Room for two 40-byte frames.
        let mut queue = OutgoingQueue::with_limits(limits(1024, 80, 1024));
        queue.push(keyframe(Channel::Video, 1, 40)).expect("push");
        queue.push(frame(Channel::Video, 2, 40)).expect("push");

        let outcome = queue.push(frame(Channel::Video, 3, 40)).expect("push");
        assert_eq!(outcome, PushOutcome::QueuedAfterDrop { dropped: 1 });
        assert!(queue.take_keyframe_request());
        assert_eq!(queue.dropped(Channel::Video), 1);

        let timestamps: Vec<_> = std::iter::from_fn(|| queue.pop())
            .map(|frame| frame.pts_us)
            .collect();
        assert_eq!(timestamps, [1, 3], "keyframe and newest delta remain");
    }

    #[test]
    fn no_keyframe_request_when_nothing_was_dropped() {
        let mut queue = OutgoingQueue::new();
        assert_eq!(
            queue.push(keyframe(Channel::Video, 1, 64)).expect("push"),
            PushOutcome::Queued
        );
        assert!(!queue.take_keyframe_request());

        assert_eq!(
            queue.push(frame(Channel::Camera, 2, 64)).expect("push"),
            PushOutcome::Queued
        );
        assert!(!queue.take_keyframe_request());
    }

    #[test]
    fn video_drops_a_keyframe_when_no_delta_is_available() {
        let mut queue = OutgoingQueue::with_limits(limits(1024, 40, 1024));
        queue.push(keyframe(Channel::Video, 1, 40)).expect("push");

        let outcome = queue.push(keyframe(Channel::Video, 2, 40)).expect("push");
        assert_eq!(outcome, PushOutcome::QueuedAfterDrop { dropped: 1 });
        assert_eq!(queue.pop().expect("frame").pts_us, 2);
    }

    #[test]
    fn a_frame_larger_than_the_limit_is_dropped_without_evicting() {
        let mut queue = OutgoingQueue::with_limits(limits(1024, 80, 1024));
        queue.push(keyframe(Channel::Video, 1, 40)).expect("push");

        let outcome = queue.push(frame(Channel::Video, 2, 200)).expect("push");
        assert_eq!(outcome, PushOutcome::Dropped);
        assert_eq!(queue.queued_bytes(Channel::Video), 40);
        assert!(queue.take_keyframe_request());
    }

    #[test]
    fn control_is_never_dropped() {
        let mut queue = OutgoingQueue::with_limits(limits(4, 1024, 1024));
        queue.push(frame(Channel::Control, 1, 4)).expect("push");

        let err = queue
            .push(frame(Channel::Control, 2, 1))
            .expect_err("must be full");
        assert!(matches!(
            err,
            PushError::Full {
                channel: Channel::Control,
                ..
            }
        ));
        assert_eq!(queue.queued_bytes(Channel::Control), 4);
        assert_eq!(queue.dropped(Channel::Control), 0);
    }

    #[test]
    fn audio_drops_the_oldest_frame() {
        let mut queue = OutgoingQueue::with_limits(limits(1024, 1024, 80));
        queue.push(frame(Channel::AudioOut, 1, 40)).expect("push");
        queue.push(frame(Channel::AudioOut, 2, 40)).expect("push");

        let outcome = queue.push(frame(Channel::AudioOut, 3, 40)).expect("push");
        assert_eq!(outcome, PushOutcome::QueuedAfterDrop { dropped: 1 });
        assert!(
            !queue.take_keyframe_request(),
            "audio drops must not request a video keyframe"
        );

        let timestamps: Vec<_> = std::iter::from_fn(|| queue.pop())
            .map(|frame| frame.pts_us)
            .collect();
        assert_eq!(timestamps, [2, 3]);
    }

    #[test]
    fn rejects_frames_above_the_protocol_limit() {
        let mut queue = OutgoingQueue::new();
        let err = queue
            .push(frame(Channel::Video, 0, MAX_FRAME_LEN + 1))
            .expect_err("must reject");
        assert!(matches!(err, PushError::TooLarge { .. }));
    }

    #[test]
    fn tracks_queue_length_and_bytes() {
        let mut queue = OutgoingQueue::new();
        assert!(queue.is_empty());
        queue.push(frame(Channel::Input, 1, 7)).expect("push");
        queue.push(frame(Channel::Video, 2, 11)).expect("push");
        assert_eq!(queue.len(), 2);
        assert_eq!(queue.queued_bytes(Channel::Input), 7);
        assert_eq!(queue.queued_bytes(Channel::Video), 11);

        queue.pop().expect("input first");
        assert_eq!(queue.queued_bytes(Channel::Input), 0);
        assert_eq!(queue.len(), 1);
    }
}
