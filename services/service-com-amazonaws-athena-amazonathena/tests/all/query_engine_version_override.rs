// SPDX-License-Identifier: CC0-1.0

//! Which ENGINE VERSION one query runs on.
//!
//! THE RULE UNDER TEST, from `StartQueryExecutionInput$EngineVersion`: it is "the engine version
//! to run this query on, overriding the engine version of the workgroup for this query only.
//! Possible values are determined by the output of `ListEngineVersions`. `AUTO` is not
//! supported. If not specified, the query runs on the engine version of the workgroup." So
//!
//! * a submission that names a version runs on THAT version, whatever its workgroup selected,
//!   and a read of the execution reports it as the version selected, the version in effect and
//!   the engine family that version belongs to;
//! * a submission that names none runs on the workgroup's version;
//! * the override is per QUERY: the workgroup still reports its own selection afterwards, and
//!   the next submission that names none runs on it again;
//! * a submission that names the Auto option is REFUSED, and mints no execution.
//!
//! Each suite is a TABLE whose rows differ along what the rule generalises over: what the
//! workgroup selected, what the submission selected, which engine family each belongs to, and
//! how the excluded value was spelled.
//!
//! Every call goes over the wire this service speaks (`restJson1`: the method and URI the model
//! binds each operation to) through the same router the emulator boots.

