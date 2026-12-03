// SPDX-License-Identifier: CC0-1.0

//! The byte bounds the key prefixes of an id-addressed bucket sub-resource configuration are
//! judged against, and the refusals a document naming a longer one is answered with.
//!
//! A bucket sub-resource configuration states prefixes of two kinds, and each has its own
//! bound:
//!
//! * an OBJECT-FILTER prefix — `IntelligentTieringFilter$Prefix`, `AnalyticsFilter$Prefix`,
//!   `MetricsFilter$Prefix`, `InventoryFilter$Prefix` and the same predicate inside each
//!   family's `And` conjunction — which names "an object key name prefix that identifies the
//!   subset of objects to which the rule applies", bounded by
//!   [`MAX_CONFIGURATION_FILTER_PREFIX_BYTES`];
//! * an EXPORT-DESTINATION prefix — the `Prefix` of the `S3BucketDestination` an analytics
//!   export or an S3 Inventory report is published under — bounded by
//!   [`MAX_DESTINATION_PREFIX_BYTES`].
//!
//! Both are counted in ENCODED BYTES, not characters, so a prefix spelled in multi-byte
//! characters reaches its bound in fewer of them. Every one of the members targets the
//! model's unconstrained `Prefix` string
//! (`smithy_query(query="shape",shape="Prefix")` reports a plain string), so nothing refuses
//! a longer one before a handler does — and the bound is read here, once, so the four
//! families cannot drift apart on which prefixes they record.
//!
//! WHICH refusal a write naming a longer prefix answers is each family's own, exactly as the
//! families already differ on an id outside the id rule
//! ([`super::configuration_id_fault`]): the analytics and S3 Intelligent-Tiering families
//! report a filter prefix against the PREDICATE ([`super::INVALID_PREFIX_CODE`]), the S3
//! Inventory family names that predicate in a code of its own
//! ([`INVALID_FILTER_PREFIX_CODE`]) — both with [`over_long_filter_prefix_message`] — the
//! metrics family reports its document members as the document failing to validate against
//! the published schema ([`super::MALFORMED_XML_CODE`]), and a destination prefix is
//! reported against the destination element the sentence names
//! ([`INVALID_S3_DESTINATION_BUCKET_PREFIX_CODE`]).

use super::*;

/// The longest object-key-name prefix a bucket configuration's filter may name, in BYTES.
///
/// A filter prefix is a prefix of an object KEY — "an object key name prefix that identifies
/// the subset of objects to which the rule applies" — so what bounds it is what bounds a key:
/// "the name for a key is a sequence of Unicode characters whose UTF-8 encoding is at most
/// 1,024 bytes long" (Amazon S3 User Guide, *Creating object key names*), which this crate
/// reads once as [`MAX_OBJECT_KEY_BYTES`]. The same bound the lifecycle family's own prefix
/// is judged against ([`MAX_LIFECYCLE_PREFIX_BYTES`]).
pub const MAX_CONFIGURATION_FILTER_PREFIX_BYTES: usize = MAX_OBJECT_KEY_BYTES;

/// The longest prefix an export destination may be published under, in BYTES: 512, the bound
/// S3's own refusal of a longer one states ([`over_long_destination_prefix_message`]).
///
/// Half of [`MAX_CONFIGURATION_FILTER_PREFIX_BYTES`] and a bound of its own, because this
/// prefix is not a key prefix objects are matched by: it "is prepended to all inventory
/// results" (`InventoryS3BucketDestination$Prefix`) and "is prepended to all results"
/// (`AnalyticsS3BucketDestination$Prefix`), so the keys the service WRITES are built under
/// it and the room left for the rest of each key is what bounds it.
pub const MAX_DESTINATION_PREFIX_BYTES: usize = 512;

/// Whether `prefix` is longer than a bucket configuration filter's prefix may be — counted
/// in encoded bytes ([`MAX_CONFIGURATION_FILTER_PREFIX_BYTES`]), which is what `str::len`
/// reports.
pub fn exceeds_filter_prefix_bound(prefix: &str) -> bool {
    prefix.len() > MAX_CONFIGURATION_FILTER_PREFIX_BYTES
}

/// Whether `prefix` is longer than an export destination's prefix may be — in encoded bytes
/// too ([`MAX_DESTINATION_PREFIX_BYTES`]).
pub fn exceeds_destination_prefix_bound(prefix: &str) -> bool {
    prefix.len() > MAX_DESTINATION_PREFIX_BYTES
}

