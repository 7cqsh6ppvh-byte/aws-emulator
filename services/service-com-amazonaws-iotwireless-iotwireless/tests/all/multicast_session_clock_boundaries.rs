// SPDX-License-Identifier: CC0-1.0

//! The `MulticastGroupStatus` a group reports across the WINDOW of the session scheduled on
//! it, at each edge of that window.
//!
//! The rule under test: **a scheduled multicast session opens by itself once the clock reaches
//! the instant it was scheduled to start at, so the status a group reports is derived from that
//! session and the clock at READ time — the waiting state before the start instant, the
//! in-session state from the start instant until that session's `SessionTimeout` has elapsed,
//! and the pending state from the close instant on — and a read derives it without writing
//! anything, so the session the group holds and the status its own operations wrote are exactly
//! what the next caller sees.**
//!
//! The rows differ along what the rule generalises over: WHERE the clock stands relative to the
//! session's window (ahead of its start, exactly at its start, inside it, with its close still
//! ahead, exactly at its close, well past it) and how LONG the session is (both ends of
//! `SessionTimeout`'s published range), so the two edges are asserted at each session length
//! rather than at one.
//!
//! The clock is driven rather than waited on: the service accepts a `SessionStartTime` only at
//! least `MULTICAST_SESSION_MIN_LEAD` ahead, so every row schedules its session the way a
//! client does and then re-bases the stored start instant against the clock the handler reads.
//! Nothing sleeps and nothing asserts on elapsed time; every instant a row places is a whole
//! number of seconds, and the two edge rows place the edge at or behind the clock, so no row
//! can be decided by how fast the host runs.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use http::StatusCode;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::multicast_group_lifecycle::{
    get_group, get_session, router_with_engine, seed_group, start_session,
};

/// The lifecycle tokens and the schedule window the service declares, so the suite asserts
/// what the implementation publishes rather than values copied by hand.
use service_com_amazonaws_iotwireless_iotwireless::state::{
    service_state, MULTICAST_GROUP_STATUS_IN_SESSION, MULTICAST_GROUP_STATUS_PENDING,
    MULTICAST_GROUP_STATUS_SESSION_WAITING, MULTICAST_SESSION_MIN_LEAD,
};

/// `LoRaWANMulticastSession$SessionTimeout`'s published range, in seconds.
/// Source: `smithy_query(query="shape", shape="LoRaWANMulticastSession")`.
const SESSION_TIMEOUT_MIN: u64 = 60;
const SESSION_TIMEOUT_MAX: u64 = 172_800;

/// The channel every session here is scheduled on, inside the published ranges of `DlDr`
/// (0..15) and `DlFreq` (100000000..1000000000), from that same source.
const DL_DR: i64 = 8;
const DL_FREQ: i64 = 923_300_000;

/// How far past the close instant the "well past" row places the clock, and how far ahead of
/// the start instant the "still ahead" row places it: a whole hour either way, so neither row
/// is deciding anything about how fast the host runs.
const GENEROUS_MARGIN: Duration = Duration::from_secs(3_600);

/// How far ahead of the close instant the "close still ahead" row stands: a whole minute, which
/// is also the shortest session the service admits.
const BEFORE_CLOSE: Duration = Duration::from_secs(60);

/// Now, truncated to a whole second — the instant every row's window is placed against.
///
/// Whole seconds, because a session's start instant travels in the `date-time` form its member
/// declares and this suite asserts that form; truncating also moves the instant slightly
/// BEHIND the clock, so an edge row placed AT the clock is never placed ahead of it.
fn whole_second_now() -> SystemTime {
    let since_epoch = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .expect("a clock after the epoch");
    SystemTime::UNIX_EPOCH + Duration::from_secs(since_epoch.as_secs())
}

/// `instant` in the RFC-3339 form `LoRaWANMulticastSession$SessionStartTime`'s
/// `@timestampFormat("date-time")` declares.
fn date_time_string(instant: SystemTime) -> String {
    aws_smithy_types::DateTime::from(instant)
        .fmt(aws_smithy_types::date_time::Format::DateTime)
        .expect("a representable instant")
}

