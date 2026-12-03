// SPDX-License-Identifier: CC0-1.0

//! Which members of a lifecycle configuration a DIRECTORY bucket's lifecycle surface serves.
//!
//! "Lifecyle configurations for directory buckets only support expiring objects and cancelling
//! multipart uploads. Expiring of versioned objects, transitions and tag filters are not
//! supported" (`PutBucketLifecycleConfiguration`'s own documentation) — so a configuration put
//! on such a bucket may state an `Expiration` by day count and an
//! `AbortIncompleteMultipartUpload`, and nothing else. The members it may not state each say so
//! themselves as well, in a note of their own documentation ("this parameter applies to general
//! purpose buckets only. It is not supported for directory bucket lifecycle configurations"),
//! and [`UNSUPPORTED_BY_A_DIRECTORY_BUCKET_LIFECYCLE`] is that statement transcribed.
//!
//! A put that states one of them asks the bucket for something its KIND does not have, so S3
//! refuses it rather than storing a configuration a directory bucket could never carry out:
//! code written against S3 Express that appeared to work here would fail in AWS, and every
//! later read of the bucket would report rules its own endpoint cannot run.

use super::*;

/// Every member of a lifecycle configuration a DIRECTORY bucket does not serve, each with the
/// SUBJECT its refusal names.
///
/// The member is the element the document states it with — the name restXml writes, which is
/// what a caller has to remove from the document it sent — and the subject is what the refusal's
/// sentence says is not supported ([`directory_bucket_lifecycle_message`]): the class of
/// behaviour that element belongs to, as the operation's own sentence names it ("expiring of
/// versioned objects, transitions and tag filters are not supported"), carrying the verb that
/// agrees with it.
///
/// Members of one class share its subject, so a caller is told the same thing by the
/// current-version and the noncurrent-version spelling of one unsupported behaviour.
pub const UNSUPPORTED_BY_A_DIRECTORY_BUCKET_LIFECYCLE: [(&str, &str); 7] = [
    ("Transition", TRANSITION_RULES),
    ("NoncurrentVersionTransition", TRANSITION_RULES),
    (TRANSITION_DEFAULT_MINIMUM_OBJECT_SIZE_MEMBER, TRANSITION_RULES),
    ("NoncurrentVersionExpiration", VERSIONED_OBJECT_EXPIRATION_RULES),
    ("ExpiredObjectDeleteMarker", VERSIONED_OBJECT_EXPIRATION_RULES),
    ("Tag", TAG_FILTERS),
    ("Date", DATE_BASED_EXPIRATION),
];

/// The transition class, as `PutBucketLifecycleConfiguration`'s own sentence names it
/// ("expiring of versioned objects, transitions and tag filters are not supported") — a rule
/// that moves an object to another storage class, whichever of the two transition actions
/// states it.
pub const TRANSITION_RULES: &str = "Transition rules are";

/// The expiry of a VERSIONED object, from the same sentence ("expiring of versioned
/// objects"): a directory bucket holds one version of an object, so there is neither a
/// noncurrent version to expire (`LifecycleRule$NoncurrentVersionExpiration`) nor a delete
/// marker left behind to clean up (`LifecycleExpiration$ExpiredObjectDeleteMarker`).
///
/// One subject for both, since they are the two spellings of the one behaviour a directory
/// bucket does not have.
pub const VERSIONED_OBJECT_EXPIRATION_RULES: &str =
    "Noncurrent version and delete marker expiration rules are";

/// The tag predicate of a rule's filter, from the same sentence ("tag filters") — which
/// `LifecycleRule$Filter` states again on its own ("`Tag` filters are not supported for
/// directory buckets").
pub const TAG_FILTERS: &str = "Tag filters are";

/// The DATED form of an expiration or a transition: one measured from a calendar date rather
/// than from each object's own age. "This parameter applies to general purpose buckets only. It
/// is not supported for directory bucket lifecycle configurations"
/// (`LifecycleExpiration$Date`), where the day-count form of the same action is what such a
/// bucket does serve — so the subject names the ACTION and the member it is measured from.
pub const DATE_BASED_EXPIRATION: &str = "Expiration based on Date is";

