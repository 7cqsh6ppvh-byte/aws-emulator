// SPDX-License-Identifier: CC0-1.0

//! What a top-contributors `StopQuery*` examines about the identifiers it is given.
//!
//! The three top-contributors stops — `StopQueryMonitorTopContributors`,
//! `StopQueryWorkloadInsightsTopContributors` and
//! `StopQueryWorkloadInsightsTopContributorsData` — have an EMPTY output shape and
//! model no `ResourceNotFoundException`
//! (`smithy_query(query="operation",operation="StopQueryMonitorTopContributors,StopQueryWorkloadInsightsTopContributors,StopQueryWorkloadInsightsTopContributorsData")`),
//! so they have no absence to report about anything they are asked to stop.
//!
//! THE RULE asserted here: on an operation like that the only identifier check left is
//! the FORM of the `queryId` — a value of the UUID shape every identifier this service
//! generates takes is SERVED with the empty 200 whatever it resolves to (a live query,
//! an id no start minted, an id of another family, an owner the store never held),
//! while a value that could not be such an identifier at all is refused with the
//! modelled `ValidationException` (HTTP 400) naming the rejected value.
//!
//! The rows span what the rule generalizes over: all three stop operations (so both
//! owner kinds and both scope-owned collections), the OWNER the URI names (one the
//! store holds and one it never held — the recorded call), and the FORM of the
//! `queryId`: its hex case, its group count, each group's length, its punctuation and
//! its alphabet. Two complements keep the rows about the form and nothing else: a
//! refused stop leaves the live query exactly as it was, and the stop of a well-formed
//! id that DOES resolve still ends the query it names.
//!
//! A third complement drives the refusal against a FINISHED query of the same owner:
//! the refused stop decided on the request alone, so the query that had reached
//! `SUCCEEDED` keeps that status, its results stay readable, and the stop of THAT
//! query by the id the start minted is still served.

use serde_json::{json, Value};

use crate::harness::{await_condition, recent_window, targets, Answer, Emulator};

/// Which of the three top-contributors lifecycles a row drives: each binds its own
/// stop, under its own collection and owner kind.
///
/// Reachable from the sibling suites of this target, so a suite asserting another part
/// of the same rule drives the same three operations through the same fixture rather
/// than declaring a second one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    /// `DELETE /monitors/{monitorName}/topContributorsQueries/{queryId}`.
    Monitor,
    /// `DELETE /workloadInsights/{scopeId}/topContributorsQueries/{queryId}`.
    WorkloadInsights,
    /// `DELETE /workloadInsights/{scopeId}/topContributorsDataQueries/{queryId}`.
    WorkloadInsightsData,
}

/// All three, so a table spans every stop of the interface.
pub const FAMILIES: &[Family] = &[
    Family::Monitor,
    Family::WorkloadInsights,
    Family::WorkloadInsightsData,
];

impl Family {
    /// A metric this family's own metric enum declares: `MonitorMetric` for the monitor
    /// family, `WorkloadInsightsMetric` for the two scope-owned ones
    /// (`smithy_query(query="shape",shape="MonitorMetric,WorkloadInsightsMetric")`).
    pub fn metric(self) -> &'static str {
        match self {
            Family::Monitor => "ROUND_TRIP_TIME",
            _ => "TIMEOUTS",
        }
    }
}

/// The statuses a query that is still moving reports
/// (`smithy_query(query="shape",shape="QueryStatus")`: QUEUED | RUNNING | SUCCEEDED |
/// FAILED | CANCELED).
const NON_TERMINAL: &[&str] = &["QUEUED", "RUNNING"];

/// An emulator with the parents the three lifecycles hang off, and the identifiers
/// their URIs are built from.
pub struct Plane {
    emulator: Emulator,
    monitor_name: String,
    scope_id: String,
}

