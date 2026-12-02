// SPDX-License-Identifier: CC0-1.0

//! The per-type provisioning arms of Amazon EventBridge's OUTBOUND INVOCATION pair: the
//! authorization an `AWS::Events::Connection` declares, and the HTTP endpoint an
//! `AWS::Events::ApiDestination` declares and invokes through one. One file of [`super`]'s
//! per-type arms, dispatched to by its `Provisioner`.
//!
//! The two belong together because a destination is addressed THROUGH a connection: "the ARN
//! of the connection to use for the API destination" is a required member of
//! `CreateApiDestination`, so a destination whose `ConnectionArn` resolves to no connection of
//! the account is refused by EventBridge itself (`ResourceNotFoundException`) — which is what
//! fails the resource, and with it the stack, rather than reporting an api destination that
//! could never be invoked as created.
//!
//! ## `AWS::Events::Connection`
//!
//! Its properties are `CreateConnection`'s own members, spelled identically
//! ([`EVENTS_CONNECTION_MEMBERS`]), with one decided here: the connection's `Name`, which is
//! this resource's physical id and what `Ref` returns. `UpdateConnection` takes that same
//! member set, so one declaration serves this type's create and its in-place update alike.
//!
//! What the type publishes is EventBridge's own to produce — the ARN it mints (which carries
//! an identifier of its own beneath the connection's name) and the `SecretArn` of the secret
//! it stores the credentials in — so both are read off that service's answers
//! ([`connection_attributes`]) rather than computed.
//!
//! ## `AWS::Events::ApiDestination`
//!
//! Its properties are `CreateApiDestination`'s own members, spelled identically
//! ([`EVENTS_API_DESTINATION_MEMBERS`]), with the destination's `Name` decided here the same
//! way; `UpdateApiDestination` takes that same set, so it is this type's update. The one
//! attribute it publishes is the ARN that service mints for it.

use super::*;

// The one reading of "the members of this declaration that the call takes under their own
// names" the Amazon EventBridge arms share ([`super::event_buses::declared_members`]), so this
// family builds its requests in one place rather than one per file.
use super::event_buses::declared_members;

/// The `AWS::Events::Connection` properties `CreateConnection` takes under the SAME member
/// name.
///
/// Source: AWS's CloudFormation resource reference for the type against
/// `smithy_query(operation="CreateConnection")` — `AuthorizationType`, `AuthParameters`,
/// `Description`, `InvocationConnectivityParameters` and `KmsKeyIdentifier` are spelled
/// identically on both sides. The one property NOT here is `Name`, which CloudFormation
/// decides and which is this resource's physical id.
pub(super) const EVENTS_CONNECTION_MEMBERS: &[&str] = &[
    "AuthParameters",
    "AuthorizationType",
    "Description",
    "InvocationConnectivityParameters",
    "KmsKeyIdentifier",
];

/// The `AWS::Events::ApiDestination` properties `CreateApiDestination` takes under the SAME
/// member name.
///
/// Source: AWS's CloudFormation resource reference for the type against
/// `smithy_query(operation="CreateApiDestination")` — `ConnectionArn`, `Description`,
/// `HttpMethod`, `InvocationEndpoint` and `InvocationRateLimitPerSecond` are spelled
/// identically on both sides. The one property NOT here is `Name`, which CloudFormation
/// decides and which is this resource's physical id. `UpdateApiDestination` takes every one of
/// them too, so the same catalogue serves the update.
pub(super) const EVENTS_API_DESTINATION_MEMBERS: &[&str] = &[
    "ConnectionArn",
    "Description",
    "HttpMethod",
    "InvocationEndpoint",
    "InvocationRateLimitPerSecond",
];

/// Create the connection an `AWS::Events::Connection` declares, so an api destination of the
/// same stack resolves its `ConnectionArn` and a client calling `events DescribeConnection`
/// with the name the stack publishes reads the connection back rather than a
/// `ResourceNotFoundException`.
///
/// `Ref` of this type returns the connection NAME, which is this resource's physical id, so
/// the connection is created under exactly the name the stack reports for it.
///
/// The ARN the create answers is the connection's real identity and replaces the computed
/// stand-in; the `SecretArn` is not a member of that answer at all — the secret is stored as
/// part of the create — so the connection is read back once to report it, which is the same
/// read a client makes for it. A connection that read does not resolve is not a created
/// resource at all ([`held_connection`]): the resource fails rather than completing without
/// the values the type publishes.
pub(super) async fn create_connection(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
) -> Result<Created, Refusal> {
    let name = &resource.physical_resource_id;
    let mut request = declared_members(&resource.properties, EVENTS_CONNECTION_MEMBERS);
    request.insert("Name".to_string(), Value::String(name.clone()));
    call_events(ctx, region, "CreateConnection", &Value::Object(request)).await?;
    Ok(Created::attributes(reported_connection_attributes(
        &held_connection(ctx, region, name).await?,
    )))
}

