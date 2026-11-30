// SPDX-License-Identifier: CC0-1.0

//! The ONE selection over the automation-EVENT store both event operations
//! report over, and the ONE judgement they make about a request naming it.
//!
//! `ListAutomationEvents` reports the selected events one by one and
//! `ListAutomationEventSummaries` groups the very same set by `eventStatus`, so
//! the rule under test is that one query is read identically by both: a query
//! either of them cannot evaluate is refused by the other with the same status,
//! the same error code and the same message; a query either serves is served by
//! both; and the events the summary counts are exactly the events the listing
//! reports.
//!
//! The rows below drive each query through BOTH operations over the wire — an
//! awsJson1_0 `POST /` through the same router the emulator binary mounts — and
//! differ along what the selection spans: each filter name the model declares
//! (`smithy_query(query="shape",shape="AutomationEventFilterName")`:
//! `AccountId | ResourceType | EventType | EventStatus`), two filters ANDed, each
//! side of the half-open window and both together, an `organizationalUnitIds`
//! restriction, and every way a query can be refusable (a filter carrying no
//! value, in first and in second position; a window whose end does not come
//! after its start; and the two sent together, which pins the order the clauses
//! are judged in).
//!
//! The window bounds reach the two operations under different member names and
//! different modelled types — `timestamp` for the listing, `String` for the
//! summary — so each row spells ONE window the way each operation takes it, as
//! the seconds since the epoch both read.
//!
//! The events are SEEDED into the shared store (the harness `automation_events`
//! owns), because an event created through `StartAutomationEvent` is stamped
//! with the instant of the call and the rows need events at known instants.

use std::collections::BTreeMap;

use serde_json::{json, Value};
use service_com_amazonaws_computeoptimizerautomation_computeoptimizerautomationservice::state::{
    self, StoredEvent, INVALID_TIME_RANGE_MESSAGE,
};
use smithy_server_runtime::MultiServiceRouter;

use super::automation_events::{emulator, now_secs, seed, stored_event};
use super::automation_rule_lifecycle::{call, error_code, member, string_member};
use super::error_payloads::error_message;

/// The two operations that report over the automation-event store: the listing
/// and the summary of one and the same selection.
const EVENT_OPERATIONS: [&str; 2] = ["ListAutomationEvents", "ListAutomationEventSummaries"];

/// A member account whose events the caller reaches: a literal 12-digit id, as
/// the `AccountId` pattern writes one. The fixture's association is recorded
/// with the event (`crate::automation_events::seed`).
const MEMBER_ACCOUNT: &str = "210987654321";

/// An OU id no account of the fixture sits under, in the form the model's
/// `OrganizationalUnitId` pattern writes one
/// (`^(r-[0-9a-z]{4,32}|ou-[0-9a-z]{4,32}-[a-z0-9]{8,32})$`).
const UNRELATED_OU: &str = "ou-abcd-12345678";

/// The requirement the service reports for a caller-supplied value list that
/// carries nothing to act on.
const MIN_LENGTH_REQUIREMENT: &str = "Member must have length greater than or equal to 1";

/// The crate's validation report for one member a handler refused.
fn constraint_report(member_name: &str, requirement: &str) -> String {
    format!(
        "1 validation error detected: Value at '{member_name}' failed to satisfy constraint: \
         {requirement}"
    )
}

/// One hour in seconds, the spacing the fixture's events are created at.
const HOUR: i64 = 3_600;

/// The seeded events, in store order: three accounts' worth of events differing
/// in account, event type and event status, created one hour apart, so no row
/// below can hold by counting alone or by selecting on one dimension.
fn fixture(base: i64) -> Vec<StoredEvent> {
    let caller = state::caller_account_id();
    vec![
        stored_event(
            60,
            &caller,
            state::EVENT_TYPE_SNAPSHOT_AND_DELETE_UNATTACHED_EBS_VOLUME,
            state::EVENT_STATUS_COMPLETE,
            base - 5 * HOUR,
        ),
        stored_event(
            61,
            MEMBER_ACCOUNT,
            state::EVENT_TYPE_UPGRADE_EBS_VOLUME_TYPE,
            state::EVENT_STATUS_FAILED,
            base - 4 * HOUR,
        ),
        stored_event(
            62,
            &caller,
            state::EVENT_TYPE_UPGRADE_EBS_VOLUME_TYPE,
            state::EVENT_STATUS_COMPLETE,
            base - 3 * HOUR,
        ),
        stored_event(
            63,
            MEMBER_ACCOUNT,
            state::EVENT_TYPE_SNAPSHOT_AND_DELETE_UNATTACHED_EBS_VOLUME,
            state::EVENT_STATUS_ROLLBACK_COMPLETE,
            base - 2 * HOUR,
        ),
        stored_event(
            64,
            &caller,
            state::EVENT_TYPE_UPGRADE_EBS_VOLUME_TYPE,
            state::EVENT_STATUS_IN_PROGRESS,
            base - HOUR,
        ),
        stored_event(
            65,
            MEMBER_ACCOUNT,
            state::EVENT_TYPE_UPGRADE_EBS_VOLUME_TYPE,
            state::EVENT_STATUS_COMPLETE,
            base - HOUR / 2,
        ),
    ]
}

