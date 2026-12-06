// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for `BatchGetDataQualityResult`.
//!
//! Every call goes over the wire through the shared [`crate::wire`] harness, so what is
//! asserted is HTTP behaviour and not a direct call into a handler. Amazon S3 is mounted on
//! the same engine, because the results read back here are what an evaluation run produced
//! over the objects behind its data source's table.
//!
//! The rule under test: the batch read answers 200 and reports, for EACH id in `ResultIds` and
//! in the order the request listed them, either the data quality result stored under that id —
//! the same projection `GetDataQualityResult` reports — or that id in `ResultsNotFound`; an id
//! no run has published is an absence the answer reports and not a failure of the whole batch,
//! while an id outside the grammar its member declares is a malformed request that refuses the
//! batch; and the call changes nothing a later caller sees beyond the status the CLOCK had
//! already made due.
//!
//! The results of one account are ONE namespace addressed by `ResultId`, holding both what an
//! evaluation run of this service produced and what a client published from wherever its
//! evaluation ran, so this suite reads results of both families back through the batch, the
//! single read and the listing.
//!
//! The recorded case — one batch of result ids read back after a result surface was queried —
//! is ONE row of the tables below; the rows differ along how many ids are asked for, how many
//! of them are stored, where the misses sit in the order, whether an id repeats, how many
//! rulesets produced the results and which table they were evaluated over.
//!
//! The due instants the run lifecycle turns on are read and moved THROUGH THE STORE rather
//! than slept for, so nothing here waits on the wall clock.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use service_com_amazonaws_glue_awsglue::state::ComAmazonawsGlueAwsglueState;
use smithy_server_runtime::MultiServiceRouter;

use crate::wire::{call, emulator_on, error_code, ok, string_list};

/// The IAM role every start below names: "An IAM role supplied to encrypt the results of the
/// run."
const ROLE: &str = "arn:aws:iam::000000000000:role/glue-data-quality-role";

/// The bucket every table below points its data at.
const DATA_BUCKET: &str = "dq-batch-result-data";

/// The database and the tables the runs below evaluate.
const DATABASE: &str = "dq_batch_result_db";
const TABLE: &str = "events";
const OTHER_TABLE: &str = "orders";

/// The rulesets the runs below evaluate: the first run evaluates two of them, the second one.
const RULESET: &str = "batch-result-all-pass";
const OTHER_RULESET: &str = "batch-result-some-pass";
const THIRD_RULESET: &str = "batch-result-none-pass";

/// The rows every ruleset below is evaluated against: three rows of two columns, one value
/// occurring twice, so a rule over them can pass and another fail.
const ROWS: &str = "1,ACTIVE\n2,ACTIVE\n3,INACTIVE\n";

/// The largest `ResultIds` list the model accepts, and the smallest.
///
/// Source: `smithy_query(query="shape",shape="DataQualityResultIds")`, whose `length` is
/// `1..100`; the same bound is on the response's `ResultsNotFound`.
const MIN_RESULT_IDS: usize = 1;
const MAX_RESULT_IDS: usize = 100;

/// The published bounds of one element of that list: `HashString`, `length 1..255`.
const MIN_RESULT_ID_LENGTH: usize = 1;
const MAX_RESULT_ID_LENGTH: usize = 255;

/// An emulator plus the engine it runs on, so a test can move the due instants the run
/// lifecycle turns on instead of waiting for them.
///
/// Amazon S3 is mounted on the same engine because an evaluation run READS the objects behind
/// its data source's table, through the emulator's own in-process callback.
fn emulator_with_engine() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = emulator_on(engine.clone());
    router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
        Arc::clone(&engine),
    ));
    (router, engine)
}

/// Store the database and `table`, whose data is staged in this emulator's own Amazon S3. A
/// database several tables share is created once — a repeat create is the catalog's
/// `AlreadyExistsException`, which is not what these tests are about.
async fn store_table(router: &MultiServiceRouter, table: &str) {
    let (status, parsed) = call(
        router,
        "CreateDatabase",
        &json!({ "DatabaseInput": { "Name": DATABASE } }),
    )
    .await;
    assert!(
        status == 200 || error_code(&parsed).ends_with("AlreadyExistsException"),
        "CreateDatabase must answer 200 or report the database is already stored, got {status} \
         with {parsed}"
    );

    let client = crate::wire::s3_client(router);
    // The bucket is shared by every table of this suite, so the create of an existing one is
    // no failure.
    let _ = client.create_bucket().bucket(DATA_BUCKET).send().await;
    client
        .put_object()
        .bucket(DATA_BUCKET)
        .key(format!("{table}/rows.csv"))
        .body(aws_sdk_s3::primitives::ByteStream::from(
            ROWS.as_bytes().to_vec(),
        ))
        .send()
        .await
        .unwrap_or_else(|error| panic!("the data of {table} must be staged, got {error:?}"));

    ok(
        router,
        "CreateTable",
        &json!({
            "DatabaseName": DATABASE,
            "TableInput": {
                "Name": table,
                "TableType": "EXTERNAL_TABLE",
                "StorageDescriptor": {
                    "Location": format!("s3://{DATA_BUCKET}/{table}/"),
                    "Columns": [
                        { "Name": "id", "Type": "string" },
                        { "Name": "status", "Type": "string" },
                    ],
                },
            },
        }),
    )
    .await;
}

