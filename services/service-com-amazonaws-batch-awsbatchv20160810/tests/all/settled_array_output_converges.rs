// SPDX-License-Identifier: CC0-1.0

//! What an array job has PRODUCED once it is terminal, and what a reader of it may rely on.
//!
//! The RULE under test: **once every child of an array job has reached a terminal `JobStatus`, what
//! the array produced is COMPLETE and FINAL — the log group its containers delivered to holds
//! exactly one stream per child, each holding exactly the lines that child's own container printed,
//! and reading any of it again answers the same thing: the same streams, the same events, the same
//! child statuses, instants and `arrayProperties`.** Nothing of a settled array is written after it
//! settled, and no `DescribeJobs`, `ListJobs`, `DescribeLogStreams` or `GetLogEvents` of it writes
//! anything either, because a reporting read materialises only what the clock had already made due.
//!
//! Why that is a RULE and not an implementation detail: CloudWatch Logs publishes no "this stream is
//! complete" signal, so a client that has to assert a line is ABSENT has only one observable standing
//! in for one — it reads the whole group repeatedly and goes on once the view it reads stops
//! changing. Such a client CONVERGES only if a settled array's output really is final; an emulator
//! that kept appending to a stream, re-opened a stream on every read, or let a read move a job's
//! status would leave that client waiting for a view that never settles, however correct a single
//! read of it looked.
//!
//! The members the view is read through, and the facts asserted about it:
//! `ArrayPropertiesDetail$statusSummary` is "a summary of the number of array job children in each
//! available job status … returned for parent array jobs", `$index` is "the job index within the
//! array that's associated with this job … returned for array job children",
//! `ContainerDetail$logStreamName` is "the name of the Amazon CloudWatch Logs log stream that's
//! associated with the container", `ContainerDetail$exitCode` is "the exit code returned upon
//! completion", and `ListJobs$arrayJobId`: "specifying an array job ID with this parameter lists all
//! child jobs from within the specified array" — enumerated here across EVERY `JobStatus`, because
//! `ListJobs$jobStatus` documents that "if you don't specify a status, only RUNNING jobs are
//! returned" and a settled array's children are in none of the live statuses.
//!
//! Sources: `smithy_query(query="shape",shape="ArrayProperties,ArrayPropertiesDetail")`,
//! `smithy_query(query="shape",shape="ContainerDetail")`,
//! `smithy_query(query="shape",shape="JobStatus")`,
//! `smithy_query(query="doc",shape="ListJobsRequest",member="jobStatus")` and
//! `member="arrayJobId"`, and `smithy_query(query="doc",shape="SubmitJob",member="dependsOn")` for
//! the `SEQUENTIAL` form the first row submits.
//!
//! The rows differ along what the rule generalises over: the array's SIZE, whether the submit orders
//! the children with a `SEQUENTIAL` dependency at all, and the shape of the program each child runs
//! (one that states a wait of its own and writes two lines, one that writes a single line and ends at
//! once) — so the convergence asserted here is a property of a SETTLED array and not of one
//! particular array form.
//!
//! The estate every row runs on — the network, the execution role, the Fargate compute environment
//! and the queue — is [`crate::sequential_array_children_run_in_index_order::fixture`]'s, so the two
//! suites assert their rules against ONE reading of that estate rather than two copies of it. That
//! suite owns what SERIALISES the children (a `SEQUENTIAL` entry rather than the capacity, against a
//! contrast row that names no dependency) and the ordering of their `startedAt`/`stoppedAt` windows;
//! this one owns the finality of the result. The ordering of the delivered LINES is asserted here
//! too, but as the same fact read out of the view whose stability was just established — which is
//! where a convergence-gated client reads it.
//!
//! Nothing here asserts on elapsed time and nothing sleeps outside a poll loop: every wait looks
//! again for the CONDITION under a generous deadline, and the stability assertions are made by
//! reading the same view several times back to back and comparing the reads with each other.

use std::collections::BTreeMap;
use std::time::Instant;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::fargate_job_execution_role_and_task_tags::{batch, SUCCEEDED};
use crate::sequential_array_children_run_in_index_order::{
    container, fixture, logs, until_terminal, INDEX_VARIABLE, POLL_INTERVAL, SEQUENTIAL,
    SETTLES_WITHIN,
};

/// Every name this suite creates begins with this, so nothing of it collides with another suite's
/// resources.
const PREFIX: &str = "settledarray";

