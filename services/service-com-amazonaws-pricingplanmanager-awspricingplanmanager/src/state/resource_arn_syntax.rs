// SPDX-License-Identifier: CC0-1.0

//! Whether the entries of a `resourceArns` member are WRITTEN as the resources they claim
//! to name.
//!
//! `resourceArns` is "the ARNs of the resources to include in the subscription" and names
//! "one or more supported resources"
//! (`smithy_query(query="doc",shape="CreateSubscriptionInput",member="resourceArns")`).
//! The member targets `ResourceArns`, `@length(min: 1, max: 10)` of plain strings with no
//! `@pattern` (`smithy_query(query="shape",shape="ResourceArns")`), so what makes an entry
//! one of those ARNs is the ARN grammar itself — read through the workspace's one parse
//! ([`service_common::arn`]) — together with the form the service that OWNS the named
//! resource type writes that type's ids in. An entry outside that form names no resource
//! any plan could cover (a typo, a half-rendered template variable, an id of another kind),
//! so it is a malformed INPUT rather than a resource that happens to be absent: it is
//! refused ahead of every lookup and every write, with the modelled business-rule error
//! (`ValidationException`, HTTP 400, "The request failed a business rule validation") and
//! [`invalid_resource_arn`]'s sentence — exactly as a malformed subscription ARN is refused
//! on the operations that take one ([`super::invalid_subscription_arn`]). Recorded
//! behaviour; the refusal creates and changes nothing.
//!
//! Only the FORM is read here, never whether the named resource exists or whether the plan
//! covers it: both of those are answers the owning service holds, and they are
//! [`super::resource_eligibility`]'s question. So the two gates stack — a request has to be
//! written as ARNs at all before it is worth asking CloudFront about one of them.
//!
//! WHICH forms are known is kept to the resource kinds this service's plans cover, and each
//! is held only to what its owner fixes:
//!
//! * a resource whose id the owning service MINTS as an opaque token writes that token in
//!   uppercase alphanumerics — a CloudFront distribution
//!   (`arn:aws:cloudfront::<account>:distribution/E1A2B3C4D5E6F7`) and a Route 53 hosted
//!   zone (`arn:aws:route53:::hostedzone/Z1D633PJN98FT9`) — so a lower-case or punctuated
//!   id was never one of them ([`is_minted_token`]);
//! * a resource the CALLER names carries that name in its ARN — a CloudFront KeyValueStore
//!   — so it is held only to naming something at all;
//! * a WAF web ACL is written as its namespace, the kind, the caller's name and the id WAF
//!   minted (`arn:aws:wafv2:<region>:<account>:<global|regional>/webacl/<name>/<id>`), so
//!   the structure is the form ([`is_web_acl_resource`]).
//!
//! A resource kind this service knows no form for establishes nothing and refuses nothing,
//! the same way the eligibility gate refuses nothing about a vendor whose state it cannot
//! ask: a well-formed ARN of another service's resource is admitted here and weighed by the
//! plan rules instead.

use super::resource_eligibility::{
    CLOUDFRONT_VENDOR, DISTRIBUTION_RESOURCE_TYPE, KEY_VALUE_STORE_RESOURCE_TYPE, WAFV2_VENDOR,
    WEB_ACL_SEGMENT,
};
use crate::ops::types::ValidationException;

/// The ARN vendor of a Route 53 hosted zone, and the resource type it is written under:
/// `arn:aws:route53:::hostedzone/<id>`.
const ROUTE_53_VENDOR: &str = "route53";
const HOSTED_ZONE_RESOURCE_TYPE: &str = "hostedzone";

/// The kind a web ACL's resource field names, after its namespace.
const WEB_ACL_TYPE: &str = "webacl";

/// The namespaces a WAF web ACL is written in — "the `scope` of the web ACL", global for
/// CloudFront and regional for everything else — which is what opens its resource field.
const WEB_ACL_SCOPES: [&str; 2] = ["global", "regional"];

/// How every operation that takes `resourceArns` refuses an entry that is not written as a
/// resource ARN ([`is_resource_arn`]): the modelled `ValidationException` (HTTP 400),
/// naming the offending entry as the request carried it.
///
/// The rejected value travels in the message; `resourceId` is "the identifier of the
/// resource that failed validation", and a value that names no resource identifies none —
/// the same split a malformed subscription ARN is refused under
/// ([`super::invalid_subscription_arn`]).
pub fn invalid_resource_arn(resource_arn: &str) -> ValidationException {
    ValidationException {
        message: format!("Invalid resource ARN: {resource_arn}"),
        resource_id: None,
    }
}

/// The first entry of `resource_arns` that is not written as a resource ARN, or `None`
/// when every entry is.
///
/// The FIRST, in the order the request named them, because that is the entry the refusal
/// states: the caller fixes its list from the top.
pub fn malformed_resource_arn(resource_arns: &[String]) -> Option<&str> {
    resource_arns
        .iter()
        .map(String::as_str)
        .find(|entry| !is_resource_arn(entry))
}

