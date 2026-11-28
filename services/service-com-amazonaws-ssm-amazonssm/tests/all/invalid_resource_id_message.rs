// SPDX-License-Identifier: CC0-1.0

//! What the modelled `InvalidResourceId` refusal of this service SAYS when the `ResourceId`
//! it refused had to name a managed node.
//!
//! RULE under test: **an `InvalidResourceId` refusal of a call whose resource had to be a
//! managed node carries a `Message` naming the id the request supplied and stating that it is
//! not a valid managed instance id** — fixed text around the one variable part, which is the
//! offending value taken from the request verbatim
//! (`service_com_amazonaws_ssm_amazonssm::state::invalid_managed_node_resource_id_message`).
//! The modelled `InvalidResourceId` shape declares no member at all
//! (`smithy_query(query="shape",shape="InvalidResourceId")`), so the sentence travels in the
//! `Message` member the service puts it in, beside the error code every one of these refusals
//! carries; the status is 400 and the class is `InvalidResourceId` in every case.
//!
//! The rule belongs to the IDENTIFIER SPACE rather than to one operation, so the rows span
//! every operation whose refused id had to be a managed node's — the compliance put, the
//! compliance read, and the three operations of the tag plane under the `ManagedInstance`
//! resource type — and along what makes the id name no node: a well-formed id nothing
//! registered, a node registered at another Region's endpoint, a hybrid-activation id, a
//! value of no node-id form at all, an ARN, and a value at the modelled length ceiling. The
//! other direction is pinned too: a refusal of an id of ANOTHER identifier space keeps the
//! messageless modelled refusal, and a registered node is served rather than refused, so
//! wording this refusal refuses nothing new.
//!
//! Every case goes through the front door a client uses — the shared harness in
//! `all/parameter_store.rs` dispatches `POST /` with `X-Amz-Target: AmazonSSM.<Operation>`
//! through the multi-service router. The ONE thing seeded through the engine is a registered
//! managed node, because no call of this service registers one.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::compliance_items::{register, MANAGED_INSTANCE};
use crate::parameter_store::{
    call_in_region, error_code, error_message, router_with_engine, tag_list, REGION,
};

/// A second Region, so a row can refuse a node registered at another endpoint.
const OTHER_REGION: &str = "us-east-1";

/// The node every served case reports compliance about: an EC2 node id of the 17-character
/// form the modelled `InstanceId` pattern admits (`^(^i-(\w{8}|\w{17})$)|(^mi-\w{17}$)$`).
const NODE: &str = "i-0123456789abcdef0";

/// A node registered at [`OTHER_REGION`] alone, so this Region holds nothing under it.
const NODE_ELSEWHERE: &str = "i-0abc1234";

/// A compliance type of the caller's own namespace
/// (`PutComplianceItemsRequest$ComplianceType`).
const COMPLIANCE_TYPE: &str = "Custom:Probe";

/// The instant every put reports its execution at, as epoch seconds.
const EXECUTION_TIME: i64 = 1_700_000_000;

/// The sentence the rule states for `resource_id`, written out here rather than read from the
/// service, so the test pins the wording instead of echoing it.
fn not_a_managed_instance(resource_id: &str) -> String {
    format!("Resource id {resource_id} is not a valid managed instance id.")
}

/// A `ResourceId` at the ceiling the modelled `ComplianceResourceId` declares (`@length
/// 1..100`), which the boundary admits and no registration minted.
fn longest_resource_id() -> String {
    format!("i-{}", "0".repeat(98))
}

/// A router with just this service mounted, and the engine behind it.
fn service() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    router_with_engine()
}

/// `PutComplianceItems` about `resource_id`, signed for `region`.
async fn put(
    router: &MultiServiceRouter,
    region: &str,
    resource_id: &str,
) -> (u16, Value) {
    call_in_region(
        router,
        region,
        "PutComplianceItems",
        &json!({
            "ResourceId": resource_id,
            "ResourceType": MANAGED_INSTANCE,
            "ComplianceType": COMPLIANCE_TYPE,
            "ExecutionSummary": { "ExecutionTime": EXECUTION_TIME },
            "Items": [{ "Severity": "HIGH", "Status": "NON_COMPLIANT" }],
        }),
    )
    .await
}

/// `ListComplianceItems` narrowed to `resource_ids`, signed for [`REGION`].
async fn list_items(router: &MultiServiceRouter, resource_ids: &[&str]) -> (u16, Value) {
    call_in_region(
        router,
        REGION,
        "ListComplianceItems",
        &json!({ "ResourceIds": resource_ids }),
    )
    .await
}