/// Apply a CHANGED `AWS::Events::Connection` declaration to the connection the stack already
/// has, through that service's own `UpdateConnection` — which takes the same members the
/// create does, under the name the connection was created under. What the stack then publishes
/// is read off the connection the same way the create reads it.
pub(super) async fn update_connection(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    declared: &Value,
) -> Result<Option<Created>, Refusal> {
    let name = &resource.physical_resource_id;
    let mut request = declared_members(declared, EVENTS_CONNECTION_MEMBERS);
    request.insert("Name".to_string(), Value::String(name.clone()));
    call_events(ctx, region, "UpdateConnection", &Value::Object(request)).await?;
    Ok(Some(Created::attributes(reported_connection_attributes(
        &held_connection(ctx, region, name).await?,
    ))))
}

/// The connection EventBridge holds under `name`, or that service's own missing-resource
/// refusal for one it does not hold.
///
/// A write this provider has just made answered for the connection, so a read that resolves
/// nothing is not a resource the stack can report created: the values the type publishes are
/// that service's to report ([`reported_connection_attributes`]), and a success carrying none
/// of them is a resource whose outputs resolve to nothing. So the resource FAILS, in the words
/// that service refuses a read of a connection it does not hold with.
async fn held_connection(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    name: &str,
) -> Result<Value, Refusal> {
    named_call(ctx, region, "DescribeConnection", name).await
}

