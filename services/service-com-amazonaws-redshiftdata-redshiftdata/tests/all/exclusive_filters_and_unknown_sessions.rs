// SPDX-License-Identifier: CC0-1.0

//! Two refusals the Data API decides from the REQUEST ALONE, each driven over
//! the wire and each asserted over a table of inputs:
//!
//! 1. `ListStatements` carries `ClusterIdentifier` and `WorkgroupName` as
//!    optional FILTERS over the statements this service holds, and documents
//!    them as mutually exclusive, so a request supplying both is refused
//!    `ValidationException` at HTTP 400 with the mutual-exclusion sentence over
//!    exactly those two members — before any statement state is read;
//! 2. a `SessionId` a submit operation names is the compute TARGET its statement
//!    runs on, so an id that resolves to no session is a malformed input value:
//!    `ValidationException` at HTTP 400, in the sentence that names the id the
//!    request supplied.

use serde_json::{json, Value};

use super::emulator::{error_code, list, Emulator};

/// The warehouse the statements of this suite are submitted to.
const CLUSTER: &str = "my-cluster";

/// The sentence the service refuses members it documents as mutually exclusive
/// with: fixed text down to the closing period, over the member names as the
/// model spells them
/// (`smithy_query(query="doc",shape="ListStatementsRequest",member="WorkgroupName")`
/// — "When providing WorkgroupName, then ClusterIdentifier can't be specified").
const EXCLUSIVE_FILTERS: &str =
    "Only one of the following can be specified: ClusterIdentifier, WorkgroupName.";

/// The `Message` a handler's own refusal carries.
fn message(response: &Value) -> Option<&str> {
    response["Message"].as_str()
}

/// A workgroup name in the ARN form `WorkgroupNameString`'s pattern accepts, so
/// the rule is asserted on both spellings of the member and not only on the
/// short name.
fn workgroup_arn() -> String {
    "arn:aws:redshift-serverless:us-east-1:123456789012:workgroup/\
     11111111-2222-4333-8444-555555555555"
        .to_string()
}

// ---------------------------------------------------------------------------
// Rule 1: ListStatements' two target filters are mutually exclusive
// ---------------------------------------------------------------------------

/// RULE: a `ListStatements` request supplying both `ClusterIdentifier` and
/// `WorkgroupName` names no set of statements and is refused
/// `ValidationException`/400 with the mutual-exclusion sentence, whatever else it
/// carries and whatever the service holds.
///
/// The rows differ along what the rule generalises over: the cluster id, the
/// SPELLING of the workgroup (short name and ARN), the other filters supplied
/// beside the pair, the page size asked for, and a continuation token the service
/// never issued — which would be a refusal of its own, so a row carrying it pins
/// that the pair is judged FIRST, on the request alone.
#[tokio::test]
async fn list_statements_refuses_a_cluster_and_a_workgroup_together() {
    let emulator = Emulator::new();

    // A statement this service really holds, so a served `ListStatements` would
    // answer a non-empty page: the refusals below are refusals and not an empty
    // answer that happens to look like one.
    emulator.run("SELECT 1").await;
    let held = emulator.ok("ListStatements", &json!({})).await;
    assert_eq!(
        list(&held, "Statements").len(),
        1,
        "the suite's own statement must be listed before the refusals, got {held}"
    );

    let rows: [(&str, Value); 6] = [
        (
            "a cluster and a workgroup",
            json!({"ClusterIdentifier": CLUSTER, "WorkgroupName": "my-workgroup"}),
        ),
        (
            "another cluster and another workgroup",
            json!({"ClusterIdentifier": "analytics-prod-1", "WorkgroupName": "wg-7"}),
        ),
        (
            "a cluster and a workgroup named by ARN",
            json!({"ClusterIdentifier": CLUSTER, "WorkgroupName": workgroup_arn()}),
        ),
        (
            "the pair beside every other filter",
            json!({
                "ClusterIdentifier": CLUSTER,
                "WorkgroupName": "my-workgroup",
                "Database": "dev",
                "Status": "FINISHED",
                "StatementName": "nightly",
                "RoleLevel": true,
                "MaxResults": 1,
            }),
        ),
        (
            "the pair beside a page size",
            json!({
                "ClusterIdentifier": CLUSTER,
                "WorkgroupName": "my-workgroup",
                "MaxResults": 100,
            }),
        ),
        (
            "the pair beside a token the service never issued",
            json!({
                "ClusterIdentifier": CLUSTER,
                "WorkgroupName": "my-workgroup",
                "NextToken": "not-a-token-this-service-minted",
            }),
        ),
    ];

    for (case, request) in &rows {
        let (status, response) = emulator.call("ListStatements", request).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400, got {status} {response}"
        );
        assert_eq!(
            error_code(&response),
            "ValidationException",
            "case {case:?}: expected ValidationException, got {response}"
        );
        assert_eq!(
            message(&response),
            Some(EXCLUSIVE_FILTERS),
            "case {case:?}: expected {EXCLUSIVE_FILTERS:?}, got {response}"
        );
        assert!(
            response.get("Statements").is_none(),
            "case {case:?}: a refused listing answers no statements, got {response}"
        );
    }

    // The CONTROL: either filter ON ITS OWN is served, and so is a request that
    // names neither — both members are optional filters, so the refusal above is
    // about supplying BOTH and never about supplying one.
    let served: [(&str, Value, usize); 4] = [
        ("only the cluster the statement ran on", json!({"ClusterIdentifier": CLUSTER}), 1),
        (
            "only a cluster no statement ran on",
            json!({"ClusterIdentifier": "other-cluster"}),
            0,
        ),
        ("only a workgroup", json!({"WorkgroupName": "my-workgroup"}), 0),
        ("only a workgroup named by ARN", json!({"WorkgroupName": workgroup_arn()}), 0),
    ];
    for (case, request, expected) in &served {
        let page = emulator.ok("ListStatements", request).await;
        assert_eq!(
            list(&page, "Statements").len(),
            *expected,
            "case {case:?}: expected {expected} statements, got {page}"
        );
    }
}