/// Every operation of the tag plane, each called with the same `(ResourceType, ResourceId)`
/// pair: the three answers, by operation name.
async fn tag_calls(
    router: &MultiServiceRouter,
    resource_type: &str,
    resource_id: &str,
) -> Vec<(&'static str, (u16, Value))> {
    let add = call_in_region(
        router,
        REGION,
        "AddTagsToResource",
        &json!({
            "ResourceType": resource_type,
            "ResourceId": resource_id,
            "Tags": tag_list(&[("Owner", "DbAdmin")]),
        }),
    )
    .await;
    let listed = call_in_region(
        router,
        REGION,
        "ListTagsForResource",
        &json!({ "ResourceType": resource_type, "ResourceId": resource_id }),
    )
    .await;
    let removed = call_in_region(
        router,
        REGION,
        "RemoveTagsFromResource",
        &json!({
            "ResourceType": resource_type,
            "ResourceId": resource_id,
            "TagKeys": ["Owner"],
        }),
    )
    .await;
    vec![
        ("AddTagsToResource", add),
        ("ListTagsForResource", listed),
        ("RemoveTagsFromResource", removed),
    ]
}

/// Assert that `body` is the refusal the rule states for `resource_id`, under `case`.
fn refusal_names(case: &str, status: u16, body: &Value, resource_id: &str) {
    assert_eq!(
        status, 400,
        "case {case:?}: expected the refusal at 400, got {status} with {body}"
    );
    assert_eq!(
        error_code(body),
        "InvalidResourceId",
        "case {case:?}: expected the InvalidResourceId class, got {body}"
    );
    let expected = not_a_managed_instance(resource_id);
    assert_eq!(
        error_message(body),
        expected,
        "case {case:?}: expected {expected:?}, got {:?}",
        error_message(body)
    );
    // The member the sentence travels in is spelled with a capital `M`, the way this
    // service's error shapes that DO declare a message member spell it.
    assert_eq!(
        body["Message"].as_str(),
        Some(expected.as_str()),
        "case {case:?}: expected the sentence in the Message member, got {body}"
    );
}

/// RULE: the compliance put's `InvalidResourceId` names the `ResourceId` it rejected, over
/// every form of id that names no managed node of the Region.
#[tokio::test]
async fn the_compliance_put_names_the_resource_id_it_rejected() {
    let (router, engine) = service();
    register(&engine, REGION, NODE);
    register(&engine, OTHER_REGION, NODE_ELSEWHERE);

    let longest = longest_resource_id();
    // (case, the Region the put is signed for, the id it names)
    let rows: Vec<(&str, &str, &str)> = vec![
        ("a well-formed id no registration minted", REGION, "i-0dead999"),
        (
            "a hybrid-activation id nothing registered",
            REGION,
            "mi-0123456789abcdef0",
        ),
        ("a value of no node-id form at all", REGION, "not-an-instance-id"),
        (
            "an instance ARN rather than an instance id",
            REGION,
            "arn:aws:ec2:us-west-2:111122223333:instance/i-0123456789abcdef0",
        ),
        ("a node registered at another endpoint", REGION, NODE_ELSEWHERE),
        (
            "this Region's node, put at the other endpoint",
            OTHER_REGION,
            NODE,
        ),
        ("an id at the modelled length ceiling", REGION, longest.as_str()),
    ];

    for (case, region, resource_id) in rows {
        let (status, body) = put(&router, region, resource_id).await;
        refusal_names(case, status, &body, resource_id);
    }
}

/// RULE, on the read of the same plane: the entry NAMED is the first `ResourceIds` entry that
/// is no managed-node id, in the order the request listed them.
#[tokio::test]
async fn the_compliance_read_names_the_resource_id_it_rejected() {
    let (router, engine) = service();
    register(&engine, REGION, NODE);

    // (case, the ResourceIds the read carries, the entry the refusal must name)
    let rows: Vec<(&str, Vec<&str>, &str)> = vec![
        ("one entry of no node-id form", vec!["not-an-instance-id"], "not-an-instance-id"),
        ("an entry too short for either form", vec!["i-zzz"], "i-zzz"),
        ("a hybrid id of the wrong length", vec!["mi-short"], "mi-short"),
        (
            "TWO offending entries, of which the first is named",
            vec!["i-zzz", "mi-short"],
            "i-zzz",
        ),
        (
            "a well-formed entry followed by an offending one",
            vec![NODE, "nope"],
            "nope",
        ),
    ];

    for (case, resource_ids, named) in rows {
        let (status, body) = list_items(&router, &resource_ids).await;
        refusal_names(case, status, &body, named);
    }
}

