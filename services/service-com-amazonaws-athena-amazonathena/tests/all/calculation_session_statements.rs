// SPDX-License-Identifier: CC0-1.0

//! The STATEMENTS a calculation's own Spark session runs, driven end to end over the same
//! router the emulator boots (awsJson1_1, `x-amz-target: AmazonAthena.<Operation>`), so every
//! assertion is about what an SDK client observes.
//!
//! THE RULE UNDER TEST: a code block is a cell of the session it was submitted into, so it
//! finds that session's Spark session bound and the statements it submits through it are
//! PLANNED AND RUN — against the account's own Data Catalog, by the same engine a statement
//! submitted through `StartQueryExecution` runs on. A cell that runs to its end reaches the
//! terminal state `COMPLETED` with the output it wrote saved as the object a read names; a cell
//! whose statement the engine or the catalog refused raises that failure, so the calculation
//! FAILS carrying it on its error stream.
//!
//! The rows differ along what the rule generalises over: how the cell takes the answer (printing
//! a value it collected, rendering the dataset), whether the statement is a projection the
//! catalog is not asked about or a reading of what the catalog itself holds, and whether the
//! statement is one the engine can resolve at all. Every expected value is COMPUTED by the
//! engine — no part of this emulator holds the sum, the product or the list a row asserts, and
//! none of them is a literal of the submitted text.
//!
//! Nothing here waits on the wall clock: the session is seeded past the span its resources are
//! due after, and the state a calculation reaches is waited on by POLLING the service for it,
//! under a deadline far above the span the transition is due after.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use service_com_amazonaws_athena_amazonathena::state::{
    self, SessionRecord, CALCULATION_STATE_COMPLETED, CALCULATION_STATE_FAILED,
    PYSPARK_ENGINE_VERSION,
};
use service_common::spark_runtime::ANALYSIS_FAILURE_CLASS;
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::call;
use crate::query_result_objects::{object, parse_location};

/// Athena and Amazon S3 mounted on ONE shared engine, with the bucket the workgroup writes
/// into held in it: a calculation's output is SAVED as objects, so what the control plane
/// names in a read is what a client then fetches out of the object store.
fn engine_and_emulator() -> (Arc<engine::InMemoryEngine>, MultiServiceRouter) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_athena_amazonathena::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
        Arc::clone(&engine),
    ));
    crate::results_bucket::hold_results_bucket(&engine, OUTPUT_LOCATION);
    (engine, router)
}

/// The Spark enabled workgroup the session below runs in.
const WORK_GROUP: &str = "spark-session-statements";

/// The execution role a Spark workgroup accesses user resources through, inside the modelled
/// `RoleArn` pattern.
const EXECUTION_ROLE: &str = "arn:aws:iam::000000000000:role/AthenaSparkExecution";

/// Where that workgroup writes its results, which is the working directory a session started
/// in it runs under and therefore the one its calculations save their output under.
const OUTPUT_LOCATION: &str = "s3://athena-statements/cells/";

/// A span long enough that a record seeded with it is past every span this emulator owes for
/// as long as any test run takes.
const WELL_PAST_ANY_RUN: Duration = Duration::from_secs(3_600);

/// How long a poll for a state the run reaches keeps looking, and how long it waits between
/// looks. The deadline is far above the span a completion is due after, so the CONDITION is
/// what is waited on rather than a span of the host's own speed.
const POLL_INTERVAL: Duration = Duration::from_millis(100);
/// See [`POLL_INTERVAL`].
const POLL_LOOKS: u32 = 1_200;

/// The database an unqualified name in a cell's statement resolves in, which is the one the
/// Data Catalog itself holds for every account ([`state::DEFAULT_QUERY_DATABASE`]).
fn catalog_default_database() -> &'static str {
    state::DEFAULT_QUERY_DATABASE
}

