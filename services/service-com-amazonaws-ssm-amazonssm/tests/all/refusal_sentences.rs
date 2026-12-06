// SPDX-License-Identifier: CC0-1.0

//! WHAT A REFUSAL OF THIS SERVICE SAYS, across the planes whose refusals say different things,
//! read through the wire a client reads it on: `POST /` with `X-Amz-Target: AmazonSSM.<op>`
//! over `awsJson1_1`, dispatched by the multi-service router through the shared harness in
//! `all/parameter_store.rs`.
//!
//! RULE under test: **a modelled client refusal of this service carries the service's own
//! sentence for that error class in the `Message` member — the spelling this model's error
//! shapes declare (`smithy_query(query="shape",shape="ResourceInUseException")`) — whose fixed
//! text is the wording of the class and whose variable parts are read from the request and
//! from this endpoint's state; and the refusal is a REPORT, so asking again answers the same
//! body and a call served afterwards sees nothing the refusal wrote.** The sentence is carried
//! by the class rather than by the operation: an `InvalidResourceId` whose id had to name a
//! managed node names that id, and a `ResourceInUseException` of a patch baseline names the
//! patch group whose registration holds it.
//!
//! The rows span the operations this rule reaches across the two planes — the compliance put,
//! the compliance read, and the baseline delete — and, within each, what the rule generalises
//! over: which part of the sentence is variable, whether the rejected value is malformed or
//! merely names nothing, and where in a list of values the rejected one sits. The sentences are
//! written out here rather than read from the crate, so the wording itself is what the
//! assertions check, and each is checked in the `Message` member specifically: the error shapes
//! of this service spell it with a capital `M`, while the front door's own
//! `ValidationException` spells it `message`, and a client reading one finds nothing in the
//! other.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::compliance_items::{register, MANAGED_INSTANCE};
use crate::parameter_store::{call_in_region, error_code, router_with_engine, REGION};
use crate::patch_baseline_deletion::APPROVED_PATCH;

/// The managed node every served call of the compliance plane is about: an EC2 node id of the
/// 17-character form the modelled `InstanceId` pattern admits.
const NODE: &str = "i-0123456789abcdef0";

/// A compliance type of the caller's own namespace
/// (`PutComplianceItemsRequest$ComplianceType`).
const COMPLIANCE_TYPE: &str = "Custom:Probe";

/// The instant every put reports its execution at, as epoch seconds.
const EXECUTION_TIME: i64 = 1_700_000_000;

/// The sentence an `InvalidResourceId` carries when the id it refused had to name a managed
/// node: fixed text around the one variable part, the value the request supplied.
fn not_a_managed_instance(resource_id: &str) -> String {
    format!("Resource id {resource_id} is not a valid managed instance id.")
}

/// The sentence a `ResourceInUseException` carries when a patch group's registration holds the
/// baseline a delete names: fixed text around the one variable part, the group the endpoint
/// holds that registration under.
fn baseline_in_use(patch_group: &str) -> String {
    format!("PatchBaseline to be deleted is used for Patch Group: {patch_group}")
}

/// `PutComplianceItems` about `resource_id`, with the members a served put needs.
fn compliance_put(resource_id: &str) -> Value {
    json!({
        "ResourceId": resource_id,
        "ResourceType": MANAGED_INSTANCE,
        "ComplianceType": COMPLIANCE_TYPE,
        "ExecutionSummary": { "ExecutionTime": EXECUTION_TIME },
        "Items": [{ "Id": "item-1", "Severity": "HIGH", "Status": "NON_COMPLIANT" }],
    })
}

/// One row: the operation, the request body, and the refusal the rule states for it.
struct Row {
    case: &'static str,
    operation: &'static str,
    body: Value,
    code: &'static str,
    message: String,
}

/// Call `row` and assert it is refused exactly as the rule states, twice over: the second call
/// must answer the identical body, because a refusal reports rather than writes.
async fn assert_refused(router: &MultiServiceRouter, row: &Row) {
    let case = row.case;
    let (status, body) = call_in_region(router, REGION, row.operation, &row.body).await;
    assert_eq!(
        status, 400,
        "case {case:?}: expected {} to be refused at 400, got {status} with {body}",
        row.operation
    );
    assert_eq!(
        error_code(&body),
        row.code,
        "case {case:?}: expected the {} class, got {body}",
        row.code
    );
    assert_eq!(
        body["Message"].as_str(),
        Some(row.message.as_str()),
        "case {case:?}: expected {:?} in the Message member, got {body}",
        row.message
    );
    assert!(
        body.get("message").is_none(),
        "case {case:?}: a modelled refusal of this service spells its sentence Message, got \
         {body}"
    );

    let (again_status, again) = call_in_region(router, REGION, row.operation, &row.body).await;
    assert_eq!(
        (again_status, &again),
        (status, &body),
        "case {case:?}: expected the repeated refusal to answer the same body, got \
         {again_status} with {again}"
    );
}

