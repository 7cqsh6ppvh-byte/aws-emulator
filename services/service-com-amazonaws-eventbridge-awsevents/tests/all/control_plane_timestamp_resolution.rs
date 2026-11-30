// SPDX-License-Identifier: CC0-1.0

//! The RESOLUTION every instant this control plane reports is stated to, end to end over
//! the wire (`awsJson1_1`, `POST /` with `X-Amz-Target: AWSEvents.<Operation>`) through
//! the real `MultiServiceRouter`.
//!
//! The RULE asserted here: a timestamp member of this service targets the `Timestamp`
//! shape and this service speaks `awsJson1_1`, whose encoding for one is an epoch-seconds
//! NUMBER whose fractional part states no more than a millisecond — so every reported
//! instant carries at most three fractional digits, whatever resolution the host clock
//! ticks at, and the sub-millisecond remainder of a clock reading is dropped rather than
//! rounded up. A reported instant is a projection of the STORED one, so the value does
//! not move between the call that minted it and a later read of the same record.
//!
//! The rows span the class rather than the one recorded case: every resource kind this
//! service stamps (a connection, an API destination, an event bus, an archive, a replay),
//! every read path that reports one (the minting call, a `Describe`, a paginated listing,
//! an update and a delete), scalar members and members of a LIST element, an instant the
//! service mints and one the caller named, plus the shared projection over the sub-second
//! remainders a clock reading can land on (none, a single nanosecond, the last nanosecond
//! before the first whole millisecond, whole milliseconds, the largest whole millisecond
//! and the last nanosecond of the second) at three different seconds.

use std::time::{Duration, Instant, SystemTime};

use serde_json::{json, Value};
use service_com_amazonaws_eventbridge_awsevents::state;
use smithy_server_runtime::MultiServiceRouter;

use crate::api_destination_update::{emulator, events};

/// The most fractional digits a reported instant may carry: a millisecond is the finest
/// remainder an epoch-seconds timestamp states, and three digits is what one takes.
const MAX_FRACTIONAL_DIGITS: usize = 3;

/// Nanoseconds in one millisecond, and in one second.
const NANOS_PER_MILLISECOND: u32 = 1_000_000;
const NANOS_PER_SECOND: u32 = 1_000_000_000;

/// How long a wait for a state the clock owes may run before the test calls it a failure,
/// and how often it looks again. The deadline is orders of magnitude larger than the spans
/// being waited out, so it is a bound on a hung emulator rather than a measurement of how
/// fast the host runs.
const SETTLE_DEADLINE: Duration = Duration::from_secs(120);
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// The prefix the two API destinations of the listing rows share.
const DESTINATION_PREFIX: &str = "ts-destination";

/// `SystemTime::now()` in whole epoch seconds, for the replay window below.
fn epoch_now() -> i64 {
    i64::try_from(
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs(),
    )
    .unwrap_or_default()
}

/// How many fractional digits the number `rendered` is written with.
fn fractional_digits(rendered: &str) -> usize {
    rendered
        .split_once('.')
        .map_or(0, |(_whole, fraction)| fraction.len())
}

/// RULE over one reported member: an epoch-seconds number stating no more than a
/// millisecond.
fn assert_instant(case: &str, reported: &Value) {
    let seconds = reported.as_f64().unwrap_or_else(|| {
        panic!("case {case:?}: expected an epoch-seconds number, got {reported}")
    });
    assert!(
        seconds > 0.0 && seconds.is_finite(),
        "case {case:?}: expected an instant after the epoch, got {seconds}"
    );
    let rendered = reported.to_string();
    assert!(
        fractional_digits(&rendered) <= MAX_FRACTIONAL_DIGITS,
        "case {case:?}: expected at most millisecond resolution \
         ({MAX_FRACTIONAL_DIGITS} fractional digits), got {rendered}"
    );
}

/// RULE over every member of `members` in `body`.
fn assert_instants(case: &str, body: &Value, members: &[&str]) {
    for member in members {
        assert!(
            !body[member].is_null(),
            "case {case:?}: expected a {member}, got {body}"
        );
        assert_instant(&format!("{case} {member}"), &body[member]);
    }
}

/// RULE over every member of `members` of every element of the `list` in `body`.
fn assert_listed_instants(case: &str, body: &Value, list: &str, members: &[&str]) {
    let entries = body[list].as_array().cloned().unwrap_or_default();
    assert!(
        !entries.is_empty(),
        "case {case:?}: expected {list} to carry at least one element, got {body}"
    );
    for (index, entry) in entries.iter().enumerate() {
        assert_instants(&format!("{case} {list}[{index}]"), entry, members);
    }
}

