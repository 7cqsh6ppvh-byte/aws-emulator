// SPDX-License-Identifier: CC0-1.0

//! `CountClosedWorkflowExecutions`, end to end over the service's own wire protocol
//! (`awsJson1_0`, `POST /` with `X-Amz-Target: SimpleWorkflowService.<Operation>`)
//! through the same `MultiServiceRouter` the emulator mounts in production.
//!
//! The rule every case here asserts: the count is the NUMBER of runs stored in the named
//! domain that are CLOSED, whose instant for the ONE time filter the request names
//! (`startTimeFilter` or `closeTimeFilter`, one of them but not both) lies inside that
//! filter's window, and which satisfy whichever single one of `closeStatusFilter` /
//! `executionFilter` / `typeFilter` / `tagFilter` the request names — so it is exactly
//! the size of the listing the parent suite reads for the same request, and taking it
//! changes nothing a later caller sees.
//!
//! Every expected count is computed by the TEST from the seeded table and cross-checked
//! against `ListClosedWorkflowExecutions` over the same filters; none is hardcoded. The
//! rows vary along what the rule generalises over: which filter is named and with what
//! value (the close-status rows walk the model's whole `CloseStatus` catalog), which of
//! the two time filters the request names, which end of its window is bounded and where,
//! the close status a run reached, whether a run is still open, and how many runs match.

use std::collections::BTreeMap;

use serde_json::{json, Value};
use service_com_amazonaws_swf_simpleworkflowservice::ops::types::CLOSE_STATUS_VALUES;

use crate::workflow_execution_lifecycle::{full_defaults, merge, seeded, string_at, Emulator};

/// The task list the seeded workflow types default to.
const TASK_LIST: &str = "primary";

/// The task list the run that FAILS is started on, so the decision task a poll of that
/// list answers with is that run's own and no other seeded run's.
const FAILING_TASK_LIST: &str = "failing";

/// The `childPolicy` the seeded workflow types default to, so a start needs no overrides.
const CHILD_POLICY: &str = "TERMINATE";

/// `oldestDate` is required on whichever time filter a request names. This is the oldest
/// instant the Unix-time form those members document can name, so it excludes nothing.
const EPOCH_SECONDS: f64 = 0.0;

/// The slack, in seconds, a window row leaves around a stored instant. A timestamp's wire
/// form is epoch seconds as a JSON number, so reading one back and sending it again costs
/// a rounding of well under a microsecond; 10 ms is far wider than that, and no row here
/// depends on how fast the host runs.
const WINDOW_SLACK_SECONDS: f64 = 0.010;

/// How one seeded run ends — which is what gives it (or withholds) a close instant and a
/// `CloseStatus`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ending {
    /// Left running, so no count of CLOSED executions may report it.
    Open,
    /// Closed by `TerminateWorkflowExecution`.
    Terminated,
    /// Closed by a `FailWorkflowExecution` decision.
    Failed,
}

impl Ending {
    /// The `CloseStatus` the stored record carries, or `None` while the run is OPEN.
    fn close_status(self) -> Option<&'static str> {
        match self {
            Ending::Open => None,
            Ending::Terminated => Some("TERMINATED"),
            Ending::Failed => Some("FAILED"),
        }
    }
}

/// One run this suite seeds.
#[derive(Debug)]
struct SeededRun {
    workflow_id: &'static str,
    workflow_type: (&'static str, &'static str),
    tags: &'static [&'static str],
    ending: Ending,
}

