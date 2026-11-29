// SPDX-License-Identifier: CC0-1.0

//! What a task-definition volume's FSx FOR WINDOWS FILE SERVER authorization credential has
//! to name, and what a registration carrying anything else is refused with.
//!
//! `FSxWindowsFileServerAuthorizationConfig$credentialsParameter` is "the authorization
//! credential option to use. The authorization credential options can be provided using
//! either the Amazon Resource Name (ARN) of an Secrets Manager secret or SSM Parameter Store
//! parameter. The ARN refers to the stored credentials." So the member holds an ARN — the one
//! form that addresses a STORED credential of another service — and that ARN's PROVIDER is
//! one of the two stores Amazon ECS reads such a credential from.
//!
//! Two refusals follow from that one sentence, because the two halves fail differently:
//!
//! * a value that is not an ARN at all is read by the ARN parser and refused in that parser's
//!   own words, which quote the offending value back ([`not_an_arn_message`]);
//! * an ARN whose provider is neither store names a resource neither of them holds, and the
//!   refusal states which two providers are supported and carries nothing from the request
//!   ([`UNSUPPORTED_CREDENTIALS_PROVIDER_MESSAGE`]).
//!
//! The rule is read on EVERY volume the registration declares, whichever position in the list
//! it sits at, and before any revision is written — so a registration Amazon ECS refuses
//! advances the family's revision counter by nothing and starts no family.

use super::*;

/// The prefix every ARN opens with, which is what tells an ARN from a value that is not one
/// (a Parameter Store parameter's bare name, say).
const ARN_PREFIX: &str = "arn:";

/// The ARN providers (service namespaces) a stored credential of this member may belong to:
/// Systems Manager Parameter Store and Secrets Manager, the two stores the member's own
/// documentation names. Each is the namespace the module that reads that store's references
/// states ([`super::parameter_store_secrets`], [`super::container_secrets`]), so the two
/// halves of this service cannot disagree about which ARN belongs to which store.
pub const CREDENTIAL_STORE_VENDORS: [&str; 2] = [
    super::parameter_store_secrets::PARAMETER_STORE_VENDOR,
    super::container_secrets::SECRETS_MANAGER_VENDOR,
];

/// `ClientException$message` for a `credentialsParameter` that is not an ARN at all: the ARN
/// parser's own sentence, naming the form it requires and quoting the value the request
/// carried after it.
pub fn not_an_arn_message(value: &str) -> String {
    format!("ARNs must start with '{ARN_PREFIX}': {value}")
}

/// `ClientException$message` for a `credentialsParameter` that IS an ARN but names a provider
/// other than the two stores the member documents.
///
/// One fixed sentence: it states which providers are supported and carries no value from the
/// request, because the offending value is the whole of what the caller sent for the member.
pub const UNSUPPORTED_CREDENTIALS_PROVIDER_MESSAGE: &str =
    "The credentialsParameter ARN has an unsupported provider. It should either be a Systems \
     Manager ARN or a Secrets Manager ARN.";

/// The refusal a registration's `volumes` earn for the FSx for Windows File Server
/// credentials they name, or `None` when every one of them names a credential of a supported
/// store.
///
/// The FIRST offending volume in the order the request listed them decides the refusal, so
/// what a registration earns depends on nothing but its values.
pub fn fsx_credentials_parameter_violation(volumes: &[Volume]) -> Option<String> {
    volumes
        .iter()
        .filter_map(|volume| volume.fsx_windows_file_server_volume_configuration.as_ref())
        .find_map(|configuration| {
            credentials_parameter_violation(
                &configuration.authorization_config.credentials_parameter,
            )
        })
}