/// The query ONE row names, as the members both operations share plus the window
/// they spell differently.
#[derive(Debug, Default, Clone)]
struct Query {
    /// The `filters` the request carries, or `None` when it carries none.
    filters: Option<Value>,
    /// The `organizationalUnitIds` restriction, or `None` when it names none.
    organizational_unit_ids: Option<Vec<String>>,
    /// The inclusive start of the window, in seconds since the epoch.
    start_secs: Option<i64>,
    /// The exclusive end of the window, in seconds since the epoch.
    end_secs: Option<i64>,
}

impl Query {
    /// This query as `operation` takes it: the shared members verbatim, and the
    /// window under that operation's own member names — a number for the
    /// `timestamp`-typed pair, which awsJson renders as epoch seconds, and the
    /// same seconds as text for the `String`-typed pair.
    fn request(&self, operation: &str) -> Value {
        let listing = operation == EVENT_OPERATIONS[0];
        let mut body = json!({});
        if let Some(filters) = &self.filters {
            body["filters"] = filters.clone();
        }
        if let Some(unit_ids) = &self.organizational_unit_ids {
            body["organizationalUnitIds"] = json!(unit_ids);
        }
        let bound = |secs: i64| {
            if listing {
                json!(secs)
            } else {
                json!(secs.to_string())
            }
        };
        if let Some(secs) = self.start_secs {
            let name = if listing {
                "startTimeInclusive"
            } else {
                "startDateInclusive"
            };
            body[name] = bound(secs);
        }
        if let Some(secs) = self.end_secs {
            let name = if listing {
                "endTimeExclusive"
            } else {
                "endDateExclusive"
            };
            body[name] = bound(secs);
        }
        body
    }
}

/// A query carrying `filters` and nothing else.
fn with_filters(filters: Value) -> Query {
    Query {
        filters: Some(filters),
        ..Query::default()
    }
}

/// One filter on `name` accepting `values`.
fn filter(name: &str, values: &[&str]) -> Value {
    json!([{ "name": name, "values": values }])
}

/// What a query is judged to be by both operations.
#[derive(Debug)]
enum Verdict {
    /// The query is evaluable, so both answer HTTP 200 over exactly the events
    /// at these positions of [`fixture`].
    Served(Vec<usize>),
    /// The query cannot be evaluated, so both refuse it with
    /// `InvalidParameterValueException` carrying this message.
    Refused(String),
}

/// One row of the table: what a failing assertion calls it, the query, and the
/// verdict both operations must reach on it.
struct Row {
    case: &'static str,
    query: Query,
    verdict: Verdict,
}

