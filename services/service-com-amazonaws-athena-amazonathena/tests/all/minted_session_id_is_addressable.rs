// SPDX-License-Identifier: CC0-1.0

//! The FORM a `SessionId` this service mints is written in, driven end to end over the same
//! router the emulator boots (awsJson1_1, `x-amz-target: AmazonAthena.<Operation>`):
//! `StartSession` mints the id, and `GetResourceDashboard` is asked for that session's
//! interface by an ARN that names it.
//!
//! THE RULE UNDER TEST: an identifier this service ISSUES for a session of Athena's APACHE
//! SPARK line is written in the form this service's own published contract states for that
//! kind, so every identifier it issues for that line can be addressed by its own operations.
//! The contract for a session is the expression the
//! service publishes for the member a dashboard read addresses a session by
//! ([`state::RESOURCE_ARN_PATTERN`]), whose session segment is `s-` followed by lower-case
//! alphanumerics — so an ARN naming a session this service has just minted on that line is
//! resolved to that session rather than refused as a value outside the expression, and the id is
//! inside the charset the service measures a `SessionId` against
//! ([`state::SESSION_ID_PATTERN`]) as well. Which form each engine line mints, and what the
//! PySpark line's own form makes of an assembled ARN, is
//! `tests/all/session_id_form_by_engine_line.rs`.
//!
//! The rows differ along what the rule generalises over: which workgroup the session belongs
//! to, which session of several in one workgroup is named, whether the session was started in
//! a notebook — and, over many mints rather than the few a test can start, EVERY id the
//! minting issues.
//!
//! Nothing here waits for a span: a session is addressable from the instant it is started,
//! which is the instant its id exists.

