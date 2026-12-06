// SPDX-License-Identifier: CC0-1.0

//! The Amazon API Gateway v2 VPC LINK arms: the link an `AWS::ApiGatewayV2::VpcLink` declares,
//! created in the service that owns it so a client's own `GetVpcLink` and `GetVpcLinks`
//! resolve what the stack publishes. One file of [`super`]'s per-type arms, dispatched to by
//! its `Provisioner`.
//!
//! ## Why it is really created
//!
//! A VPC link is what a PRIVATE integration of an HTTP api names in its `ConnectionId` ("the
//! ID of the VPC link for a private integration", `CreateIntegration$ConnectionId`), and only
//! API Gateway v2 assigns that id: `CreateVpcLink` takes the link's name, its subnets and its
//! security groups and answers the `vpcLinkId` it minted. So a stack whose link exists nowhere
//! publishes an id no integration can be wired with and no read resolves — `GetVpcLink`
//! answers its modelled `NotFoundException` for it, `GetVpcLinks` lists no such link, and
//! nothing can be deleted through that service either.
//!
//! ## The calls, and the wait after the create
//!
//! Each is the one call that service publishes, on the URI that operation's own `@http`
//! binding declares: `CreateVpcLink` (`POST /v2/vpclinks`), whose `name`, `subnetIds`,
//! `securityGroupIds` and `tags` the type's properties are; `UpdateVpcLink`
//! (`PATCH /v2/vpclinks/{VpcLinkId}`), whose one member besides the id is the `name`, which is
//! therefore the one property a changed declaration can apply to the link the stack created;
//! `DeleteVpcLink` (`DELETE /v2/vpclinks/{VpcLinkId}`); and `GetVpcLink`
//! (`GET /v2/vpclinks/{VpcLinkId}`) for the read this provider's readiness and drift both make.
//!
//! The create leaves the resource still coming up: the answer carries the `vpcLinkStatus` the
//! link is in — `PENDING` while its network interfaces are being attached, then `AVAILABLE` for
//! a link that came up, and `FAILED` for one that cannot (`VpcLinkStatus`:
//! `AVAILABLE | DELETING | FAILED | INACTIVE | PENDING`) — and no integration carries traffic
//! through a link that is not available. So [`apigatewayv2_vpc_link_readiness`] answers from
//! that service's own read: the stack holds the resource's creation open while the link is
//! `PENDING`, reports it created once API Gateway v2 reports it `AVAILABLE`, and FAILS the
//! resource for a link that settled anywhere else, rather than publishing an id for a link
//! that carries nothing.

use super::*;

/// The collection every VPC link of the account lives in, which is what `CreateVpcLink` is
/// bound to (`POST /v2/vpclinks`) and what one link hangs off as `/v2/vpclinks/{VpcLinkId}`.
const APIGATEWAYV2_VPC_LINKS_URI: &str = "/v2/vpclinks";

/// The one value this type publishes through `Fn::GetAtt`: the id API Gateway v2 minted for
/// the link, which is also what its `Ref` returns.
///
/// Visible to the rest of this service's state because the return-value catalogue names the
/// attribute it computes a stand-in for by it.
pub(in crate::state) const APIGATEWAYV2_VPC_LINK_ID_ATTRIBUTE: &str = "VpcLinkId";

/// The member every call on a link answers that id in.
const VPC_LINK_ID_MEMBER: &str = "vpcLinkId";

/// The members a read answers the link's STATUS in: the status itself and the description that
/// service gives it ("a message summarizing the cause of the status of the VPC link",
/// `VpcLink$VpcLinkStatusMessage`).
const VPC_LINK_STATUS_MEMBER: &str = "vpcLinkStatus";
const VPC_LINK_STATUS_MESSAGE_MEMBER: &str = "vpcLinkStatusMessage";

/// The `VpcLinkStatus` a link that finished coming up and carries traffic is in, which is what
/// says the resource is created.
const VPC_LINK_AVAILABLE: &str = "AVAILABLE";

