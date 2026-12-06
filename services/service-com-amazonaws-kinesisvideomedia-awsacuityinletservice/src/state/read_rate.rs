// SPDX-License-Identifier: CC0-1.0

//! The per-stream RATE a `GetMedia` caller is served at, and the two modelled throttling
//! classes a read past it is refused with.
//!
//! The operation publishes its own bound: "A client can call `GetMedia` up to five times per
//! second per stream" — a rate PER STREAM, so it is accounted on the stream the read
//! addresses rather than on the endpoint that served it or on the media log beside it. A read
//! past it is not served slowly, it is REFUSED, and a client's retry path ("Try making the
//! call later") exists for exactly that answer, so the rate is part of this operation's
//! contract rather than of its capacity.
//!
//! That one published figure is what both throttling classes the operation declares are
//! metered from, because they are two readings of it:
//!
//! * the calls a stream serves OVER TIME — the capacity the published rate refills — whose
//!   refusal is the class declared for "the limit of allowed client calls";
//! * the calls it is answering AT ONCE — a `GetMedia` call holds its connection open for the
//!   session it serves, so the sessions of one stream being served together are the
//!   connections to it open together — whose refusal is the class declared for "the limit of
//!   allowed client connections". Nothing else is published for this operation's reads, so
//!   the connections one stream serves together is that same figure rather than a number
//!   invented for it.
//!
//! The arithmetic of the capacity — how much is left, how it refills and how far it may be
//! drawn — is the tree's one token bucket ([`::service_common::token_bucket`]), read on the
//! MONOTONIC clock a rate has to be read on: a wall-clock jump must not hand out capacity.
//! What stays here is this service's own model: what the rate is keyed by, which modelled
//! class each refusal is, and that a connection past the figure is REFUSED rather than drawn
//! ahead of the rate. Nothing here sleeps or polls — the capacity is computed from the time
//! since the last admitted call — and a refused read spends no capacity and holds no
//! connection, so a client hammering a saturated stream cannot push its own recovery further
//! away.

use ::std::time::Instant;

use ::service_common::token_bucket::{Bucket, Limits};

/// The `GetMedia` calls one stream serves per second: "A client can call `GetMedia` up to
/// five times per second per stream".
pub const GET_MEDIA_CALLS_PER_SECOND: f64 = 5.0;

/// How many `GetMedia` sessions one stream is answering AT ONCE.
///
/// The published figure above, read as the calls of one stream being served together: a
/// `GetMedia` call holds its connection for the session it serves, and nothing further is
/// published about this operation's reads, so the connections a stream carries at one instant
/// is that same figure. Pinned to it by this module's own test, so the two readings of one
/// published number cannot drift apart.
pub const MAX_OPEN_READ_SESSIONS: usize = 5;

/// The read bucket's rate and burst: the published rate, with one second of it as the
/// capacity, so a stream nobody is reading serves a second's worth of calls at once.
const READ_LIMITS: Limits = Limits {
    rate: GET_MEDIA_CALLS_PER_SECOND,
    burst: GET_MEDIA_CALLS_PER_SECOND,
};

/// What metering one arriving `GetMedia` call answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadAdmission {
    /// The stream serves the call: it has taken a connection and spent a call of the rate.
    Admitted,
    /// The stream has no capacity left of the calls per second it is served at.
    PastTheCallRate,
    /// The stream is already answering as many sessions as it serves at once.
    PastTheConnectionLimit,
}

/// What one stream has left of the rate its `GetMedia` calls are served at, beside the
/// sessions of it this endpoint is answering right now.
#[derive(Debug, Clone, Copy)]
pub struct MediaReadRate {
    /// The call budget, charged one call per read the stream admits.
    calls: Bucket,
    /// How many admitted reads of this stream have not been answered yet — the connections
    /// open to it, each given back by the session that holds it ([`Self::finished`]).
    open_sessions: usize,
}

impl MediaReadRate {
    /// A stream's read rate as of `at`: the whole capacity and no session open, which is what
    /// a stream nothing has read is served at.
    #[must_use]
    pub fn fresh(at: Instant) -> Self {
        Self {
            calls: Bucket::full(READ_LIMITS, at),
            open_sessions: 0,
        }
    }

    /// Meter one `GetMedia` call arriving at `at`, taking the connection and the call's
    /// capacity for it when the published figure admits it.
    ///
    /// The connections open together are asked first: a call needs a connection to the stream
    /// before it can spend a call of the rate, so a stream already answering as many sessions
    /// as it serves at once refuses on that bound whatever its remaining capacity is — and
    /// such a call spends none of the capacity, since it was never served.
    pub fn arriving(&mut self, at: Instant) -> ReadAdmission {
        if self.open_sessions >= MAX_OPEN_READ_SESSIONS {
            return ReadAdmission::PastTheConnectionLimit;
        }
        if !self.calls.admits(READ_LIMITS, at) {
            return ReadAdmission::PastTheCallRate;
        }
        self.open_sessions += 1;
        ReadAdmission::Admitted
    }

    /// Give back the connection one admitted read held: its session has been answered, so it
    /// is no longer one of the sessions a later arrival is served beside.
    pub fn finished(&mut self) {
        self.open_sessions = self.open_sessions.saturating_sub(1);
    }

    /// Refill this stream's whole capacity as of `at` — the state the published rate puts it
    /// in once a client has paused for it — leaving the sessions the stream is answering
    /// where they are.
    ///
    /// The capacity is computed from the time since the last admitted call and nothing here
    /// sleeps for it, so this is the state a caller that waited would have found, reached
    /// WITHOUT waiting. No request path calls it: a read is metered by
    /// [`Self::arriving`] alone.
    pub fn refilled(&mut self, at: Instant) {
        self.calls = Bucket::full(READ_LIMITS, at);
    }

