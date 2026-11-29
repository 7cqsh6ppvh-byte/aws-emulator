// SPDX-License-Identifier: CC0-1.0

//! How `DescribeAlarms` answers a request that COMBINES its selectors.
//!
//! The rule under test: **apart from the relationship members' own documented exclusivity, a
//! `DescribeAlarms` request whose every member satisfies that member's own modelled constraint is
//! ANSWERED — HTTP 200 with `CompositeAlarms`, `LogAlarms` and `MetricAlarms` all present — and
//! each selector it carried narrows the same selection, so selectors that arrive together scope
//! the read more tightly instead of refusing it or overriding one another.** The model is what
//! grounds it: `DescribeAlarms` constrains its selectors individually (`AlarmNames` `@length
//! 0..100`, `AlarmNamePrefix` `@length 1..255`, `MaxRecords` `@range 1..100`) and declares
//! `InvalidNextToken` as its ONLY error
//! (`smithy_query(query="operation",operation="DescribeAlarms")`), so no combination of selectors
//! has an error to be refused with.
//!
//! Advisory prose on a member ("if this parameter is specified, you cannot specify ...") is
//! guidance to the caller, not a wire refusal: a read that refuses it hides the inventory from
//! every client that narrows a lookup by more than one selector, and a refusal of a read cannot be
//! retried around.
//!
//! The rows span what the rule generalises over: which selectors are combined and how many at
//! once, whether the combination selects every, some or none of the alarms named, which KIND of
//! alarm is selected, the empty and the maximum size of the name list, and the paging members
//! beside them. The relationship exclusivity is asserted elsewhere
//! (`alarm_relationship_filter_exclusivity`), and the per-member length constraints in
//! `alarm_list_length_refusal_class`; one row here re-checks that a request combining selectors is
//! still refused when a member breaks its OWN constraint, which is what makes the served rows
//! about the combination rather than about validation being skipped.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{build_router, call, error_code, log_alarm_request, metric_alarm_request, ok};

/// The three output members every answer of this read carries, paired with nothing else: a caller
/// reads its inventory out of all three, so all three are asserted on every row
/// (`smithy_query(query="operation",operation="DescribeAlarms")`).
const REPORTED_MEMBERS: [&str; 3] = ["MetricAlarms", "CompositeAlarms", "LogAlarms"];

/// The maximum a list of alarm names may carry
/// (`smithy_query(query="shape",shape="AlarmNames")`: `@length {min: 0, max: 100}`).
const ALARM_NAMES_MAX: usize = 100;

/// The action the one action-bearing alarm of the fixture carries, so `ActionPrefix` has something
/// to select on.
const PAGER_TOPIC: &str = "arn:aws:sns:us-east-1:000000000000:sweep-pager";

/// The alarms every row below reads over: metric, composite and log alarms whose names share and
/// diverge in prefixes, one of them carrying an alarm action, two of them held in `ALARM`.
///
/// The two states are FORCED rather than waited for, so a row that combines `StateValue` with the
/// other selectors asserts on a state the store holds rather than on how fast the host runs.
async fn given_the_alarm_inventory(router: &MultiServiceRouter) {
    for name in ["sweep-api-errors", "edge-api-latency"] {
        ok(router, "PutMetricAlarm", &metric_alarm_request(name)).await;
    }
    // Actions are switched OFF on this one: the row that filters by `ActionPrefix` is about the
    // action the alarm is CONFIGURED with, which is what that selector reads.
    let mut actioned = metric_alarm_request("sweep-api-latency");
    actioned["AlarmActions"] = json!([PAGER_TOPIC]);
    actioned["ActionsEnabled"] = json!(false);
    ok(router, "PutMetricAlarm", &actioned).await;

    ok(
        router,
        "PutCompositeAlarm",
        &json!({
            "AlarmName": "sweep-api-health",
            "AlarmRule": "ALARM(\"edge-api-latency\")",
        }),
    )
    .await;
    ok(
        router,
        "PutLogAlarm",
        &log_alarm_request("sweep-log-errors"),
    )
    .await;

    for name in ["sweep-api-errors", "sweep-api-latency"] {
        ok(
            router,
            "SetAlarmState",
            &json!({
                "AlarmName": name,
                "StateValue": "ALARM",
                "StateReason": "driven by the selector-combination suite",
            }),
        )
        .await;
    }
}

/// `count` alarm names of which the first `carried` are the fixture's, as a caller padding a
/// lookup to the list's modelled maximum sends them.
fn padded_names(carried: &[&str], count: usize) -> Vec<String> {
    let mut names: Vec<String> = carried.iter().map(|name| (*name).to_string()).collect();
    while names.len() < count {
        names.push(format!("absent-alarm-{}", names.len()));
    }
    names
}