/// Store a data quality ruleset under `name`, whose rules are `rules`.
async fn store_ruleset(router: &MultiServiceRouter, name: &str, rules: &[&str]) {
    ok(
        router,
        "CreateDataQualityRuleset",
        &json!({
            "Name": name,
            "Ruleset": format!("Rules = [\n    {}\n]", rules.join(",\n    ")),
        }),
    )
    .await;
}

/// Start an evaluation run of `rulesets` over `table` and answer the `RunId` it reports.
async fn start_run(router: &MultiServiceRouter, table: &str, rulesets: &[&str]) -> String {
    let started = ok(
        router,
        "StartDataQualityRulesetEvaluationRun",
        &json!({
            "DataSource": { "GlueTable": { "DatabaseName": DATABASE, "TableName": table } },
            "Role": ROLE,
            "RulesetNames": rulesets,
        }),
    )
    .await;
    started
        .get("RunId")
        .and_then(Value::as_str)
        .unwrap_or_else(|| {
            panic!("StartDataQualityRulesetEvaluationRun must answer a RunId, got {started}")
        })
        .to_string()
}

/// Make the terminal status the clock owes every unsettled run due, so the runs below reach it
/// without this test waiting on the wall clock. The transition is owed by the clock, so moving
/// its due instant is the same thing as the instant arriving.
fn make_terminal_status_due(engine: &Arc<engine::InMemoryEngine>) {
    let state = engine.state::<ComAmazonawsGlueAwsglueState>();
    let mut store = state.lock();
    let past = SystemTime::now() - Duration::from_secs(1);
    for run in &mut store.data_quality_ruleset_evaluation_runs {
        if run.settles_at.is_some() {
            run.settles_at = Some(past);
        }
    }
}

/// The result ids this account holds, read straight off the store — so a test can see whether
/// a call MATERIALISED the results a finished run owed without reading them through another
/// operation that would materialise them itself.
fn stored_result_ids(engine: &Arc<engine::InMemoryEngine>) -> Vec<String> {
    let state = engine.state::<ComAmazonawsGlueAwsglueState>();
    let store = state.lock();
    store
        .data_quality_results
        .iter()
        .map(|result| result.id.clone())
        .collect()
}

/// What `GetDataQualityRulesetEvaluationRun` reports for one run.
async fn get_run(router: &MultiServiceRouter, run_id: &str) -> Value {
    ok(
        router,
        "GetDataQualityRulesetEvaluationRun",
        &json!({ "RunId": run_id }),
    )
    .await
}

/// The result ids a finished run reports, in the order it reports them.
fn result_ids(run: &Value) -> Vec<String> {
    run.get("ResultIds")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("a finished run must report its ResultIds, got {run}"))
        .iter()
        .map(|id| {
            id.as_str()
                .unwrap_or_else(|| panic!("ResultIds holds strings, got {id}"))
                .to_string()
        })
        .collect()
}

/// One `BatchGetDataQualityResult` call that must succeed.
async fn batch_get(router: &MultiServiceRouter, result_ids: &[String]) -> Value {
    ok(
        router,
        "BatchGetDataQualityResult",
        &json!({ "ResultIds": result_ids }),
    )
    .await
}

/// What `GetDataQualityResult` reports for one result.
async fn get_result(router: &MultiServiceRouter, result_id: &str) -> Value {
    ok(
        router,
        "GetDataQualityResult",
        &json!({ "ResultId": result_id }),
    )
    .await
}

/// How many publishes this suite has made: the source of the `ClientToken`
/// [`publish_result`] fills in, so two publishes are never read as each other's retry.
static PUBLISHES: AtomicU64 = AtomicU64::new(0);

