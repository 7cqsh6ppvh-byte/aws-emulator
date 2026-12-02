// SPDX-License-Identifier: CC0-1.0

//! What the data quality RULE RECOMMENDATION run surface answers with: the cancel's own
//! answer, and the data source a read echoes.
//!
//! RULE 1 — a cancel ANSWERS the run it stopped: `CancelDataQualityRuleRecommendationRun`
//! reports the `RunId` the request addressed and the `TaskStatusType` the run is in now that
//! the cancel has been applied, so a caller learns which run was cancelled and what it came
//! to without a second read. The status it reports is the status the single-run read reports
//! at that instant, whichever one that is — the transient `STOPPING` of a run still draining,
//! or the terminal status an already-finished run was left in.
//!
//! RULE 2 — a read that ECHOES a data source reports the table as the service resolved it:
//! `CatalogId` is optional on both members a `DataSource` can carry and defaults to the
//! caller's account id ("If none is provided, the Amazon Web Services account ID is used by
//! default"), so the echo names the catalog the table was resolved under rather than leaving
//! a client to guess it; and the nested table structure carries the awsJson1.1 type
//! discriminator `__type`, its own Smithy shape name, the same tag the Data Catalog writes
//! onto the nested structures it answers with (`PrincipalPermissions`, `ErrorDetail`), so a
//! client dispatching on the tag can tell which kind of table the data source carries.
//!
//! Every call goes over the wire through the shared [`crate::wire`] harness, so what is
//! asserted is HTTP behaviour and not a direct call into a handler.
//!
//! The tables below differ along what the rules generalise over: the status the run is in
//! when the cancel reaches it (in flight, draining, already stopped, already succeeded),
//! which member of the `DataSource` carries the table, whether the start stated a
//! `CatalogId` and which one, and which read serves the echo (the single-run read and the
//! listing).

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use service_com_amazonaws_glue_awsglue::state::{
    ComAmazonawsGlueAwsglueState, DATA_QUALITY_GLUE_TABLE_TYPE_TAG, DATA_QUALITY_RUN_STATE_STOPPED,
    DATA_QUALITY_RUN_STATE_STOPPING, DATA_QUALITY_RUN_STATE_SUCCEEDED, GLUE_TABLE_TYPE_TAG,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::wire::{call, emulator_on, error_code, ok, ACCOUNT_ID};

/// The IAM role every start below names.
const ROLE: &str = "arn:aws:iam::000000000000:role/glue-data-quality-role";

/// A catalog id that is NOT this emulator's account: a start may address a table under the
/// catalog of another account, and what it stated is what the echo keeps.
const OTHER_CATALOG: &str = "210987654321";

/// An emulator plus the engine it runs on, so a test can move the due instants the run
/// lifecycle turns on instead of waiting for them.
fn emulator_with_engine() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    (emulator_on(engine.clone()), engine)
}

/// Move the due instant of every unsettled run to `at`, so a test can hold the transient
/// window open or make the owed transition due without waiting for the clock.
fn set_due_instant(engine: &Arc<engine::InMemoryEngine>, at: SystemTime) {
    let state = engine.state::<ComAmazonawsGlueAwsglueState>();
    let mut store = state.lock();
    for run in &mut store.data_quality_rule_recommendation_runs {
        if run.settles_at.is_some() {
            run.settles_at = Some(at);
        }
    }
}

/// An instant far enough out that no owed transition falls due during a test.
fn far_future() -> SystemTime {
    SystemTime::now() + Duration::from_secs(3600)
}

/// An instant already past, so the next call settles what the clock owed.
fn already_past() -> SystemTime {
    SystemTime::now() - Duration::from_secs(1)
}

/// Store `database` holding `table` with one column, tolerating a database a previous row
/// created.
async fn store_table(router: &MultiServiceRouter, database: &str, table: &str) {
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
                "StorageDescriptor": {
                    "Location": format!("s3://bucket/{table}/"),
                    "Columns": [{ "Name": "payload", "Type": "string" }],
                },
            },
        }),
    )
    .await;
}

/// Start a run over `data_source` and answer the `RunId` it reports.
async fn start_run(router: &MultiServiceRouter, data_source: &Value) -> String {
    let started = ok(
        router,
        "StartDataQualityRuleRecommendationRun",
        &json!({ "DataSource": data_source, "Role": ROLE }),
    )
    .await;
    started
        .get("RunId")
        .and_then(Value::as_str)
        .unwrap_or_else(|| {
            panic!("StartDataQualityRuleRecommendationRun must answer a RunId, got {started}")
        })
        .to_string()
}