// ---------------------------------------------------------------------------
// Rule 2: a SessionId a submit names that resolves to no session
// ---------------------------------------------------------------------------

/// The submissions one `SessionId` reaches each submit operation with: the id is
/// the only compute target either request names, so each is a statement asking
/// to run on that session.
fn submissions_into(session_id: &str) -> [(&'static str, Value); 2] {
    [
        (
            "ExecuteStatement",
            json!({"SessionId": session_id, "Sql": "SELECT 1"}),
        ),
        (
            "BatchExecuteStatement",
            json!({"SessionId": session_id, "Sqls": ["SELECT 1"]}),
        ),
    ]
}

/// RULE: on a submit operation `SessionId` selects the compute target the
/// statement runs on, so an id that resolves to no session names no endpoint and
/// is refused as INVALID INPUT — `ValidationException` at HTTP 400, with the
/// sentence that reports the id the request supplied — rather than as a resource
/// that has gone missing.
///
/// The rows differ along the id: four ids no session was minted with, in each
/// spelling the modelled `UUID` pattern accepts, so what is asserted is the
/// TEMPLATE around the id and never one recorded value. The id reaches the
/// message, so each row's expected sentence is built from that row's own id.
#[tokio::test]
async fn a_submission_into_a_session_that_does_not_exist_is_refused_as_invalid() {
    let emulator = Emulator::new();

    let ids = [
        (
            "an id no session was minted with",
            "3dc6a4b5-5e2b-4b5a-9f1d-6b6d2b6c7a8e".to_string(),
        ),
        (
            "another id no session was minted with",
            "11111111-2222-3333-4444-555555555555".to_string(),
        ),
        (
            "an all-zero id",
            "00000000-0000-0000-0000-000000000000".to_string(),
        ),
        (
            "the suffix form the pattern allows",
            "3dc6a4b5-5e2b-4b5a-9f1d-6b6d2b6c7a8e:1".to_string(),
        ),
    ];

    for (case, id) in &ids {
        let expected = format!("Session with Id: {id} is invalid.");
        for (operation, request) in submissions_into(id) {
            let (status, response) = emulator.call(operation, &request).await;
            assert_eq!(
                status, 400,
                "case {case:?} on {operation}: expected 400, got {status} {response}"
            );
            assert_eq!(
                error_code(&response),
                "ValidationException",
                "case {case:?} on {operation}: expected ValidationException, got {response}"
            );
            assert_eq!(
                message(&response),
                Some(expected.as_str()),
                "case {case:?} on {operation}: expected {expected:?}, got {response}"
            );
        }
    }

    // Nothing above was admitted: a refused submission records no statement.
    let page = emulator.ok("ListStatements", &json!({})).await;
    assert!(
        list(&page, "Statements").is_empty(),
        "a refused submission must record no statement, got {page}"
    );

    // The CONTROL: a session that EXISTS takes the same submissions, so the
    // refusals above are about the id resolving to nothing and never about
    // `SessionId` being supplied at all.
    let opened = emulator
        .execute_and_wait(&json!({
            "ClusterIdentifier": CLUSTER,
            "Database": "dev",
            "DbUser": "awsuser",
            "Sql": "SELECT 1",
            "SessionKeepAliveSeconds": 300,
        }))
        .await;
    let session = opened["SessionId"]
        .as_str()
        .unwrap_or_else(|| panic!("asking to keep a session alive must mint one: {opened}"))
        .to_string();
    for (operation, request) in submissions_into(&session) {
        let mut request = request.clone();
        request["WaitTimeSeconds"] = json!(super::emulator::WAIT_SECONDS);
        let accepted = emulator.ok(operation, &request).await;
        assert_eq!(
            accepted["SessionId"],
            json!(session),
            "a submission into the open session runs in it on {operation}, got {accepted}"
        );
    }
}
