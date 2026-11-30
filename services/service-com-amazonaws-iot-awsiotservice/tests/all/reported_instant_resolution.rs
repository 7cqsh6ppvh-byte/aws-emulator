// SPDX-License-Identifier: CC0-1.0

//! The RESOLUTION every instant this service reports is carried at on the wire.
//!
//! RULE: a timestamp member of this API is a plain `timestamp` with no
//! `@timestampFormat` override — `AuthorizerDescription$creationDate` and
//! `$lastModifiedDate` target `DateType`, "The UNIX timestamp of when the authorizer was
//! created" / "… last updated"
//! (`smithy_query(query="shape",shape="AuthorizerDescription")`), and so do
//! `RoleAliasDescription`'s, `StreamInfo`'s `createdAt`/`lastUpdatedAt`,
//! `GetPolicy`'s dates and the metadata dates of a billing group and a thing type — so
//! this service's `restJson1` protocol carries each of them in the body as a JSON number
//! of seconds since the epoch whose fractional part is the sub-second remainder, and the
//! finest remainder this API states an instant to is the MILLISECOND. Whatever sub-second
//! offset the host clock happened to be read at when a record was written, every instant a
//! response carries is therefore a plain decimal count of epoch seconds with at most three
//! fractional digits — the whole millisecond the instant falls in — and it is the same
//! number on every read of that record.
//!
//! The fractional digits are the subject, so they are read out of the response bytes as the
//! server wrote them rather than out of a parsed float, whose own rounding would hide them.
//!
//! The rows differ along what the rule generalises over: which resource family is written
//! and read, which operation answers, which member carries the instant, where in the body
//! it sits (on the response itself or inside a nested structure), and — round by round, and
//! in the table of the shared projection below — the sub-second offset the instant was
//! stamped at.

use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

use aws_smithy_types::date_time::Format;
use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_iot_awsiotservice::state::to_date_time;
use service_com_amazonaws_iot_awsiotservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The region this suite signs for.
const REGION: &str = "us-east-1";

/// The most fractional digits an instant of this API is carried with: the millisecond is
/// the finest remainder it states one to, and three digits is what a millisecond takes.
const MAX_FRACTIONAL_DIGITS: usize = 3;

/// One millisecond, and one second, in nanoseconds.
const NANOS_PER_MILLISECOND: u32 = 1_000_000;
const NANOS_PER_SECOND: u32 = 1_000_000_000;

/// The epoch-second window an instant stamped by this test run falls in: generous on both
/// sides, so this is a check that the number is a count of epoch SECONDS of this era rather
/// than of milliseconds (a thousand times larger), and never a check on how fast the host
/// runs.
const EARLIEST_PLAUSIBLE_SECS: f64 = 1_600_000_000.0;
const LATEST_PLAUSIBLE_SECS: f64 = 4_102_444_800.0;

/// One whole epoch second the projection table below is anchored at — any second of this
/// era does, because the rule is about the remainder, not about which second it is added
/// to.
const ANCHOR_SECONDS: u64 = 1_700_000_000;

/// The role ARN a role alias points at and a stream is read under: one well-formed ARN,
/// because its form is the caller's and no assertion here reads it.
const ROLE_ARN: &str = "arn:aws:iam::000000000000:role/IoTServiceRole";

/// One emulator: the shared engine plus a router with this service mounted, reached the way
/// the production router reaches it.
struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(engine));
        Self { router }
    }

    /// One request on the real wire path, answered with the status and the response body
    /// exactly as the server wrote it.
    async fn call(&self, method: &str, path: &str, body: Option<&Value>) -> (u16, String) {
        let host = format!("iot.{REGION}.amazonaws.com");
        let payload = body.map_or_else(Bytes::new, |value| Bytes::from(value.to_string()));
        let request = http::Request::builder()
            .method(method)
            .uri(format!("https://{host}{path}"))
            .header("host", host)
            .header("content-type", "application/json")
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/iot/aws4_request, \
                     SignedHeaders=host, Signature=0123456789abcdef"
                ),
            )
            .body(payload)
            .expect("the request is well formed");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let text = String::from_utf8_lossy(&response.into_body()).to_string();
        (status, text)
    }
}

/// The text of every number the body carries under `member`, exactly as the response
/// serialized it, wherever in the body it appears: a member of the response itself, a member
/// of a nested structure, or one entry per element of a list.
fn wire_numbers(raw: &str, member: &str) -> Vec<String> {
    let needle = format!("\"{member}\":");
    raw.match_indices(needle.as_str())
        .map(|(at, _)| {
            raw[at + needle.len()..]
                .trim_start()
                .chars()
                .take_while(|character| {
                    character.is_ascii_digit() || matches!(character, '.' | '-' | '+' | 'e' | 'E')
                })
                .collect::<String>()
        })
        .collect()
}

/// The digits after the decimal point of a serialized number.
fn fractional_digits(text: &str) -> usize {
    text.split_once('.')
        .map_or(0, |(_, fraction)| fraction.len())
}