/// The queries the selection spans, with the verdict both event operations must
/// reach on each.
fn rows(base: i64) -> Vec<Row> {
    let caller = state::caller_account_id();
    vec![
        Row {
            case: "no narrowing at all",
            query: Query::default(),
            verdict: Verdict::Served(vec![0, 1, 2, 3, 4, 5]),
        },
        Row {
            case: "a filter on EventStatus",
            query: with_filters(filter(
                "EventStatus",
                &[state::EVENT_STATUS_COMPLETE],
            )),
            verdict: Verdict::Served(vec![0, 2, 5]),
        },
        Row {
            case: "a filter on EventType",
            query: with_filters(filter(
                "EventType",
                &[state::EVENT_TYPE_UPGRADE_EBS_VOLUME_TYPE],
            )),
            verdict: Verdict::Served(vec![1, 2, 4, 5]),
        },
        Row {
            case: "a filter on AccountId",
            query: with_filters(filter("AccountId", &[MEMBER_ACCOUNT])),
            verdict: Verdict::Served(vec![1, 3, 5]),
        },
        Row {
            case: "a filter on ResourceType",
            query: with_filters(filter(
                "ResourceType",
                &[state::RESOURCE_TYPE_EBS_VOLUME],
            )),
            verdict: Verdict::Served(vec![0, 1, 2, 3, 4, 5]),
        },
        Row {
            case: "a filter accepting two values",
            query: with_filters(filter(
                "EventStatus",
                &[
                    state::EVENT_STATUS_FAILED,
                    state::EVENT_STATUS_ROLLBACK_COMPLETE,
                ],
            )),
            verdict: Verdict::Served(vec![1, 3]),
        },
        Row {
            case: "two filters ANDed",
            query: with_filters(json!([
                { "name": "EventStatus", "values": [state::EVENT_STATUS_COMPLETE] },
                { "name": "AccountId", "values": [caller] },
            ])),
            verdict: Verdict::Served(vec![0, 2]),
        },
        Row {
            case: "a window with a start only",
            query: Query {
                start_secs: Some(base - 3 * HOUR),
                ..Query::default()
            },
            verdict: Verdict::Served(vec![2, 3, 4, 5]),
        },
        Row {
            case: "a window with an end only",
            query: Query {
                end_secs: Some(base - 3 * HOUR),
                ..Query::default()
            },
            verdict: Verdict::Served(vec![0, 1]),
        },
        Row {
            case: "a window with both bounds",
            query: Query {
                start_secs: Some(base - 4 * HOUR),
                end_secs: Some(base - 2 * HOUR),
                ..Query::default()
            },
            verdict: Verdict::Served(vec![1, 2]),
        },
        Row {
            case: "a window and a filter together",
            query: Query {
                filters: Some(filter(
                    "EventType",
                    &[state::EVENT_TYPE_UPGRADE_EBS_VOLUME_TYPE],
                )),
                start_secs: Some(base - 3 * HOUR),
                ..Query::default()
            },
            verdict: Verdict::Served(vec![2, 4, 5]),
        },
        Row {
            case: "a restriction to an OU no account sits under",
            query: Query {
                organizational_unit_ids: Some(vec![UNRELATED_OU.to_string()]),
                ..Query::default()
            },
            verdict: Verdict::Served(Vec::new()),
        },
        Row {
            case: "a filter carrying no value to select on",
            query: with_filters(json!([{ "name": "EventStatus", "values": [] }])),
            verdict: Verdict::Refused(constraint_report(
                "filters.1.member.values",
                MIN_LENGTH_REQUIREMENT,
            )),
        },
        Row {
            case: "the SECOND filter carrying no value",
            query: with_filters(json!([
                { "name": "EventStatus", "values": [state::EVENT_STATUS_COMPLETE] },
                { "name": "AccountId", "values": [] },
            ])),
            verdict: Verdict::Refused(constraint_report(
                "filters.2.member.values",
                MIN_LENGTH_REQUIREMENT,
            )),
        },
        Row {
            case: "a window whose end comes before its start",
            query: Query {
                start_secs: Some(base - HOUR),
                end_secs: Some(base - 2 * HOUR),
                ..Query::default()
            },
            verdict: Verdict::Refused(INVALID_TIME_RANGE_MESSAGE.to_string()),
        },
        Row {
            case: "a window whose end equals its start",
            query: Query {
                start_secs: Some(base - HOUR),
                end_secs: Some(base - HOUR),
                ..Query::default()
            },
            verdict: Verdict::Refused(INVALID_TIME_RANGE_MESSAGE.to_string()),
        },
        Row {
            // The clause order is part of the judgement: the filters that select
            // the events are judged before the window they are selected inside,
            // so both operations name the same one refusal.
            case: "a value-less filter sent WITH a window that holds nothing",
            query: Query {
                filters: Some(json!([{ "name": "EventStatus", "values": [] }])),
                start_secs: Some(base - HOUR),
                end_secs: Some(base - 2 * HOUR),
                ..Query::default()
            },
            verdict: Verdict::Refused(constraint_report(
                "filters.1.member.values",
                MIN_LENGTH_REQUIREMENT,
            )),
        },
    ]
}

/// The `eventId`s one `ListAutomationEvents` response reports, in response
/// order.
fn listed_ids(body: &Value) -> Vec<String> {
    member(body, "automationEvents")
        .as_array()
        .unwrap_or_else(|| panic!("automationEvents must be a list, got {body}"))
        .iter()
        .map(|event| string_member(event, "eventId"))
        .collect()
}

