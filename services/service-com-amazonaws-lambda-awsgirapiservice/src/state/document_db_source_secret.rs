// SPDX-License-Identifier: CC0-1.0

//! Whether the SECRET an Amazon DocumentDB event source mapping authenticates to its cluster
//! with is one Lambda could really read.
//!
//! A mapping onto an Amazon DocumentDB change stream does not reach its cluster with an AWS
//! API call: it opens a database connection and authenticates as a database user, and the
//! credentials of that user are the ones the `BASIC_AUTH` entry of
//! `SourceAccessConfigurations` names — "`BASIC_AUTH` – (Amazon MQ) The Secrets Manager secret
//! that stores your broker credentials", the same entry a DocumentDB source carries its
//! cluster credentials in, whose `URI` is "the value for your chosen configuration in `Type`"
//! (`arn:aws:secretsmanager:…:secret:…`). So Lambda has to READ that secret to stand the
//! mapping up at all, and it reads it with `secretsmanager:GetSecretValue` as the invoked
//! function's EXECUTION ROLE — exactly as it reads every other event source as that role
//! ([`super::event_source_authorization`]).
//!
//! The call that WIRES the pair together therefore settles the read, before anything is
//! persisted, in the order the read itself happens:
//!
//! 1. the role has to be ALLOWED to make it — a role the policies in force on it do not let
//!    read the named secret could never authenticate to the cluster
//!    ([`SECRET_ACCESS_DENIED_MESSAGE`]);
//! 2. the secret has to EXIST — the service that owns secrets answers a read of a secret it
//!    does not hold with its own not-found, which Lambda reports as the answer it got
//!    ([`SECRET_ABSENT_MESSAGE`]).
//!
//! Both are the modelled `InvalidParameterValueException` of the calling operation, and
//! neither leaves a mapping behind: a caller learns that its role is short of a grant, or that
//! the secret ARN it sent names nothing, from the refusal instead of from a mapping whose
//! poller could never connect.
//!
//! Nothing is refused on evidence this emulator does not have, on the same reading as the
//! gates beside it: an engine carrying no IAM store, a role ARN that store holds no role for
//! (it may belong to another account), a role carrying a grant this emulator cannot read, an
//! engine carrying no Secrets Manager store, and a request that names no `BASIC_AUTH` secret at
//! all each refuse nothing.
//!
//! A READ of the request and of those two stores: it decides, and changes nothing.

use crate::ops::types::SourceAccessConfiguration;

/// The `SourceAccessConfiguration$Type` that names a Secrets Manager secret holding the
/// credentials of the source, from the model's `SourceAccessType` enum: "`BASIC_AUTH` – (Amazon
/// MQ) The Secrets Manager secret that stores your broker credentials".
pub const BASIC_AUTH_SOURCE_ACCESS_TYPE: &str = "BASIC_AUTH";

/// The Secrets Manager action a read of a secret's value is: `GetSecretValue`, under that
/// service's own IAM namespace. It is what the refusal below names, and what the decision is
/// taken on.
const GET_SECRET_VALUE_ACTION: &str = "secretsmanager:GetSecretValue";

/// The sentence a mapping whose execution role may not read the named secret is refused with.
///
/// Entirely FIXED text: it names neither the role nor the secret, and it states the grant a
/// reader of such a secret is written, which is what a caller has to add.
pub const SECRET_ACCESS_DENIED_MESSAGE: &str =
    "Cannot access secret manager, please ensure the role can perform the \
     'secretsmanager:GetSecretValue' action on your cluster in IAM.";

/// The sentence a mapping whose named secret does not exist is refused with.
///
/// Entirely FIXED text as well, and it PROPAGATES rather than restates: what refused the
/// mapping is the answer the service that owns secrets gave the read, so the sentence names
/// that service and the error class it answered with.
pub const SECRET_ABSENT_MESSAGE: &str = "Lambda received ResourceNotFoundException from Secrets Manager.";

/// The secret the `BASIC_AUTH` entry of `configurations` names, and `None` for a request that
/// states no such entry — or one whose `URI` carries nothing.
///
/// The FIRST such entry: the list is "an array of the authentication protocol, VPC components,
/// or virtual host to secure and define your event source", and the credentials of the source
/// are one of them, so a request repeating the type is read for the one that would be used.
#[must_use]
pub fn basic_auth_secret(configurations: Option<&[SourceAccessConfiguration]>) -> Option<&str> {
    configurations?
        .iter()
        .filter(|configuration| {
            configuration.r#type.as_deref() == Some(BASIC_AUTH_SOURCE_ACCESS_TYPE)
        })
        .find_map(|configuration| configuration.uri.as_deref())
        .filter(|uri| !uri.is_empty())
}