impl Plane {
    pub async fn new() -> Self {
        let emulator = Emulator::new();
        let scope = emulator
            .create_scope(json!({ "targets": targets(&[("123456789012", "us-east-1")]) }))
            .await;
        assert_eq!(
            scope.status, 200,
            "the parent scope must be created, got {} with body {}",
            scope.status, scope.body
        );
        let scope_id = scope.text("scopeId");
        let scope_arn = scope.text("scopeArn");

        let monitor_name = "stop-form-monitor".to_string();
        let monitor = emulator
            .create_monitor(json!({
                "monitorName": monitor_name,
                "scopeArn": scope_arn,
                "localResources": [{ "type": "AWS::EC2::VPC", "identifier": "vpc-0123456789abcdef0" }]
            }))
            .await;
        assert_eq!(
            monitor.status, 200,
            "the parent monitor must be created, got {} with body {}",
            monitor.status, monitor.body
        );

        Self {
            emulator,
            monitor_name,
            scope_id,
        }
    }

    /// The owner this family's queries hang off and the store holds.
    pub fn live_owner(&self, family: Family) -> String {
        match family {
            Family::Monitor => self.monitor_name.clone(),
            _ => self.scope_id.clone(),
        }
    }

    /// An owner of this family's own identifier form that the store never held: a
    /// `ResourceName` for the monitor family, a `scopeId`-shaped value for the two
    /// scope-owned ones (whose `scopeId` FORM is checked before the query id's, so the
    /// value here is well formed and resolves to nothing).
    pub fn absent_owner(&self, family: Family) -> String {
        match family {
            Family::Monitor => "stop-form-absent-monitor".to_string(),
            _ => "ffffffff-ffff-4fff-8fff-ffffffffffff".to_string(),
        }
    }

    /// This family's query collection under `owner`, from the stop's `@http` URI.
    pub fn collection(&self, family: Family, owner: &str) -> String {
        match family {
            Family::Monitor => format!("/monitors/{owner}/topContributorsQueries"),
            Family::WorkloadInsights => {
                format!("/workloadInsights/{owner}/topContributorsQueries")
            }
            Family::WorkloadInsightsData => {
                format!("/workloadInsights/{owner}/topContributorsDataQueries")
            }
        }
    }

    /// `StartQuery*` under the live owner, answering the minted `queryId`. The window
    /// is one inside the look-back a `startTime` is bounded by, so the start is
    /// accepted whenever this suite runs.
    pub async fn start(&self, family: Family) -> String {
        let (start, end) = recent_window();
        let body: Value = json!({
            "startTime": start,
            "endTime": end,
            "metricName": family.metric(),
            "destinationCategory": "UNCLASSIFIED"
        });
        let owner = self.live_owner(family);
        let started = self
            .emulator
            .call("POST", &self.collection(family, &owner), Some(body))
            .await;
        assert_eq!(
            started.status, 200,
            "case {family:?}: the query to stop must be started, got {} with body {}",
            started.status, started.body
        );
        let query_id = started.text("queryId");
        assert!(
            !query_id.is_empty(),
            "case {family:?}: the start must report a queryId, got body {}",
            started.body
        );
        query_id
    }

    pub async fn stop(&self, family: Family, owner: &str, query_id: &str) -> Answer {
        let path = format!("{}/{query_id}", self.collection(family, owner));
        self.emulator.call("DELETE", &path, None).await
    }

    pub async fn status(&self, family: Family, owner: &str, query_id: &str) -> Answer {
        let path = format!("{}/{query_id}/status", self.collection(family, owner));
        self.emulator.call("GET", &path, None).await
    }

    /// `GetQueryResults*` of this family: the page a query that has SUCCEEDED serves,
    /// which a suite about a refusal reads to show the refusal served nothing of it.
    pub async fn results(&self, family: Family, owner: &str, query_id: &str) -> Answer {
        let path = format!("{}/{query_id}/results", self.collection(family, owner));
        self.emulator.call("GET", &path, None).await
    }

    /// Start a query of `family` under the live owner and look again, through the one
    /// poll every suite of this crate waits on a status the clock owes with, until it
    /// reports `SUCCEEDED`. Answers the minted `queryId`.
    pub async fn start_and_settle(&self, family: Family) -> String {
        let query_id = self.start(family).await;
        let owner = self.live_owner(family);
        await_condition(
            || self.status(family, &owner, &query_id),
            |read| read.text("status") == "SUCCEEDED",
            &format!("{family:?} reaching SUCCEEDED"),
        )
        .await;
        query_id
    }
}

/// The sentence a `queryId` that is no identifier this service could have generated is
/// refused with: fixed words around the rejected value, carried from the request.
pub fn not_a_uuid(query_id: &str) -> String {
    format!("String [{{{query_id}}}] is not a valid UUID")
}