/// Publish one data quality result through `PublishDataQualityResultV2` and answer the
/// `ResultId` it minted — the other family of this account's one result namespace.
///
/// The `ClientToken` the publish requires is filled in per call, a fresh one each time, as an
/// SDK fills an `@idempotencyToken` member — so two publishes of one test are never read as
/// each other's retry.
async fn publish_result(router: &MultiServiceRouter, request: &Value) -> String {
    let mut body = request.clone();
    if body.get("ClientToken").is_none() {
        let minted = PUBLISHES.fetch_add(1, Ordering::Relaxed);
        body["ClientToken"] = json!(format!("batch-suite-token-{minted}"));
    }
    let published = ok(router, "PublishDataQualityResultV2", &body).await;
    published
        .get("ResultId")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("the publish must answer a ResultId, got {published}"))
        .to_string()
}

/// Whole seconds since the epoch, `offset` seconds from now — for the execution window a
/// publish states. The offsets below are an hour wide, so nothing here depends on how fast the
/// host runs.
fn epoch_seconds(offset: i64) -> i64 {
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    i64::try_from(now).unwrap_or(i64::MAX).saturating_add(offset)
}

/// The results one answer reports, in the order it reports them.
fn batched_results(body: &Value) -> Vec<Value> {
    body.get("Results")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("the batch must report a Results list, got {body}"))
        .clone()
}

/// The `ResultId` of every result one answer reports, in the order it reports them.
fn batched_result_ids(body: &Value) -> Vec<String> {
    batched_results(body)
        .iter()
        .map(|result| {
            result
                .get("ResultId")
                .and_then(Value::as_str)
                .unwrap_or_else(|| panic!("every batched result carries a ResultId, got {result}"))
                .to_string()
        })
        .collect()
}

/// The ids one answer reports as misses: the member is left out when none missed — its own
/// `length 1..100` admits no empty list — so an absent member is no miss rather than a fault,
/// which [`the_two_reported_lists_carry_the_modeled_empty_forms`] pins on its own.
fn missing_ids(body: &Value) -> Vec<String> {
    if body.get("ResultsNotFound").is_none() {
        return Vec::new();
    }
    string_list(body, "ResultsNotFound")
}

/// An address of a result nothing minted: inside the grammar the member declares and the
/// length it admits, so it reaches the lookup and is reported as the absence it is.
fn unknown_id(token: &str) -> String {
    format!("no-such-result-{token}")
}

/// The catalog state and the results every test below reads: two runs over two tables, the
/// first evaluating two rulesets and the second one, each ruleset's rules satisfied by a
/// different part of the staged rows — so the batch spans results of several runs, several
/// rulesets and several scores.
///
/// Answers the result ids in the order the runs reported them.
async fn published_results(
    router: &MultiServiceRouter,
    engine: &Arc<engine::InMemoryEngine>,
) -> Vec<String> {
    store_table(router, TABLE).await;
    store_table(router, OTHER_TABLE).await;
    store_ruleset(router, RULESET, &["RowCount = 3", "ColumnExists \"id\""]).await;
    store_ruleset(router, OTHER_RULESET, &["RowCount = 3", "IsUnique \"status\""]).await;
    store_ruleset(router, THIRD_RULESET, &["RowCount = 4"]).await;

    let first = start_run(router, TABLE, &[RULESET, OTHER_RULESET]).await;
    let second = start_run(router, OTHER_TABLE, &[THIRD_RULESET]).await;
    make_terminal_status_due(engine);

    let mut ids = result_ids(&get_run(router, &first).await);
    ids.extend(result_ids(&get_run(router, &second).await));
    assert_eq!(
        ids.len(),
        3,
        "the two runs must publish one result per ruleset they evaluated, got {ids:?}"
    );
    ids
}

// ---------------------------------------------------------------------------
// Every requested id lands in exactly one of the two lists
// ---------------------------------------------------------------------------

/// One row of the batch table: the case name, the ids the request asks for, the ids the
/// `Results` list must carry, and the ids `ResultsNotFound` must carry.
type BatchCase<'a> = (&'a str, Vec<String>, Vec<String>, Vec<String>);

