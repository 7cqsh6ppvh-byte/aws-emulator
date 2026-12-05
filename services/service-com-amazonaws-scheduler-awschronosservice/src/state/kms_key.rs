// SPDX-License-Identifier: CC0-1.0

//! Resolving the customer managed key a write states, against KMS.
//!
//! `KmsKeyArn` is "the Amazon Resource Name (ARN) for the customer managed KMS key that
//! EventBridge Scheduler will use to encrypt and decrypt your data"
//! (`smithy_query(query="shape",shape="CreateScheduleInput",member="KmsKeyArn")`). That is a
//! REFERENCE to a resource of another service, and the member's `@length` and `@pattern` can
//! say only that a value is SHAPED like a key ARN — never that a key of that name is there.
//! EventBridge Scheduler has to reach the key to encrypt the schedule it is being asked to
//! store, so it resolves the reference as it takes it: a write stating a key this account and
//! Region hold none of is refused with the service's modelled `ValidationException` (HTTP
//! 400) and persists nothing, so a client never holds a schedule pointing at a key its
//! occurrences could never be encrypted under.
//!
//! The question — does this account and Region hold a key this identifier resolves to, and is
//! that key one this service could encrypt under — is KMS's, and it is asked through the ONE
//! reading of a caller-supplied key identifier every service in this tree shares
//! (`service_common::kms_key`): the AWS SDK driven over the emulator's own in-process
//! transport, so a key is resolved by the very handlers a client's own `DescribeKey` would
//! reach. Nothing it answers OTHER than a fact about the key refuses a write — an emulator
//! assembled without a KMS to ask, a fault, a key of another account — because a refusal has
//! to be grounded in what KMS said.
//!
//! ## What the key has to BE, not only that it is there
//!
//! EventBridge Scheduler encrypts the schedule's data under the key the write names, which it
//! does by having a data key generated under it, so the key has to be one KMS would perform
//! that operation with. Three facts KMS states about a key say it would not, and each is
//! refused as the write is taken rather than left to surface on an invocation — or never:
//!
//! * this account and Region hold no key the identifier resolves to;
//! * the key is an ASYMMETRIC key, whose material is a key pair performing public-key
//!   cryptography, so no data key is ever generated under it ([`asymmetric_kms_key_refusal`]);
//! * the key is in a `KeyState` that admits no cryptographic use at all — disabled, pending
//!   deletion, still being created — so the key exists but cannot be used, and the identical
//!   write is taken once its owner enables it.
//!
//! The kind of key is judged ahead of the state it is in, because the kind is what the key IS:
//! no state a caller could move an asymmetric key into would make it one this service can
//! encrypt under, while a key of the right kind in a state that admits no use is refused only
//! for as long as it stays in it.
//!
//! ## Only an identifier that could name a key is resolved at all
//!
//! This member's `@pattern` is WIDER than the identifiers AWS KMS issues: it admits any
//! `[0-9a-zA-Z-_]*` after `key/` or `alias/`, up to the member's own 2048 characters. A value
//! inside that expression but outside the forms KMS holds a key or an alias under names no
//! key KMS could ever have had (`service_common::kms_key::could_name_a_key`, the tree's one
//! reading of those forms), so there is no reference to resolve: such a value is accepted on
//! the member's modelled constraints alone, and what a client can rely on being refused for
//! it stays the modelled bound (a value past `@length` 2048 is refused at the request
//! boundary with that constraint's own sentence, whatever it spells). Nothing is refused on a
//! lookup whose answer could only ever have been "not found", which is the same rule the
//! lookup itself follows: a refusal has to be grounded in a fact about the key.
//!
//! Which values this service then accepts WITHOUT resolving them is its own reading, exactly
//! as the lookup's non-answers are: a service whose own member admits only the forms KMS
//! issues has nothing to ask first, and one that refuses on a value KMS holds nothing under
//! whatever its form keeps doing so.
//!
//! The same reference is resolved by the UPDATE as by the create, because both state the
//! schedule's whole configuration: an update stating a key that is not there is refused with
//! the same sentence and leaves the stored schedule — key included — exactly as the last
//! accepted write left it.

/// How EventBridge Scheduler words a refusal of a write whose customer managed key it
/// cannot reach.
///
/// FIXED text around ONE variable part: the key the request named, interpolated as the
/// request stated it, because that is the reference the client has to correct.
#[must_use]
pub fn kms_key_refusal(kms_key_arn: &str) -> String {
    format!(
        "Unable to access the KMS key {kms_key_arn}. Check that the key exists, and that the \
         IAM principal you use to call EventBridge Scheduler has permission to access the key, \
         then try again."
    )
}

/// How EventBridge Scheduler words a refusal of a write whose customer managed key is an
/// ASYMMETRIC KMS key — one whose material is a key pair, so no data key is ever generated
/// under it.
///
/// FIXED text around ONE variable part: the key the request named, interpolated as the request
/// stated it, because that is the reference the client has to correct.
#[must_use]
pub fn asymmetric_kms_key_refusal(kms_key_arn: &str) -> String {
    format!(
        "The KMS key {kms_key_arn} you provided is an asymmetric key. EventBridge Scheduler \
         requires symmetric keys to encrypt and decrypt data."
    )
}

