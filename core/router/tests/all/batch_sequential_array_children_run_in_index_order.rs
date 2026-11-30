// SPDX-License-Identifier: CC0-1.0

//! How a settled SEQUENTIAL array job is ENUMERATED and ACCOUNTED FOR, driven end to end across
//! Batch, Amazon ECS, Amazon VPC and CloudWatch Logs on one engine.
//!
//! The suite beside this one (`batch_sequential_array_children_run_one_at_a_time.rs`) pins what
//! the children DO: that they run one at a time in ascending index order, each with its own
//! index, exit code, stream and lines. This one pins what a client can then SEE of the settled
//! array, which that suite does not assert:
//!
//! **RULE: an array parent's children are reachable through `ListJobs$arrayJobId` — "specifying
//! an array job ID with this parameter lists all child jobs from within the specified array" —
//! for the `JobStatus` each one is in and for no other, page by page under `maxResults`
//! ("the minimum value is 1") until the service hands back no `nextToken`; each listed child
//! reports its own `ArrayPropertiesDetail$index`; the parent's
//! `ArrayPropertiesDetail$statusSummary` ("a summary of the number of array job children in each
//! available job status") accounts for EVERY modelled status, counting zero for the ones no child
//! is in; the parent itself runs no container, so it records no `AttemptDetail` of its own; and
//! the log group the children's `awslogs` driver delivers into holds exactly the streams those
//! children own and nothing else.**
//!
//! The rows differ along what the rule generalises over: the array's SIZE — and therefore how
//! many pages the one-entry-per-page listing takes and how many streams the group ends up
//! holding. Each child's program states no wait of its own: how long a container is up is the
//! other suite's subject, and nothing in the rule under test here turns on it.
//!
//! Sources: `smithy_query(query="doc",shape="ListJobsRequest",member="arrayJobId")` and
//! `member="maxResults"` for the child listing and its paging,
//! `smithy_query(query="shape",shape="ArrayPropertiesDetail")` for `index`, `size` and
//! `statusSummary`, `smithy_query(query="shape",shape="JobStatus")` for the seven statuses a
//! caller can ask for, `smithy_query(query="shape",shape="JobDetail")` for `attempts`, and
//! `smithy_query(query="doc",shape="SubmitJobRequest",member="dependsOn")` for the sequential
//! array form the submit carries.
//!
//! The harness — the four services on one engine, the network Amazon EC2 mints and the compute
//! environment and queue in front of them — is the one `batch_job_dependency_gate.rs` exports, so
//! the wiring lives in one place.

use std::time::Instant;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::batch_job_dependency_gate::{
    batch, estate, network_of, router, until_terminal, DEADLINE, IMAGE, POLL_INTERVAL, QUEUE,
    SUCCEEDED,
};
use crate::batch_sequential_array_children_run_one_at_a_time::logs;

/// The account this emulator mints its ARNs under, which the execution role below is named in.
const ACCOUNT: &str = engine::EMULATOR_ACCOUNT_ID;

/// The dependency type that orders an array's own children. Source:
/// `smithy_query(query="shape",shape="ArrayJobDependency")` — [N_TO_N, SEQUENTIAL].
const SEQUENTIAL: &str = "SEQUENTIAL";

/// Every `JobStatus` the model declares, which is what a caller that does not know where a child
/// is asks for one after another. Spelled out rather than imported, so a wrong constant in the
/// implementation cannot make this suite pass. Source:
/// `smithy_query(query="shape",shape="JobStatus")`.
const JOB_STATUSES: &[&str] = &[
    "SUBMITTED",
    "PENDING",
    "RUNNABLE",
    "STARTING",
    "RUNNING",
    "SUCCEEDED",
    "FAILED",
];

/// The log group this suite's children deliver into, created through CloudWatch Logs' own API
/// before anything is submitted, and the stream prefix the driver names.
const LOG_GROUP: &str = "/simparity/batch-sequential-array-enumeration";
const STREAM_PREFIX: &str = "shard";

/// How many entries one page of the child listing carries, so the listing really is PAGED:
/// `ListJobs$maxResults`'s documented minimum ("the minimum value is 1").
const PAGE_SIZE: i64 = 1;

/// How many pages one listing may take before this suite calls the paging broken — far more than
/// any row's children, so a token that never resolves FAILS instead of hanging.
const MAX_PAGES: usize = 32;

/// The array sizes the rows walk: the smallest array `ArrayProperties$size` admits ("the array
/// size can be between 2 and 10,000") and one above it, so the page count and the stream count
/// both differ between rows.
const SIZES: &[i64] = &[2, 3];