/// The alarm names an answer reports under `member`, in the order it reports them.
fn reported(body: &Value, member: &str) -> Option<Vec<String>> {
    Some(
        body.get(member)?
            .as_array()?
            .iter()
            .filter_map(|alarm| alarm.get("AlarmName").and_then(Value::as_str))
            .map(str::to_string)
            .collect(),
    )
}

/// One served row: the request's selectors and the alarms each output member owes, by name.
struct Served {
    case: &'static str,
    request: Value,
    /// (output member, the alarm names it must report, in order)
    expected: Vec<(&'static str, Vec<&'static str>)>,
}

/// Every served combination.
fn served_rows() -> Vec<Served> {
    let both_api = json!(["sweep-api-errors", "sweep-api-latency"]);
    vec![
        Served {
            case: "a list of names on its own",
            request: json!({"AlarmNames": both_api}),
            expected: vec![(
                "MetricAlarms",
                vec!["sweep-api-errors", "sweep-api-latency"],
            )],
        },
        Served {
            case: "a name prefix on its own",
            request: json!({"AlarmNamePrefix": "sweep-api-"}),
            expected: vec![(
                "MetricAlarms",
                vec!["sweep-api-errors", "sweep-api-latency"],
            )],
        },
        Served {
            case: "names and a prefix that keeps every one of them",
            request: json!({"AlarmNames": both_api, "AlarmNamePrefix": "sweep-"}),
            expected: vec![(
                "MetricAlarms",
                vec!["sweep-api-errors", "sweep-api-latency"],
            )],
        },
        Served {
            case: "names and a prefix that keeps one of them",
            request: json!({
                "AlarmNames": ["sweep-api-latency", "edge-api-latency"],
                "AlarmNamePrefix": "sweep-",
            }),
            expected: vec![("MetricAlarms", vec!["sweep-api-latency"])],
        },
        Served {
            case: "names and a prefix that select nothing together",
            request: json!({"AlarmNames": ["edge-api-latency"], "AlarmNamePrefix": "sweep-"}),
            expected: vec![],
        },
        Served {
            case: "names and a prefix over all three alarm types",
            request: json!({
                "AlarmNames": ["sweep-api-latency", "sweep-api-health", "sweep-log-errors"],
                "AlarmNamePrefix": "sweep-",
                "AlarmTypes": ["MetricAlarm", "CompositeAlarm", "LogAlarm"],
            }),
            expected: vec![
                ("MetricAlarms", vec!["sweep-api-latency"]),
                ("CompositeAlarms", vec!["sweep-api-health"]),
                ("LogAlarms", vec!["sweep-log-errors"]),
            ],
        },
        Served {
            case: "names and a prefix beside the state both of them hold",
            request: json!({
                "AlarmNames": both_api,
                "AlarmNamePrefix": "sweep-",
                "StateValue": "ALARM",
            }),
            expected: vec![(
                "MetricAlarms",
                vec!["sweep-api-errors", "sweep-api-latency"],
            )],
        },
        Served {
            case: "names and a prefix beside a state neither of them holds",
            request: json!({
                "AlarmNames": both_api,
                "AlarmNamePrefix": "sweep-",
                "StateValue": "OK",
            }),
            expected: vec![],
        },
        Served {
            case: "names and a prefix beside an action prefix",
            request: json!({
                "AlarmNames": both_api,
                "AlarmNamePrefix": "sweep-",
                "ActionPrefix": "arn:aws:sns:",
            }),
            expected: vec![("MetricAlarms", vec!["sweep-api-latency"])],
        },
        Served {
            case: "every selector of this read at once",
            request: json!({
                "AlarmNames": ["sweep-api-errors", "sweep-api-latency", "sweep-api-health"],
                "AlarmNamePrefix": "sweep-api-",
                "AlarmTypes": ["MetricAlarm", "CompositeAlarm"],
                "StateValue": "ALARM",
                "ActionPrefix": PAGER_TOPIC,
            }),
            expected: vec![("MetricAlarms", vec!["sweep-api-latency"])],
        },
        Served {
            case: "an EMPTY name list beside a prefix, the list's modelled minimum",
            request: json!({"AlarmNames": [], "AlarmNamePrefix": "sweep-api-"}),
            expected: vec![(
                "MetricAlarms",
                vec!["sweep-api-errors", "sweep-api-latency"],
            )],
        },
        Served {
            case: "a name list AT its modelled maximum beside a prefix",
            request: json!({
                "AlarmNames": padded_names(&["sweep-api-latency"], ALARM_NAMES_MAX),
                "AlarmNamePrefix": "sweep-",
            }),
            expected: vec![("MetricAlarms", vec!["sweep-api-latency"])],
        },
        Served {
            case: "names and a prefix beside the paging members",
            request: json!({
                "AlarmNames": both_api,
                "AlarmNamePrefix": "sweep-",
                "MaxRecords": 100,
                "NextToken": "",
            }),
            expected: vec![(
                "MetricAlarms",
                vec!["sweep-api-errors", "sweep-api-latency"],
            )],
        },
    ]
}