/// `CreatePatchBaseline` at [`REGION`]'s endpoint, answering the `BaselineId` it minted.
async fn create_baseline(router: &MultiServiceRouter, name: &str) -> String {
    let (status, response) = call_in_region(
        router,
        REGION,
        "CreatePatchBaseline",
        &json!({
            "Name": name,
            "OperatingSystem": "WINDOWS",
            "ApprovedPatches": [APPROVED_PATCH],
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "CreatePatchBaseline {name} must succeed, got {status} with {response}"
    );
    response["BaselineId"]
        .as_str()
        .unwrap_or_else(|| panic!("a create reports a BaselineId, got {response}"))
        .to_string()
}

/// `RegisterPatchBaselineForPatchGroup` or its deregister twin, asserting it succeeded.
async fn registration(
    router: &MultiServiceRouter,
    operation: &str,
    baseline_id: &str,
    group: &str,
) {
    let (status, response) = call_in_region(
        router,
        REGION,
        operation,
        &json!({ "BaselineId": baseline_id, "PatchGroup": group }),
    )
    .await;
    assert_eq!(
        status, 200,
        "{operation} of {group:?} must succeed, got {status} with {response}"
    );
}

/// RULE: each of these refusals carries its class's own sentence in the `Message` member, with
/// the variable part taken from the request or from this endpoint's state, and answers the same
/// body however often it is asked.
#[tokio::test]
async fn a_refusal_carries_its_class_sentence_in_the_message_member() {
    let (router, engine) = router_with_engine();
    register(&engine, REGION, NODE);

    let group = "probe-fleet";
    let baseline_id = create_baseline(&router, "Refusal.InUse").await;
    registration(
        &router,
        "RegisterPatchBaselineForPatchGroup",
        &baseline_id,
        group,
    )
    .await;

    let rows = [
        Row {
            case: "a put whose resource id is of no node-id form",
            operation: "PutComplianceItems",
            body: compliance_put("not-an-instance-id"),
            code: "InvalidResourceId",
            message: not_a_managed_instance("not-an-instance-id"),
        },
        Row {
            case: "a put whose well-formed resource id names no node of the Region",
            operation: "PutComplianceItems",
            body: compliance_put("i-0dead999"),
            code: "InvalidResourceId",
            message: not_a_managed_instance("i-0dead999"),
        },
        Row {
            case: "a read whose only resource id is of no node-id form",
            operation: "ListComplianceItems",
            body: json!({ "ResourceIds": ["i-zzz"] }),
            code: "InvalidResourceId",
            message: not_a_managed_instance("i-zzz"),
        },
        Row {
            case: "a read whose offending resource id follows a well-formed one",
            operation: "ListComplianceItems",
            body: json!({ "ResourceIds": [NODE, "mi-short"] }),
            code: "InvalidResourceId",
            message: not_a_managed_instance("mi-short"),
        },
        Row {
            case: "a delete of a baseline a patch group's registration holds",
            operation: "DeletePatchBaseline",
            body: json!({ "BaselineId": baseline_id }),
            code: "ResourceInUseException",
            message: baseline_in_use(group),
        },
    ];

    for row in &rows {
        assert_refused(&router, row).await;
    }

    // Nothing those refusals touched: the put of the registered node is still served and read
    // back, and the delete goes through as soon as the group lets the baseline go.
    let (status, served) = call_in_region(&router, REGION, "PutComplianceItems", &compliance_put(NODE))
        .await;
    assert_eq!(
        status, 200,
        "a put about the registered node must be served, got {status} with {served}"
    );
    let (status, read) = call_in_region(
        &router,
        REGION,
        "ListComplianceItems",
        &json!({ "ResourceIds": [NODE] }),
    )
    .await;
    assert_eq!(
        (status, read["ComplianceItems"].as_array().map(Vec::len)),
        (200, Some(1)),
        "the read must report the one item the served put wrote, got {status} with {read}"
    );

    registration(
        &router,
        "DeregisterPatchBaselineForPatchGroup",
        &baseline_id,
        group,
    )
    .await;
    let (status, deleted) = call_in_region(
        &router,
        REGION,
        "DeletePatchBaseline",
        &json!({ "BaselineId": baseline_id }),
    )
    .await;
    assert_eq!(
        (status, deleted["BaselineId"].as_str()),
        (200, Some(baseline_id.as_str())),
        "the delete must go through once the group lets go, got {status} with {deleted}"
    );
}