/// The `VpcLinkStatus` a link still coming up is in, which is the wait this module holds the
/// resource's creation open for.
const VPC_LINK_PENDING: &str = "PENDING";

/// The one property `UpdateVpcLink` takes besides the id that addresses the link: "the name of
/// the VPC link" (`UpdateVpcLink$Name`). Every other property of the type is one that call
/// does not take, so a declaration changing it replaces the resource
/// (`crate::state::template::replacement_properties` names them for this type).
const VPC_LINK_NAME: &str = "Name";

/// The one call this provider makes that MINTS the link, named so the refusal a failed
/// resource reports carries the diagnostic that provider's own SDK client words
/// ([`crate::state::provisioning::sdk_diagnostics`] keys the shape by the called operation).
const CREATE_VPC_LINK_OPERATION: &str = "CreateVpcLink";

/// The error code API Gateway v2 refuses a create it found a fault in the REQUEST with: its
/// `BadRequestException`, "the request is not valid, for example, the input is incomplete or
/// incorrect" (`smithy_query(query="operation", operation="CreateVpcLink")` declares it at
/// httpError 400).
///
/// Visible to the rest of this service's state because the per-type `HandlerErrorCode` class
/// this provider files such a refusal under is stated beside the other providers'
/// ([`super::Provisioner::handler_error_class`]).
pub(in crate::state) const APIGATEWAYV2_VPC_LINK_BAD_REQUEST: &str = "BadRequestException";

/// The URI that addresses ONE VPC link: the `@httpLabel` the read, the patch and the delete
/// each bind, over the id API Gateway v2 minted — this resource's physical id.
fn vpc_link_uri(vpc_link_id: &str) -> String {
    format!(
        "{APIGATEWAYV2_VPC_LINKS_URI}/{}",
        percent_encoded(vpc_link_id)
    )
}

/// What an answered create or patch reports about the link: the id API Gateway v2 minted,
/// which is this resource's identity and the one attribute the type publishes.
///
/// A call that answered 2xx without it leaves nothing that addresses the link, so it is
/// reported as a failed resource rather than recorded under an identity nothing minted
/// ([`api_gateway_answered`]).
fn vpc_link_created(answered: &Value, operation: &str) -> Result<Created, Refusal> {
    let vpc_link_id = api_gateway_answered(answered, VPC_LINK_ID_MEMBER, operation)?;
    let mut attributes = BTreeMap::new();
    attributes.insert(
        APIGATEWAYV2_VPC_LINK_ID_ATTRIBUTE.to_string(),
        vpc_link_id.clone(),
    );
    Ok(Created {
        physical_resource_id: Some(vpc_link_id),
        attributes,
    })
}

/// Create the VPC link an `AWS::ApiGatewayV2::VpcLink` declares, so a client that deployed the
/// stack reads it back through `apigatewayv2 GetVpcLink` on the id the stack published — and
/// can name that id as the `ConnectionId` of a private integration that really reaches the
/// subnets behind it — rather than an identifier that resolves to nothing.
///
/// Every property of the type IS a `CreateVpcLink` member under the same name with its initial
/// letter lower-cased (`Name`, `SubnetIds`, `SecurityGroupIds`), so the evaluated property
/// document is the request once its member names are re-cased, with the declared tags carried
/// beside the ones CloudFormation gives the resource as the tag MAP that create takes
/// ([`api_gateway_request`]).
pub(in crate::state) async fn create_apigatewayv2_vpc_link(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    let request = api_gateway_request(resource, propagated, &[], &[])?;
    let answered = call_rest_json_named(
        ctx,
        API_GATEWAY_SIGNING_NAME,
        region,
        CREATE_VPC_LINK_OPERATION,
        "POST",
        APIGATEWAYV2_VPC_LINKS_URI,
        Some(&request),
    )
    .await?;
    vpc_link_created(&answered, CREATE_VPC_LINK_OPERATION)
}

