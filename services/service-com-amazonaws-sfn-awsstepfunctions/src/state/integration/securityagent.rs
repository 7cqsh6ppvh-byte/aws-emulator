// SPDX-License-Identifier: CC0-1.0

//! Security Agent's own wire facts, reached for the reason AWS Fault Injection Service's
//! and Amazon RDS's are: a caller names an operation of it through the AWS SDK
//! integration FAMILY, and nothing else.
//!
//! AWS publishes no OPTIMIZED integration for this service, so
//! `arn:aws:states:::securityagent:<action>` names no `Task` state's work — only the
//! family's own `aws-sdk:securityagent:<operation>` does, which is also how Amazon
//! EventBridge Scheduler's UNIVERSAL target names a call ([`super::aws_sdk_call`]). Its
//! entry is therefore carried in [`super::AWS_SDK_APIS`] rather than in [`super::APIS`],
//! the table the optimized family is looked up in, and lives here with the REST bindings
//! of the operations those callers make, so the one concern sits in one file.
//!
//! Its protocol is `restJson1`, and every operation bound below binds no member to the
//! path, the query, a header or a payload: each is a `POST` to a URI named after the
//! operation itself, so a request to it carries the operation's whole input as the
//! document body ([`SECURITYAGENT_REST`]) and each answer's body IS that operation's
//! output document.

use super::*;

/// This service's ARN namespace, its signing name and its endpoint prefix, which are the
/// same label.
pub(super) const SECURITYAGENT_NAMESPACE: &str = "securityagent";

/// Security Agent, for the calls this crate makes to it: a `Task` state whose `Resource`
/// names one of its operations through the AWS SDK integration family, and an EventBridge
/// Scheduler universal target that names one the same way.
///
/// `services/service-com-amazonaws-securityagent-securityagent/smithy-model/
/// com-amazonaws-securityagent-securityagent.json`
/// (`smithy_query(query="service_info")`): restJson1, sigv4Name `securityagent`,
/// endpointPrefix (`endpointRuleSet` host label) `securityagent`, arnNamespace
/// `securityagent`, sdkId `SecurityAgent`, service shape `SecurityAgent`.
pub(super) static SECURITYAGENT_API: Api = Api {
    namespace: SECURITYAGENT_NAMESPACE,
    action_prefix: None,
    signing_name: SECURITYAGENT_NAMESPACE,
    endpoint_prefix: SECURITYAGENT_NAMESPACE,
    wire: Wire::Rest(SECURITYAGENT_REST),
    sdk_id: "SecurityAgent",
    error_prefix: "SecurityAgent",
    // The AWS SDK names the service `SecurityAgent`, which its own `SecurityAgent` client
    // carries — that id lower-cased is the family's own token for it.
    sdk_error_prefix: "SecurityAgent",
    // The client the API is reached through carries the model's own service shape,
    // `SecurityAgent`, and its base exception closes that name with the suffix every
    // exception class ends in.
    sdk_client: "SecurityAgent",
    sdk_exception: "SecurityAgentException",
    // Its model declares an access error of its own — `AccessDeniedException`, "You do not
    // have sufficient access to perform this action", `@httpError 403`
    // (`smithy_query(query="shape",shape="AccessDeniedException")` on that model) — so a
    // call its caller may not make is answered as a Forbidden under the AWS-common code.
    access_denied_status: TARGET_FORBIDDEN_STATUS,
    access_denied_code: COMMON_ACCESS_DENIED_CODE,
    lowercases_refused_action: false,
    // `UpdateAgentSpace`'s input: `agentSpaceId`, `name`, `description`. No member of the
    // operations bound below carries a `jsonName`, and none of them is spelled in a way
    // case-folding its first character does not produce, so no [`super::MODEL_MEMBERS`]
    // entry is needed.
    member_case: MemberCase::LowerCamel,
    query_compatible: false,
    models_errors: true,
};

