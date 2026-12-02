// SPDX-License-Identifier: CC0-1.0

//! When a paginated Glue listing hands back a continuation token.
//!
//! RULE: a listing's `NextToken` is present whenever the page it served does not, by itself,
//! state that the enumeration is over — it is a cursor to carry on with, not a promise that
//! a further element exists.
//!
//! * `GetJobRuns` pages a job's run HISTORY, bounded by `MaxResults`: a page the requested
//!   size closed carries a cursor, whether or not a run is left beyond it, and a page shorter
//!   than the size asked for reached the end of the history and carries none. A walk whose
//!   last full page exhausted the history therefore ends on one further page: a short, empty,
//!   untokened one.
//! * `GetPartitions` SCANS a table's partitions, bounded by `MaxResults` and by the `Segment`
//!   it was given: every page that carried a partition carries a cursor, and the only page
//!   that states the scan is over is one that comes back EMPTY.
//!
//! Either way a client that follows the cursor until it is absent sees every element exactly
//! once, and a client that stops at the first page shorter than `MaxResults` does not
//! under-read.
//!
//! Every call goes over the wire through the shared [`crate::wire`] harness, so what is
//! asserted is HTTP behaviour and not a direct call into a handler.
//!
//! The tables below differ along what the rule generalises over: how many elements are
//! stored, the page size asked for (including each published bound of `MaxResults`), whether
//! the page size divides the stored count, and — for the partition scan — whether the request
//! narrows the scan to a `Segment`.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use service_com_amazonaws_glue_awsglue::state::ComAmazonawsGlueAwsglueState;
use smithy_server_runtime::MultiServiceRouter;

use crate::wire::{call, emulator, emulator_on, error_code, ok};

/// The IAM role the job below is created with.
const ROLE: &str = "arn:aws:iam::000000000000:role/service-role/AWSGlueServiceRole-paging";

/// The largest page `GetJobRuns` serves: `MaxResults` targets `OrchestrationPageSize200`,
/// range 1..200 (`smithy_query(query="operation",operation="GetJobRuns")`).
const MAX_JOB_RUN_PAGE: i32 = 200;

/// The largest page `GetPartitions` serves: `MaxResults` targets `PageSize`, range 1..1000
/// (`smithy_query(query="operation",operation="GetPartitions")`).
const MAX_PARTITION_PAGE: i32 = 1_000;

/// An emulator plus the engine it runs on, so a test can settle the transitions a job run
/// owes instead of waiting for them.
fn emulator_with_engine() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    (emulator_on(engine.clone()), engine)
}

/// Create a job and start `runs` runs of it, then hold the transition each run is owed far
/// out, so the history a listing walks does not move while it is being walked.
async fn given_job_with_runs(
    router: &MultiServiceRouter,
    engine: &Arc<engine::InMemoryEngine>,
    name: &str,
    runs: usize,
) {
    ok(
        router,
        "CreateJob",
        &json!({
            "Name": name,
            "Role": ROLE,
            "Command": { "Name": "glueetl", "ScriptLocation": "s3://etl-scripts/etl.py" },
            // Every run is started before any of them finishes, so the job must allow them
            // all to be in flight at once.
            "ExecutionProperty": { "MaxConcurrentRuns": 50 },
        }),
    )
    .await;
    for _ in 0..runs {
        ok(router, "StartJobRun", &json!({ "JobName": name })).await;
        hold_job_runs_open(engine, name);
    }
}

/// Hold every instant the runs of `name` are owed far out, so no run settles while a
/// listing is walked — the rule under test is where the cursor is, not what a run comes to.
fn hold_job_runs_open(engine: &Arc<engine::InMemoryEngine>, name: &str) {
    let state = engine.state::<ComAmazonawsGlueAwsglueState>();
    let mut store = state.lock();
    let Some(job) = store.job_mut(crate::wire::REGION, name) else {
        panic!("the store must hold job {name:?}");
    };
    let held = SystemTime::now() + Duration::from_secs(3_600);
    for run in &mut job.runs {
        run.settles_at = Some(held);
        if run.rests_at.is_some() {
            run.rests_at = Some(held);
        }
    }
}

