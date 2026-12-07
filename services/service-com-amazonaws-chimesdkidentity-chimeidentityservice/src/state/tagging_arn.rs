// SPDX-License-Identifier: CC0-1.0

//! The ONE rule that decides whether a tagging call may address a `ResourceARN`.
//!
//! `TagResource`, `UntagResource` and `ListTagsForResource` serve the family's three generic
//! tagging routes, and the question they each have to answer first is the same one: may a
//! tagging call address this ARN, and if not, which error class and which sentence does the
//! refusal carry. What those handlers cannot share is the error ENUM — each operation's
//! generated enum is its own type — so the decision is stated here once and each handler
//! only wraps it in the variant of its own enum. A change to the rule is then made in one
//! place and the three answers cannot drift apart.
//!
//! Two stores answer it, LOCKED TOGETHER in the lock order [`super::chime_tags`] documents
//! — this service's own store first, the family's shared tag directory second
//! ([`lock_store_and_tag_directory`]) — and both held by the caller from the verdict through
//! the directory read or write that verdict admits. The verdict and that access are one
//! call's view of ONE resource: a delete landing between them would have a handler write
//! tags under an ARN whose resource is already gone, which no later delete withdraws, or
//! report the tags of a resource that no longer exists.
//!
//! * This service's store knows whether an ARN of its own still names a live resource, and
//!   whether the `AppInstance` behind it has been deleted
//!   ([`super::UnresolvedArn`]).
//! * The shared directory carries the class and the wording the member that OWNS a
//!   withdrawn resource serves for a tagging call naming it, because this service serves the
//!   tagging routes for every member's resource and cannot read a sibling's store.
//!
//! What a tag WRITE APPLIES is stated here once for the same reason ([`persisted_tag_pairs`]):
//! the tagging call and every create that carries `Tags` hand the pairs to the one shared
//! directory, whose write is a merge over the order it is given, so a route that re-ordered
//! the list first would resolve a key the request repeats to a different value than the others
//! do.
//!
//! The wording of the other refusal a tag WRITE earns — the pairs would take the resource
//! past the tag count the family's `TagList` bounds it by, so the shared directory stores
//! none of them ([`too_many_tags_message`]) — is stated here for the same reason: `TagResource`
//! and every create that carries `Tags` answer that one refusal, so they cannot word it
//! differently either.
//!
//! The same rule read the other way round is what this service's own deletes PUBLISH:
//! [`withdrawal_for`] answers, for an ARN this service has just stopped holding, the class,
//! the `Code` and the wording a tagging call naming it earns here, and a delete records that
//! refusal in the shared directory. Both directions read the one refusal
//! ([`unresolved_tagging_refusal`]), which in turn reads the class and the `Code` from the
//! crate's single statement of that decision
//! ([`super::unresolved_arn::classify_unresolved_arn`], which every operation addressed by
//! an ARN of this service reads too) and supplies only the sentence a tagging call words an
//! absent resource with. So neither direction states a class, a code or a sentence of its
//! own: the refusal a sibling serves for one of this service's deleted ARNs is the refusal
//! this service serves for it, and the refusal a tagging call earns for an unresolvable ARN
//! is the one a describe, an update or a delete earns for it — `Code` included, which is the
//! member a client branches on.

use ::std::sync::MutexGuard;

use ::service_common::chime_tags::{ChimeTagDirectory, Withdrawal, WithdrawnClass};

use super::unresolved_arn::{classify_unresolved_arn, UnresolvedClass, UnresolvedDecision};
use super::{ComAmazonawsChimesdkidentityChimeidentityserviceState, UnresolvedArn};

/// The `Code` the modelled `ResourceLimitExceededException` (HTTP 400) carries.
pub const RESOURCE_LIMIT_EXCEEDED_CODE: &str = "ResourceLimitExceeded";

/// The sentence a refusal of a tag WRITE carries when the pairs it asks for would take the
/// resource past the tag count the family's `TagList` bounds it by.
///
/// One function because the shared directory refuses such a write the same way wherever it
/// is made — it stores nothing — and every route of this service that writes tags has to
/// report that refusal: the tagging call itself and each create that carries `Tags`. The
/// count is the one the refused merge would have reached, which is what tells a caller how
/// far past the maximum its request was.
pub fn too_many_tags_message(requested: usize, resource_arn: &str) -> String {
    format!(
        "{requested} tags were requested for {resource_arn}, which is more than the maximum \
         of {} tags per resource",
        ::service_common::chime_tags::MAX_TAGS_PER_RESOURCE
    )
}