/// Each requested id is reported exactly once — as a result or as a miss — in the order asked,
/// and the answer is repeatable.
///
/// The rows differ along the batch's size, how many of its ids are stored, where the misses sit
/// (first, last, interleaved), whether an id repeats, and whether the batch stands at the
/// modelled ceiling. The recorded reference case — a batch of ids read back off a result
/// surface — is the "every id stored" row.
#[tokio::test]
async fn every_requested_result_id_is_reported_exactly_once() {
    let (router, engine) = emulator_with_engine();
    let stored = published_results(&router, &engine).await;

    let absent: Vec<String> = (0..3)
        .map(|index| unknown_id(&format!("{index}")))
        .collect();
    // A batch standing exactly at the modelled ceiling: every stored result plus enough ids
    // nothing minted to fill it.
    let ceiling: Vec<String> = stored
        .iter()
        .cloned()
        .chain(
            (0..MAX_RESULT_IDS - stored.len())
                .map(|index| unknown_id(&format!("filler-{index:03}"))),
        )
        .collect();

    let cases: Vec<BatchCase> = vec![
        (
            "one stored id, the smallest batch the model admits",
            vec![stored[0].clone()],
            vec![stored[0].clone()],
            vec![],
        ),
        (
            "two stored ids beside a miss",
            vec![stored[0].clone(), stored[1].clone(), absent[0].clone()],
            vec![stored[0].clone(), stored[1].clone()],
            vec![absent[0].clone()],
        ),
        (
            // The recorded case.
            "every id stored",
            stored.clone(),
            stored.clone(),
            vec![],
        ),
        ("no id stored", absent.clone(), vec![], absent.clone()),
        (
            "the miss comes first",
            vec![absent[0].clone(), stored[2].clone()],
            vec![stored[2].clone()],
            vec![absent[0].clone()],
        ),
        (
            "the miss comes last",
            vec![stored[2].clone(), absent[1].clone()],
            vec![stored[2].clone()],
            vec![absent[1].clone()],
        ),
        (
            "misses interleaved with hits",
            vec![
                absent[0].clone(),
                stored[0].clone(),
                absent[1].clone(),
                stored[2].clone(),
                absent[2].clone(),
            ],
            vec![stored[0].clone(), stored[2].clone()],
            vec![absent[0].clone(), absent[1].clone(), absent[2].clone()],
        ),
        (
            // One answer per requested id, not per distinct id.
            "a repeated stored id",
            vec![stored[1].clone(), stored[1].clone()],
            vec![stored[1].clone(), stored[1].clone()],
            vec![],
        ),
        (
            "a repeated unknown id",
            vec![absent[2].clone(), absent[2].clone()],
            vec![],
            vec![absent[2].clone(), absent[2].clone()],
        ),
        (
            "a batch at the modelled ceiling",
            ceiling.clone(),
            stored.clone(),
            ceiling[stored.len()..].to_vec(),
        ),
    ];

    for (case, requested, expected_results, expected_missing) in &cases {
        let body = batch_get(&router, requested).await;

        let reported = batched_result_ids(&body);
        assert_eq!(
            &reported, expected_results,
            "case {case:?}: expected Results {expected_results:?}, got {reported:?} in {body}"
        );
        let missing = missing_ids(&body);
        assert_eq!(
            &missing, expected_missing,
            "case {case:?}: expected ResultsNotFound {expected_missing:?}, got {missing:?} in \
             {body}"
        );
        assert_eq!(
            body.get("ResultsNotFound").is_some(),
            !expected_missing.is_empty(),
            "case {case:?}: ResultsNotFound is reported exactly when some id missed, got {body}"
        );
        // The two lists together account for every requested id, once each.
        assert_eq!(
            reported.len() + missing.len(),
            requested.len(),
            "case {case:?}: every requested id must be reported exactly once, got {body}"
        );

        // A read does not change what the next caller sees: the same batch answers the same
        // thing, and every stored result is still readable through the single-result read.
        let again = batch_get(&router, requested).await;
        assert_eq!(
            again, body,
            "case {case:?}: the batch read must be repeatable, got {again}"
        );
        for id in &stored {
            let single = get_result(&router, id).await;
            assert_eq!(
                single.get("ResultId").and_then(Value::as_str),
                Some(id.as_str()),
                "case {case:?}: the batch read must not have touched {id:?}, got {single}"
            );
        }
    }
}

/// A batch that resolves none of its ids reports an EMPTY `Results` list rather than leaving
/// the `@required` member out, and one that resolves all of them leaves `ResultsNotFound` out
/// rather than reporting it empty — the member's own `length 1..100` admits no empty list.
#[tokio::test]
async fn the_two_reported_lists_carry_the_modeled_empty_forms() {
    let (router, engine) = emulator_with_engine();
    let stored = published_results(&router, &engine).await;

    let all_missing = batch_get(&router, &[unknown_id("none-of-these")]).await;
    assert_eq!(
        batched_results(&all_missing),
        Vec::<Value>::new(),
        "case no id resolved: Results is required, so it is reported empty, got {all_missing}"
    );

    let none_missing = batch_get(&router, &stored).await;
    assert!(
        none_missing.get("ResultsNotFound").is_none(),
        "case every id resolved: no id missed, so ResultsNotFound is left out, got {none_missing}"
    );
}

// ---------------------------------------------------------------------------
// What the batch reports is what the single-result read reports
// ---------------------------------------------------------------------------

