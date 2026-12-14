//! Display capture-to-queue pipeline.
//!
//! Connects [`DisplayBackend`] (virtual monitor + capture), [`Encoder`]
//! (compression), and [`OutgoingQueue`] (channel priorities and drop-oldest
//! back-pressure) into a single synchronous loop that a session thread can
//! drive and flush into a [`Session`].
//!
//! Keeping this pipeline generic over [`DisplayBackend`] and [`Encoder`] lets
//! it run headless in CI with [`FakeDisplay`](libretab_display::FakeDisplay)
//! while `libretab-core` remains free of FFmpeg and OS display dependencies.

use std::time::{Duration, Instant};

use libretab_display::{DisplayBackend, DisplayError, OutputId};
use libretab_encode::{EncodeError, EncodedPacket, Encoder};
use libretab_proto::framing::{Channel, FrameFlags};
use libretab_proto::messages::{Capabilities, Codec, DisplayMode, Message, SetMode, StartDisplay};

use crate::error::Error;
use crate::outbound::{OutgoingQueue, PushError, QueuedFrame};
use crate::session::{Session, SessionWriter};
use crate::timing::{LatencySnapshot, TimingWindow};

/// How often the rolling latency percentiles are recomputed for `stats()`.
/// Recording is per frame, but sorting the sample windows is not, so it stays
/// off the per-frame path.
const LATENCY_ROLLUP: Duration = Duration::from_millis(500);

/// Default target bitrate for v0 display streaming (12 Mbps).
pub const DEFAULT_BITRATE_BPS: u32 = 12_000_000;

/// Default keyframe interval in seconds (ADR-0021).
pub const DEFAULT_KEYFRAME_SECONDS: u32 = 2;

/// Tuning parameters for [`DisplayPipeline`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PipelineConfig {
    /// Target CBR video bitrate in bits per second.
    pub bitrate_bps: u32,
    /// Periodic IDR interval in seconds.
    pub keyframe_seconds: u32,
    /// Repeat the last frame at the stream rate while capture is idle.
    ///
    /// A real monitor is scanned out continuously: when nothing changes it
    /// shows the same picture again. A damage-driven capture instead goes
    /// silent, which makes the stream bursty. With this enabled the pipeline
    /// keeps a steady 60 Hz signal (ADR-0028) at the cost of keeping the
    /// encoder and the tablet decoder busy while the screen is static.
    pub duplicate_idle_frames: bool,
}

impl Default for PipelineConfig {
    fn default() -> Self {
        Self {
            bitrate_bps: DEFAULT_BITRATE_BPS,
            keyframe_seconds: DEFAULT_KEYFRAME_SECONDS,
            duplicate_idle_frames: true,
        }
    }
}

