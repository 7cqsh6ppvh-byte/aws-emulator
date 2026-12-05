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
//!    `updatedAt` of a plan, `startedAt` and `completedAt` of an execution, wherever
//!    either is reported — is the RFC-3339 date-time of the instant it names in UTC,
//!    with a fixed six-digit (microsecond) fractional-second field and the UTC zone
//!    written as the numeric offset `+00:00`: one form for every instant, whatever
//!    the clock reading held, so a client reads every one of them with the same
//!    fixed-width reader.
//! 2. That rendering keeps the two invariants a fixed form buys: it round-trips
//!    through an RFC-3339 reader (the instant it names is the instant it was rendered
//!    from, truncated to its microseconds), and two renderings order as TEXT the way
//!    the instants they name order in time.
//! 3. The ARN a create reports is the handle of the plan the account now holds: the
//!    read of that ARN reports that plan, a repeat of the create (the same
//!    `@idempotencyToken`) reports the SAME ARN and the same instants rather than a
//!    second plan, and creates that are not repeats each get their own ARN.

use std::collections::BTreeSet;
use std::time::{Duration, UNIX_EPOCH};

use serde_json::{json, Value};
use service_com_amazonaws_drs_elasticdisasterrecoveryservice::state::recovery_plans::iso8601;

use crate::recovery_plan_execution::{
    add_server_step, create_plan, execution_of, get_execution, member, settle_now, start_plan,
};
use crate::recovery_plan_lifecycle::{arn_of, create, get, plan_of, stored_plans};
use crate::recovery_plan_pagination::plans_of;
use crate::recovery_plan_update_and_delete::update;
use crate::replication_configuration_template_lifecycle::{call_in, drs_with_engine};

/// The Region most rows sign for.
const REGION: &str = "eu-west-1";

/// How wide the fractional-second field of every instant this service reports is.
/// The model's `ISO8601DatetimeString` admits any width (`(\.[0-9]+)?`); this service
/// reports every instant at microsecond resolution.
const FRACTION_DIGITS: usize = 6;

/// How a rendered instant spells the UTC zone it is in: the numeric offset the
/// service's date-time strings carry, rather than the `Z` designator the model's
/// pattern admits.
const UTC_OFFSET: &str = "+00:00";

/// `<19 characters of date and time>.<FRACTION_DIGITS digits><UTC_OFFSET>` — the 32
/// characters the member's modelled length (19..32) tops out at.
const RENDERED_LENGTH: usize = 19 + 1 + FRACTION_DIGITS + 6;

/// Whether `value` is this service's rendering of an instant: an RFC-3339 date-time
/// in UTC whose fractional-second field is exactly [`FRACTION_DIGITS`] digits wide
/// and whose zone is [`UTC_OFFSET`], inside the member's modelled length 19..32.
fn is_service_instant(value: &str) -> bool {
    let Some(body) = value.strip_suffix(UTC_OFFSET) else {
        return false;
    };
    let Some((seconds, fraction)) = body.split_once('.') else {
        return false;
    };
    let shaped = fraction.len() == FRACTION_DIGITS
        && fraction.chars().all(|digit| digit.is_ascii_digit())
        && seconds.len() == 19
        && (19..=32).contains(&value.len());
    // The tree's RFC-3339 reading, which admits the numeric-offset form the `Z`-only
    // library reader refuses — the reading a client of this member performs.
    shaped && ::service_common::date_time_json::date_time_of(value).is_some()
}

/// The instant `value` names, read at the resolution it carries.
///
/// The zone is the fixed [`UTC_OFFSET`], which names the same zone as `Z`, so the
/// value is read through the library's `Z`-only date-time reader with that zone
/// rewritten: that reader keeps the whole fractional-second field, where the tree's
/// offset-aware reading (which [`is_service_instant`] admits the value with) shifts
/// the civil instant in whole milliseconds and so cannot report a finer one.
fn instant_of(case: &str, value: &str) -> (i64, u32) {
    let utc = value
        .strip_suffix(UTC_OFFSET)
        .map(|civil| format!("{civil}Z"))
        .unwrap_or_else(|| panic!("case {case}: {value:?} must carry the {UTC_OFFSET} offset"));
    let parsed = ::aws_smithy_types::DateTime::from_str(
        &utc,
        ::aws_smithy_types::date_time::Format::DateTime,
    )
    .unwrap_or_else(|error| panic!("case {case}: {value:?} must parse as an instant: {error}"));
    (parsed.secs(), parsed.subsec_nanos())
}

