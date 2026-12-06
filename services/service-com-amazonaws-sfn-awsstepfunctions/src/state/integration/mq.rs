// SPDX-License-Identifier: CC0-1.0

//! Amazon MQ's own wire facts, reached for the reason AWS Fault Injection Service's and
//! Amazon RDS's are: a caller names an operation of it through the AWS SDK integration
//! FAMILY, and nothing else.
//!
//! AWS publishes no OPTIMIZED integration for this service, so
//! `arn:aws:states:::mq:<action>` names no `Task` state's work — only the family's own
//! `aws-sdk:mq:<operation>` does, which is also how Amazon EventBridge Scheduler's
//! UNIVERSAL target names a call ([`super::aws_sdk_call`]). Its entry is therefore carried
//! in [`super::AWS_SDK_APIS`] rather than in [`super::APIS`], the table the optimized
//! family is looked up in, and lives here with the REST bindings of the operations those
//! callers make, so the one concern sits in one file.
//!
//! Its protocol is `restJson1`, so each operation's own bindings are what a request to it
//! is built from ([`MQ_REST`]): the tag write addresses its resource by a path label and
//! carries the rest of its input as the document body.

use super::*;

/// This service's ARN namespace, its signing name and its endpoint prefix, which are the
/// same label.
pub(super) const MQ_NAMESPACE: &str = "mq";

/// Amazon MQ, for the calls this crate makes to it: a `Task` state whose `Resource` names
/// one of its operations through the AWS SDK integration family, and an EventBridge
/// Scheduler universal target that names one the same way.
///
/// `services/service-com-amazonaws-mq-mq/smithy-model/com-amazonaws-mq-mq.json`
/// (`smithy_query(query="service_info")`): restJson1, sigv4Name `mq`, endpointPrefix
/// `mq`, arnNamespace `mq`, sdkId `mq`, version `2017-11-27`.
pub(super) static MQ_API: Api = Api {
    namespace: MQ_NAMESPACE,
    action_prefix: None,
    signing_name: MQ_NAMESPACE,
    endpoint_prefix: MQ_NAMESPACE,
    wire: Wire::Rest(MQ_REST),
    sdk_id: "mq",
    error_prefix: "Mq",
    // The AWS SDK names the service `Mq`, which its own `Mq` client carries — this
    // model's SDK id is already lower-cased, and that id is the family's own token for it.
    sdk_error_prefix: "Mq",
    // The client class `AmazonMQClient`, whose base exception is `AmazonMQException`; the
    // model's own service shape is the SDK id itself (`mq`), which that client's names do
    // not carry.
    sdk_client: "AmazonMQ",
    sdk_exception: "AmazonMQException",
    // Every operation of this model declares `ForbiddenException`, HTTP 403, as the
    // refusal of a call its caller may not make ([`MQ_FORBIDDEN`]), so a call withheld
    // from an operation whose resource this emulator reads is reported as that error
    // rather than under the fallback here; the fallback stays the AWS-common code under a
    // Forbidden, which is what this service's front door answers.
    access_denied_status: TARGET_FORBIDDEN_STATUS,
    access_denied_code: COMMON_ACCESS_DENIED_CODE,
    lowercases_refused_action: false,
    // This model names its members in PascalCase and carries a `jsonName` for each of
    // them that is that name with its first character lower-cased (`Tags` is written
    // `tags`), which is the spelling a request to it has to use — so the wire spelling is
    // the lowerCamelCase convention, and no member needs a
    // [`super::MODEL_MEMBERS`] entry.
    member_case: MemberCase::LowerCamel,
    query_compatible: false,
    models_errors: true,
};

/// The refusal every operation of this model declares for a call its caller is not
/// authorized to make: the `ForbiddenException` shape, answered with HTTP 403
/// (`smithy_query(query="operation",operation="CreateTags",model_path="services/
/// service-com-amazonaws-mq-mq/smithy-model/com-amazonaws-mq-mq.json")`:
/// `ForbiddenException`, httpError 403). The shape is already spelled with the `Exception`
/// suffix a class name ends in, so the class its SDK resolves the answer to is that
/// shape's own name.
pub(super) const MQ_FORBIDDEN: Denied = Denied {
    exception: FORBIDDEN_EXCEPTION,
    code: FORBIDDEN_EXCEPTION,
    status: TARGET_FORBIDDEN_STATUS,
};

/// The error shape above, which is both the class and the code its answer names.
const FORBIDDEN_EXCEPTION: &str = "ForbiddenException";

/// The operation that applies tags to one of this service's resources, as that model
/// spells it.
pub(super) const CREATE_TAGS_OPERATION: &str = "CreateTags";

