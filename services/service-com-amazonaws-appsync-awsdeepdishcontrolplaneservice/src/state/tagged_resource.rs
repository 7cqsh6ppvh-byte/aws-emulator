// SPDX-License-Identifier: CC0-1.0

//! The `resourceArn` the tagging surface addresses a resource by: the ARN FORMS this
//! service issues for a resource that carries tags, and the refusal a value of no such
//! form takes.
//!
//! `TagResource`, `UntagResource` and `ListTagsForResource` share one route
//! (`/v1/tags/{resourceArn}`) whose label targets `ResourceArn`, a string `@length` 70..75
//! with `@pattern "^arn:aws:appsync:[A-Za-z0-9_/.-]{0,63}:\d{12}:apis/[0-9A-Za-z_-]{26}$"`
//! (`smithy_query(query="shape", shape="ResourceArn")`). That form describes an API's ARN
//! alone, yet a tag map is carried by every resource whose create takes `tags` — a
//! `GraphqlApi`, an `Api` and a `ChannelNamespace` (`tags` on each of those shapes) — and
//! a channel namespace's ARN is the one THIS SERVICE mints for it, the API's ARN followed
//! by the path a namespace is addressed under ([`super::channel_namespace_resource`]). An
//! ARN the service itself issued names a resource whose tags the surface holds, so it is
//! served rather than refused; what the member's own form cannot do is state the whole
//! surface, because a namespace's ARN is longer than its `@length` window admits.
//!
//! So the ACCEPTED set is the union of the forms this service publishes for a taggable
//! resource, each checked as its own expression:
//!
//! * [`API_ARN_PATTERN`] — the member's own modelled expression with the WIDTHS it fixes
//!   opened up, which admits the API ARNs this service issues and every ARN of that form a
//!   caller can address one by;
//! * [`CHANNEL_NAMESPACE_ARN_PATTERN`] — that same API ARN, then the namespace path and a
//!   name inside `Namespace`'s own modelled expression. The member's `@length` window
//!   bounds the API form alone and cannot bound this one, which is longer by the path and
//!   the name; what carries over is the API ARN it is built on.
//!
//! The WIDTHS the member declares — its `@length` 70..75 window, and the 26 characters its
//! expression fixes the api id at — are NOT read here: they are a client-side constraint
//! this service does not re-enforce on the tagging path. The recorded answer to an ARN of
//! this form whose length is off that window is the ABSENT RESOURCE
//! ([`super::RESOURCE_NOT_FOUND_MESSAGE`], HTTP 404), so a value of the form is resolved
//! as the address it is — an address this account holds no resource for names nothing,
//! whatever its size — while what is read is the ARN's own structure: its partition, the
//! vendor, a twelve-digit account, and a resource this service publishes a tag map for.
//!
//! A value of NEITHER form names no resource this service could address, which is a defect
//! of the request: it is refused with the surface's own sentence
//! ([`super::invalid_resource_arn_message`], which names the vendor it expected when the
//! value is an ARN of another one) under the one client error the tagging operations model,
//! `BadRequestException` (HTTP 400). A value of either form whose REGION is not the one the
//! request was addressed to is refused too — one endpoint serves one Region's resources, so
//! an ARN of another Region names nothing this endpoint could resolve — with the sentence
//! that names the Region it expected ([`expected_region_resource_arn_message`]). A value of
//! either form, in the Region addressed, that this account holds no resource for is a
//! different answer — the absent resource ([`super::RESOURCE_NOT_FOUND_MESSAGE`]) — decided
//! by the store rather than here.
//!
//! The check runs HERE rather than at the request boundary (`skip_validation` on
//! `resourceArn` in `src/ops/types/`, the same split [`super::api_name_refusal`] and
//! [`super::resource_name_refusal`] are there for): the boundary's walk enforces the
//! member's modelled expression as written, which would refuse an ARN AWS serves, and the
//! seam that words a boundary refusal is handed the broken clauses alone. The member of
//! ANOTHER shape that merely shares the name (`RdsDataApiConfig$resourceArn`, an RDS
//! cluster ARN) keeps the boundary's check: it is a different member with a pattern of its
//! own.

