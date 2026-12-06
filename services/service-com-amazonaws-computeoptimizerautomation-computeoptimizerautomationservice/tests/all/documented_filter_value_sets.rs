// SPDX-License-Identifier: CC0-1.0

//! A listing filter value judged against the value set its own member documents.
//!
//! The rule under test: when a filter member documents which values are valid
//! for the dimension a filter selects on, a request carrying a value outside
//! that set states a condition nothing can ever satisfy, so it is refused
//! `InvalidParameterValueException` (HTTP 400) naming the dimension, the value as
//! sent and the valid values — never answered HTTP 200 with an empty page, which
//! a client reads as the authoritative statement that the account holds nothing
//! in that state. A dimension whose member documents no value set keeps
//! selecting nothing for a value nothing carries, because for it the service
//! cannot tell "no such thing" from "none right now".
//!
//! One filter member of this service documents such a set:
//! `AutomationEventFilter$values` —
//! `smithy_query(query="doc",shape="AutomationEventFilter",member="values")` —
//! "Valid values for the `EventStatus` filter are `Ready`, `InProgress`,
//! `Complete`, `Failed`, `Cancelled`, `RollbackReady`, `RollbackInProgress`,
//! `RollbackComplete`, and `RollbackFailed`". The same member documents only HOW
//! the `ResourceType`, `EventType` and `AccountId` values are compared ("must
//! exactly match the corresponding field … including case"), and neither
//! `Filter$values` (the automation-rule listings) nor
//! `RecommendedActionFilter$values` enumerates a value set for any of its
//! dimensions — so the rows below span both sides of that line, over every
//! operation of this service that filters.
//!
//! The tables differ along what the rule generalises over: each of the nine
//! documented statuses (all of which must be served), and the ways a value can
//! fall outside the set — another case of a documented value, a truncation of
//! one, a value of another value set of this service, a value carrying the
//! literal wildcard characters `FilterValue`'s pattern admits, a padded
//! spelling, and a value sent beside an in-set one or in a second filter.
//!
//! Every case drives the service over the wire, through the same awsJson1_0
//! router the emulator binary mounts.

