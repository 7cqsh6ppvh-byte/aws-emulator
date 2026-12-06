// SPDX-License-Identifier: CC0-1.0

//! What a REPEATED calculation submission answers, driven end to end over the same router the
//! emulator boots (awsJson1_1, `x-amz-target: AmazonAthena.StartCalculationExecution`), so
//! every assertion is about what an SDK client observes.
//!
//! THE RULE UNDER TEST: a `ClientRequestToken` is "a unique case-sensitive string used to
//! ensure the request to create the calculation is idempotent (executes only once). If another
//! StartCalculationExecutionRequest is received, the same response is returned and another
//! calculation is not created" — so every submission a token is repeated under answers the
//! response the submission that MINTED the calculation answered (that id, and the state it was
//! created in), whenever the repeat arrives, and the code block runs exactly ONCE: the
//! calculation keeps the outcome, the measured run time and the completion instant of that one
//! run, and the objects saved under its folder are the ones that run wrote.
//!
//! "Executes only once" is what the objects prove: what a completed calculation reports is what
//! its code COMPUTED, and a repeat neither recomputes it nor saves it again.
//!
//! The rows differ along the code block and therefore the output it computes (arithmetic, a
//! loop whose answer is in no text, the standard library's own rendering, and the empty code
//! block the model's `CodeBlock` length admits), along WHICH member carries that code (the
//! current `CodeBlock` and the deprecated `CalculationConfiguration$CodeBlock`), and along the
//! description a submission carried; each row is repeated at two instants — while the
//! calculation is still in flight and once it has settled in its terminal state.
//!
//! What a submission under a token whose parameters CHANGED answers, and what a repeat of a
//! submission with no token at all does, is `tests/all/spark_calculation_submission.rs`.
//!
//! Nothing here waits on the wall clock: the session is seeded past the span its resources are
//! due after, and the completion the clock owes is waited on by POLLING the service for the
//! state itself, under a deadline far above the span it is due after.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use service_com_amazonaws_athena_amazonathena::state::{
    self, SessionRecord, CALCULATION_STATE_COMPLETED, CALCULATION_STATE_CREATED,
    PYSPARK_ENGINE_VERSION, SESSION_STATE_IDLE,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{call, request_token};
use crate::query_result_objects::{listed_keys, object, parse_location};

/// The Spark enabled workgroup the session below runs in.
const WORK_GROUP: &str = "spark-calculation-idempotence";

/// The execution role a Spark workgroup accesses user resources through, inside the modelled
/// `RoleArn` pattern.
const EXECUTION_ROLE: &str = "arn:aws:iam::000000000000:role/AthenaSparkExecution";

/// Where that workgroup writes its results, which is the working directory a session started
/// in it runs under and therefore the one its calculations save their output under.
const OUTPUT_LOCATION: &str = "s3://athena-calculation-idempotence/calculations/";

/// A span long enough that a session seeded as started that long ago is past every span this
/// emulator owes, for as long as any test run takes.
const WELL_PAST_ANY_RUN: Duration = Duration::from_secs(3_600);

/// The ceiling of the modelled `CalculationExecutionId` length (1..36), from
/// `smithy_query(query="operation",operation="StartCalculationExecution")`.
const MAX_CALCULATION_ID_LENGTH: usize = 36;

/// How long a poll for the completion the clock owes keeps looking, and how long it waits
/// between looks. The deadline is far above the span that completion is due after, so the
/// CONDITION is what is waited on rather than a span of the host's own speed.
const POLL_INTERVAL: Duration = Duration::from_millis(50);
/// See [`POLL_INTERVAL`].
const POLL_LOOKS: u32 = 1_200;

/// One row of the table: a submission, and what its code must compute.
struct Row {
    /// Names this row in every failure.
    case: &'static str,
    /// The code the calculation runs.
    code: &'static str,
    /// Whether the deprecated `CalculationConfiguration$CodeBlock` carries that code rather
    /// than the current `CodeBlock` member.
    deprecated_carrier: bool,
    /// The description the submission carried, if any.
    description: Option<&'static str>,
    /// What the code must write to its output stream.
    expected_stdout: &'static str,
    /// The seed of the `ClientRequestToken` this row repeats.
    token_seed: &'static str,
}

/// Athena and Amazon S3 mounted on ONE shared engine, with the bucket the workgroup writes
/// into held in it.
///
/// Both are needed because a calculation's own output is SAVED as objects: proving the code ran
/// exactly once means reading what landed in the object store, not only what the control plane
/// reports. The engine comes back as well, for the session this suite seeds.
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

/// Create the Spark enabled workgroup the session below runs in.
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
        "setup: the Spark workgroup {WORK_GROUP} must be created, got {status} with {created:?}"
    );
}

