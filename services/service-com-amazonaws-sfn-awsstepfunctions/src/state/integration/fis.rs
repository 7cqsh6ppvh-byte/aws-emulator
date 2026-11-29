// SPDX-License-Identifier: CC0-1.0

//! AWS Fault Injection Service's own wire facts, reached for the reason Amazon RDS's and
//! AWS Account Management's are: a caller names an operation of it through the AWS SDK
//! integration FAMILY, and nothing else.
//!
//! AWS publishes no OPTIMIZED integration for this service, so
//! `arn:aws:states:::fis:<action>` names no `Task` state's work — only the family's own
//! `aws-sdk:fis:<operation>` does, which is also how Amazon EventBridge Scheduler's
//! UNIVERSAL target names a call ([`super::aws_sdk_call`]). Its entry is therefore
//! carried in [`super::AWS_SDK_APIS`] rather than in [`super::APIS`], the table the
//! optimized family is looked up in, and lives here with the REST bindings of the
//! operations those callers make, so the one concern sits in one file.
//!
//! Its protocol is `restJson1`, so each operation's own bindings are what a request to it
//! is built from ([`FIS_REST`]): the tag write addresses its resource by a path label and
//! carries the rest of its input as the document body, and the experiment start carries
//! its whole input as that body.

use super::*;

/// This service's ARN namespace, its signing name and its endpoint prefix, which are the
/// same label.
pub(super) const FIS_NAMESPACE: &str = "fis";

/// AWS Fault Injection Service, for the calls this crate makes to it: a `Task` state
/// whose `Resource` names one of its operations through the AWS SDK integration family,
/// and an EventBridge Scheduler universal target that names one the same way.
///
/// `services/service-com-amazonaws-fis-faultinjectionsimulator/smithy-model/
/// com-amazonaws-fis-faultinjectionsimulator.json`
/// (`smithy_query(query="service_info")`): restJson1, sigv4Name `fis`, endpointPrefix
/// `fis`, arnNamespace `fis`, sdkId `fis`, service shape `FaultInjectionSimulator`.
pub(super) static FIS_API: Api = Api {
    namespace: FIS_NAMESPACE,
    action_prefix: None,
    signing_name: FIS_NAMESPACE,
    endpoint_prefix: FIS_NAMESPACE,
    wire: Wire::Rest(FIS_REST),
    sdk_id: "fis",
    error_prefix: "Fis",
    // The AWS SDK names the service `Fis`, which its own `Fis` client carries — this
    // model's SDK id is already lower-cased, and that id is the family's own token for it.
    sdk_error_prefix: "Fis",
    // The client class `AWSFISClient`, whose base exception is `AWSFISException`; the
    // model's service shape is the service's earlier name (`FaultInjectionSimulator`),
    // which the SDK's own names do not carry.
    sdk_client: "AWSFIS",
    sdk_exception: "AWSFISException",
    // Neither operation bound below models an access error of its own
    // (`smithy_query(query="operation",operation="TagResource,StartExperiment")` on that
    // model declares no error at all for the tag write, and only this service's own
    // conflict, not-found, quota and validation faults for the start), so a call its
    // caller may not make is answered by AWS's authorization layer in the terms this
    // service's own front door words it in: the AWS-common code, under a Forbidden.
    access_denied_status: TARGET_FORBIDDEN_STATUS,
    access_denied_code: COMMON_ACCESS_DENIED_CODE,
    lowercases_refused_action: false,
    // `TagResource`'s input: `resourceArn`, `tags`; `StartExperiment`'s:
    // `clientToken`, `experimentTemplateId`, `experimentOptions`, `tags`. No member of
    // either carries a `jsonName`, and none of them is spelled in a way case-folding its
    // first character does not produce, so no [`super::MODEL_MEMBERS`] entry is needed.
    member_case: MemberCase::LowerCamel,
    query_compatible: false,
    models_errors: true,
};

/// The operation that applies tags to one of this service's resources, as that model
/// spells it.
pub(super) const TAG_RESOURCE_OPERATION: &str = "TagResource";
/// The operation that starts an experiment from a template, as that model spells it.
pub(super) const START_EXPERIMENT_OPERATION: &str = "StartExperiment";

/// The REST bindings of the AWS Fault Injection Service operations a call is made for.
///
/// Read from that service's own model with
/// `smithy_query(query="operation",operation="TagResource,StartExperiment",
/// model_path="services/service-com-amazonaws-fis-faultinjectionsimulator/smithy-model/
/// com-amazonaws-fis-faultinjectionsimulator.json")`: the tag write is `POST
/// /tags/{resourceArn}`, whose `resourceArn` is an `httpLabel` and whose `tags` no other
/// binding carries, so the body is that one member's document; the experiment start is
/// `POST /experiments` with no `httpLabel`, `httpQuery`, `httpHeader` or `httpPayload`
/// member at all, so its request carries the operation's whole input as the body and its
/// answer's body IS its output document. Neither binds an output member to the status or
/// to a header. An operation of this service with no entry is one no call is made for
/// ([`super::read`]).
pub(super) const FIS_REST: &[Rest] = &[
    Rest {
        operation: TAG_RESOURCE_OPERATION,
        method: "POST",
        uri: "/tags/{resourceArn}",
        request_body: Body::Document,
        headers: &[],
        query: &[],
        // The output shape carries no member, so a successful tag answers no document;
        // the body binding is the default a REST-JSON protocol gives an output with no
        // payload member either way.
        response_body: Body::Document,
        response_status: "",
        response_headers: &[],
    },
    Rest {
        operation: START_EXPERIMENT_OPERATION,
        method: "POST",
        uri: "/experiments",
        request_body: Body::Document,
        headers: &[],
        query: &[],
        response_body: Body::Document,
        response_status: "",
        response_headers: &[],
    },
];