use serde_json::{json, Value};
use service_com_amazonaws_computeoptimizerautomation_computeoptimizerautomationservice::ops::types::EVENT_STATUS_VALUES;
use service_com_amazonaws_computeoptimizerautomation_computeoptimizerautomationservice::state::{
    self, StoredEvent,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::automation_events::{emulator, now_secs, seed, stored_event};
use crate::automation_rule_lifecycle::{call, error_code, member, string_member};
use crate::error_payloads::error_message;

/// The two operations that filter the automation-event store with
/// `AutomationEventFilter`: the listing and the summary of one selection.
const EVENT_OPERATIONS: [&str; 2] = ["ListAutomationEvents", "ListAutomationEventSummaries"];

/// The `EventStatus` values `AutomationEventFilter$values` documents as valid for
/// its `EventStatus` filter, spelled as that member's prose lists them. Source:
/// `smithy_query(query="doc",shape="AutomationEventFilter",member="values")`.
/// [`the_documented_set_is_the_model_s_event_status_set`] checks this list
/// against the crate's generated, model-derived constant, so a model change
/// fails there rather than silently.
const DOCUMENTED_EVENT_STATUSES: [&str; 9] = [
    "Ready",
    "InProgress",
    "Complete",
    "Failed",
    "Cancelled",
    "RollbackReady",
    "RollbackInProgress",
    "RollbackComplete",
    "RollbackFailed",
];

/// One hour in seconds, the spacing the seeded events are created at.
const HOUR: i64 = 3_600;

/// One seeded event per documented status, in the order
/// [`DOCUMENTED_EVENT_STATUSES`] lists them, each created an hour apart so the
/// store order is the creation order the listing reports in.
fn fixture(base: i64) -> Vec<StoredEvent> {
    let caller = state::caller_account_id();
    DOCUMENTED_EVENT_STATUSES
        .iter()
        .enumerate()
        .map(|(index, status)| {
            stored_event(
                80 + index,
                &caller,
                state::EVENT_TYPE_UPGRADE_EBS_VOLUME_TYPE,
                status,
                base - (10 - i64::try_from(index).expect("a small fixture")) * HOUR,
            )
        })
        .collect()
}

/// A router with the fixture's events in its store, and those events.
fn seeded_emulator(base: i64) -> (MultiServiceRouter, Vec<StoredEvent>) {
    let (router, engine) = emulator();
    let events = fixture(base);
    seed(&engine, &events);
    (router, events)
}

/// A request carrying `filters` and nothing else — the members both event
/// operations share, so one body drives either.
fn with_filters(filters: Value) -> Value {
    json!({ "filters": filters })
}

/// One filter on `name` accepting `values`.
fn filter(name: &str, values: &[&str]) -> Value {
    json!([{ "name": name, "values": values }])
}

/// The message the rule prescribes for a filter value outside the set its
/// dimension documents: the dimension, the value exactly as sent, and the valid
/// values — the service's one wording for a value outside a modelled value set.
fn expected_message(dimension: &str, value: &str, valid: &[&str]) -> String {
    format!(
        "Invalid {dimension} value: {value}. Valid values: {}",
        valid.join(", ")
    )
}

/// The `eventId`s one `ListAutomationEvents` response reports, in response order.
fn listed_ids(body: &Value) -> Vec<String> {
    member(body, "automationEvents")
        .as_array()
        .unwrap_or_else(|| panic!("automationEvents must be a list, got {body}"))
        .iter()
        .map(|event| string_member(event, "eventId"))
        .collect()
}

/// One row of the refusal table: what a failing assertion calls it, the
/// `filters` the request carries, and the value the refusal must name.
struct Refused {
    case: &'static str,
    filters: Value,
    value: &'static str,
}

/// The ways an `EventStatus` filter value falls outside the documented set,
/// every one of which `FilterValue`'s own constraints admit (`@length(1..255)`
/// and `^[a-zA-Z0-9\-_\.\*\?\s]+$`,
/// `smithy_query(query="shape",shape="FilterValues")`), so the protocol boundary
/// hands each to the handler.
fn refused_rows() -> Vec<Refused> {
    vec![
        Refused {
            case: "a plausible status of no service value set",
            filters: filter("EventStatus", &["Done"]),
            value: "Done",
        },
        Refused {
            // The member's own example of what does NOT match: "specify
            // `Complete`, not `complete`".
            case: "a documented status in another case",
            filters: filter("EventStatus", &["complete"]),
            value: "complete",
        },
        Refused {
            case: "a documented status upper-cased",
            filters: filter("EventStatus", &["COMPLETE"]),
            value: "COMPLETE",
        },
        Refused {
            case: "a truncation of a documented status",
            filters: filter("EventStatus", &["InProgres"]),
            value: "InProgres",
        },
        Refused {
            case: "a prefix shared by three documented statuses",
            filters: filter("EventStatus", &["Rollback"]),
            value: "Rollback",
        },
        Refused {
            // `Pending` is an `EnrollmentStatus` of this service, and no
            // `EventStatus`.
            case: "a value of another value set of this service",
            filters: filter("EventStatus", &["Pending"]),
            value: "Pending",
        },
        Refused {
            // "Wildcards aren't supported. An asterisk (`*`) or a question mark
            // (`?`) in a value matches only that literal character", so a
            // wildcard spelling names no status.
            case: "a wildcard the member documents as literal",
            filters: filter("EventStatus", &["*"]),
            value: "*",
        },
        Refused {
            case: "a documented status with a wildcard appended",
            filters: filter("EventStatus", &["Complete*"]),
            value: "Complete*",
        },
        Refused {
            case: "a documented status padded with whitespace",
            filters: filter("EventStatus", &["Complete "]),
            value: "Complete ",
        },
        Refused {
            case: "two documented statuses run together",
            filters: filter("EventStatus", &["Complete.Failed"]),
            value: "Complete.Failed",
        },
        Refused {
            case: "an out-of-set value sent BESIDE a documented one",
            filters: filter("EventStatus", &["Complete", "Done"]),
            value: "Done",
        },
        Refused {
            case: "an out-of-set value sent in the SECOND filter",
            filters: json!([
                { "name": "AccountId", "values": [state::caller_account_id()] },
                { "name": "EventStatus", "values": ["Done"] },
            ]),
            value: "Done",
        },
        Refused {
            case: "an out-of-set value sent in the FIRST of two filters",
            filters: json!([
                { "name": "EventStatus", "values": ["Done"] },
                { "name": "EventType", "values": [state::EVENT_TYPE_UPGRADE_EBS_VOLUME_TYPE] },
            ]),
            value: "Done",
        },
    ]
}

/// The set the rows are judged against is the model's: the nine values the
/// member's prose lists are exactly the crate's generated `EventStatus`
/// constant.
#[tokio::test]
async fn the_documented_set_is_the_model_s_event_status_set() {
    assert_eq!(
        DOCUMENTED_EVENT_STATUSES.len(),
        EVENT_STATUS_VALUES.len(),
        "case \"set size\": the member documents {} values, the model declares {:?}",
        DOCUMENTED_EVENT_STATUSES.len(),
        EVENT_STATUS_VALUES
    );
    for documented in DOCUMENTED_EVENT_STATUSES {
        assert!(
            EVENT_STATUS_VALUES.contains(&documented),
            "case {documented:?}: a documented filter value must be a modelled EventStatus, got \
             {EVENT_STATUS_VALUES:?}"
        );
    }
}

/// An `EventStatus` filter value outside the documented set is REFUSED — by both
/// operations that filter the event store, with the same status, code and
/// message — rather than answered with a page that reads as a result set.
#[tokio::test]
async fn an_out_of_set_event_status_filter_value_is_refused() {
    let base = now_secs();
    let (router, _events) = seeded_emulator(base);
    let valid: Vec<&str> = EVENT_STATUS_VALUES.to_vec();

    for row in refused_rows() {
        let expected = expected_message("EventStatus", row.value, &valid);
        let mut answers: Vec<(u16, String, String)> = Vec::new();
        for operation in EVENT_OPERATIONS {
            let case = format!("{} via {operation}", row.case);
            let (status, body) = call(&router, operation, &with_filters(row.filters.clone())).await;
            assert_eq!(
                status, 400,
                "case {case:?}: an unsatisfiable filter value must be refused, got {status} and \
                 {body}"
            );
            assert_eq!(
                error_code(&body),
                "InvalidParameterValueException",
                "case {case:?}: expected InvalidParameterValueException, got {body}"
            );
            assert_eq!(
                error_message(&body),
                expected,
                "case {case:?}: expected message {expected:?}, got {:?}",
                error_message(&body)
            );
            answers.push((status, error_code(&body), error_message(&body)));
        }
        let case = row.case;
        assert_eq!(
            answers[0], answers[1],
            "case {case:?}: both event operations must judge one filter list alike, got {:?} from \
             {} and {:?} from {}",
            answers[0], EVENT_OPERATIONS[0], answers[1], EVENT_OPERATIONS[1]
        );
    }
}

/// Every one of the nine documented statuses is SERVED, and selects the events
/// carrying it: the refusal is about membership of the documented set, not about
/// how many events match.
#[tokio::test]
async fn every_documented_event_status_is_served_and_selects_on_itself() {
    let base = now_secs();
    let (router, events) = seeded_emulator(base);

    for (index, status) in DOCUMENTED_EVENT_STATUSES.iter().enumerate() {
        let case = format!("a filter on the documented status {status}");
        let (status_code, listed) = call(
            &router,
            EVENT_OPERATIONS[0],
            &with_filters(filter("EventStatus", &[status])),
        )
        .await;
        assert_eq!(
            status_code, 200,
            "case {case:?}: a documented filter value must be served, got {status_code} and \
             {listed}"
        );
        assert_eq!(
            listed_ids(&listed),
            vec![events[index].event_id.clone()],
            "case {case:?}: the listing must report the one event in that status, got {listed}"
        );

        let (status_code, summarised) = call(
            &router,
            EVENT_OPERATIONS[1],
            &with_filters(filter("EventStatus", &[status])),
        )
        .await;
        assert_eq!(
            status_code, 200,
            "case {case:?}: a documented filter value must be served by the summary too, got \
             {status_code} and {summarised}"
        );
        let rows = member(&summarised, "automationEventSummaries")
            .as_array()
            .cloned()
            .unwrap_or_default();
        assert_eq!(
            rows.len(),
            1,
            "case {case:?}: one status selected is one summary group, got {summarised}"
        );
        assert_eq!(
            string_member(&rows[0], "key"),
            *status,
            "case {case:?}: the group must be keyed by the selected status, got {summarised}"
        );
    }

    // The whole documented set in one filter selects every seeded event, in
    // store order: the set is accepted as a set, not one value at a time.
    let (status_code, listed) = call(
        &router,
        EVENT_OPERATIONS[0],
        &with_filters(filter("EventStatus", &DOCUMENTED_EVENT_STATUSES)),
    )
    .await;
    assert_eq!(
        status_code, 200,
        "case \"every documented status at once\": expected HTTP 200, got {status_code} and \
         {listed}"
    );
    let expected: Vec<String> = events.iter().map(|event| event.event_id.clone()).collect();
    assert_eq!(
        listed_ids(&listed),
        expected,
        "case \"every documented status at once\": the listing must report every seeded event, \
         got {listed}"
    );
}

/// A dimension whose member documents NO value set is unaffected: a value
/// nothing carries selects nothing and is answered HTTP 200, on the event
/// filters' other three dimensions and on the two filter members that document
/// no value set at all.
#[tokio::test]
async fn a_dimension_with_no_documented_value_set_still_selects_nothing() {
    let base = now_secs();
    let (router, _events) = seeded_emulator(base);

    // (case, operation, the filter list, the member the response lists)
    let cases: Vec<(&str, &str, Value, &str)> = vec![
        (
            "an event ResourceType no event carries",
            EVENT_OPERATIONS[0],
            filter("ResourceType", &["Ec2Instance"]),
            "automationEvents",
        ),
        (
            "an event EventType no event carries",
            EVENT_OPERATIONS[0],
            filter("EventType", &["StopEc2Instance"]),
            "automationEvents",
        ),
        (
            "an event AccountId no event carries",
            EVENT_OPERATIONS[0],
            filter("AccountId", &["999999999999"]),
            "automationEvents",
        ),
        (
            "an automation-rule Status no rule carries",
            "ListAutomationRules",
            filter("Status", &["Archived"]),
            "automationRules",
        ),
        (
            "an automation-rule RuleType no rule carries",
            "ListAutomationRules",
            filter("RuleType", &["ServiceRule"]),
            "automationRules",
        ),
        (
            "a recommended-action ResourceType no action carries",
            "ListRecommendedActions",
            filter("ResourceType", &["Ec2Instance"]),
            "recommendedActions",
        ),
        (
            "a recommended-action RecommendedActionType no action carries",
            "ListRecommendedActions",
            filter("RecommendedActionType", &["StopEc2Instance"]),
            "recommendedActions",
        ),
    ];

    for (case, operation, filters, listed_member) in cases {
        let (status, body) = call(&router, operation, &with_filters(filters)).await;
        assert_eq!(
            status, 200,
            "case {case:?}: a dimension documenting no value set must still be served, got \
             {status} and {body}"
        );
        let listed = member(&body, listed_member)
            .as_array()
            .cloned()
            .unwrap_or_default();
        assert!(
            listed.is_empty(),
            "case {case:?}: a value nothing carries selects nothing, got {listed:?}"
        );
    }
}