/// Seed one session that is able to accept a calculation — started for programmatic access,
/// serving no notebook — and hand back its `SessionId`.
///
/// Seeding is what lets the table address a running session without waiting for the span a
/// start's resources are due after; every call below is made over the wire.
fn given_session(engine: &Arc<engine::InMemoryEngine>) -> String {
    let id = state::new_session_id(None);
    let started_at = SystemTime::now()
        .checked_sub(WELL_PAST_ANY_RUN)
        .expect("an instant this far back exists");
    let mut record = SessionRecord::started(id.clone(), WORK_GROUP.to_string(), None, started_at);
    // The working directory a calculation of this session saves its output under is the one the
    // session was STARTED under, which is the workgroup's result configuration.
    record.configuration.working_directory = Some(OUTPUT_LOCATION.to_string());
    let seeded = record.state_at(SystemTime::now());
    assert_eq!(
        seeded, SESSION_STATE_IDLE,
        "setup: a seeded session must be able to accept a calculation, got the state {seeded:?}"
    );
    let store = state::service_state(&**engine).expect("this service's state");
    store.lock().sessions.insert(record);
    id
}

/// The table every test below drives.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "arithmetic carried by the current member",
            code: "print(6 * 7)",
            deprecated_carrier: false,
            description: None,
            expected_stdout: "42\n",
            token_seed: "arithmetic",
        },
        Row {
            case: "a loop whose answer is in no text, carried by the deprecated configuration",
            code: "total = 0\nfor n in range(1, 11):\n    total += n * n\nprint(total)\n",
            deprecated_carrier: true,
            description: Some("the squares"),
            expected_stdout: "385\n",
            token_seed: "squares",
        },
        Row {
            case: "the standard library's own rendering, under a description outside ASCII",
            code: "import math\nprint(math.factorial(10))",
            deprecated_carrier: false,
            description: Some("première cellule ✓"),
            expected_stdout: "3628800\n",
            token_seed: "factorial",
        },
        Row {
            // The modelled `CodeBlock` length is 0..68000, so an empty code block is a code
            // block a submission supplied: it computes nothing and must still run exactly once.
            case: "the empty code block the model admits",
            code: "",
            deprecated_carrier: false,
            description: None,
            expected_stdout: "",
            token_seed: "empty",
        },
    ]
}

/// The request one row submits, carrying its own `ClientRequestToken`.
fn submission(session_id: &str, row: &Row) -> Value {
    let mut request = json!({
        "SessionId": session_id,
        "ClientRequestToken": request_token(row.token_seed),
    });
    if row.deprecated_carrier {
        request["CalculationConfiguration"] = json!({ "CodeBlock": row.code });
    } else {
        request["CodeBlock"] = json!(row.code);
    }
    if let Some(description) = row.description {
        request["Description"] = json!(description);
    }
    request
}

/// Submit one calculation that must be accepted, and hand back the `CalculationExecutionId` it
/// answered with.
///
/// Every accepted submission — the one that mints the calculation and every repeat of it —
/// answers the state the calculation was created in, so that is asserted here.
async fn accepted(router: &MultiServiceRouter, case: &str, request: &Value) -> String {
    let (status, answer) = call(router, "StartCalculationExecution", request).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the submission to be accepted, got {status} with {answer:?}"
    );
    assert_eq!(
        answer["State"].as_str(),
        Some(CALCULATION_STATE_CREATED),
        "case {case:?}: expected the state {CALCULATION_STATE_CREATED:?} the calculation was \
         created in, got {answer:?}"
    );
    let id = answer["CalculationExecutionId"]
        .as_str()
        .unwrap_or_else(|| {
            panic!("case {case:?}: expected a CalculationExecutionId, got {answer:?}")
        })
        .to_string();
    assert!(
        !id.is_empty() && id.len() <= MAX_CALCULATION_ID_LENGTH,
        "case {case:?}: expected an id inside the modelled length 1..\
         {MAX_CALCULATION_ID_LENGTH}, got {id:?}"
    );
    id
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

/// The ids `ListCalculationExecutions` reports for `session_id`.
async fn listed_calculations(router: &MultiServiceRouter, session_id: &str) -> Vec<String> {
    let (status, listed) = call(
        router,
        "ListCalculationExecutions",
        &json!({ "SessionId": session_id, "MaxResults": 50 }),
    )
    .await;
    assert_eq!(
        status, 200,
        "ListCalculationExecutions({session_id}) must answer 200, got {status} with {listed:?}"
    );
    listed["Calculations"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|entry| {
            entry["CalculationExecutionId"]
                .as_str()
                .unwrap_or_else(|| panic!("every entry names its calculation, got {entry:?}"))
                .to_string()
        })
        .collect()
}

