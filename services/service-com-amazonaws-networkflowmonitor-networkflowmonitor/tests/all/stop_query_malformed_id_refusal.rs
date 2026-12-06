// SPDX-License-Identifier: CC0-1.0

//! What a malformed `queryId` refusal of a top-contributors `StopQuery*` LEAVES
//! BEHIND, and the sentence every form of malformed value is refused with.
//!
//! `StopQueryMonitorTopContributors`, `StopQueryWorkloadInsightsTopContributors` and
//! `StopQueryWorkloadInsightsTopContributorsData` each take `queryId` as a `@required`
//! `@httpLabel` targeting a plain `String` with no `@pattern`, declare an EMPTY output
//! shape with success status 200, and model `ValidationException` (HTTP 400) but no
//! `ResourceNotFoundException`
//! (`smithy_query(query="operation",operation="StopQueryMonitorTopContributors,StopQueryWorkloadInsightsTopContributors,StopQueryWorkloadInsightsTopContributorsData")`).
//!
//! THE RULE asserted here: such a stop judges the FORM of the `queryId` before it
//! resolves anything, so a value that is not of the UUID shape every
//! internally-generated identifier of this service takes is refused with that modelled
//! `ValidationException`, worded "String [{" + the rejected value + "}] is not a valid
//! UUID", and the refusal resolves nothing and writes nothing: a query of the same
//! owner that already SUCCEEDED still reports SUCCEEDED, its results page is still
//! served and unchanged, and stopping it by its own well-formed id is still the empty
//! 200.
//!
//! `stop_query_identifier_form.rs` spans which values are SERVED and which are refused;
//! this suite reuses that suite's fixture ([`crate::stop_query_identifier_form::Plane`])
//! and adds the half that is about a store holding a FINISHED query — what the refusal
//! must leave untouched — over malformed values DERIVED from a well-formed id, one per
//! way the form can fail, so the rows provably span the class rather than a hand-picked
//! list.

use std::time::Duration;

use serde_json::{json, Value};

use crate::harness::Answer;
use crate::stop_query_identifier_form::{not_a_uuid, Family, Plane, FAMILIES};

/// A generous ceiling on how long this suite waits for a status the clock owes
/// (`state::QUERY_COMPLETION_DELAY`): long enough that a loaded host still converges,
/// and nothing here asserts on how long it took.
const SETTLE_DEADLINE: Duration = Duration::from_secs(30);

/// How long a poll waits before looking again.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// The terminal status the clock carries a started query to
/// (`smithy_query(query="shape",shape="QueryStatus")`: QUEUED | RUNNING | SUCCEEDED |
/// FAILED | CANCELED).
const SUCCEEDED: &str = "SUCCEEDED";

/// A well-formed `queryId` every row below is derived FROM: the UUID shape
/// `state::query_id` mints, which no start in this suite minted.
const WELL_FORMED: &str = "00000000-0000-4000-9000-ffffffffffff";

/// The member a results page of `family` carries its rows under
/// (`smithy_query(query="operation",operation="GetQueryResultsMonitorTopContributors,GetQueryResultsWorkloadInsightsTopContributors,GetQueryResultsWorkloadInsightsTopContributorsData")`).
fn rows_member(family: Family) -> &'static str {
    match family {
        Family::WorkloadInsightsData => "datapoints",
        _ => "topContributors",
    }
}

/// Every way the UUID form can fail, each row DERIVED from [`WELL_FORMED`] by one
/// mutation: the number of groups, the length of a group, the separator, the alphabet —
/// plus two values that are no identifier at all.
fn malformed_ids() -> Vec<(String, String)> {
    let groups: Vec<&str> = WELL_FORMED.split('-').collect();
    let mut rows: Vec<(String, String)> = vec![
        (
            "a group dropped from the end".to_string(),
            groups[..groups.len() - 1].join("-"),
        ),
        (
            "a group too many".to_string(),
            format!("{WELL_FORMED}-{}", groups[1]),
        ),
        (
            "the separator swapped for another".to_string(),
            groups.join("_"),
        ),
        ("the separators removed".to_string(), groups.concat()),
        (
            "a value of no particular form".to_string(),
            "not-a-query-id".to_string(),
        ),
        ("a single hex digit".to_string(), "a".to_string()),
    ];
    // One row per group, each lengthened, each shortened, and each given a character
    // outside hex: the per-group dimensions of the form, spanned rather than sampled.
    for (index, group) in groups.iter().enumerate() {
        let mutate = |replacement: String| {
            let mut mutated: Vec<String> = groups.iter().map(|g| (*g).to_string()).collect();
            mutated[index] = replacement;
            mutated.join("-")
        };
        rows.push((
            format!("group {index} one digit too long"),
            mutate(format!("{group}0")),
        ));
        rows.push((
            format!("group {index} one digit too short"),
            mutate(group[1..].to_string()),
        ));
        rows.push((
            format!("group {index} carrying a character hex has not"),
            mutate(format!("z{}", &group[1..])),
        ));
    }
    rows
}

