// SPDX-License-Identifier: CC0-1.0

//! What an idempotency token BINDS: the request it was first answered for.
//!
//! RULE: a `ClientToken` is "a user-provided idempotency token"
//! (`smithy_query(query="doc", shape="CreatePatchBaselineRequest", member="ClientToken")`,
//! and `DeleteInventoryRequest$ClientToken` carries `@idempotencyToken`), so a call repeating
//! a request under the token that request already carried is THAT call — the same resource,
//! the same id, nothing created, counted or removed twice — while a call under that token
//! asking for anything else is not a retry of it at all and is refused rather than served.
//! `CreatePatchBaseline` refuses it as the modelled `IdempotentParameterMismatch` and
//! `DeleteInventory` as the modelled `InvalidDeleteInventoryParametersException`, each
//! carrying the words AWS states for THAT condition: the code alone for the create, and the
//! token-conflict sentence for the delete.
//!
//! Every case goes through the front door a client uses — the shared harness in
//! `all/parameter_store.rs` dispatches `POST /` with `X-Amz-Target: AmazonSSM.<Operation>`
//! through the multi-service router. The ONE thing seeded through the engine is the
//! registered managed node the inventory cases write about, because no call of this model
//! registers one; every patch baseline, inventory item and deletion is written through this
//! service's own operations.
//!
//! The rows span what the rule generalises over: WHICH member of the request differs under
//! the reused token (a description, an operating system, a name; a schema option, a dry run,
//! a type name), and the token's own spelling.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::custom_inventory::{item, register, CUSTOM_TYPE, SECOND_CUSTOM_TYPE};
use crate::parameter_store::{call, error_code, error_message, router_with_engine, REGION};

/// The error class a create that reuses a token with other parameters reports
/// (`smithy_query(query="shape", shape="IdempotentParameterMismatch")`: httpError 400).
const MISMATCH: &str = "IdempotentParameterMismatch";

/// The message that refusal carries: NONE. RECORDED BEHAVIOUR: Patch Manager answers the
/// token conflict with the code alone, so the message member carries no text at all and a
/// client reading it reads the empty string.
const MISMATCH_SENTENCE: &str = "";

/// The error class a delete that reuses a token with other parameters reports
/// (`smithy_query(query="shape", shape="InvalidDeleteInventoryParametersException")`:
/// httpError 400).
const INVALID_DELETE_PARAMETERS: &str = "InvalidDeleteInventoryParametersException";

/// The sentence AWS states for THAT condition — a token used with other parameters, which is
/// a different fault from a malformed delete and carries its own words. RECORDED BEHAVIOUR:
/// the whole string is fixed text, carrying nothing of the request.
const INVALID_DELETE_SENTENCE: &str = "The client token is used with different request \
                                       parameters than original request. You must specify \
                                       same parameters";

/// The node the inventory cases write about: an EC2 node id of the 17-character form the
/// modelled `InstanceId` pattern admits.
const NODE: &str = "i-0123456789abcdef0";

/// A `CreatePatchBaseline` body: a name, and whatever members the row varies.
///
/// Every body carries one explicitly approved patch, because a baseline that approves no
/// patch at all is refused whatever token it carries ("Patch Baseline attribute: Approved
/// Patches and Approval Rule, at least one must be non empty") — a row that varies the
/// approved patches names its own.
fn baseline(name: &str, token: &str, members: &[(&str, Value)]) -> Value {
    let mut body = json!({
        "Name": name,
        "ClientToken": token,
        "ApprovedPatches": ["KB5000001"],
    });
    for (member, value) in members {
        body[*member] = value.clone();
    }
    body
}

/// `CreatePatchBaseline` of `body`, asserting it succeeded and answering the minted id.
async fn create_baseline_ok(router: &MultiServiceRouter, case: &str, body: &Value) -> String {
    let (status, response) = call(router, "CreatePatchBaseline", body).await;
    assert_eq!(
        status, 200,
        "case {case}: CreatePatchBaseline must succeed, got {status} {response}"
    );
    response["BaselineId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case}: the create reports a BaselineId, got {response}"))
        .to_string()
}