/// Move the session stored on `group` so that it opens at `start`.
///
/// The one step of the lifecycle a client cannot drive: the service accepts a start time only
/// at least [`MULTICAST_SESSION_MIN_LEAD`] ahead, so a window a row needs placed relative to
/// the clock is scheduled over the wire and then re-based here, against the very instant the
/// read compares the clock against.
fn session_opens_at(engine: &Arc<engine::InMemoryEngine>, group: &str, start: SystemTime) {
    let state = service_state(&**engine).expect("the iotwireless store");
    let mut store = state.lock();
    let session = store
        .multicast_groups
        .get_mut(group)
        .expect("a stored group")
        .session
        .as_mut()
        .expect("a scheduled session");
    session.start_time = start;
}

/// The status the group's own operations WROTE, and whether it still holds a session — what a
/// read must leave exactly as it found it.
fn stored(engine: &Arc<engine::InMemoryEngine>, group: &str) -> (String, bool) {
    let state = service_state(&**engine).expect("the iotwireless store");
    let store = state.lock();
    let held = store
        .multicast_groups
        .get(group)
        .expect("a stored group");
    (held.status.clone(), held.session.is_some())
}

/// `GetMulticastGroup`'s reported `Status`.
async fn reported_status(router: &MultiServiceRouter, case: &str, group: &str) -> String {
    let (status, fetched) = get_group(router, group).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "case {case:?}: GetMulticastGroup expected 200, got {status} {fetched}"
    );
    fetched["Status"].as_str().unwrap_or_default().to_string()
}

/// `GetMulticastGroupSession`'s reported `LoRaWAN` block.
async fn reported_session(router: &MultiServiceRouter, case: &str, group: &str) -> Value {
    let (status, fetched) = get_session(router, group).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "case {case:?}: GetMulticastGroupSession expected 200, got {status} {fetched}"
    );
    fetched["LoRaWAN"].clone()
}

/// Where a row places the clock relative to the window of the session it schedules.
#[derive(Debug, Clone, Copy)]
enum Clock {
    /// The start instant is this far AHEAD of the clock.
    BeforeStart(Duration),
    /// The clock stands exactly at the start instant.
    AtStart,
    /// The clock stands this far PAST the start instant.
    AfterStart(Duration),
    /// The close instant is this far AHEAD of the clock.
    BeforeClose(Duration),
    /// The clock stands exactly at the close instant.
    AtClose,
    /// The clock stands this far PAST the close instant.
    AfterClose(Duration),
}

impl Clock {
    /// The instant a session of `timeout` seconds opens at, for this placement, given `now`.
    fn start_instant(self, now: SystemTime, timeout: u64) -> SystemTime {
        match self {
            Clock::BeforeStart(lead) => now + lead,
            Clock::AtStart => now,
            Clock::AfterStart(elapsed) => now - elapsed,
            Clock::BeforeClose(left) => now - Duration::from_secs(timeout).saturating_sub(left),
            Clock::AtClose => now - Duration::from_secs(timeout),
            Clock::AfterClose(past) => now - (Duration::from_secs(timeout) + past),
        }
    }
}

/// One row: where the clock stands, and the status the group must report there.
struct Row {
    case: &'static str,
    clock: Clock,
    expected: &'static str,
}

/// The rows: each edge of the window, placed exactly, plus a point on either side of each edge.
const ROWS: &[Row] = &[
    Row {
        case: "the start instant is still ahead",
        clock: Clock::BeforeStart(GENEROUS_MARGIN),
        expected: MULTICAST_GROUP_STATUS_SESSION_WAITING,
    },
    Row {
        case: "the clock has just reached the start instant",
        clock: Clock::AtStart,
        expected: MULTICAST_GROUP_STATUS_IN_SESSION,
    },
    Row {
        case: "the clock stands a second past the start instant",
        clock: Clock::AfterStart(Duration::from_secs(1)),
        expected: MULTICAST_GROUP_STATUS_IN_SESSION,
    },
    Row {
        case: "the close instant is still a minute ahead",
        clock: Clock::BeforeClose(BEFORE_CLOSE),
        expected: MULTICAST_GROUP_STATUS_IN_SESSION,
    },
    Row {
        case: "the clock has reached the close instant",
        clock: Clock::AtClose,
        expected: MULTICAST_GROUP_STATUS_PENDING,
    },
    Row {
        case: "the clock stands well past the close instant",
        clock: Clock::AfterClose(GENEROUS_MARGIN),
        expected: MULTICAST_GROUP_STATUS_PENDING,
    },
];

