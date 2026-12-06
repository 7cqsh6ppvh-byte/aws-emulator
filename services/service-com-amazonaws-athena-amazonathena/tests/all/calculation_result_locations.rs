// SPDX-License-Identifier: CC0-1.0

//! What a read of a TERMINAL calculation reports as its `Result`, driven end to end over the
//! same router the emulator boots (`restJson1`: the method and URI the model binds each
//! operation to), with Amazon S3 mounted beside Athena so the objects the read NAMES are then
//! fetched the way a client fetches them.
//!
//! THE RULE UNDER TEST: `CalculationResult` "contains information about an
//! application-specific calculation result", and `StdErrorS3Uri` is "the Amazon S3 location of
//! the stderr error messages file for the calculation" — so a calculation whose RUN reported
//! and that has reached a state it can no longer leave reports the locations that run's output
//! was saved to, under the working directory of the session it ran in, with the data format
//! they were saved as. COMPLETED is not the only such end: a run that raised ends FAILED and
//! still wrote its two streams, and its stderr object is the only place the error it raised is
//! readable. A calculation whose run reported nothing — one still created or running — reports
//! no result at all: nothing claims a result for work that produced none.
//!
//! The rows differ along what the code block came to: an expression that computes, output
//! written to both streams, a raise, a raise after output, and a failure the embedded engine
//! itself reports — plus the two non-terminal points of a calculation's own life.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use service_com_amazonaws_athena_amazonathena::state::{
    self, SessionRecord, CALCULATION_OUTPUT_CONTENT_TYPE, CALCULATION_STATE_COMPLETED,
    CALCULATION_STATE_FAILED, PYSPARK_ENGINE_VERSION, SESSION_STATE_IDLE,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::call;
use crate::query_result_objects::{object, parse_location};

/// The Spark enabled workgroup the sessions below run in.
const WORK_GROUP: &str = "calculation-result-locations";

/// The execution role that workgroup accesses user resources through, inside the modelled
/// `RoleArn` pattern.
const EXECUTION_ROLE: &str = "arn:aws:iam::000000000000:role/AthenaSparkExecution";

/// Where that workgroup writes its results, which is the working directory a session started
/// in it runs under and therefore the folder its calculations save their output under.
const OUTPUT_LOCATION: &str = "s3://athena-results/calculation-results/";

/// A span long enough that a record seeded with it is past — or nowhere near — every span this
/// emulator owes, for as long as any test run takes.
const WELL_PAST_ANY_RUN: Duration = Duration::from_secs(3_600);

/// How long a wait for a transition the clock owes keeps looking, and how long it waits
/// between looks: the CONDITION is what is waited on, under a deadline far above the span the
/// transition is due after.
const POLL_INTERVAL: Duration = Duration::from_millis(50);
/// See [`POLL_INTERVAL`].
const POLL_LOOKS: u32 = 1_200;