/// The FEATURE a directory bucket's lifecycle surface does not have that `rules` ask for, with
/// the member that asks for it — or `None` for a configuration it serves in full.
///
/// The FIRST unsupported member in document order answers, the way every other refusal of a
/// lifecycle configuration names one ([`validate_lifecycle_configuration`]); the rules are
/// walked in the order the document carried them and each rule's members in the order
/// [`UNSUPPORTED_BY_A_DIRECTORY_BUCKET_LIFECYCLE`] lists them.
#[must_use]
pub fn directory_bucket_lifecycle_refusal(
    rules: &[crate::ops::types::LifecycleRule],
) -> Option<(&'static str, &'static str)> {
    let named = |rule: &crate::ops::types::LifecycleRule, member: &str| match member {
        "Transition" => rule.transitions.iter().flatten().next().is_some(),
        "NoncurrentVersionTransition" => rule
            .noncurrent_version_transitions
            .iter()
            .flatten()
            .next()
            .is_some(),
        "NoncurrentVersionExpiration" => rule.noncurrent_version_expiration.is_some(),
        "ExpiredObjectDeleteMarker" => rule
            .expiration
            .as_ref()
            .is_some_and(|expiration| expiration.expired_object_delete_marker.is_some()),
        "Tag" => rule
            .filter
            .as_ref()
            .is_some_and(|filter| lifecycle_filter_tags(filter).next().is_some()),
        "Date" => {
            rule.expiration
                .as_ref()
                .is_some_and(|expiration| expiration.date.is_some())
                || rule
                    .transitions
                    .iter()
                    .flatten()
                    .any(|transition| transition.date.is_some())
        }
        // The minimum-object-size behaviour is a HEADER of the request rather than a member of
        // any rule ([`directory_bucket_lifecycle_header_refusal`] is what reports it).
        _ => false,
    };
    rules.iter().find_map(|rule| {
        UNSUPPORTED_BY_A_DIRECTORY_BUCKET_LIFECYCLE
            .into_iter()
            .find(|(member, _)| named(rule, member))
    })
}

/// The member of [`UNSUPPORTED_BY_A_DIRECTORY_BUCKET_LIFECYCLE`] a request HEADER states, with
/// the subject its refusal names: the minimum-object-size behaviour, which is bound to a header
/// rather than to any rule.
///
/// `stated` is whether the request carried that header at all — the value it carried says
/// nothing about this, because every value of it names a behaviour the bucket does not have.
#[must_use]
pub fn directory_bucket_lifecycle_header_refusal(
    stated: bool,
) -> Option<(&'static str, &'static str)> {
    stated
        .then(|| {
            UNSUPPORTED_BY_A_DIRECTORY_BUCKET_LIFECYCLE
                .into_iter()
                .find(|(member, _)| *member == TRANSITION_DEFAULT_MINIMUM_OBJECT_SIZE_MEMBER)
        })
        .flatten()
}

/// The member the minimum-object-size behaviour arrives on, as the API publishes it
/// (`PutBucketLifecycleConfigurationRequest$TransitionDefaultMinimumObjectSize`).
pub const TRANSITION_DEFAULT_MINIMUM_OBJECT_SIZE_MEMBER: &str =
    "TransitionDefaultMinimumObjectSize";

/// The HEADER that member is bound to, as the model binds it
/// (`smithy_query(query="operation",operation="PutBucketLifecycleConfiguration")` reports
/// `TransitionDefaultMinimumObjectSize: {httpHeader:
/// "x-amz-transition-default-minimum-object-size"}`) — which is what a refusal naming the
/// request member that asked names.
pub const TRANSITION_DEFAULT_MINIMUM_OBJECT_SIZE_HEADER: &str =
    "x-amz-transition-default-minimum-object-size";

/// The sentence S3 refuses a directory-bucket lifecycle put naming `subject` with.
///
/// FIXED text around the subject, naming the SURFACE that does not serve it — S3 Express's own
/// lifecycle configurations — and nothing of the request: two documents stating the same
/// unsupported member are refused with one sentence.
#[must_use]
pub fn directory_bucket_lifecycle_message(subject: &str) -> String {
    format!("{subject} not supported in S3 Express lifecycle configurations.")
}
