//! Rolling per-stage frame timings for latency diagnosis.
//!
//! The capture -> encode -> send loop must stay free of allocation and
//! locking, so each stage records into a fixed-size ring of microsecond
//! samples. Percentiles are computed on demand (a few times a second, when the
//! daemon publishes stats) by sorting a stack copy of the ring.
//!
//! These are host-side durations, not glass-to-glass latency: the tablet's
//! decode and present times are reported separately through the protocol's
//! `Stats` message, and the two clocks are never assumed to be synchronized.

use std::time::Duration;

use serde::{Deserialize, Serialize};

/// Samples kept per stage: about two seconds at 60 Hz.
const WINDOW: usize = 128;

/// Median and 95th percentile of one pipeline stage, in microseconds.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StageTiming {
    /// Median duration.
    pub p50_us: u32,
    /// 95th percentile duration, i.e. the slow frames.
    pub p95_us: u32,
}

/// Host-side per-stage timings over the most recent frames.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LatencySnapshot {
    /// Time spent inside the display backend waiting for a frame. On evdi this
    /// is dominated by the compositor's commit rate, so it approximates the
    /// frame period rather than the pixel copy cost.
    pub capture: StageTiming,
    /// BGRA -> YUV conversion plus H.264 encode.
    pub encode: StageTiming,
    /// Chunking and prioritising the encoded packets for the session queue.
    pub queue: StageTiming,
    /// Encrypting and writing the queued frames to the transport.
    pub send: StageTiming,
    /// Encoded frames this snapshot is based on; 0 means no frames yet.
    pub frames: u32,
}

/// Fixed-capacity ring of microsecond samples for one stage.
#[derive(Clone)]
pub(crate) struct TimingWindow {
    samples: [u32; WINDOW],
    len: usize,
    next: usize,
}

impl Default for TimingWindow {
    fn default() -> Self {
        Self {
            samples: [0; WINDOW],
            len: 0,
            next: 0,
        }
    }
}

impl TimingWindow {
    /// Record one stage duration, saturating at `u32::MAX` microseconds
    /// (~71 minutes) instead of wrapping.
    pub(crate) fn record(&mut self, elapsed: Duration) {
        let us = u32::try_from(elapsed.as_micros()).unwrap_or(u32::MAX);
        self.samples[self.next] = us;
        self.next = (self.next + 1) % WINDOW;
        self.len = (self.len + 1).min(WINDOW);
    }

    /// Number of samples currently in the window.
    pub(crate) fn len(&self) -> usize {
        self.len
    }

    /// Percentiles over the current window; zeroes when empty.
    pub(crate) fn timing(&self) -> StageTiming {
        if self.len == 0 {
            return StageTiming::default();
        }
        // Only the first `len` slots are valid until the ring wraps; after
        // that every slot holds a sample, so the prefix is always the data.
        let mut sorted = self.samples;
        let sorted = &mut sorted[..self.len];
        sorted.sort_unstable();
        StageTiming {
            p50_us: percentile(sorted, 50),
            p95_us: percentile(sorted, 95),
        }
    }
}

/// Nearest-rank percentile of a sorted, non-empty slice.
fn percentile(sorted: &[u32], pct: usize) -> u32 {
    let rank = (pct * sorted.len()).div_ceil(100).max(1);
    sorted[rank - 1]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_window_reports_zeroes() {
        let window = TimingWindow::default();
        assert_eq!(window.len(), 0);
        assert_eq!(window.timing(), StageTiming::default());
    }

    #[test]
    fn single_sample_is_both_percentiles() {
        let mut window = TimingWindow::default();
        window.record(Duration::from_micros(1500));
        assert_eq!(
            window.timing(),
            StageTiming {
                p50_us: 1500,
                p95_us: 1500
            }
        );
    }

    #[test]
    fn percentiles_use_the_nearest_rank() {
        let mut window = TimingWindow::default();
        for us in 1..=100 {
            window.record(Duration::from_micros(us));
        }
        assert_eq!(
            window.timing(),
            StageTiming {
                p50_us: 50,
                p95_us: 95
            }
        );
    }

    #[test]
    fn ring_overwrites_the_oldest_samples() {
        let mut window = TimingWindow::default();
        for _ in 0..WINDOW {
            window.record(Duration::from_micros(10));
        }
        for _ in 0..WINDOW {
            window.record(Duration::from_micros(20));
        }
        assert_eq!(window.len(), WINDOW);
        assert_eq!(
            window.timing(),
            StageTiming {
                p50_us: 20,
                p95_us: 20
            }
        );
    }

    #[test]
    fn a_slow_frame_shows_up_once_it_is_past_p95() {
        // With 10 samples the 95th percentile is the maximum, so one stalled
        // frame must be visible rather than averaged away.
        let mut window = TimingWindow::default();
        for _ in 0..9 {
            window.record(Duration::from_micros(10));
        }
        window.record(Duration::from_micros(5000));
        let timing = window.timing();
        assert_eq!(timing.p50_us, 10);
        assert_eq!(timing.p95_us, 5000);
    }

    #[test]
    fn a_partially_filled_ring_keeps_old_and_new_samples() {
        let mut window = TimingWindow::default();
        for _ in 0..90 {
            window.record(Duration::from_micros(10));
        }
        for _ in 0..15 {
            window.record(Duration::from_micros(20));
        }
        assert_eq!(window.len(), 105);
        let timing = window.timing();
        assert_eq!(timing.p50_us, 10, "most of the window is still 10 us");
        assert_eq!(timing.p95_us, 20, "the newest samples are used");
    }

    #[test]
    fn absurd_durations_saturate_instead_of_wrapping() {
        let mut window = TimingWindow::default();
        window.record(Duration::from_secs(u64::MAX));
        assert_eq!(window.timing().p50_us, u32::MAX);
    }
}
