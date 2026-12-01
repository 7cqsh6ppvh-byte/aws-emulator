// SPDX-License-Identifier: CC0-1.0

//! The ONE reading of a KMS key identifier this service's configurations carry: which store
//! holds the key, and which Region it lives in.
//!
//! Several of this service's members name a customer managed key — the key an event source
//! mapping's filter criteria are sealed under ([`super::filter_criteria_key`]), the key a
//! durable execution's payload data is encrypted under ([`super::durable_config_key`]) — and
//! each has to resolve the identifier before it can ask anything about the key. That
//! resolution is the same in every case, so it lives here once: two copies of it would drift
//! in which Region they look in and in what they say when there is nothing to look in.
//!
//! What is NOT here is the question each caller then asks of the key it resolved: what the
//! key IS, what its policy admits, what state it is in. Those differ per member, and each
//! stays with the member that asks it.

use ::service_com_amazonaws_kms_trentservice::state as kms_store;

/// The key store of this engine, or `None` for an emulator assembled with no key service
/// beside this one — which establishes nothing about any key, so every caller lets its
/// configuration through.
///
/// `attempted` names what this service was about to ask the key service, for the
/// operator-visible line a lookup nothing can answer leaves behind: without it, an emulator
/// with no key service would be indistinguishable from one whose key service answered.
#[must_use]
pub fn mounted_key_store<Eng: Send + Sync + 'static>(
    engine: &Eng,
    attempted: &'static str,
) -> Option<::engine::ServiceState<kms_store::ComAmazonawsKmsTrentserviceState>> {
    let store = kms_store::service_state(engine);
    if store.is_none() {
        ::tracing::warn!(
            attempted,
            "no KMS service is mounted beside Lambda, so nothing is established about the key"
        );
    }
    store
}

/// The Region the key `key_arn` lives in.
///
/// A key named by an ARN lives in the Region THAT ARN names, because that is the endpoint
/// holding it; the Region the call was signed for is where anything else would live. The
/// value is read as a Region LABEL first, so caller-supplied text cannot name something else.
#[must_use]
pub fn key_region<'a>(request_region: &'a str, key_arn: &'a str) -> &'a str {
    ::service_common::arn::parse(key_arn)
        .and_then(|arn| ::service_common::arn::region_label(arn.region))
        .unwrap_or(request_region)
}

/// The key a `KMSKeyArn` member NAMES, or `None` when it names none.
///
/// `KMSKeyArn`'s own pattern admits the empty string beside a key ARN
/// (`smithy_query(query="operation",operation="CreateFunction")` reports
/// `^(arn:(aws[a-zA-Z-]*)?:[a-z0-9-.]+:.*)|()$`), and a configuration holding it is one
/// encrypted under no customer managed key: there is nothing to ask the key service about,
/// and nothing it could answer. One reading for every member and every entry point, so no two
/// of them judge the same stored value differently.
#[must_use]
pub fn named_key(kms_key_arn: Option<&str>) -> Option<&str> {
    kms_key_arn.filter(|key_arn| !key_arn.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: an identifier that carries a Region of its own is resolved in it, and every other
    /// form in the Region the call was signed for. The rows differ along the form the
    /// identifier takes and along what its Region field holds.
    #[test]
    fn a_key_is_looked_for_where_its_own_name_says_it_lives() {
        let request_region = "us-east-1";
        // One row per form the key members of this service admit, plus the forms whose Region
        // field is not a Region label at all (source: `service_common::arn::region_label`, the
        // tree's one reading of such a label).
        let rows = [
            (
                "an ARN naming another Region",
                "arn:aws:kms:eu-west-1:000000000000:key/3f2b",
                "eu-west-1",
            ),
            (
                "an ARN naming this Region",
                "arn:aws:kms:us-east-1:000000000000:key/3f2b",
                "us-east-1",
            ),
            (
                "an alias ARN of another Region",
                "arn:aws:kms:ap-south-1:000000000000:alias/payloads",
                "ap-south-1",
            ),
            ("a bare key id, which carries no Region", "3f2b", "us-east-1"),
            ("an alias name", "alias/payloads", "us-east-1"),
            (
                "an ARN whose Region field is no Region label",
                "arn:aws:kms:../../etc:000000000000:key/3f2b",
                "us-east-1",
            ),
            (
                "an ARN with an empty Region field",
                "arn:aws:kms::000000000000:key/3f2b",
                "us-east-1",
            ),
        ];
        for (case, key_arn, expected) in rows {
            let region = key_region(request_region, key_arn);
            assert_eq!(
                region, expected,
                "case {case:?}: expected the key to be looked for in {expected:?}, got \
                 {region:?}"
            );
        }
    }
}