/// A result the batch reports is member for member the result `GetDataQualityResult` reports
/// for the same id — the batch is a different addressing mode over one stored result, not a
/// second projection of it.
///
/// The rows are the results of two runs over two tables and three rulesets, so the agreement is
/// asserted over results differing in their ruleset, their data source and their score.
#[tokio::test]
async fn a_batched_result_is_the_result_the_single_read_reports() {
    let (router, engine) = emulator_with_engine();
    let stored = published_results(&router, &engine).await;

    let body = batch_get(&router, &stored).await;
    let reported = batched_results(&body);
    assert_eq!(
        reported.len(),
        stored.len(),
        "every stored id must be reported, got {body}"
    );
    for (index, result) in reported.iter().enumerate() {
        let case = format!("result {index} of {}", stored.len());
        let single = get_result(&router, &stored[index]).await;
        assert_eq!(
            result, &single,
            "case {case:?}: expected the single read's result {single}, got {result}"
        );
        // Every member the projection computes is reported, so the agreement above is over a
        // populated result rather than over two empty ones.
        for member in ["ResultId", "RulesetName", "RulesetEvaluationRunId", "Score"] {
            assert!(
                result.get(member).is_some(),
                "case {case:?}: a reported result carries {member}, got {result}"
            );
        }
        let rules = result
            .get("RuleResults")
            .and_then(Value::as_array)
            .unwrap_or_else(|| panic!("case {case:?}: a reported result carries RuleResults, got {result}"));
        assert!(
            !rules.is_empty(),
            "case {case:?}: the ruleset that produced it declared rules, got {result}"
        );
    }
}

// ---------------------------------------------------------------------------
// The batch materialises only what the clock already owed
// ---------------------------------------------------------------------------

/// The batch read publishes the results of a run whose terminal status the clock had ALREADY
/// made due — the one write a read makes — and reports them; while that status is not yet owed,
/// no result exists for it to report.
#[tokio::test]
async fn the_batch_read_publishes_only_the_results_the_clock_owed() {
    let (router, engine) = emulator_with_engine();
    store_table(&router, TABLE).await;
    store_ruleset(&router, RULESET, &["RowCount = 3"]).await;
    let run = start_run(&router, TABLE, &[RULESET]).await;

    // The run is still in flight, so it has published nothing — and a batch read of an id
    // nothing minted neither publishes a result nor invents one.
    assert_eq!(
        stored_result_ids(&engine),
        Vec::<String>::new(),
        "a run still in flight has published no result"
    );
    let in_flight = batch_get(&router, &[unknown_id("while-in-flight")]).await;
    assert_eq!(
        batched_results(&in_flight),
        Vec::<Value>::new(),
        "a batch read must publish no result of a run still in flight, got {in_flight}"
    );
    assert_eq!(
        stored_result_ids(&engine),
        Vec::<String>::new(),
        "a batch read of an unknown id must leave the store alone"
    );

    // Once the clock owes the run its terminal status, the batch read itself materialises the
    // results that status publishes.
    make_terminal_status_due(&engine);
    let settled = batch_get(&router, &[unknown_id("after-the-clock")]).await;
    assert_eq!(
        batched_results(&settled),
        Vec::<Value>::new(),
        "the id asked for is still unknown, got {settled}"
    );
    let published = stored_result_ids(&engine);
    assert_eq!(
        published.len(),
        1,
        "the batch read must publish the result the settled run produced, got {published:?}"
    );

    // And that result is what the batch reports for the id the run names.
    let reported = batch_get(&router, &published).await;
    assert_eq!(
        batched_result_ids(&reported),
        published,
        "the published result must be readable through the batch, got {reported}"
    );
    assert_eq!(
        result_ids(&get_run(&router, &run).await),
        published,
        "the run must name the result the batch read published, got {published:?}"
    );
}

// ---------------------------------------------------------------------------
// The modelled bounds and the member's grammar are refused, not reported as a miss
// ---------------------------------------------------------------------------