/// Register one row's job definition and answer its name: a FARGATE container job whose one line
/// labels the index its container read, delivered through the `awslogs` driver into [`LOG_GROUP`].
async fn register(router: &MultiServiceRouter, case: &str, index: usize) -> String {
    let name = format!("sequential-enumeration-jd-{index}");
    batch(
        router,
        case,
        "/v1/registerjobdefinition",
        &json!({
            "jobDefinitionName": &name,
            "type": "container",
            "platformCapabilities": ["FARGATE"],
            "containerProperties": {
                "image": IMAGE,
                "command": ["sh", "-c", "echo SHARD=$AWS_BATCH_JOB_ARRAY_INDEX"],
                // "For jobs that run on Fargate resources, you must provide an execution role"
                // (`ContainerProperties$executionRoleArn`).
                "executionRoleArn": format!("arn:aws:iam::{ACCOUNT}:role/batchExecutionRole"),
                "resourceRequirements": [
                    {"type": "VCPU", "value": "0.25"},
                    {"type": "MEMORY", "value": "512"},
                ],
                "networkConfiguration": {"assignPublicIp": "ENABLED"},
                "logConfiguration": {
                    "logDriver": "awslogs",
                    "options": {
                        "awslogs-group": LOG_GROUP,
                        "awslogs-stream-prefix": STREAM_PREFIX,
                    },
                },
            },
        }),
    )
    .await;
    name
}