/// The pairs a requested `Tags` list actually PERSISTS, in the form every route of this
/// service that writes tags hands the shared directory: one entry per tag key, carrying the
/// value the list names LAST for that key, in key order.
///
/// `TagList` is a plain list with no `@uniqueItems`
/// (`smithy_query(query="shape",shape="TagList")`), so one request may legally carry the same
/// key twice with different values, and the directory's write is a MERGE over the order it is
/// handed ([`ChimeTagDirectory::tag`]): the value a repeated key ends up with is the one that
/// arrives LAST. So the pairs a tag write applies are the pairs the request carries, in
/// request order — collapsed here, which is the same rule stated once: the value kept for a
/// key is the last one the caller sent, whichever route serves the write. One function
/// because this service writes tags from four places — the tagging call and each create that
/// carries `Tags` — and a route that re-ordered the list before the merge would store, for a
/// repeated key, a value the request never named last.
///
/// Collapsing the repeats rather than passing the list straight through is also what lets a
/// create's idempotency FINGERPRINT be taken over the result: it is in key order, so the same
/// pairs sent in another order are the same request, while a list that repeats a key keeps the
/// value it actually persists and so is not read as a request that persists another.
pub fn persisted_tag_pairs<I>(pairs: I) -> Vec<(String, String)>
where
    I: IntoIterator<Item = (String, String)>,
{
    let mut persisted: ::std::collections::BTreeMap<String, String> =
        ::std::collections::BTreeMap::new();
    for (key, value) in pairs {
        persisted.insert(key, value);
    }
    persisted.into_iter().collect()
}

/// Which of the two client-error shapes every tagging operation of this model declares the
/// refusal belongs to, with the `Code` and `Message` it carries.
///
/// The CLASS rather than an error value: the handler that serves the call wraps this in the
/// matching variant of its own generated error enum.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaggingArnRefusal {
    /// The modelled `BadRequestException` (HTTP 400).
    BadRequest {
        /// The refusal's `Code` member, which is what a client branches on.
        code: String,
        /// The refusal's `Message` member.
        message: String,
    },
    /// The modelled `ForbiddenException` (HTTP 403).
    Forbidden {
        /// The refusal's `Code` member.
        code: String,
        /// The refusal's `Message` member.
        message: String,
    },
}

/// The sentence a refusal of an ARN this service holds no resource for carries.
///
/// One function because it is answered twice: to the caller of a tagging call this service
/// serves ([`tagging_arn_refusal`]), and to the shared directory when a delete withdraws the
/// ARN ([`withdrawal_for`]). It names no resource KIND because this service serves the
/// family's tagging routes for every member's resource, so the kind behind an ARN a tagging
/// call names is not this service's to state.
fn absent_resource_message(resource_arn: &str) -> String {
    format!("resource {resource_arn} does not exist")
}

impl From<UnresolvedDecision> for TaggingArnRefusal {
    /// The one unresolved-ARN decision, reported in the enum the three tagging routes answer
    /// with: those routes declare no 404 shape, so an absence is the modelled
    /// `BadRequestException`. Only the class picks the variant; the `Code` and the sentence
    /// are the decision's, carried through unchanged.
    fn from(decision: UnresolvedDecision) -> Self {
        let UnresolvedDecision {
            class,
            code,
            message,
        } = decision;
        let code = code.to_string();
        match class {
            UnresolvedClass::Absence => Self::BadRequest { code, message },
            UnresolvedClass::Forbidden => Self::Forbidden { code, message },
        }
    }
}

/// The refusal THIS service serves for a tagging call naming an ARN its own store holds no
/// resource under, for each reason it can hold none.
///
/// Reads the class and the `Code` from the ONE statement of that rule
/// ([`super::unresolved_arn::classify_unresolved_arn`]), which every operation addressed by
/// an ARN of this service reads too, and supplies only the sentence a tagging call words an
/// absent resource with; it states no class and no code of its own. Read in both directions:
/// forwards by the own-store half of [`tagging_arn_refusal`], and backwards by
/// [`withdrawal_for`], which publishes this very refusal for an ARN a delete has just
/// released, so the refusal served off the published record and the refusal served out of
/// this store are one value, down to the `Code` a client branches on.
fn unresolved_tagging_refusal(
    unresolved: UnresolvedArn,
    resource_arn: &str,
) -> TaggingArnRefusal {
    classify_unresolved_arn(unresolved, || absent_resource_message(resource_arn)).into()
}