/// Every modelled `JobStatus`, which is how the children of a settled array are enumerated:
/// `ListJobs` narrows to `RUNNING` when the request names no status, so each one is asked for.
/// Source: `smithy_query(query="shape",shape="JobStatus")`.
const JOB_STATUSES: &[&str] = &[
    "SUBMITTED",
    "PENDING",
    "RUNNABLE",
    "STARTING",
    "RUNNING",
    "SUCCEEDED",
    "FAILED",
];

/// How many times a view is read back to back to assert it is the same view each time.
///
/// More than two, so a reader that answered one stale copy and then changed is caught as well as one
/// that changes on every read — the shape a convergence-gated client watches for.
const REPEATED_READS: usize = 3;

/// What one row submits, and what its children must then have produced.
struct Row {
    case: &'static str,
    /// `ArrayProperties$size` — how many children the submit spawns.
    size: i32,
    /// Whether the submit orders the children with a `SEQUENTIAL` entry.
    ordered: bool,
    /// The program every child runs, as the `sh -c` text of its container's command.
    program: &'static str,
}

const ROWS: &[Row] = &[
    Row {
        case: "three children ordered by a SEQUENTIAL entry, each stating a wait of its own",
        size: 3,
        ordered: true,
        program: "echo BEGIN=$AWS_BATCH_JOB_ARRAY_INDEX; sleep 15; \
                  echo END=$AWS_BATCH_JOB_ARRAY_INDEX",
    },
    Row {
        case: "two children of an array that orders them with nothing, each ending at once",
        size: 2,
        ordered: false,
        program: "echo ONLY=$AWS_BATCH_JOB_ARRAY_INDEX",
    },
];

/// The lines child `index` of `row` prints, in order.
fn expected_lines(row: &Row, index: i32) -> Vec<String> {
    if row.program.contains("BEGIN=") {
        vec![format!("BEGIN={index}"), format!("END={index}")]
    } else {
        vec![format!("ONLY={index}")]
    }
}

/// The log group this row's children deliver to: one per row, so "the group holds exactly these
/// streams" is a statement about this row's own children.
fn log_group(row_index: usize) -> String {
    format!("/emulator/batch/{PREFIX}-{row_index}")
}