/// How many events one `ListAutomationEventSummaries` response counted per
/// `eventStatus` group, with each row's dimension checked to name the status it
/// is keyed by.
fn summarised_counts(body: &Value, case: &str) -> BTreeMap<String, i64> {
    let rows = member(body, "automationEventSummaries");
    if rows.is_null() {
        return BTreeMap::new();
    }
    rows.as_array()
        .unwrap_or_else(|| panic!("case {case:?}: automationEventSummaries must be a list, got {body}"))
        .iter()
        .map(|row| {
            let key = string_member(row, "key");
            let dimensions = member(row, "dimensions")
                .as_array()
                .cloned()
                .unwrap_or_default();
            assert_eq!(
                dimensions.len(),
                1,
                "case {case:?}: a summary row names the one dimension it is grouped by, got {row}"
            );
            assert_eq!(
                string_member(&dimensions[0], "value"),
                key,
                "case {case:?}: a row's dimension value is the group's key, got {row}"
            );
            let count = member(member(row, "total"), "automationEventCount")
                .as_i64()
                .unwrap_or_default();
            (key, count)
        })
        .collect()
}

/// How many of `expected` carry each `eventStatus`: the groups a summary of that
/// selection must report.
fn expected_counts(events: &[StoredEvent], expected: &[usize]) -> BTreeMap<String, i64> {
    let mut counts: BTreeMap<String, i64> = BTreeMap::new();
    for index in expected {
        let event = &events[*index];
        *counts.entry(event.event_status.clone()).or_default() += 1;
    }
    counts
}

/// A router with the fixture's events in its store, and those events.
async fn seeded_emulator(base: i64) -> (MultiServiceRouter, Vec<StoredEvent>) {
    let (router, engine) = emulator();
    let events = fixture(base);
    seed(&engine, &events);
    (router, events)
}

/// Both event operations reach the SAME verdict on one query: the same refusal,
/// down to its message, or the same service of it.
#[tokio::test]
async fn both_event_operations_judge_one_selection_the_same_way() {
    let base = now_secs();
    let (router, _events) = seeded_emulator(base).await;

    for row in rows(base) {
        let mut answers: Vec<(u16, String, String)> = Vec::new();
        for operation in EVENT_OPERATIONS {
            let (status, body) = call(&router, operation, &row.query.request(operation)).await;
            let case = format!("{} via {operation}", row.case);
            match &row.verdict {
                Verdict::Served(_) => assert_eq!(
                    status, 200,
                    "case {case:?}: an evaluable selection must be served, got {status} and {body}"
                ),
                Verdict::Refused(message) => {
                    assert_eq!(
                        status, 400,
                        "case {case:?}: expected HTTP 400, got {status} and {body}"
                    );
                    assert_eq!(
                        error_code(&body),
                        "InvalidParameterValueException",
                        "case {case:?}: expected InvalidParameterValueException, got {body}"
                    );
                    assert_eq!(
                        &error_message(&body),
                        message,
                        "case {case:?}: expected message {message:?}, got {:?}",
                        error_message(&body)
                    );
                }
            }
            answers.push((status, error_code(&body), error_message(&body)));
        }
        let case = row.case;
        assert_eq!(
            answers[0], answers[1],
            "case {case:?}: both event operations must judge one selection alike, got {:?} from \
             {} and {:?} from {}",
            answers[0], EVENT_OPERATIONS[0], answers[1], EVENT_OPERATIONS[1]
        );
    }
}

/// The summary counts exactly the events the listing reports, for every query
/// the selection spans: one selection, two projections of it.
#[tokio::test]
async fn both_event_operations_report_over_the_same_selected_events() {
    let base = now_secs();
    let (router, events) = seeded_emulator(base).await;

    for row in rows(base) {
        let Verdict::Served(expected) = &row.verdict else {
            continue;
        };
        let case = row.case;
        let expected_ids: Vec<String> = expected
            .iter()
            .map(|index| events[*index].event_id.clone())
            .collect();

        let (status, listed) = call(
            &router,
            EVENT_OPERATIONS[0],
            &row.query.request(EVENT_OPERATIONS[0]),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from {}, got {status} and {listed}",
            EVENT_OPERATIONS[0]
        );
        assert_eq!(
            listed_ids(&listed),
            expected_ids,
            "case {case:?}: the listing must report exactly the selected events, in store order, \
             got {listed}"
        );

        let (status, summarised) = call(
            &router,
            EVENT_OPERATIONS[1],
            &row.query.request(EVENT_OPERATIONS[1]),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from {}, got {status} and {summarised}",
            EVENT_OPERATIONS[1]
        );
        let counted = summarised_counts(&summarised, case);
        let expected_groups = expected_counts(&events, expected);
        assert_eq!(
            counted, expected_groups,
            "case {case:?}: the summary must count the events the listing reports, by status, \
             expected {expected_groups:?}, got {summarised}"
        );
        let total: i64 = counted.values().sum();
        assert_eq!(
            total,
            i64::try_from(expected_ids.len()).expect("a small fixture set"),
            "case {case:?}: the summary rows must total the {} events the listing reports, got \
             {summarised}",
            expected_ids.len()
        );
    }
}