    /// Whether this stream's rate decides nothing a stream with no rate recorded at all would
    /// not: its capacity has refilled whole at `at` and it holds no open session.
    ///
    /// What lets the store drop a budget when it is keeping as many as it may: a stream with
    /// its whole capacity left is in exactly the position a stream nothing has read is.
    pub fn is_idle(&mut self, at: Instant) -> bool {
        self.open_sessions == 0 && self.calls.capacity_at(READ_LIMITS, at) >= READ_LIMITS.burst
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::std::time::Duration;

    /// RULE: the two readings of this operation's published figure are the one figure, so the
    /// connections a stream serves at once and the calls per second it is served at cannot
    /// drift apart.
    #[test]
    fn the_connections_served_at_once_are_the_published_calls_per_second() {
        let published = GET_MEDIA_CALLS_PER_SECOND;
        let at_once = MAX_OPEN_READ_SESSIONS;
        assert!(
            (f64::from(u32::try_from(at_once).unwrap_or(u32::MAX)) - published).abs() < f64::EPSILON,
            "case \"the published figure\": expected {published} sessions served at once, got \
             {at_once}"
        );
        assert!(
            (READ_LIMITS.rate - published).abs() < f64::EPSILON
                && (READ_LIMITS.burst - published).abs() < f64::EPSILON,
            "case \"the metered pair\": expected one second of the published rate as the \
             capacity, got {READ_LIMITS:?}"
        );
    }

    /// RULE: a stream serves the published calls per second and refuses the reads past them
    /// with the call-rate class, a refused read spends nothing, and the rate refills the
    /// capacity.
    #[test]
    fn a_stream_serves_five_reads_a_second_and_refuses_the_rest_on_the_call_rate() {
        let start = Instant::now();
        let mut rate = MediaReadRate::fresh(start);
        // Every read below is metered at the SAME instant and answered before the next
        // arrives, so nothing refills between them and nothing is open beside them: the
        // count is the published capacity rather than a function of how fast the host runs.
        let mut served = 0usize;
        let mut refused = Vec::new();
        for _ in 0..(MAX_OPEN_READ_SESSIONS * 4) {
            match rate.arriving(start) {
                ReadAdmission::Admitted => {
                    served += 1;
                    rate.finished();
                }
                other => refused.push(other),
            }
        }
        assert_eq!(
            served, MAX_OPEN_READ_SESSIONS,
            "case \"a burst at one instant\": expected {MAX_OPEN_READ_SESSIONS} served, got \
             {served}"
        );
        assert!(
            refused
                .iter()
                .all(|verdict| *verdict == ReadAdmission::PastTheCallRate),
            "case \"a burst at one instant\": expected every read past the rate refused on the \
             call rate, got {refused:?}"
        );
        // Rows differ along how long the caller then waits: not long enough for the rate to
        // refill one call, exactly one call's worth, and long enough for the whole capacity.
        let cases: [(&str, Duration, usize); 3] = [
            ("a tenth of a second later", Duration::from_millis(100), 0),
            ("once the rate refilled one call", Duration::from_millis(200), 1),
            ("after an idle hour", Duration::from_secs(3_600), MAX_OPEN_READ_SESSIONS),
        ];
        let mut waited = start;
        for (case, elapsed, expected) in cases {
            waited += elapsed;
            let mut served = 0usize;
            while matches!(rate.arriving(waited), ReadAdmission::Admitted) {
                served += 1;
                rate.finished();
            }
            assert_eq!(
                served, expected,
                "case {case:?}: expected {expected} reads served, got {served}"
            );
        }
    }

    /// RULE: the sessions of one stream being answered together are bounded by the same
    /// published figure, refused on the CONNECTION class while they are held and served again
    /// as each is answered — whatever capacity the bucket holds.
    #[test]
    fn the_sessions_one_stream_answers_together_are_bounded_on_the_connection_class() {
        let start = Instant::now();
        let mut rate = MediaReadRate::fresh(start);
        // Hold every session open: nothing is answered, so the connections accumulate while
        // the capacity is spent alongside them.
        let mut open = 0usize;
        for _ in 0..MAX_OPEN_READ_SESSIONS {
            let verdict = rate.arriving(start);
            assert_eq!(
                verdict,
                ReadAdmission::Admitted,
                "case \"session {open} of the connections served together\": expected it served"
            );
            open += 1;
        }
        // One more while they are all still open is past the connections, not past the rate:
        // the connection bound is asked first and holds however much capacity is left.
        let verdict = rate.arriving(start + Duration::from_secs(3_600));
        assert_eq!(
            verdict,
            ReadAdmission::PastTheConnectionLimit,
            "case \"one session past the connections served together, with a refilled \
             capacity\": expected the connection refusal, got {verdict:?}"
        );
        // And the room comes back as a session is answered: the bound is on the sessions
        // being served together, not on how many have ever been served.
        rate.finished();
        open -= 1;
        let refilled = start + Duration::from_secs(3_600);
        let verdict = rate.arriving(refilled);
        assert_eq!(
            verdict,
            ReadAdmission::Admitted,
            "case \"a session answered leaves room for the next\": expected it served with \
             {open} still open, got {verdict:?}"
        );
        // A stream with every session answered and its capacity refilled decides nothing a
        // stream nothing has read would not.
        for _ in 0..MAX_OPEN_READ_SESSIONS {
            rate.finished();
        }
        let idle = refilled + Duration::from_secs(3_600);
        assert!(
            rate.is_idle(idle),
            "case \"a stream nothing is reading any more\": expected its rate to decide \
             nothing"
        );
        assert!(
            MediaReadRate::fresh(idle).is_idle(idle),
            "case \"a stream nothing has read\": expected a fresh rate to decide nothing \
             either"
        );
    }
}