/// Every job `ListJobs` enumerates under the array parent `parent_id` in `status`, read PAGE BY
/// PAGE with `maxResults` set, so the token the service hands back is what walks the children.
///
/// Answers each listed job's id beside the `arrayProperties.index` it reported, in page order.
async fn listed_children(
    router: &MultiServiceRouter,
    case: &str,
    parent_id: &str,
    status: &str,
) -> Vec<(String, Option<i64>)> {
    let mut found: Vec<(String, Option<i64>)> = Vec::new();
    let mut token: Option<String> = None;
    for page in 0..MAX_PAGES {
        let mut request = json!({
            "arrayJobId": parent_id,
            "jobStatus": status,
            "maxResults": PAGE_SIZE,
        });
        if let Some(token) = token.as_deref() {
            request["nextToken"] = Value::String(token.to_string());
        }
        let body = batch(router, case, "/v1/listjobs", &request).await;
        let summaries = body["jobSummaryList"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        assert!(
            i64::try_from(summaries.len()).unwrap_or(i64::MAX) <= PAGE_SIZE,
            "case {case:?}: page {page} of the {status} listing carried more than the \
             {PAGE_SIZE} entries it asked for, got {body}"
        );
        for summary in &summaries {
            let id = summary["jobId"]
                .as_str()
                .unwrap_or_else(|| {
                    panic!("case {case:?}: expected every listed job to carry its id, got {body}")
                })
                .to_string();
            found.push((id, summary["arrayProperties"]["index"].as_i64()));
        }
        match body["nextToken"].as_str() {
            Some(next) => token = Some(next.to_string()),
            None => return found,
        }
    }
    panic!(
        "case {case:?}: the {status} child listing never ran out of pages inside {MAX_PAGES}, got \
         {found:?}"
    );
}

/// Every log stream [`LOG_GROUP`] holds, sorted by name.
async fn streams_held(router: &MultiServiceRouter, case: &str) -> Vec<String> {
    let body = logs(
        router,
        case,
        "DescribeLogStreams",
        &json!({"logGroupName": LOG_GROUP}),
    )
    .await;
    let mut names: Vec<String> = body["logStreams"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|stream| stream["logStreamName"].as_str().map(str::to_string))
        .collect();
    names.sort_unstable();
    names
}

/// Look again until [`LOG_GROUP`] holds exactly `wanted`: the driver opens a stream for the task
/// it was initialised for, so this waits for the CONDITION rather than assuming one call sees
/// every creation.
async fn until_group_holds(router: &MultiServiceRouter, case: &str, wanted: &[String]) {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let held = streams_held(router, case).await;
        if held == wanted {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {LOG_GROUP} to hold exactly the children's streams \
             {wanted:?}, got {held:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// RULE: a settled SEQUENTIAL array is enumerable through its parent, status by status and page
/// by page, with every child reporting its own index; its parent's `statusSummary` accounts for
/// every modelled status and the parent records no attempt of its own; and the log group the
/// children deliver into holds exactly their streams.
#[tokio::test]
async fn a_settled_array_is_enumerable_under_its_parent_and_owns_exactly_its_streams() {
    let router = router();
    let (subnet, security_group) = network_of(&router).await;
    estate(&router, &subnet, &security_group).await;
    logs(
        &router,
        "setup",
        "CreateLogGroup",
        &json!({"logGroupName": LOG_GROUP}),
    )
    .await;

    // Every stream this suite's containers have opened so far: the rows share one log group, so
    // the set a row expects is its own children's streams beside the ones already there.
    let mut opened: Vec<String> = Vec::new();

    for (index, size) in SIZES.iter().copied().enumerate() {
        let case = format!("an array of {size} children");
        let definition = register(&router, &case, index).await;
        // One `SEQUENTIAL` entry carrying NO job id: the documented form that orders this
        // submission's own children.
        let answered = batch(
            &router,
            &case,
            "/v1/submitjob",
            &json!({
                "jobName": format!("sequential-enumeration-{index}"),
                "jobQueue": QUEUE,
                "jobDefinition": &definition,
                "arrayProperties": {"size": size},
                "dependsOn": [{"type": SEQUENTIAL}],
            }),
        )
        .await;
        let parent_id = answered["jobId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case}: expected the array parent's job id"))
            .to_string();

        // Wait for the array to settle, and collect the stream each child reports as its own.
        let mut streams: Vec<String> = Vec::new();
        for child_index in 0..size {
            let child_case = format!("{case}: child {child_index}");
            let child_id = format!("{parent_id}:{child_index}");
            let detail = until_terminal(&router, &child_case, &child_id).await;
            assert_eq!(
                detail["status"].as_str(),
                Some(SUCCEEDED),
                "case {child_case}: a child whose container exits zero ends {SUCCEEDED}, got \
                 {detail}"
            );
            let stream = detail["container"]["logStreamName"]
                .as_str()
                .unwrap_or_else(|| {
                    panic!(
                        "case {child_case}: expected the container to name its log stream, got \
                         {detail}"
                    )
                })
                .to_string();
            assert!(
                !stream.is_empty(),
                "case {child_case}: expected a non-empty log stream name, got {detail}"
            );
            streams.push(stream);
        }

        // The GROUP holds exactly the streams the children own — those of this row beside the
        // ones earlier rows' containers opened, and nothing else.
        opened.extend(streams.iter().cloned());
        let mut expected = opened.clone();
        expected.sort_unstable();
        expected.dedup();
        assert_eq!(
            expected.len(),
            opened.len(),
            "case {case}: every container that has run owns a distinct stream, got {opened:?}"
        );
        until_group_holds(&router, &case, &expected).await;

        // THE LISTING: asked for each modelled `JobStatus` in turn, paged one entry at a time,
        // the union is exactly the array's own children, each reporting its own index — and no
        // status answers a child that is not in it.
        let mut listed: Vec<(String, Option<i64>)> = Vec::new();
        for status in JOB_STATUSES {
            let in_status = listed_children(&router, &case, &parent_id, status).await;
            if *status != SUCCEEDED {
                assert!(
                    in_status.is_empty(),
                    "case {case}: every child of a settled array is {SUCCEEDED}, so the {status} \
                     listing answers none, got {in_status:?}"
                );
            }
            listed.extend(in_status);
        }
        let mut listed_ids: Vec<String> = listed.iter().map(|(id, _)| id.clone()).collect();
        listed_ids.sort_unstable();
        let mut wanted_ids: Vec<String> = (0..size)
            .map(|child_index| format!("{parent_id}:{child_index}"))
            .collect();
        wanted_ids.sort_unstable();
        assert_eq!(
            listed_ids, wanted_ids,
            "case {case}: expected the listing to enumerate exactly the array's children, got \
             {listed:?}"
        );
        let mut listed_indexes: Vec<Option<i64>> = listed.iter().map(|(_, at)| *at).collect();
        listed_indexes.sort_unstable();
        assert_eq!(
            listed_indexes,
            (0..size).map(Some).collect::<Vec<Option<i64>>>(),
            "case {case}: expected every listed child to report its own index, got {listed:?}"
        );

        // THE PARENT accounts for every modelled status, and records no attempt of its own.
        let parent_case = format!("{case}: the parent");
        let parent = until_terminal(&router, &parent_case, &parent_id).await;
        let summary = &parent["arrayProperties"]["statusSummary"];
        for status in JOB_STATUSES {
            let counted = if *status == SUCCEEDED { size } else { 0 };
            assert_eq!(
                summary[*status].as_i64(),
                Some(counted),
                "case {parent_case}: expected {status} counted {counted}, got {parent}"
            );
        }
        assert!(
            parent["attempts"].as_array().is_none_or(Vec::is_empty),
            "case {parent_case}: an array parent runs no container of its own, so it records no \
             attempt, got {parent}"
        );
        assert!(
            parent["container"]["logStreamName"].is_null(),
            "case {parent_case}: an array parent opens no log stream of its own, got {parent}"
        );
    }
}
