// SPDX-License-Identifier: CC0-1.0

//! The ROLLING WINDOW a stream's capacity mode may be switched inside, and how a switch past
//! it is stated.
//!
//! "Updates the capacity mode of the data stream" (`UpdateStreamMode`) is bounded for one
//! stream: a stream may be switched between the on-demand and provisioned capacity modes at
//! most [`MAX_CAPACITY_MODE_SWITCHES_PER_WINDOW`] times inside
//! [`CAPACITY_MODE_SWITCH_WINDOW`], and a further switch is refused with the error the model
//! declares for "the requested resource exceeds the maximum number allowed"
//! (`LimitExceededException`).
//!
//! Counted the way every other rolling-window ceiling of this service is
//! ([`Stream::reshards_in_window`]): the instants of the switches that SUCCEEDED, youngest
//! last, pruned to the window by the switch that counts it — so nothing is slept on and a
//! refused switch counts towards nothing. A request that names the capacity mode the stream
//! already carries switches nothing, so it is not one of them.

use super::*;

/// How many times one stream's capacity mode may be switched inside
/// [`CAPACITY_MODE_SWITCH_WINDOW`].
pub const MAX_CAPACITY_MODE_SWITCHES_PER_WINDOW: usize = 2;

/// The rolling window [`MAX_CAPACITY_MODE_SWITCHES_PER_WINDOW`] switches are counted over:
/// the 24 hours every rolling-window ceiling of this service is published over.
pub const CAPACITY_MODE_SWITCH_WINDOW: Duration = Duration::from_secs(24 * 60 * 60);

/// How an update states that the stream it addresses has been switched as often as the
/// window admits: the sentence this service words a rate a resource is metered at with, at
/// the STREAM ([`super::stream_rate_exceeded_message`]) — the stream the request addressed, by
/// the name it is stored under, and the account serving the call.
pub fn capacity_mode_switch_window_exceeded_message(stream_name: &str) -> String {
    super::stream_rate_exceeded_message(stream_name)
}

impl Stream {
    /// How many times the stream's capacity mode has been switched inside the window ending
    /// at `now`, which is what [`MAX_CAPACITY_MODE_SWITCHES_PER_WINDOW`] bounds.
    pub fn mode_switches_in_window(&self, now: SystemTime) -> usize {
        let from = now
            .checked_sub(CAPACITY_MODE_SWITCH_WINDOW)
            .unwrap_or(UNIX_EPOCH);
        self.mode_switches.iter().filter(|at| **at >= from).count()
    }

    /// Record a capacity-mode switch at `at`, pruning the instants the window has released:
    /// the list holds at most the switches of one window, so it cannot grow without bound.
    pub fn record_mode_switch(&mut self, at: SystemTime) {
        let from = at
            .checked_sub(CAPACITY_MODE_SWITCH_WINDOW)
            .unwrap_or(UNIX_EPOCH);
        self.mode_switches.retain(|instant| *instant >= from);
        self.mode_switches.push(at);
    }
}