/// An id at each published bound is SERVED — reported as a result or as a miss — while an id
/// outside the modelled `length 1..255`, a batch outside the modelled `length 1..100`, an id
/// outside the grammar `HashString` declares and an absent `@required` member are each refused:
/// none of them addresses a result, so each is a bad request rather than an absence.
///
/// Source for both bounds: `smithy_query(query="shape",shape="DataQualityResultIds")` — the
/// list is `length 1..100` and its member targets `HashString`, `length 1..255` with
/// `pattern ^[\u0020-\uD7FF\uE000-\uFFFD\uD800\uDC00-\uDBFF\uDFFF\t]*$`, which admits a tab
/// and no other character below U+0020.
#[tokio::test]
async fn result_ids_outside_the_modeled_bounds_are_refused() {
    let (router, engine) = emulator_with_engine();
    let stored = published_results(&router, &engine).await;

    // At each published element bound an id of the grammar is a legal address, so it is simply
    // unknown — reported as a miss rather than refused.
    for length in [MIN_RESULT_ID_LENGTH, MAX_RESULT_ID_LENGTH] {
        let id = "r".repeat(length);
        let body = batch_get(&router, std::slice::from_ref(&id)).await;
        assert_eq!(
            string_list(&body, "ResultsNotFound"),
            vec![id.clone()],
            "case an id of {length} characters: a legal but unknown id is a miss, got {body}"
        );
        assert!(
            batched_results(&body).is_empty(),
            "case an id of {length} characters: no result is stored under it, got {body}"
        );
    }

    // A batch at each published list bound is served: the smallest the model admits, and the
    // largest.
    for size in [MIN_RESULT_IDS, MAX_RESULT_IDS] {
        let ids: Vec<String> = (0..size)
            .map(|index| unknown_id(&format!("bounded-{index:03}")))
            .collect();
        let body = batch_get(&router, &ids).await;
        assert_eq!(
            string_list(&body, "ResultsNotFound"),
            ids,
            "case a batch of {size} unknown ids: all of them miss, got {body}"
        );
    }

    // One past each bound is refused, and so is a request naming no `ResultIds` at all.
    let over_ceiling: Vec<String> = (0..=MAX_RESULT_IDS)
        .map(|index| unknown_id(&format!("over-{index:03}")))
        .collect();
    let refusals: Vec<(&str, Value)> = vec![
        (
            "an empty batch, one below the list's minimum",
            json!({ "ResultIds": [] }),
        ),
        ("one id too many", json!({ "ResultIds": over_ceiling })),
        ("an empty id", json!({ "ResultIds": [""] })),
        (
            "an id of 256 characters",
            json!({ "ResultIds": ["r".repeat(MAX_RESULT_ID_LENGTH + 1)] }),
        ),
        (
            "a stored id beside an over-long one",
            json!({ "ResultIds": [stored[0].clone(), "r".repeat(MAX_RESULT_ID_LENGTH + 1)] }),
        ),
        ("no ResultIds member at all", json!({})),
    ];

    for (case, body) in &refusals {
        let (status, answer) = call(&router, "BatchGetDataQualityResult", body).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400, got {status} with {answer}"
        );
        assert!(
            !error_code(&answer).is_empty(),
            "case {case:?}: the refusal must name an error, got {answer}"
        );
    }

    // An id outside the member's own grammar is this operation's modelled
    // `InvalidInputException`: what is malformed is the request's `ResultIds`, so ONE such
    // element refuses the whole batch even beside an id a result IS stored under.
    let malformed: Vec<(&str, Vec<String>)> = vec![
        ("an id carrying a newline", vec!["result\nid".to_string()]),
        (
            "an id carrying a carriage return",
            vec!["result\rid".to_string()],
        ),
        (
            "a stored id beside one carrying a control character",
            vec![stored[0].clone(), "result\u{1}id".to_string()],
        ),
    ];
    for (case, ids) in &malformed {
        let (status, answer) = call(
            &router,
            "BatchGetDataQualityResult",
            &json!({ "ResultIds": ids }),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400, got {status} with {answer}"
        );
        assert!(
            error_code(&answer).ends_with("InvalidInputException"),
            "case {case:?}: expected InvalidInputException, got {} in {answer}",
            error_code(&answer)
        );
    }

    // A tab IS inside that grammar, so an id carrying one addresses a result — and simply
    // misses.
    let with_tab = "result\tid".to_string();
    let body = batch_get(&router, std::slice::from_ref(&with_tab)).await;
    assert_eq!(
        string_list(&body, "ResultsNotFound"),
        vec![with_tab],
        "case an id carrying a tab: the grammar admits a tab, so the id is a miss, got {body}"
    );

    // The refusals above refuse the request and not the whole operation: the stored result is
    // still served.
    let body = batch_get(&router, &stored[..1]).await;
    assert_eq!(
        batched_result_ids(&body),
        vec![stored[0].clone()],
        "a well-formed batch must still be served after a refused one, got {body}"
    );
}

// ---------------------------------------------------------------------------
// One result namespace per account, whichever surface recorded the result
// ---------------------------------------------------------------------------

