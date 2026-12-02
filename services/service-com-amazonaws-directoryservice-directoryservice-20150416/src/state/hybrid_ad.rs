// SPDX-License-Identifier: CC0-1.0

//! HYBRID DIRECTORIES: the facts a hybrid directory is created from, and the hop into the
//! service that owns the credentials secret such a create is authorised by.
//!
//! A hybrid directory "connects your self-managed Active Directory (AD) infrastructure and
//! Amazon Web Services" (`CreateHybridAD`), and the create takes neither a domain name nor a
//! placement: the two it takes are a DIRECTORY ASSESSMENT — "the unique identifier of the
//! successful directory assessment that validates your self-managed AD environment" — and a
//! SECRETS MANAGER SECRET holding the service-account credentials the hybrid domain
//! controllers join the self-managed domain with. So everything the stored directory reports
//! about the self-managed side is READ OFF the assessment the create names ([`settings_of`]),
//! never echoed from the request: the domain name, the self-managed DNS servers and the
//! managed nodes the hybrid controllers run on are the ones that assessment was run against.
//!
//! The secret is NOT this service's resource: it is Secrets Manager's, so whether it exists,
//! whether its value can still be retrieved and which key-value pairs it carries is asked of
//! the service that OWNS secrets, over the in-process callback
//! ([`smithy_server_runtime::OperationContext::callback`]) — the same hop this crate resolves
//! a placement's subnets through ([`super::ec2_subnets`]), so no socket is opened, nothing
//! leaves the process and this crate names no other service's crate.
//!
//! What is read of it is read ONCE and kept nowhere: `SecretArn`'s own documentation says
//! "this secret is used once and not stored", so the value is examined for the two keys the
//! same sentence requires and then dropped — no part of it reaches the store, a response or a
//! log. Only the AWSCURRENT version is read, which is the version Secrets Manager serves a
//! retrieval that names no version, and so the one holding the credentials in force.

use super::Directory;
use crate::ops::types::HybridSettingsDescription;

/// The `DirectoryEdition` a hybrid directory runs: the `Hybrid` value of the modelled enum
/// (`smithy_query(query="shape",shape="DirectoryEdition")` answers
/// `["Enterprise", "Standard", "Hybrid"]`), the one edition `CreateMicrosoftAD` refuses
/// because it belongs to a directory created by `CreateHybridAD`.
pub const EDITION_HYBRID: &str = "Hybrid";

/// The `AssessmentStatus` a run that validated the self-managed environment carries, from
/// `Assessment$Status`'s documentation: "Valid values include `SUCCESS`, `FAILED`, `PENDING`,
/// and `IN_PROGRESS`."
///
/// The status `CreateHybridAD` requires of the assessment it names: "You must have a
/// successful directory assessment using StartADAssessment to validate your environment
/// compatibility before you use this operation."
pub const ASSESSMENT_STATUS_SUCCESS: &str = "SUCCESS";

/// The `ReportType` of the assessment Directory Service starts ITSELF, from
/// `Assessment$ReportType`'s documentation ("Valid values are `CUSTOMER` and `SYSTEM`") and
/// from `StartADAssessment`'s ("A directory assessment is automatically created when you
/// create a hybrid directory"): the one a caller did not start, and the one
/// `DeleteADAssessment` refuses to delete ("You cannot delete system-initiated assessments").
pub const ASSESSMENT_REPORT_TYPE_SYSTEM: &str = "SYSTEM";

/// The key of the secret entry naming the self-managed AD service account, from
/// `SecretArn`'s own documentation: "The secret must contain key-value pairs with keys
/// matching customerAdAdminDomainUsername and customerAdAdminDomainPassword."
pub const SECRET_USER_NAME_KEY: &str = "customerAdAdminDomainUsername";

/// The key of the secret entry holding that account's password, from the same sentence.
pub const SECRET_PASSWORD_KEY: &str = "customerAdAdminDomainPassword";

/// The staging label of the secret version a retrieval that names none is served, from
/// `GetSecretValue`'s documentation: "If you don't specify either a VersionStage or
/// VersionId, Secrets Manager returns the AWSCURRENT version."
///
/// Named outright on the read below, so the credentials this create is authorised by are the
/// ones in force and never an earlier or a pending version the secret still holds.
const SECRET_STAGE_CURRENT: &str = "AWSCURRENT";