/// The integrations the AWS SDK family names those two operations by
/// (`<namespace>:<lowerCamelCase operation>`), which is how a [`super::TARGET_RESOURCES`]
/// entry is keyed.
pub(super) const TAG_RESOURCE_INTEGRATION: &str = "fis:tagResource";
/// See [`TAG_RESOURCE_INTEGRATION`].
pub(super) const START_EXPERIMENT_INTEGRATION: &str = "fis:startExperiment";

/// The member of the tag write's request that names the resource the call acts on, as
/// that model spells it: an ARN, so it IS the resource an access request over it is taken
/// on.
pub(super) const RESOURCE_ARN_MEMBER: &str = "resourceArn";

/// The member of the experiment start's request that names the template the call acts on,
/// as that model spells it.
pub(super) const EXPERIMENT_TEMPLATE_ID_MEMBER: &str = "experimentTemplateId";

/// An EXPERIMENT TEMPLATE, named by the `experimentTemplateId` the start takes.
///
/// The member is the template's own id rather than its ARN — "the ID of the experiment
/// template" (`smithy_query(query="doc",shape="StartExperimentRequest",
/// member="experimentTemplateId",model_path="services/
/// service-com-amazonaws-fis-faultinjectionsimulator/smithy-model/
/// com-amazonaws-fis-faultinjectionsimulator.json")`) — and that ARN writes the id under
/// the `experiment-template` resource type, which is the form this emulator's own FIS
/// service mints and reports (`crate`-external `state::TEMPLATE_RESOURCE`), so the
/// resource an access request over one is taken on is minted from it.
pub(super) const FIS_EXPERIMENT_TEMPLATE: TargetNaming = TargetNaming::Named {
    service: FIS_NAMESPACE,
    prefix: "experiment-template/",
};

#[cfg(test)]
mod tests {
    use super::*;

    /// The AWS SDK family's `Resource` names this service by its SDK id lower-cased, and
    /// an operation whose bindings are stated is one a call is made for.
    #[test]
    fn the_family_names_this_service_by_its_sdk_id() {
        assert_eq!(
            FIS_API.sdk_token(),
            FIS_NAMESPACE,
            "the family's token for this service is its SDK id lower-cased, got {:?}",
            FIS_API.sdk_token()
        );
        // (case, the operation, whether a request to it is bound)
        let rows: [(&str, &str, bool); 3] = [
            ("the tag write a schedule's universal target names", TAG_RESOURCE_OPERATION, true),
            ("the experiment start beside it", START_EXPERIMENT_OPERATION, true),
            ("an operation of the service with no binding", "StopExperiment", false),
        ];
        for (case, operation, expected) in rows {
            let bound = FIS_REST.iter().any(|rest| rest.operation == operation);
            assert_eq!(
                bound, expected,
                "case {case:?}: expected bound={expected}, got {bound}"
            );
        }
    }

    /// A template's ARN is minted from the id the request names, under the
    /// `experiment-template` resource type and in the Region the call is made in; an id
    /// already written as an ARN is the template itself.
    #[test]
    fn a_templates_arn_is_minted_from_the_id_the_start_names() {
        let account = ::engine::emulator_account_id();
        // (case, the value the member carries, the Region the call is made in, the ARN)
        let rows: [(&str, &str, &str, Option<String>); 4] = [
            (
                "an id named in one Region",
                "EXTABCDEF123456",
                "eu-west-2",
                Some(format!(
                    "arn:aws:fis:eu-west-2:{account}:experiment-template/EXTABCDEF123456"
                )),
            ),
            (
                "the same id named in another",
                "EXTABCDEF123456",
                "us-east-1",
                Some(format!(
                    "arn:aws:fis:us-east-1:{account}:experiment-template/EXTABCDEF123456"
                )),
            ),
            (
                "an id already written as the template's ARN",
                "arn:aws:fis:eu-west-2:000000000000:experiment-template/EXTOTHER000001",
                "us-east-1",
                Some(
                    "arn:aws:fis:eu-west-2:000000000000:experiment-template/EXTOTHER000001"
                        .to_string(),
                ),
            ),
            ("no id at all", "", "eu-west-2", None),
        ];
        for (case, named, region, expected) in rows {
            let arn = FIS_EXPERIMENT_TEMPLATE.arn_of(named, region);
            assert_eq!(
                arn, expected,
                "case {case:?}: expected {expected:?}, got {arn:?}"
            );
        }
    }
}
