// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the ONE rendering this service reports an instant with,
//! and for the identity of the plan a create reports.
//!
//! Every test drives the service the way the router does — one buffered
//! `http::Request` per call through `MultiServiceRouter::dispatch` — so what is
//! asserted is the wire behaviour (status, JSON body), not a handler's Rust return
//! value. The harness (`call_in`, `Answer`, the plan helpers) is the one
//! `replication_configuration_template_lifecycle`, `recovery_plan_lifecycle` and
//! `recovery_plan_update_and_delete` build.
//!
//! The rules under test, each asserted over a TABLE of inputs rather than one
//! recorded request:
//!
//! 1. Every `ISO8601DatetimeString` this service reports — `createdAt` and
//!    `updatedAt` of a plan, wherever a plan is reported — is the UTC RFC-3339
//!    date-time of the instant it names with a FIXED nine-digit fractional-second
//!    field: one width for every instant, whatever the clock reading needed, so a
//!    client reads every one of them with the same fixed-width reader.
//! 2. That rendering keeps the two invariants a fixed width buys: it round-trips
//!    through the reader the member is parsed with (the instant it names is the
//!    instant it was rendered from), and two renderings order as TEXT the way the
//!    instants they name order in time.
//! 3. The ARN a create reports is the handle of the plan the account now holds: the
//!    read of that ARN reports that plan, a repeat of the create (the same
//!    `@idempotencyToken`) reports the SAME ARN and the same instants rather than a
//!    second plan, and creates that are not repeats each get their own ARN.

use std::collections::BTreeSet;
use std::time::{Duration, UNIX_EPOCH};

use serde_json::{json, Value};
use service_com_amazonaws_drs_elasticdisasterrecoveryservice::state::recovery_plans::iso8601;

use crate::recovery_plan_lifecycle::{arn_of, create, get, plan_of, stored_plans};
use crate::recovery_plan_pagination::plans_of;
use crate::recovery_plan_update_and_delete::update;
use crate::replication_configuration_template_lifecycle::{call_in, drs_with_engine};

/// The Region most rows sign for.
const REGION: &str = "eu-west-1";

/// How wide the fractional-second field of every instant this service reports is.
/// The model's `ISO8601DatetimeString` admits any width (`(\.[0-9]+)?`); the service
/// reports one — a nanosecond fraction.
const FRACTION_DIGITS: usize = 9;

/// `<10 characters of date>T<8 characters of time>.<FRACTION_DIGITS digits>Z`.
const RENDERED_LENGTH: usize = 20 + FRACTION_DIGITS + 1;

/// Whether `value` is this service's rendering of an instant: a UTC RFC-3339
/// date-time whose fractional-second field is exactly [`FRACTION_DIGITS`] digits
/// wide, inside the member's modelled length 19..32 and matching its modelled
/// pattern.
fn is_service_instant(value: &str) -> bool {
    let Some(body) = value.strip_suffix('Z') else {
        return false;
    };
    let Some((seconds, fraction)) = body.split_once('.') else {
        return false;
    };
    let shaped = fraction.len() == FRACTION_DIGITS
        && fraction.chars().all(|digit| digit.is_ascii_digit())
        && seconds.len() == 19
        && (19..=32).contains(&value.len());
    shaped
        && ::aws_smithy_types::DateTime::from_str(
            value,
            ::aws_smithy_types::date_time::Format::DateTime,
        )
        .is_ok()
}

/// The instant `value` names, as the reader this member is parsed with reads it.
fn instant_of(case: &str, value: &str) -> (i64, u32) {
    let parsed = ::aws_smithy_types::DateTime::from_str(
        value,
        ::aws_smithy_types::date_time::Format::DateTime,
    )
    .unwrap_or_else(|error| panic!("case {case}: {value:?} must parse as an instant: {error}"));
    (parsed.secs(), parsed.subsec_nanos())
}

/// Assert that both instants of a reported plan (or plan summary) carry the service's
/// one rendering.
fn assert_instants_shaped(case: &str, reported: &Value) {
    for member in ["createdAt", "updatedAt"] {
        let value = reported
            .get(member)
            .and_then(Value::as_str)
            .unwrap_or_default();
        assert!(
            is_service_instant(value),
            "case {case}: {member} must be a UTC date-time with a {FRACTION_DIGITS}-digit \
             fraction ({RENDERED_LENGTH} characters), got {value:?} in {reported}"
        );
    }
}

// ---------------------------------------------------------------------------
// Rule 1 — one rendering, wherever this service reports an instant
// ---------------------------------------------------------------------------