/// Whether `value` is written as the ARN of a resource a subscription could cover.
///
/// Two things have to hold: `value` is a well-formed ARN at all — the six fields, a
/// non-empty partition, vendor and resource ([`service_common::arn::parse`]) — and, when
/// its vendor and resource type name a kind whose id form its owner fixes, the id is
/// written in that form. See the module header for the forms and for why an unknown kind is
/// admitted.
pub fn is_resource_arn(value: &str) -> bool {
    let Some(arn) = ::service_common::arn::parse(value) else {
        return false;
    };
    let id_of = |resource_type: &str| {
        ::service_common::arn::resource_id_of_type(value, resource_type).unwrap_or_default()
    };
    match (arn.vendor, arn.resource_type()) {
        (CLOUDFRONT_VENDOR, DISTRIBUTION_RESOURCE_TYPE) => {
            is_minted_token(id_of(DISTRIBUTION_RESOURCE_TYPE))
        }
        (ROUTE_53_VENDOR, HOSTED_ZONE_RESOURCE_TYPE) => {
            is_minted_token(id_of(HOSTED_ZONE_RESOURCE_TYPE))
        }
        // The caller's own name travels in the ARN, so there is no alphabet to hold it to;
        // an ARN naming no store at all still names nothing.
        (CLOUDFRONT_VENDOR, KEY_VALUE_STORE_RESOURCE_TYPE) => {
            !id_of(KEY_VALUE_STORE_RESOURCE_TYPE).is_empty()
        }
        // A web ACL is the one kind whose resource field carries more than a type and an
        // id, so its form is that structure. Another WAF resource — an IP set, a rule
        // group — is not a web ACL and is left to the plan rules.
        (WAFV2_VENDOR, _) if arn.resource.contains(WEB_ACL_SEGMENT) => {
            is_web_acl_resource(arn.resource)
        }
        _ => true,
    }
}

/// Whether `id` is written as a token the owning service minted: a non-empty run of the
/// uppercase alphanumerics AWS writes a CloudFront distribution id and a Route 53 hosted
/// zone id in.
///
/// Only the ALPHABET, never a width: how many characters one of those ids carries is the
/// owning service's own business and has changed over time, while the alphabet is what
/// every id of the kind is written in — so a value carrying lower case, a hyphen or any
/// other punctuation was never such an id, and a value inside the alphabet is one this
/// service has no reason to refuse.
fn is_minted_token(id: &str) -> bool {
    !id.is_empty()
        && id
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
}