/// What the single-run read reports for `run_id`.
async fn get_run(router: &MultiServiceRouter, run_id: &str) -> Value {
    ok(
        router,
        "GetDataQualityRuleRecommendationRun",
        &json!({ "RunId": run_id }),
    )
    .await
}

/// Cancel `run_id` and answer the body the cancel reported.
async fn cancel_run(router: &MultiServiceRouter, run_id: &str) -> Value {
    ok(
        router,
        "CancelDataQualityRuleRecommendationRun",
        &json!({ "RunId": run_id }),
    )
    .await
}

/// A string member of an answer, or a panic naming what came instead.
fn text(case: &str, body: &Value, member: &str) -> String {
    body.get(member)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: expected a {member} member, got {body}"))
        .to_string()
}

// ---------------------------------------------------------------------------
// RULE 1: the cancel answers the run it stopped and the status it left it in
// ---------------------------------------------------------------------------

/// The cancel reports the addressed `RunId` and the status that run is in afterwards — the
/// same status the single-run read reports at that instant.
///
/// The rows differ along the status the run is in when the cancel reaches it: one still in
/// flight (the cancel moves it into the transient `STOPPING`), one already draining (a second
/// cancel of a run that has not finished draining), one whose stop the clock has already
/// made due (`STOPPED`, a terminal status the cancel leaves alone) and one that had already
/// finished successfully (`SUCCEEDED`, likewise left alone). The recorded reference case —
/// cancel a run that is in flight — is the first row.
#[tokio::test]
async fn a_cancel_answers_the_run_it_stopped_and_its_resulting_status() {
    // (case, how many times the run is cancelled, whether the owed transition is made due
    //  before the LAST cancel, the status the cancel must report)
    let rows: &[(&str, usize, bool, &str)] = &[
        (
            "a run still in flight",
            1,
            false,
            DATA_QUALITY_RUN_STATE_STOPPING,
        ),
        (
            "a run already draining",
            2,
            false,
            DATA_QUALITY_RUN_STATE_STOPPING,
        ),
        (
            "a run whose stop the clock has already made due",
            2,
            true,
            DATA_QUALITY_RUN_STATE_STOPPED,
        ),
    ];

    for (case, cancels, settle_before_last, expected_status) in rows {
        let (router, engine) = emulator_with_engine();
        store_table(&router, "dq_db", "events").await;
        // Hold the owed transition open, so the run is cancelled while it is still in flight.
        let run_id = start_run(
            &router,
            &json!({ "GlueTable": { "DatabaseName": "dq_db", "TableName": "events" } }),
        )
        .await;
        set_due_instant(&engine, far_future());

        let mut answered = Value::Null;
        for round in 1..=*cancels {
            if round == *cancels && *settle_before_last {
                set_due_instant(&engine, already_past());
            }
            answered = cancel_run(&router, &run_id).await;
        }

        assert_eq!(
            text(case, &answered, "RunId"),
            run_id,
            "case {case:?}: the cancel must answer the run it was given, got {answered}"
        );
        assert_eq!(
            text(case, &answered, "Status"),
            *expected_status,
            "case {case:?}: expected the cancel to report {expected_status}, got {answered}"
        );
        // The status the cancel reports is the status the read reports: one answer, not two.
        let read = get_run(&router, &run_id).await;
        assert_eq!(
            text(case, &read, "Status"),
            text(case, &answered, "Status"),
            "case {case:?}: the cancel and the read must agree on the status, got {answered} \
             and {read}"
        );
    }
}

/// A cancel of a run that has already SUCCEEDED answers that terminal status and does not
/// move it: the run the caller asked to stop has already stopped.
#[tokio::test]
async fn a_cancel_of_a_finished_run_answers_the_status_it_finished_in() {
    let case = "a run that had already succeeded";
    let (router, engine) = emulator_with_engine();
    store_table(&router, "dq_db", "finished").await;
    let run_id = start_run(
        &router,
        &json!({ "GlueTable": { "DatabaseName": "dq_db", "TableName": "finished" } }),
    )
    .await;
    // The clock owed this run its terminal status; making it due and reading it settles it.
    set_due_instant(&engine, already_past());
    let settled = get_run(&router, &run_id).await;
    assert_eq!(
        text(case, &settled, "Status"),
        DATA_QUALITY_RUN_STATE_SUCCEEDED,
        "case {case:?}: the run must have finished before it is cancelled, got {settled}"
    );

    let answered = cancel_run(&router, &run_id).await;
    assert_eq!(
        text(case, &answered, "RunId"),
        run_id,
        "case {case:?}: the cancel must answer the run it was given, got {answered}"
    );
    assert_eq!(
        text(case, &answered, "Status"),
        DATA_QUALITY_RUN_STATE_SUCCEEDED,
        "case {case:?}: a finished run keeps the status it finished in, got {answered}"
    );
    let after = get_run(&router, &run_id).await;
    assert_eq!(
        after, settled,
        "case {case:?}: cancelling a finished run must leave it exactly as it was, expected \
         {settled}, got {after}"
    );
}