/// The `ClientException` message for a secret whose AWSCURRENT value does not carry the two
/// credential entries a hybrid directory's service account is made of.
///
/// The rule the value broke, stated as `SecretArn`'s own documentation states it and built
/// from the two key names the read looks for, so the sentence a caller reads cannot name
/// other keys than the ones required. Nothing of the secret's own content is quoted into it:
/// the value is the caller's credentials. [`super::refusal`] appends the request id, once.
#[must_use]
pub fn secret_entries_defect() -> String {
    format!(
        "The secret must contain key-value pairs with keys matching {SECRET_USER_NAME_KEY} \
         and {SECRET_PASSWORD_KEY}."
    )
}

/// The `ClientException` message for a secret whose value the service that OWNS secrets
/// would not hand over at all: the account holds no such secret, the secret it holds was
/// marked for deletion, or it carries no current version.
///
/// This service's OWN sentence rather than the owner's, the way a placement naming a VPC the
/// account does not have is refused with this service's [`super::INVALID_VPC_ID`] rather than
/// with Amazon EC2's wording, and FIXED text: what a caller has to fix is the secret the
/// request named, and nothing of that secret's state is disclosed to a caller who may not be
/// allowed to read it. [`super::refusal`] appends the request id, once.
pub const SECRET_UNUSABLE: &str = "Invalid secret ARN.";

/// The `ClientException` message for an assessment that has not validated the self-managed
/// AD environment: the assessment the request named and the status it is actually in.
///
/// Worded as the precondition the operation publishes — "You must have a successful
/// directory assessment before you create a hybrid directory" — with the two variable parts
/// taken from the request and from the stored record. [`super::refusal`] appends the request
/// id, once.
#[must_use]
pub fn assessment_not_successful(assessment_id: &str, status: &str) -> String {
    format!(
        "Directory assessment {assessment_id} is in status {status}. You must have a \
         successful directory assessment before you create a hybrid directory."
    )
}

/// The `ClientException` message for an assessment that validated no self-managed AD domain
/// name, so there is no domain for a hybrid directory to join.
///
/// The variable part is the assessment the request named; the rest is the fact the create
/// could not establish. [`super::refusal`] appends the request id, once.
#[must_use]
pub fn assessment_names_no_domain(assessment_id: &str) -> String {
    format!(
        "Directory assessment {assessment_id} validated no self-managed AD domain name, so \
         no hybrid directory can be created from it."
    )
}

/// The hybrid configuration a directory created from `assessment` reports: the self-managed
/// DNS servers and the managed nodes that assessment was run against.
///
/// Read off the stored assessment rather than off the request — `CreateHybridAD` carries
/// neither — so `HybridSettingsDescription$SelfManagedDnsIpAddrs` ("the IP addresses of the
/// DNS servers in your self-managed AD environment") and
/// `$SelfManagedInstanceIds` ("the identifiers of the self-managed instances with SSM used
/// for hybrid directory operations") are the environment the assessment validated. A list
/// the assessment holds nothing for stays absent rather than empty.
#[must_use]
pub fn settings_of(assessment: &super::AssessmentRecord) -> HybridSettingsDescription {
    HybridSettingsDescription {
        self_managed_dns_ip_addrs: super::optional_list(&assessment.customer_dns_ips),
        self_managed_instance_ids: super::optional_list(&assessment.self_managed_instance_ids),
    }
}

impl Directory {
    /// This directory's hybrid configuration as the modelled `HybridSettingsDescription`:
    /// the settings its create read off the assessment that validated the self-managed
    /// environment, and `None` for a directory that is not a hybrid one — which carries no
    /// self-managed side to report.
    pub(super) fn described_hybrid_settings(&self) -> Option<HybridSettingsDescription> {
        self.hybrid_settings.clone()
    }
}

/// Why the secret `secret_arn` cannot authorise a hybrid directory's create, or `None` when
/// it can.
///
/// THE RULE, in one place: the create is authorised by the credentials the secret's
/// AWSCURRENT version holds, so a secret the owner of secrets answers a definite negative
/// about — one the account does not hold, one marked for deletion, one with no AWSCURRENT
/// version — and one whose current value does not carry the two documented entries cannot
/// authorise it. Each is refused in THIS service's own sentence ([`SECRET_UNUSABLE`],
/// [`secret_entries_defect`]), the way a placement naming a VPC the account does not have is
/// refused in this service's own ([`super::INVALID_VPC_ID`]) rather than in the wording of
/// the service that was asked.
///
/// `request_region` is the Region the call was signed for, used only where `secret_arn`
/// names none: a secret is resolved in the Region that holds it, which its own ARN names.
///
/// Every other outcome — Secrets Manager answering about itself, or not answering at all
/// because nothing routed to it beside this service — establishes NOTHING about the secret
/// and therefore refuses nothing.
///
/// BOUNDED: exactly ONE hop, for the one secret a request names, with no store guard held
/// across it.
pub async fn secret_defect(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    secret_arn: &str,
    request_region: &str,
) -> Option<String> {
    let region = ::service_common::arn::region_of(secret_arn, SECRETS_MANAGER_VENDOR)
        .unwrap_or(request_region);
    let client = secrets_manager(ctx, region)?;
    let answer = client
        .get_secret_value()
        .secret_id(secret_arn)
        .version_stage(SECRET_STAGE_CURRENT)
        .send()
        .await;
    match answer {
        // The entries are read from the value and the value is then dropped: what the
        // create keeps of a secret is whether it carried both documented keys.
        Ok(retrieved) => (!carries_both_entries(retrieved.secret_string()))
            .then(secret_entries_defect),
        Err(error) => definite_negative(region, &error),
    }
}

