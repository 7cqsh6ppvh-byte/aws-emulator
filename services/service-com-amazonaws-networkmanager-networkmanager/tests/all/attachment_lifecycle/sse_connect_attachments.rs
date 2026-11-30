// SPDX-License-Identifier: CC0-1.0

//! End-to-end coverage of what an SSE connect is ATTACHED to, and of the routes that follow
//! from those attachments: `CreateSseConnectAttachment`, `GetSseConnectAttachment`,
//! `CreateSseConnectTransitGatewayAttachment`, `GetSseConnectTransitGatewayAttachment`,
//! `ListSseConnectTransitGatewayAttachments`,
//! `DeleteSseConnectTransitGatewayAttachment` and `GetSseConnectRoutes`, driven over HTTP.
//!
//! The rules under test:
//!
//! * a core network's attachment to an SSE connect is an attachment of THAT CORE NETWORK, in
//!   the one attachment store every kind lives in, so `ListAttachments`, `ListTagsForResource`
//!   and `DeleteAttachment` serve it like any other, it sits at no edge location, and each
//!   reader answers only for its own kind;
//! * a transit gateway attachment is a resource of its own, in the Region of the gateway it
//!   attaches, and the Regions a connect reports as having attachments are derived from the
//!   attachments that exist;
//! * the routes a connect holds in a Region are computed from the connect and those
//!   attachments — what the attached networks send out goes to the SSE provider, what the
//!   provider sends back goes to the attachments carrying traffic there — and the filters
//!   narrow that table by what a destination really carries.
//!
//! Every call goes through the real `MultiServiceRouter`, so the restJson1 routes and the
//! label, query and body bindings are exercised as a client hits them. Nothing reaches into
//! `crate::state` for a resource: an attachment is only ever observed through the operations,
//! and every wait is on a CONDITION, looked at again until it holds.

use serde_json::{json, Value};

use service_com_amazonaws_networkmanager_networkmanager::state::{
    ATTACHMENT_KIND, FIELD_DESTINATION_FILTERS, FIELD_EXACT_CIDR_MATCHES, FIELD_REGION_NAME,
    PEER_HEALTH_HEALTHY, SSE_CONNECT_KIND, SSE_CONNECT_TRANSIT_GATEWAY_ATTACHMENT_ID_PREFIX,
    SSE_CONNECT_TRANSIT_GATEWAY_ATTACHMENT_KIND, SSE_ROUTE_SOURCE_ATTACHED_NETWORK,
    SSE_ROUTE_SOURCE_SSE, SSE_ROUTE_TYPE_DEFAULT, STATE_AVAILABLE, STATE_CREATING,
    STATE_DELETING, STATE_PENDING_ATTACHMENT_ACCEPTANCE,
};

use crate::attachment_lifecycle::{
    attachment_id, core_network_at, create_vpc_attachment, subnet_arn, vpc_arn, ATTACHMENT,
};
use crate::global_network_lifecycle::sse_connects::{
    await_available, connect_of, create as create_connect, delete as delete_connect, get as
    get_connect, id_of as connect_id_of, poll_until, read as read_connect,
};
use crate::global_network_lifecycle::{error_code, expected_arn, is_minted_id, Emulator};
use crate::resource_tagging::{list_tags, tag};
use crate::transit_gateway_peering::{own_account, transit_gateway_arn};

/// The id prefix of the attachment a transit gateway holds for an SSE connect: the same one a
/// transit gateway PEERING's attachment carries.
const GATEWAY_ATTACHMENT: &str = "tgw-attach";

/// `CreateSseConnectAttachment`.
async fn create_core_network_attachment(emulator: &Emulator, body: Value) -> (u16, Value) {
    emulator.post("/sse-connect-attachments", body).await
}

/// `GetSseConnectAttachment`.
async fn get_core_network_attachment(emulator: &Emulator, id: &str) -> (u16, Value) {
    emulator
        .get(&format!("/sse-connect-attachments/{id}"))
        .await
}

/// `CreateSseConnectTransitGatewayAttachment`.
async fn create_gateway_attachment(emulator: &Emulator, body: Value) -> (u16, Value) {
    emulator.post("/sse-connect-tgw-attachments", body).await
}

/// `GetSseConnectTransitGatewayAttachment`.
async fn get_gateway_attachment(emulator: &Emulator, id: &str) -> (u16, Value) {
    emulator
        .get(&format!("/sse-connect-tgw-attachments/{id}"))
        .await
}

/// `DeleteSseConnectTransitGatewayAttachment`, with `query` appended to the URI.
async fn delete_gateway_attachment(emulator: &Emulator, id: &str, query: &str) -> (u16, Value) {
    let uri = if query.is_empty() {
        format!("/sse-connect-tgw-attachments/{id}")
    } else {
        format!("/sse-connect-tgw-attachments/{id}?{query}")
    };
    emulator.delete(&uri).await
}

