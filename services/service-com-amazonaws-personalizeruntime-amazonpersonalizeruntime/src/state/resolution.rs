// SPDX-License-Identifier: CC0-1.0

//! Reading a request's ARN member as a reference to a resource this inference plane
//! serves — the one rule every one of those members follows, written once.
//!
//! `campaignArn`, `recommenderArn` and `filterArn` are resolved identically: the value is
//! read as a reference to a resource of the member's own kind
//! ([`require_reference`](super::require_reference), worded as the calling operation words
//! an invalid ARN), the registry of that kind is searched for it, and the entry is served
//! only once the clock has completed its create ([`Activated::active_at`]) — a reference
//! whose resource this plane does not serve, for either of those two reasons, earns the one
//! refusal it cannot tell them apart by ([`Denied::unresolvable`]).
//!
//! What is per-kind about that is DATA, not rule: which registry map holds the records of
//! the kind, which [`ResourceKind`] an ARN referencing one carries, and the instant one
//! record's own create is due. [`Activated`] is where each kind states those three, and
//! [`ComAmazonawsPersonalizeruntimeAmazonpersonalizeruntimeState::resolve`] is the whole
//! rule — so a change to it is one change, and no kind can stay behind.
//!
//! The INSTANT the rule is applied at is handed in rather than read here: it is the instant
//! of the CALL, which the handler serving the request already holds, so every ARN member of
//! one request is resolved against one reading of the clock.

use std::collections::BTreeMap;
use std::time::SystemTime;

use super::{
    require_reference, Campaign, ComAmazonawsPersonalizeruntimeAmazonpersonalizeruntimeState,
    Denied, Filter, InvalidArnWording, Recommender, ResourceKind,
};

/// A registered resource an ARN member of this service references.
///
/// The three facts a kind states about itself are the only things that differ between the
/// kinds, so they are all this trait carries: the resource type its ARNs name, the registry
/// its records live in, and when one record's create falls due. Everything a READ then does
/// with them is stated once, in
/// [`ComAmazonawsPersonalizeruntimeAmazonpersonalizeruntimeState::resolve`].
pub trait Activated: Sized {
    /// The ARN resource type a reference to a record of this kind carries.
    const KIND: ResourceKind;

    /// The registry this kind's records live in, keyed by ARN.
    fn registry(
        state: &ComAmazonawsPersonalizeruntimeAmazonpersonalizeruntimeState,
    ) -> &BTreeMap<String, Self>;

    /// The instant this record's own create is due to complete, after which — and only
    /// after which — the inference plane serves it.
    fn active_at(&self) -> SystemTime;

    /// Whether the inference plane serves this record at `now`: a record is served once
    /// its create is complete, and refused as "not active yet" before then.
    ///
    /// The boundary is inclusive, so a record due exactly at `now` is served.
    fn is_active(&self, now: SystemTime) -> bool {
        now >= self.active_at()
    }
}

impl Activated for Campaign {
    const KIND: ResourceKind = ResourceKind::Campaign;

    fn registry(
        state: &ComAmazonawsPersonalizeruntimeAmazonpersonalizeruntimeState,
    ) -> &BTreeMap<String, Self> {
        &state.campaigns
    }

    fn active_at(&self) -> SystemTime {
        self.active_at
    }
}

impl Activated for Recommender {
    const KIND: ResourceKind = ResourceKind::Recommender;

    fn registry(
        state: &ComAmazonawsPersonalizeruntimeAmazonpersonalizeruntimeState,
    ) -> &BTreeMap<String, Self> {
        &state.recommenders
    }

    fn active_at(&self) -> SystemTime {
        self.active_at
    }
}

impl Activated for Filter {
    const KIND: ResourceKind = ResourceKind::Filter;

    fn registry(
        state: &ComAmazonawsPersonalizeruntimeAmazonpersonalizeruntimeState,
    ) -> &BTreeMap<String, Self> {
        &state.filters
    }

    fn active_at(&self) -> SystemTime {
        self.active_at
    }
}

impl ComAmazonawsPersonalizeruntimeAmazonpersonalizeruntimeState {
    /// The record of kind `R` this registry holds under `arn` and serves at `now`, or the
    /// refusal the value earns — the rule stated once for every ARN member of this service.
    ///
    /// In order, and the order is part of the rule:
    ///
    /// 1. a value that is no complete reference to a resource of `R`'s kind is refused as
    ///    the invalid ARN it is, before anything is looked up
    ///    ([`require_reference`](super::require_reference), stated in the sentence `wording`
    ///    says the calling operation states it in) — no wait can make such a value resolve;
    /// 2. a complete reference this registry does not hold, and one whose record's create
    ///    the clock has not completed by `now`, both earn [`Denied::unresolvable`]: this
    ///    plane serves a resource only once it is ACTIVE and cannot tell "never created"
    ///    from "created, not ACTIVE yet".
    ///
    /// A pure read: whether a create is due is a function of the stored instant and `now`.
    pub fn resolve<R: Activated>(
        &self,
        arn: &str,
        wording: InvalidArnWording,
        now: SystemTime,
    ) -> Result<&R, Denied> {
        require_reference(arn, R::KIND, wording)?;
        R::registry(self)
            .get(arn)
            .filter(|record| record.is_active(now))
            .ok_or_else(|| Denied::unresolvable(arn))
    }
}
