// SPDX-License-Identifier: CC0-1.0

//! `GetWorkflowRuns` when there is no run to report.
//!
//! RULE: a paginated read of the children of ONE resource answers 200 with the list member
//! present — empty when the resource the store DOES hold has no child to report — and the
//! operation's modelled not-found error names only the resource the request addressed, so
//! "nothing has happened yet" arrives as an empty page and never as an exception.
//!
//! For `GetWorkflowRuns` the list is `Runs` and the modelled miss is
//! `EntityNotFoundException` at HTTP 400, reserved for a `Name` no workflow of this account
//! carries (`smithy_query(query="operation", operation="GetWorkflowRuns")`) — so a workflow
//! that is missing and a workflow that is merely idle stay distinguishable, exactly as they
//! do for this service's sibling run listings (`GetJobRuns`, `GetBlueprintRuns`), which
//! report a history with nothing in it the same way.
//!
//! Every call goes over the wire through the shared [`crate::wire`] harness, so what is
//! asserted is HTTP behaviour and not a direct call into a handler.
//!
//! The rows differ along what the rule generalises over: how many runs the workflow holds
//! (none, one, several), whether it even has an entry point a run could be started through,
//! the page size asked for (including both published bounds of `MaxResults`), whether the
//! reader asked for the workflow graph, and whether the name is one the store holds at all.

use serde_json::{json, Value};
use service_com_amazonaws_glue_awsglue::state::messages::WORKFLOW_NOT_FOUND;
use smithy_server_runtime::MultiServiceRouter;

use crate::job_runs::emulator_with_engine;
use crate::wire::{call, error_code, error_message, ok};
use crate::workflow_run_listing::given_workflow_with_runs;

/// What a row expects of the read: a page of that many runs, or the modelled miss of the
/// workflow the request named.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Expect {
    /// HTTP 200 whose `Runs` holds exactly this many runs — zero included.
    Served(usize),
    /// HTTP 400 with the operation's modelled `EntityNotFoundException`: the WORKFLOW is
    /// absent, which is the only entity this read can miss.
    WorkflowMissing,
}

/// Read the run history of `workflow` with whatever extra members `extra` carries.
async fn read_history(
    router: &MultiServiceRouter,
    workflow: &str,
    extra: &Value,
) -> (u16, Value) {
    let mut request = json!({ "Name": workflow });
    if let Some(members) = extra.as_object() {
        for (member, value) in members {
            request[member] = value.clone();
        }
    }
    call(router, "GetWorkflowRuns", &request).await
}

/// Assert one read against what the rule expects of it.
fn assert_read(case: &str, expected: Expect, status: u16, body: &Value) {
    match expected {
        Expect::Served(count) => {
            assert_eq!(
                status, 200,
                "case {case:?}: expected 200, got {status} with {body}"
            );
            let runs = body
                .get("Runs")
                .and_then(Value::as_array)
                .unwrap_or_else(|| {
                    panic!("case {case:?}: an answered page carries Runs as a list, got {body}")
                });
            assert_eq!(
                runs.len(),
                count,
                "case {case:?}: expected {count} run(s) on the page, got {body}"
            );
            if count == 0 {
                assert!(
                    body.get("NextToken").is_none_or(Value::is_null),
                    "case {case:?}: a page with nothing on it carries no token, got {body}"
                );
            }
        }
        Expect::WorkflowMissing => {
            assert_eq!(
                status, 400,
                "case {case:?}: a name no workflow carries is refused, got {status} with {body}"
            );
            assert!(
                error_code(body).ends_with("EntityNotFoundException"),
                "case {case:?}: expected an EntityNotFoundException, got {body}"
            );
            assert_eq!(
                error_message(body),
                WORKFLOW_NOT_FOUND,
                "case {case:?}: expected the wording the workflow surface states a miss in, \
                 got {body}"
            );
            assert!(
                body.get("Runs").is_none(),
                "case {case:?}: a refusal reports no runs at all, got {body}"
            );
        }
    }
}