/// A result a client PUBLISHED is a data quality result of this account, so it is addressed by
/// its `ResultId` through the same reads as a result one of this service's evaluation runs
/// produced: the batch reports it, the single read reports exactly the same thing, and the
/// listing lists it beside the evaluated ones.
///
/// The rows differ along how much the publish carries — the smallest request the model admits
/// against one stating its ruleset, its execution window, per-rule metrics, analyzer results
/// and aggregated metrics — because the members a publish carries nothing for are left out of
/// the answer rather than filled with a value nothing published.
#[tokio::test]
async fn a_published_result_is_read_back_beside_an_evaluated_one() {
    let (router, engine) = emulator_with_engine();
    let evaluated = published_results(&router, &engine).await;

    let publishes: Vec<(&str, Value)> = vec![
        (
            "the smallest publish the model admits",
            json!({
                "Dimensions": { "cluster": "cluster-1" },
                "EvaluationContext": "ctx-smallest",
                "Score": 0.5,
                "RuleResults": [],
            }),
        ),
        (
            "a publish stating its ruleset, its execution window and its answers",
            json!({
                "Dimensions": { "cluster": "cluster-2", "application": "app-7" },
                "EvaluationContext": "ctx-rules",
                "RulesetName": "published-orders-ruleset",
                "Score": 0.5,
                "ExecutionStartedOn": epoch_seconds(-3600),
                "ExecutionCompletedOn": epoch_seconds(-3540),
                "RuleResults": [
                    {
                        "Name": "Rule_1",
                        "Description": "RowCount > 0",
                        "Result": "PASS",
                        "EvaluatedMetrics": { "Dataset.*.RowCount": 20.0 },
                    },
                    {
                        "Name": "Rule_2",
                        "Description": "IsComplete \"note\"",
                        "Result": "FAIL",
                        "EvaluatedMetrics": { "Column.note.Completeness": 0.5 },
                    },
                ],
                "AnalyzerResults": [{
                    "Name": "RowCount",
                    "EvaluatedMetrics": { "Dataset.*.RowCount": 20.0 },
                }],
                "AggregatedMetrics": {
                    "TotalRowsProcessed": 20.0,
                    "TotalRulesProcessed": 2.0,
                    "TotalRulesPassed": 1.0,
                    "TotalRulesFailed": 1.0,
                },
            }),
        ),
    ];

    let mut published: Vec<(&str, Value, String)> = Vec::new();
    for (case, request) in &publishes {
        let id = publish_result(&router, request).await;
        published.push((case, request.clone(), id));
    }

    // One batch spanning both families, an id nothing minted among them: every requested id is
    // reported once, in the order asked.
    let absent = unknown_id("across-the-families");
    let requested: Vec<String> = vec![
        evaluated[0].clone(),
        published[0].2.clone(),
        absent.clone(),
        published[1].2.clone(),
    ];
    let body = batch_get(&router, &requested).await;
    assert_eq!(
        batched_result_ids(&body),
        vec![
            evaluated[0].clone(),
            published[0].2.clone(),
            published[1].2.clone()
        ],
        "a batch must report a published result beside an evaluated one, got {body}"
    );
    assert_eq!(
        string_list(&body, "ResultsNotFound"),
        vec![absent],
        "only the id nothing minted misses, got {body}"
    );

    let reported = batched_results(&body);
    for (case, request, id) in &published {
        let answer = reported
            .iter()
            .find(|result| result.get("ResultId").and_then(Value::as_str) == Some(id.as_str()))
            .unwrap_or_else(|| panic!("case {case:?}: the batch must report {id}, got {body}"));

        // The batch and the single read are two addressing modes over one stored result.
        let single = get_result(&router, id).await;
        assert_eq!(
            answer, &single,
            "case {case:?}: expected the single read's result {single}, got {answer}"
        );

        // What the publish stated is what the read serves.
        assert_eq!(
            answer.get("EvaluationContext"),
            request.get("EvaluationContext"),
            "case {case:?}: the published evaluation context must be reported, got {answer}"
        );
        assert_eq!(
            answer.get("Score").and_then(Value::as_f64),
            request.get("Score").and_then(Value::as_f64),
            "case {case:?}: the published score must be reported, got {answer}"
        );
        let sent_rules = request
            .get("RuleResults")
            .and_then(Value::as_array)
            .map(Vec::len)
            .unwrap_or_default();
        assert_eq!(
            answer
                .get("RuleResults")
                .and_then(Value::as_array)
                .map(Vec::len),
            Some(sent_rules),
            "case {case:?}: every published rule answer must be reported, got {answer}"
        );
        // A member the publish stated is reported; one it does not state is left out rather
        // than invented.
        for member in ["RulesetName", "AnalyzerResults", "AggregatedMetrics"] {
            assert_eq!(
                answer.get(member).is_some(),
                request.get(member).is_some(),
                "case {case:?}: {member} is reported exactly when the publish stated it, got \
                 {answer}"
            );
        }
        assert_eq!(
            answer.get("StartedOn").and_then(Value::as_f64),
            request.get("ExecutionStartedOn").and_then(Value::as_f64),
            "case {case:?}: StartedOn is the instant the publish stated its execution started \
             at, got {answer}"
        );
        assert_eq!(
            answer.get("CompletedOn").and_then(Value::as_f64),
            request.get("ExecutionCompletedOn").and_then(Value::as_f64),
            "case {case:?}: CompletedOn is the instant the publish stated its execution \
             completed at, got {answer}"
        );
        // A publish names no catalog table, no run of this service, no job and no profile, so
        // none of those members carries anything.
        for member in [
            "DataSource",
            "RulesetEvaluationRunId",
            "JobName",
            "JobRunId",
            "ProfileId",
            "EvaluationRunMode",
            "DataQualityEvaluationConfig",
        ] {
            assert!(
                answer.get(member).is_none(),
                "case {case:?}: a published result carries no {member}, got {answer}"
            );
        }
    }

    // "Returns all data quality execution results for your account": the listing of the
    // namespace reports both families.
    let listing = ok(&router, "ListDataQualityResults", &json!({})).await;
    let listed: Vec<String> = listing
        .get("Results")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("the listing must report Results, got {listing}"))
        .iter()
        .map(|result| {
            result
                .get("ResultId")
                .and_then(Value::as_str)
                .unwrap_or_else(|| panic!("every listed result carries a ResultId, got {result}"))
                .to_string()
        })
        .collect();
    for id in evaluated
        .iter()
        .chain(published.iter().map(|(_, _, id)| id))
    {
        assert!(
            listed.contains(id),
            "the listing of this account's results must list {id}, got {listed:?}"
        );
    }

    // The V2 reads stay the published-result surface: they report the dimensions identifying
    // where an evaluation ran, which a result one of this service's runs produced carries none
    // of, so such an id is no published result.
    let v2 = ok(
        &router,
        "BatchGetDataQualityResultV2",
        &json!({ "ResultIds": [evaluated[0].clone(), published[0].2.clone()] }),
    )
    .await;
    assert_eq!(
        string_list(&v2, "ResultsNotFound"),
        vec![evaluated[0].clone()],
        "an evaluated result is no published result, got {v2}"
    );
    assert_eq!(
        batched_result_ids(&v2),
        vec![published[0].2.clone()],
        "the published result is still served by the V2 batch, got {v2}"
    );
}