/// Every plan a create reports, a read reads back, an update restamps and an
/// enumeration summarises carries both of its instants in the service's one
/// rendering. The rows differ along what the rule generalises over: the Region signed
/// for, the members the create supplied, and how many plans the store holds when the
/// enumeration reads it.
#[tokio::test]
async fn every_reported_instant_carries_the_services_one_rendering() {
    let cases: Vec<(&str, &str, Value)> = vec![
        ("a name and nothing else", REGION, json!({"name": "Bare"})),
        (
            "a description and tags, in another Region",
            "us-east-1",
            json!({
                "name": "Nightly DR",
                "description": "Recovers the order-processing tier",
                "tags": {"env": "prod"},
            }),
        ),
        (
            "an idempotency token, in a third Region",
            "ap-southeast-2",
            json!({"name": "Tokened", "clientToken": "dr-token-1"}),
        ),
        (
            "the longest name the model allows",
            REGION,
            json!({"name": "n".repeat(256)}),
        ),
    ];

    let (router, _engine) = drs_with_engine();
    for (case, region, body) in &cases {
        let created = create(&router, region, body).await;
        assert_instants_shaped(case, plan_of(&created));
        let arn = arn_of(&created);

        // The read path reports the STORED instants: the same strings, still shaped.
        let read = get(&router, region, &arn).await;
        assert_eq!(
            read.status, 200,
            "case {case}: expected the plan to read back, got {read:?}"
        );
        assert_instants_shaped(case, plan_of(&read));
        assert_eq!(
            plan_of(&read).get("createdAt"),
            plan_of(&created).get("createdAt"),
            "case {case}: a read must report the stored createdAt, got {read:?}"
        );
        assert_eq!(
            plan_of(&read).get("updatedAt"),
            plan_of(&created).get("updatedAt"),
            "case {case}: a read must report the stored updatedAt, got {read:?}"
        );

        // An update restamps `updatedAt` through the same renderer, and the instant it
        // writes is not before the one the create stamped.
        let updated = update(&router, region, &arn, &json!({"name": "Restamped"})).await;
        assert_eq!(
            updated.status, 200,
            "case {case}: expected the update to be served, got {updated:?}"
        );
        assert_instants_shaped(case, plan_of(&updated));
        let created_at = plan_of(&updated)
            .get("createdAt")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let updated_at = plan_of(&updated)
            .get("updatedAt")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        assert_eq!(
            Some(created_at.as_str()),
            plan_of(&created).get("createdAt").and_then(Value::as_str),
            "case {case}: an update must not move createdAt, got {updated:?}"
        );
        assert!(
            instant_of(case, &updated_at) >= instant_of(case, &created_at),
            "case {case}: expected updatedAt {updated_at:?} at or after createdAt \
             {created_at:?}"
        );
        // A fixed width is what makes the TEXT comparison a client performs agree with
        // that order.
        assert!(
            updated_at.as_str() >= created_at.as_str(),
            "case {case}: expected the text of updatedAt {updated_at:?} to order at or \
             after createdAt {created_at:?}"
        );
    }

    // The enumeration reports the same instants through the summary shape.
    let listed = call_in(&router, REGION, "ListRecoveryPlans", &json!({})).await;
    assert_eq!(
        listed.status, 200,
        "the enumeration must be served, got {listed:?}"
    );
    let summaries = plans_of(&listed);
    assert_eq!(
        summaries.len(),
        cases.len(),
        "the enumeration must report every plan these creates minted, got {summaries:?}"
    );
    for summary in summaries {
        assert_instants_shaped("a summarised plan", summary);
    }
}

// ---------------------------------------------------------------------------
// Rule 2 — what the one width buys: a round trip and an order
// ---------------------------------------------------------------------------

