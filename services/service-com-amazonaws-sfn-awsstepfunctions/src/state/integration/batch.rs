// SPDX-License-Identifier: CC0-1.0

//! AWS Batch's own wire facts, reached for the reason AWS Fault Injection Service's and
//! AWS Account Management's are: a caller names an operation of it through the AWS SDK
//! integration FAMILY, and nothing else.
//!
//! AWS publishes no OPTIMIZED integration of this service that this emulator carries, so
//! `arn:aws:states:::batch:<action>` names no `Task` state's work here — only the family's
//! own `aws-sdk:batch:<operation>` does, which is also how Amazon EventBridge Scheduler's
//! UNIVERSAL target names a call ([`super::aws_sdk_call`]). Its entry is therefore carried
//! in [`super::AWS_SDK_APIS`] rather than in [`super::APIS`], the table the optimized
//! family is looked up in, and lives here with the REST bindings of the operations those
//! callers make, so the one concern sits in one file.
//!
//! Its protocol is `restJson1`, so each operation's own bindings are what a request to it
//! is built from ([`BATCH_REST`]): the tag write addresses the resource it acts on by a
//! path label and carries the rest of its input as the document body.

use super::*;

/// This service's ARN namespace, its signing name and its endpoint prefix, which are the
/// same label.
pub(super) const BATCH_NAMESPACE: &str = "batch";

/// AWS Batch, for the calls this crate makes to it: a `Task` state whose `Resource` names
/// one of its operations through the AWS SDK integration family, and an EventBridge
/// Scheduler universal target that names one the same way.
///
/// `services/service-com-amazonaws-batch-awsbatchv20160810/smithy-model/
/// com-amazonaws-batch-awsbatchv20160810.json`
/// (`smithy_query(query="service_info")`): restJson1, sigv4Name `batch`, endpointPrefix
/// `batch`, arnNamespace `batch`, sdkId `Batch`, service shape `AWSBatchV20160810`.
pub(super) static BATCH_API: Api = Api {
    namespace: BATCH_NAMESPACE,
    action_prefix: None,
    signing_name: BATCH_NAMESPACE,
    endpoint_prefix: BATCH_NAMESPACE,
    wire: Wire::Rest(BATCH_REST),
    sdk_id: "Batch",
    error_prefix: "Batch",
    // The AWS SDK names the service `Batch`, which its own `Batch` client carries — the
    // SDK id itself, and the family's own token for it is that id lower-cased.
    sdk_error_prefix: "Batch",
    // The client class `AWSBatchClient`, whose base exception is `AWSBatchException`; the
    // model's service shape carries the API's date (`AWSBatchV20160810`), which the SDK's
    // own names do not. Only the OPTIMIZED family's rendering reads these two
    // ([`sdk_exception_message`]), and no optimized `Resource` reaches this service here —
    // they are stated because an entry states the service's own names rather than only the
    // ones one caller reaches.
    sdk_client: "AWSBatch",
    sdk_exception: "AWSBatchException",
    // The operation bound below models only this service's own client and server faults
    // (`smithy_query(query="operation",operation="TagResource")` on that model declares
    // `ClientException` and `ServerException` and nothing else), so a call its caller may
    // not make is answered by AWS's authorization layer in the terms this service's own
    // front door words it in: the AWS-common code, under a Forbidden
    // (`service-com-amazonaws-batch-awsbatchv20160810`'s `service::authorization`).
    access_denied_status: TARGET_FORBIDDEN_STATUS,
    access_denied_code: COMMON_ACCESS_DENIED_CODE,
    lowercases_refused_action: false,
    // `TagResource`'s input: `resourceArn`, `tags`. Neither carries a `jsonName`, and
    // neither is spelled in a way case-folding its first character does not produce, so no
    // [`super::MODEL_MEMBERS`] entry is needed.
    member_case: MemberCase::LowerCamel,
    query_compatible: false,
    models_errors: true,
};

/// The operation that applies tags to one of this service's resources, as that model
/// spells it.
pub(super) const TAG_RESOURCE_OPERATION: &str = "TagResource";

/// The REST bindings of the AWS Batch operations a call is made for.
///
/// Read from that service's own model with
/// `smithy_query(query="operation",operation="TagResource",model_path="services/
/// service-com-amazonaws-batch-awsbatchv20160810/smithy-model/
/// com-amazonaws-batch-awsbatchv20160810.json")`: the tag write is `POST
/// /v1/tags/{resourceArn}`, whose `resourceArn` is an `httpLabel` and whose `tags` no
/// other binding carries, so the body is that one member's document; its output shape
/// carries no member, and it binds none to the status or to a header, so the answer's body
/// IS its output document.
///
/// An operation of this service with no entry is one no call is made for
/// ([`super::read`]), which is every other one until the change that grounds it: the tag
/// REMOVAL carries its keys as a repeated `httpQuery` parameter, a list binding no request
/// built here renders, and the reads of this service are no call a schedule invokes.
pub(super) const BATCH_REST: &[Rest] = &[Rest {
    operation: TAG_RESOURCE_OPERATION,
    method: "POST",
    uri: "/v1/tags/{resourceArn}",
    request_body: Body::Document,
    headers: &[],
    query: &[],
    // The output shape carries no member, so a successful tag answers no document; the
    // body binding is the default a REST-JSON protocol gives an output with no payload
    // member either way.
    response_body: Body::Document,
    response_status: "",
    response_headers: &[],
}];

/// The integration the AWS SDK family names that operation by
/// (`<namespace>:<lowerCamelCase operation>`), which is how a [`super::TARGET_RESOURCES`]
/// entry is keyed.
pub(super) const TAG_RESOURCE_INTEGRATION: &str = "batch:tagResource";

/// The member of the tag write's request that names the resource the call acts on, as that
/// model spells it: an ARN, so it IS the resource an access request over it is taken on.
pub(super) const RESOURCE_ARN_MEMBER: &str = "resourceArn";

#[cfg(test)]
mod tests {
    use super::*;

    /// The AWS SDK family's `Resource` names this service by its SDK id lower-cased, and
    /// an operation whose bindings are stated is one a call is made for.
    #[test]
    fn the_family_names_this_service_by_its_sdk_id() {
        assert_eq!(
            BATCH_API.sdk_token(),
            BATCH_NAMESPACE,
            "the family's token for this service is its SDK id lower-cased, got {:?}",
            BATCH_API.sdk_token()
        );
        // (case, the operation, whether a request to it is bound)
        let rows: [(&str, &str, bool); 3] = [
            (
                "the tag write a schedule's universal target names",
                TAG_RESOURCE_OPERATION,
                true,
            ),
            ("the tag removal, whose keys are a query list", "UntagResource", false),
            ("a read of the same service", "ListTagsForResource", false),
        ];
        for (case, operation, expected) in rows {
            let bound = BATCH_REST.iter().any(|rest| rest.operation == operation);
            assert_eq!(
                bound, expected,
                "case {case:?}: expected bound={expected}, got {bound}"
            );
        }
    }
}