/// The `JobDetail`s `DescribeJobs` reports for `ids`, keyed by job id — ONE call, so every value is
/// from one instant of the store.
async fn described(router: &MultiServiceRouter, ids: &[String]) -> BTreeMap<String, Value> {
    let body = batch(router, "/v1/describejobs", json!({"jobs": ids})).await;
    body["jobs"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .map(|detail| {
            let id = detail["jobId"].as_str().unwrap_or_default().to_string();
            (id, detail)
        })
        .collect()
}

/// The ids `ListJobs` enumerates for the array `parent_id`, across EVERY `JobStatus`, sorted — the
/// enumeration a reader of a settled array has to make, because the listing narrows to `RUNNING`
/// when no status is named.
async fn listed_children(router: &MultiServiceRouter, parent_id: &str) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for status in JOB_STATUSES {
        let body = batch(
            router,
            "/v1/listjobs",
            json!({"arrayJobId": parent_id, "jobStatus": status}),
        )
        .await;
        ids.extend(
            body["jobSummaryList"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .iter()
                .filter_map(|summary| summary["jobId"].as_str().map(str::to_string)),
        );
    }
    ids.sort_unstable();
    ids
}

/// The whole view of `group`: every stream it holds, each with the events that stream holds, as
/// (timestamp, message) pairs oldest first.
///
/// Read exactly as a convergence-gated client reads it — the group's streams enumerated, then each
/// stream's events paginated to the end — so what this suite compares across reads is what such a
/// client compares.
async fn group_view(
    router: &MultiServiceRouter,
    group: &str,
) -> BTreeMap<String, Vec<(i64, String)>> {
    let listed = logs(router, "DescribeLogStreams", json!({"logGroupName": group})).await;
    let names: Vec<String> = listed["logStreams"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|stream| stream["logStreamName"].as_str().map(str::to_string))
        .collect();
    let mut view: BTreeMap<String, Vec<(i64, String)>> = BTreeMap::new();
    for name in names {
        let mut events: Vec<(i64, String)> = Vec::new();
        let mut token: Option<String> = None;
        // "The returned tokens are never null": a page that served the end of the stream hands back
        // the token it was called with, which is how the walk ends.
        loop {
            let mut request = json!({
                "logGroupName": group,
                "logStreamName": &name,
                "startFromHead": true,
            });
            if let Some(token) = token.as_ref() {
                request["nextToken"] = json!(token);
            }
            let body = logs(router, "GetLogEvents", request).await;
            let page: Vec<(i64, String)> = body["events"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .iter()
                .filter_map(|event| {
                    Some((
                        event["timestamp"].as_i64()?,
                        event["message"].as_str()?.trim().to_string(),
                    ))
                })
                .collect();
            events.extend(page);
            let next = body["nextForwardToken"].as_str().map(str::to_string);
            if next.is_none() || next == token {
                break;
            }
            token = next;
        }
        view.insert(name, events);
    }
    view
}

/// Look again until `group`'s view holds `wanted` events in total, and answer it: the driver
/// delivers a line as the container writes it, which a job's own end does not wait for.
async fn until_delivered(
    router: &MultiServiceRouter,
    case: &str,
    group: &str,
    wanted: usize,
) -> BTreeMap<String, Vec<(i64, String)>> {
    let deadline = Instant::now() + SETTLES_WITHIN;
    loop {
        let view = group_view(router, group).await;
        if view.values().map(Vec::len).sum::<usize>() >= wanted {
            return view;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {wanted} event(s) in {group}, got {view:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Just the messages of a view, which is the shape a convergence gate compares.
fn messages_of(view: &BTreeMap<String, Vec<(i64, String)>>) -> BTreeMap<String, Vec<String>> {
    view.iter()
        .map(|(stream, events)| {
            (
                stream.clone(),
                events.iter().map(|(_, line)| line.clone()).collect(),
            )
        })
        .collect()
}

/// The parent's id followed by its children's, as one list for a single `DescribeJobs`.
fn parent_and_children(parent_id: &str, child_ids: &[String]) -> Vec<String> {
    let mut ids = Vec::with_capacity(child_ids.len() + 1);
    ids.push(parent_id.to_string());
    ids.extend(child_ids.iter().cloned());
    ids
}

/// RULE: a settled array job's result is COMPLETE and FINAL — one stream per child holding exactly
/// that child's own lines, the children enumerable across the statuses, and every read of any of it
/// answering the same view, so a client that waits for the view to stop changing sees it converge.
#[tokio::test]
async fn a_settled_arrays_output_is_final_under_repeated_reads() {
    let (router, queue, role) = fixture().await;

    // Every row is submitted BEFORE any is waited on, so the spans the clocks owe the rows run
    // together rather than one row after another.
    let mut submitted: Vec<String> = Vec::with_capacity(ROWS.len());
    for (row_index, row) in ROWS.iter().enumerate() {
        let group = log_group(row_index);
        logs(&router, "CreateLogGroup", json!({"logGroupName": &group})).await;
        let definition = format!("{PREFIX}-jd-{row_index}");
        batch(
            &router,
            "/v1/registerjobdefinition",
            json!({
                "jobDefinitionName": &definition,
                "type": "container",
                "platformCapabilities": ["FARGATE"],
                "containerProperties": container(row.program, &role, &group),
            }),
        )
        .await;
        let mut request = json!({
            "jobName": format!("{PREFIX}-job-{row_index}"),
            "jobQueue": &queue,
            "jobDefinition": &definition,
            "arrayProperties": {"size": row.size},
        });
        if row.ordered {
            request["dependsOn"] = json!([{"type": SEQUENTIAL}]);
        }
        let answered = batch(&router, "/v1/submitjob", request).await;
        submitted.push(
            answered["jobId"]
                .as_str()
                .unwrap_or_else(|| {
                    panic!("case {}: expected the array's jobId in {answered}", row.case)
                })
                .to_string(),
        );
    }

    for ((row_index, row), parent_id) in ROWS.iter().enumerate().zip(submitted.iter()) {
        let case = row.case;
        let group = log_group(row_index);
        let child_ids: Vec<String> = (0..row.size)
            .map(|index| format!("{parent_id}:{index}"))
            .collect();

        let parent = until_terminal(&router, case, parent_id).await;
        assert_eq!(
            parent["status"].as_str(),
            Some(SUCCEEDED),
            "case {case:?}: every child's program exits zero, so the parent settles {SUCCEEDED}, \
             got {parent}"
        );
        assert_eq!(
            parent["arrayProperties"]["statusSummary"][SUCCEEDED].as_i64(),
            Some(i64::from(row.size)),
            "case {case:?}: expected all {} children counted as {SUCCEEDED}, got {parent}",
            row.size
        );

        // The children are enumerable, each reporting its own index and the status its program
        // ended with — the view a reader of a settled array builds before it reads the output.
        let mut sorted_ids = child_ids.clone();
        sorted_ids.sort_unstable();
        assert_eq!(
            listed_children(&router, parent_id).await,
            sorted_ids,
            "case {case:?}: expected the statuses to enumerate exactly the array's children"
        );
        let children = described(&router, &child_ids).await;
        let mut streams: Vec<String> = Vec::with_capacity(child_ids.len());
        for (index, child_id) in child_ids.iter().enumerate() {
            let child_case = format!("{case}: child {index}");
            let detail = children.get(child_id).unwrap_or_else(|| {
                panic!("case {child_case}: expected a JobDetail for {child_id}")
            });
            assert_eq!(
                detail["status"].as_str(),
                Some(SUCCEEDED),
                "case {child_case}: expected the child to settle {SUCCEEDED}, got {detail}"
            );
            assert_eq!(
                detail["container"]["exitCode"].as_i64(),
                Some(0),
                "case {child_case}: expected the status its program exited with, got {detail}"
            );
            assert_eq!(
                detail["arrayProperties"]["index"].as_i64(),
                i32::try_from(index).ok().map(i64::from),
                "case {child_case}: expected the child to report its own index, got {detail}"
            );
            streams.push(
                detail["container"]["logStreamName"]
                    .as_str()
                    .unwrap_or_else(|| {
                        panic!("case {child_case}: expected the stream it wrote to, got {detail}")
                    })
                    .to_string(),
            );
        }

        // THE VIEW: exactly one stream per child, each holding exactly the lines that child's own
        // container printed with the index variable expanded to its own index.
        let wanted: BTreeMap<String, Vec<String>> = (0..row.size)
            .map(|index| (streams[index as usize].clone(), expected_lines(row, index)))
            .collect();
        let delivered = until_delivered(
            &router,
            case,
            &group,
            wanted.values().map(Vec::len).sum::<usize>(),
        )
        .await;
        assert_eq!(
            messages_of(&delivered),
            wanted,
            "case {case:?}: expected the group to hold one stream per child, each with exactly \
             the lines its own container printed with {INDEX_VARIABLE} expanded"
        );

        // STABILITY: reading all of it again answers the same thing, which is the condition a
        // client that gates on convergence waits for. The jobs are read again too, because a read
        // that moved a status or an instant would change the view a later caller sees.
        let every_id = parent_and_children(parent_id, &child_ids);
        let first_jobs = described(&router, &every_id).await;
        for read in 1..=REPEATED_READS {
            let again = group_view(&router, &group).await;
            assert_eq!(
                again, delivered,
                "case {case:?}: read {read} of a settled array's output must answer the same \
                 streams and the same events as the read before it"
            );
            let jobs_again = described(&router, &every_id).await;
            assert_eq!(
                jobs_again, first_jobs,
                "case {case:?}: read {read} of a settled array's jobs must answer the same \
                 statuses, instants and arrayProperties as the read before it"
            );
        }

        // The ORDERED row's delivered lines carry the serialisation the dependency asked for —
        // asserted here as the same fact `sequential_array_children_run_in_index_order.rs` asserts
        // of the run windows, read out of the very view whose stability was just established,
        // because that is where a convergence-gated client reads it.
        if row.ordered {
            for index in 1..row.size {
                let previous = &delivered[&streams[(index - 1) as usize]];
                let current = &delivered[&streams[index as usize]];
                let previous_end = previous
                    .last()
                    .map(|(at, _)| *at)
                    .unwrap_or_else(|| panic!("case {case:?}: child {} wrote nothing", index - 1));
                let current_begin = current
                    .first()
                    .map(|(at, _)| *at)
                    .unwrap_or_else(|| panic!("case {case:?}: child {index} wrote nothing"));
                assert!(
                    current_begin >= previous_end,
                    "case {case:?}: a {SEQUENTIAL} array runs child {index} only after the index \
                     before it ended, so its first line at {current_begin} cannot predate child \
                     {}'s last line at {previous_end}",
                    index - 1
                );
            }
        }
    }
}