/// One resource family: the write that stamps an instant, the read that reports it, and the
/// members of that read which carry one.
struct Row {
    /// What a failing assertion names the family by.
    label: &'static str,
    /// The write: method, path (with `{}` standing for the round's suffix) and body.
    write: (&'static str, &'static str, fn() -> Value),
    /// The read: method and path, with the same `{}`.
    read: (&'static str, &'static str),
    /// The timestamp members the read must report, each at millisecond resolution.
    members: &'static [&'static str],
}

/// A policy document this service accepts, so the write under test is the one being
/// exercised rather than the grammar check in front of it.
fn policy_document() -> Value {
    json!({
        "policyDocument": "{\"Version\":\"2012-10-17\",\"Statement\":[{\"Effect\":\"Allow\",\
                           \"Action\":\"iot:Connect\",\"Resource\":\"*\"}]}",
    })
}

/// The table: one row per resource family whose read reports an instant, spanning the
/// families whose records are projected through the shared conversion — an authorizer, a
/// role alias, a billing group, a thing type, a policy, a topic rule, a stream, a mitigation
/// action and a software package — and, with them, both the operations that report an
/// instant on the response itself and those that report it inside a nested structure.
fn rows() -> Vec<Row> {
    vec![
        Row {
            label: "an authorizer",
            write: ("POST", "/authorizer/instants_{}", || {
                json!({
                    "authorizerFunctionArn":
                        "arn:aws:lambda:us-east-1:000000000000:function:authorize",
                })
            }),
            read: ("GET", "/authorizer/instants_{}"),
            members: &["creationDate", "lastModifiedDate"],
        },
        Row {
            label: "a role alias",
            write: ("POST", "/role-aliases/instants_{}", || {
                json!({ "roleArn": ROLE_ARN })
            }),
            read: ("GET", "/role-aliases/instants_{}"),
            members: &["creationDate", "lastModifiedDate"],
        },
        Row {
            label: "a billing group",
            write: ("POST", "/billing-groups/instants-{}", || json!({})),
            read: ("GET", "/billing-groups/instants-{}"),
            members: &["creationDate"],
        },
        Row {
            label: "a thing type",
            write: ("POST", "/thing-types/instants-{}", || json!({})),
            read: ("GET", "/thing-types/instants-{}"),
            members: &["creationDate"],
        },
        Row {
            label: "a policy",
            write: ("POST", "/policies/instants-{}", policy_document),
            read: ("GET", "/policies/instants-{}"),
            members: &["creationDate", "lastModifiedDate"],
        },
        Row {
            label: "a topic rule",
            write: ("POST", "/rules/instants_{}", || {
                json!({ "sql": "SELECT * FROM 'instants/telemetry'", "actions": [] })
            }),
            read: ("GET", "/rules/instants_{}"),
            members: &["createdAt"],
        },
        Row {
            label: "a stream",
            write: ("POST", "/streams/instants-{}", || {
                json!({
                    "roleArn": ROLE_ARN,
                    "files": [{
                        "fileId": 0,
                        "s3Location": {
                            "bucket": "firmware-images",
                            "key": "firmware.bin",
                            "version": "1",
                        },
                    }],
                })
            }),
            read: ("GET", "/streams/instants-{}"),
            members: &["createdAt", "lastUpdatedAt"],
        },
        Row {
            label: "a mitigation action",
            write: ("POST", "/mitigationactions/actions/instants_{}", || {
                json!({
                    "roleArn": ROLE_ARN,
                    "actionParams": {
                        "updateDeviceCertificateParams": { "action": "DEACTIVATE" },
                    },
                })
            }),
            read: ("GET", "/mitigationactions/actions/instants_{}"),
            members: &["creationDate", "lastModifiedDate"],
        },
        Row {
            label: "a software package",
            write: ("PUT", "/packages/instants-{}", || json!({})),
            read: ("GET", "/packages/instants-{}"),
            members: &["creationDate", "lastModifiedDate"],
        },
    ]
}

/// Assert that `raw` reports every one of `members`, at least once each, as a count of epoch
/// seconds carried at millisecond resolution.
fn assert_millisecond_resolution(case: &str, raw: &str, members: &[&str]) {
    for member in members {
        let reported = wire_numbers(raw, member);
        assert!(
            !reported.is_empty(),
            "case {case:?}: the read must report {member}, got {raw}"
        );
        for text in reported {
            assert!(
                !text.contains('e') && !text.contains('E'),
                "case {case:?}: {member} must be a plain decimal count of epoch seconds, got \
                 {text:?}"
            );
            assert!(
                fractional_digits(&text) <= MAX_FRACTIONAL_DIGITS,
                "case {case:?}: {member} must be carried at millisecond resolution, so with at \
                 most {MAX_FRACTIONAL_DIGITS} fractional digits, got {text:?}"
            );
            let seconds: f64 = text.parse().unwrap_or_else(|_| {
                panic!("case {case:?}: {member} must be a number, got {text:?}")
            });
            assert!(
                (EARLIEST_PLAUSIBLE_SECS..=LATEST_PLAUSIBLE_SECS).contains(&seconds),
                "case {case:?}: {member} must be a count of epoch SECONDS, got {seconds}"
            );
        }
    }
}