/// `queryId` values of the UUID form this service's internally-generated ids take
/// (`state::query_id` mints one; the member itself is a plain `String`, so nothing
/// before the handler narrows it). Each is well formed and none of them is an id any
/// start here minted.
const WELL_FORMED_IDS: &[(&str, &str)] = &[
    (
        "an id of the form this service mints that no start minted",
        "00000000-0000-4000-9000-ffffffffffff",
    ),
    (
        "an upper-case rendering of a well-formed id",
        "1AB289AB-C68B-44F5-96C1-B5538628093D",
    ),
    (
        "a mixed-case rendering of a well-formed id",
        "1ab289AB-c68b-44F5-96c1-b5538628093D",
    ),
    (
        "a well-formed id of another UUID version",
        "6ba7b810-9dad-11d1-80b4-00c04fd430c8",
    ),
];

/// `queryId` values that are NOT of that form, one per way the form can fail: the
/// alphabet, the punctuation, the number of groups and the length of a group.
const MALFORMED_IDS: &[(&str, &str)] = &[
    ("a value of no particular form", "not-a-query-id"),
    ("a single character", "0"),
    (
        "the hex of a well-formed id without its hyphens",
        "00000000000040009000ffffffffffff",
    ),
    (
        "a value one group short",
        "00000000-0000-4000-9000",
    ),
    (
        "a value with a sixth group",
        "00000000-0000-4000-9000-ffffffffffff-ffff",
    ),
    (
        "a group carrying a character hex has not",
        "0000000g-0000-4000-9000-ffffffffffff",
    ),
    (
        "a last group one digit too long",
        "00000000-0000-4000-9000-ffffffffffff0",
    ),
    (
        "a first group one digit too short",
        "0000000-0000-4000-9000-ffffffffffff",
    ),
    (
        "a dashed 36-character value whose last digit is not hex",
        "1ab289ab-c68b-44f5-96c1-b5538628093z",
    ),
    (
        "the 32 hex digits of an id with a non-hex digit appended",
        "00000000000040009000ffffffffffffz",
    ),
    (
        "a short prefixed value of twelve hex digits",
        "q0123456789ab",
    ),
    (
        "a value whose groups are words rather than hex",
        "query-7f3c-not-uuid",
    ),
];

/// THE RULE: every top-contributors stop serves a well-formed `queryId` under any
/// owner, and refuses one that is no identifier at all with the modelled 400 naming the
/// value it rejected.
#[tokio::test]
async fn a_top_contributors_stop_decides_on_the_form_of_the_query_id_alone() {
    let plane = Plane::new().await;

    for family in FAMILIES {
        // A live query of this family, so the table runs against a store that holds
        // one: an id that resolves and an id that does not are both rows below.
        let minted = plane.start(*family).await;

        let owners: Vec<(&str, String)> = vec![
            ("the owner the store holds", plane.live_owner(*family)),
            (
                "an owner the store never held (the recorded call)",
                plane.absent_owner(*family),
            ),
        ];

        for (owner_case, owner) in &owners {
            for (id_case, query_id) in MALFORMED_IDS {
                let case = format!("{family:?} / {owner_case} / {id_case}");
                let answer = plane.stop(*family, owner, query_id).await;
                let expected = not_a_uuid(query_id);
                assert_eq!(
                    answer.status, 400,
                    "case {case:?}: expected 400, got {} with body {}",
                    answer.status, answer.body
                );
                assert!(
                    answer.is_error("ValidationException"),
                    "case {case:?}: expected ValidationException, got {:?} / body {}",
                    answer.error_type,
                    answer.body
                );
                assert_eq!(
                    answer.sentence(),
                    expected,
                    "case {case:?}: expected the message {expected:?}, got {:?}",
                    answer.sentence()
                );
            }

            for (id_case, query_id) in WELL_FORMED_IDS {
                let case = format!("{family:?} / {owner_case} / {id_case}");
                let answer = plane.stop(*family, owner, query_id).await;
                assert_eq!(
                    answer.status, 200,
                    "case {case:?}: expected 200, got {} with body {}",
                    answer.status, answer.body
                );
                // The output shape declares no members, so the success carries nothing.
                assert!(
                    answer.body == Value::Null || answer.body == json!({}),
                    "case {case:?}: expected an empty body, got {}",
                    answer.body
                );
            }
        }

        // COMPLEMENT 1: a refused stop decided on the request alone and wrote nothing —
        // the query it named is the one the store already held.
        let live = plane
            .status(*family, &plane.live_owner(*family), &minted)
            .await;
        assert_eq!(
            live.status, 200,
            "case {family:?}: the live query's status must still be served, got {} with body {}",
            live.status, live.body
        );
        assert_ne!(
            live.text("status"),
            "CANCELED",
            "case {family:?}: a refused stop must not have ended the live query, got {:?}",
            live.text("status")
        );

        // COMPLEMENT 2: serving a well-formed id is not a blanket success — the stop of
        // the id that DOES resolve leaves no query of this family still moving.
        let stopped = plane
            .stop(*family, &plane.live_owner(*family), &minted)
            .await;
        assert_eq!(
            stopped.status, 200,
            "case {family:?}: the stop of its own query must be served, got {} with body {}",
            stopped.status, stopped.body
        );
        let after = plane
            .status(*family, &plane.live_owner(*family), &minted)
            .await;
        assert!(
            !NON_TERMINAL.contains(&after.text("status").as_str()),
            "case {family:?}: a stopped query must report a terminal status, got {:?}",
            after.text("status")
        );
    }
}