/// Apply a changed declaration to the VPC link the stack created, so a client that renames a
/// link through CloudFormation gets the link it already has renamed — under the same
/// `VpcLinkId`, which is what `Ref` returns for the type — rather than a deployment that
/// refuses the change.
///
/// `UpdateVpcLink` (`PATCH /v2/vpclinks/{VpcLinkId}`) is the one call that changes a link that
/// exists, and the one member it takes besides the id is the name — so that is the whole of
/// what this patch carries. A declaration stating no name at all asks for nothing this call can
/// apply, so none is made and the link stays as it is.
pub(in crate::state) async fn update_apigatewayv2_vpc_link(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    declared: &Value,
) -> Result<Created, Refusal> {
    let uri = vpc_link_uri(&resource.physical_resource_id);
    let mut request = Map::new();
    if let Some(name) = declared.get(VPC_LINK_NAME) {
        request.insert(lower_initial(VPC_LINK_NAME), name.clone());
    }
    if request.is_empty() {
        let mut attributes = BTreeMap::new();
        attributes.insert(
            APIGATEWAYV2_VPC_LINK_ID_ATTRIBUTE.to_string(),
            resource.physical_resource_id.clone(),
        );
        return Ok(Created::attributes(attributes));
    }
    let answered = call_rest_json(
        ctx,
        API_GATEWAY_SIGNING_NAME,
        region,
        "PATCH",
        &uri,
        Some(&Value::Object(request)),
    )
    .await?;
    vpc_link_created(&answered, "UpdateVpcLink")
}

