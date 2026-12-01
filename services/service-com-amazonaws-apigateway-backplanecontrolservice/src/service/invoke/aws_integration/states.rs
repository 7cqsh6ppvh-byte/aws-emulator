// SPDX-License-Identifier: CC0-1.0

//! The `AWS` integration whose `uri` names AWS STEP FUNCTIONS: the wire facts of that api,
//! which are the only thing placing a call against it needs.
//!
//! The workflow api is a JSON-RPC one (`awsJson1_0`, `smithy_query(query="service_info")`), so
//! HOW a method request becomes one of its calls is the rule [`super::json_rpc`] states for
//! every such api — the `action` form of the `uri` names the operation (`action/StartExecution`,
//! `action/StartSyncExecution`), the rendered request template IS that operation's input
//! document, and the resource the call is authorized on is the one that document names. This
//! module states what this api publishes for that rule to read.

use super::json_rpc::JsonRpcApi;

/// The subdomain field that names AWS Step Functions, from the form `Integration$uri`
/// documents, and the namespace its IAM actions are published under (`arnNamespace: states`,
/// `smithy_query(query="service_info")`).
const STATES_SUBDOMAIN: &str = "states";

/// What an ARN of this api separates the resource type from the resource name with, which is
/// a COLON rather than the `/` a path-shaped resource field carries: `StartExecution`'s own
/// documentation writes a state machine as
/// `arn:partition:states:region:account-id:stateMachine:myStateMachine`
/// (`smithy_query(query="doc", shape="StartExecution")`).
const STATES_RESOURCE_DELIMITER: char = ':';

/// AWS Step Functions as an `AWS` integration addresses it.
///
/// * `target_prefix` is that model's service shape, which an `awsJson1_0` `X-Amz-Target` names
///   an operation under (`AWSStepFunctions`, `smithy_query(query="service_info")`);
/// * `media_type` is the media type `awsJson1_0` carries;
/// * `resource_type` is the resource field of a state machine ARN, which is what the api is
///   about where a request fixes no resource of its own (its creates and its listings);
/// * `arn_members` are the members an input names its resource in by ARN, in the order a
///   request narrows what it addresses: `resourceArn` ("the ARN for the Step Functions state
///   machine or activity", the tagging calls), `executionArn` (one execution, and the Map Runs
///   of one), `mapRunArn` (one Map Run, which `ListExecutions` carries beside the state machine
///   it narrows), `activityArn` (an activity a worker polls), `stateMachineAliasArn` (an alias)
///   and `stateMachineArn` — the ARN members
///   `smithy_query(query="digest")`'s operations declare, read from each input;
/// * `name_members` is EMPTY: every operation of this api that addresses a resource already
///   holding records names it by ARN, and the one member that carries a name instead — the
///   required `name` of `CreateStateMachine` and of `CreateActivity` — is of a resource type
///   the OPERATION decides rather than the document, so no name member of this api says which
///   type a document's name is of. Such a call addresses every resource of the api's own type,
///   which is the form a grant for one of those creates is written on;
/// * `access_denied_type` is `None`: this api's frontend names an authorization refusal by the
///   bare error code, which is how the AWS-common `AccessDeniedException` this service answers
///   a refused caller with is named on its wire.
pub(super) const API: JsonRpcApi = JsonRpcApi {
    subdomain: STATES_SUBDOMAIN,
    service_name: "AWS Step Functions",
    target_prefix: "AWSStepFunctions",
    media_type: "application/x-amz-json-1.0",
    resource_type: "stateMachine",
    resource_delimiter: STATES_RESOURCE_DELIMITER,
    arn_members: &[
        "resourceArn",
        "executionArn",
        "mapRunArn",
        "activityArn",
        "stateMachineAliasArn",
        "stateMachineArn",
    ],
    name_members: &[],
    access_denied_type: None,
};