/// One call that must answer 200, with the case named in the failure.
async fn served(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let (status, answered) = events(router, operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: {operation} answered {status} {answered}"
    );
    answered
}

/// Look again until `done` holds of the answer, or the generous deadline passes — the
/// CONDITION is waited for, never a fixed span.
async fn read_until(
    router: &MultiServiceRouter,
    case: &str,
    operation: &str,
    request: &Value,
    done: impl Fn(&Value) -> bool,
) -> Value {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let answered = served(router, case, operation, request).await;
        if done(&answered) {
            return answered;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: {operation} never reached the state this row waits for: {answered}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// An API-key connection called `name`; answers the create's answer.
async fn given_connection(router: &MultiServiceRouter, name: &str) -> Value {
    served(
        router,
        name,
        "CreateConnection",
        &json!({
            "Name": name,
            "AuthorizationType": "API_KEY",
            "AuthParameters": {
                "ApiKeyAuthParameters": { "ApiKeyName": "x-api-key", "ApiKeyValue": "sekrit" },
            },
        }),
    )
    .await
}

/// Every instant the connection, API-destination, event-bus, archive and replay read paths
/// report is an epoch-seconds number of at most millisecond resolution — and the value a
/// later read reports is the one the minting call answered.
#[tokio::test]
async fn every_reported_instant_carries_at_most_millisecond_resolution() {
    let router = emulator();

    // --- a connection: the create, a settled read, a listing and a delete ---------------
    let created = given_connection(&router, "ts-connection").await;
    assert_instants(
        "CreateConnection",
        &created,
        &["CreationTime", "LastModifiedTime"],
    );
    let described = read_until(
        &router,
        "DescribeConnection once the connection is authorized",
        "DescribeConnection",
        &json!({ "Name": "ts-connection" }),
        // `LastAuthorizedTime` exists only once the clock has settled the authorization,
        // so the row that asserts it waits for that instant to be stamped.
        |answered| !answered["LastAuthorizedTime"].is_null(),
    )
    .await;
    assert_instants(
        "DescribeConnection",
        &described,
        &["CreationTime", "LastModifiedTime", "LastAuthorizedTime"],
    );
    assert_eq!(
        described["CreationTime"], created["CreationTime"],
        "case \"DescribeConnection\": a read reports the instant the create minted ({}), \
         got {described}",
        created["CreationTime"]
    );
    let listed = served(
        &router,
        "ListConnections",
        "ListConnections",
        &json!({ "NamePrefix": "ts-connection" }),
    )
    .await;
    assert_listed_instants(
        "ListConnections",
        &listed,
        "Connections",
        &["CreationTime", "LastModifiedTime", "LastAuthorizedTime"],
    );

    let doomed = given_connection(&router, "ts-connection-deleted").await;
    assert_instants(
        "CreateConnection of the connection this row deletes",
        &doomed,
        &["CreationTime", "LastModifiedTime"],
    );
    let deleted = served(
        &router,
        "DeleteConnection",
        "DeleteConnection",
        &json!({ "Name": "ts-connection-deleted" }),
    )
    .await;
    assert_instants(
        "DeleteConnection",
        &deleted,
        &["CreationTime", "LastModifiedTime"],
    );

    // --- two API destinations: the creates, the reads, an update and a PAGED listing -----
    let connection_arn = described["ConnectionArn"]
        .as_str()
        .unwrap_or_else(|| panic!("the connection reports no ConnectionArn: {described}"))
        .to_string();
    let names = [
        format!("{DESTINATION_PREFIX}-a"),
        format!("{DESTINATION_PREFIX}-b"),
    ];
    let mut minted: Vec<Value> = Vec::new();
    for name in &names {
        let created = served(
            &router,
            name,
            "CreateApiDestination",
            &json!({
                "Name": name,
                "ConnectionArn": connection_arn,
                "InvocationEndpoint": "https://api.example.com/events",
                "HttpMethod": "POST",
                "InvocationRateLimitPerSecond": 10,
            }),
        )
        .await;
        assert_instants(
            &format!("CreateApiDestination {name}"),
            &created,
            &["CreationTime", "LastModifiedTime"],
        );
        let read = served(
            &router,
            name,
            "DescribeApiDestination",
            &json!({ "Name": name }),
        )
        .await;
        assert_instants(
            &format!("DescribeApiDestination {name}"),
            &read,
            &["CreationTime", "LastModifiedTime"],
        );
        assert_eq!(
            read["CreationTime"], created["CreationTime"],
            "case {name:?}: a read reports the instant the create minted ({}), got {read}",
            created["CreationTime"]
        );
        minted.push(created);
    }
    let updated = served(
        &router,
        "UpdateApiDestination",
        "UpdateApiDestination",
        &json!({ "Name": names[0], "Description": "the updated destination" }),
    )
    .await;
    assert_instants(
        "UpdateApiDestination",
        &updated,
        &["CreationTime", "LastModifiedTime"],
    );

    // The listing the issue's fixture walks: a `NamePrefix` with a `Limit` that pages,
    // resumed from the token the first page answered. Every element of every page carries
    // both members at the resolution of the rule.
    let first = served(
        &router,
        "ListApiDestinations page one",
        "ListApiDestinations",
        &json!({ "NamePrefix": DESTINATION_PREFIX, "Limit": 1 }),
    )
    .await;
    assert_listed_instants(
        "ListApiDestinations page one",
        &first,
        "ApiDestinations",
        &["CreationTime", "LastModifiedTime"],
    );
    let token = first["NextToken"]
        .as_str()
        .unwrap_or_else(|| panic!("a page of one of two destinations answers a token: {first}"))
        .to_string();
    let second = served(
        &router,
        "ListApiDestinations page two",
        "ListApiDestinations",
        &json!({ "NamePrefix": DESTINATION_PREFIX, "Limit": 1, "NextToken": token }),
    )
    .await;
    assert_listed_instants(
        "ListApiDestinations page two",
        &second,
        "ApiDestinations",
        &["CreationTime", "LastModifiedTime"],
    );
    assert_eq!(
        second["ApiDestinations"][0]["CreationTime"], minted[1]["CreationTime"],
        "case \"ListApiDestinations page two\": a listing reports the instant the create \
         minted ({}), got {second}",
        minted[1]["CreationTime"]
    );
    let whole_listing = served(
        &router,
        "ListApiDestinations unpaged",
        "ListApiDestinations",
        &json!({ "NamePrefix": DESTINATION_PREFIX }),
    )
    .await;
    assert_listed_instants(
        "ListApiDestinations unpaged",
        &whole_listing,
        "ApiDestinations",
        &["CreationTime", "LastModifiedTime"],
    );

    // --- an event bus: a read and a listing ---------------------------------------------
    let bus = served(
        &router,
        "CreateEventBus",
        "CreateEventBus",
        &json!({ "Name": "ts-bus" }),
    )
    .await;
    let bus_arn = bus["EventBusArn"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateEventBus reports no EventBusArn: {bus}"))
        .to_string();
    let described_bus = served(
        &router,
        "DescribeEventBus",
        "DescribeEventBus",
        &json!({ "Name": "ts-bus" }),
    )
    .await;
    assert_instants(
        "DescribeEventBus",
        &described_bus,
        &["CreationTime", "LastModifiedTime"],
    );
    let listed_buses = served(
        &router,
        "ListEventBuses",
        "ListEventBuses",
        &json!({ "NamePrefix": "ts-bus" }),
    )
    .await;
    assert_listed_instants(
        "ListEventBuses",
        &listed_buses,
        "EventBuses",
        &["CreationTime", "LastModifiedTime"],
    );

    // --- an archive: the create, a read, an update and a listing -------------------------
    let archive = served(
        &router,
        "CreateArchive",
        "CreateArchive",
        &json!({ "ArchiveName": "ts-archive", "EventSourceArn": bus_arn }),
    )
    .await;
    assert_instants("CreateArchive", &archive, &["CreationTime"]);
    let archive_arn = archive["ArchiveArn"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateArchive reports no ArchiveArn: {archive}"))
        .to_string();
    let described_archive = served(
        &router,
        "DescribeArchive",
        "DescribeArchive",
        &json!({ "ArchiveName": "ts-archive" }),
    )
    .await;
    assert_instants("DescribeArchive", &described_archive, &["CreationTime"]);
    assert_eq!(
        described_archive["CreationTime"], archive["CreationTime"],
        "case \"DescribeArchive\": a read reports the instant the create minted ({}), \
         got {described_archive}",
        archive["CreationTime"]
    );
    let updated_archive = served(
        &router,
        "UpdateArchive",
        "UpdateArchive",
        &json!({ "ArchiveName": "ts-archive", "Description": "the updated archive" }),
    )
    .await;
    assert_instants("UpdateArchive", &updated_archive, &["CreationTime"]);
    let listed_archives = served(
        &router,
        "ListArchives",
        "ListArchives",
        &json!({ "NamePrefix": "ts-archive" }),
    )
    .await;
    assert_listed_instants(
        "ListArchives",
        &listed_archives,
        "Archives",
        &["CreationTime"],
    );

    // --- a replay: the start, a read, and the read once the replay has finished ----------
    let anchor = epoch_now();
    let replay = served(
        &router,
        "StartReplay",
        "StartReplay",
        &json!({
            "ReplayName": "ts-replay",
            "EventSourceArn": archive_arn,
            "EventStartTime": anchor - 3_600,
            "EventEndTime": anchor,
            "Destination": { "Arn": bus_arn },
        }),
    )
    .await;
    assert_instants("StartReplay", &replay, &["ReplayStartTime"]);
    let described_replay = served(
        &router,
        "DescribeReplay",
        "DescribeReplay",
        &json!({ "ReplayName": "ts-replay" }),
    )
    .await;
    // `EventStartTime` and `EventEndTime` are the instants the CALLER named; they are
    // reported at the same resolution as the ones the service minted.
    assert_instants(
        "DescribeReplay",
        &described_replay,
        &["ReplayStartTime", "EventStartTime", "EventEndTime"],
    );
    let finished = read_until(
        &router,
        "DescribeReplay once the replay has finished",
        "DescribeReplay",
        &json!({ "ReplayName": "ts-replay" }),
        |answered| {
            answered["State"]
                .as_str()
                .is_some_and(state::is_terminal_replay_state)
        },
    )
    .await;
    assert_instants(
        "DescribeReplay once the replay has finished",
        &finished,
        &["ReplayStartTime", "ReplayEndTime"],
    );
    assert_eq!(
        finished["ReplayStartTime"], replay["ReplayStartTime"],
        "case \"DescribeReplay once the replay has finished\": a read reports the instant \
         the start minted ({}), got {finished}",
        replay["ReplayStartTime"]
    );
}

/// The shared projection every reported instant of this service is built through states a
/// clock reading as the MILLISECOND it falls in: the sub-millisecond remainder is dropped,
/// never rounded up, and the second is never moved.
#[test]
fn the_shared_projection_states_an_instant_to_the_millisecond_it_falls_in() {
    // The sub-second remainders a clock reading can land on, at the ends of the range and
    // in between: no remainder, a single nanosecond, the last nanosecond before the first
    // whole millisecond, a whole millisecond and one nanosecond past it, a
    // microsecond-resolution reading, half a second, the largest whole millisecond and the
    // last nanosecond of the second.
    let remainders: [(&str, u32); 9] = [
        ("no remainder at all", 0),
        ("a single nanosecond", 1),
        (
            "the last nanosecond before the first whole millisecond",
            NANOS_PER_MILLISECOND - 1,
        ),
        ("one whole millisecond", NANOS_PER_MILLISECOND),
        (
            "one nanosecond past a whole millisecond",
            NANOS_PER_MILLISECOND + 1,
        ),
        ("a microsecond-resolution clock reading", 903_756_600),
        ("half a second", NANOS_PER_SECOND / 2),
        (
            "the largest whole millisecond",
            NANOS_PER_SECOND - NANOS_PER_MILLISECOND,
        ),
        ("the last nanosecond of the second", NANOS_PER_SECOND - 1),
    ];
    // The seconds the remainders are tried at: the epoch itself, a recent instant and one
    // far ahead of it.
    let seconds: [(&str, u64); 3] = [
        ("the epoch itself", 0),
        ("a recent instant", 1_795_882_201),
        ("an instant far ahead", 4_102_444_800),
    ];

    for (second_case, second) in seconds {
        for (remainder_case, nanos) in remainders {
            let case = format!("{remainder_case} at {second_case}");
            let reading = SystemTime::UNIX_EPOCH + Duration::new(second, nanos);
            let reported = state::to_wire_timestamp(reading);
            assert_eq!(
                reported.secs(),
                i64::try_from(second).expect("the row's second fits an i64"),
                "case {case:?}: the projection must not move the second, got {reported:?}"
            );
            assert_eq!(
                reported.subsec_nanos(),
                nanos / NANOS_PER_MILLISECOND * NANOS_PER_MILLISECOND,
                "case {case:?}: expected the whole millisecond the reading falls in, \
                 got {} ns",
                reported.subsec_nanos()
            );
            let rendered = reported
                .fmt(::aws_smithy_types::date_time::Format::EpochSeconds)
                .unwrap_or_else(|error| panic!("case {case:?}: unrenderable instant: {error}"));
            assert!(
                fractional_digits(&rendered) <= MAX_FRACTIONAL_DIGITS,
                "case {case:?}: expected at most millisecond resolution \
                 ({MAX_FRACTIONAL_DIGITS} fractional digits) on the wire, got {rendered}"
            );
        }
    }
}