/// COMPLEMENT 3, the recorded setting: the refusal is decided on the request alone, so
/// the owner's FINISHED query is untouched by it — it still reports the terminal status
/// the clock gave it, its results are still served, and the stop of that query by the id
/// the start minted is still answered with the empty 200.
#[tokio::test]
async fn a_refused_stop_leaves_a_finished_query_of_the_same_owner_readable() {
    let plane = Plane::new().await;

    for family in FAMILIES {
        let owner = plane.live_owner(*family);
        let minted = plane.start_and_settle(*family).await;

        for (id_case, query_id) in MALFORMED_IDS {
            let case = format!("{family:?} / {id_case}");
            let answer = plane.stop(*family, &owner, query_id).await;
            let expected = not_a_uuid(query_id);
            assert_eq!(
                answer.status, 400,
                "case {case:?}: expected 400, got {} with body {}",
                answer.status, answer.body
            );
            assert!(
                answer.is_error("ValidationException"),
                "case {case:?}: expected ValidationException, got {:?} / body {}",
                answer.error_type,
                answer.body
            );
            assert_eq!(
                answer.sentence(),
                expected,
                "case {case:?}: expected the message {expected:?}, got {:?}",
                answer.sentence()
            );

            // The finished query kept the outcome the clock gave it.
            let status = plane.status(*family, &owner, &minted).await;
            assert_eq!(
                status.text("status"),
                "SUCCEEDED",
                "case {case:?}: the finished query must still report SUCCEEDED, got {:?} \
                 with body {}",
                status.text("status"),
                status.body
            );

            // And its results are still served, in the member this family's
            // `@paginated` trait names as its items
            // (`smithy_query(query="operation",operation="GetQueryResultsMonitorTopContributors,GetQueryResultsWorkloadInsightsTopContributors,GetQueryResultsWorkloadInsightsTopContributorsData")`).
            let results = plane.results(*family, &owner, &minted).await;
            assert_eq!(
                results.status, 200,
                "case {case:?}: the finished query's results must still be served, got {} \
                 with body {}",
                results.status, results.body
            );
            let items = match family {
                Family::WorkloadInsightsData => "datapoints",
                _ => "topContributors",
            };
            assert!(
                results.member(items).is_array(),
                "case {case:?}: expected the {items:?} member to be served as a list, got \
                 body {}",
                results.body
            );
        }

        // The query's OWN id is still served by the same stop, after every refusal.
        let stopped = plane.stop(*family, &owner, &minted).await;
        assert_eq!(
            stopped.status, 200,
            "case {family:?}: the stop of the finished query's own id must be served, got {} \
             with body {}",
            stopped.status, stopped.body
        );
        let kept = plane.status(*family, &owner, &minted).await;
        assert_eq!(
            kept.text("status"),
            "SUCCEEDED",
            "case {family:?}: a stop of a finished query must keep the outcome it reached, \
             got {:?}",
            kept.text("status")
        );
    }
}