/// The renderer writes the service's one rendering for every instant, however many
/// digits the clock reading needs, and the rendering names the instant it was
/// rendered from. The rows walk the fractional-second widths a clock reading can
/// have: a whole second, one nanosecond, a microsecond, a millisecond, the widest
/// fraction there is, and readings whose fraction ends in zeroes (the ones a
/// trailing-zero-trimming renderer narrows).
#[test]
fn the_renderer_writes_one_width_for_every_clock_reading() {
    let cases: Vec<(&str, Duration)> = vec![
        ("a whole second", Duration::new(1_700_000_000, 0)),
        ("one nanosecond past a second", Duration::new(1_700_000_000, 1)),
        ("a microsecond", Duration::new(1_700_000_000, 1_000)),
        ("a millisecond", Duration::new(1_700_000_000, 1_000_000)),
        (
            "a fraction of every digit",
            Duration::new(1_700_000_000, 123_456_789),
        ),
        (
            "the widest fraction there is",
            Duration::new(1_700_000_000, 999_999_999),
        ),
        (
            "a fraction ending in zeroes",
            Duration::new(1_700_000_000, 479_043_000),
        ),
        ("half a second", Duration::new(1_700_000_000, 500_000_000)),
        ("the start of the Unix epoch", Duration::new(0, 0)),
        ("a second of another century", Duration::new(4_000_000_000, 7)),
    ];

    let mut rendered: Vec<(&str, Duration, String)> = Vec::new();
    for (case, since_epoch) in &cases {
        let at = UNIX_EPOCH + *since_epoch;
        let text = iso8601(at);
        assert!(
            is_service_instant(&text),
            "case {case}: expected a UTC date-time with a {FRACTION_DIGITS}-digit \
             fraction, got {text:?}"
        );
        assert_eq!(
            text.len(),
            RENDERED_LENGTH,
            "case {case}: every rendering has the same width, got {text:?}"
        );

        // It names the instant it was rendered from: the member round-trips through
        // the reader a client parses it with.
        let expected = (
            i64::try_from(since_epoch.as_secs()).expect("the case's second fits an i64"),
            since_epoch.subsec_nanos(),
        );
        assert_eq!(
            instant_of(case, &text),
            expected,
            "case {case}: {text:?} must name the instant it was rendered from"
        );
        rendered.push((case, *since_epoch, text));
    }

    // One width means the TEXT of two renderings orders the way the instants do — the
    // comparison a client that sorts or deduplicates these strings performs.
    for (case, since_epoch, text) in &rendered {
        for (other_case, other_since_epoch, other_text) in &rendered {
            assert_eq!(
                text.cmp(other_text),
                since_epoch.cmp(other_since_epoch),
                "case {case} against {other_case}: the text of {text:?} and {other_text:?} \
                 must order the way the instants they name do"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Rule 3 — the ARN a create reports is the plan the account holds
// ---------------------------------------------------------------------------

/// A create reports the handle of the plan the account now holds: the read of the
/// reported ARN reports that same plan, a repeat of the create under the same
/// `clientToken` reports the SAME ARN and the same instants (nothing is re-minted and
/// nothing is re-stamped), and a create that is not a repeat gets its own ARN. The
/// rows differ along the token forms the model allows and along the Region signed
/// for.
#[tokio::test]
async fn a_create_reports_the_plan_the_account_holds() {
    let longest_token = "t".repeat(64);
    let cases: Vec<(&str, &str, Value)> = vec![
        (
            "a plain token",
            REGION,
            json!({"name": "Repeatable", "clientToken": "dr-token-1"}),
        ),
        (
            "a token of the greatest modelled length, in another Region",
            "us-east-1",
            json!({"name": "Repeatable", "clientToken": longest_token}),
        ),
        (
            "a token under which another plan's name is created",
            "ap-southeast-2",
            json!({"name": "Another", "clientToken": "dr-token-2"}),
        ),
    ];

    let (router, engine) = drs_with_engine();
    let mut arns: BTreeSet<String> = BTreeSet::new();
    for (case, region, body) in &cases {
        let created = create(&router, region, body).await;
        let plan = plan_of(&created).clone();
        let arn = arn_of(&created);
        assert!(
            arns.insert(arn.clone()),
            "case {case}: a create that is not a repeat mints its own plan, got {arn:?} twice"
        );

        // The reported ARN is the handle of a plan this account holds, and reading it
        // repeatedly reports the same plan.
        for attempt in 1..=2 {
            let read = get(&router, region, &arn).await;
            assert_eq!(
                read.status, 200,
                "case {case}, read {attempt}: the reported ARN must address a stored plan, \
                 got {read:?}"
            );
            assert_eq!(
                plan_of(&read),
                &plan,
                "case {case}, read {attempt}: the read must report the created plan, got \
                 {read:?}"
            );
        }

        // A repeat of the create is that same request: the same plan, member for
        // member, so neither the ARN nor either instant moves.
        for attempt in 1..=2 {
            let repeat = create(&router, region, body).await;
            assert_eq!(
                plan_of(&repeat),
                &plan,
                "case {case}, repeat {attempt}: a repeated token must report the plan it \
                 minted, got {repeat:?}"
            );
        }
    }

    assert_eq!(
        stored_plans(&engine),
        cases.len(),
        "a repeat must mint nothing: the store holds one plan per distinct create"
    );
}