/// Look again until `done` holds or [`SETTLE_DEADLINE`] passes: the condition is what is
/// waited on, never a fixed span.
async fn poll_until<Call, Fut, Done>(what: &str, call: Call, done: Done) -> Answer
where
    Call: Fn() -> Fut,
    Fut: std::future::Future<Output = Answer>,
    Done: Fn(&Answer) -> bool,
{
    let deadline = std::time::Instant::now() + SETTLE_DEADLINE;
    loop {
        let answer = call().await;
        if done(&answer) {
            return answer;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "case {what:?}: the condition never held, last answer {} with body {}",
            answer.status,
            answer.body
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// A query of `family` under its live owner that the clock has already carried to the
/// terminal status.
async fn finished_query(plane: &Plane, family: Family) -> String {
    let owner = plane.live_owner(family);
    let query_id = plane.start(family).await;
    let settled = poll_until(
        "a started query reaching its terminal status",
        || async { plane.status(family, &owner, &query_id).await },
        |answer| answer.status == 200 && answer.text("status") == SUCCEEDED,
    )
    .await;
    assert_eq!(
        settled.text("status"),
        SUCCEEDED,
        "case {family:?}: the started query must finish, got {:?}",
        settled.text("status")
    );
    query_id
}

/// THE RULE, over a store holding a FINISHED query: each malformed form is refused with
/// AWS's sentence for the value it rejected, and the refusal leaves that query's status,
/// its results and its own stop exactly as they were.
#[tokio::test]
async fn a_malformed_stop_is_refused_and_leaves_a_finished_query_readable_and_stoppable() {
    let plane = Plane::new().await;

    for family in FAMILIES {
        let owner = plane.live_owner(*family);
        let query_id = finished_query(&plane, *family).await;

        let before = plane.results(*family, &owner, &query_id).await;
        assert_eq!(
            before.status, 200,
            "case {family:?}: a finished query's results must be served, got {} with body {}",
            before.status, before.body
        );

        for (id_case, malformed) in malformed_ids() {
            let case = format!("{family:?} / {id_case}");

            let refused = plane.stop(*family, &owner, &malformed).await;
            assert_eq!(
                refused.status, 400,
                "case {case:?}: expected 400, got {} with body {}",
                refused.status, refused.body
            );
            assert_eq!(
                refused.class(),
                "ValidationException",
                "case {case:?}: expected ValidationException, got {:?} with body {}",
                refused.class(),
                refused.body
            );
            let expected = not_a_uuid(&malformed);
            assert_eq!(
                refused.sentence(),
                expected,
                "case {case:?}: expected the message {expected:?}, got {:?}",
                refused.sentence()
            );

            let still = plane.status(*family, &owner, &query_id).await;
            assert_eq!(
                still.text("status"),
                SUCCEEDED,
                "case {case:?}: the refused stop must leave the finished query {SUCCEEDED}, got \
                 {:?}",
                still.text("status")
            );
            let after = plane.results(*family, &owner, &query_id).await;
            assert_eq!(
                after.status, 200,
                "case {case:?}: the finished query's results must still be served, got {} with \
                 body {}",
                after.status, after.body
            );
            assert_eq!(
                after.member(rows_member(*family)),
                before.member(rows_member(*family)),
                "case {case:?}: the refused stop must not change the result page, got {} after {}",
                after.body,
                before.body
            );
        }

        // The stop of the query's OWN id is still served the modelled empty 200, so the
        // refusals above were about the form of the value and not about this operation
        // refusing stops; and a stop after the query finished keeps that outcome.
        let stopped = plane.stop(*family, &owner, &query_id).await;
        assert_eq!(
            stopped.status, 200,
            "case {family:?}: the stop of the query's own id must be served, got {} with body {}",
            stopped.status, stopped.body
        );
        assert!(
            stopped.body == Value::Null || stopped.body == json!({}),
            "case {family:?}: the modelled output declares no members, got {}",
            stopped.body
        );
        let outcome = plane.status(*family, &owner, &query_id).await;
        assert_eq!(
            outcome.text("status"),
            SUCCEEDED,
            "case {family:?}: a stop after {SUCCEEDED} must not rewrite the outcome, got {:?}",
            outcome.text("status")
        );
    }
}
