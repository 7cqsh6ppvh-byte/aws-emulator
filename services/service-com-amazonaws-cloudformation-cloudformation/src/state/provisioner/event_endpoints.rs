// SPDX-License-Identifier: CC0-1.0

//! The per-type provisioning arms of the Amazon EventBridge GLOBAL ENDPOINT: the pair of event
//! buses an `AWS::Events::Endpoint` publishes behind one address. One file of [`super`]'s
//! per-type arms, dispatched to by its `Provisioner`.
//!
//! Its properties are `CreateEndpoint`'s own members, spelled identically
//! ([`EVENTS_ENDPOINT_MEMBERS`]), with one decided here: the endpoint's `Name`, which is this
//! resource's physical id and what `Ref` returns. `UpdateEndpoint` takes that same member set,
//! so one declaration serves this type's create and its in-place update alike.
//!
//! The buses the endpoint spans are another resource's: `EndpointEventBus$EventBusArn` names
//! one, which a declaration resolves through the `Fn::GetAtt … Arn` of a bus of the same stack
//! — so the bus has to exist in EventBridge by the time this arm runs, which is what the event
//! bus's own arm makes true ([`super::event_buses`]).
//!
//! `CreateEndpoint` is ASYNCHRONOUS: it answers the endpoint `CREATING`, in which EventBridge
//! has not published the address events reach it at — the answer carries neither the
//! `EndpointId` nor the `EndpointUrl` the type publishes, because the endpoint does not have
//! them yet. So the resource's creation is held open until that service reports the endpoint
//! `ACTIVE` ([`readiness`]), and the attributes the stack publishes for it are read then
//! ([`ready_attributes`]) — which is what makes the `EndpointUrl` and `State` a stack's output
//! carries the ones `events DescribeEndpoint` answers with for the same endpoint.

use super::*;

// The one reading of "the members of this declaration that the call takes under their own
// names" the Amazon EventBridge arms share ([`super::event_buses::declared_members`]).
use super::event_buses::declared_members;

/// The `AWS::Events::Endpoint` properties `CreateEndpoint` takes under the SAME member name.
///
/// Source: AWS's CloudFormation resource reference for the type against
/// `smithy_query(operation="CreateEndpoint")` — `Description`, `EventBuses`,
/// `ReplicationConfig`, `RoleArn` and `RoutingConfig` are spelled identically on both sides,
/// all the way down. The one property NOT here is `Name`, which CloudFormation decides and
/// which is this resource's physical id. `UpdateEndpoint` takes every one of them too, so the
/// same catalogue serves the update.
pub(super) const EVENTS_ENDPOINT_MEMBERS: &[&str] = &[
    "Description",
    "EventBuses",
    "ReplicationConfig",
    "RoleArn",
    "RoutingConfig",
];

/// The `EndpointState` a global endpoint SERVES in: the one state in which EventBridge routes
/// the events published to the endpoint's address, out of that model's `EndpointState` enum.
const ENDPOINT_ACTIVE_STATE: &str = "ACTIVE";

/// The suffix the `EndpointState` values that report a move that CANNOT be completed carry
/// (`CREATE_FAILED`, `UPDATE_FAILED`, `DELETE_FAILED`): an endpoint in one of them is not
/// coming up, so waiting it out would report a resource as created that is not.
const ENDPOINT_FAILED_STATE_SUFFIX: &str = "_FAILED";

/// Create the global endpoint an `AWS::Events::Endpoint` declares, so a client that deployed
/// the stack and then calls `events DescribeEndpoint` with the name the stack publishes reads
/// the endpoint back rather than a `ResourceNotFoundException`.
///
/// `Ref` of this type returns the endpoint NAME, which is this resource's physical id, so the
/// endpoint is created under exactly the name the stack reports for it; the ARN that create
/// answers is the endpoint's real identity.
///
/// The endpoint is `CREATING` when this answers, so the resource's creation is not finished
/// here — [`readiness`] is what ends it, and [`ready_attributes`] is what reports the address
/// EventBridge publishes once it is serving.
pub(super) async fn create_endpoint(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
) -> Result<Created, Refusal> {
    let reported = put_endpoint(
        ctx,
        region,
        "CreateEndpoint",
        &resource.physical_resource_id,
        &resource.properties,
    )
    .await?;
    Ok(Created::attributes(endpoint_attributes_of(&reported)))
}

/// Apply a CHANGED `AWS::Events::Endpoint` declaration to the endpoint the stack already has,
/// through that service's own `UpdateEndpoint` — which takes the same members the create does,
/// under the name the endpoint was created under.
///
/// The endpoint reports `UPDATING` while that service applies the change, so the resource is
/// held open on the same [`readiness`] a create waits on.
pub(super) async fn update_endpoint(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    declared: &Value,
) -> Result<Option<Created>, Refusal> {
    let reported = put_endpoint(
        ctx,
        region,
        "UpdateEndpoint",
        &resource.physical_resource_id,
        declared,
    )
    .await?;
    Ok(Some(Created::attributes(endpoint_attributes_of(&reported))))
}