/// `ResourceArn`'s modelled `@length` window — the window the ARNs this service ISSUES
/// fall in, which is what a test builds an issued ARN on. It is not a bound the surface
/// reads: see the module docs.
pub const RESOURCE_ARN_MIN_LEN: usize = 70;
pub const RESOURCE_ARN_MAX_LEN: usize = 75;

/// How many characters an API's ARN carries BESIDE its Region label: everything the
/// modelled expression fixes the width of (`arn:aws:appsync:` and the two separators, a
/// twelve-digit account, `apis/` and a 26-character api id).
const API_ARN_FIXED_LEN: usize = 61;

/// The Region label widths an ARN this service ISSUES carries: an API ARN inside
/// [`RESOURCE_ARN_MIN_LEN`]..[`RESOURCE_ARN_MAX_LEN`] is one whose Region label is this
/// long, because every other field of the issued form is fixed-width.
pub const ARN_REGION_MIN_LEN: usize = RESOURCE_ARN_MIN_LEN - API_ARN_FIXED_LEN;
pub const ARN_REGION_MAX_LEN: usize = RESOURCE_ARN_MAX_LEN - API_ARN_FIXED_LEN;

/// The modelled `@pattern` of `ResourceArn` with the WIDTHS it fixes opened up: the Region
/// label keeps the class and the 0..63 bound the expression declares for it, and the api id
/// keeps the alphabet the expression declares with no fixed width — the two groups the
/// member's `@length` window and the expression's `{26}` would have sized (see the module
/// docs for why neither size is read here).
pub const API_ARN_PATTERN: &str =
    r"^arn:aws:appsync:[A-Za-z0-9_/.-]{0,63}:\d{12}:apis/[0-9A-Za-z_-]+$";

/// The form a CHANNEL NAMESPACE's ARN takes: the API's own ARN
/// ([`API_ARN_PATTERN`], with its closing anchor opened up) followed by the path this
/// service names a namespace of that API under, and a name inside the expression
/// `Namespace` declares (`^([A-Za-z0-9](?:[A-Za-z0-9\-]{0,48}[A-Za-z0-9])?)$`,
/// `smithy_query(query="shape", shape="Namespace")`).
///
/// It is the ARN this service MINTS for the resource
/// ([`super::channel_namespace_resource`]), which is what `ChannelNamespace$channelNamespaceArn`
/// answers and therefore what a client holds when it asks for that namespace's tags.
pub const CHANNEL_NAMESPACE_ARN_PATTERN: &str = r"^arn:aws:appsync:[A-Za-z0-9_/.-]{0,63}:\d{12}:apis/[0-9A-Za-z_-]+/channelNamespace/([A-Za-z0-9](?:[A-Za-z0-9\-]{0,48}[A-Za-z0-9])?)$";

/// [`API_ARN_PATTERN`] compiled, which is how it is EVALUATED: see
/// [`super::declared_pattern`] for the one reading of a `@pattern` a handler checks itself.
static API_ARN_REGEX: super::declared_pattern::CompiledPattern =
    ::std::sync::LazyLock::new(|| ::regex::Regex::new(API_ARN_PATTERN).ok());

/// [`CHANNEL_NAMESPACE_ARN_PATTERN`] compiled; see [`API_ARN_REGEX`].
static CHANNEL_NAMESPACE_ARN_REGEX: super::declared_pattern::CompiledPattern =
    ::std::sync::LazyLock::new(|| ::regex::Regex::new(CHANNEL_NAMESPACE_ARN_PATTERN).ok());

/// Whether `candidate` is an ARN of one of the forms this service issues for a resource
/// that carries tags.
pub fn is_tagged_resource_arn(candidate: &str) -> bool {
    super::declared_pattern::matches_declared_pattern(&API_ARN_REGEX, candidate)
        || super::declared_pattern::matches_declared_pattern(
            &CHANNEL_NAMESPACE_ARN_REGEX,
            candidate,
        )
}

