// SPDX-License-Identifier: CC0-1.0

//! The `AWS` integration whose `uri` names AMAZON EVENTBRIDGE: the wire facts of that api,
//! which are the only thing placing a call against it needs.
//!
//! The event-bus api is a JSON-RPC one (`awsJson1_1`, `smithy_query(query="service_info")`), so
//! HOW a method request becomes one of its calls is the rule [`super::json_rpc`] states for
//! every such api — the `action` form of the `uri` names the operation (`action/PutEvents`), the
//! rendered request template IS that operation's input document, and the resource the call is
//! authorized on is the one that document names. This module states what this api publishes for
//! that rule to read.
//!
//! What the bus then does with a published event — matching it against every rule on it and
//! delivering it to each matched rule's targets — is that service's own business, exactly as it
//! is for an event published by any other client: this plane makes the call and carries back
//! the answer that service gave.

use super::json_rpc::JsonRpcApi;

/// The subdomain field that names Amazon EventBridge, from the form `Integration$uri`
/// documents, and the namespace its IAM actions are published under (`arnNamespace: events`,
/// `smithy_query(query="service_info")`, which is also this model's `sigv4Name` and its
/// `endpointPrefix`).
const EVENTS_SUBDOMAIN: &str = "events";

/// Amazon EventBridge as an `AWS` integration addresses it.
///
/// * `target_prefix` is that model's service shape, which an `awsJson1_1` `X-Amz-Target` names
///   an operation under (`AWSEvents`, `smithy_query(query="service_info")`);
/// * `media_type` is the media type `awsJson1_1` carries;
/// * `resource_type` is the resource field of an EVENT BUS ARN, whose published form this model
///   states as the `@pattern` of `EventBusNameOrArn`
///   (`^(arn:aws[\w-]*:events:[a-z]+-[a-z]+-[\w-]+:[0-9]{12}:event-bus\/)?…`,
///   `smithy_query(query="shape", shape="EventBusNameOrArn")`), and `resource_delimiter` the `/`
///   that same pattern separates the type from the name with. The bus is what this api is about
///   where a request fixes no resource of its own, which is the case of its PUBLICATION: the
///   entries of `PutEvents` carry the event rather than a resource of the account
///   (`smithy_query(query="operation", operation="PutEvents")` declares `Entries` and
///   `EndpointId` and nothing else), so such a call is authorized on the action and the bus the
///   entries name is the service's own to decide;
/// * `arn_members` is the one member an input of this api names the resource the call is ABOUT
///   in by ARN: `ResourceARN`, "the ARN of the EventBridge resource", which the tagging calls
///   carry (`smithy_query(query="operation", operation="ListTagsForResource")`). The other
///   ARN-valued members of this api's inputs name a resource the call READS rather than the one
///   it addresses — `EventSourceArn`, the bus an archive is fed by, and `ConnectionArn`, the
///   connection an api destination invokes through — so neither is the resource a grant for the
///   call is written on;
/// * `name_members` is EMPTY: the members of this api that carry a NAME do not say which
///   resource type that name is of. `Name` is a bus on `CreateEventBus`, a rule on `PutRule` and
///   a connection on `CreateConnection`; `EventBusName` accompanies a RULE operation, whose
///   resource is the rule rather than the bus; and a rule's own ARN composes the bus into its
///   resource field (`rule/{bus}/{name}`), which the `{type}{delimiter}{name}` form a name is
///   read into cannot state. Such a call therefore addresses every resource of the api's own
///   type, which is the form a grant for one of those operations is written on;
/// * `access_denied_type` is `None`: this api's frontend names an authorization refusal by the
///   bare error code, which is how the AWS-common `AccessDeniedException` it answers a refused
///   caller with is named on its wire.
pub(super) const API: JsonRpcApi = JsonRpcApi {
    subdomain: EVENTS_SUBDOMAIN,
    service_name: "Amazon EventBridge",
    target_prefix: "AWSEvents",
    media_type: "application/x-amz-json-1.1",
    resource_type: "event-bus",
    resource_delimiter: '/',
    arn_members: &["ResourceARN"],
    name_members: &[],
    access_denied_type: None,
};