/// Create the Spark enabled workgroup the session runs in.
async fn given_spark_work_group(router: &MultiServiceRouter) {
    let (status, created) = call(
        router,
        "CreateWorkGroup",
        &json!({
            "Name": WORK_GROUP,
            "Configuration": {
                "EngineVersion": { "SelectedEngineVersion": PYSPARK_ENGINE_VERSION },
                "ExecutionRole": EXECUTION_ROLE,
                "ResultConfiguration": { "OutputLocation": OUTPUT_LOCATION }
            }
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "the Spark workgroup {WORK_GROUP} must be created, got {status} with {created:?}"
    );
}

/// Seed one running session into `engine`'s store and hand back its `SessionId`, so the suite
/// does not wait out the span a start's resources are due after.
fn given_session(engine: &engine::InMemoryEngine) -> String {
    let id = state::new_session_id(None);
    let started_at = SystemTime::now()
        .checked_sub(WELL_PAST_ANY_RUN)
        .expect("an instant this far back exists");
    let mut record =
        SessionRecord::started(id.clone(), WORK_GROUP.to_string(), None, started_at);
    record.configuration.working_directory = Some(OUTPUT_LOCATION.to_string());
    let store = state::service_state(engine).expect("this service's state");
    store.lock().sessions.insert(record);
    id
}

/// Submit the code block `code` into `session_id` and hand back its `CalculationExecutionId`.
async fn given_calculation(router: &MultiServiceRouter, session_id: &str, code: &str) -> String {
    let (status, submitted) = call(
        router,
        "StartCalculationExecution",
        &json!({ "SessionId": session_id, "CodeBlock": code }),
    )
    .await;
    assert_eq!(
        status, 200,
        "a calculation must be submitted, got {status} with {submitted:?}"
    );
    submitted["CalculationExecutionId"]
        .as_str()
        .unwrap_or_else(|| panic!("a submission must answer with an id, got {submitted:?}"))
        .to_string()
}

/// Poll `GetCalculationExecution` until the calculation `id` reports `wanted`, and hand back
/// what that read answered.
async fn settled_in(router: &MultiServiceRouter, case: &str, id: &str, wanted: &str) -> Value {
    let mut last = Value::Null;
    for _ in 0..POLL_LOOKS {
        let (status, body) = call(
            router,
            "GetCalculationExecution",
            &json!({ "CalculationExecutionId": id }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: GetCalculationExecution({id}) must answer 200, got {status} with \
             {body:?}"
        );
        if body["Status"]["State"].as_str() == Some(wanted) {
            return body;
        }
        last = body;
        ::tokio::time::sleep(POLL_INTERVAL).await;
    }
    panic!("case {case:?}: the calculation {id} never reached {wanted}, last read {last:?}");
}

/// The bytes of the object `uri` names, fetched out of the object store the way a client
/// fetches them.
async fn body_of(router: &MultiServiceRouter, case: &str, uri: &str) -> String {
    let (bucket, key) = parse_location(case, uri);
    let (status, body) = object(router, &bucket, &key).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the object {uri} must be readable, got {status} with {body:?}"
    );
    body
}

/// RULE: a statement a cell submits is planned and run against the account's Data Catalog, and
/// what the cell reads back is what that engine COMPUTED — so the calculation completes with
/// that answer in the output object a read names.
#[tokio::test]
async fn a_cells_statement_is_run_and_its_answer_is_what_the_engine_computed() {
    let (engine, router) = engine_and_emulator();
    given_spark_work_group(&router).await;
    let session_id = given_session(&engine);

    // (case, the code block, what its standard output must hold) — every expected value is
    // computed by the engine over the statement's own terms, and none of them appears in the
    // submitted text.
    let rows: &[(&str, &str, &str)] = &[
        (
            "a projection the cell renders as a dataset",
            "spark.sql('SELECT 41 + 1').show()",
            "42",
        ),
        (
            "a projection the cell collects a value out of",
            "print('product', spark.sql('SELECT 6 * 7 AS answer').collect()[0][0])",
            "product 42",
        ),
        (
            // What the CATALOG holds, which no part of the submitted text carries: the
            // database the Data Catalog itself holds for every account.
            "a statement that reads what the catalog holds",
            "print(sorted(row[0] for row in spark.sql('SHOW DATABASES').collect()))",
            catalog_default_database(),
        ),
    ];

    for (case, code, expected) in rows {
        let id = given_calculation(&router, &session_id, code).await;
        let found = settled_in(&router, case, &id, CALCULATION_STATE_COMPLETED).await;

        // The DPU execution time is the measurement the host took of the run, so it is there
        // and it is not negative; nothing here asserts how long the host took.
        let measured = found["Statistics"]["DpuExecutionInMillis"].as_i64();
        assert!(
            measured.is_some_and(|millis| millis >= 0),
            "case {case:?}: a calculation that ran must report the time its run took, got \
             {found:?}"
        );

        let stdout_uri = found["Result"]["StdOutS3Uri"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: expected a StdOutS3Uri, got {found:?}"))
            .to_string();
        let written = body_of(&router, case, &stdout_uri).await;
        assert!(
            written.contains(expected),
            "case {case:?}: the output object must hold what the statement answered \
             ({expected:?}), got {written:?}"
        );
    }

    // And the code a read reports is the code that ran, so a client reading the cell back sees
    // what it submitted.
    let id = given_calculation(&router, &session_id, rows[0].1).await;
    settled_in(&router, "the code of a completed cell", &id, CALCULATION_STATE_COMPLETED).await;
    let (status, read) = call(
        &router,
        "GetCalculationExecutionCode",
        &json!({ "CalculationExecutionId": id }),
    )
    .await;
    assert_eq!(
        (status, read["CodeBlock"].as_str()),
        (200, Some(rows[0].1)),
        "the read must report the exact code block submitted, got {status} with {read:?}"
    );
}

/// RULE: a statement the engine or the catalog REFUSED is raised in the cell, so the
/// calculation fails carrying that failure on its error stream rather than completing with an
/// empty answer.
#[tokio::test]
async fn a_statement_the_catalog_refuses_fails_the_calculation_with_that_failure() {
    let (engine, router) = engine_and_emulator();
    given_spark_work_group(&router).await;
    let session_id = given_session(&engine);

    // (case, the code block, what the error stream must name)
    let rows: &[(&str, &str, &str)] = &[
        (
            "a relation the catalog holds nothing under",
            "spark.sql('SELECT * FROM no_such_table_here').show()",
            "no_such_table_here",
        ),
        (
            "text the statement grammar cannot read",
            "spark.sql('SELEKT 1').show()",
            "SELEKT",
        ),
    ];

    for (case, code, named) in rows {
        let id = given_calculation(&router, &session_id, code).await;
        let found = settled_in(&router, case, &id, CALCULATION_STATE_FAILED).await;
        // A run that raised still wrote its two streams, so the read NAMES them: the error
        // stream is where the failure it raised is readable at all.
        let expected_stderr = format!("{OUTPUT_LOCATION}{session_id}/{id}/stderr");
        assert_eq!(
            found["Result"]["StdErrorS3Uri"].as_str(),
            Some(expected_stderr.as_str()),
            "case {case:?}: a failed calculation must name the error stream its run wrote, got \
             {found:?}"
        );
        // The failure the engine named travels into the cell, so the traceback the run wrote
        // carries the class a client branches on and what the engine said: read off the object
        // the run saved under the folder of this calculation, which is the session's working
        // directory with the session and the calculation under it.
        let stderr = body_of(
            &router,
            case,
            &format!("{OUTPUT_LOCATION}{session_id}/{id}/stderr"),
        )
        .await;
        assert!(
            stderr.contains(ANALYSIS_FAILURE_CLASS),
            "case {case:?}: the cell must raise the class the engine named \
             ({ANALYSIS_FAILURE_CLASS}), got {stderr:?}"
        );
        assert!(
            stderr.contains(named),
            "case {case:?}: the failure must name what the statement carried ({named:?}), got \
             {stderr:?}"
        );
    }
}