/// Delete the VPC link a stack created, addressed by the id it was created under. One API
/// Gateway v2 no longer holds (`NotFoundException`, judged on the CODE) is already in the state
/// the delete asks for.
pub(in crate::state) async fn delete_apigatewayv2_vpc_link(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<(), Refusal> {
    api_gateway_deleted(ctx, region, &vpc_link_uri(physical_resource_id)).await
}

/// The link's configuration as API Gateway v2 reports it, for drift detection: `GetVpcLink`'s
/// own record, read by the same id the delete addresses the link by. One that service no longer
/// holds (`NotFoundException`) was deleted.
///
/// The one property it reports as a SCALAR is the link's name; its subnets and its security
/// groups are LISTS on the wire, so they take no part in the comparison — the position every
/// arm whose property is not a scalar is in, and what `super::drift` documents.
pub(in crate::state) async fn describe_apigatewayv2_vpc_link(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<Option<Value>, Refusal> {
    match read_apigatewayv2_vpc_link(ctx, region, physical_resource_id).await? {
        Some(link) => Ok(Some(reported_as_properties(
            &link,
            &[(VPC_LINK_NAME, "name")],
        ))),
        None => Ok(None),
    }
}

/// Whether API Gateway v2 reports the created link ready for a client to use.
///
/// `CreateVpcLink` answers the link `PENDING`, in which no integration carries traffic through
/// it, and that service reports when it has settled — so the stack holds the resource's
/// creation open until it does, and a client that reads the stack as complete finds a link it
/// can really wire an integration to. A link that settled in any other status — `FAILED` for
/// one that could not be provisioned, either status of a deletion, or a link that service holds
/// none of — fails the resource with what that service reports rather than waiting the window
/// out.
pub(in crate::state) async fn apigatewayv2_vpc_link_readiness(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<Readiness, Refusal> {
    let Some(link) = read_apigatewayv2_vpc_link(ctx, region, physical_resource_id).await? else {
        return Ok(Readiness::Failed(format!(
            "API Gateway v2 holds no VPC link for {physical_resource_id}"
        )));
    };
    match link.get(VPC_LINK_STATUS_MEMBER).and_then(Value::as_str) {
        Some(VPC_LINK_AVAILABLE) => Ok(Readiness::Ready),
        Some(VPC_LINK_PENDING) => Ok(Readiness::Pending(VPC_LINK_PENDING.to_string())),
        // The link settled somewhere nothing brings it out of, or that service reported no
        // status for it at all: either way this provider could not stabilise it.
        _ => Ok(Readiness::Failed(unstabilised_vpc_link_reason(
            physical_resource_id,
            &link,
        ))),
    }
}

/// Why this provider could not stabilise the link, from what API Gateway v2 reported about it.
///
/// `VpcLinkStatusMessage` is "a message summarizing the cause of the status of the VPC link" —
/// the sentence that says WHY the link carries no traffic — so a link carrying one is reported
/// with that message. A link carrying NONE leaves nothing to quote, so what is reported is the
/// status that service DID state, and for a link it reported no status for at all, that there
/// was none. Neither is given an invented description.
fn unstabilised_vpc_link_reason(vpc_link_id: &str, link: &Value) -> String {
    let status = link
        .get(VPC_LINK_STATUS_MEMBER)
        .and_then(Value::as_str)
        .unwrap_or_default();
    match link
        .get(VPC_LINK_STATUS_MESSAGE_MEMBER)
        .and_then(Value::as_str)
    {
        Some(message) if !message.is_empty() => format!(
            "Failed to stabilize Vpc Link with id {vpc_link_id} Status Message {message}."
        ),
        _ if !status.is_empty() => {
            format!("API Gateway v2 reports VPC link {vpc_link_id} in status {status}")
        }
        _ => format!("API Gateway v2 reports no status for VPC link {vpc_link_id}"),
    }
}

/// What API Gateway v2 answers about one link, or `None` for a link it does not hold — the one
/// read this module makes, shared by the readiness wait and the drift report so both judge the
/// same record.
async fn read_apigatewayv2_vpc_link(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<Option<Value>, Refusal> {
    let uri = vpc_link_uri(physical_resource_id);
    match call_rest_json(ctx, API_GATEWAY_SIGNING_NAME, region, "GET", &uri, None).await {
        Ok(answer) => Ok(Some(answer)),
        Err(refusal) if refusal.code == API_GATEWAY_NOT_FOUND => Ok(None),
        Err(refusal) => Err(refusal),
    }
}

#[cfg(test)]
mod tests {
    //! The pure half of this module: which URI addresses one link, and how a link that did not
    //! come up is reported. What the stack really creates, and what the owning service then
    //! answers for it, is pinned over both services in
    //! `core/router/tests/all/cloudformation_apigatewayv2_vpc_link.rs`.

    use super::*;

    /// RULE: a link is addressed at its own collection's URI under the id API Gateway v2
    /// minted, percent-encoded as a path segment.
    #[test]
    fn a_link_is_addressed_by_the_id_the_service_minted() {
        let cases: &[(&str, &str, &str)] = &[
            ("a minted id", "abc123", "/v2/vpclinks/abc123"),
            ("an id with a reserved character", "a/b", "/v2/vpclinks/a%2Fb"),
            ("no id at all", "", "/v2/vpclinks/"),
        ];
        for (case, id, expected) in cases {
            let uri = vpc_link_uri(id);
            assert_eq!(
                &uri, expected,
                "case {case:?}: expected the uri {expected:?}, got {uri:?}"
            );
        }
    }

    /// RULE: the failure reported for a link that did not come up is what that service said
    /// about it — its own status message where it gave one, otherwise the status it stated, and
    /// for a link it said nothing about, that there was nothing.
    #[test]
    fn an_unstabilised_link_is_reported_as_the_service_described_it() {
        let cases: &[(&str, ::serde_json::Value, &str)] = &[
            (
                "a status message",
                ::serde_json::json!({ "vpcLinkStatus": "FAILED",
                                      "vpcLinkStatusMessage": "no subnet capacity" }),
                "Failed to stabilize Vpc Link with id abc123 Status Message no subnet capacity.",
            ),
            (
                "a status and no message",
                ::serde_json::json!({ "vpcLinkStatus": "DELETING" }),
                "API Gateway v2 reports VPC link abc123 in status DELETING",
            ),
            (
                "neither",
                ::serde_json::json!({}),
                "API Gateway v2 reports no status for VPC link abc123",
            ),
        ];
        for (case, link, expected) in cases {
            let reason = unstabilised_vpc_link_reason("abc123", link);
            assert_eq!(
                &reason, expected,
                "case {case:?}: expected {expected:?}, got {reason:?}"
            );
        }
    }
}