/// The runs every case counts over: two type names with two versions of one of them, tag
/// lists of size 0, 1 and 2 with one tag shared and one held only by a failed run, two
/// different close statuses, and one run left open.
const SEEDED: &[SeededRun] = &[
    SeededRun {
        workflow_id: "wf-orders-a",
        workflow_type: ("orders", "1.0"),
        tags: &["shared", "red"],
        ending: Ending::Terminated,
    },
    SeededRun {
        workflow_id: "wf-orders-b",
        workflow_type: ("orders", "2.0"),
        tags: &["shared"],
        ending: Ending::Terminated,
    },
    SeededRun {
        workflow_id: "wf-reports",
        workflow_type: ("reports", "1.0"),
        tags: &[],
        ending: Ending::Terminated,
    },
    SeededRun {
        workflow_id: "wf-open",
        workflow_type: ("orders", "1.0"),
        tags: &["shared"],
        ending: Ending::Open,
    },
    SeededRun {
        workflow_id: "wf-failed",
        workflow_type: ("orders", "1.0"),
        tags: &["red", "failing"],
        ending: Ending::Failed,
    },
];

/// The seeded run left running.
const OPEN_RUN: &str = "wf-open";

/// The two time filters a closed-execution request may name, exactly one of which it must.
const TIME_FILTERS: [&str; 2] = ["startTimeFilter", "closeTimeFilter"];