/// The REST bindings of the Amazon MQ operations a call is made for.
///
/// Read from that service's own model with
/// `smithy_query(query="operation",operation="CreateTags",model_path="services/
/// service-com-amazonaws-mq-mq/smithy-model/com-amazonaws-mq-mq.json")`: the tag write is
/// `POST /v1/tags/{ResourceArn}` (code 204), whose `ResourceArn` is an `httpLabel` and
/// whose `Tags` no other binding carries, so the body is that one member's document under
/// the `tags` spelling that model gives it, and its output shape carries no member at all.
/// It binds no output member to the status or to a header. The label is named here in the
/// WIRE spelling of the request ([`Api::member_case`]), which is what the document the
/// path is filled from carries.
///
/// An operation of this service with no entry is one no call is made for
/// ([`super::read`]), which is what a caller naming one is told rather than a request
/// whose protocol this emulator does not describe.
pub(super) const MQ_REST: &[Rest] = &[Rest {
    operation: CREATE_TAGS_OPERATION,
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
pub(super) const CREATE_TAGS_INTEGRATION: &str = "mq:createTags";

/// The member of the tag write's request that names the resource the call acts on, as that
/// model spells it: an ARN, so it IS the resource an access request over it is taken on.
pub(super) const RESOURCE_ARN_MEMBER: &str = "ResourceArn";

#[cfg(test)]
mod tests {
    use super::*;

    /// The AWS SDK family's `Resource` names this service by its SDK id lower-cased, and
    /// an operation whose bindings are stated is one a call is made for.
    #[test]
    fn the_family_names_this_service_by_its_sdk_id() {
        assert_eq!(
            MQ_API.sdk_token(),
            MQ_NAMESPACE,
            "the family's token for this service is its SDK id lower-cased, got {:?}",
            MQ_API.sdk_token()
        );
        // (case, the operation, whether a request to it is bound)
        let rows: [(&str, &str, bool); 3] = [
            (
                "the tag write a schedule's universal target names",
                CREATE_TAGS_OPERATION,
                true,
            ),
            ("a tag removal, whose list-valued query this emulator does not bind", "DeleteTags", false),
            ("a read of a configuration", "DescribeConfiguration", false),
        ];
        for (case, operation, expected) in rows {
            let bound = MQ_REST.iter().any(|rest| rest.operation == operation);
            assert_eq!(
                bound, expected,
                "case {case:?}: expected bound={expected}, got {bound}"
            );
        }
    }

    /// The tag write's request goes on the wire as that model spells it: the resource ARN
    /// in the path label the operation binds it to, and the tags as the body document
    /// under the `tags` spelling, whatever case the caller's own request wrote them in.
    #[test]
    fn the_tag_writes_request_is_bound_as_the_model_spells_it() {
        let rest = MQ_REST
            .iter()
            .find(|rest| rest.operation == CREATE_TAGS_OPERATION)
            .expect("the tag write is bound");
        // (case, the request a caller wrote)
        let rows: [(&str, ::serde_json::Value); 2] = [
            (
                "an SDK request document, in the SDK's own spelling",
                ::serde_json::json!({
                    "ResourceArn": "arn:aws:mq:eu-west-2:000000000000:configuration:c-1",
                    "Tags": { "owner": "platform" }
                }),
            ),
            (
                "the same request in the model's wire spelling",
                ::serde_json::json!({
                    "resourceArn": "arn:aws:mq:eu-west-2:000000000000:configuration:c-1",
                    "tags": { "owner": "platform" }
                }),
            ),
        ];
        for (case, request) in rows {
            let document = ::serde_json::Value::Object(
                request
                    .as_object()
                    .expect("a request document")
                    .iter()
                    .map(|(member, value)| {
                        (model_member(&MQ_API, member), value.clone())
                    })
                    .collect(),
            );
            let wired = rest
                .wired(&document, false)
                .unwrap_or_else(|why| panic!("case {case:?}: {why}"));
            assert_eq!(
                wired.uri,
                // The ARN's own `:` is a character a path segment carries as it stands
                // ([`super::URI_COMPONENT_ESCAPED`]), so the label travels untouched.
                "/v1/tags/arn:aws:mq:eu-west-2:000000000000:configuration:c-1",
                "case {case:?}: the resource ARN is the one path label, got {:?}",
                wired.uri
            );
            assert_eq!(
                String::from_utf8_lossy(&wired.body),
                r#"{"tags":{"owner":"platform"}}"#,
                "case {case:?}: the body is the tags under the model's own spelling, got {:?}",
                String::from_utf8_lossy(&wired.body)
            );
        }
    }
}
