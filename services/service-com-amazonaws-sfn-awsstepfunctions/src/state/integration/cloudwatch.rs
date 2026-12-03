// SPDX-License-Identifier: CC0-1.0

//! Amazon CloudWatch's own wire facts, reached for the reason AWS Secrets Manager's and
//! Amazon RDS's are: a caller names an operation of it through the AWS SDK integration
//! FAMILY, and nothing else.
//!
//! AWS publishes no OPTIMIZED integration for this service, so
//! `arn:aws:states:::monitoring:<action>` names no `Task` state's work — only the family's
//! own `aws-sdk:cloudwatch:<operation>` does, which is also how Amazon EventBridge
//! Scheduler's UNIVERSAL target names a call ([`super::aws_sdk_call`]). Its entry is
//! therefore kept out of [`super::APIS`], the table the optimized family is looked up in,
//! and lives here, so the one concern sits in one file.
//!
//! Its protocol is `awsJson1_0`: the operation is named in a header and the request BODY is
//! the operation's own input document ([`super::Wire::Json`]), which is exactly what a
//! payload template builds and what a universal target's `Input` is, so every operation it
//! models is reachable without a per-operation binding.
//!
//! It is also one of the services whose model carries the `awsQueryCompatible` modifier, so
//! a refusal of one of its calls has a LEGACY query code beside its shape — the code its
//! own clients report, which is why the call made for it asks for that report
//! ([`Api::query_compatible`]).

use super::*;

/// This service's ARN namespace, which is also its signing name and its endpoint prefix —
/// none of them the name an AWS SDK gives the service ([`CLOUDWATCH_API`]).
pub(super) const MONITORING_NAMESPACE: &str = "monitoring";

/// Amazon CloudWatch, for the calls this crate makes to it: a `Task` state whose `Resource`
/// names one of its operations through the AWS SDK integration family, and an EventBridge
/// Scheduler universal target that names one the same way.
///
/// `services/service-com-amazonaws-cloudwatch-graniteserviceversion20100801/smithy-model/
/// com-amazonaws-cloudwatch-graniteserviceversion20100801.json`
/// (`smithy_query(query="service_info")`): awsJson1_0 beside awsQuery and rpcv2Cbor, with
/// the `awsQueryCompatible` modifier; sigv4Name `monitoring`, endpointPrefix `monitoring`,
/// arnNamespace `monitoring`, sdkId `CloudWatch`, version `2010-08-01`, service shape
/// `GraniteServiceVersion20100801` — which is the prefix an `X-Amz-Target` of it carries.
pub(super) static CLOUDWATCH_API: Api = Api {
    namespace: MONITORING_NAMESPACE,
    // CloudWatch publishes its IAM actions under `cloudwatch:` rather than under its ARN
    // namespace ("Actions defined by Amazon CloudWatch", IAM Service Authorization
    // Reference), which is the spelling this emulator's own CloudWatch service words its
    // refusals with.
    action_prefix: Some("cloudwatch"),
    signing_name: MONITORING_NAMESPACE,
    endpoint_prefix: MONITORING_NAMESPACE,
    wire: Wire::Json {
        target_prefix: "GraniteServiceVersion20100801",
        version: "1.0",
    },
    sdk_id: "CloudWatch",
    // No optimized `Resource` names this service, so only the AWS SDK family's name for it
    // is ever read; it is stated because an entry states the service's own names rather
    // than only the ones one caller reaches.
    error_prefix: "CloudWatch",
    // The AWS SDK names the service `CloudWatch`, which its own `CloudWatch` client
    // carries — the family's own token for it is that name lower-cased.
    sdk_error_prefix: "CloudWatch",
    // The client class `AmazonCloudWatchClient`, whose base exception is
    // `AmazonCloudWatchException`; the model's service shape is the service's internal name
    // (`GraniteServiceVersion20100801`), which the SDK's own names do not carry.
    sdk_client: "AmazonCloudWatch",
    sdk_exception: "AmazonCloudWatchException",
    // No operation of this service models an access error of its own
    // (`smithy_query(query="operation",operation="PutMetricData,GetMetricStatistics")`
    // lists only its parameter and internal-service faults), so a call its caller may not
    // make is answered by the authorization layer ahead of the service, in the terms this
    // service's own front door words it in: `AccessDenied` under a Forbidden, which is what
    // this emulator's own CloudWatch answers an unauthorized call with.
    access_denied_status: TARGET_FORBIDDEN_STATUS,
    access_denied_code: "AccessDenied",
    lowercases_refused_action: false,
    // `PutMetricData`'s input: `Namespace`, `MetricData`, `EntityMetricData`,
    // `StrictEntityValidation`; `GetMetricStatistics`': `Namespace`, `MetricName`,
    // `Dimensions`, `StartTime`, `EndTime`, `Period`, `Statistics`. No member of either
    // carries a `jsonName`, so the wire spelling of each is the model's own.
    member_case: MemberCase::Pascal,
    // Its model carries `aws.protocols#awsQueryCompatible`, so each of its errors has a
    // legacy query code beside its shape (`InvalidParameterCombinationException` ->
    // `InvalidParameterCombination`), which is the code a client of it branches on.
    query_compatible: true,
    models_errors: true,
};

#[cfg(test)]
mod tests {
    use super::*;

    /// The AWS SDK family's `Resource` names this service by its SDK id lower-cased, which
    /// is NOT the ARN namespace, signing name or endpoint prefix it answers on; and an
    /// operation of an AWS JSON service is reached by that token whatever the action is.
    #[test]
    fn the_family_names_this_service_by_its_sdk_id() {
        assert_eq!(
            CLOUDWATCH_API.sdk_token(),
            "cloudwatch",
            "the family's token for this service is its SDK id lower-cased, got {:?}",
            CLOUDWATCH_API.sdk_token()
        );
        assert_ne!(
            CLOUDWATCH_API.sdk_token(),
            MONITORING_NAMESPACE,
            "this service's SDK id is not the namespace it answers on"
        );
    }

    /// A refusal of one of its calls carries the LEGACY query code its model binds the
    /// class to, so the call asks for that report; and the error name a failed task reports
    /// for a code no shape of its model names is the base exception its own client raises.
    #[test]
    fn a_refusal_of_this_service_is_named_the_way_its_own_client_names_one() {
        assert!(
            CLOUDWATCH_API.query_compatible,
            "this service's model carries the query-compatible modifier"
        );
        assert_eq!(
            CLOUDWATCH_API.base_error(Family::AwsSdk),
            "CloudWatch.CloudWatchException",
            "expected the base exception the AWS SDK's own client raises, got {:?}",
            CLOUDWATCH_API.base_error(Family::AwsSdk)
        );
    }
}