#[tokio::test]
async fn a_history_with_nothing_in_it_is_an_empty_page_and_only_a_missing_workflow_is_refused() {
    // (case, the start instant of each run the workflow holds, whether it has an entry
    //  point a run can be started through, the extra request members, what the rule expects)
    let rows: Vec<(&str, &[u64], bool, Value, Expect)> = vec![
        (
            "a workflow with no entry point, so no run was ever possible",
            &[],
            false,
            json!({}),
            Expect::Served(0),
        ),
        (
            "a workflow with an entry point that has never run",
            &[],
            true,
            json!({}),
            Expect::Served(0),
        ),
        (
            // The published lower bound of `MaxResults` (`PageSize`, range 1..1000).
            "never run, with the smallest page the model accepts",
            &[],
            true,
            json!({ "MaxResults": 1 }),
            Expect::Served(0),
        ),
        (
            // The published upper bound.
            "never run, with the largest page the model accepts",
            &[],
            true,
            json!({ "MaxResults": 1000 }),
            Expect::Served(0),
        ),
        (
            "never run, with the graph asked for",
            &[],
            true,
            json!({ "IncludeGraph": true }),
            Expect::Served(0),
        ),
        ("one run", &[10], true, json!({}), Expect::Served(1)),
        (
            "one run, with the graph asked for",
            &[10],
            true,
            json!({ "IncludeGraph": true }),
            Expect::Served(1),
        ),
        (
            "four runs",
            &[40, 10, 30, 20],
            true,
            json!({}),
            Expect::Served(4),
        ),
        (
            "four runs, a page smaller than the history",
            &[40, 10, 30, 20],
            true,
            json!({ "MaxResults": 3 }),
            Expect::Served(3),
        ),
    ];

    for (case, offsets, entry_point, extra, expected) in &rows {
        let (router, engine) = emulator_with_engine();
        let name = "history-workflow";
        if *entry_point {
            given_workflow_with_runs(&router, &engine, name, offsets).await;
        } else {
            ok(&router, "CreateWorkflow", &json!({ "Name": name })).await;
        }

        let (status, body) = read_history(&router, name, extra).await;
        assert_read(case, *expected, status, &body);

        // The same read of a name no workflow carries is the modelled miss, so an empty page
        // above is about the HISTORY and the refusal is about the workflow.
        let (absent_status, absent) = read_history(&router, "no-such-workflow", extra).await;
        assert_read(
            &format!("{case}, asked of a name no workflow carries"),
            Expect::WorkflowMissing,
            absent_status,
            &absent,
        );
    }
}

#[tokio::test]
async fn the_empty_page_is_stable_and_fills_once_a_run_exists() {
    let (router, engine) = emulator_with_engine();
    let name = "settling-history-workflow";
    given_workflow_with_runs(&router, &engine, name, &[]).await;

    // Reading a history that holds nothing changes nothing: the same empty page, twice.
    let (first_status, first) = read_history(&router, name, &json!({})).await;
    assert_read("before any run", Expect::Served(0), first_status, &first);
    let (second_status, second) = read_history(&router, name, &json!({})).await;
    assert_read(
        "read again before any run",
        Expect::Served(0),
        second_status,
        &second,
    );
    assert_eq!(
        first, second,
        "case \"read twice before any run\": two empty pages must agree, got {first} and \
         {second}"
    );

    // The empty page is about the run history, not about the workflow: the workflow itself
    // is still readable, and still names the trigger attached to it.
    let read_back = ok(&router, "GetWorkflow", &json!({ "Name": name })).await;
    assert_eq!(
        read_back["Workflow"]["Name"].as_str(),
        Some(name),
        "case \"the workflow behind the empty history\": GetWorkflow must still report it, got \
         {read_back}"
    );

    // Once a run exists the same read reports exactly that run — the round trip through this
    // operation's own reader.
    let started = ok(&router, "StartWorkflowRun", &json!({ "Name": name })).await;
    let run_id = started["RunId"]
        .as_str()
        .unwrap_or_else(|| panic!("StartWorkflowRun must answer a RunId, got {started}"))
        .to_string();
    let (status, page) = read_history(&router, name, &json!({})).await;
    assert_read("after one run was started", Expect::Served(1), status, &page);
    assert_eq!(
        page["Runs"][0]["WorkflowRunId"].as_str(),
        Some(run_id.as_str()),
        "case \"after one run was started\": expected the run just started, got {page}"
    );
    assert!(
        page.get("NextToken").is_none(),
        "case \"after one run was started\": a page that reached the end carries no token, got \
         {page}"
    );
}