/// A publish states its own execution instants, and `Timestamp` carries no range — so an
/// instant before the epoch or far beyond what this host's clock can state is a value the
/// model admits. Such a result is still recorded, still addressable through the batch and the
/// single read, and still listed: an instant the clock cannot hold is no reason to refuse a
/// read of the namespace.
///
/// The rows are the epoch itself, one second before it, and an instant beyond any the clock
/// can state.
#[tokio::test]
async fn a_publish_stating_an_extreme_execution_instant_is_still_read_back() {
    let (router, _engine) = emulator_with_engine();

    // (case, the ExecutionStartedOn the publish states)
    let cases: [(&str, i64); 3] = [
        ("the epoch itself", 0),
        ("one second before the epoch", -1),
        ("an instant beyond any the clock can state", 9_007_199_254_740_991),
    ];

    for (case, started_on) in &cases {
        let id = publish_result(
            &router,
            &json!({
                "Dimensions": { "cluster": "cluster-extreme" },
                "EvaluationContext": format!("ctx-{started_on}"),
                "Score": 1.0,
                "ExecutionStartedOn": started_on,
                "RuleResults": [{ "Name": "Rule_1", "Result": "PASS" }],
            }),
        )
        .await;

        let body = batch_get(&router, std::slice::from_ref(&id)).await;
        assert_eq!(
            batched_result_ids(&body),
            vec![id.clone()],
            "case {case:?}: the published result must be addressable, got {body}"
        );
        let single = get_result(&router, &id).await;
        assert_eq!(
            batched_results(&body).first(),
            Some(&single),
            "case {case:?}: expected the single read's result {single}, got {body}"
        );
        assert_eq!(
            single.get("StartedOn").and_then(Value::as_f64),
            Some(*started_on as f64),
            "case {case:?}: the instant the publish stated must be reported, got {single}"
        );

        let listing = ok(&router, "ListDataQualityResults", &json!({})).await;
        let listed = listing
            .get("Results")
            .and_then(Value::as_array)
            .unwrap_or_else(|| panic!("case {case:?}: the listing must report Results, got {listing}"));
        assert!(
            listed.iter().any(|result| {
                result.get("ResultId").and_then(Value::as_str) == Some(id.as_str())
            }),
            "case {case:?}: the listing must list {id}, got {listing}"
        );
    }
}
