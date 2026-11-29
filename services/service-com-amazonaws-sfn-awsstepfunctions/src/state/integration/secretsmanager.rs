// SPDX-License-Identifier: CC0-1.0

//! AWS Secrets Manager's own wire facts, reached for the reason Amazon RDS's and AWS
//! Account Management's are: a caller names an operation of it through the AWS SDK
//! integration FAMILY, and nothing else.
//!
//! AWS publishes no OPTIMIZED integration for this service, so
//! `arn:aws:states:::secretsmanager:<action>` names no `Task` state's work — only the
//! family's own `aws-sdk:secretsmanager:<operation>` does, which is also how Amazon
//! EventBridge Scheduler's UNIVERSAL target names a call ([`super::aws_sdk_call`]). Its
//! entry is therefore kept out of [`super::APIS`], the table the optimized family is
//! looked up in, and lives here beside the resource its secret operations act on, so the
//! one concern sits in one file.
//!
//! Its protocol is `awsJson1_1`: the operation is named in a header and the request BODY
//! is the operation's own input document ([`super::Wire::Json`]), which is exactly what a
//! payload template builds, so every operation it models is reachable without a
//! per-operation binding.

use super::*;

/// This service's ARN namespace, its signing name and its endpoint prefix, which are the
/// same label.
pub(super) const SECRETSMANAGER_NAMESPACE: &str = "secretsmanager";

/// AWS Secrets Manager, for the calls this crate makes to it: a `Task` state whose
/// `Resource` names one of its operations through the AWS SDK integration family, and an
/// EventBridge Scheduler universal target that names one the same way.
///
/// `services/service-com-amazonaws-secretsmanager-secretsmanager/smithy-model/
/// com-amazonaws-secretsmanager-secretsmanager.json`
/// (`smithy_query(query="service_info")`): awsJson1_1, sigv4Name `secretsmanager`,
/// endpointPrefix `secretsmanager`, arnNamespace `secretsmanager`, sdkId
/// `Secrets Manager`, version `2017-10-17`, service shape `secretsmanager` — which is the
/// prefix an `X-Amz-Target` of it carries.
pub(super) static SECRETSMANAGER_API: Api = Api {
    namespace: SECRETSMANAGER_NAMESPACE,
    action_prefix: None,
    signing_name: SECRETSMANAGER_NAMESPACE,
    endpoint_prefix: SECRETSMANAGER_NAMESPACE,
    wire: Wire::Json {
        target_prefix: SECRETSMANAGER_NAMESPACE,
        version: "1.1",
    },
    sdk_id: "Secrets Manager",
    // No optimized `Resource` names this service, so only the AWS SDK family's name for
    // it is ever read; it is stated because an entry states the service's own names
    // rather than only the ones one caller reaches.
    error_prefix: "SecretsManager",
    // The AWS SDK names the service `SecretsManager`, which its own `SecretsManager`
    // client carries — the family's own token for it is that name lower-cased.
    sdk_error_prefix: "SecretsManager",
    // The client class `SecretsManagerClient`, whose base exception is
    // `SecretsManagerException` — the class its deserializer resolves an answer no error
    // shape of this service's model names into, and the one a refused call of it reaches a
    // `Task` state as (`SecretsManager.SecretsManagerException`).
    sdk_client: "SecretsManager",
    sdk_exception: "SecretsManagerException",
    // No operation of this service models an access error of its own: none of them lists
    // one, and its `common_errors` are `InternalServiceError` and
    // `InvalidParameterException` (`smithy_query(query="digest")`). So a call its caller
    // may not make is answered by the authorization layer ahead of the service, with the
    // AWS-common code, under the client-error status every error of that model carries
    // (`httpError` 400 on each, `smithy_query(query="operation")`) — which is the status
    // this emulator's own Secrets Manager answers an unauthorized call with too.
    access_denied_status: TARGET_CLIENT_ERROR_STATUS,
    access_denied_code: COMMON_ACCESS_DENIED_CODE,
    lowercases_refused_action: false,
    // `GetSecretValue`'s input: `SecretId`, `VersionId`, `VersionStage`; its output:
    // `ARN`, `Name`, `VersionId`, `SecretString`, `SecretBinary`, `VersionStages`,
    // `CreatedDate`. No member of this model carries a `jsonName`, so the wire spelling
    // of each is the model's own.
    member_case: MemberCase::Pascal,
    query_compatible: false,
    models_errors: true,
};

/// The member of a secret operation's request that names the secret the call acts on, as
/// that model spells it.
pub(super) const SECRET_ID_MEMBER: &str = "SecretId";

/// The read of a secret's VALUE, as the AWS SDK integration family names it
/// (`<namespace>:<lowerCamelCase operation>`): the call a `Task` state makes to hand a
/// workflow the secret it runs against.
pub(super) const GET_SECRET_VALUE_INTEGRATION: &str = "secretsmanager:getSecretValue";