/// Athena and Amazon S3 mounted on ONE shared engine, with the bucket the workgroup writes
/// into held in it — a calculation's output is SAVED as objects, so what the control plane
/// names is what a client then fetches out of the object store.
fn engine_and_router() -> (Arc<engine::InMemoryEngine>, MultiServiceRouter) {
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

/// Create the Spark enabled workgroup the sessions below run in.
async fn given_spark_work_group(router: &MultiServiceRouter) {
    let (status, created) = call(
        router,
        "CreateWorkGroup",
        &json!({
            "Name": WORK_GROUP,
            "Configuration": {
                "EngineVersion": { "SelectedEngineVersion": PYSPARK_ENGINE_VERSION },
                "ExecutionRole": EXECUTION_ROLE,
                "ResultConfiguration": { "OutputLocation": OUTPUT_LOCATION },
            },
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "the Spark workgroup {WORK_GROUP} must be created, got {status} with {created:?}"
    );
}

/// Seed one running session into `engine`'s store and hand back its `SessionId`.
///
/// Seeded through this service's own [`SessionRecord`] so the session is past the span its
/// resources are due after without waiting for it; every call under test is made over the
/// wire.
fn given_session(engine: &engine::InMemoryEngine) -> String {
    let id = state::new_session_id(None);
    let started_at = SystemTime::now()
        .checked_sub(WELL_PAST_ANY_RUN)
        .expect("an instant this far back exists");
    let mut record = SessionRecord::started(id.clone(), WORK_GROUP.to_string(), None, started_at);
    record.configuration.working_directory = Some(OUTPUT_LOCATION.to_string());
    let seeded = record.state_at(SystemTime::now());
    assert_eq!(
        seeded, SESSION_STATE_IDLE,
        "a seeded session must be able to accept a calculation, got {seeded:?}"
    );
    let store = state::service_state(engine).expect("this service's state");
    store.lock().sessions.insert(record);
    id
}

/// Submit `code` into `session_id` and hand back its `CalculationExecutionId`.
async fn given_calculation(
    router: &MultiServiceRouter,
    case: &str,
    session_id: &str,
    code: &str,
) -> String {
    let (status, submitted) = call(
        router,
        "StartCalculationExecution",
        &json!({ "SessionId": session_id, "CodeBlock": code }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the submission must be accepted, got {status} with {submitted:?}"
    );
    submitted["CalculationExecutionId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: a submission must answer with an id, got {submitted:?}"))
        .to_string()
}

/// `GetCalculationExecution` for `id`, which must be served.
async fn read(router: &MultiServiceRouter, case: &str, id: &str) -> Value {
    let (status, body) = call(
        router,
        "GetCalculationExecution",
        &json!({ "CalculationExecutionId": id }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetCalculationExecution({id}) must answer 200, got {status} with {body:?}"
    );
    body
}

/// Poll the calculation `id` until it reports `wanted`, and answer the read that reported it.
async fn settled_in(router: &MultiServiceRouter, case: &str, id: &str, wanted: &str) -> Value {
    let mut last = Value::Null;
    for _ in 0..POLL_LOOKS {
        last = read(router, case, id).await;
        if last["Status"]["State"].as_str() == Some(wanted) {
            return last;
        }
        ::tokio::time::sleep(POLL_INTERVAL).await;
    }
    panic!("case {case:?}: the calculation {id} never reported {wanted:?}, last read {last:?}");
}

/// The body of the object `uri` names, which must be there.
async fn fetched(router: &MultiServiceRouter, case: &str, uri: &str) -> String {
    let (bucket, key) = parse_location(case, uri);
    let (status, body) = object(router, &bucket, &key).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the object {uri} the read names must be there, got {status} with \
         {body:?}"
    );
    body
}

/// RULE: a calculation that reached a terminal state reports the locations its run wrote, and
/// the objects they name hold what that run produced — for a run that raised as much as for
/// one that completed.
#[tokio::test]
async fn a_terminal_calculation_reports_the_locations_its_run_wrote() {
    let (engine, router) = engine_and_router();
    given_spark_work_group(&router).await;

    // (case, the code block, the terminal state it must reach, what stdout must hold, what
    // stderr must name)
    let rows: Vec<(&str, &str, &str, &str, Option<&str>)> = vec![
        (
            "a cell that computes",
            "print(6 * 7)",
            CALCULATION_STATE_COMPLETED,
            "42\n",
            None,
        ),
        (
            "a cell that produces no output at all",
            "x = 1 + 1",
            CALCULATION_STATE_COMPLETED,
            "",
            None,
        ),
        (
            "a cell that raises",
            "raise ValueError('no')",
            CALCULATION_STATE_FAILED,
            "",
            Some("ValueError"),
        ),
        (
            "a cell that raises after writing output",
            "print('before')\nraise KeyError('missing')",
            CALCULATION_STATE_FAILED,
            "before\n",
            Some("KeyError"),
        ),
        (
            "a cell whose statement the engine refuses",
            "spark.sql('SELEKT 1').show()",
            CALCULATION_STATE_FAILED,
            "",
            Some("SELEKT"),
        ),
    ];

    for (case, code, wanted, expected_stdout, expected_stderr) in &rows {
        // A session of its own per row: "IDLE - The session is able to accept a calculation",
        // so one session runs one cell at a time.
        let session = given_session(&engine);
        let id = given_calculation(&router, case, &session, code).await;
        let found = settled_in(&router, case, &id, wanted).await;

        // The three locations are all reported, and they are the folder of THIS calculation
        // under the session's working directory.
        let result = &found["Result"];
        let folder = result["ResultS3Uri"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: expected a ResultS3Uri, got {found:?}"))
            .to_string();
        assert!(
            folder.starts_with(OUTPUT_LOCATION) && folder.contains(&session) && folder.contains(&id),
            "case {case:?}: the folder must be this calculation's under the session's working \
             directory, got {folder:?}"
        );
        assert_eq!(
            result["ResultType"].as_str(),
            Some(CALCULATION_OUTPUT_CONTENT_TYPE),
            "case {case:?}: expected the data format the output was saved as, got {found:?}"
        );
        let stdout_uri = result["StdOutS3Uri"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: expected a StdOutS3Uri, got {found:?}"))
            .to_string();
        let stderr_uri = result["StdErrorS3Uri"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: expected a StdErrorS3Uri, got {found:?}"))
            .to_string();
        assert!(
            stdout_uri.starts_with(&folder) && stderr_uri.starts_with(&folder),
            "case {case:?}: both streams must be saved under the folder the read names, got \
             {stdout_uri:?} and {stderr_uri:?}"
        );
        assert_ne!(
            stdout_uri, stderr_uri,
            "case {case:?}: the two streams are two objects"
        );

        // And the objects those locations name hold what the run produced.
        let out = fetched(&router, case, &stdout_uri).await;
        assert_eq!(
            &out, expected_stdout,
            "case {case:?}: the stdout object must hold what the cell printed, got {out:?}"
        );
        let errors = fetched(&router, case, &stderr_uri).await;
        match expected_stderr {
            Some(named) => assert!(
                errors.contains(named),
                "case {case:?}: the stderr object must carry {named:?}, got {errors:?}"
            ),
            None => assert_eq!(
                &errors, "",
                "case {case:?}: a cell that wrote nothing to its error stream leaves it empty, \
                 got {errors:?}"
            ),
        }

        // The statistics are the other reading of that same run, so they are reported beside
        // the result rather than one without the other.
        assert!(
            found["Statistics"]["DpuExecutionInMillis"]
                .as_i64()
                .is_some_and(|millis| millis >= 0),
            "case {case:?}: a calculation whose run reported must report the time it took, got \
             {found:?}"
        );
    }
}

/// RULE (the other half of it): a calculation whose run has reported nothing reports no result
/// at all, whatever point of its own life it is at.
#[tokio::test]
async fn a_calculation_whose_run_reported_nothing_reports_no_result() {
    let (engine, router) = engine_and_router();
    given_spark_work_group(&router).await;
    let session = given_session(&engine);

    // The cell is submitted and read STRAIGHT BACK: a calculation reaches its terminal state
    // at an instant the clock owes, so a read taken before then observes it in flight — the
    // point of its life at which there is no result to report.
    let id = given_calculation(&router, "a cell read straight back", &session, "print(1)").await;
    let found = read(&router, "a cell read straight back", &id).await;
    let state = found["Status"]["State"].as_str().unwrap_or_default();
    // Whichever non-terminal state the read caught, it reports neither a result nor the
    // statistics of a run that has not reported.
    if state != CALCULATION_STATE_COMPLETED {
        assert!(
            found["Result"].is_null() && found["Statistics"].is_null(),
            "case \"a cell still in flight\": a calculation whose run has not reported must \
             report neither a result nor statistics, got {found:?}"
        );
    }

    // And the same calculation reports both once its run has reported, so the rule above is
    // about the point of its life rather than about this calculation.
    let settled = settled_in(
        &router,
        "the same cell once it settled",
        &id,
        CALCULATION_STATE_COMPLETED,
    )
    .await;
    assert!(
        !settled["Result"].is_null() && !settled["Statistics"].is_null(),
        "case \"the same cell once it settled\": it must report both, got {settled:?}"
    );
}