/// Whether `candidate`'s REGION field names `region` — the Region the request was addressed
/// to.
///
/// The field is read through the tree's one parse of an ARN
/// ([`::service_common::arn::region_of`]), which answers a Region only for an ARN of this
/// vendor whose field is a Region LABEL; a field that is no label names no Region of this
/// service, so it is not this endpoint's Region either.
fn names_region(candidate: &str, region: &str) -> bool {
    ::service_common::arn::region_of(candidate, super::ARN_SERVICE) == Some(region)
}

/// The text `BadRequestException` (HTTP 400) carries for a tagging `resourceArn` that is not
/// one this endpoint serves, or `None` for one it does.
///
/// Two grounds, each with the sentence the surface states it in:
///
/// * a value of no form this service ISSUES for a taggable resource names nothing it could
///   address, and takes the sentence for a malformed ARN — which names the vendor it
///   expected when the value is an ARN of another one
///   ([`super::invalid_resource_arn_message`]);
/// * a value of one of those forms whose REGION is not the one the request was addressed to
///   names a resource of ANOTHER endpoint: one endpoint serves one Region's resources, so
///   the ARN cannot be resolved here, and the sentence names the Region this endpoint
///   expected ([`expected_region_resource_arn_message`]) — the one field of the ARN the
///   caller has to change.
///
/// Nothing of the submitted value is echoed either way. An ARN of a form this service issues,
/// in this Region, that this account holds no resource for is a different answer — the
/// absent resource ([`super::RESOURCE_NOT_FOUND_MESSAGE`]) — decided by the store.
pub fn tagged_resource_arn_refusal(candidate: &str, region: &str) -> Option<String> {
    if !is_tagged_resource_arn(candidate) {
        return Some(super::invalid_resource_arn_message(Some(candidate)));
    }
    (!names_region(candidate, region)).then(|| expected_region_resource_arn_message(region))
}