/// One row of the patch-baseline table: which member of the create the retry changes.
struct BaselineRow<'a> {
    case: &'a str,
    /// The idempotency token both calls carry.
    token: &'a str,
    /// The members the FIRST create names beside its own name.
    first: &'a [(&'a str, Value)],
    /// The members the second create names instead, with a name of its own where it differs.
    second: &'a [(&'a str, Value)],
}

/// A `CreatePatchBaseline` repeated under one token reports the baseline that token already
/// minted; one that changes any member of the request is refused
/// `IdempotentParameterMismatch` with no message text, and mints nothing.
#[tokio::test]
async fn a_patch_baseline_token_binds_the_create_it_answered() {
    let (router, _engine) = router_with_engine();
    let rows = [
        BaselineRow {
            case: "another description",
            token: "11111111-1111-4111-8111-111111111111",
            first: &[("Description", json!("the first description"))],
            second: &[("Description", json!("another description"))],
        },
        BaselineRow {
            case: "a description where the first create carried none",
            token: "22222222-2222-4222-8222-222222222222",
            first: &[],
            second: &[("Description", json!("a description"))],
        },
        BaselineRow {
            case: "another operating system",
            token: "33333333-3333-4333-8333-333333333333",
            first: &[("OperatingSystem", json!("WINDOWS"))],
            second: &[("OperatingSystem", json!("AMAZON_LINUX_2"))],
        },
        BaselineRow {
            case: "another approved patch",
            token: "44444444-4444-4444-8444-444444444444",
            first: &[("ApprovedPatches", json!(["KB5000001"]))],
            second: &[("ApprovedPatches", json!(["KB5000001", "KB5000002"]))],
        },
        BaselineRow {
            case: "another compliance level for the approved patches",
            token: "55555555-5555-4555-8555-555555555555",
            first: &[("ApprovedPatchesComplianceLevel", json!("LOW"))],
            second: &[("ApprovedPatchesComplianceLevel", json!("CRITICAL"))],
        },
    ];

    for (row_number, row) in rows.iter().enumerate() {
        let name = format!("sim2real-token-baseline-{row_number}");
        let minted = create_baseline_ok(
            &router,
            row.case,
            &baseline(&name, row.token, row.first),
        )
        .await;

        // The SAME request under that token is the same create: one baseline, one id.
        let replayed = create_baseline_ok(
            &router,
            &format!("{} replayed", row.case),
            &baseline(&name, row.token, row.first),
        )
        .await;
        assert_eq!(
            replayed, minted,
            "case {}: a replay under one token reports the baseline it minted, got {replayed} \
             against {minted}",
            row.case
        );

        // A DIFFERENT request under it is refused, and mints nothing.
        let (status, response) = call(
            &router,
            "CreatePatchBaseline",
            &baseline(&name, row.token, row.second),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {}: the changed retry must be refused, got {status} {response}",
            row.case
        );
        assert_eq!(
            error_code(&response),
            MISMATCH,
            "case {}: expected {MISMATCH}, got {response}",
            row.case
        );
        let message = error_message(&response);
        assert_eq!(
            message, MISMATCH_SENTENCE,
            "case {}: expected {MISMATCH_SENTENCE:?}, got {message:?}",
            row.case
        );
        assert!(
            response["Message"].is_null() && response["message"].is_null(),
            "case {}: the refusal carries no message member at all, got {response}",
            row.case
        );

        let (status, described) = call(
            &router,
            "DescribePatchBaselines",
            &json!({
                "Filters": [{ "Key": "NAME_PREFIX", "Values": [name] }]
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {}: the baselines must be reported, got {status} {described}",
            row.case
        );
        let identities = described["BaselineIdentities"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        assert_eq!(
            identities.len(),
            1,
            "case {}: one create was served, so one baseline stands, got {described}",
            row.case
        );
        assert_eq!(
            identities[0]["BaselineId"].as_str(),
            Some(minted.as_str()),
            "case {}: the baseline that stands is the one the token minted, got {described}",
            row.case
        );
    }
}

/// One row of the inventory table: which member of the delete the second call changes.
struct DeleteRow<'a> {
    case: &'a str,
    /// The token both calls carry.
    token: &'a str,
    /// The members the FIRST delete names beside its type name.
    first: &'a [(&'a str, Value)],
    /// The members the second delete names instead.
    second: &'a [(&'a str, Value)],
    /// The type name the second delete addresses, where the row changes it.
    second_type: Option<&'a str>,
}