/// Store a table with one partition key, tolerating a database a previous row created.
async fn given_partitioned_table(router: &MultiServiceRouter, database: &str, table: &str) {
    let (status, parsed) = call(
        router,
        "CreateDatabase",
        &json!({ "DatabaseInput": { "Name": database } }),
    )
    .await;
    assert!(
        status == 200 || error_code(&parsed).ends_with("AlreadyExistsException"),
        "CreateDatabase must answer 200 or report the database is already stored, got {status} \
         with {parsed}"
    );
    ok(
        router,
        "CreateTable",
        &json!({
            "DatabaseName": database,
            "TableInput": {
                "Name": table,
                "TableType": "EXTERNAL_TABLE",
                "PartitionKeys": [{ "Name": "dt", "Type": "string" }],
                "StorageDescriptor": {
                    "Location": format!("s3://lake/{table}/"),
                    "Columns": [{ "Name": "payload", "Type": "string" }],
                },
            },
        }),
    )
    .await;
}

/// Create `count` partitions of one table, named so their catalog order is their index.
async fn given_partitions(
    router: &MultiServiceRouter,
    database: &str,
    table: &str,
    count: usize,
) {
    for index in 0..count {
        let value = format!("2024-01-{:02}", index + 1);
        ok(
            router,
            "CreatePartition",
            &json!({
                "DatabaseName": database,
                "TableName": table,
                "PartitionInput": {
                    "Values": [value],
                    "StorageDescriptor": {
                        "Location": format!("s3://lake/{table}/{value}"),
                        "Columns": [{ "Name": "payload", "Type": "string" }],
                    },
                },
            }),
        )
        .await;
    }
}

/// One page of a listing: how many elements it carried and the cursor it handed back.
struct Page {
    elements: usize,
    token: Option<String>,
}

/// Ask for one page of `operation`, reading its elements out of `member`.
async fn page_of(
    router: &MultiServiceRouter,
    operation: &str,
    member: &str,
    request: &Value,
) -> Page {
    let body = ok(router, operation, request).await;
    let elements = body
        .get(member)
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("{operation} must answer a {member} list, got {body}"))
        .len();
    Page {
        elements,
        token: body
            .get("NextToken")
            .and_then(Value::as_str)
            .map(str::to_string),
    }
}

/// Walk every page a listing hands out, following its own cursor, and answer how many
/// elements were served in total and how many pages it took.
///
/// `build` is handed the cursor of the previous page and answers the next request, so each
/// listing keeps its own request shape.
async fn walk<F>(
    router: &MultiServiceRouter,
    case: &str,
    operation: &str,
    member: &str,
    ceiling: usize,
    build: F,
) -> (usize, usize)
where
    F: Fn(Option<&str>) -> Value,
{
    let mut served = 0usize;
    let mut pages = 0usize;
    let mut token: Option<String> = None;
    loop {
        let page = page_of(router, operation, member, &build(token.as_deref())).await;
        served += page.elements;
        pages += 1;
        token = page.token;
        if token.is_none() {
            break;
        }
        assert!(
            pages <= ceiling + 1,
            "case {case:?}: the walk must end, got {pages} pages for {ceiling} element(s)"
        );
    }
    (served, pages)
}

// ---------------------------------------------------------------------------
// GetJobRuns: the cursor is there when the page size closed the page
// ---------------------------------------------------------------------------

/// A page of a job's run history carries a cursor exactly when the requested size closed it,
/// and a walk that follows the cursor serves every run once.
///
/// The rows differ along how many runs the job holds and the page size asked for: no size at
/// all, both published bounds of `MaxResults`, a size that divides the count, one that does
/// not, the count itself and more than the count.
#[tokio::test]
async fn a_job_run_page_the_size_closed_carries_a_cursor() {
    // (case, runs stored, the page size asked for, the pages the walk must take)
    let rows: &[(&str, usize, Option<i32>, usize)] = &[
        ("no page size at all", 3, None, 1),
        // The published lower bound of `MaxResults`: every page is full until the history
        // runs out, so the walk ends on the empty page past the last run.
        ("the smallest page the model accepts", 3, Some(1), 4),
        ("a page size that divides the count", 4, Some(2), 3),
        ("a page size that does not divide the count", 5, Some(2), 3),
        ("a page size the count fills exactly", 2, Some(2), 2),
        ("a page size larger than the count", 2, Some(5), 1),
        // The published upper bound.
        ("the largest page the model accepts", 2, Some(MAX_JOB_RUN_PAGE), 1),
        ("a job with no runs at all", 0, Some(1), 1),
    ];

    for (case, runs, page_size, pages_expected) in rows {
        let (router, engine) = emulator_with_engine();
        let name = "paged-job";
        given_job_with_runs(&router, &engine, name, *runs).await;

        let build = |token: Option<&str>| {
            let mut request = json!({ "JobName": name });
            if let Some(size) = page_size {
                request["MaxResults"] = json!(size);
            }
            if let Some(cursor) = token {
                request["NextToken"] = json!(cursor);
            }
            request
        };
        // The FIRST page states the rule directly: full means a cursor, short means none.
        let first = page_of(&router, "GetJobRuns", "JobRuns", &build(None)).await;
        let asked = page_size
            .map(|size| usize::try_from(size).unwrap_or(usize::MAX))
            .unwrap_or(MAX_JOB_RUN_PAGE as usize);
        assert_eq!(
            first.token.is_some(),
            first.elements == asked,
            "case {case:?}: a page of {} run(s) against a size of {asked} must carry a cursor \
             only when the size closed it, got token {:?}",
            first.elements,
            first.token
        );

        let (served, pages) =
            walk(&router, case, "GetJobRuns", "JobRuns", *runs, build).await;
        assert_eq!(
            served, *runs,
            "case {case:?}: the walk must serve every stored run once, got {served} of {runs}"
        );
        assert_eq!(
            pages, *pages_expected,
            "case {case:?}: expected {pages_expected} page(s), got {pages}"
        );
    }
}