/// RULE, across the plane boundary: the tag plane refuses an id that had to be a managed
/// node's with the SAME sentence, and an id of another identifier space keeps the messageless
/// modelled refusal — the sentence belongs to the space the id had to be a member of.
#[tokio::test]
async fn the_tag_plane_words_a_managed_node_refusal_the_same_way() {
    let (router, engine) = service();
    register(&engine, REGION, NODE);
    register(&engine, OTHER_REGION, NODE_ELSEWHERE);

    // (case, the ResourceId sent under ResourceType=ManagedInstance)
    let managed_node_rows: [(&str, &str); 4] = [
        ("a well-formed id no registration minted", "i-0dead999"),
        ("a hybrid-activation id nothing registered", "mi-0123456789abcdef0"),
        ("a value of no node-id form at all", "not-an-instance-id"),
        ("a node registered at another endpoint", NODE_ELSEWHERE),
    ];
    for (case, resource_id) in managed_node_rows {
        for (operation, (status, body)) in tag_calls(&router, MANAGED_INSTANCE, resource_id).await {
            refusal_names(&format!("{operation}: {case}"), status, &body, resource_id);
        }
    }

    // (case, resource type, an id of that type's space naming nothing)
    let other_space_rows: [(&str, &str, &str); 4] = [
        ("a parameter name nothing put", "Parameter", "/Tags/NobodyPutThis"),
        ("a document name nothing created", "Document", "ADocumentNobodyCreated"),
        ("a window id nothing created", "MaintenanceWindow", "mw-00000000000000000"),
        ("a baseline id nothing created", "PatchBaseline", "pb-00000000000000000"),
    ];
    for (case, resource_type, resource_id) in other_space_rows {
        for (operation, (status, body)) in tag_calls(&router, resource_type, resource_id).await {
            assert_eq!(
                (status, error_code(&body).as_str()),
                (400, "InvalidResourceId"),
                "case {operation}: {case:?}: expected the existence refusal, got {status} with \
                 {body}"
            );
            assert_eq!(
                error_message(&body),
                "",
                "case {operation}: {case:?}: an id of another space keeps the messageless \
                 refusal, got {body}"
            );
        }
    }
}

/// RULE, at the other end of the value range: the sentence is never sized by the request. The
/// tag plane's `ResourceId` is a member this model bounds by no length at all, so a refusal of
/// an enormous one quotes the ceiling-length prefix of it followed by the marker naming the
/// whole value's byte count — the one rendering every refusal of this tree quotes a caller's
/// value with (`service_common::validation::quoted_echo`).
#[tokio::test]
async fn an_enormous_resource_id_is_quoted_under_the_shared_ceiling() {
    let (router, engine) = service();
    register(&engine, REGION, NODE);

    let enormous = format!("i-{}", "0".repeat(20_000));
    let marker = format!(
        "... [{} bytes] is not a valid managed instance id.",
        enormous.len()
    );
    for (operation, (status, body)) in tag_calls(&router, MANAGED_INSTANCE, &enormous).await {
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, "InvalidResourceId"),
            "case {operation}: expected the refusal at 400, got {status} with {body}"
        );
        let message = error_message(&body);
        assert!(
            message.starts_with("Resource id i-000") && message.ends_with(&marker),
            "case {operation}: expected the elided id and {marker:?}, got a message of {} \
             bytes: {:?}",
            message.len(),
            &message[..message.len().min(80)]
        );
        assert!(
            message.len() < enormous.len(),
            "case {operation}: expected a message smaller than the id the request carried, \
             got {} bytes for {} bytes",
            message.len(),
            enormous.len()
        );
    }
}

/// The other direction: wording this refusal refuses nothing new — a registered node is
/// served by every operation the rule covers.
#[tokio::test]
async fn a_registered_node_is_still_served() {
    let (router, engine) = service();
    register(&engine, REGION, NODE);

    let (status, body) = put(&router, REGION, NODE).await;
    assert_eq!(
        status, 200,
        "a put about a registered node must be served, got {status} with {body}"
    );

    let (status, body) = list_items(&router, &[NODE]).await;
    assert_eq!(
        status, 200,
        "a read of a registered node must be served, got {status} with {body}"
    );

    for (operation, (status, body)) in tag_calls(&router, MANAGED_INSTANCE, NODE).await {
        assert_eq!(
            status, 200,
            "{operation} of a registered node must be served, got {status} with {body}"
        );
    }
}