/// The status a group reports is the one the clock owes its scheduled session: waiting before
/// the start instant, in session from it until the session's timeout has elapsed, pending from
/// the close instant on — at both ends of the published session length.
#[tokio::test]
async fn the_reported_status_follows_the_sessions_window() {
    let (router, engine) = router_with_engine();

    for timeout in [SESSION_TIMEOUT_MIN, SESSION_TIMEOUT_MAX] {
        for row in ROWS {
            let case = format!("{} ({timeout}s session)", row.case);
            let group = seed_group(&router, DL_DR, DL_FREQ).await;
            let (status, body) = start_session(
                &router,
                &group,
                json!({
                    "DlDr": DL_DR,
                    "DlFreq": DL_FREQ,
                    "SessionStartTime": date_time_string(
                        whole_second_now() + MULTICAST_SESSION_MIN_LEAD + GENEROUS_MARGIN,
                    ),
                    "SessionTimeout": timeout,
                }),
            )
            .await;
            assert_eq!(
                status,
                StatusCode::NO_CONTENT,
                "case {case:?}: scheduling the session expected 204, got {status} {body}"
            );

            let opens_at = row.clock.start_instant(whole_second_now(), timeout);
            session_opens_at(&engine, &group, opens_at);

            let reported = reported_status(&router, &case, &group).await;
            assert_eq!(
                reported, row.expected,
                "case {case:?}: expected Status {:?}, got {reported:?}",
                row.expected
            );

            // The session itself is the schedule it was accepted with, wherever the clock
            // stands: the read of the group's status reports a derived value and does not
            // rewrite the schedule under it.
            let session = reported_session(&router, &case, &group).await;
            assert_eq!(
                session,
                json!({
                    "DlDr": DL_DR,
                    "DlFreq": DL_FREQ,
                    "SessionStartTime": date_time_string(opens_at),
                    "SessionTimeout": timeout,
                }),
                "case {case:?}: expected the accepted session reported back, got {session}"
            );
        }
    }
}

/// Reading a group changes nothing a later caller sees: the status is DERIVED at read time, so
/// however many times the group and its session are read, the store still holds the session it
/// was given and the status its own operations wrote — and the answer does not drift between
/// reads.
#[tokio::test]
async fn reading_a_group_whose_session_is_open_rewrites_nothing() {
    let (router, engine) = router_with_engine();
    let group = seed_group(&router, DL_DR, DL_FREQ).await;
    let (status, body) = start_session(
        &router,
        &group,
        json!({
            "DlDr": DL_DR,
            "DlFreq": DL_FREQ,
            "SessionStartTime": date_time_string(
                whole_second_now() + MULTICAST_SESSION_MIN_LEAD + GENEROUS_MARGIN,
            ),
            "SessionTimeout": SESSION_TIMEOUT_MAX,
        }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NO_CONTENT,
        "scheduling the session expected 204, got {status} {body}"
    );

    // What the schedule wrote is what a read must leave behind, whatever it reports.
    let written = stored(&engine, &group);
    assert_eq!(
        written,
        (MULTICAST_GROUP_STATUS_SESSION_WAITING.to_string(), true),
        "the schedule must leave the waiting state and a stored session, got {written:?}"
    );

    let opens_at = whole_second_now() - Duration::from_secs(1);
    session_opens_at(&engine, &group, opens_at);

    for attempt in ["the first read", "a second read", "a third read"] {
        let reported = reported_status(&router, attempt, &group).await;
        assert_eq!(
            reported, MULTICAST_GROUP_STATUS_IN_SESSION,
            "case {attempt:?}: expected the in-session state while the session is open, got \
             {reported:?}"
        );
        let held = stored(&engine, &group);
        assert_eq!(
            held, written,
            "case {attempt:?}: a read must leave the store at {written:?}, got {held:?}"
        );
    }

    // The session's own reader is the same kind of read, and leaves the same store behind.
    let session = reported_session(&router, "after the reads", &group).await;
    assert_eq!(
        session["SessionStartTime"],
        json!(date_time_string(opens_at)),
        "expected the open session's own start instant reported, got {session}"
    );
    let held = stored(&engine, &group);
    assert_eq!(
        held, written,
        "reading the session must leave the store at {written:?}, got {held:?}"
    );
}