/// What a delete of `resource_arn` records in the family's shared directory: the class, the
/// `Code` and the wording THIS service answers a tagging call naming that ARN with, now that
/// it holds no resource under it.
///
/// A delete withdraws an ARN rather than only dropping its tags because the member that
/// serves the next tagging call naming it may be a sibling, which cannot read this store:
/// without the record it would take the ARN at its word and report a deleted resource as a
/// live, untagged one. The refusal published is the one [`unresolved_tagging_refusal`]
/// states, the same value the own-store half of [`tagging_arn_refusal`] answers with, so
/// what a sibling serves and what this service serves for one of its own deleted ARNs cannot
/// drift apart — the record carries the `Code` instead of leaving the serving member to
/// re-derive one from the class, which is what let the two disagree.
///
/// Call it with the store AFTER the removal, so the ARN already reads as one this service
/// does not hold.
pub fn withdrawal_for(
    store: &ComAmazonawsChimesdkidentityChimeidentityserviceState,
    resource_arn: &str,
) -> Withdrawal {
    match unresolved_tagging_refusal(store.unresolved_arn(resource_arn), resource_arn) {
        TaggingArnRefusal::BadRequest { code, message } => {
            Withdrawal::new(WithdrawnClass::InvalidRequest, code, message)
        }
        TaggingArnRefusal::Forbidden { code, message } => {
            Withdrawal::new(WithdrawnClass::Forbidden, code, message)
        }
    }
}

/// This service's own store and the family's shared tag directory, LOCKED TOGETHER in the
/// order [`super::chime_tags`] documents — this service's store first, the shared directory
/// second.
///
/// A tagging call spans the two stores to serve ONE fact about one resource: that it exists
/// and carries these tags, or that it is gone and its ARN addresses nothing. So the verdict
/// ([`tagging_arn_refusal`]) and the directory read or write it admits are made under BOTH
/// guards, held across the pair: a delete of this service's own resource publishes its two
/// halves — the record removed from this store, the ARN withdrawn in the shared directory —
/// under the same two guards, so a handler that released the store between its verdict and
/// its write would let that delete land in between and store tags under an ARN no resource
/// is held under, which no later delete withdraws and no tagging route can read or remove.
///
/// Stating the order in ONE place is what keeps every call that spans the two taking the
/// guards the same way round, so the order cannot invert and no pair of them can deadlock.
pub fn lock_store_and_tag_directory<'stores>(
    state: &'stores ::engine::ServiceState<ComAmazonawsChimesdkidentityChimeidentityserviceState>,
    directory: &'stores ::engine::ServiceState<ChimeTagDirectory>,
) -> (
    MutexGuard<'stores, ComAmazonawsChimesdkidentityChimeidentityserviceState>,
    MutexGuard<'stores, ChimeTagDirectory>,
) {
    let store = state.lock();
    let tags = directory.lock();
    (store, tags)
}

/// Why a tagging call may not address `resource_arn`, or `None` when it may.
///
/// `store` is this service's own state and `directory` the family's shared ARN-keyed tag
/// directory, BOTH already locked by the caller ([`lock_store_and_tag_directory`]) and held
/// across the directory read or write this verdict admits, so no delete can land between the
/// two.
///
/// Reads only: whichever way it answers, neither store is changed.
#[must_use]
pub fn tagging_arn_refusal(
    store: &ComAmazonawsChimesdkidentityChimeidentityserviceState,
    directory: &ChimeTagDirectory,
    resource_arn: &str,
) -> Option<TaggingArnRefusal> {
    // `None` when the ARN names a resource a tagging call may address; otherwise WHY
    // it does not, which is what decides the refusal.
    let unresolved = (!store.taggable(resource_arn)).then(|| store.unresolved_arn(resource_arn));
    if let Some(unresolved) = unresolved {
        return Some(unresolved_tagging_refusal(unresolved, resource_arn));
    }

    // An ARN whose OWNING member has deleted the resource it named is refused with that
    // member's own refusal: this service serves the family's shared tagging routes for every
    // member's resource and cannot read a sibling's store, so the fact that the resource is
    // gone is read from the shared directory its owner recorded it in. Only the CLASS is
    // mapped, onto the shape THIS model declares for it; the `Code` and the sentence are the
    // owner's, carried through unchanged, because a code re-derived from the class here
    // would differ from the one the owner itself serves for that ARN.
    directory.withdrawn_refusal(resource_arn).cloned().map(
        |Withdrawal {
             class,
             code,
             message,
         }| match class {
            WithdrawnClass::InvalidRequest => TaggingArnRefusal::BadRequest { code, message },
            WithdrawnClass::Forbidden => TaggingArnRefusal::Forbidden { code, message },
        },
    )
}