/// The operation that updates one agent space in place, as that model spells it.
pub(super) const UPDATE_AGENT_SPACE_OPERATION: &str = "UpdateAgentSpace";
/// The operation that creates one, as that model spells it.
pub(super) const CREATE_AGENT_SPACE_OPERATION: &str = "CreateAgentSpace";
/// The operation that deletes one, as that model spells it.
pub(super) const DELETE_AGENT_SPACE_OPERATION: &str = "DeleteAgentSpace";
/// The operation that reports a batch of them, as that model spells it.
pub(super) const BATCH_GET_AGENT_SPACES_OPERATION: &str = "BatchGetAgentSpaces";

/// The REST bindings of the Security Agent operations a call is made for.
///
/// Read from that service's own model with
/// `smithy_query(query="operation",operation="UpdateAgentSpace,CreateAgentSpace,
/// DeleteAgentSpace,BatchGetAgentSpaces",model_path="services/
/// service-com-amazonaws-securityagent-securityagent/smithy-model/
/// com-amazonaws-securityagent-securityagent.json")`: each is `POST /<OperationName>`
/// with no `httpLabel`, `httpQuery`, `httpHeader` or `httpPayload` member at all, so its
/// request carries the operation's whole input as the body and its answer's body IS its
/// output document; none of them binds an output member to the status or to a header, and
/// each answers the default `200`. An operation of this service with no entry is one no
/// call is made for ([`super::read`]).
pub(super) const SECURITYAGENT_REST: &[Rest] = &[
    Rest {
        operation: UPDATE_AGENT_SPACE_OPERATION,
        method: "POST",
        uri: "/UpdateAgentSpace",
        request_body: Body::Document,
        headers: &[],
        query: &[],
        response_body: Body::Document,
        response_status: "",
        response_headers: &[],
    },
    Rest {
        operation: CREATE_AGENT_SPACE_OPERATION,
        method: "POST",
        uri: "/CreateAgentSpace",
        request_body: Body::Document,
        headers: &[],
        query: &[],
        response_body: Body::Document,
        response_status: "",
        response_headers: &[],
    },
    Rest {
        operation: DELETE_AGENT_SPACE_OPERATION,
        method: "POST",
        uri: "/DeleteAgentSpace",
        request_body: Body::Document,
        headers: &[],
        query: &[],
        response_body: Body::Document,
        response_status: "",
        response_headers: &[],
    },
    Rest {
        operation: BATCH_GET_AGENT_SPACES_OPERATION,
        method: "POST",
        uri: "/BatchGetAgentSpaces",
        request_body: Body::Document,
        headers: &[],
        query: &[],
        response_body: Body::Document,
        response_status: "",
        response_headers: &[],
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    /// The AWS SDK family's `Resource` names this service by its SDK id lower-cased, and
    /// an operation whose bindings are stated is one a call is made for.
    #[test]
    fn the_family_names_this_service_by_its_sdk_id() {
        assert_eq!(
            SECURITYAGENT_API.sdk_token(),
            SECURITYAGENT_NAMESPACE,
            "the family's token for this service is its SDK id lower-cased, got {:?}",
            SECURITYAGENT_API.sdk_token()
        );
        // (case, the operation, whether a request to it is bound)
        let rows: [(&str, &str, bool); 5] = [
            (
                "the update a schedule's universal target names",
                UPDATE_AGENT_SPACE_OPERATION,
                true,
            ),
            ("the create beside it", CREATE_AGENT_SPACE_OPERATION, true),
            ("the delete beside it", DELETE_AGENT_SPACE_OPERATION, true),
            (
                "the batch read beside it",
                BATCH_GET_AGENT_SPACES_OPERATION,
                true,
            ),
            ("an operation of the service with no binding", "CreatePentest", false),
        ];
        for (case, operation, expected) in rows {
            let bound = SECURITYAGENT_REST
                .iter()
                .any(|rest| rest.operation == operation);
            assert_eq!(
                bound, expected,
                "case {case:?}: expected bound={expected}, got {bound}"
            );
        }
    }
}