/// Whether `resource` is a WAF web ACL's resource field:
/// `<global|regional>/webacl/<name>/<id>`, each segment naming something, and nothing after
/// the id.
///
/// Read segment by segment rather than over a collected list, so what is held in hand never
/// grows with the text a caller sent.
fn is_web_acl_resource(resource: &str) -> bool {
    let mut segments = resource.split('/');
    let (Some(scope), Some(kind), Some(name), Some(id), None) = (
        segments.next(),
        segments.next(),
        segments.next(),
        segments.next(),
        segments.next(),
    ) else {
        return false;
    };
    WEB_ACL_SCOPES.contains(&scope) && kind == WEB_ACL_TYPE && !name.is_empty() && !id.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: an entry of `resourceArns` is written as a resource ARN when it is an ARN at
    /// all and its id is written in the form the owning service writes that resource type's
    /// ids in. The rows differ along the vendor, the resource type, the id's alphabet, the
    /// partition, the separator between type and id, the number of segments, and what is
    /// missing — and the forms themselves come from the ARN each owning service mints
    /// (`arn:aws:cloudfront::<account>:distribution/<id>`,
    /// `arn:aws:cloudfront::<account>:key-value-store/<id>`,
    /// `arn:aws:route53:::hostedzone/<id>`,
    /// `arn:aws:wafv2:<region>:<account>:<global|regional>/webacl/<name>/<id>`).
    #[test]
    fn an_entry_is_a_resource_arn_only_in_the_form_its_owner_writes() {
        // (case, the entry, whether it is written as a resource ARN)
        let rows: &[(&str, &str, bool)] = &[
            (
                "a distribution, as CloudFront mints one",
                "arn:aws:cloudfront::000000000000:distribution/E1A2B3C4D5E6F7",
                true,
            ),
            (
                "a distribution of another partition",
                "arn:aws-cn:cloudfront::000000000000:distribution/E2EXAMPLE2EXAMPLE",
                true,
            ),
            (
                "a distribution written with the colon separator",
                "arn:aws:cloudfront::000000000000:distribution:E3EXAMPLE3EXAMPLE",
                true,
            ),
            (
                "a distribution id carrying lower case and hyphens",
                "arn:aws:cloudfront::000000000000:distribution/my-test-distribution-1",
                false,
            ),
            (
                "a distribution id that is a UUID",
                "arn:aws:cloudfront::000000000000:distribution/\
                 11111111-2222-3333-4444-555555555555",
                false,
            ),
            (
                "a distribution ARN naming no id",
                "arn:aws:cloudfront::000000000000:distribution/",
                false,
            ),
            (
                "a hosted zone, as Route 53 mints one",
                "arn:aws:route53:::hostedzone/Z1D633PJN98FT9",
                true,
            ),
            (
                "a hosted zone id carrying lower case",
                "arn:aws:route53:::hostedzone/zone-for-example-com",
                false,
            ),
            (
                "a KeyValueStore named by its caller",
                "arn:aws:cloudfront::000000000000:key-value-store/kvs-1",
                true,
            ),
            (
                "a KeyValueStore whose id is the one CloudFront mints",
                "arn:aws:cloudfront::000000000000:key-value-store/\
                 11111111-2222-3333-4444-555555555555",
                true,
            ),
            (
                "a KeyValueStore ARN naming no store",
                "arn:aws:cloudfront::000000000000:key-value-store/",
                false,
            ),
            (
                "a global web ACL",
                "arn:aws:wafv2:us-east-1:000000000000:global/webacl/acl/\
                 11111111-2222-3333-4444-555555555555",
                true,
            ),
            (
                "a regional web ACL",
                "arn:aws:wafv2:eu-west-1:000000000000:regional/webacl/acl/\
                 11111111-2222-3333-4444-555555555555",
                true,
            ),
            (
                "a web ACL carrying no id after its name",
                "arn:aws:wafv2:us-east-1:000000000000:global/webacl/acl",
                false,
            ),
            (
                "a web ACL carrying no name",
                "arn:aws:wafv2:us-east-1:000000000000:global/webacl//\
                 11111111-2222-3333-4444-555555555555",
                false,
            ),
            (
                "a web ACL in a namespace WAF does not write",
                "arn:aws:wafv2:us-east-1:000000000000:worldwide/webacl/acl/\
                 11111111-2222-3333-4444-555555555555",
                false,
            ),
            (
                "another WAF resource, whose form this service fixes nothing about",
                "arn:aws:wafv2:us-east-1:000000000000:global/ipset/set/\
                 11111111-2222-3333-4444-555555555555",
                true,
            ),
            (
                "a resource of a service whose id form this one knows nothing about",
                "arn:aws:s3:::example-bucket",
                true,
            ),
            ("not an ARN at all", "distribution/E1A2B3C4D5E6F7", false),
            ("the empty string", "", false),
            (
                "an ARN missing its resource field",
                "arn:aws:cloudfront::000000000000:",
                false,
            ),
            (
                "an ARN missing a field",
                "arn:aws:cloudfront:000000000000:distribution/E1A2B3C4D5E6F7",
                false,
            ),
        ];

        for (case, entry, expected) in rows {
            let actual = is_resource_arn(entry);
            assert_eq!(
                actual, *expected,
                "case {case:?}: expected is_resource_arn == {expected}, got {actual} \
                 for {entry:?}"
            );
        }
    }

    /// RULE: the first entry the request named that is not written as a resource ARN is
    /// the one reported, and a list of well-formed entries reports none.
    #[test]
    fn the_first_malformed_entry_is_the_one_reported() {
        let well_formed = "arn:aws:cloudfront::000000000000:distribution/E1A2B3C4D5E6F7";
        let web_acl = "arn:aws:wafv2:us-east-1:000000000000:global/webacl/acl/\
                       11111111-2222-3333-4444-555555555555";
        let first_bad = "arn:aws:cloudfront::000000000000:distribution/not-a-distribution-id";
        let second_bad = "arn:aws:route53:::hostedzone/not-a-zone-id";

        // (case, the entries, the entry reported)
        let rows: &[(&str, &[&str], Option<&str>)] = &[
            ("every entry well formed", &[well_formed, web_acl], None),
            ("the only entry malformed", &[first_bad], Some(first_bad)),
            (
                "a malformed entry behind a well-formed one",
                &[well_formed, first_bad],
                Some(first_bad),
            ),
            (
                "two malformed entries",
                &[web_acl, first_bad, second_bad],
                Some(first_bad),
            ),
            (
                "a malformed entry ahead of a well-formed one",
                &[second_bad, well_formed],
                Some(second_bad),
            ),
            ("no entries at all", &[], None),
        ];

        for (case, entries, expected) in rows {
            let owned: Vec<String> = entries.iter().map(|entry| (*entry).to_string()).collect();
            let actual = malformed_resource_arn(&owned);
            assert_eq!(
                actual, *expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// RULE: the refusal states the fixed sentence with the offending entry copied from the
    /// request, and identifies no resource.
    #[test]
    fn the_refusal_names_the_entry_the_request_carried() {
        for entry in [
            "arn:aws:cloudfront::000000000000:distribution/not-a-distribution-id",
            "arn:aws:route53:::hostedzone/zone-for-example-com",
            "not-an-arn",
        ] {
            let refusal = invalid_resource_arn(entry);
            assert_eq!(
                refusal.message,
                format!("Invalid resource ARN: {entry}"),
                "case {entry:?}: got {:?}",
                refusal.message
            );
            assert_eq!(
                refusal.resource_id, None,
                "case {entry:?}: a value that names no resource identifies none, got {:?}",
                refusal.resource_id
            );
        }
    }
}