/// How the tagging surface states a `resourceArn` whose Region is not the one the request
/// was addressed to: the surface's own sentence for a refused ARN, followed by the Region it
/// expected.
///
/// The Region comes from the REQUEST's own context, which is the Region whose resources this
/// endpoint serves; the sibling that names a refused ARN's expected VENDOR is
/// [`::service_common::validation_message::expected_vendor`], the shared statement of that
/// half.
pub fn expected_region_resource_arn_message(region: &str) -> String {
    format!(
        "{}: expected region {region}",
        super::INVALID_RESOURCE_ARN_MESSAGE
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Region label of the length the ARNs this service issues carry.
    const REGION: &str = "us-west-2";
    const ACCOUNT: &str = "000000000000";
    const API_ID: &str = "abcdefghijklmnopqrstuvwxyz";

    /// RULE: every ARN of a form this surface addresses a resource by, in the Region the
    /// request was addressed to, is accepted — the forms this service ISSUES, and the same
    /// forms at a width the member's `@length` window and its expression's fixed id length
    /// do not admit, because those widths are not read here.
    ///
    /// Each row carries the Region its own ARN names as the Region the request was addressed
    /// to, which is the pairing a caller holding an ARN of this endpoint has.
    #[test]
    fn every_issued_form_is_accepted() {
        let longest_region = "r".repeat(ARN_REGION_MAX_LEN);
        let over_long_region = "r".repeat(ARN_REGION_MAX_LEN + 1);
        let shortest_region = "r".repeat(ARN_REGION_MIN_LEN);
        let under_long_region = "r".repeat(ARN_REGION_MIN_LEN - 1);
        for (case, region, candidate) in [
            (
                "an API's ARN",
                REGION,
                format!("arn:aws:appsync:{REGION}:{ACCOUNT}:apis/{API_ID}"),
            ),
            (
                "a channel namespace's ARN",
                REGION,
                format!("arn:aws:appsync:{REGION}:{ACCOUNT}:apis/{API_ID}/channelNamespace/default"),
            ),
            (
                "a namespace name of one character, the shortest the name admits",
                REGION,
                format!("arn:aws:appsync:{REGION}:{ACCOUNT}:apis/{API_ID}/channelNamespace/n"),
            ),
            (
                "a namespace name at the longest the name admits",
                REGION,
                format!(
                    "arn:aws:appsync:{REGION}:{ACCOUNT}:apis/{API_ID}/channelNamespace/{}",
                    "n".repeat(50)
                ),
            ),
            (
                "a namespace name carrying the hyphen its expression admits",
                REGION,
                format!("arn:aws:appsync:{REGION}:{ACCOUNT}:apis/{API_ID}/channelNamespace/a-1"),
            ),
            (
                "an API of another account in the Region addressed",
                REGION,
                format!("arn:aws:appsync:{REGION}:123456789012:apis/{API_ID}"),
            ),
            (
                "an API in another Region, addressed through that Region's endpoint",
                "eu-central-1",
                format!("arn:aws:appsync:eu-central-1:123456789012:apis/{API_ID}"),
            ),
            // The ARNs this service ISSUES sit inside the member's `@length` window; the
            // widths are not read, so a value of the form OUTSIDE that window is accepted
            // as the address it is and resolved by the store.
            (
                "an API ARN on the length of the ARNs this service issues",
                shortest_region.as_str(),
                format!("arn:aws:appsync:{shortest_region}:{ACCOUNT}:apis/{API_ID}"),
            ),
            (
                "an API ARN on the longest the issued form reaches",
                longest_region.as_str(),
                format!("arn:aws:appsync:{longest_region}:{ACCOUNT}:apis/{API_ID}"),
            ),
            (
                "an API ARN one character under the modelled minimum length",
                under_long_region.as_str(),
                format!("arn:aws:appsync:{under_long_region}:{ACCOUNT}:apis/{API_ID}"),
            ),
            (
                "an API ARN one character over the modelled maximum length",
                over_long_region.as_str(),
                format!("arn:aws:appsync:{over_long_region}:{ACCOUNT}:apis/{API_ID}"),
            ),
            (
                "an api id one character shorter than the issued one",
                REGION,
                format!("arn:aws:appsync:{REGION}:{ACCOUNT}:apis/{}", &API_ID[..25]),
            ),
            (
                "a namespace under an API ARN past the modelled maximum length",
                over_long_region.as_str(),
                format!(
                    "arn:aws:appsync:{over_long_region}:{ACCOUNT}:apis/{API_ID}/channelNamespace/default"
                ),
            ),
            (
                "a namespace under an API ARN on the modelled maximum length",
                longest_region.as_str(),
                format!(
                    "arn:aws:appsync:{longest_region}:{ACCOUNT}:apis/{API_ID}/channelNamespace/default"
                ),
            ),
        ] {
            let refusal = tagged_resource_arn_refusal(&candidate, region);
            assert!(
                refusal.is_none(),
                "case {case:?} ({candidate}): expected no refusal, got {refusal:?}"
            );
        }

        // The two rows named for the issued window really are ON the member's published
        // bounds, so what they accept is those lengths rather than some other width.
        for (case, length, region) in [
            ("the modelled minimum", RESOURCE_ARN_MIN_LEN, ARN_REGION_MIN_LEN),
            ("the modelled maximum", RESOURCE_ARN_MAX_LEN, ARN_REGION_MAX_LEN),
        ] {
            let arn = format!(
                "arn:aws:appsync:{}:{ACCOUNT}:apis/{API_ID}",
                "r".repeat(region)
            );
            assert_eq!(
                arn.chars().count(),
                length,
                "case {case:?}: expected a Region label of {region} characters to make an ARN \
                 of {length}, got {arn}"
            );
        }
    }

    /// RULE: a value of no form this surface addresses a resource by is refused — its
    /// structure broken rather than its size — and the sentence names the vendor it
    /// expected only where the value's vendor field is another one.
    #[test]
    fn a_value_of_no_issued_form_is_refused() {
        for (case, candidate, expected) in [
            (
                "an ARN of another vendor",
                "arn:aws:s3:::bucket".to_string(),
                "Invalid input resource arn: expected vendor appsync",
            ),
            (
                "an API id holding a character the id alphabet does not admit",
                format!("arn:aws:appsync:{REGION}:{ACCOUNT}:apis/{}!", &API_ID[..25]),
                "Invalid input resource arn",
            ),
            (
                "an API ARN with no api id at all",
                format!("arn:aws:appsync:{REGION}:{ACCOUNT}:apis/"),
                "Invalid input resource arn",
            ),
            (
                "another resource type",
                format!("arn:aws:appsync:{REGION}:{ACCOUNT}:apiz/{API_ID}"),
                "Invalid input resource arn",
            ),
            (
                "a namespace name one character past the longest admitted",
                format!(
                    "arn:aws:appsync:{REGION}:{ACCOUNT}:apis/{API_ID}/channelNamespace/{}",
                    "n".repeat(51)
                ),
                "Invalid input resource arn",
            ),
            (
                "a namespace path with no name",
                format!("arn:aws:appsync:{REGION}:{ACCOUNT}:apis/{API_ID}/channelNamespace/"),
                "Invalid input resource arn",
            ),
            (
                "a child path this service publishes no tag map for",
                format!("arn:aws:appsync:{REGION}:{ACCOUNT}:apis/{API_ID}/datasources/orders"),
                "Invalid input resource arn",
            ),
            (
                "an account that is not twelve digits",
                format!("arn:aws:appsync:{REGION}:00000000000a:apis/{API_ID}"),
                "Invalid input resource arn",
            ),
            ("no ARN at all", "not-an-arn".to_string(), "Invalid input resource arn"),
        ] {
            let refusal = tagged_resource_arn_refusal(&candidate, REGION);
            assert_eq!(
                refusal.as_deref(),
                Some(expected),
                "case {case:?} ({candidate}): expected {expected:?}, got {refusal:?}"
            );
        }
    }

    /// RULE: an ARN of a form this surface addresses a resource by, whose REGION is not the
    /// one the request was addressed to, is refused with the sentence that names the Region
    /// this endpoint expected.
    ///
    /// The rows differ along the RESOURCE the ARN names (an API, a channel namespace of
    /// one), the Region it names (another Region of the same partition, a longer label than
    /// the issued form carries, one that makes the ARN pass the member's `@length` ceiling)
    /// and the Region the request was addressed to.
    #[test]
    fn an_arn_of_another_region_names_the_region_expected() {
        // A Region label that makes the whole ARN one character longer than the member's
        // declared ceiling, so the row crosses the length window as well as the Region.
        let over_the_ceiling = "r".repeat(ARN_REGION_MAX_LEN + 1);
        for (case, addressed, candidate) in [
            (
                "an API of another Region",
                REGION,
                format!("arn:aws:appsync:eu-central-1:{ACCOUNT}:apis/{API_ID}"),
            ),
            (
                "a channel namespace of another Region",
                REGION,
                format!(
                    "arn:aws:appsync:ap-south-1:{ACCOUNT}:apis/{API_ID}/channelNamespace/default"
                ),
            ),
            (
                "an ARN one character past the member's ceiling, naming another Region",
                REGION,
                format!("arn:aws:appsync:{over_the_ceiling}:{ACCOUNT}:apis/{API_ID}"),
            ),
            (
                "the Region addressed read from the request rather than fixed",
                "eu-west-1",
                format!("arn:aws:appsync:{REGION}:{ACCOUNT}:apis/{API_ID}"),
            ),
        ] {
            let refusal = tagged_resource_arn_refusal(&candidate, addressed);
            let expected = format!("Invalid input resource arn: expected region {addressed}");
            assert_eq!(
                refusal.as_deref(),
                Some(expected.as_str()),
                "case {case:?} ({candidate}): expected {expected:?}, got {refusal:?}"
            );
            let stated = refusal.unwrap_or_default();
            assert!(
                !stated.contains(&candidate),
                "case {case:?}: expected nothing of the submitted ARN quoted, got {stated:?}"
            );
        }
    }
}