/// Delete the connection a stack created, addressed by the name it was created under — this
/// resource's physical id. A connection EventBridge no longer holds
/// (`ResourceNotFoundException`, judged on the CODE and never on a message) is already in the
/// state the delete asks for.
pub(super) async fn delete_connection(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<(), Refusal> {
    match named_call(ctx, region, "DeleteConnection", physical_resource_id).await {
        Ok(_) => Ok(()),
        Err(refusal) if refusal.code == RESOURCE_NOT_FOUND => Ok(()),
        Err(refusal) => Err(refusal),
    }
}

/// The connection's configuration as EventBridge reports it, for drift detection. One it no
/// longer holds (`ResourceNotFoundException`) was deleted.
///
/// `AuthParameters` is deliberately left out: that read answers the
/// `ConnectionAuthResponseParameters` shape, which withholds every value the declaration
/// flagged secret, so what the connection reports is not the declaration's property — and a
/// property the read does not report is not evidence of anything ([`super::drift`]).
/// `InvocationConnectivityParameters` is left out for the same reason: the read answers the
/// `DescribeConnectionConnectivityParameters` shape, which carries the resource ASSOCIATION
/// that service made beside the configuration the declaration states.
pub(super) async fn describe_connection(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<Option<Value>, Refusal> {
    Ok(read_connection(ctx, region, physical_resource_id)
        .await?
        .map(|connection| {
            reported_as_properties(
                &connection,
                &[
                    ("AuthorizationType", "AuthorizationType"),
                    ("Description", "Description"),
                    ("KmsKeyIdentifier", "KmsKeyIdentifier"),
                    ("Name", "Name"),
                ],
            )
        }))
}

/// Create the api destination an `AWS::Events::ApiDestination` declares, so a rule target of
/// the same stack can address it and a client calling `events DescribeApiDestination` with the
/// name the stack publishes reads it back.
///
/// `Ref` of this type returns the destination NAME, which is this resource's physical id. The
/// ARN the create answers is the destination's real identity and replaces the computed
/// stand-in.
///
/// A declaration whose `ConnectionArn` names a connection the account does not hold is refused
/// by EventBridge itself, and that refusal is what this reports: the resource failed, and the
/// stack carries the code and the message that service gave — never a destination reported as
/// created with an authorization that does not exist.
pub(super) async fn create_api_destination(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
) -> Result<Created, Refusal> {
    let reported = put_api_destination(
        ctx,
        region,
        "CreateApiDestination",
        &resource.physical_resource_id,
        &resource.properties,
    )
    .await?;
    Ok(Created::attributes(api_destination_attributes_of(&reported)))
}

/// Apply a CHANGED `AWS::Events::ApiDestination` declaration to the destination the stack
/// already has, through that service's own `UpdateApiDestination` — which takes the same
/// members the create does, under the name the destination was created under.
pub(super) async fn update_api_destination(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    declared: &Value,
) -> Result<Option<Created>, Refusal> {
    let reported = put_api_destination(
        ctx,
        region,
        "UpdateApiDestination",
        &resource.physical_resource_id,
        declared,
    )
    .await?;
    Ok(Some(Created::attributes(api_destination_attributes_of(
        &reported,
    ))))
}

/// Delete the api destination a stack created, addressed by its name — this resource's
/// physical id. One EventBridge no longer holds is already in the state the delete asks for.
pub(super) async fn delete_api_destination(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<(), Refusal> {
    match named_call(ctx, region, "DeleteApiDestination", physical_resource_id).await {
        Ok(_) => Ok(()),
        Err(refusal) if refusal.code == RESOURCE_NOT_FOUND => Ok(()),
        Err(refusal) => Err(refusal),
    }
}

/// The api destination's configuration as EventBridge reports it, for drift detection. One it
/// no longer holds (`ResourceNotFoundException`) was deleted. Every member reported here is
/// spelled exactly as this type's property is, so the comparison is the declaration against
/// what that service really holds.
pub(super) async fn describe_api_destination(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<Option<Value>, Refusal> {
    Ok(read_api_destination(ctx, region, physical_resource_id)
        .await?
        .map(|destination| {
            reported_as_properties(
                &destination,
                &[
                    ("ConnectionArn", "ConnectionArn"),
                    ("Description", "Description"),
                    ("HttpMethod", "HttpMethod"),
                    ("InvocationEndpoint", "InvocationEndpoint"),
                    (
                        "InvocationRateLimitPerSecond",
                        "InvocationRateLimitPerSecond",
                    ),
                    ("Name", "Name"),
                ],
            )
        }))
}

/// One api-destination write for one declaration: the members that call takes under their own
/// names, with the `Name` CloudFormation decided set on the way out.
///
/// The ONE place a declaration of this type becomes a request, so the create and the in-place
/// update cannot configure two different destinations out of one declaration.
async fn put_api_destination(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    operation: &str,
    name: &str,
    properties: &Value,
) -> Result<Value, Refusal> {
    let mut request = declared_members(properties, EVENTS_API_DESTINATION_MEMBERS);
    request.insert("Name".to_string(), Value::String(name.to_string()));
    call_events(ctx, region, operation, &Value::Object(request)).await
}

/// One answered api destination as the resource's ATTRIBUTES: the `Arn` EventBridge minted for
/// it, which is the one value the type publishes.
fn api_destination_attributes_of(reported: &Value) -> BTreeMap<String, String> {
    reported_attributes(reported, &[("Arn", "ApiDestinationArn")])
}

/// One answered connection as the resource's ATTRIBUTES: the ARN EventBridge minted for it and
/// the ARN of the secret it stores the connection's credentials in — the two values the type
/// publishes, each that service's own to produce.
fn reported_connection_attributes(reported: &Value) -> BTreeMap<String, String> {
    reported_attributes(
        reported,
        &[("Arn", "ConnectionArn"), ("SecretArn", "SecretArn")],
    )
}

/// `DescribeConnection` for one connection, or `None` for one that service does not hold
/// (`ResourceNotFoundException`, judged on the CODE). The one read behind the drift comparison
/// and the attributes read off a created connection, so neither asks for a connection
/// differently.
async fn read_connection(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    name: &str,
) -> Result<Option<Value>, Refusal> {
    match named_call(ctx, region, "DescribeConnection", name).await {
        Ok(connection) => Ok(Some(connection)),
        Err(refusal) if refusal.code == RESOURCE_NOT_FOUND => Ok(None),
        Err(refusal) => Err(refusal),
    }
}

/// `DescribeApiDestination` for one destination, or `None` for one that service does not hold.
async fn read_api_destination(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    name: &str,
) -> Result<Option<Value>, Refusal> {
    match named_call(ctx, region, "DescribeApiDestination", name).await {
        Ok(destination) => Ok(Some(destination)),
        Err(refusal) if refusal.code == RESOURCE_NOT_FOUND => Ok(None),
        Err(refusal) => Err(refusal),
    }
}

/// One EventBridge call whose whole request is the resource's `Name`, which is how every read
/// and every delete of a connection and of an api destination is addressed.
async fn named_call(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    operation: &str,
    name: &str,
) -> Result<Value, Refusal> {
    let mut request = Map::new();
    request.insert("Name".to_string(), Value::String(name.to_string()));
    call_events(ctx, region, operation, &Value::Object(request)).await
}