/// `ListSseConnectTransitGatewayAttachments` with `query` appended to the URI.
async fn list_gateway_attachments(emulator: &Emulator, query: &str) -> (u16, Value) {
    let uri = if query.is_empty() {
        "/sse-connect-tgw-attachments".to_string()
    } else {
        format!("/sse-connect-tgw-attachments?{query}")
    };
    emulator.get(&uri).await
}

/// `GetSseConnectRoutes` for the connect `id` with the request body `body`.
async fn get_routes(emulator: &Emulator, id: &str, body: Value) -> (u16, Value) {
    emulator
        .post(&format!("/sse-connects/{id}/routes"), body)
        .await
}

/// `DeleteAttachment`, the one operation that removes an attachment of a core network,
/// whatever kind it is.
async fn delete_attachment(emulator: &Emulator, id: &str) -> (u16, Value) {
    emulator.delete(&format!("/attachments/{id}")).await
}

/// `ListAttachments` with `query` appended to the URI.
async fn list_attachments(emulator: &Emulator, query: &str) -> (u16, Value) {
    let uri = if query.is_empty() {
        "/attachments".to_string()
    } else {
        format!("/attachments?{query}")
    };
    emulator.get(&uri).await
}

/// Create an SSE connect peering in `regions` and wait until it is `AVAILABLE`, answering
/// `(id, ARN)`.
async fn connect_in(
    emulator: &Emulator,
    case: &str,
    vendor: &str,
    regions: &[&str],
) -> (String, String) {
    let (status, created) = create_connect(
        emulator,
        json!({ "SseVendor": vendor, "SseRegions": regions }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateSseConnect expected 200, got {status} with {created}"
    );
    let id = connect_id_of(case, &created);
    await_available(emulator, case, &id).await;
    let arn = expected_arn(SSE_CONNECT_KIND, &id);
    (id, arn)
}

/// The `SseConnectAttachment` of an answer that carries one.
fn core_network_attachment_of(case: &str, body: &Value) -> Value {
    let attachment = body["SseConnectAttachment"].clone();
    assert!(
        attachment.is_object(),
        "case {case:?}: the answer must carry an SseConnectAttachment, got {body}"
    );
    attachment
}

/// The `SseConnectTransitGatewayAttachment` of an answer that carries one.
fn gateway_attachment_of(case: &str, body: &Value) -> Value {
    let attachment = body["SseConnectTransitGatewayAttachment"].clone();
    assert!(
        attachment.is_object(),
        "case {case:?}: the answer must carry an SseConnectTransitGatewayAttachment, got {body}"
    );
    attachment
}

/// The state the SSE connect core network attachment `id` reports now.
async fn core_network_attachment_state(emulator: &Emulator, case: &str, id: &str) -> String {
    let (status, body) = get_core_network_attachment(emulator, id).await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetSseConnectAttachment expected 200, got {status} with {body}"
    );
    core_network_attachment_of(case, &body)["Attachment"]["State"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no Attachment.State in {body}"))
        .to_string()
}

/// The state the transit gateway attachment `id` reports now.
async fn gateway_attachment_state(emulator: &Emulator, case: &str, id: &str) -> String {
    let (status, body) = get_gateway_attachment(emulator, id).await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetSseConnectTransitGatewayAttachment expected 200, got {status} with {body}"
    );
    gateway_attachment_of(case, &body)["State"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no State in {body}"))
        .to_string()
}

/// The Regions a connect reports as holding attachments.
fn attachment_regions(case: &str, connect: &Value) -> Vec<String> {
    connect["AttachmentRegions"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: no AttachmentRegions in {connect}"))
        .iter()
        .map(|region| {
            region["RegionName"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: no RegionName in {region}"))
                .to_string()
        })
        .collect()
}

#[tokio::test]
async fn an_sse_connect_core_network_attachment_is_an_attachment_of_its_core_network() {
    let case = "core network attachment";
    let emulator = Emulator::new();
    let (_, core_network) = core_network_at(&emulator, case, &["us-west-2", "eu-west-1"]).await;
    let (connect, connect_arn) = connect_in(&emulator, case, "attached-sse", &["us-west-2", "eu-west-1"]).await;

    let (status, created) = create_core_network_attachment(
        &emulator,
        json!({
            "CoreNetworkId": core_network,
            "SseConnectArn": connect_arn,
            "Tags": [tag("Name", "sse")],
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateSseConnectAttachment expected 200, got {status} with {created}"
    );
    let wrapper = core_network_attachment_of(case, &created);
    let attachment = &wrapper["Attachment"];
    let id = attachment_id(case, &wrapper);
    assert!(
        is_minted_id(&id, ATTACHMENT),
        "case {case:?}: expected a minted {ATTACHMENT} id, got {id:?}"
    );
    assert_eq!(
        wrapper["SseConnectArn"], json!(connect_arn),
        "case {case:?}: the attachment must name the connect it attaches, got {wrapper}"
    );
    assert_eq!(
        attachment["CoreNetworkId"], json!(core_network),
        "case {case:?}: the attachment must back-reference its core network, got {attachment}"
    );
    assert_eq!(
        attachment["ResourceArn"], json!(connect_arn),
        "case {case:?}: the attached resource IS the SSE connect, got {attachment}"
    );
    // "A core network uses a single attachment to an SSE connect for all Regions, so you
    // don't specify an edge location": the attachment reports neither edge member, and the
    // modelled `AttachmentType` declares no value for this kind, so it reports none.
    assert!(
        attachment["EdgeLocation"].is_null() && attachment["EdgeLocations"].is_null(),
        "case {case:?}: an SSE connect attachment sits at no edge location, got {attachment}"
    );
    assert!(
        attachment["AttachmentType"].is_null(),
        "case {case:?}: the model declares no AttachmentType for this kind, got {attachment}"
    );
    assert_eq!(
        attachment["State"], json!(STATE_CREATING),
        "case {case:?}: a new attachment is {STATE_CREATING}, got {attachment}"
    );
    assert_eq!(
        attachment["OwnerAccountId"], json!(own_account()),
        "case {case:?}: expected the emulator's account id, got {attachment}"
    );
    assert_eq!(
        attachment["Tags"], json!([tag("Name", "sse")]),
        "case {case:?}: expected the tags the create carried, got {attachment}"
    );

    // The attachment settles on its own, and is then readable through its own reader.
    poll_until(case, || async {
        core_network_attachment_state(&emulator, case, &id).await == STATE_AVAILABLE
    })
    .await;

    // One attachment store: the generic listing holds it, the shared tag reader answers for
    // its ARN, and a filter on a modelled attachment type does not select it.
    let (status, listed) = list_attachments(&emulator, "").await;
    assert_eq!(
        status, 200,
        "case {case:?}: ListAttachments expected 200, got {status} with {listed}"
    );
    let listed_ids: Vec<&str> = listed["Attachments"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: no Attachments in {listed}"))
        .iter()
        .filter_map(|held| held["AttachmentId"].as_str())
        .collect();
    assert!(
        listed_ids.contains(&id.as_str()),
        "case {case:?}: the attachment listing must hold {id}, got {listed_ids:?}"
    );
    let (status, tags) = list_tags(&emulator, &expected_arn(ATTACHMENT_KIND, &id)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: ListTagsForResource expected 200, got {status} with {tags}"
    );
    assert_eq!(
        tags, json!([tag("Name", "sse")]),
        "case {case:?}: expected the attachment's stored tags, got {tags}"
    );

    // A VPC attachment of the same core network is the contrast: the type filter selects it
    // and not the SSE connect attachment, and neither reader answers the other's id.
    let (status, vpc) = create_vpc_attachment(
        &emulator,
        json!({
            "CoreNetworkId": core_network,
            "VpcArn": vpc_arn("us-west-2", 1),
            "SubnetArns": [subnet_arn("us-west-2", 1)],
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateVpcAttachment expected 200, got {status} with {vpc}"
    );
    let vpc_id = attachment_id(case, &vpc["VpcAttachment"]);
    let (status, filtered) = list_attachments(&emulator, "attachmentType=VPC").await;
    assert_eq!(
        status, 200,
        "case {case:?}: ListAttachments expected 200, got {status} with {filtered}"
    );
    let filtered_ids: Vec<&str> = filtered["Attachments"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: no Attachments in {filtered}"))
        .iter()
        .filter_map(|held| held["AttachmentId"].as_str())
        .collect();
    assert_eq!(
        filtered_ids,
        vec![vpc_id.as_str()],
        "case {case:?}: a type filter selects the attachments carrying that type only"
    );
    let (status, wrong_kind) = get_core_network_attachment(&emulator, &vpc_id).await;
    assert_eq!(
        status, 404,
        "case {case:?}: a VPC attachment is no SSE connect attachment, got {status} with {wrong_kind}"
    );
    let (status, wrong_kind) = emulator.get(&format!("/vpc-attachments/{id}")).await;
    assert_eq!(
        status, 404,
        "case {case:?}: an SSE connect attachment is no VPC attachment, got {status} with {wrong_kind}"
    );

    // A core network uses ONE attachment to an SSE connect, so a second create is a conflict.
    let (status, refused) = create_core_network_attachment(
        &emulator,
        json!({ "CoreNetworkId": core_network, "SseConnectArn": connect_arn }),
    )
    .await;
    assert_eq!(
        status, 409,
        "case {case:?}: a second attachment of one connect must conflict, got {status} with {refused}"
    );
    assert_eq!(
        error_code(&refused),
        "ConflictException",
        "case {case:?}: unexpected error in {refused}"
    );

    // The core network attachment names no Region, so it adds none to the connect's
    // attachment Regions.
    let connect_now = read_connect(&emulator, case, &connect).await;
    assert_eq!(
        attachment_regions(case, &connect_now),
        Vec::<String>::new(),
        "case {case:?}: a core network attachment serves every Region and names none"
    );

    // "You must delete all attachments of the SSE connect before you delete it."
    let (status, refused) = delete_connect(&emulator, &connect, "").await;
    assert_eq!(
        status, 400,
        "case {case:?}: a connect that is still attached cannot be deleted, got {status} with {refused}"
    );
    assert_eq!(
        error_code(&refused),
        "ValidationException",
        "case {case:?}: unexpected error in {refused}"
    );

    // `DeleteAttachment` removes it like any other attachment of a core network.
    let (status, removed) = delete_attachment(&emulator, &id).await;
    assert_eq!(
        status, 200,
        "case {case:?}: DeleteAttachment expected 200, got {status} with {removed}"
    );
    let (status, gone) = get_core_network_attachment(&emulator, &id).await;
    assert_eq!(
        status, 404,
        "case {case:?}: a deleted attachment must be gone, got {status} with {gone}"
    );
    let (status, deleted) = delete_connect(&emulator, &connect, "").await;
    assert_eq!(
        status, 200,
        "case {case:?}: the connect must be deletable once nothing is attached, got {status} with {deleted}"
    );
    assert_eq!(
        connect_of(case, &deleted)["State"], json!(STATE_DELETING),
        "case {case:?}: a removed connect is reported {STATE_DELETING}, got {deleted}"
    );
}

#[tokio::test]
async fn an_sse_connect_transit_gateway_attachment_is_its_own_resource_in_its_gateway_region() {
    let case = "transit gateway attachment";
    let emulator = Emulator::new();
    let (connect, _) = connect_in(&emulator, case, "gateway-sse", &["us-west-2", "eu-west-1"]).await;

    // "The attachment is in the Region of the transit gateway, which doesn't need to be one
    // of the Regions of the SSE connect": `us-east-1` is no Region of the connect above.
    let gateway = transit_gateway_arn("aws", "us-east-1", &own_account(), 1, 8);
    let (status, created) = create_gateway_attachment(
        &emulator,
        json!({
            "SseConnectId": connect,
            "TransitGatewayArn": gateway,
            "Tags": [tag("Name", "gateway")],
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateSseConnectTransitGatewayAttachment expected 200, got {status} with {created}"
    );
    let attachment = gateway_attachment_of(case, &created);
    let id = attachment["SseConnectTransitGatewayAttachmentId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no id in {created}"))
        .to_string();
    assert!(
        is_minted_id(&id, SSE_CONNECT_TRANSIT_GATEWAY_ATTACHMENT_ID_PREFIX),
        "case {case:?}: expected a minted {SSE_CONNECT_TRANSIT_GATEWAY_ATTACHMENT_ID_PREFIX} id, got {id:?}"
    );
    assert_eq!(
        attachment["SseConnectTransitGatewayAttachmentArn"],
        json!(expected_arn(
            SSE_CONNECT_TRANSIT_GATEWAY_ATTACHMENT_KIND,
            &id
        )),
        "case {case:?}: unexpected ARN in {attachment}"
    );
    assert_eq!(
        attachment["SseConnectId"], json!(connect),
        "case {case:?}: the attachment must back-reference its connect, got {attachment}"
    );
    assert_eq!(
        attachment["TransitGatewayArn"], json!(gateway),
        "case {case:?}: unexpected gateway in {attachment}"
    );
    assert_eq!(
        attachment["OwnerAccountId"], json!(own_account()),
        "case {case:?}: expected the emulator's account id, got {attachment}"
    );
    let gateway_attachment_id = attachment["TransitGatewayAttachmentId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no TransitGatewayAttachmentId in {attachment}"));
    assert!(
        is_minted_id(gateway_attachment_id, GATEWAY_ATTACHMENT),
        "case {case:?}: the gateway's own attachment id must be minted, got {gateway_attachment_id:?}"
    );
    assert_eq!(
        attachment["State"], json!(STATE_CREATING),
        "case {case:?}: an attachment of this account's own gateway is {STATE_CREATING}, got {attachment}"
    );
    assert!(
        attachment["StateReason"].is_null(),
        "case {case:?}: nothing has rejected this attachment, got {attachment}"
    );
    assert_eq!(
        attachment["Tags"], json!([tag("Name", "gateway")]),
        "case {case:?}: expected the tags the create carried, got {attachment}"
    );

    // "If another account owns the transit gateway, the attachment is in the
    // PENDING_ATTACHMENT_ACCEPTANCE state until the transit gateway owner accepts it", and no
    // operation of this service gives that acceptance.
    let foreign_gateway = transit_gateway_arn("aws", "eu-west-2", "210987654321", 2, 8);
    let (status, foreign) = create_gateway_attachment(
        &emulator,
        json!({ "SseConnectId": connect, "TransitGatewayArn": foreign_gateway }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the create of another account's gateway expected 200, got {status} with {foreign}"
    );
    let foreign_attachment = gateway_attachment_of(case, &foreign);
    let foreign_id = foreign_attachment["SseConnectTransitGatewayAttachmentId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no id in {foreign}"))
        .to_string();
    assert_eq!(
        foreign_attachment["State"], json!(STATE_PENDING_ATTACHMENT_ACCEPTANCE),
        "case {case:?}: another account's gateway waits for its owner, got {foreign_attachment}"
    );

    // This account's own attachment settles on its own; the one waiting for another account's
    // acceptance is still waiting, because nothing here can grant it.
    poll_until(case, || async {
        gateway_attachment_state(&emulator, case, &id).await == STATE_AVAILABLE
    })
    .await;
    assert_eq!(
        gateway_attachment_state(&emulator, case, &foreign_id).await,
        STATE_PENDING_ATTACHMENT_ACCEPTANCE,
        "case {case:?}: an attachment nobody accepted stays waiting"
    );

    // The Regions a connect has attachments in are DERIVED from the attachments that exist.
    let connect_now = read_connect(&emulator, case, &connect).await;
    assert_eq!(
        attachment_regions(case, &connect_now),
        vec!["eu-west-2".to_string(), "us-east-1".to_string()],
        "case {case:?}: every Region holding an attachment is reported once, in order"
    );
    for region in connect_now["SseRegions"].as_array().unwrap_or(&Vec::new()) {
        assert_eq!(
            region["PeerHealthStatus"].as_str(),
            Some(PEER_HEALTH_HEALTHY),
            "case {case:?}: attaching a gateway changes nothing about the peerings, got {region}"
        );
    }

    // The listing answers both, in id order, and narrows to one connect where asked.
    let (status, listed) = list_gateway_attachments(&emulator, "").await;
    assert_eq!(
        status, 200,
        "case {case:?}: ListSseConnectTransitGatewayAttachments expected 200, got {status} with {listed}"
    );
    let listed_ids: Vec<&str> = listed["SseConnectTransitGatewayAttachments"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: no attachments in {listed}"))
        .iter()
        .filter_map(|held| held["SseConnectTransitGatewayAttachmentId"].as_str())
        .collect();
    assert_eq!(
        listed_ids,
        vec![id.as_str(), foreign_id.as_str()],
        "case {case:?}: the listing must hold both attachments in id order"
    );
    let (status, selected) =
        list_gateway_attachments(&emulator, &format!("sseConnectId={connect}")).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the selected listing expected 200, got {status} with {selected}"
    );
    assert_eq!(
        selected["SseConnectTransitGatewayAttachments"]
            .as_array()
            .map(Vec::len),
        Some(2),
        "case {case:?}: both attachments belong to this connect, got {selected}"
    );
    let (status, refused) =
        list_gateway_attachments(&emulator, "sseConnectId=sse-connect-00000000000000999").await;
    assert_eq!(
        status, 404,
        "case {case:?}: a selector naming no connect is the missing-resource answer, got {status} with {refused}"
    );

    // One gateway sends its traffic through one SSE connect, so a second attachment of the
    // same gateway is a conflict.
    let (status, refused) = create_gateway_attachment(
        &emulator,
        json!({ "SseConnectId": connect, "TransitGatewayArn": gateway }),
    )
    .await;
    assert_eq!(
        status, 409,
        "case {case:?}: a second attachment of one gateway must conflict, got {status} with {refused}"
    );

    // A string that names no transit gateway is a field failure, and stores nothing.
    let (status, refused) = create_gateway_attachment(
        &emulator,
        json!({ "SseConnectId": connect, "TransitGatewayArn": "arn:aws:ec2:::not-a-gateway" }),
    )
    .await;
    assert_eq!(
        status, 400,
        "case {case:?}: a malformed gateway ARN must be refused, got {status} with {refused}"
    );
    assert_eq!(
        error_code(&refused),
        "ValidationException",
        "case {case:?}: unexpected error in {refused}"
    );

    // The connect cannot be deleted while either attachment stands.
    let (status, refused) = delete_connect(&emulator, &connect, "").await;
    assert_eq!(
        status, 400,
        "case {case:?}: a connect with attachments cannot be deleted, got {status} with {refused}"
    );

    // Deleting an attachment reports it as DELETING, makes a second delete a 404, and drops
    // the Region it held from the connect.
    let (status, removed) = delete_gateway_attachment(&emulator, &id, "").await;
    assert_eq!(
        status, 200,
        "case {case:?}: the delete expected 200, got {status} with {removed}"
    );
    assert_eq!(
        gateway_attachment_of(case, &removed)["State"], json!(STATE_DELETING),
        "case {case:?}: a removed attachment is reported {STATE_DELETING}, got {removed}"
    );
    let (status, gone) = get_gateway_attachment(&emulator, &id).await;
    assert_eq!(
        status, 404,
        "case {case:?}: a deleted attachment must be gone, got {status} with {gone}"
    );
    let connect_now = read_connect(&emulator, case, &connect).await;
    assert_eq!(
        attachment_regions(case, &connect_now),
        vec!["eu-west-2".to_string()],
        "case {case:?}: the Region of a deleted attachment is no longer reported"
    );

    let (status, removed) = delete_gateway_attachment(&emulator, &foreign_id, "").await;
    assert_eq!(
        status, 200,
        "case {case:?}: the second delete expected 200, got {status} with {removed}"
    );
    let (status, deleted) = delete_connect(&emulator, &connect, "").await;
    assert_eq!(
        status, 200,
        "case {case:?}: the connect must be deletable once nothing is attached, got {status} with {deleted}"
    );
    let (status, gone) = get_connect(&emulator, &connect).await;
    assert_eq!(
        status, 404,
        "case {case:?}: a deleted connect must be gone, got {status} with {gone}"
    );
}

/// One route of an answer, as the assertions below compare them: its source and its prefix.
fn route_keys(case: &str, body: &Value) -> Vec<(String, String)> {
    body["Routes"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: no Routes in {body}"))
        .iter()
        .map(|route| {
            (
                route["Source"]
                    .as_str()
                    .unwrap_or_else(|| panic!("case {case:?}: no Source in {route}"))
                    .to_string(),
                route["DestinationCidrBlock"]
                    .as_str()
                    .unwrap_or_else(|| panic!("case {case:?}: no DestinationCidrBlock in {route}"))
                    .to_string(),
            )
        })
        .collect()
}

/// The routes the connect `id` holds in `region`, or a panic naming the answer.
async fn routes_in(emulator: &Emulator, case: &str, id: &str, region: &str) -> Value {
    let (status, body) = get_routes(emulator, id, json!({ "RegionName": region })).await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetSseConnectRoutes expected 200, got {status} with {body}"
    );
    body
}

#[tokio::test]
async fn sse_connect_routes_are_computed_from_the_connect_and_its_attachments() {
    let case = "routes";
    let emulator = Emulator::new();
    let (_, core_network) = core_network_at(&emulator, case, &["us-west-2", "eu-west-1"]).await;
    let (connect, connect_arn) =
        connect_in(&emulator, case, "routed-sse", &["us-west-2", "eu-west-1"]).await;

    // With nothing attached, the table of a peering Region holds the way OUT only: the
    // default route of each address family, leading to the provider in that Region.
    let body = routes_in(&emulator, case, &connect, "us-west-2").await;
    assert_eq!(
        route_keys(case, &body),
        vec![
            (SSE_ROUTE_SOURCE_ATTACHED_NETWORK.to_string(), "0.0.0.0/0".to_string()),
            (SSE_ROUTE_SOURCE_ATTACHED_NETWORK.to_string(), "::/0".to_string()),
        ],
        "case {case:?}: a connect with nothing attached holds the routes out only, got {body}"
    );
    assert_eq!(
        body["Routes"][0]["Destinations"],
        json!([{
            "SseDestination": {
                "SseRegion": "us-west-2",
                "SseVendor": "routed-sse",
                "SseRouteType": SSE_ROUTE_TYPE_DEFAULT,
            }
        }]),
        "case {case:?}: the way out leads to the provider in this Region, got {body}"
    );

    // Attaching a transit gateway in that Region adds the way BACK: what the provider sends
    // the connect goes to the networks attached there.
    let gateway = transit_gateway_arn("aws", "us-west-2", &own_account(), 1, 8);
    let (status, created) = create_gateway_attachment(
        &emulator,
        json!({ "SseConnectId": connect, "TransitGatewayArn": gateway }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the gateway attachment expected 200, got {status} with {created}"
    );
    let gateway_id = gateway_attachment_of(case, &created)["SseConnectTransitGatewayAttachmentId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no id in {created}"))
        .to_string();
    poll_until(case, || async {
        gateway_attachment_state(&emulator, case, &gateway_id).await == STATE_AVAILABLE
    })
    .await;

    // And attaching the core network adds a second destination to that way back: one
    // attachment, serving every Region of the connect.
    let (status, created) = create_core_network_attachment(
        &emulator,
        json!({ "CoreNetworkId": core_network, "SseConnectArn": connect_arn }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the core network attachment expected 200, got {status} with {created}"
    );
    let core_attachment = attachment_id(case, &core_network_attachment_of(case, &created));
    poll_until(case, || async {
        core_network_attachment_state(&emulator, case, &core_attachment).await == STATE_AVAILABLE
    })
    .await;

    let body = routes_in(&emulator, case, &connect, "us-west-2").await;
    assert_eq!(
        route_keys(case, &body),
        vec![
            (SSE_ROUTE_SOURCE_ATTACHED_NETWORK.to_string(), "0.0.0.0/0".to_string()),
            (SSE_ROUTE_SOURCE_ATTACHED_NETWORK.to_string(), "::/0".to_string()),
            (SSE_ROUTE_SOURCE_SSE.to_string(), "0.0.0.0/0".to_string()),
            (SSE_ROUTE_SOURCE_SSE.to_string(), "::/0".to_string()),
        ],
        "case {case:?}: both directions are routed once each attachment carries traffic, got {body}"
    );
    let back = body["Routes"]
        .as_array()
        .and_then(|routes| {
            routes
                .iter()
                .find(|route| route["Source"] == json!(SSE_ROUTE_SOURCE_SSE))
                .cloned()
        })
        .unwrap_or_else(|| panic!("case {case:?}: no route from the provider in {body}"));
    assert_eq!(
        back["Destinations"],
        json!([
            { "TransitGatewayDestination": { "SseConnectTransitGatewayAttachmentId": gateway_id } },
            { "CoreNetworkDestination": { "SseConnectCoreNetworkAttachmentId": core_attachment } },
        ]),
        "case {case:?}: the way back leads to every attachment carrying traffic here, got {back}"
    );

    // A peering Region with no transit gateway attached still routes both ways: the way out
    // leads to the provider in that Region, and the way back to the core network attachment,
    // which serves every Region of the connect.
    let body = routes_in(&emulator, case, &connect, "eu-west-1").await;
    assert_eq!(
        route_keys(case, &body),
        vec![
            (SSE_ROUTE_SOURCE_ATTACHED_NETWORK.to_string(), "0.0.0.0/0".to_string()),
            (SSE_ROUTE_SOURCE_ATTACHED_NETWORK.to_string(), "::/0".to_string()),
            (SSE_ROUTE_SOURCE_SSE.to_string(), "0.0.0.0/0".to_string()),
            (SSE_ROUTE_SOURCE_SSE.to_string(), "::/0".to_string()),
        ],
        "case {case:?}: a Region with only the core network attached routes both ways, got {body}"
    );
    let back_here = body["Routes"]
        .as_array()
        .and_then(|routes| {
            routes
                .iter()
                .find(|route| route["Source"] == json!(SSE_ROUTE_SOURCE_SSE))
                .cloned()
        })
        .unwrap_or_else(|| panic!("case {case:?}: no route from the provider in {body}"));
    assert_eq!(
        back_here["Destinations"],
        json!([
            { "CoreNetworkDestination": { "SseConnectCoreNetworkAttachmentId": core_attachment } },
        ]),
        "case {case:?}: no transit gateway is attached in this Region, got {back_here}"
    );

    // A Region that only holds an attachment is one the routes may be read for too: the way
    // out leads through the Regions the connect does peer in.
    let far_gateway = transit_gateway_arn("aws", "ap-south-1", &own_account(), 2, 8);
    let (status, created) = create_gateway_attachment(
        &emulator,
        json!({ "SseConnectId": connect, "TransitGatewayArn": far_gateway }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the far gateway attachment expected 200, got {status} with {created}"
    );
    let body = routes_in(&emulator, case, &connect, "ap-south-1").await;
    assert_eq!(
        body["Routes"][0]["Destinations"],
        json!([
            {
                "SseDestination": {
                    "SseRegion": "us-west-2",
                    "SseVendor": "routed-sse",
                    "SseRouteType": SSE_ROUTE_TYPE_DEFAULT,
                }
            },
            {
                "SseDestination": {
                    "SseRegion": "eu-west-1",
                    "SseVendor": "routed-sse",
                    "SseRouteType": SSE_ROUTE_TYPE_DEFAULT,
                }
            },
        ]),
        "case {case:?}: an attachment Region reaches the provider through the peering Regions, got {body}"
    );

    // FILTERS: a route matches a filter when one of its destinations carries one of the
    // values, and several filters all have to hold.
    let selected = |body: &Value| route_keys(case, body);
    let (status, body) = get_routes(
        &emulator,
        &connect,
        json!({
            "RegionName": "us-west-2",
            "DestinationFilters": { "sse-region": ["us-west-2"] },
        }),
    )
    .await;
    assert_eq!(status, 200, "the sse-region filter expected 200, got {body}");
    assert_eq!(
        selected(&body),
        vec![
            (SSE_ROUTE_SOURCE_ATTACHED_NETWORK.to_string(), "0.0.0.0/0".to_string()),
            (SSE_ROUTE_SOURCE_ATTACHED_NETWORK.to_string(), "::/0".to_string()),
        ],
        "case {case:?}: the Region filter selects the routes toward the provider, got {body}"
    );

    let (status, body) = get_routes(
        &emulator,
        &connect,
        json!({
            "RegionName": "us-west-2",
            "DestinationFilters": {
                "sse-connect-transit-gateway-attachment-id": [gateway_id],
            },
        }),
    )
    .await;
    assert_eq!(status, 200, "the attachment filter expected 200, got {body}");
    assert_eq!(
        selected(&body),
        vec![
            (SSE_ROUTE_SOURCE_SSE.to_string(), "0.0.0.0/0".to_string()),
            (SSE_ROUTE_SOURCE_SSE.to_string(), "::/0".to_string()),
        ],
        "case {case:?}: the gateway-attachment filter selects the routes leading to it, got {body}"
    );

    let (status, body) = get_routes(
        &emulator,
        &connect,
        json!({
            "RegionName": "us-west-2",
            "DestinationFilters": {
                "sse-connect-core-network-attachment-id": [core_attachment],
                "sse-route-type": ["DEFAULT"],
            },
        }),
    )
    .await;
    assert_eq!(status, 200, "two filters expected 200, got {body}");
    assert_eq!(
        selected(&body),
        Vec::<(String, String)>::new(),
        "case {case:?}: no route leads both to an attachment and to the provider, got {body}"
    );

    let (status, body) = get_routes(
        &emulator,
        &connect,
        json!({
            "RegionName": "us-west-2",
            "DestinationFilters": { "sse-route-type": ["SNAT"] },
        }),
    )
    .await;
    assert_eq!(status, 200, "the SNAT filter expected 200, got {body}");
    assert_eq!(
        selected(&body),
        Vec::<(String, String)>::new(),
        "case {case:?}: the provider has assigned no SNAT prefixes here, got {body}"
    );

    let (status, refused) = get_routes(
        &emulator,
        &connect,
        json!({
            "RegionName": "us-west-2",
            "DestinationFilters": { "sse-destination": ["anything"] },
        }),
    )
    .await;
    assert_eq!(
        status, 400,
        "case {case:?}: a filter naming no part of a destination must be refused, got {refused}"
    );
    assert_eq!(
        refused["Fields"][0]["Name"], json!(FIELD_DESTINATION_FILTERS),
        "case {case:?}: the refusal must name the member that carried it, got {refused}"
    );

    // EXACT CIDR MATCHES: one address family, a prefix no route carries, and a value that is
    // no prefix at all.
    let (status, body) = get_routes(
        &emulator,
        &connect,
        json!({ "RegionName": "us-west-2", "ExactCidrMatches": ["0.0.0.0/0"] }),
    )
    .await;
    assert_eq!(status, 200, "an exact match expected 200, got {body}");
    assert_eq!(
        selected(&body),
        vec![
            (SSE_ROUTE_SOURCE_ATTACHED_NETWORK.to_string(), "0.0.0.0/0".to_string()),
            (SSE_ROUTE_SOURCE_SSE.to_string(), "0.0.0.0/0".to_string()),
        ],
        "case {case:?}: an exact match selects the routes carrying that prefix, got {body}"
    );
    let (status, body) = get_routes(
        &emulator,
        &connect,
        json!({ "RegionName": "us-west-2", "ExactCidrMatches": ["10.0.0.0/8"] }),
    )
    .await;
    assert_eq!(status, 200, "an exact match expected 200, got {body}");
    assert_eq!(
        selected(&body),
        Vec::<(String, String)>::new(),
        "case {case:?}: a prefix no route carries selects nothing, got {body}"
    );
    let (status, refused) = get_routes(
        &emulator,
        &connect,
        json!({ "RegionName": "us-west-2", "ExactCidrMatches": ["not-a-prefix"] }),
    )
    .await;
    assert_eq!(
        status, 400,
        "case {case:?}: a match that is no prefix must be refused, got {refused}"
    );
    assert_eq!(
        refused["Fields"][0]["Name"], json!(FIELD_EXACT_CIDR_MATCHES),
        "case {case:?}: the refusal must name the member that carried it, got {refused}"
    );

    // PAGINATION: a client that follows the tokens sees every route exactly once.
    let mut walked: Vec<(String, String)> = Vec::new();
    let mut body = json!({ "RegionName": "us-west-2", "MaxResults": 1 });
    loop {
        let (status, page) = get_routes(&emulator, &connect, body.clone()).await;
        assert_eq!(status, 200, "a page expected 200, got {page}");
        walked.extend(route_keys(case, &page));
        match page["NextToken"].as_str() {
            Some(token) => {
                body = json!({ "RegionName": "us-west-2", "MaxResults": 1, "NextToken": token });
            }
            None => break,
        }
    }
    let whole = routes_in(&emulator, case, &connect, "us-west-2").await;
    assert_eq!(
        walked,
        route_keys(case, &whole),
        "case {case:?}: walking the pages must answer the table once, in order"
    );

    // A Region this connect neither peers in nor holds an attachment in has no route table,
    // which is a refusal on the member that named it rather than an empty page.
    let (status, refused) = get_routes(&emulator, &connect, json!({ "RegionName": "ca-west-1" })).await;
    assert_eq!(
        status, 400,
        "case {case:?}: a Region the connect does not serve must be refused, got {refused}"
    );
    assert_eq!(
        refused["Fields"][0]["Name"], json!(FIELD_REGION_NAME),
        "case {case:?}: the refusal must name the member that carried it, got {refused}"
    );

    // And a connect nothing is stored under is the missing-resource answer.
    let (status, refused) = get_routes(
        &emulator,
        "sse-connect-00000000000000999",
        json!({ "RegionName": "us-west-2" }),
    )
    .await;
    assert_eq!(
        status, 404,
        "case {case:?}: an unknown connect must be 404, got {refused}"
    );
    assert_eq!(
        error_code(&refused),
        "ResourceNotFoundException",
        "case {case:?}: unexpected error in {refused}"
    );
}