/// The one optional, mutually exclusive filter a row carries.
#[derive(Debug)]
enum Filter {
    /// No optional filter at all: every closed run in the window counts.
    None,
    Execution(&'static str),
    /// A type name, and a version only when the row pins one.
    Type(&'static str, Option<&'static str>),
    Tag(&'static str),
    CloseStatus(&'static str),
}

impl Filter {
    /// The request members this filter contributes.
    fn members(&self) -> Value {
        match self {
            Filter::None => json!({}),
            Filter::Execution(workflow_id) => json!({
                "executionFilter": { "workflowId": workflow_id },
            }),
            Filter::Type(name, None) => json!({ "typeFilter": { "name": name } }),
            Filter::Type(name, Some(version)) => json!({
                "typeFilter": { "name": name, "version": version },
            }),
            Filter::Tag(tag) => json!({ "tagFilter": { "tag": tag } }),
            Filter::CloseStatus(status) => json!({ "closeStatusFilter": { "status": status } }),
        }
    }

    /// The rule, applied by the TEST to one seeded run: this is the oracle the handler's
    /// answer is checked against.
    fn matches(&self, run: &SeededRun) -> bool {
        match self {
            Filter::None => true,
            Filter::Execution(workflow_id) => run.workflow_id == *workflow_id,
            Filter::Type(name, version) => {
                run.workflow_type.0 == *name
                    && version.is_none_or(|version| run.workflow_type.1 == version)
            }
            Filter::Tag(tag) => run.tags.contains(tag),
            Filter::CloseStatus(status) => run.ending.close_status() == Some(*status),
        }
    }

    /// How many seeded runs this filter counts: the CLOSED ones it matches.
    fn expected_count(&self) -> i64 {
        SEEDED
            .iter()
            .filter(|run| run.ending.close_status().is_some() && self.matches(run))
            .count() as i64
    }
}

/// Every filter row, with one per entry of the model's `CloseStatus` enum — the catalog
/// `CLOSE_STATUS_VALUES` mirrors, from `smithy_query(query="shape", shape="CloseStatus")`
/// — so every documented status is exercised and not only the two the seeded runs reach.
fn filter_rows() -> Vec<Filter> {
    let mut rows = vec![
        Filter::None,
        // Every seeded workflowId, open and closed, plus one that was never started.
        Filter::Execution("wf-orders-a"),
        Filter::Execution("wf-orders-b"),
        Filter::Execution("wf-reports"),
        Filter::Execution("wf-failed"),
        Filter::Execution(OPEN_RUN),
        Filter::Execution("wf-never-started"),
        // A name shared by two versions, with and without a version pinned, plus a
        // version and a name no run carries. `WorkflowTypeFilter.version` is optional, so
        // a name-only filter keeps every version of that name.
        Filter::Type("orders", None),
        Filter::Type("orders", Some("1.0")),
        Filter::Type("orders", Some("2.0")),
        Filter::Type("orders", Some("9.9")),
        Filter::Type("reports", None),
        Filter::Type("reports", Some("1.0")),
        Filter::Type("invoices", None),
        // A tag two closed runs share, a tag only the failed run carries beside another,
        // a tag only the open run would match, and a tag nothing carries.
        Filter::Tag("shared"),
        Filter::Tag("red"),
        Filter::Tag("failing"),
        Filter::Tag("green"),
    ];
    for status in CLOSE_STATUS_VALUES {
        rows.push(Filter::CloseStatus(status));
    }
    rows
}

/// A closed-execution request over `domain` on `time_filter`, with the widest window that
/// filter can express and `filter`'s members folded in.
fn request(domain: &str, time_filter: &str, filter: &Value) -> Value {
    let mut body = json!({ "domain": domain, time_filter: { "oldestDate": EPOCH_SECONDS } });
    merge(&mut body, filter.clone());
    body
}

fn count_of(case: &str, body: &Value) -> i64 {
    body.get("count")
        .and_then(Value::as_i64)
        .unwrap_or_else(|| panic!("case {case:?}: expected a count member in {body:?}"))
}

/// How many executions a listing reported for the same request.
fn listed(case: &str, body: &Value) -> i64 {
    body.pointer("/executionInfos")
        .and_then(Value::as_array)
        .map(|infos| infos.len() as i64)
        .unwrap_or_else(|| panic!("case {case:?}: expected executionInfos in {body:?}"))
}

fn number_at(case: &str, body: &Value, pointer: &str) -> f64 {
    body.pointer(pointer)
        .and_then(Value::as_f64)
        .unwrap_or_else(|| panic!("case {case:?}: expected a number at {pointer} of {body:?}"))
}

/// Register `(name, version)` in `domain` with every default a start could need.
async fn register_type(emulator: &Emulator, case: &str, domain: &str, name: &str, version: &str) {
    let mut body = json!({ "domain": domain, "name": name, "version": version });
    merge(&mut body, full_defaults(TASK_LIST, CHILD_POLICY));
    emulator.ok(case, "RegisterWorkflowType", &body).await;
}

/// Close one run as FAILED, through the decision its own worker answers with.
async fn fail_run(emulator: &Emulator, case: &str, domain: &str, workflow_id: &str) {
    let task = emulator
        .ok(
            case,
            "PollForDecisionTask",
            &json!({ "domain": domain, "taskList": { "name": FAILING_TASK_LIST } }),
        )
        .await;
    let token = string_at(&task, "/taskToken");
    assert!(
        !token.is_empty(),
        "case {case:?}: expected a decision task waiting on {FAILING_TASK_LIST:?}, got {task:?}"
    );
    let polled = string_at(&task, "/workflowExecution/workflowId");
    assert_eq!(
        polled, workflow_id,
        "case {case:?}: expected the decision task of {workflow_id:?}, got {task:?}"
    );
    emulator
        .ok(
            case,
            "RespondDecisionTaskCompleted",
            &json!({
                "taskToken": token,
                "decisions": [{
                    "decisionType": "FailWorkflowExecution",
                    "failWorkflowExecutionDecisionAttributes": {
                        "reason": "upstream unavailable",
                        "details": "retried 5 times",
                    },
                }],
            }),
        )
        .await;
}

/// The domain every case counts over: three workflow types and the runs of [`SEEDED`],
/// each closed the way its row says. Returns `workflowId -> runId` for all of them.
///
/// The runs are closed in the REVERSE of the order they were started in, so this domain's
/// close ordering is not its start ordering and a window on one instant is not a window
/// on the other.
async fn seed(emulator: &Emulator, domain: &str) -> BTreeMap<String, String> {
    seeded(
        emulator,
        domain,
        domain,
        ("orders", "1.0"),
        full_defaults(TASK_LIST, CHILD_POLICY),
    )
    .await;
    register_type(emulator, domain, domain, "orders", "2.0").await;
    register_type(emulator, domain, domain, "reports", "1.0").await;

    let mut run_ids = BTreeMap::new();
    for run in SEEDED {
        let mut body = json!({
            "domain": domain,
            "workflowId": run.workflow_id,
            "workflowType": { "name": run.workflow_type.0, "version": run.workflow_type.1 },
        });
        if !run.tags.is_empty() {
            merge(&mut body, json!({ "tagList": run.tags }));
        }
        if run.ending == Ending::Failed {
            merge(&mut body, json!({ "taskList": { "name": FAILING_TASK_LIST } }));
        }
        let started = emulator.ok(domain, "StartWorkflowExecution", &body).await;
        run_ids.insert(run.workflow_id.to_string(), string_at(&started, "/runId"));
    }
    for run in SEEDED.iter().rev() {
        match run.ending {
            Ending::Open => {}
            Ending::Terminated => {
                emulator
                    .ok(
                        domain,
                        "TerminateWorkflowExecution",
                        &json!({ "domain": domain, "workflowId": run.workflow_id }),
                    )
                    .await;
            }
            Ending::Failed => fail_run(emulator, domain, domain, run.workflow_id).await,
        }
    }
    run_ids
}

#[tokio::test]
async fn the_count_is_the_number_of_closed_runs_the_same_filters_select() {
    let domain = "counts";
    let emulator = Emulator::new();
    let _ = seed(&emulator, domain).await;

    for row in filter_rows() {
        for time_filter in TIME_FILTERS {
            let case = format!("{row:?} via {time_filter}");
            let body = request(domain, time_filter, &row.members());
            let counted = emulator
                .ok(&case, "CountClosedWorkflowExecutions", &body)
                .await;
            let actual = count_of(&case, &counted);
            assert_eq!(
                actual,
                row.expected_count(),
                "case {case:?}: expected the number of closed seeded runs the filter \
                 matches, got {actual} in {counted:?}"
            );
            assert_eq!(
                counted.get("truncated").and_then(Value::as_bool),
                Some(false),
                "case {case:?}: the store holds far fewer runs than this API truncates at, \
                 so truncated must be false, got {counted:?}"
            );

            // The count is the SIZE of the listing the same request selects: both read the
            // one stored set, so they cannot disagree.
            let listing = emulator
                .ok(&case, "ListClosedWorkflowExecutions", &body)
                .await;
            let reported = listed(&case, &listing);
            assert_eq!(
                actual, reported,
                "case {case:?}: expected the count to equal the {reported} execution(s) \
                 the listing reports, got {actual} in {counted:?}"
            );
        }
    }
}

#[tokio::test]
async fn the_time_window_bounds_which_closed_runs_are_counted() {
    let domain = "window";
    let emulator = Emulator::new();
    let run_ids = seed(&emulator, domain).await;
    let workflow_id = "wf-orders-a";
    let run_id = run_ids
        .get(workflow_id)
        .unwrap_or_else(|| panic!("the seeded run {workflow_id:?} has a runId"));

    // The two stored instants of one closed run, as the service itself reports them.
    let described = emulator
        .ok(
            domain,
            "DescribeWorkflowExecution",
            &json!({
                "domain": domain,
                "execution": { "workflowId": workflow_id, "runId": run_id },
            }),
        )
        .await;

    // Rows: a window that opens after the instant, one that opens before it, one that
    // closes before it, one that closes after it, and one wholly in the past — read for
    // BOTH instants a closed-execution request may select on.
    for (time_filter, pointer) in [
        ("startTimeFilter", "/executionInfo/startTimestamp"),
        ("closeTimeFilter", "/executionInfo/closeTimestamp"),
    ] {
        let at = number_at(time_filter, &described, pointer);
        let rows: [(&str, Value, i64); 5] = [
            ("opens after the instant", json!({ "oldestDate": at + WINDOW_SLACK_SECONDS }), 0),
            ("opens before the instant", json!({ "oldestDate": at - WINDOW_SLACK_SECONDS }), 1),
            (
                "closes before the instant",
                json!({ "oldestDate": EPOCH_SECONDS, "latestDate": at - WINDOW_SLACK_SECONDS }),
                0,
            ),
            (
                "closes after the instant",
                json!({ "oldestDate": EPOCH_SECONDS, "latestDate": at + WINDOW_SLACK_SECONDS }),
                1,
            ),
            (
                "wholly in the past",
                json!({ "oldestDate": EPOCH_SECONDS, "latestDate": 1_000 }),
                0,
            ),
        ];
        for (row, window, expected) in &rows {
            let case = format!("{row} of {time_filter}");
            let body = json!({
                "domain": domain,
                time_filter: window,
                "executionFilter": { "workflowId": workflow_id },
            });
            let counted = emulator
                .ok(&case, "CountClosedWorkflowExecutions", &body)
                .await;
            let actual = count_of(&case, &counted);
            assert_eq!(
                actual, *expected,
                "case {case:?}: expected {expected} for the window {window:?}, got {actual} \
                 in {counted:?}"
            );
        }
    }
}

#[tokio::test]
async fn exactly_one_time_filter_is_required() {
    let domain = "time-filters";
    let emulator = Emulator::new();
    let _ = seed(&emulator, domain).await;

    let window = json!({ "oldestDate": EPOCH_SECONDS });
    let rows: [(&str, Value); 2] = [
        ("neither time filter", json!({ "domain": domain })),
        (
            "both time filters",
            json!({
                "domain": domain,
                "startTimeFilter": window,
                "closeTimeFilter": window,
            }),
        ),
    ];
    for (case, body) in &rows {
        emulator
            .refused(
                case,
                "CountClosedWorkflowExecutions",
                body,
                "ValidationException",
            )
            .await;
    }

    // Each of them ALONE is accepted, so the refusal is about the combination.
    for time_filter in TIME_FILTERS {
        let body = request(domain, time_filter, &json!({}));
        emulator
            .ok(time_filter, "CountClosedWorkflowExecutions", &body)
            .await;
    }
}

#[tokio::test]
async fn two_of_the_mutually_exclusive_filters_is_a_bad_request() {
    let domain = "exclusive";
    let emulator = Emulator::new();
    let _ = seed(&emulator, domain).await;

    let close_status = json!({ "closeStatusFilter": { "status": "TERMINATED" } });
    let execution = json!({ "executionFilter": { "workflowId": "wf-orders-a" } });
    let kind = json!({ "typeFilter": { "name": "orders" } });
    let tag = json!({ "tagFilter": { "tag": "shared" } });

    // Every pair, and all four at once.
    let rows: [(&str, Vec<&Value>); 7] = [
        ("closeStatus+execution", vec![&close_status, &execution]),
        ("closeStatus+type", vec![&close_status, &kind]),
        ("closeStatus+tag", vec![&close_status, &tag]),
        ("execution+type", vec![&execution, &kind]),
        ("execution+tag", vec![&execution, &tag]),
        ("type+tag", vec![&kind, &tag]),
        ("all four", vec![&close_status, &execution, &kind, &tag]),
    ];
    for (case, filters) in &rows {
        let mut combined = json!({});
        for filter in filters {
            merge(&mut combined, (*filter).clone());
        }
        let body = request(domain, TIME_FILTERS[0], &combined);
        emulator
            .refused(
                case,
                "CountClosedWorkflowExecutions",
                &body,
                "ValidationException",
            )
            .await;
    }

    // Each of them ALONE is accepted, so the refusal is about the combination.
    for (case, filter) in [
        ("closeStatus", &close_status),
        ("execution", &execution),
        ("type", &kind),
        ("tag", &tag),
    ] {
        let body = request(domain, TIME_FILTERS[0], filter);
        emulator
            .ok(case, "CountClosedWorkflowExecutions", &body)
            .await;
    }
}

#[tokio::test]
async fn a_domain_the_store_does_not_hold_counts_zero_without_creating_it() {
    let known = "known";
    let emulator = Emulator::new();
    let _ = seed(&emulator, known).await;

    // Rows: a name never registered, one differing from a registered domain only in case,
    // one differing by a suffix, and a registered domain holding no runs. None of them
    // holds a matching closed run, so all of them count zero.
    for domain in ["never-registered", "KNOWN", "known-2", "empty"] {
        if domain == "empty" {
            emulator
                .ok(
                    domain,
                    "RegisterDomain",
                    &json!({ "name": domain, "workflowExecutionRetentionPeriodInDays": "1" }),
                )
                .await;
        }
        for time_filter in TIME_FILTERS {
            let case = format!("{domain} via {time_filter}");
            let body = request(domain, time_filter, &json!({}));
            let counted = emulator
                .ok(&case, "CountClosedWorkflowExecutions", &body)
                .await;
            assert_eq!(
                count_of(&case, &counted),
                0,
                "case {case:?}: a domain holding no closed run must count zero, got \
                 {counted:?}"
            );
        }
    }

    // Counting is a pure read: the unregistered names it answered for were NOT created,
    // so an operation that does address the resource still refuses them.
    for domain in ["never-registered", "KNOWN", "known-2"] {
        emulator
            .refused(
                domain,
                "DescribeDomain",
                &json!({ "name": domain }),
                "UnknownResourceFault",
            )
            .await;
        emulator
            .refused(
                domain,
                "StartWorkflowExecution",
                &json!({
                    "domain": domain,
                    "workflowId": "wf-1",
                    "workflowType": { "name": "orders", "version": "1.0" },
                }),
                "UnknownResourceFault",
            )
            .await;
    }

    // And the seeded domain's own count is unaffected by any of that.
    let body = request(known, TIME_FILTERS[0], &json!({}));
    let counted = emulator
        .ok(known, "CountClosedWorkflowExecutions", &body)
        .await;
    assert_eq!(
        count_of(known, &counted),
        Filter::None.expected_count(),
        "case {known:?}: the seeded domain still counts its closed runs, got {counted:?}"
    );
}

#[tokio::test]
async fn counting_changes_nothing_a_later_caller_sees() {
    let domain = "pure-read";
    let emulator = Emulator::new();
    let run_ids = seed(&emulator, domain).await;

    let mut first = Vec::new();
    for row in filter_rows() {
        let case = format!("{row:?}");
        let body = request(domain, TIME_FILTERS[0], &row.members());
        let counted = emulator
            .ok(&case, "CountClosedWorkflowExecutions", &body)
            .await;
        let count = count_of(&case, &counted);
        first.push((case, body, count));
    }
    for (case, body, expected) in &first {
        let counted = emulator
            .ok(case, "CountClosedWorkflowExecutions", body)
            .await;
        let actual = count_of(case, &counted);
        assert_eq!(
            actual, *expected,
            "case {case:?}: counting twice must answer the same, got {actual} in {counted:?}"
        );
    }

    // Every run keeps the status and the close status it had before all that counting.
    for run in SEEDED {
        let run_id = run_ids
            .get(run.workflow_id)
            .unwrap_or_else(|| panic!("the seeded run {:?} has a runId", run.workflow_id));
        let described = emulator
            .ok(
                run.workflow_id,
                "DescribeWorkflowExecution",
                &json!({
                    "domain": domain,
                    "execution": { "workflowId": run.workflow_id, "runId": run_id },
                }),
            )
            .await;
        let expected_status = if run.ending == Ending::Open {
            "OPEN"
        } else {
            "CLOSED"
        };
        assert_eq!(
            string_at(&described, "/executionInfo/executionStatus"),
            expected_status,
            "case {:?}: counting must not move a run's status, got {described:?}",
            run.workflow_id
        );
        assert_eq!(
            described
                .pointer("/executionInfo/closeStatus")
                .and_then(Value::as_str),
            run.ending.close_status(),
            "case {:?}: counting must not change a run's close status, got {described:?}",
            run.workflow_id
        );
    }
}