/// Delete the global endpoint a stack created, addressed by the name it was created under —
/// this resource's physical id. An endpoint EventBridge no longer holds
/// (`ResourceNotFoundException`, judged on the CODE and never on a message) is already in the
/// state the delete asks for.
pub(super) async fn delete_endpoint(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<(), Refusal> {
    let mut request = Map::new();
    request.insert(
        "Name".to_string(),
        Value::String(physical_resource_id.to_string()),
    );
    match call_events(ctx, region, "DeleteEndpoint", &Value::Object(request)).await {
        Ok(_) => Ok(()),
        Err(refusal) if refusal.code == RESOURCE_NOT_FOUND => Ok(()),
        Err(refusal) => Err(refusal),
    }
}

/// The endpoint's configuration as EventBridge reports it, for drift detection. One it no
/// longer holds (`ResourceNotFoundException`) was deleted.
///
/// `DescribeEndpoint` answers the members the type declares under the very names it declares
/// them with, so its answer IS the actual configuration document.
pub(super) async fn describe_endpoint(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<Option<Value>, Refusal> {
    Ok(read_endpoint(ctx, region, physical_resource_id)
        .await?
        .map(|endpoint| {
            reported_as_properties(
                &endpoint,
                &[
                    ("Description", "Description"),
                    ("EventBuses", "EventBuses"),
                    ("Name", "Name"),
                    ("ReplicationConfig", "ReplicationConfig"),
                    ("RoleArn", "RoleArn"),
                    ("RoutingConfig", "RoutingConfig"),
                ],
            )
        }))
}

/// Whether EventBridge reports the global endpoint this stack created or changed as serving.
///
/// "The state of the endpoint you created" is `CREATING` while that service brings one up and
/// `UPDATING` while it applies a change, and in neither does the endpoint carry the address
/// events reach it at — so the resource's creation is finished once that service reports it
/// `ACTIVE`.
///
/// An endpoint that service reports in one of the FAILED states of `EndpointState` is not
/// coming up at all, so the resource fails with this provider's own account of an endpoint
/// that did not stabilise ([`unstabilised_reason`]), carrying the `StateReason` the endpoint
/// reports, rather than waiting the window out.
pub(super) async fn readiness(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<Readiness, Refusal> {
    let endpoint = read_endpoint(ctx, region, physical_resource_id)
        .await?
        .ok_or_else(|| Refusal {
            code: RESOURCE_NOT_FOUND.to_string(),
            message: format!(
                "Amazon EventBridge no longer holds the endpoint {physical_resource_id} this \
                 stack created"
            ),
        })?;
    let state = endpoint
        .get("State")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    if state == ENDPOINT_ACTIVE_STATE {
        return Ok(Readiness::Ready);
    }
    if state.ends_with(ENDPOINT_FAILED_STATE_SUFFIX) {
        return Ok(Readiness::Failed(unstabilised_reason(
            physical_resource_id,
            endpoint.get("StateReason").and_then(Value::as_str),
        )));
    }
    Ok(Readiness::Pending(state))
}

/// The attributes EventBridge publishes for the endpoint now that it reports it serving: the
/// subdomain it minted for it, the address it publishes it at and the state it is in — none of
/// which the create's own answer could carry, because the endpoint was still `CREATING` then.
pub(super) async fn ready_attributes(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<BTreeMap<String, String>, Refusal> {
    Ok(read_endpoint(ctx, region, physical_resource_id)
        .await?
        .map(|endpoint| endpoint_attributes_of(&endpoint))
        .unwrap_or_default())
}

/// Why this provider could not stabilise the endpoint, from what EventBridge reported about it:
/// the one report every provider of this catalogue makes for a resource that did not stabilize
/// ([`super::lifecycle_progress::unstabilised_reason`]), for this type and the endpoint's name.
///
/// `StateReason` is "the reason the endpoint is in its current state"
/// (`DescribeEndpoint$StateReason`), so an endpoint carrying one has it stated after the join
/// that report makes.
fn unstabilised_reason(name: &str, state_reason: Option<&str>) -> String {
    super::lifecycle_progress::unstabilised_reason(EVENTS_ENDPOINT, name, state_reason)
}

/// One endpoint write for one declaration: the members that call takes under their own names,
/// with the `Name` CloudFormation decided set on the way out.
///
/// The ONE place a declaration of this type becomes a request, so the create and the in-place
/// update cannot configure two different endpoints out of one declaration.
async fn put_endpoint(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    operation: &str,
    name: &str,
    properties: &Value,
) -> Result<Value, Refusal> {
    let mut request = declared_members(properties, EVENTS_ENDPOINT_MEMBERS);
    request.insert("Name".to_string(), Value::String(name.to_string()));
    call_events(ctx, region, operation, &Value::Object(request)).await
}

/// One answered endpoint as the resource's ATTRIBUTES: the values the type publishes that are
/// EventBridge's own to report.
///
/// `AWS::Events::Endpoint`'s read-only properties are its `Arn`, `EndpointId`, `EndpointUrl`
/// and `State` — each a member of that service's own answers under its own name — so each is
/// read off the answer, and one the answer does not carry contributes nothing.
fn endpoint_attributes_of(endpoint: &Value) -> BTreeMap<String, String> {
    reported_attributes(
        endpoint,
        &[
            ("Arn", "Arn"),
            ("EndpointId", "EndpointId"),
            ("EndpointUrl", "EndpointUrl"),
            ("State", "State"),
        ],
    )
}

/// `DescribeEndpoint` for one endpoint, or `None` for one that service does not hold
/// (`ResourceNotFoundException`, judged on the CODE). The one read behind the drift
/// comparison, the readiness wait and the attributes read off a serving endpoint, so none of
/// the three can ask for an endpoint differently.
async fn read_endpoint(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    name: &str,
) -> Result<Option<Value>, Refusal> {
    let mut request = Map::new();
    request.insert("Name".to_string(), Value::String(name.to_string()));
    match call_events(ctx, region, "DescribeEndpoint", &Value::Object(request)).await {
        Ok(endpoint) => Ok(Some(endpoint)),
        Err(refusal) if refusal.code == RESOURCE_NOT_FOUND => Ok(None),
        Err(refusal) => Err(refusal),
    }
}