#[tokio::test]
async fn every_read_path_reports_its_instants_at_millisecond_resolution() {
    let emulator = Emulator::new();

    // One round per pass over the table, each writing its own records back to back so they
    // land at different sub-second offsets of the host clock: whatever offset a record was
    // stamped at, every read of it carries the instant at millisecond resolution.
    for round in 0..6 {
        for row in rows() {
            let case = format!("{} in round {round}", row.label);
            let (method, path, body) = row.write;
            let (status, raw) = emulator
                .call(method, &path.replace("{}", &round.to_string()), Some(&body()))
                .await;
            assert_eq!(
                status, 200,
                "case {case:?}: the write must answer 200, got {status} with body {raw}"
            );

            let (method, path) = row.read;
            let (status, raw) = emulator
                .call(method, &path.replace("{}", &round.to_string()), None)
                .await;
            assert_eq!(
                status, 200,
                "case {case:?}: the read must answer 200, got {status} with body {raw}"
            );
            assert_millisecond_resolution(&case, &raw, row.members);
        }
    }
}

/// RULE, read off the one conversion every projection of a stored instant goes through: the
/// remainder a reported instant carries is the whole millisecond the instant falls in.
#[test]
fn the_shared_projection_reduces_an_instant_to_whole_milliseconds() {
    // Each row is a sub-second offset a clock read can land at: the whole second, one
    // nanosecond past it, one microsecond, the last nanosecond before the first whole
    // millisecond, one whole millisecond, a nanosecond-resolution offset of the kind a clock
    // read actually returns, the half second (so reducing is told apart from rounding up),
    // and the last nanosecond of the second.
    let offsets: [(&str, u32); 8] = [
        ("the whole second", 0),
        ("one nanosecond", 1),
        ("one microsecond", 1_000),
        (
            "the last nanosecond before the first millisecond",
            NANOS_PER_MILLISECOND - 1,
        ),
        ("one millisecond", NANOS_PER_MILLISECOND),
        ("a nanosecond-resolution offset", 669_762_800),
        ("the half second", NANOS_PER_SECOND / 2),
        ("the last nanosecond of the second", NANOS_PER_SECOND - 1),
    ];

    for (case, nanos) in offsets {
        let reported = to_date_time(UNIX_EPOCH + Duration::new(ANCHOR_SECONDS, nanos));
        assert_eq!(
            reported.subsec_nanos() % NANOS_PER_MILLISECOND,
            0,
            "case {case:?}: a reported instant carries whole milliseconds, got {} ns",
            reported.subsec_nanos()
        );
        assert_eq!(
            reported.subsec_nanos(),
            nanos / NANOS_PER_MILLISECOND * NANOS_PER_MILLISECOND,
            "case {case:?}: the remainder is the whole millisecond the instant falls in, so a \
             reported instant never runs ahead of the clock, got {} ns for {nanos} ns",
            reported.subsec_nanos()
        );
        assert_eq!(
            u64::try_from(reported.secs()).expect("an instant after the epoch"),
            ANCHOR_SECONDS,
            "case {case:?}: reducing the remainder must not move the second, got {}",
            reported.secs()
        );
        let text = reported
            .fmt(Format::EpochSeconds)
            .unwrap_or_else(|error| panic!("case {case:?}: epoch seconds must format: {error}"));
        assert!(
            fractional_digits(&text) <= MAX_FRACTIONAL_DIGITS,
            "case {case:?}: at most {MAX_FRACTIONAL_DIGITS} fractional digits reach the wire, \
             got {text:?}"
        );
    }
}

/// RULE: the instant a record reports does not change between reads — the conversion is a
/// function of the STORED instant, so every read of one record carries the same number.
#[tokio::test]
async fn a_reported_instant_is_the_same_on_every_read() {
    let emulator = Emulator::new();
    let (status, raw) = emulator
        .call(
            "POST",
            "/authorizer/stable_instants",
            Some(&json!({
                "authorizerFunctionArn":
                    "arn:aws:lambda:us-east-1:000000000000:function:authorize",
            })),
        )
        .await;
    assert_eq!(
        status, 200,
        "the authorizer must be created, got {status} with body {raw}"
    );

    let (_, first_raw) = emulator
        .call("GET", "/authorizer/stable_instants", None)
        .await;
    let first = wire_numbers(&first_raw, "creationDate");
    assert_eq!(
        first.len(),
        1,
        "a read reports exactly one creationDate, got {first:?}"
    );
    for read in 0..4 {
        let (_, raw) = emulator
            .call("GET", "/authorizer/stable_instants", None)
            .await;
        let again = wire_numbers(&raw, "creationDate");
        assert_eq!(
            again, first,
            "case read {read}: a reported instant must not change between reads, got {again:?} \
             after {first:?}"
        );
    }
}