use serde_json::{json, Value};
use service_com_amazonaws_athena_amazonathena::state::{
    ENGINE_CATEGORY_PRESTO, ENGINE_CATEGORY_SPARK, ENGINE_VERSION_AUTO,
    ENGINE_VERSION_AUTO_NOT_SUPPORTED, ERROR_CODE_INVALID_INPUT, APACHE_SPARK_ENGINE_VERSION,
    DEFAULT_EFFECTIVE_ENGINE_VERSION,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{assert_refusal, call, router};

/// Where these queries write their results: a bucket the shared harness holds, so a submission
/// has a location it can verify.
const OUTPUT_LOCATION: &str = "s3://athena-results/engine-version/";

/// The statement every row submits. Which statement ran decides nothing here — what is under
/// test is the version the submission is accepted ON — so one short projection serves every
/// row.
const STATEMENT: &str = "SELECT 1 AS n";

/// Create the workgroup `name`, selecting `selected` as its engine version where it selects
/// one at all.
async fn given_work_group(router: &MultiServiceRouter, name: &str, selected: Option<&str>) {
    let mut configuration = json!({
        "ResultConfiguration": { "OutputLocation": OUTPUT_LOCATION },
    });
    if let Some(selected) = selected {
        configuration["EngineVersion"] = json!({ "SelectedEngineVersion": selected });
    }
    let (status, created) = call(
        router,
        "CreateWorkGroup",
        &json!({ "Name": name, "Configuration": configuration }),
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: the workgroup {name} must be created, got {status} with {created}"
    );
}

/// Submit `STATEMENT` into `work_group`, naming `engine_version` where the row names one, and
/// answer the status and body of the submission.
async fn submit(
    router: &MultiServiceRouter,
    work_group: &str,
    engine_version: Option<&str>,
) -> (u16, Value) {
    let mut request = json!({
        "QueryString": STATEMENT,
        "WorkGroup": work_group,
    });
    if let Some(engine_version) = engine_version {
        request["EngineVersion"] = json!(engine_version);
    }
    call(router, "StartQueryExecution", &request).await
}

/// The `EngineVersion` a read of the execution `id` reports.
async fn reported_engine_version(router: &MultiServiceRouter, case: &str, id: &str) -> Value {
    let (status, body) = call(
        router,
        "GetQueryExecution",
        &json!({ "QueryExecutionId": id }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetQueryExecution must answer 200, got {status} with {body}"
    );
    body["QueryExecution"]["EngineVersion"].clone()
}

/// One row of the override table: what the workgroup selected, what the submission selected,
/// and the version the execution must then report.
struct Row {
    case: &'static str,
    /// The workgroup's own `SelectedEngineVersion`, or `None` for a workgroup selecting none.
    work_group_version: Option<&'static str>,
    /// `StartQueryExecution$EngineVersion`, or `None` for a submission naming none.
    submitted: Option<&'static str>,
    /// The `SelectedEngineVersion` the execution must report.
    selected: &'static str,
    /// The `EffectiveEngineVersion` it must report.
    effective: &'static str,
    /// The engine family it must report.
    category: &'static str,
}

/// RULE: a query runs on the version its submission selected, overriding its workgroup's for
/// that query alone, and on the workgroup's where the submission selected none.
#[tokio::test]
async fn a_submissions_engine_version_overrides_its_workgroups_for_that_query() {
    let router = router();

    // The rows differ along what the rule generalises over: whether the workgroup selected a
    // version, whether the submission did, and which engine family each selection belongs to.
    let rows = [
        Row {
            case: "neither the workgroup nor the submission selected one",
            work_group_version: None,
            submitted: None,
            // A workgroup selecting none runs the Auto option, which resolves into Athena's
            // SQL line.
            selected: ENGINE_VERSION_AUTO,
            effective: DEFAULT_EFFECTIVE_ENGINE_VERSION,
            category: ENGINE_CATEGORY_PRESTO,
        },
        Row {
            case: "the workgroup selected one and the submission selected none",
            work_group_version: Some(APACHE_SPARK_ENGINE_VERSION),
            submitted: None,
            selected: APACHE_SPARK_ENGINE_VERSION,
            effective: APACHE_SPARK_ENGINE_VERSION,
            category: ENGINE_CATEGORY_SPARK,
        },
        Row {
            case: "the submission selected one and the workgroup selected none",
            work_group_version: None,
            submitted: Some(DEFAULT_EFFECTIVE_ENGINE_VERSION),
            selected: DEFAULT_EFFECTIVE_ENGINE_VERSION,
            effective: DEFAULT_EFFECTIVE_ENGINE_VERSION,
            category: ENGINE_CATEGORY_PRESTO,
        },
        Row {
            case: "the submission overrides the workgroup's, across engine families",
            work_group_version: Some(DEFAULT_EFFECTIVE_ENGINE_VERSION),
            submitted: Some(APACHE_SPARK_ENGINE_VERSION),
            selected: APACHE_SPARK_ENGINE_VERSION,
            effective: APACHE_SPARK_ENGINE_VERSION,
            category: ENGINE_CATEGORY_SPARK,
        },
        Row {
            case: "the submission overrides the workgroup's, the other way round",
            work_group_version: Some(APACHE_SPARK_ENGINE_VERSION),
            submitted: Some(DEFAULT_EFFECTIVE_ENGINE_VERSION),
            selected: DEFAULT_EFFECTIVE_ENGINE_VERSION,
            effective: DEFAULT_EFFECTIVE_ENGINE_VERSION,
            category: ENGINE_CATEGORY_PRESTO,
        },
        Row {
            case: "the submission selects the same version the workgroup did",
            work_group_version: Some(DEFAULT_EFFECTIVE_ENGINE_VERSION),
            submitted: Some(DEFAULT_EFFECTIVE_ENGINE_VERSION),
            selected: DEFAULT_EFFECTIVE_ENGINE_VERSION,
            effective: DEFAULT_EFFECTIVE_ENGINE_VERSION,
            category: ENGINE_CATEGORY_PRESTO,
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let work_group = format!("engine_version_group_{index}");
        given_work_group(&router, &work_group, row.work_group_version).await;

        let (status, answer) = submit(&router, &work_group, row.submitted).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the submission must be accepted, got {status} with {answer}"
        );
        let id = answer["QueryExecutionId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: expected an execution id, got {answer}"))
            .to_string();

        let reported = reported_engine_version(&router, case, &id).await;
        assert_eq!(
            reported,
            json!({
                "SelectedEngineVersion": row.selected,
                "EffectiveEngineVersion": row.effective,
                "Category": row.category,
            }),
            "case {case:?}: expected the version the query ran on, got {reported}"
        );
    }
}

/// RULE (the override is per QUERY): a submission that selected its own version changes nothing
/// about its workgroup — the workgroup still reports what it selected, and the next submission
/// that selects none runs on it.
#[tokio::test]
async fn an_overriding_submission_leaves_its_workgroups_own_version_alone() {
    let router = router();
    let work_group = "engine_version_per_query";
    given_work_group(&router, work_group, Some(DEFAULT_EFFECTIVE_ENGINE_VERSION)).await;

    let (status, overridden) = submit(
        &router,
        work_group,
        Some(APACHE_SPARK_ENGINE_VERSION),
    )
    .await;
    assert_eq!(
        status, 200,
        "the overriding submission must be accepted, got {status} with {overridden}"
    );
    let overriding_id = overridden["QueryExecutionId"]
        .as_str()
        .expect("the overriding submission answers an id")
        .to_string();

    // The workgroup reports what IT selected, not what one query ran on.
    let (status, read) = call(
        &router,
        "GetWorkGroup",
        &json!({ "WorkGroup": work_group }),
    )
    .await;
    assert_eq!(
        status, 200,
        "GetWorkGroup must answer 200, got {status} with {read}"
    );
    assert_eq!(
        read["WorkGroup"]["Configuration"]["EngineVersion"]["SelectedEngineVersion"],
        json!(DEFAULT_EFFECTIVE_ENGINE_VERSION),
        "the workgroup keeps the version it selected, got {read}"
    );

    // And the next submission that selects none runs on the workgroup's version again.
    let (status, plain) = submit(&router, work_group, None).await;
    assert_eq!(
        status, 200,
        "the following submission must be accepted, got {status} with {plain}"
    );
    let following_id = plain["QueryExecutionId"]
        .as_str()
        .expect("the following submission answers an id")
        .to_string();

    assert_eq!(
        reported_engine_version(&router, "the overriding query", &overriding_id).await
            ["SelectedEngineVersion"],
        json!(APACHE_SPARK_ENGINE_VERSION),
        "the overriding query still reports the version IT ran on"
    );
    assert_eq!(
        reported_engine_version(&router, "the following query", &following_id).await
            ["SelectedEngineVersion"],
        json!(DEFAULT_EFFECTIVE_ENGINE_VERSION),
        "the following query runs on the workgroup's own version"
    );
}

/// RULE: the Auto option may not be selected for one query — "`AUTO` is not supported" — so such
/// a submission is refused and mints no execution, however the value was spelled.
#[tokio::test]
async fn a_submission_selecting_the_auto_option_is_refused() {
    let router = router();
    let work_group = "engine_version_auto_refused";
    given_work_group(&router, work_group, None).await;

    let before = crate::harness::history(&router, work_group).await;

    // The rows differ along how the excluded value was spelled: the rule is about the VALUE
    // selected, not about its casing or the space around it.
    let spellings = [
        ("the value as the model writes it", ENGINE_VERSION_AUTO.to_string()),
        ("the value in lower case", ENGINE_VERSION_AUTO.to_ascii_lowercase()),
        ("the value in mixed case", "Auto".to_string()),
        ("the value with space around it", format!("  {ENGINE_VERSION_AUTO} ")),
    ];

    for (case, selected) in &spellings {
        let (status, body) = submit(&router, work_group, Some(selected)).await;
        assert_refusal(
            case,
            status,
            &body,
            ERROR_CODE_INVALID_INPUT,
            ENGINE_VERSION_AUTO_NOT_SUPPORTED,
        );
    }

    // No execution was minted for any of them: a refused submission runs nothing.
    let after = crate::harness::history(&router, work_group).await;
    assert_eq!(
        after, before,
        "a refused submission mints no execution, got {after:?} against {before:?}"
    );
}