/// Errors from [`DisplayPipeline`].
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum PipelineError {
    /// The tablet advertised no display modes.
    #[error("tablet advertised no display modes")]
    NoModes,

    /// The tablet does not support H.264 decoding for the chosen mode.
    #[error("tablet advertised no compatible H.264 decoder")]
    UnsupportedCodec,

    /// The virtual display backend failed.
    #[error("display error: {0}")]
    Display(#[from] DisplayError),

    /// The video encoder failed.
    #[error("encode error: {0}")]
    Encode(#[from] EncodeError),

    /// Queueing a non-droppable control message failed.
    #[error("outbound queue error: {0}")]
    Queue(#[from] PushError),

    /// Sending over the Noise session failed.
    #[error("session error: {0}")]
    Session(#[from] Error),

    /// Encoding control messages failed.
    #[error("protocol error: {0}")]
    Proto(#[from] libretab_proto::Error),
}

/// What one call to [`DisplayPipeline::step`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepOutcome {
    /// No new frame arrived before `timeout`.
    Idle,
    /// A frame arrived with no dirty rectangles and no pending keyframe request.
    SkippedUnchanged,
    /// A dirty frame arrived before its stream slot and was retained for it.
    SkippedCadence,
    /// A frame was submitted to the encoder.
    Encoded {
        /// Number of encoded packets queued.
        packets: usize,
        /// True if the OS switched the virtual output's mode on this frame.
        mode_changed: bool,
    },
    /// The last encoded frame was repeated to fill an idle stream slot.
    Duplicated {
        /// Number of encoded packets queued.
        packets: usize,
    },
}

/// Counters recorded by [`DisplayPipeline`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PipelineStats {
    /// Frames returned by the display backend.
    pub frames_captured: u64,
    /// Frames skipped because nothing changed (`dirty_rects` empty).
    pub frames_skipped_unchanged: u64,
    /// Dirty captures retained because they arrived ahead of the stream
    /// refresh. They are candidates for a later slot, not necessarily dropped.
    pub frames_skipped_cadence: u64,
    /// Frames submitted to the encoder.
    pub frames_encoded: u64,
    /// Frames repeated from the encoder's retained picture to fill an idle
    /// stream slot (ADR-0028).
    pub frames_duplicated: u64,
    /// Video packets dropped by the bounded outgoing queue.
    pub packets_dropped: u64,
    /// Most recent encode duration in microseconds.
    pub last_encode_us: u32,
    /// Rolling per-stage timings, refreshed at most every [`LATENCY_ROLLUP`].
    pub latency: LatencySnapshot,
}

/// Paces encoded frames to the tablet's declared refresh.
///
/// A real monitor is scanned out on a fixed clock: new content is shown at
/// the next refresh, and the previous picture is shown again when nothing
/// changed. This gate gives the stream the same shape. It accepts at most one
/// frame per stream interval, measured on the host clock; when the deadline
/// arrives with no fresh capture, [`DisplayPipeline`] repeats the last frame
/// instead. A capture that runs faster than the stream (KWin can commit an
/// evdi output above the mode's nominal refresh) is sampled at the stream
/// rate. An early capture is retained in one latest-frame slot and encoded at
/// the next slot; only a slot with no new content repeats the previous picture
/// (B-068, B-069).
#[derive(Debug, Clone, Copy)]
struct FrameCadence {
    /// Stream frame interval.
    interval: Duration,
    /// Host-clock instant at which the next frame may be encoded.
    next_at: Instant,
    /// False until the first frame establishes the stream's time origin.
    started: bool,
}

impl FrameCadence {
    fn new(refresh_mhz: u32, now: Instant) -> Self {
        Self {
            // `refresh_mhz` is millihertz, so this is microseconds per frame.
            interval: Duration::from_micros(1_000_000_000 / u64::from(refresh_mhz.max(1))),
            next_at: now,
            started: false,
        }
    }

    /// Interval between stream frames in microseconds.
    fn interval_us(&self) -> u64 {
        u64::try_from(self.interval.as_micros()).unwrap_or(u64::MAX)
    }

    /// Time until the next stream slot, or `None` before the first frame.
    fn wait(&self, now: Instant) -> Option<Duration> {
        self.started
            .then(|| self.next_at.saturating_duration_since(now))
    }

    /// True if a frame may be encoded now.
    ///
    /// `force` bypasses the deadline for a keyframe or a mode change. A
    /// forced frame that lands early re-anchors the grid, so the next frame is
    /// a full interval later instead of following the old slot immediately.
    fn accept(&mut self, now: Instant, force: bool) -> bool {
        let early = self.started && now < self.next_at;
        if early && !force {
            return false;
        }
        if !self.started {
            self.started = true;
            self.next_at = now;
        }
        if early {
            self.next_at = now + self.interval;
        } else {
            self.next_at += self.interval;
            if self.next_at <= now {
                // A capture stall must not build a backlog of frames to
                // encode back to back when it ends.
                self.next_at = now + self.interval;
            }
        }
        true
    }
}

/// The newest capture that arrived before its stream slot.
///
/// There is exactly one slot, so slow consumers cannot build a queue. Its
/// allocation is reused for every capture at the same mode; replacing it is a
/// copy, never a new allocation on the hot path.
#[derive(Debug)]
struct PendingFrame {
    mode: DisplayMode,
    format: libretab_encode::PixelFormat,
    stride: usize,
    data: Vec<u8>,
    /// Whether `data` contains a picture waiting for its slot. The allocation
    /// is kept when this becomes false so steady-state streaming never
    /// allocates a frame buffer per frame.
    ready: bool,
}

impl PendingFrame {
    fn replace(&mut self, frame: &libretab_display::CapturedFrame<'_>) {
        if self.mode != frame.mode
            || self.format != frame.format
            || self.stride != frame.stride
            || self.data.len() != frame.data.len()
        {
            self.mode = frame.mode;
            self.format = frame.format;
            self.stride = frame.stride;
            self.data.resize(frame.data.len(), 0);
        }
        self.data.copy_from_slice(frame.data);
        self.ready = true;
    }

    fn as_raw_frame(&self, force_keyframe: bool) -> libretab_encode::RawFrame<'_> {
        libretab_encode::RawFrame {
            width: u32::from(self.mode.width),
            height: u32::from(self.mode.height),
            format: self.format,
            stride: self.stride,
            data: &self.data,
            pts_us: 0,
            force_keyframe,
        }
    }
}

/// Drives capture -> encode -> prioritized [`OutgoingQueue`] for one display session.
///
/// Dropping the pipeline destroys its virtual output automatically so an
/// abnormal exit never leaves a stale monitor attached to the host OS.
pub struct DisplayPipeline<D: DisplayBackend, F> {
    display: D,
    output_id: OutputId,
    encoder: Option<Box<dyn Encoder>>,
    encoder_factory: F,
    config: PipelineConfig,
    active_mode: DisplayMode,
    queue: OutgoingQueue,
    packets: Vec<EncodedPacket>,
    force_keyframe: bool,
    cadence: FrameCadence,
    /// Repeat the last frame when capture is idle (ADR-0028).
    duplicate_idle_frames: bool,
    /// The newest early capture, encoded at the next stream slot.
    pending: Option<PendingFrame>,
    /// Timestamp handed to the next encoded frame. A synthetic, evenly spaced
    /// timeline keeps the tablet decoder's presentation clock smooth even
    /// when capture jitters or stalls.
    next_pts_us: u64,
    stats: PipelineStats,
    capture_times: TimingWindow,
    encode_times: TimingWindow,
    queue_times: TimingWindow,
    send_times: TimingWindow,
    last_rollup: Instant,
    destroyed: bool,
    /// Fixed clock for unit tests, so pacing can be simulated without
    /// sleeping. `None` means real time.
    #[cfg(test)]
    test_now: Option<Instant>,
}

impl<D, F> DisplayPipeline<D, F>
where
    D: DisplayBackend,
    F: FnMut(DisplayMode, &PipelineConfig) -> std::result::Result<Box<dyn Encoder>, EncodeError>,
{
    /// Create the virtual output from `tablet_caps`, open the initial encoder,
    /// and queue [`StartDisplay`] for the tablet.
    ///
    /// # Errors
    /// Returns [`PipelineError`] if `tablet_caps` lacks modes or an H.264
    /// decoder capable of the preferred mode, or if creating the output or
    /// opening the encoder fails.
    pub fn start(
        mut display: D,
        output_name: &str,
        tablet_caps: &Capabilities,
        config: PipelineConfig,
        mut encoder_factory: F,
    ) -> std::result::Result<Self, PipelineError> {
        let preferred = *tablet_caps
            .display_modes
            .first()
            .ok_or(PipelineError::NoModes)?;

        let supports_h264 = tablet_caps.decoders.iter().any(|dec| {
            dec.codec == Codec::H264
                && dec.max_width >= preferred.width
                && dec.max_height >= preferred.height
        });
        if !supports_h264 {
            return Err(PipelineError::UnsupportedCodec);
        }

        let output_id =
            display.create_output(output_name, &tablet_caps.display_modes, preferred)?;

        let encoder = match encoder_factory(preferred, &config) {
            Ok(enc) => enc,
            Err(err) => {
                // Do not leak the virtual output if opening the encoder fails.
                let _ = display.destroy_output(output_id);
                return Err(err.into());
            }
        };

        let mut queue = OutgoingQueue::new();
        let start_msg = Message::StartDisplay(StartDisplay { mode: preferred }).encode()?;
        queue.push(QueuedFrame::new(
            Channel::Control,
            FrameFlags::empty(),
            0,
            start_msg,
        ))?;

        let now = Instant::now();
        Ok(Self {
            display,
            output_id,
            encoder: Some(encoder),
            encoder_factory,
            config,
            active_mode: preferred,
            queue,
            packets: Vec::with_capacity(4),
            force_keyframe: true,
            cadence: FrameCadence::new(preferred.refresh_mhz, now),
            duplicate_idle_frames: config.duplicate_idle_frames,
            pending: None,
            next_pts_us: 0,
            stats: PipelineStats::default(),
            capture_times: TimingWindow::default(),
            encode_times: TimingWindow::default(),
            queue_times: TimingWindow::default(),
            send_times: TimingWindow::default(),
            last_rollup: now,
            destroyed: false,
            #[cfg(test)]
            test_now: None,
        })
    }

    /// Capture at most one frame, encode it if dirty or if a keyframe was
    /// requested, and push the resulting packets onto the outgoing queue.
    ///
    /// # Errors
    /// Returns [`PipelineError`] on capture, encode, or control-queue errors.
    pub fn step(&mut self, timeout: Duration) -> std::result::Result<StepOutcome, PipelineError> {
        // Capture the test clock before splitting the borrows; `clock` below
        // explains the split.
        #[cfg(test)]
        let test_now = self.test_now;
        #[cfg(not(test))]
        let test_now = ();

        // Split field borrows so `frame` (borrowed from `display`) can remain
        // alive across encoder/queue updates without double-borrowing `self`.
        let Self {
            display,
            output_id,
            encoder,
            encoder_factory,
            config,
            active_mode,
            queue,
            packets,
            force_keyframe,
            cadence,
            duplicate_idle_frames,
            pending,
            next_pts_us,
            stats,
            capture_times,
            encode_times,
            queue_times,
            ..
        } = self;

        // Wake for the next slot whenever a repeat or a retained frame could
        // be due. With repeats disabled and nothing retained, only a fresh
        // capture can do work, so the caller's full timeout is fine.
        let now = clock(test_now);
        let wait = if *duplicate_idle_frames || pending.as_ref().is_some_and(|p| p.ready) {
            cadence.wait(now).map_or(timeout, |due| timeout.min(due))
        } else {
            timeout
        };

        let capture_started = Instant::now();
        let frame = display.next_frame(*output_id, wait)?;
        // `next_frame` may have blocked until the slot; the pacing decision
        // must use the instant it actually returned.
        let now = clock(test_now);
        let mut outcome = StepOutcome::Idle;

        if let Some(frame) = frame {
            capture_times.record(capture_started.elapsed());
            stats.frames_captured += 1;

            let mut mode_changed = false;
            let frame_mode = frame.mode;

            if frame_mode != *active_mode {
                // A retained frame belongs to the old mode and cannot be
                // submitted to the new encoder. Keep the allocation for reuse.
                if let Some(pending) = pending.as_mut() {
                    pending.ready = false;
                }
                // Drain the old encoder before switching resolution so the
                // decoder receives a clean stream boundary before SetMode, and
                // drop it before the replacement is opened (B-008): NVENC's
                // driver worker thread crashed when a new session was created
                // while the previous one was being torn down.
                if let Some(mut old_encoder) = encoder.take() {
                    packets.clear();
                    old_encoder.flush(packets)?;
                    enqueue_packets(queue, packets, force_keyframe, stats)?;
                }

                let set_mode = Message::SetMode(SetMode { mode: frame_mode }).encode()?;
                queue.push(QueuedFrame::new(
                    Channel::Control,
                    FrameFlags::empty(),
                    0,
                    set_mode,
                ))?;

                *encoder = Some(encoder_factory(frame_mode, config)?);
                *active_mode = frame_mode;
                *cadence = FrameCadence::new(frame_mode.refresh_mhz, now);
                *force_keyframe = true;
                mode_changed = true;
            }

            if !frame.is_dirty() && !*force_keyframe {
                stats.frames_skipped_unchanged += 1;
                outcome = StepOutcome::SkippedUnchanged;
            } else if !cadence.accept(now, *force_keyframe || mode_changed) {
                stats.frames_skipped_cadence += 1;
                // Keep only the newest early picture. The next slot encodes
                // this frame instead of repeating something older (B-069).
                if frame.is_dirty() {
                    match pending.as_mut() {
                        Some(pending) => pending.replace(&frame),
                        None => {
                            let mut retained = PendingFrame {
                                mode: frame.mode,
                                format: frame.format,
                                stride: frame.stride,
                                data: Vec::new(),
                                ready: false,
                            };
                            retained.replace(&frame);
                            *pending = Some(retained);
                        }
                    }
                }
                outcome = StepOutcome::SkippedCadence;
            } else {
                // The live capture is newer than anything retained. Keep the
                // retained allocation for the next early frame.
                if let Some(pending) = pending.as_mut() {
                    pending.ready = false;
                }
                let keyframe = *force_keyframe;
                *force_keyframe = false;

                packets.clear();
                let mut raw = frame.as_raw_frame(keyframe);
                // A synthetic, evenly spaced timeline: capture jitter and
                // stalls then cannot reorder or bunch the decoder's
                // presentation clock.
                raw.pts_us = *next_pts_us;
                *next_pts_us = next_pts_us.saturating_add(cadence.interval_us());
                let started = Instant::now();
                // `start` opens an encoder and every mode change replaces it
                // before reaching this point, so it cannot be `None` here.
                let encoder = encoder
                    .as_mut()
                    .expect("encoder is initialized before encoding");
                encoder.encode(&raw, packets)?;
                let elapsed_us = u32::try_from(started.elapsed().as_micros()).unwrap_or(u32::MAX);
                stats.last_encode_us = elapsed_us;
                stats.frames_encoded += 1;
                encode_times.record(Duration::from_micros(u64::from(elapsed_us)));

                let encoded_count = packets.len();
                let queue_started = Instant::now();
                enqueue_packets(queue, packets, force_keyframe, stats)?;
                queue_times.record(queue_started.elapsed());

                outcome = StepOutcome::Encoded {
                    packets: encoded_count,
                    mode_changed,
                };
            }
        }

        if matches!(outcome, StepOutcome::Encoded { .. }) {
            return Ok(outcome);
        }

        // No fresh frame was ready at the slot. Encode the newest early
        // capture, if there is one, rather than discarding it and repeating
        // the older picture. This is what makes the stream look like a monitor
        // scanout instead of a series of damage notifications (B-069).
        if pending.as_ref().is_some_and(|p| p.ready) && cadence.accept(now, *force_keyframe) {
            // The condition above guarantees a value. Clear only its readiness
            // so the next early capture can reuse the same allocation.
            let retained = pending.as_mut().expect("pending was just checked");
            retained.ready = false;
            let keyframe = *force_keyframe;
            *force_keyframe = false;

            packets.clear();
            let mut raw = retained.as_raw_frame(keyframe);
            raw.pts_us = *next_pts_us;
            *next_pts_us = next_pts_us.saturating_add(cadence.interval_us());
            let started = Instant::now();
            let encoder = encoder
                .as_mut()
                .expect("encoder is initialized before encoding");
            encoder.encode(&raw, packets)?;
            let elapsed_us = u32::try_from(started.elapsed().as_micros()).unwrap_or(u32::MAX);
            stats.last_encode_us = elapsed_us;
            stats.frames_encoded += 1;
            encode_times.record(Duration::from_micros(u64::from(elapsed_us)));

            let encoded_count = packets.len();
            let queue_started = Instant::now();
            enqueue_packets(queue, packets, force_keyframe, stats)?;
            queue_times.record(queue_started.elapsed());

            return Ok(StepOutcome::Encoded {
                packets: encoded_count,
                mode_changed: false,
            });
        }

        // No new picture exists for this slot. Repeat the last one so the
        // tablet keeps receiving a real-monitor signal. A keyframe request
        // forces the repeat even off-cadence, so recovery does not wait.
        if *duplicate_idle_frames
            && !pending.as_ref().is_some_and(|p| p.ready)
            && cadence.wait(now).is_some()
            && cadence.accept(now, *force_keyframe)
        {
            let keyframe = *force_keyframe;
            *force_keyframe = false;

            packets.clear();
            let pts_us = *next_pts_us;
            *next_pts_us = next_pts_us.saturating_add(cadence.interval_us());
            let started = Instant::now();
            let encoder = encoder
                .as_mut()
                .expect("encoder is initialized before encoding");
            encoder.encode_last(pts_us, keyframe, packets)?;
            let elapsed_us = u32::try_from(started.elapsed().as_micros()).unwrap_or(u32::MAX);
            stats.last_encode_us = elapsed_us;
            stats.frames_duplicated += 1;
            encode_times.record(Duration::from_micros(u64::from(elapsed_us)));

            let encoded_count = packets.len();
            let queue_started = Instant::now();
            enqueue_packets(queue, packets, force_keyframe, stats)?;
            queue_times.record(queue_started.elapsed());

            return Ok(StepOutcome::Duplicated {
                packets: encoded_count,
            });
        }

        Ok(outcome)
    }

    /// Request an IDR on the next encoded frame (for example after receiving
    /// [`Message::KeyframeRequest`] from the tablet).
    pub fn request_keyframe(&mut self) {
        self.force_keyframe = true;
    }

    /// Pin the pipeline clock so tests can simulate pacing without sleeping.
    #[cfg(test)]
    fn set_test_now(&mut self, now: Instant) {
        self.test_now = Some(now);
    }

    /// Flush all queued frames into `session`, highest priority first.
    ///
    /// # Errors
    /// Returns [`PipelineError::Session`] if writing to `session` fails.
    pub fn drain_to(&mut self, session: &mut Session) -> std::result::Result<usize, PipelineError> {
        Ok(session.flush_queue(&mut self.queue)?)
    }

    /// Flush all queued frames into a split [`SessionWriter`], highest priority first.
    ///
    /// # Errors
    /// Returns [`PipelineError::Session`] if writing to `writer` fails.
    pub fn drain_to_writer(
        &mut self,
        writer: &mut SessionWriter,
    ) -> std::result::Result<usize, PipelineError> {
        Ok(writer.flush_queue(&mut self.queue)?)
    }

    /// Mutable access to the underlying [`OutgoingQueue`] (e.g. to send pings or stats).
    pub fn queue_mut(&mut self) -> &mut OutgoingQueue {
        &mut self.queue
    }

    /// Mutable access to the display backend (for example to trigger test mode switches).
    pub fn display_mut(&mut self) -> &mut D {
        &mut self.display
    }

    /// The virtual output handle owned by this pipeline.
    #[must_use]
    pub const fn output_id(&self) -> OutputId {
        self.output_id
    }

    /// The mode currently configured on the encoder.
    #[must_use]
    pub const fn active_mode(&self) -> DisplayMode {
        self.active_mode
    }

    /// Record how long flushing the queued frames into the session took.
    ///
    /// The session writer lives outside the pipeline, so the caller times
    /// [`Self::drain_to_writer`] and reports the duration here. Call it only
    /// when frames were actually written, so idle polls do not dilute the
    /// samples.
    pub fn record_send(&mut self, elapsed: Duration) {
        self.send_times.record(elapsed);
    }

    /// Pipeline counters collected so far, including rolling latency
    /// percentiles (recomputed at most once per [`LATENCY_ROLLUP`]).
    #[must_use]
    pub fn stats(&mut self) -> PipelineStats {
        if self.stats.latency.frames == 0 || self.last_rollup.elapsed() >= LATENCY_ROLLUP {
            self.stats.latency = LatencySnapshot {
                capture: self.capture_times.timing(),
                encode: self.encode_times.timing(),
                queue: self.queue_times.timing(),
                send: self.send_times.timing(),
                frames: u32::try_from(self.encode_times.len()).unwrap_or(u32::MAX),
            };
            self.last_rollup = Instant::now();
        }
        self.stats
    }

    /// Name of the encoder backend currently in use (for status reporting).
    #[must_use]
    pub fn encoder_backend(&self) -> &'static str {
        self.encoder
            .as_ref()
            .map_or("unknown", |encoder| encoder.backend_name())
    }

    /// Flush the encoder, optionally send any remaining packets to `session`,
    /// and destroy the virtual display output.
    ///
    /// # Errors
    /// Returns [`PipelineError`] if flushing or sending fails; the virtual
    /// output is always destroyed.
    pub fn finish(
        mut self,
        session: Option<&mut Session>,
    ) -> std::result::Result<(), PipelineError> {
        let flush_res = self.flush_remaining();
        let send_res = if let (Ok(()), Some(sess)) = (&flush_res, session) {
            self.drain_to(sess).map(|_| ())
        } else {
            Ok(())
        };
        self.destroyed = true;
        let destroy_res = self.display.destroy_output(self.output_id);
        flush_res?;
        send_res?;
        destroy_res?;
        Ok(())
    }

    /// Flush the encoder, send any remaining packets to `writer`, and destroy
    /// the virtual display output.
    ///
    /// # Errors
    /// Returns [`PipelineError`] if flushing or sending fails; the virtual
    /// output is always destroyed.
    pub fn finish_with_writer(
        mut self,
        writer: Option<&mut SessionWriter>,
    ) -> std::result::Result<(), PipelineError> {
        let flush_res = self.flush_remaining();
        let send_res = if let (Ok(()), Some(w)) = (&flush_res, writer) {
            self.drain_to_writer(w).map(|_| ())
        } else {
            Ok(())
        };
        self.destroyed = true;
        let destroy_res = self.display.destroy_output(self.output_id);
        flush_res?;
        send_res?;
        destroy_res?;
        Ok(())
    }

    fn flush_remaining(&mut self) -> std::result::Result<(), PipelineError> {
        if let Some(encoder) = self.encoder.as_mut() {
            encoder
                .flush(&mut self.packets)
                .map_err(PipelineError::from)?;
        }
        enqueue_packets(
            &mut self.queue,
            &mut self.packets,
            &mut self.force_keyframe,
            &mut self.stats,
        )
    }
}

/// Read the pipeline clock: a fixed instant in unit tests (so pacing can be
/// simulated without sleeping), real time everywhere else.
#[cfg(test)]
fn clock(test_now: Option<Instant>) -> Instant {
    test_now.unwrap_or_else(Instant::now)
}

/// Read the pipeline clock. Tests use the `Option<Instant>` form above.
#[cfg(not(test))]
fn clock(_test_now: ()) -> Instant {
    Instant::now()
}

fn enqueue_packets(
    queue: &mut OutgoingQueue,
    packets: &mut Vec<EncodedPacket>,
    force_keyframe: &mut bool,
    stats: &mut PipelineStats,
) -> std::result::Result<(), PipelineError> {
    for pkt in packets.drain(..) {
        let flags = if pkt.keyframe {
            FrameFlags::KEYFRAME
        } else {
            FrameFlags::empty()
        };
        queue.push(QueuedFrame::new(
            Channel::Video,
            flags,
            pkt.pts_us,
            pkt.data,
        ))?;
        if queue.take_keyframe_request() {
            // Dropping an older video frame can leave the tablet decoder
            // without a reference, so force an IDR on the next frame.
            *force_keyframe = true;
        }
    }
    stats.packets_dropped = queue.dropped(Channel::Video);
    Ok(())
}

impl<D: DisplayBackend, F> Drop for DisplayPipeline<D, F> {
    fn drop(&mut self) {
        if !self.destroyed {
            let _ = self.display.destroy_output(self.output_id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use libretab_display::{CapturedFrame, DirtyRect, FakeDisplay, FakeFrameBehavior, PixelFormat};
    use libretab_encode::{EncoderConfig, RawFrame};
    use libretab_proto::messages::{Decoder, InputCapabilities, MediaCapabilities};

    struct StubEncoder {
        config: EncoderConfig,
        flushed: bool,
        has_frame: bool,
        forced_keyframes: Vec<u64>,
        /// `(pts_us, force_keyframe)` for every repeated frame.
        repeats: Vec<(u64, bool)>,
        drop_flag: Option<Arc<AtomicBool>>,
    }

    impl StubEncoder {
        fn open(mode: DisplayMode, cfg: &PipelineConfig) -> std::result::Result<Self, EncodeError> {
            let config = EncoderConfig::from_display_mode(
                mode.width,
                mode.height,
                mode.refresh_mhz,
                cfg.bitrate_bps,
                cfg.keyframe_seconds,
            )?;
            Ok(Self {
                config,
                flushed: false,
                has_frame: false,
                forced_keyframes: Vec::new(),
                repeats: Vec::new(),
                drop_flag: None,
            })
        }
    }

    impl Drop for StubEncoder {
        fn drop(&mut self) {
            if let Some(flag) = &self.drop_flag {
                flag.store(true, Ordering::SeqCst);
            }
        }
    }

    impl Encoder for StubEncoder {
        fn backend_name(&self) -> &'static str {
            "stub"
        }

        fn config(&self) -> &EncoderConfig {
            &self.config
        }

        fn encode(
            &mut self,
            frame: &RawFrame<'_>,
            out: &mut Vec<EncodedPacket>,
        ) -> std::result::Result<(), EncodeError> {
            frame.validate(
                self.config.width,
                self.config.height,
                libretab_encode::PixelFormat::Bgra8,
            )?;
            if frame.force_keyframe {
                self.forced_keyframes.push(frame.pts_us);
            }
            self.has_frame = true;
            out.push(EncodedPacket {
                pts_us: frame.pts_us,
                keyframe: frame.force_keyframe,
                // Keep one source pixel in the packet so pacing tests can tell
                // which capture was encoded, not merely how many were encoded.
                data: vec![0x00, 0x00, 0x00, 0x01, frame.data[0]],
            });
            Ok(())
        }

        fn encode_last(
            &mut self,
            pts_us: u64,
            force_keyframe: bool,
            out: &mut Vec<EncodedPacket>,
        ) -> std::result::Result<(), EncodeError> {
            if !self.has_frame {
                return Err(EncodeError::NoFrame);
            }
            self.repeats.push((pts_us, force_keyframe));
            out.push(EncodedPacket {
                pts_us,
                keyframe: force_keyframe,
                data: vec![0x00, 0x00, 0x00, 0x01, 0x65],
            });
            Ok(())
        }

        fn flush(&mut self, _out: &mut Vec<EncodedPacket>) -> std::result::Result<(), EncodeError> {
            self.flushed = true;
            Ok(())
        }
    }

    /// Duplication is off by default in tests so wall-clock assertions do not
    /// depend on how fast the test machine is; tests about the repeat feature
    /// enable it explicitly.
    fn config() -> PipelineConfig {
        PipelineConfig {
            duplicate_idle_frames: false,
            ..PipelineConfig::default()
        }
    }

    /// The test default plus idle-frame repetition.
    fn duplicate_config() -> PipelineConfig {
        PipelineConfig {
            duplicate_idle_frames: true,
            ..config()
        }
    }

    fn caps(modes: Vec<DisplayMode>, has_h264: bool) -> Capabilities {
        Capabilities {
            display_modes: modes,
            decoders: if has_h264 {
                vec![Decoder {
                    codec: Codec::H264,
                    profile: None,
                    max_width: 2560,
                    max_height: 1600,
                    low_latency: true,
                }]
            } else {
                vec![]
            },
            input: InputCapabilities {
                touch_points: 10,
                pen: None,
            },
            media: MediaCapabilities {
                camera: false,
                camera_count: 0,
                microphone: false,
                speakers: false,
            },
            app_version: "0.1.0".into(),
        }
    }

    /// A backend that delivers dirty frames at a fixed rate, independent of
    /// the stream mode. Used to check that the cadence gate throttles a
    /// compositor that commits faster than the tablet's refresh.
    struct FastDisplay {
        mode: DisplayMode,
        step_us: u64,
        pts_us: u64,
        buffer: Vec<u8>,
        rects: Vec<DirtyRect>,
    }

    impl FastDisplay {
        fn new(mode: DisplayMode, step_us: u64) -> Self {
            Self {
                mode,
                step_us,
                pts_us: 0,
                buffer: vec![0; usize::from(mode.width) * usize::from(mode.height) * 4],
                rects: vec![DirtyRect::full(
                    u32::from(mode.width),
                    u32::from(mode.height),
                )],
            }
        }
    }

    impl DisplayBackend for FastDisplay {
        fn name(&self) -> &'static str {
            "fast-test"
        }

        fn create_output(
            &mut self,
            _name: &str,
            _modes: &[DisplayMode],
            _preferred: DisplayMode,
        ) -> std::result::Result<OutputId, DisplayError> {
            Ok(OutputId::from_raw(1))
        }

        fn next_frame(
            &mut self,
            _id: OutputId,
            _timeout: Duration,
        ) -> std::result::Result<Option<CapturedFrame<'_>>, DisplayError> {
            let pts_us = self.pts_us;
            self.pts_us = self.pts_us.saturating_add(self.step_us);
            Ok(Some(CapturedFrame {
                mode: self.mode,
                format: PixelFormat::Bgra8,
                stride: usize::from(self.mode.width) * 4,
                data: &self.buffer,
                pts_us,
                dirty_rects: &self.rects,
            }))
        }

        fn active_mode(
            &self,
            _id: OutputId,
        ) -> std::result::Result<Option<DisplayMode>, DisplayError> {
            Ok(Some(self.mode))
        }

        fn destroy_output(&mut self, _id: OutputId) -> std::result::Result<(), DisplayError> {
            Ok(())
        }
    }

    #[test]
    fn cadence_throttles_a_fast_backend_to_the_stream_rate() {
        let mode = DisplayMode {
            width: 16,
            height: 16,
            refresh_mhz: 60_000,
        };
        let mut pipeline = DisplayPipeline::start(
            FastDisplay::new(mode, 1_000_000_000 / 65_000),
            "FastTab",
            &caps(vec![mode], true),
            config(),
            |mode, cfg| Ok(Box::new(StubEncoder::open(mode, cfg)?)),
        )
        .expect("start");
        pipeline.queue_mut().pop().expect("StartDisplay");

        // Drive the pipeline clock by hand: 650 frames at 65 Hz is 10 s of
        // simulated time, which must not be a 10 s test.
        let mut now = Instant::now();
        let step = Duration::from_micros(1_000_000_000 / 65_000);
        let mut encoded = 0;
        for _ in 0..650 {
            now += step;
            pipeline.set_test_now(now);
            if matches!(
                pipeline.step(Duration::ZERO).expect("step"),
                StepOutcome::Encoded { .. }
            ) {
                encoded += 1;
            }
            // The daemon drains after every step; do the same so back-pressure
            // does not force extra keyframes and skew the count.
            while pipeline.queue_mut().pop().is_some() {}
        }

        let stats = pipeline.stats();
        assert!((595..=605).contains(&encoded), "encoded {encoded}");
        assert_eq!(stats.frames_captured, 650);
        assert_eq!(stats.frames_encoded, encoded);
        assert_eq!(stats.frames_skipped_cadence, 650 - encoded);

        pipeline.finish(None).expect("finish");
    }

    #[test]
    fn skips_unchanged_frames_and_handles_mode_switches() {
        let m1 = DisplayMode {
            width: 320,
            height: 240,
            refresh_mhz: 60_000,
        };
        let m2 = DisplayMode {
            width: 160,
            height: 120,
            refresh_mhz: 60_000,
        };
        let mut pipeline = DisplayPipeline::start(
            FakeDisplay::new(),
            "FakeTab",
            &caps(vec![m1, m2], true),
            config(),
            |mode, cfg| Ok(Box::new(StubEncoder::open(mode, cfg)?)),
        )
        .expect("start");

        // Initial StartDisplay control message must already be queued.
        let start = pipeline.queue_mut().pop().expect("StartDisplay");
        assert_eq!(start.channel, Channel::Control);
        assert_eq!(
            Message::decode(&start.payload).expect("decode"),
            Message::StartDisplay(StartDisplay { mode: m1 })
        );

        // First frame encodes with keyframe; second unchanged frame is skipped.
        assert_eq!(
            pipeline.step(Duration::from_millis(10)).expect("step 1"),
            StepOutcome::Encoded {
                packets: 1,
                mode_changed: false
            }
        );
        let first_pkt = pipeline.queue_mut().pop().expect("first video packet");
        assert!(first_pkt.flags.contains(FrameFlags::KEYFRAME));

        let id = pipeline.output_id();
        pipeline
            .display_mut()
            .set_behavior(id, FakeFrameBehavior::Unchanged)
            .expect("unchanged");
        assert_eq!(
            pipeline.step(Duration::from_millis(10)).expect("step 2"),
            StepOutcome::SkippedUnchanged
        );

        // Switching mode queues SetMode and forces a keyframe at the new resolution.
        pipeline
            .display_mut()
            .set_behavior(id, FakeFrameBehavior::Dirty)
            .expect("dirty");
        pipeline
            .display_mut()
            .switch_mode(id, m2)
            .expect("switch mode");
        assert_eq!(
            pipeline.step(Duration::from_millis(10)).expect("step 3"),
            StepOutcome::Encoded {
                packets: 1,
                mode_changed: true
            }
        );
        assert_eq!(pipeline.active_mode(), m2);

        let set_mode = pipeline.queue_mut().pop().expect("SetMode");
        assert_eq!(set_mode.channel, Channel::Control);
        assert_eq!(
            Message::decode(&set_mode.payload).expect("decode"),
            Message::SetMode(SetMode { mode: m2 })
        );

        let switched_pkt = pipeline.queue_mut().pop().expect("switched packet");
        assert!(switched_pkt.flags.contains(FrameFlags::KEYFRAME));
        assert_eq!(pipeline.stats().frames_skipped_unchanged, 1);

        pipeline.finish(None).expect("finish");
    }

    #[test]
    fn repeats_the_last_frame_when_capture_goes_idle() {
        let mode = DisplayMode {
            width: 320,
            height: 240,
            refresh_mhz: 60_000,
        };
        let mut pipeline = DisplayPipeline::start(
            FakeDisplay::new(),
            "FakeTab",
            &caps(vec![mode], true),
            duplicate_config(),
            |mode, cfg| Ok(Box::new(StubEncoder::open(mode, cfg)?)),
        )
        .expect("start");
        pipeline.queue_mut().pop().expect("StartDisplay");

        let start = Instant::now();
        pipeline.set_test_now(start);
        assert_eq!(
            pipeline.step(Duration::ZERO).expect("first frame"),
            StepOutcome::Encoded {
                packets: 1,
                mode_changed: false
            }
        );
        let first = pipeline.queue_mut().pop().expect("first packet");
        assert!(first.flags.contains(FrameFlags::KEYFRAME));
        assert_eq!(first.pts_us, 0);

        let id = pipeline.output_id();
        pipeline
            .display_mut()
            .set_behavior(id, FakeFrameBehavior::Timeout)
            .expect("idle");

        // Nothing is due before the slot, so the stream stays quiet.
        pipeline.set_test_now(start + Duration::from_micros(16_000));
        assert_eq!(
            pipeline.step(Duration::ZERO).expect("early poll"),
            StepOutcome::Idle
        );

        // At the slot the retained picture is re-sent on the next timestamp.
        let interval = Duration::from_micros(1_000_000_000 / 60_000);
        pipeline.set_test_now(start + interval);
        assert_eq!(
            pipeline.step(Duration::ZERO).expect("repeat"),
            StepOutcome::Duplicated { packets: 1 }
        );
        let repeat = pipeline.queue_mut().pop().expect("repeat packet");
        assert!(!repeat.flags.contains(FrameFlags::KEYFRAME));
        assert_eq!(
            repeat.pts_us,
            u64::try_from(interval.as_micros()).expect("fits")
        );

        let stats = pipeline.stats();
        assert_eq!(stats.frames_captured, 1);
        assert_eq!(stats.frames_encoded, 1);
        assert_eq!(stats.frames_duplicated, 1);

        pipeline.finish(None).expect("finish");
    }

    #[test]
    fn does_not_repeat_when_duplication_is_disabled() {
        let mode = DisplayMode {
            width: 320,
            height: 240,
            refresh_mhz: 60_000,
        };
        let mut pipeline = DisplayPipeline::start(
            FakeDisplay::new(),
            "FakeTab",
            &caps(vec![mode], true),
            config(),
            |mode, cfg| Ok(Box::new(StubEncoder::open(mode, cfg)?)),
        )
        .expect("start");
        pipeline.queue_mut().pop().expect("StartDisplay");

        let start = Instant::now();
        pipeline.set_test_now(start);
        pipeline.step(Duration::ZERO).expect("first frame");
        let _ = pipeline.queue_mut().pop();

        let id = pipeline.output_id();
        pipeline
            .display_mut()
            .set_behavior(id, FakeFrameBehavior::Timeout)
            .expect("idle");
        pipeline.set_test_now(start + Duration::from_secs(1));
        assert_eq!(
            pipeline.step(Duration::ZERO).expect("idle poll"),
            StepOutcome::Idle
        );
        assert_eq!(pipeline.stats().frames_duplicated, 0);

        pipeline.finish(None).expect("finish");
    }

    #[test]
    fn a_keyframe_request_repeats_the_last_frame_off_cadence() {
        let mode = DisplayMode {
            width: 320,
            height: 240,
            refresh_mhz: 60_000,
        };
        let mut pipeline = DisplayPipeline::start(
            FakeDisplay::new(),
            "FakeTab",
            &caps(vec![mode], true),
            duplicate_config(),
            |mode, cfg| Ok(Box::new(StubEncoder::open(mode, cfg)?)),
        )
        .expect("start");
        pipeline.queue_mut().pop().expect("StartDisplay");

        let start = Instant::now();
        pipeline.set_test_now(start);
        pipeline.step(Duration::ZERO).expect("first frame");
        let _ = pipeline.queue_mut().pop();

        let id = pipeline.output_id();
        pipeline
            .display_mut()
            .set_behavior(id, FakeFrameBehavior::Timeout)
            .expect("idle");
        pipeline.request_keyframe();

        // Well before the slot, but recovery must not wait for it.
        pipeline.set_test_now(start + Duration::from_millis(1));
        assert_eq!(
            pipeline.step(Duration::ZERO).expect("forced repeat"),
            StepOutcome::Duplicated { packets: 1 }
        );
        let repeat = pipeline.queue_mut().pop().expect("repeat packet");
        assert!(repeat.flags.contains(FrameFlags::KEYFRAME));

        pipeline.finish(None).expect("finish");
    }

    #[test]
    fn fresh_content_wins_over_a_repeat_at_the_slot() {
        let mode = DisplayMode {
            width: 320,
            height: 240,
            refresh_mhz: 60_000,
        };
        let mut pipeline = DisplayPipeline::start(
            FakeDisplay::new(),
            "FakeTab",
            &caps(vec![mode], true),
            duplicate_config(),
            |mode, cfg| Ok(Box::new(StubEncoder::open(mode, cfg)?)),
        )
        .expect("start");
        pipeline.queue_mut().pop().expect("StartDisplay");

        let start = Instant::now();
        pipeline.set_test_now(start);
        pipeline.step(Duration::ZERO).expect("first frame");
        let _ = pipeline.queue_mut().pop();

        // The fake display keeps producing dirty frames, so the slot is
        // filled by fresh content rather than a repeat.
        pipeline.set_test_now(start + Duration::from_micros(1_000_000_000 / 60_000));
        assert_eq!(
            pipeline.step(Duration::ZERO).expect("fresh frame"),
            StepOutcome::Encoded {
                packets: 1,
                mode_changed: false
            }
        );
        assert_eq!(pipeline.stats().frames_duplicated, 0);

        pipeline.finish(None).expect("finish");
    }

    /// Run a fixed-rate dirty capture for two simulated seconds, polling every
    /// millisecond. Between captures the backend times out, just as evdi does
    /// when the pipeline wakes it for a stream slot.
    fn moving_capture_stats(capture_mhz: u32) -> PipelineStats {
        let mode = DisplayMode {
            width: 16,
            height: 16,
            refresh_mhz: 60_000,
        };
        let mut pipeline = DisplayPipeline::start(
            FakeDisplay::new(),
            "FakeTab",
            &caps(vec![mode], true),
            duplicate_config(),
            |mode, cfg| Ok(Box::new(StubEncoder::open(mode, cfg)?)),
        )
        .expect("start");
        pipeline.queue_mut().pop().expect("StartDisplay");

        let id = pipeline.output_id();
        let start = Instant::now();
        pipeline.set_test_now(start);
        pipeline.step(Duration::ZERO).expect("first frame");
        while pipeline.queue_mut().pop().is_some() {}

        let capture_interval = Duration::from_micros(1_000_000_000 / u64::from(capture_mhz));
        let mut next_capture = capture_interval;
        for tick in 1..=2_000 {
            let elapsed = Duration::from_millis(tick);
            let dirty = elapsed >= next_capture;
            pipeline
                .display_mut()
                .set_behavior(
                    id,
                    if dirty {
                        FakeFrameBehavior::Dirty
                    } else {
                        FakeFrameBehavior::Timeout
                    },
                )
                .expect("set behavior");
            if dirty {
                next_capture += capture_interval;
            }
            pipeline.set_test_now(start + elapsed);
            pipeline.step(Duration::ZERO).expect("step");
            while pipeline.queue_mut().pop().is_some() {}
        }

        let stats = pipeline.stats();
        pipeline.finish(None).expect("finish");
        stats
    }

    #[test]
    fn moving_content_is_not_starved_by_idle_repeats() {
        // A repeat must not consume a 65 Hz slot and make the next real
        // capture early forever.
        let stats = moving_capture_stats(65_000);
        assert!(
            (110..=130).contains(&stats.frames_encoded),
            "65 Hz content produced {} fresh frames in 2 s ({} repeats)",
            stats.frames_encoded,
            stats.frames_duplicated
        );
        assert!(
            stats.frames_duplicated <= 2,
            "continuous 65 Hz motion produced {} repeats",
            stats.frames_duplicated
        );
    }

    #[test]
    fn an_early_capture_is_shown_at_the_next_slot() {
        let mode = DisplayMode {
            width: 16,
            height: 16,
            refresh_mhz: 60_000,
        };
        let mut pipeline = DisplayPipeline::start(
            FakeDisplay::new(),
            "FakeTab",
            &caps(vec![mode], true),
            duplicate_config(),
            |mode, cfg| Ok(Box::new(StubEncoder::open(mode, cfg)?)),
        )
        .expect("start");
        pipeline.queue_mut().pop().expect("StartDisplay");

        let id = pipeline.output_id();
        let start = Instant::now();
        pipeline.set_test_now(start);
        pipeline.step(Duration::ZERO).expect("first frame");
        while pipeline.queue_mut().pop().is_some() {}

        // These pictures miss the first slot by 1 ms. A real monitor shows the
        // newest one at the next slot; neither may be discarded in favor of an
        // older repeat merely because the compositor was early.
        pipeline.set_test_now(start + Duration::from_micros(15_667));
        assert_eq!(
            pipeline.step(Duration::ZERO).expect("early capture"),
            StepOutcome::SkippedCadence
        );
        pipeline.set_test_now(start + Duration::from_micros(15_767));
        assert_eq!(
            pipeline.step(Duration::ZERO).expect("newer early capture"),
            StepOutcome::SkippedCadence
        );
        pipeline
            .display_mut()
            .set_behavior(id, FakeFrameBehavior::Timeout)
            .expect("idle");
        pipeline.set_test_now(start + Duration::from_micros(16_667));
        assert_eq!(
            pipeline.step(Duration::ZERO).expect("next slot"),
            StepOutcome::Encoded {
                packets: 1,
                mode_changed: false
            }
        );
        let packet = pipeline.queue_mut().pop().expect("encoded packet");
        // FakeDisplay's first pixel advances by 7 per capture: 0, 7, 14.
        assert_eq!(packet.payload[4], 14, "the newest early frame must win");
        assert_eq!(pipeline.stats().frames_encoded, 2);
        assert_eq!(pipeline.stats().frames_duplicated, 0);
        let retained = pipeline.pending.as_ref().expect("allocation retained");
        assert!(!retained.ready);
        assert!(!retained.data.is_empty());

        pipeline.finish(None).expect("finish");
    }

    #[test]
    fn thirty_hz_content_is_sampled_at_every_other_slot() {
        // A real 60 Hz monitor shows each 30 Hz picture twice. Dropping an
        // early capture and repeating the older encoded picture is not
        // equivalent, even if the total packet rate stays at 60.
        let stats = moving_capture_stats(30_000);
        assert!(
            (55..=65).contains(&stats.frames_encoded),
            "30 Hz content produced {} fresh frames in 2 s ({} repeats)",
            stats.frames_encoded,
            stats.frames_duplicated
        );
        assert!(
            (50..=70).contains(&stats.frames_duplicated),
            "30 Hz content produced {} repeats in 2 s",
            stats.frames_duplicated
        );
    }

    #[test]
    fn stats_report_per_stage_latency() {
        let m1 = DisplayMode {
            width: 320,
            height: 240,
            refresh_mhz: 60_000,
        };
        let mut pipeline = DisplayPipeline::start(
            FakeDisplay::new(),
            "FakeTab",
            &caps(vec![m1], true),
            config(),
            |mode, cfg| Ok(Box::new(StubEncoder::open(mode, cfg)?)),
        )
        .expect("start");
        pipeline.queue_mut().pop().expect("StartDisplay");

        pipeline.step(Duration::from_millis(10)).expect("step");
        pipeline.record_send(Duration::from_micros(700));

        let stats = pipeline.stats();
        assert_eq!(stats.latency.frames, 1, "one encoded frame in the window");
        assert_eq!(stats.latency.send.p50_us, 700);
        assert_eq!(stats.latency.send.p95_us, 700);
        // The stub encoder is fast but the sample must still be ordered.
        assert!(stats.latency.encode.p50_us <= stats.latency.encode.p95_us);
        assert!(stats.latency.capture.p50_us <= stats.latency.capture.p95_us);
        // Recording a frame must not disturb the frame counters.
        assert_eq!(stats.frames_captured, 1);
        assert_eq!(stats.frames_encoded, 1);

        pipeline.finish(None).expect("finish");
    }

    #[test]
    fn cadence_holds_the_stream_rate_when_capture_runs_faster() {
        let mut now = Instant::now();
        let mut cadence = FrameCadence::new(60_000, now);
        // 65 Hz capture for 10 simulated seconds.
        let step = Duration::from_micros(1_000_000_000 / 65_000);
        let mut accepted = 0;
        for _ in 0..650 {
            now += step;
            if cadence.accept(now, false) {
                accepted += 1;
            }
        }
        assert!(
            (595..=605).contains(&accepted),
            "65 Hz capture produced {accepted} frames in 10 s, expected about 600"
        );
    }

    #[test]
    fn cadence_passes_a_slower_capture_unchanged() {
        let mut now = Instant::now();
        let mut cadence = FrameCadence::new(60_000, now);
        let step = Duration::from_micros(1_000_000_000 / 30_000);
        let mut accepted = 0;
        for _ in 0..300 {
            now += step;
            if cadence.accept(now, false) {
                accepted += 1;
            }
        }
        assert_eq!(accepted, 300, "a 30 Hz capture must not be throttled");
    }

    #[test]
    fn a_forced_frame_restarts_the_slot_grid() {
        let now = Instant::now();
        let interval = Duration::from_micros(1_000_000_000 / 60_000);
        let mut cadence = FrameCadence::new(60_000, now);
        assert!(cadence.accept(now, false));

        // A keyframe 1 ms after the slot is accepted despite being early; the
        // next slot must be a full interval after it, not immediately after
        // the old one.
        assert!(cadence.accept(now + Duration::from_millis(1), true));
        assert_eq!(cadence.wait(now + Duration::from_millis(1)), Some(interval));
    }

    #[test]
    fn cadence_reports_the_wait_until_the_next_slot() {
        let now = Instant::now();
        let mut cadence = FrameCadence::new(60_000, now);
        assert_eq!(cadence.wait(now), None, "no slot before the first frame");
        assert!(cadence.accept(now, false));
        assert_eq!(
            cadence.wait(now),
            Some(Duration::from_micros(1_000_000_000 / 60_000))
        );
        assert_eq!(
            cadence.wait(now + Duration::from_secs(1)),
            Some(Duration::ZERO)
        );
    }

    #[test]
    fn mode_switch_drops_the_old_encoder_before_opening_the_new_one() {
        // B-008: two NVENC sessions must not coexist during recreation. Track
        // the first encoder's Drop and assert it ran before the second factory
        // call, rather than only checking the final configuration.
        let first_dropped = Arc::new(AtomicBool::new(false));
        let factory_calls = Arc::new(AtomicUsize::new(0));
        let dropped_in_factory = Arc::clone(&first_dropped);
        let calls_in_factory = Arc::clone(&factory_calls);

        let m1 = DisplayMode {
            width: 320,
            height: 240,
            refresh_mhz: 60_000,
        };
        let m2 = DisplayMode {
            width: 160,
            height: 120,
            refresh_mhz: 60_000,
        };
        let mut pipeline = DisplayPipeline::start(
            FakeDisplay::new(),
            "FakeTab",
            &caps(vec![m1, m2], true),
            config(),
            move |mode, cfg| {
                let call = calls_in_factory.fetch_add(1, Ordering::SeqCst);
                if call > 0 {
                    assert!(
                        dropped_in_factory.load(Ordering::SeqCst),
                        "old encoder was still alive when its replacement opened"
                    );
                }
                let mut encoder = StubEncoder::open(mode, cfg)?;
                if call == 0 {
                    encoder.drop_flag = Some(Arc::clone(&dropped_in_factory));
                }
                Ok(Box::new(encoder))
            },
        )
        .expect("start");

        pipeline
            .step(Duration::from_millis(10))
            .expect("first frame");
        let id = pipeline.output_id();
        pipeline
            .display_mut()
            .switch_mode(id, m2)
            .expect("switch mode");
        pipeline
            .step(Duration::from_millis(10))
            .expect("switched frame");
        assert_eq!(factory_calls.load(Ordering::SeqCst), 2);
        assert!(first_dropped.load(Ordering::SeqCst));
    }

    #[test]
    fn rejects_empty_modes_or_missing_h264_decoder() {
        let m = DisplayMode {
            width: 320,
            height: 240,
            refresh_mhz: 60_000,
        };
        let err = DisplayPipeline::start(
            FakeDisplay::new(),
            "FakeTab",
            &caps(vec![], true),
            config(),
            |mode, cfg| Ok(Box::new(StubEncoder::open(mode, cfg)?)),
        )
        .err()
        .expect("no modes");
        assert!(matches!(err, PipelineError::NoModes));

        let err = DisplayPipeline::start(
            FakeDisplay::new(),
            "FakeTab",
            &caps(vec![m], false),
            config(),
            |mode, cfg| Ok(Box::new(StubEncoder::open(mode, cfg)?)),
        )
        .err()
        .expect("no codec");
        assert!(matches!(err, PipelineError::UnsupportedCodec));
    }
}