// ---------------------------------------------------------------------------
// RULE 2: the echoed data source names the resolved catalog and its shape
// ---------------------------------------------------------------------------

/// The data source a read echoes carries the catalog the table was resolved under and the
/// shape tag of the nested table structure, whatever the start stated.
///
/// The rows differ along which member of the `DataSource` carries the table (the plain
/// `GlueTable` and the `DataQualityGlueTable`), whether the start stated a `CatalogId`, and
/// which catalog it stated (this account's own, and another account's). The recorded
/// reference case — a `GlueTable` with no `CatalogId` — is the first row.
#[tokio::test]
async fn a_read_echoes_the_resolved_catalog_and_the_nested_shape_tag() {
    // (case, the member carrying the table, the CatalogId the start states, the catalog the
    //  echo must report, the shape tag the nested structure must carry)
    let rows: &[(&str, &str, Option<&str>, &str, &str)] = &[
        (
            "a GlueTable with no CatalogId",
            "GlueTable",
            None,
            ACCOUNT_ID,
            GLUE_TABLE_TYPE_TAG,
        ),
        (
            "a GlueTable naming this account's catalog",
            "GlueTable",
            Some(ACCOUNT_ID),
            ACCOUNT_ID,
            GLUE_TABLE_TYPE_TAG,
        ),
        (
            "a DataQualityGlueTable with no CatalogId",
            "DataQualityGlueTable",
            None,
            ACCOUNT_ID,
            DATA_QUALITY_GLUE_TABLE_TYPE_TAG,
        ),
        (
            "a DataQualityGlueTable naming another account's catalog",
            "DataQualityGlueTable",
            Some(OTHER_CATALOG),
            OTHER_CATALOG,
            DATA_QUALITY_GLUE_TABLE_TYPE_TAG,
        ),
    ];

    for (index, (case, member, stated, expected_catalog, expected_tag)) in
        rows.iter().enumerate()
    {
        let (router, engine) = emulator_with_engine();
        let table = format!("echoed_{index}");
        store_table(&router, "dq_db", &table).await;
        let mut glue_table = json!({ "DatabaseName": "dq_db", "TableName": table });
        if let Some(catalog) = stated {
            glue_table["CatalogId"] = json!(catalog);
        }
        let data_source = json!({ *member: glue_table });
        let run_id = start_run(&router, &data_source).await;
        // Hold the owed transition open: what the echo reports must not depend on it.
        set_due_instant(&engine, far_future());

        // The single-run read and the listing echo the same data source: one projection.
        let read = get_run(&router, &run_id).await;
        let listed = ok(
            &router,
            "ListDataQualityRuleRecommendationRuns",
            &json!({}),
        )
        .await;
        let runs = listed["Runs"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: the listing must report Runs, got {listed}"));
        let listing = runs
            .iter()
            .find(|run| run.get("RunId").and_then(Value::as_str) == Some(run_id.as_str()))
            .unwrap_or_else(|| panic!("case {case:?}: the listing must hold {run_id}, got {listed}"));

        for (surface, body) in [("the read", &read), ("the listing", listing)] {
            let echoed = body
                .pointer(&format!("/DataSource/{member}"))
                .unwrap_or_else(|| {
                    panic!("case {case:?}: {surface} must echo DataSource.{member}, got {body}")
                });
            assert_eq!(
                echoed.get("CatalogId").and_then(Value::as_str),
                Some(*expected_catalog),
                "case {case:?}: {surface} must name the resolved catalog {expected_catalog}, got \
                 {echoed}"
            );
            assert_eq!(
                echoed.get("__type").and_then(Value::as_str),
                Some(*expected_tag),
                "case {case:?}: {surface} must tag the nested table {expected_tag}, got {echoed}"
            );
            // What the start DID state still round-trips: the echo adds, it does not rewrite.
            assert_eq!(
                echoed.get("DatabaseName").and_then(Value::as_str),
                Some("dq_db"),
                "case {case:?}: {surface} must echo the database the start named, got {echoed}"
            );
            assert_eq!(
                echoed.get("TableName").and_then(Value::as_str),
                Some(table.as_str()),
                "case {case:?}: {surface} must echo the table the start named, got {echoed}"
            );
        }
    }
}