/// The Secrets Manager ARN vendor field, which is what says a value names a secret at all.
const SECRETS_MANAGER_VENDOR: &str = "secretsmanager";

/// The error codes the owner of secrets answers that say the account has NO usable value for
/// the secret it was asked about, rather than something about Secrets Manager or about the
/// call: the resource it cannot resolve (also the answer for a secret with no version under
/// the staging label asked for), the state it cannot serve the value in (a secret marked for
/// deletion), and an identifier it cannot read as a secret at all.
///
/// Deliberately short, and the same reading the other services of this tree make of a secret
/// reference: a throttle, a server fault and an authorization refusal describe the caller or
/// the owner rather than the secret, so none of them refuses a create.
const SECRET_ABSENT_ERROR_CODES: &[&str] = &[
    "ResourceNotFoundException",
    "InvalidRequestException",
    "InvalidParameterException",
];

/// Whether `document` carries BOTH documented entries as string values.
///
/// The rule is about the KEYS the value holds — "key-value pairs with keys matching
/// customerAdAdminDomainUsername and customerAdAdminDomainPassword" — so a value that is no
/// JSON object of key-value pairs at all carries neither, one spelling a key differently does
/// not carry that key, and a secret holding BINARY only carries no string value for this read
/// and so carries neither. Nothing of the value is returned, logged or stored.
fn carries_both_entries(document: Option<&str>) -> bool {
    let entries = document
        .and_then(|document| ::serde_json::from_str::<::serde_json::Value>(document).ok())
        .and_then(|value| match value {
            ::serde_json::Value::Object(entries) => Some(entries),
            _ => None,
        })
        .unwrap_or_default();
    [SECRET_USER_NAME_KEY, SECRET_PASSWORD_KEY]
        .into_iter()
        .all(|key| {
            entries
                .get(key)
                .is_some_and(::serde_json::Value::is_string)
        })
}

/// This service's own sentence for a secret the owner would not hand the value over for —
/// [`SECRET_UNUSABLE`], when `error` is a definite negative ABOUT THE SECRET — and `None`
/// when the answer says something about Secrets Manager or about the call instead (a fault, a
/// throttle, a hop that was never made), which establishes nothing.
///
/// A definite negative is a CLIENT refusal whose code is one of
/// [`SECRET_ABSENT_ERROR_CODES`]: a 5xx is about the owner rather than about the secret
/// whatever code travels with it, and an answer no owner of secrets produced at all — the
/// shape a hop takes when nothing routed to that service beside this one — says nothing about
/// a secret either.
fn definite_negative(
    region: &str,
    error: &::aws_sdk_secretsmanager::error::SdkError<
        ::aws_sdk_secretsmanager::operation::get_secret_value::GetSecretValueError,
    >,
) -> Option<String> {
    let client_refusal = error
        .raw_response()
        .is_some_and(|response| response.status().is_client_error());
    let code =
        ::aws_sdk_secretsmanager::error::ProvideErrorMetadata::code(error).unwrap_or_default();
    if client_refusal
        && SECRET_ABSENT_ERROR_CODES
            .iter()
            .any(|known| known.eq_ignore_ascii_case(code))
    {
        return Some(SECRET_UNUSABLE.to_string());
    }
    // At `debug`, for the reason this crate's other cross-service hops log there: a hop that
    // established nothing is not a fault of this service, but it IS why a create was
    // admitted without the secret being resolved. The ARN is not recorded: it addresses the
    // caller's own credentials.
    ::tracing::debug!(
        %region,
        error = %::aws_smithy_types::error::display::DisplayErrorContext(error),
        "Secrets Manager established nothing about the credentials secret a hybrid create named"
    );
    None
}