/// The `<Message>` S3 refuses a filter `Prefix` past its byte bound with: the sentence states
/// the LIMIT and nothing of the request — the prefix itself is not echoed back, and the
/// number in it is the service's bound rather than any length a request carried, so it is
/// built from [`MAX_CONFIGURATION_FILTER_PREFIX_BYTES`] and the check cannot drift from the
/// sentence that states it.
pub fn over_long_filter_prefix_message() -> String {
    format!(
        "Filter Prefix cannot be longer than {MAX_CONFIGURATION_FILTER_PREFIX_BYTES} bytes."
    )
}

/// The code the S3 INVENTORY family answers a filter `Prefix` past its byte bound with:
/// `InvalidFilterPrefix`, under HTTP 400.
///
/// That family's own name for the predicate the analytics and S3 Intelligent-Tiering
/// sub-resources report as [`INVALID_PREFIX_CODE`] — one rule, reported against the same
/// predicate, under the code each sub-resource publishes for it, the way the families already
/// differ on which code reports an id outside the id rule. The SENTENCE is the one every
/// family that reports the predicate carries ([`over_long_filter_prefix_message`]).
pub const INVALID_FILTER_PREFIX_CODE: &str = "InvalidFilterPrefix";

/// The HTTP status [`INVALID_FILTER_PREFIX_CODE`] is rendered with: 400, the status every
/// other refusal of a filter predicate carries ([`INVALID_PREFIX_STATUS`]).
pub const INVALID_FILTER_PREFIX_STATUS: u16 = 400;

/// The code S3 answers an export destination `Prefix` past its byte bound with:
/// `InvalidS3DestinationBucketPrefix`, under HTTP 400.
///
/// Its own code beside [`INVALID_S3_DESTINATION_BUCKET_CODE`] and for the same reason that
/// one is not [`MALFORMED_XML_CODE`]: the document validates against the published schema —
/// the member is a string and it is there — and what S3 cannot act on is the VALUE of the
/// destination prefix, so the refusal names that element.
pub const INVALID_S3_DESTINATION_BUCKET_PREFIX_CODE: &str = "InvalidS3DestinationBucketPrefix";

/// The HTTP status [`INVALID_S3_DESTINATION_BUCKET_PREFIX_CODE`] is rendered with: 400, the
/// status every other destination refusal of these families carries
/// ([`INVALID_S3_DESTINATION_BUCKET_STATUS`]).
pub const INVALID_S3_DESTINATION_BUCKET_PREFIX_STATUS: u16 = 400;

/// See [`INVALID_S3_DESTINATION_BUCKET_PREFIX_CODE`] — the sentence it carries, which names
/// the element the prefix belongs to (`S3BucketDestination`, as both families spell that
/// container in the document) and states the LIMIT, with nothing of the request in it. Built
/// from [`MAX_DESTINATION_PREFIX_BYTES`] so the bound and the sentence cannot drift.
pub fn over_long_destination_prefix_message() -> String {
    format!("S3BucketDestination Prefix cannot be longer than {MAX_DESTINATION_PREFIX_BYTES} bytes.")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One bound to judge from both sides: the case, the bound itself and the reading that
    /// decides whether a prefix is past it.
    type BoundCase = (&'static str, usize, fn(&str) -> bool);

    /// The bounds are over ENCODED BYTES: a prefix of multi-byte characters that is well
    /// inside either bound counted in CHARACTERS is past it counted in bytes.
    #[test]
    fn the_bounds_are_counted_in_bytes() {
        let cases: [BoundCase; 2] = [
            (
                "filter prefix",
                MAX_CONFIGURATION_FILTER_PREFIX_BYTES,
                exceeds_filter_prefix_bound,
            ),
            (
                "destination prefix",
                MAX_DESTINATION_PREFIX_BYTES,
                exceeds_destination_prefix_bound,
            ),
        ];
        for (case, bound, exceeds) in cases {
            // Two bytes per character: half the bound in characters is exactly the bound in
            // bytes, and one character more is past it.
            let at_the_bound = "é".repeat(bound / 2);
            let past_the_bound = "é".repeat(bound / 2 + 1);
            assert!(
                !exceeds(&at_the_bound),
                "case {case}: {} bytes is the bound {bound} and must be accepted",
                at_the_bound.len()
            );
            assert!(
                exceeds(&past_the_bound),
                "case {case}: {} bytes is past the bound {bound} and must be refused, \
                 counted over {} characters",
                past_the_bound.len(),
                past_the_bound.chars().count()
            );
        }
    }

    /// Each sentence states its own bound and nothing else.
    #[test]
    fn the_sentences_state_the_bounds_they_enforce() {
        assert_eq!(
            over_long_filter_prefix_message(),
            "Filter Prefix cannot be longer than 1024 bytes.",
            "the filter-prefix sentence states the enforced bound"
        );
        assert_eq!(
            over_long_destination_prefix_message(),
            "S3BucketDestination Prefix cannot be longer than 512 bytes.",
            "the destination-prefix sentence states the enforced bound"
        );
    }
}