/// How EventBridge Scheduler words a refusal of a write whose customer managed key KMS reports
/// in a key state that admits no cryptographic use.
///
/// Two variable parts, in the one sentence of this class: the key the request named,
/// interpolated as the request stated it, and the state KMS reported it in, stated as that
/// state's own words (`service_common::kms_key::key_state_prose`) — so a disabled key and one
/// whose deletion is scheduled are reported in the same sentence without a case for either.
#[must_use]
pub fn unusable_kms_key_refusal(kms_key_arn: &str, key_state: &str) -> String {
    format!(
        "The KMS key {kms_key_arn} you provided is {}. EventBridge Scheduler requires enabled \
         keys to encrypt and decrypt data.",
        ::service_common::kms_key::key_state_prose(key_state)
    )
}

/// Refuse a write whose `KmsKeyArn` names a key this service could not encrypt a schedule
/// under: one KMS answers this account and Region hold none of, one whose key material is a
/// key pair, and one in a key state that admits no cryptographic use (see the module docs).
///
/// `None` for a write that states no key at all, which asks for no customer managed key and so
/// has nothing to resolve, for a value that names no key KMS could hold, which has nothing to
/// resolve either, and for every answer that is about KMS rather than about the key.
///
/// `region` is the Region the request was signed for, which is where a key lives whose
/// identifier carries no Region of its own; a key named by an ARN is resolved in the Region
/// that ARN names.
///
/// A READ: it asks KMS about the key and judges the answer, and changes nothing anywhere.
pub async fn kms_key_violation(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    kms_key_arn: Option<&str>,
) -> Option<String> {
    let key_arn = kms_key_arn.filter(|arn| !arn.is_empty())?;
    if !::service_common::kms_key::could_name_a_key(key_arn) {
        return None;
    }
    match ::service_common::kms_key::described_key(ctx, region, key_arn).await {
        ::service_common::kms_key::KeyAnswer::Absent => Some(kms_key_refusal(key_arn)),
        ::service_common::kms_key::KeyAnswer::Described(described) => {
            if described.is_asymmetric() {
                return Some(asymmetric_kms_key_refusal(key_arn));
            }
            if let Some(state) = described.state_that_admits_no_use() {
                return Some(unusable_kms_key_refusal(key_arn, state));
            }
            // A key of any other kind no data key can be generated under — a MAC key, a key
            // whose usage is not encryption — is a key this service cannot reach to encrypt
            // the schedule with, which is what this sentence states.
            (!described.is_symmetric_encryption()).then(|| kms_key_refusal(key_arn))
        }
        ::service_common::kms_key::KeyAnswer::Unknown => None,
    }
}

#[cfg(test)]
mod tests {
    /// RULE: a `KmsKeyArn` is resolved against KMS only where it names a key or an alias
    /// that service could hold; a value this member's own `@pattern` admits but KMS issues
    /// no identifier of that form has nothing to resolve.
    ///
    /// The forms themselves are the shared reading's, tested over the whole class there;
    /// what is pinned here is that THIS member's values are read under it. The rows differ
    /// along which KIND of resource the ARN names (key, alias), the FORM of the identifier,
    /// and its SIZE — including the longest value the member admits at all.
    #[test]
    fn only_an_identifier_kms_issues_names_a_key_to_resolve() {
        let account = ::engine::emulator_account_id();
        let arn = |resource: &str| format!("arn:aws:kms:us-west-2:{account}:{resource}");
        // (case, the value the member carries, whether there is a key to resolve)
        let rows: Vec<(&str, String, bool)> = vec![
            (
                "a single-Region key id",
                arn("key/1234abcd-12ab-34cd-56ef-1234567890ab"),
                true,
            ),
            (
                "a multi-Region key id",
                arn("key/mrk-1234abcd12ab34cd56ef1234567890ab"),
                true,
            ),
            ("an alias name", arn("alias/finance"), true),
            ("a key id of a single word", arn("key/absent-key"), false),
            ("no key id at all", arn("key/"), false),
            (
                "a key id that is not hexadecimal",
                arn("key/zzzzzzzz-zzzz-zzzz-zzzz-zzzzzzzzzzzz"),
                false,
            ),
            // The member's own pattern admits any run of `[0-9a-zA-Z-_]` up to its 2048
            // characters, so the longest value it takes is still no key id.
            (
                "a key id padded to the member's whole length",
                {
                    let prefix = arn("key/");
                    format!("{prefix}{}", "a".repeat(MAX_KMS_KEY_ARN - prefix.len()))
                },
                false,
            ),
            (
                "an alias name longer than KMS holds an alias under",
                {
                    let prefix = arn("alias/");
                    format!("{prefix}{}", "a".repeat(MAX_KMS_KEY_ARN - prefix.len()))
                },
                false,
            ),
        ];

        for (case, identifier, expected) in rows {
            let resolvable = ::service_common::kms_key::could_name_a_key(&identifier);
            assert_eq!(
                resolvable, expected,
                "case {case:?}: expected a key to resolve={expected}, got {resolvable} for a \
                 value of {} characters",
                identifier.len()
            );
        }
    }

    /// The member's modelled maximum length (`KmsKeyArn`, `@length(min: 1, max: 2048)`),
    /// which is the widest value the rows above can be written to.
    const MAX_KMS_KEY_ARN: usize = 2048;
}