/// An AWS SDK client for Secrets Manager over the in-process callback into this same
/// emulator.
///
/// Built exactly as the EC2 client this service resolves a placement through
/// ([`super::ec2_subnets`]): the callback's own HTTP client, so the endpoint URL is only the
/// address that transport routes on IN PROCESS — no socket is opened, no name is resolved and
/// nothing leaves this process — and the callback's credentials, which sign this in-process
/// hop and never appear in a response.
///
/// `region` ends up in an endpoint URL's authority, so it is read as a Region LABEL
/// (`service_common::arn::region_label`) rather than interpolated as given: `None` for a
/// value that would name an authority the caller chose instead of the peer service this
/// emulator asks.
fn secrets_manager(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
) -> Option<::aws_sdk_secretsmanager::Client> {
    let region = ::service_common::arn::region_label(region)?;
    let config = ::aws_sdk_secretsmanager::Config::builder()
        .behavior_version(::aws_sdk_secretsmanager::config::BehaviorVersion::latest())
        .http_client(ctx.callback().http_client())
        .credentials_provider(ctx.callback().aws_credentials_provider())
        .region(::aws_sdk_secretsmanager::config::Region::new(
            region.to_string(),
        ))
        .endpoint_url(format!("https://secretsmanager.{region}.amazonaws.com"))
        // The transport is in-process: there is nothing to retry, time out or watch for a
        // stalled stream, and each of those would need a sleep implementation this client is
        // not given. The same goes for caching the identity: the credentials the callback
        // hands over are used directly.
        .retry_config(::aws_sdk_secretsmanager::config::retry::RetryConfig::disabled())
        .timeout_config(::aws_sdk_secretsmanager::config::timeout::TimeoutConfig::disabled())
        .identity_cache(::aws_sdk_secretsmanager::config::IdentityCache::no_cache())
        .stalled_stream_protection(
            ::aws_sdk_secretsmanager::config::StalledStreamProtectionConfig::disabled(),
        )
        .build();
    Some(::aws_sdk_secretsmanager::Client::from_conf(config))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: the entries rule is about the two documented KEYS — a value carrying both as
    /// strings satisfies it, and one that is not a pair document, is missing either key or
    /// spells one differently does not.
    #[test]
    fn both_documented_entries_decide_whether_a_secret_authorises_a_hybrid_create() {
        // (case, the AWSCURRENT value, whether it carries both documented entries)
        let rows: [(&str, Option<&str>, bool); 9] = [
            (
                "both documented keys",
                Some(
                    r#"{"customerAdAdminDomainUsername":"carlos_salazar",
                        "customerAdAdminDomainPassword":"ExamplePassword123!"}"#,
                ),
                true,
            ),
            (
                "both keys beside unrelated entries",
                Some(
                    r#"{"engine":"ad","customerAdAdminDomainPassword":"p",
                        "customerAdAdminDomainUsername":"u"}"#,
                ),
                true,
            ),
            (
                "the password entry missing",
                Some(r#"{"customerAdAdminDomainUsername":"u"}"#),
                false,
            ),
            (
                "the user name entry missing",
                Some(r#"{"customerAdAdminDomainPassword":"p"}"#),
                false,
            ),
            (
                "the keys spelled as a database secret spells them",
                Some(r#"{"username":"u","password":"p"}"#),
                false,
            ),
            (
                "a key differing only in case",
                Some(r#"{"customeradadmindomainusername":"u","customerAdAdminDomainPassword":"p"}"#),
                false,
            ),
            (
                "an entry that is not a string",
                Some(r#"{"customerAdAdminDomainUsername":7,"customerAdAdminDomainPassword":"p"}"#),
                false,
            ),
            ("a value that is not a pair document", Some("not json"), false),
            ("a secret holding binary only", None, false),
        ];
        for (case, document, carries) in rows {
            assert_eq!(
                carries_both_entries(document),
                carries,
                "case {case:?}: expected the entries rule to answer {carries}, got {:?}",
                carries_both_entries(document)
            );
        }
    }

    /// RULE: the refusal a caller reads states the rule the check applies — both key names
    /// the read looks for, and nothing of the secret's own content — and a secret whose value
    /// the owner withholds is refused in this service's own fixed sentence.
    #[test]
    fn the_entries_refusal_states_the_two_keys_the_read_looks_for() {
        let stated = secret_entries_defect();
        for key in [SECRET_USER_NAME_KEY, SECRET_PASSWORD_KEY] {
            assert!(
                stated.contains(key),
                "case {key:?}: expected the required key in the sentence, got {stated:?}"
            );
        }
        assert!(
            !SECRET_UNUSABLE.is_empty() && !SECRET_UNUSABLE.contains(SECRET_PASSWORD_KEY),
            "case \"a withheld value\": expected this service's own sentence, naming nothing of \
             the secret, got {SECRET_UNUSABLE:?}"
        );
    }
}