// ---------------------------------------------------------------------------
// GetPartitions: the cursor is there until a page comes back empty
// ---------------------------------------------------------------------------

/// Every page of a partition scan that carried a partition carries a cursor, and the page
/// past the last partition carries none — so a walk serves every partition once and ends.
///
/// The rows differ along how many partitions the table holds, the page size asked for (no
/// size, both published bounds of `MaxResults`, sizes that do and do not divide the count)
/// and whether the request narrows the scan to a `Segment`.
#[tokio::test]
async fn every_partition_page_that_served_a_partition_carries_a_cursor() {
    // (case, partitions stored, the page size asked for, the total segments to scan in)
    let rows: &[(&str, usize, Option<i32>, Option<i32>)] = &[
        ("no page size at all", 3, None, None),
        // The published lower bound of `MaxResults`.
        ("the smallest page the model accepts", 3, Some(1), None),
        ("a page size that divides the count", 4, Some(2), None),
        ("a page size that does not divide the count", 5, Some(2), None),
        ("a page size the count fills exactly", 2, Some(2), None),
        ("a page size larger than the count", 2, Some(5), None),
        // The published upper bound.
        ("the largest page the model accepts", 2, Some(MAX_PARTITION_PAGE), None),
        ("a table with no partitions", 0, Some(1), None),
        ("a scan split into two segments", 4, Some(1), Some(2)),
        ("more segments than partitions", 2, None, Some(3)),
    ];

    for (index, (case, partitions, page_size, segments)) in rows.iter().enumerate() {
        let router = emulator();
        let table = format!("events_{index}");
        given_partitioned_table(&router, "paging", &table).await;
        given_partitions(&router, "paging", &table, *partitions).await;

        // Each segment of a scan is walked on its own; a request naming none scans the
        // whole selection, which is the one-segment case.
        let segment_count = segments.unwrap_or(1);
        let mut served_over_all_segments = 0usize;
        for segment in 0..segment_count {
            let build = |token: Option<&str>| {
                let mut request = json!({ "DatabaseName": "paging", "TableName": table });
                if let Some(size) = page_size {
                    request["MaxResults"] = json!(size);
                }
                if segments.is_some() {
                    request["Segment"] = json!({
                        "SegmentNumber": segment,
                        "TotalSegments": segment_count,
                    });
                }
                if let Some(cursor) = token {
                    request["NextToken"] = json!(cursor);
                }
                request
            };

            // The FIRST page states the rule directly: a partition served means a cursor.
            let first = page_of(&router, "GetPartitions", "Partitions", &build(None)).await;
            assert_eq!(
                first.token.is_some(),
                first.elements > 0,
                "case {case:?} segment {segment}: a page of {} partition(s) must carry a \
                 cursor only when it served one, got token {:?}",
                first.elements,
                first.token
            );

            let (served, pages) = walk(
                &router,
                case,
                "GetPartitions",
                "Partitions",
                *partitions,
                build,
            )
            .await;
            served_over_all_segments += served;
            // Every page but the last carried a partition, and the last carried none.
            assert!(
                pages >= 1,
                "case {case:?} segment {segment}: the walk must ask for at least one page"
            );
        }
        assert_eq!(
            served_over_all_segments, *partitions,
            "case {case:?}: the segments together must serve every partition once, got {} of \
             {partitions}",
            served_over_all_segments
        );
    }
}