#[tokio::test]
async fn a_combination_of_selectors_is_answered_with_the_alarms_all_of_them_select() {
    let router = build_router();
    given_the_alarm_inventory(&router).await;

    for Served {
        case,
        request,
        expected,
    } in served_rows()
    {
        let (status, body) = call(&router, "DescribeAlarms", &request).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the read to be served with HTTP 200, got {status} with body \
             {body}"
        );
        for member in REPORTED_MEMBERS {
            let owed: Vec<String> = expected
                .iter()
                .find(|(reported_member, _)| *reported_member == member)
                .map(|(_, names)| names.iter().map(|name| (*name).to_string()).collect())
                .unwrap_or_default();
            let actual = reported(&body, member);
            assert_eq!(
                actual.as_deref(),
                Some(owed.as_slice()),
                "case {case:?}: expected {member} to be present and report {owed:?}, got \
                 {actual:?} in {body}"
            );
        }
        assert!(
            body.get("__type").is_none(),
            "case {case:?}: a served read carries no error code, got {body}"
        );
    }
}

#[tokio::test]
async fn a_combination_is_paged_rather_than_refused() {
    // The paging members are selectors' peers, not an exception to them: a combination cut to one
    // record per page is served the page and a token, and the walk reaches every alarm the
    // combination selects exactly once.
    let router = build_router();
    given_the_alarm_inventory(&router).await;

    let mut walked: Vec<String> = Vec::new();
    let mut token: Option<String> = None;
    for page in 0..8 {
        let mut request = json!({
            "AlarmNames": ["sweep-api-errors", "sweep-api-latency", "edge-api-latency"],
            "AlarmNamePrefix": "sweep-",
            "MaxRecords": 1,
        });
        if let Some(cursor) = &token {
            request["NextToken"] = json!(cursor);
        }
        let (status, body) = call(&router, "DescribeAlarms", &request).await;
        assert_eq!(
            status, 200,
            "case \"page {page}\": expected HTTP 200, got {status} with body {body}"
        );
        let names = reported(&body, "MetricAlarms").unwrap_or_default();
        assert!(
            names.len() <= 1,
            "case \"page {page}\": expected at most the one record asked for, got {names:?}"
        );
        walked.extend(names);
        token = body
            .get("NextToken")
            .and_then(Value::as_str)
            .map(str::to_string);
        if token.is_none() {
            break;
        }
    }
    assert_eq!(
        token, None,
        "case \"the whole walk\": expected the walk to end, got a token still owed after \
         {walked:?}"
    );
    assert_eq!(
        walked,
        vec!["sweep-api-errors", "sweep-api-latency"],
        "case \"the whole walk\": expected the combination's alarms once each, got {walked:?}"
    );
}

#[tokio::test]
async fn a_combination_whose_member_breaks_its_own_constraint_is_still_refused() {
    // Only the model's OWN constraints refuse this read. Combining selectors does not admit a
    // member that breaks one, and it does not create a refusal of its own either.
    let router = build_router();
    given_the_alarm_inventory(&router).await;

    // (case, the request, the class the broken constraint is answered in)
    for (case, request, expected_code) in [
        (
            "a name list one past its modelled maximum, beside a prefix",
            json!({
                "AlarmNames": padded_names(&[], ALARM_NAMES_MAX + 1),
                "AlarmNamePrefix": "sweep-",
            }),
            "ValidationException",
        ),
        (
            // A member whose modelled minimum length is 1 cannot be satisfied by the empty
            // string, which is how the wire spells an ABSENT value for it.
            "a prefix below its modelled minimum length, beside a list of names",
            json!({"AlarmNames": ["sweep-api-errors"], "AlarmNamePrefix": ""}),
            "MissingRequiredParameterException",
        ),
        (
            "a page size past its modelled range, beside both selectors",
            json!({
                "AlarmNames": ["sweep-api-errors"],
                "AlarmNamePrefix": "sweep-",
                "MaxRecords": ALARM_NAMES_MAX + 1,
            }),
            "ValidationException",
        ),
    ] {
        let (status, body) = call(&router, "DescribeAlarms", &request).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected the modelled constraint to refuse the request with HTTP 400, \
             got {status} with body {body}"
        );
        let code = error_code(&body);
        assert_eq!(
            code, expected_code,
            "case {case:?}: expected the refusal class {expected_code:?}, got {code:?} in {body}"
        );
    }
}