/// The [`TargetResource`] entry of one Secrets Manager operation whose call acts on the
/// SECRET its `SecretId` names, the integration named as the AWS SDK family names it
/// (`secretsmanager:<lowerCamelCase operation>`).
///
/// One reading for all of them, because the two halves of their access request are the
/// same fact: `SecretId` is "the ARN or name of the secret" and is `@required` on every
/// one of them (`smithy_query(query="operation")` on that model), so a call of one acts on
/// that secret and nothing else; and each publishes its permission under its own operation
/// name, so the action is `secretsmanager:<OperationName>` on that secret's ARN.
///
/// A request addressing the secret by NAME names no resource here
/// ([`TargetNaming::ArnOrMintedName`]), since the ARN of a secret carries six characters
/// that service minted into it; such a call is decided by Secrets Manager's own
/// authorization, which resolves the name against the secrets it holds.
pub(super) const fn secret_target(integration: &'static str) -> TargetResource {
    TargetResource {
        integration,
        action: None,
        member: SECRET_ID_MEMBER,
        // `SecretId` is `@required`, so a request carrying none names no secret and is
        // the operation's own to refuse rather than an authorization decision.
        default: None,
        named: TargetNaming::ArnOrMintedName,
        // None of these operations models an access error of its own
        // ([`SECRETSMANAGER_API`]), so a refusal of one reaches the state under this
        // service's BASE SDK exception — the class its client deserializes the unmodelled
        // code the authorization layer answers into.
        denied: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The AWS SDK family's `Resource` names this service by its SDK id lower-cased with
    /// the space dropped, and an operation of an AWS JSON service is reached by that
    /// token whatever the action is.
    #[test]
    fn the_family_names_this_service_by_its_sdk_id() {
        assert_eq!(
            SECRETSMANAGER_API.sdk_token(),
            SECRETSMANAGER_NAMESPACE,
            "the family's token for this service is its SDK id lower-cased, got {:?}",
            SECRETSMANAGER_API.sdk_token()
        );
    }

    /// The resource a call on a secret is taken on is the secret the request ARN names;
    /// a request naming it by NAME names none, because the ARN of that name carries an
    /// identifier only the owning service holds.
    #[test]
    fn only_an_arn_names_the_secret_a_call_acts_on() {
        let region = "eu-west-2";
        let arn = ::engine::emulator_arn(SECRETSMANAGER_NAMESPACE, region, "secret:orders-AbCdEf");
        // (case, the value `SecretId` carries, the resource the access request is over)
        let rows: [(&str, &str, Option<String>); 4] = [
            ("the secret's own ARN", arn.as_str(), Some(arn.clone())),
            (
                "a secret of another Region, named by its ARN",
                "arn:aws:secretsmanager:us-east-1:000000000000:secret:orders-ZyXwVu",
                Some("arn:aws:secretsmanager:us-east-1:000000000000:secret:orders-ZyXwVu".to_string()),
            ),
            ("the secret's friendly name", "orders", None),
            ("no secret at all", "", None),
        ];
        for (case, named, expected) in rows {
            let resource = TargetNaming::ArnOrMintedName.arn_of(named, region);
            assert_eq!(
                resource, expected,
                "case {case:?}: expected {expected:?}, got {resource:?}"
            );
        }
    }

    /// Every entry made for a secret operation asks the same two things: the action the
    /// operation publishes under its own name, over the secret its `SecretId` names.
    #[test]
    fn a_secret_operations_entry_reads_the_secret_id() {
        for integration in [
            GET_SECRET_VALUE_INTEGRATION,
            "secretsmanager:describeSecret",
            "secretsmanager:putSecretValue",
        ] {
            let entry = secret_target(integration);
            assert_eq!(
                entry.member, SECRET_ID_MEMBER,
                "case {integration:?}: expected the member {SECRET_ID_MEMBER:?}, got {:?}",
                entry.member
            );
            assert!(
                entry.action.is_none(),
                "case {integration:?}: the operation publishes its own name, got {:?}",
                entry.action
            );
            // The operation models no access error, so a refusal of it is reported under
            // this service's base SDK exception rather than under an error class of its
            // own.
            assert!(
                entry.denied.is_none(),
                "case {integration:?}: the operation models no access error, got {:?}",
                entry.denied
            );
            assert_eq!(
                SECRETSMANAGER_API.base_error(Family::AwsSdk),
                "SecretsManager.SecretsManagerException",
                "case {integration:?}: expected the base exception the AWS SDK's own client \
                 raises, got {:?}",
                SECRETSMANAGER_API.base_error(Family::AwsSdk)
            );
        }
    }
}