/// A `DeleteInventory` body addressing `type_name` under `token`.
fn delete(type_name: &str, token: &str, members: &[(&str, Value)]) -> Value {
    let mut body = json!({ "TypeName": type_name, "ClientToken": token });
    for (member, value) in members {
        body[*member] = value.clone();
    }
    body
}

/// A `DeleteInventory` repeated under one token is the deletion that token already recorded,
/// and one that changes any member of the request is refused
/// `InvalidDeleteInventoryParametersException` — so no second deletion is recorded under one
/// token.
#[tokio::test]
async fn an_inventory_deletion_token_binds_the_delete_it_answered() {
    let rows = [
        DeleteRow {
            case: "another schema option",
            token: "66666666-6666-4666-8666-666666666666",
            first: &[],
            second: &[("SchemaDeleteOption", json!("DeleteSchema"))],
            second_type: None,
        },
        DeleteRow {
            case: "the other schema option",
            token: "77777777-7777-4777-8777-777777777777",
            first: &[("SchemaDeleteOption", json!("DisableSchema"))],
            second: &[("SchemaDeleteOption", json!("DeleteSchema"))],
            second_type: None,
        },
        DeleteRow {
            case: "a dry run where the first delete was not one",
            token: "88888888-8888-4888-8888-888888888888",
            first: &[],
            second: &[("DryRun", json!(true))],
            second_type: None,
        },
        DeleteRow {
            case: "another type name",
            token: "99999999-9999-4999-8999-999999999999",
            first: &[],
            second: &[],
            second_type: Some(SECOND_CUSTOM_TYPE),
        },
    ];

    for row in &rows {
        // A store of its own per row: a delete removes what it addresses, so the rows cannot
        // share the inventory they delete.
        let (router, engine) = router_with_engine();
        register(&engine, REGION, NODE);
        let (status, written) = call(
            &router,
            "PutInventory",
            &json!({
                "InstanceId": NODE,
                "Items": [
                    item(CUSTOM_TYPE, json!([{ "RackLocation": "Bay B/Row 4" }])),
                    item(SECOND_CUSTOM_TYPE, json!([{ "Standard": "CIS" }])),
                ],
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {}: the inventory must be written, got {status} {written}",
            row.case
        );

        let (status, first) = call(
            &router,
            "DeleteInventory",
            &delete(CUSTOM_TYPE, row.token, row.first),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {}: the first delete must be served, got {status} {first}",
            row.case
        );

        // The same request again is the same deletion.
        let (status, replayed) = call(
            &router,
            "DeleteInventory",
            &delete(CUSTOM_TYPE, row.token, row.first),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {}: the replay must be served, got {status} {replayed}",
            row.case
        );
        assert_eq!(
            replayed["DeletionId"], first["DeletionId"],
            "case {}: the replay is the deletion the token recorded, got {replayed}",
            row.case
        );

        // A different request under it is refused.
        let (status, response) = call(
            &router,
            "DeleteInventory",
            &delete(
                row.second_type.unwrap_or(CUSTOM_TYPE),
                row.token,
                row.second,
            ),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {}: the changed call must be refused, got {status} {response}",
            row.case
        );
        assert_eq!(
            error_code(&response),
            INVALID_DELETE_PARAMETERS,
            "case {}: expected {INVALID_DELETE_PARAMETERS}, got {response}",
            row.case
        );
        assert_eq!(
            error_message(&response),
            INVALID_DELETE_SENTENCE,
            "case {}: expected the sentence that class states, got {}",
            row.case,
            error_message(&response)
        );

        // One delete was served under that token, so one deletion is recorded.
        let (status, described) = call(&router, "DescribeInventoryDeletions", &json!({})).await;
        assert_eq!(
            status, 200,
            "case {}: the deletions must be reported, got {status} {described}",
            row.case
        );
        assert_eq!(
            described["InventoryDeletions"]
                .as_array()
                .map(Vec::len)
                .unwrap_or_default(),
            1,
            "case {}: one deletion was performed, so one is recorded, got {described}",
            row.case
        );
    }
}