/// Assert that the named members of a reported structure carry the service's one
/// rendering.
fn assert_members_shaped(case: &str, reported: &Value, members: &[&str]) {
    for name in members {
        let value = reported.get(name).and_then(Value::as_str).unwrap_or_default();
        assert!(
            is_service_instant(value),
            "case {case}: {name} must be an RFC-3339 UTC date-time with a \
             {FRACTION_DIGITS}-digit fraction and the {UTC_OFFSET} offset \
             ({RENDERED_LENGTH} characters), got {value:?} in {reported}"
        );
    }
}

/// Assert that both instants of a reported plan (or plan summary) carry the service's
/// one rendering.
fn assert_instants_shaped(case: &str, reported: &Value) {
    assert_members_shaped(case, reported, &["createdAt", "updatedAt"]);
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
// Rule 2 — what the one form buys: a round trip and an order
// ---------------------------------------------------------------------------

/// The renderer writes the service's one rendering for every instant, however many
/// digits the clock reading holds, and the rendering names the instant it was
/// rendered from, truncated to the microsecond it reports. The rows walk the
/// fractional-second widths a clock reading can have: a whole second, one nanosecond,
/// a microsecond, a millisecond, the widest fraction there is, and readings whose
/// fraction ends in zeroes (the ones a trailing-zero-trimming renderer narrows).
#[test]
fn the_renderer_writes_one_form_for_every_clock_reading() {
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

    // Each row's rendering, beside the instant it REPORTS: the reading's whole
    // microseconds, which is what the rendered text names.
    let mut rendered: Vec<(&str, u128, String)> = Vec::new();
    for (case, since_epoch) in &cases {
        let at = UNIX_EPOCH + *since_epoch;
        let text = iso8601(at);
        assert!(
            is_service_instant(&text),
            "case {case}: expected an RFC-3339 UTC date-time with a {FRACTION_DIGITS}-digit \
             fraction and the {UTC_OFFSET} offset, got {text:?}"
        );
        assert_eq!(
            text.len(),
            RENDERED_LENGTH,
            "case {case}: every rendering has the same width, got {text:?}"
        );

        // It names the instant it was rendered from, to the resolution the member
        // carries: a finer reading is TRUNCATED to its microseconds rather than
        // rounded or reported at the host clock's own resolution.
        let expected = (
            i64::try_from(since_epoch.as_secs()).expect("the case's second fits an i64"),
            since_epoch.subsec_micros() * 1_000,
        );
        assert_eq!(
            instant_of(case, &text),
            expected,
            "case {case}: {text:?} must name the instant it was rendered from, truncated \
             to its microseconds"
        );
        rendered.push((case, since_epoch.as_micros(), text));
    }

    // One form means the TEXT of two renderings orders the way the instants they
    // report do — the comparison a client that sorts or deduplicates these strings
    // performs.
    for (case, micros, text) in &rendered {
        for (other_case, other_micros, other_text) in &rendered {
            assert_eq!(
                text.cmp(other_text),
                micros.cmp(other_micros),
                "case {case} against {other_case}: the text of {text:?} and {other_text:?} \
                 must order the way the instants they report do"
            );
        }
    }
}

/// The same rendering reaches the OTHER members this service reports an
/// `ISO8601DatetimeString` in: an execution's `startedAt`, which a start stamps, and
/// its `completedAt`, which the clock's own transition stamps. The rows differ along
/// the execution mode the model admits, which is what a start varies.
#[tokio::test]
async fn an_executions_instants_carry_the_same_rendering() {
    // The modes of `RecoveryPlanExecutionMode` (smithy_query shape
    // RecoveryPlanExecutionMode: "DRILL", "RECOVERY").
    let cases = ["DRILL", "RECOVERY"];

    let (router, engine) = drs_with_engine();
    for (index, mode) in cases.iter().enumerate() {
        let plan = create_plan(&router, REGION, &format!("Executed plan {index}")).await;
        add_server_step(&router, &engine, REGION, &plan).await;

        let started = start_plan(&router, REGION, &plan, mode, &[]).await;
        assert_eq!(
            started.status, 201,
            "case {mode}: expected the start to be served, got {started:?}"
        );
        assert_members_shaped(mode, execution_of(&started), &["startedAt"]);
        let execution_arn = member(execution_of(&started), "recoveryPlanExecutionArn");

        // The instant the clock owes this execution is held in the store, so the
        // terminal status — and the `completedAt` it carries — is reached by making it
        // due rather than by waiting for the span to pass.
        settle_now(&engine, &execution_arn);
        let settled = get_execution(&router, REGION, &execution_arn).await;
        assert_eq!(
            settled.status, 200,
            "case {mode}: expected the execution to read back, got {settled:?}"
        );
        assert_members_shaped(mode, execution_of(&settled), &["startedAt", "completedAt"]);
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