/// The refusal ONE `credentialsParameter` earns, or `None` when it is an ARN of a supported
/// provider.
///
/// A value carrying the `arn:` prefix but not readable as a well-formed ARN names no provider
/// at all, so it earns the provider refusal rather than the parser's prefix sentence: the
/// prefix it was refused for is the one thing such a value does carry.
fn credentials_parameter_violation(credentials_parameter: &str) -> Option<String> {
    if !credentials_parameter.starts_with(ARN_PREFIX) {
        return Some(not_an_arn_message(credentials_parameter));
    }
    let supported = ::service_common::arn::vendor(credentials_parameter)
        .is_some_and(|vendor| CREDENTIAL_STORE_VENDORS.contains(&vendor));
    (!supported).then(|| UNSUPPORTED_CREDENTIALS_PROVIDER_MESSAGE.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::types::{
        FSxWindowsFileServerAuthorizationConfig, FSxWindowsFileServerVolumeConfiguration,
        HostVolumeProperties,
    };

    /// One FSx for Windows File Server volume naming `credentials_parameter`.
    fn fsx_volume(name: &str, credentials_parameter: &str) -> Volume {
        Volume {
            name: Some(name.to_string()),
            fsx_windows_file_server_volume_configuration: Some(
                FSxWindowsFileServerVolumeConfiguration {
                    file_system_id: "fs-0123456789abcdef0".to_string(),
                    root_directory: "\\share".to_string(),
                    authorization_config: FSxWindowsFileServerAuthorizationConfig {
                        credentials_parameter: credentials_parameter.to_string(),
                        domain: "corp.example.com".to_string(),
                    },
                },
            ),
            ..Volume::default()
        }
    }

    /// A volume carrying no FSx configuration at all, which this rule says nothing about.
    fn host_volume(name: &str) -> Volume {
        Volume {
            name: Some(name.to_string()),
            host: Some(HostVolumeProperties { source_path: None }),
            ..Volume::default()
        }
    }

    /// RULE: a `credentialsParameter` is an ARN whose provider is Systems Manager or Secrets
    /// Manager; a value that is not an ARN is refused in the parser's words with the value
    /// quoted back, and an ARN of any other provider is refused by provider.
    #[test]
    fn a_credentials_parameter_names_an_arn_of_one_of_the_two_credential_stores() {
        // (case, the credentialsParameter, the refusal it earns)
        let rows: &[(&str, &str, Option<String>)] = &[
            (
                "a Parameter Store parameter's ARN",
                "arn:aws:ssm:us-west-2:000000000000:parameter/fsx/creds",
                None,
            ),
            (
                "a Secrets Manager secret's ARN",
                "arn:aws:secretsmanager:us-west-2:000000000000:secret:fsx-creds-AbCdEf",
                None,
            ),
            (
                "a Parameter Store ARN of another partition",
                "arn:aws-us-gov:ssm:us-gov-west-1:000000000000:parameter/fsx/creds",
                None,
            ),
            (
                "a Parameter Store ARN whose Region field is empty",
                "arn:aws:ssm::000000000000:parameter/fsx/creds",
                None,
            ),
            (
                "the parameter's bare hierarchical name",
                "/fsx/creds",
                Some(not_an_arn_message("/fsx/creds")),
            ),
            (
                "the parameter's bare flat name",
                "fsxCreds",
                Some(not_an_arn_message("fsxCreds")),
            ),
            ("no value at all", "", Some(not_an_arn_message(""))),
            (
                "an ARN of another service",
                "arn:aws:sqs:us-west-2:000000000000:fsx-creds",
                Some(UNSUPPORTED_CREDENTIALS_PROVIDER_MESSAGE.to_string()),
            ),
            (
                "an IAM role's ARN",
                "arn:aws:iam::000000000000:role/fsx",
                Some(UNSUPPORTED_CREDENTIALS_PROVIDER_MESSAGE.to_string()),
            ),
            (
                "a provider spelled in another case",
                "arn:aws:SSM:us-west-2:000000000000:parameter/fsx/creds",
                Some(UNSUPPORTED_CREDENTIALS_PROVIDER_MESSAGE.to_string()),
            ),
            (
                "a value carrying the prefix and nothing an ARN needs",
                "arn:aws:ssm",
                Some(UNSUPPORTED_CREDENTIALS_PROVIDER_MESSAGE.to_string()),
            ),
        ];
        for (case, credentials_parameter, expected) in rows {
            let volumes = [fsx_volume("share", credentials_parameter)];
            let actual = fsx_credentials_parameter_violation(&volumes);
            assert_eq!(
                actual.as_deref(),
                expected.as_deref(),
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// RULE: the check is read on every volume of the list, and says nothing about a volume
    /// that configures no FSx for Windows File Server file system.
    #[test]
    fn every_volume_of_the_list_is_read() {
        let later = [
            host_volume("scratch"),
            fsx_volume("share", "arn:aws:ssm:us-west-2:000000000000:parameter/ok"),
            fsx_volume("other", "/fsx/creds"),
        ];
        let actual = fsx_credentials_parameter_violation(&later);
        assert_eq!(
            actual.as_deref(),
            Some(not_an_arn_message("/fsx/creds").as_str()),
            "case \"the LAST volume carries the offending value\": expected the parser's \
             refusal, got {actual:?}"
        );

        let none = [host_volume("scratch")];
        let actual = fsx_credentials_parameter_violation(&none);
        assert!(
            actual.is_none(),
            "case \"a volume configuring no FSx file system\": expected nothing to be \
             refused, got {actual:?}"
        );

        let first_wins = [
            fsx_volume("share", "arn:aws:sqs:us-west-2:000000000000:fsx-creds"),
            fsx_volume("other", "/fsx/creds"),
        ];
        let actual = fsx_credentials_parameter_violation(&first_wins);
        assert_eq!(
            actual.as_deref(),
            Some(UNSUPPORTED_CREDENTIALS_PROVIDER_MESSAGE),
            "case \"two offending volumes\": expected the FIRST one's refusal, got {actual:?}"
        );
    }
}