use serde_json::json;
use service_com_amazonaws_athena_amazonathena::state::{
    self, APACHE_SPARK_ENGINE_VERSION, ERROR_CODE_INVALID_INPUT, NOTEBOOK_ID_CONFIG,
    RESOURCE_ARN_NOT_FOUND, RESOURCE_ARN_PATTERN, SESSION_ID_PATTERN,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{assert_refusal, call, router};

/// The Region every request of this suite is signed for, which is the Region the harness's
/// SigV4 credential scope names — and therefore the Region an ARN has to name to address a
/// session of this endpoint.
const REGION: &str = "us-east-1";

/// The Spark enabled workgroup most sessions below are started in.
const WORK_GROUP: &str = "spark-minted-ids";

/// A second Spark enabled workgroup, so a row can name a session of another workgroup — and
/// the negative control can scope a session's ARN to a workgroup it does not belong to.
const OTHER_WORK_GROUP: &str = "spark-minted-ids-other";

/// How many mints the whole-minting row draws: enough that a form only some issues take would
/// be caught, bounded so the row costs nothing. Nothing is written to disk and no randomness
/// of the test's own is involved — the generator is the service's own minting.
const MINTS: usize = 256;

/// Create a Spark enabled workgroup on Athena's Apache Spark line, with an execution role and
/// an output location — the line whose session ids are written in the form an ARN's session
/// segment admits, which is what this suite is about.
async fn given_spark_work_group(router: &MultiServiceRouter, name: &str) {
    let (status, created) = call(
        router,
        "CreateWorkGroup",
        &json!({
            "Name": name,
            "Configuration": {
                "EngineVersion": { "SelectedEngineVersion": APACHE_SPARK_ENGINE_VERSION },
                "ExecutionRole": "arn:aws:iam::000000000000:role/AthenaSparkExecution",
                "ResultConfiguration": { "OutputLocation": "s3://athena-spark/minted/" }
            }
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "the Spark workgroup {name} must be created, got {status} with {created:?}"
    );
}

/// Create the notebook `name` in `work_group` and hand back its `NotebookId`.
async fn given_notebook(router: &MultiServiceRouter, work_group: &str, name: &str) -> String {
    let (status, created) = call(
        router,
        "CreateNotebook",
        &json!({ "WorkGroup": work_group, "Name": name }),
    )
    .await;
    assert_eq!(
        status, 200,
        "the notebook {name} must be created, got {status} with {created:?}"
    );
    created["NotebookId"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateNotebook must answer with an id, got {created:?}"))
        .to_string()
}

/// Start one session in `work_group`, bound to `notebook_id` when one is given, and hand back
/// the `SessionId` the SERVICE minted for it.
async fn given_session(
    router: &MultiServiceRouter,
    work_group: &str,
    notebook_id: Option<&str>,
) -> String {
    let engine_configuration = match notebook_id {
        Some(notebook_id) => json!({
            "CoordinatorDpuSize": 1,
            "MaxConcurrentDpus": 4,
            "DefaultExecutorDpuSize": 1,
            "AdditionalConfigs": { NOTEBOOK_ID_CONFIG: notebook_id }
        }),
        None => json!({
            "CoordinatorDpuSize": 1,
            "MaxConcurrentDpus": 4,
            "DefaultExecutorDpuSize": 1
        }),
    };
    let (status, started) = call(
        router,
        "StartSession",
        &json!({ "WorkGroup": work_group, "EngineConfiguration": engine_configuration }),
    )
    .await;
    assert_eq!(
        status, 200,
        "StartSession in {work_group} must be accepted, got {status} with {started:?}"
    );
    started["SessionId"]
        .as_str()
        .unwrap_or_else(|| panic!("StartSession must answer with a SessionId, got {started:?}"))
        .to_string()
}

/// The ARN that addresses the session `session_id` of `work_group`: the form the published
/// expression admits, with the Region the call is made in and the one account this emulator
/// presents.
fn session_arn(work_group: &str, session_id: &str) -> String {
    format!(
        "arn:aws:athena:{REGION}:{}:workgroup/{work_group}/session/{session_id}",
        ::engine::emulator_account_id()
    )
}

/// RULE: an ARN naming a session this service MINTED addresses that session's dashboard — the
/// id the service issued is inside the expression the service publishes for the member — while
/// the same id scoped to a workgroup it does not belong to resolves nothing.
#[tokio::test]
async fn an_arn_naming_a_minted_session_addresses_that_sessions_dashboard() {
    let router = router();
    given_spark_work_group(&router, WORK_GROUP).await;
    given_spark_work_group(&router, OTHER_WORK_GROUP).await;
    let notebook_id = given_notebook(&router, WORK_GROUP, "minted.ipynb").await;

    // (case, the workgroup the session is started in, the notebook it is bound to)
    let rows: Vec<(&str, &str, Option<String>)> = vec![
        ("the first session of a workgroup", WORK_GROUP, None),
        ("another session of that workgroup", WORK_GROUP, None),
        (
            "a session started in a notebook",
            WORK_GROUP,
            Some(notebook_id),
        ),
        ("a session of another workgroup", OTHER_WORK_GROUP, None),
    ];

    for (case, work_group, notebook) in &rows {
        let session_id = given_session(&router, work_group, notebook.as_deref()).await;
        let arn = session_arn(work_group, &session_id);
        let (status, answered) = call(
            &router,
            "GetResourceDashboard",
            &json!({ "ResourceARN": arn }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: an ARN naming the minted session {session_id} must address it, got \
             {status} with {answered:?}"
        );
        let url = answered["Url"].as_str().unwrap_or_default();
        assert!(
            url.contains(&session_id),
            "case {case:?}: expected the interface of {session_id}, got {answered:?}"
        );

        // The negative control: the same minted id scoped to a workgroup the session does not
        // belong to resolves no session, so the row above is a resolution rather than a blanket
        // success.
        let elsewhere = if *work_group == WORK_GROUP {
            OTHER_WORK_GROUP
        } else {
            WORK_GROUP
        };
        let (status, refused) = call(
            &router,
            "GetResourceDashboard",
            &json!({ "ResourceARN": session_arn(elsewhere, &session_id) }),
        )
        .await;
        assert_refusal(
            &format!("{case}, scoped to {elsewhere}"),
            status,
            &refused,
            ERROR_CODE_INVALID_INPUT,
            RESOURCE_ARN_NOT_FOUND,
        );
    }
}

/// RULE, over the whole minting rather than the few ids a test starts: EVERY `SessionId` this
/// service issues for the Apache Spark line is inside both expressions the service publishes
/// about one — the session
/// segment of the ARN expression a dashboard read measures its member against, and the charset
/// a `SessionId` itself is measured against.
#[tokio::test]
async fn every_minted_session_id_is_inside_the_published_expressions() {
    let arn_expression = ::regex::Regex::new(RESOURCE_ARN_PATTERN)
        .expect("the published ARN expression compiles");
    let id_expression =
        ::regex::Regex::new(SESSION_ID_PATTERN).expect("the published id expression compiles");

    for mint in 1..=MINTS {
        let session_id = state::new_session_id(Some(APACHE_SPARK_ENGINE_VERSION));
        let case = format!("mint {mint} of {MINTS}");
        assert!(
            id_expression.is_match(&session_id),
            "case {case:?}: a minted id must be inside {SESSION_ID_PATTERN}, got {session_id:?}"
        );
        let arn = session_arn(WORK_GROUP, &session_id);
        assert!(
            arn_expression.is_match(&arn),
            "case {case:?}: an ARN naming a minted id must be inside {RESOURCE_ARN_PATTERN}, got \
             {arn:?}"
        );
    }
}