/// Why the secret an Amazon DocumentDB mapping would authenticate with cannot be READ here —
/// and `None` when it can be, when the source is of any other kind, and in every case that
/// shows nothing (see the module docs).
///
/// `vendor` is the ARN vendor field of the event source the mapping polls, as
/// [`super::event_source_vendor`] reads one; `role_arn` the execution role of the function
/// version the mapping invokes, which is who the read is made as; `region` the Region the call
/// was made in, which is the namespace the secret is resolved in — a secret belongs to one
/// Region, and an ARN of another Region names nothing here.
///
/// The two stores are read one after the other and never held at the same time, and the
/// decision about the role is IAM's own reading of the documents in force on it
/// ([`super::event_source_authorization::withholds_call`]).
#[must_use]
pub fn document_db_secret_refusal<Eng: Send + Sync + 'static>(
    engine: &Eng,
    region: &str,
    role_arn: &str,
    vendor: Option<&str>,
    configurations: Option<&[SourceAccessConfiguration]>,
) -> Option<&'static str> {
    if vendor != Some(super::EVENT_SOURCE_VENDOR_DOCUMENT_DB) {
        return None;
    }
    let secret = basic_auth_secret(configurations)?;
    // Whether the ROLE may make the read, decided before the read itself: a role that may not
    // perform it never reaches the service that holds the secret, so a caller short of the
    // grant is told about the grant rather than about the secret.
    let withheld = super::event_source_authorization::iam_state(engine)
        .and_then(|iam| {
            super::event_source_authorization::withholds_call(
                &iam.lock(),
                role_arn,
                GET_SECRET_VALUE_ACTION,
                secret,
            )
        })
        .unwrap_or(false);
    if withheld {
        return Some(SECRET_ACCESS_DENIED_MESSAGE);
    }
    // And then the read itself: the secret is looked for in the store of the service that OWNS
    // secrets, over the shared engine — the same way a mapping's Amazon MQ broker is
    // ([`super::absent_event_source_message`]) — so a secret exists here exactly when that
    // service answers for it, with whatever its own clock has already made due materialised
    // first (a secret whose deletion is already owed is one that service no longer holds).
    let secrets = ::service_com_amazonaws_secretsmanager_secretsmanager::state::service_state(
        engine,
    )?;
    let mut secrets = secrets.lock();
    let now = ::std::time::SystemTime::now();
    (!secrets.holds_addressed(region, secret, now)).then_some(SECRET_ABSENT_MESSAGE)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `SourceAccessConfiguration` as a request states one.
    fn configuration(kind: &str, uri: &str) -> SourceAccessConfiguration {
        SourceAccessConfiguration {
            r#type: Some(kind.to_string()),
            uri: Some(uri.to_string()),
        }
    }

    /// RULE: the secret a mapping authenticates with is the one the `BASIC_AUTH` entry of
    /// `SourceAccessConfigurations` names, and no other entry of that list names one.
    ///
    /// The rows differ along what the rule generalises over: whether the list states the type
    /// at all, WHERE in the list it is, which other types stand beside it, a repeated entry,
    /// and the two ways an entry names no secret (an absent and an empty `URI`).
    #[test]
    fn only_the_basic_auth_entry_names_the_secret_a_mapping_reads() {
        const FIRST: &str = "arn:aws:secretsmanager:us-east-1:000000000000:secret:docdb-AbCdEf";
        const SECOND: &str = "arn:aws:secretsmanager:us-east-1:000000000000:secret:other-AbCdEf";
        // (case, the configurations the request states, the secret they name)
        let rows: [(&str, Vec<SourceAccessConfiguration>, Option<&str>); 8] = [
            ("no configurations at all", Vec::new(), None),
            (
                "the one entry, naming the secret",
                vec![configuration(BASIC_AUTH_SOURCE_ACCESS_TYPE, FIRST)],
                Some(FIRST),
            ),
            (
                "the entry second, behind a virtual host",
                vec![
                    configuration("VIRTUAL_HOST", "orders"),
                    configuration(BASIC_AUTH_SOURCE_ACCESS_TYPE, FIRST),
                ],
                Some(FIRST),
            ),
            (
                "entries that name no secret of this kind",
                vec![
                    configuration("VPC_SUBNET", "subnet-0123456789abcdef0"),
                    configuration("VPC_SECURITY_GROUP", "sg-0123456789abcdef0"),
                ],
                None,
            ),
            (
                "another secret-bearing type, which is not this one",
                vec![configuration("SASL_SCRAM_512_AUTH", FIRST)],
                None,
            ),
            (
                "the type twice: the one that would be used",
                vec![
                    configuration(BASIC_AUTH_SOURCE_ACCESS_TYPE, FIRST),
                    configuration(BASIC_AUTH_SOURCE_ACCESS_TYPE, SECOND),
                ],
                Some(FIRST),
            ),
            (
                "the entry with no URI at all",
                vec![SourceAccessConfiguration {
                    r#type: Some(BASIC_AUTH_SOURCE_ACCESS_TYPE.to_string()),
                    uri: None,
                }],
                None,
            ),
            (
                "the entry with an empty URI",
                vec![configuration(BASIC_AUTH_SOURCE_ACCESS_TYPE, "")],
                None,
            ),
        ];
        for (case, configurations, expected) in rows {
            let actual = basic_auth_secret(Some(&configurations));
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }
}