/// The keys held under the folder a completed read names, and the output that folder's `stdout`
/// object carries.
async fn saved_output(router: &MultiServiceRouter, case: &str, found: &Value) -> (Vec<String>, String) {
    let folder = found["Result"]["ResultS3Uri"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a ResultS3Uri, got {found:?}"))
        .to_string();
    let (bucket, prefix) = parse_location(case, &folder);
    let keys = listed_keys(router, &bucket, &prefix).await;

    let stdout_uri = found["Result"]["StdOutS3Uri"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a StdOutS3Uri, got {found:?}"))
        .to_string();
    let (bucket, key) = parse_location(case, &stdout_uri);
    let (status, body) = object(router, &bucket, &key).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the object the read names must be there, got {status} with {body:?}"
    );
    (keys, body)
}

/// RULE: a repeated `ClientRequestToken` answers the response the submission that minted the
/// calculation answered — whether the repeat arrives while the calculation is still in flight
/// or once it has settled — and creates no second calculation.
#[tokio::test]
async fn a_repeated_token_answers_the_response_that_minted_the_calculation() {
    let (engine, router) = engine_and_emulator();
    given_spark_work_group(&router).await;
    let session = given_session(&engine);

    // Each row is submitted, repeated while it is still in flight, and then WAITED OUT before
    // the next row is submitted: "IDLE - The session is able to accept a calculation", so one
    // session runs one calculation at a time and a submission of the next row's token waits for
    // this row's to be over. Waited on by POLLING for the state, never by sleeping out a span.
    let table = rows();
    let mut minted: Vec<String> = Vec::new();
    for row in &table {
        let request = submission(&session, row);
        let id = accepted(&router, row.case, &request).await;
        assert!(
            !minted.contains(&id),
            "case {:?}: every token mints its own calculation, got {id:?} twice",
            row.case
        );
        // The repeat while the calculation is still in flight.
        let repeat = accepted(&router, row.case, &request).await;
        assert_eq!(
            repeat, id,
            "case {:?}: a repeat in flight must answer the id {id:?}, got {repeat:?}",
            row.case
        );
        settled_in(&router, row.case, &id, CALCULATION_STATE_COMPLETED).await;
        minted.push(id);
    }

    for (row, id) in table.iter().zip(&minted) {
        settled_in(&router, row.case, id, CALCULATION_STATE_COMPLETED).await;
        // The repeat once the calculation has settled: "the same response is returned", which
        // is the state it was CREATED in rather than the terminal state it has since reached.
        let repeat = accepted(&router, row.case, &submission(&session, row)).await;
        assert_eq!(
            &repeat, id,
            "case {:?}: a repeat after the run must answer the id {id:?}, got {repeat:?}",
            row.case
        );
    }

    // And the session holds exactly the calculations the tokens minted, each once.
    let listed = listed_calculations(&router, &session).await;
    let mut held = listed.clone();
    held.sort();
    held.dedup();
    assert_eq!(
        held.len(),
        listed.len(),
        "case \"after every repeat\": the listing must report each calculation once, got {listed:?}"
    );
    let mut expected = minted.clone();
    expected.sort();
    assert_eq!(
        held, expected,
        "case \"after every repeat\": expected the listing to report {expected:?}, got {listed:?}"
    );
}

/// RULE: the code block "executes only once", so a repeated token recomputes nothing: the
/// completed calculation keeps the output its one run computed, the time that run was measured
/// taking and the instant it completed at, and the objects under its folder are the ones that
/// run saved.
#[tokio::test]
async fn a_repeated_token_runs_the_code_block_only_once() {
    let (engine, router) = engine_and_emulator();
    given_spark_work_group(&router).await;
    let session = given_session(&engine);

    let table = rows();
    let mut minted: Vec<String> = Vec::new();
    for row in &table {
        let id = accepted(&router, row.case, &submission(&session, row)).await;
        // Waited out before the next row is submitted, for the reason the suite above states:
        // a session takes one calculation at a time.
        settled_in(&router, row.case, &id, CALCULATION_STATE_COMPLETED).await;
        minted.push(id);
    }

    for (row, id) in table.iter().zip(&minted) {
        let case = row.case;
        let settled = settled_in(&router, case, id, CALCULATION_STATE_COMPLETED).await;
        let (keys, computed) = saved_output(&router, case, &settled).await;
        // What the run computed is what the object carries: the answer is in no part of the
        // request, so a submission that did not run the code could not report it.
        assert_eq!(
            computed, row.expected_stdout,
            "case {case:?}: expected the object to carry what the code computed \
             ({:?}), got {computed:?}",
            row.expected_stdout
        );

        let repeat = accepted(&router, case, &submission(&session, row)).await;
        assert_eq!(
            &repeat, id,
            "case {case:?}: a repeat must answer the same calculation, got {repeat:?}"
        );

        let after = read(&router, case, id).await;
        for member in ["Result", "Statistics", "Status"] {
            assert_eq!(
                after[member], settled[member],
                "case {case:?}: a repeat must leave {member} as the one run left it, got {:?} \
                 for {:?}",
                after[member], settled[member]
            );
        }
        let (keys_after, computed_after) = saved_output(&router, case, &after).await;
        assert_eq!(
            keys_after, keys,
            "case {case:?}: a repeat must save no further object, got {keys_after:?} for {keys:?}"
        );
        assert_eq!(
            computed_after, computed,
            "case {case:?}: a repeat must leave the computed output as it was, got \
             {computed_after:?}"
        );
    }
}
