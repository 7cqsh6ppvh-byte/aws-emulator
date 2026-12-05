// SPDX-License-Identifier: CC0-1.0

//! Which statuses a stored subscription admits a change in, for every operation that
//! changes one.
//!
//! A change is made from a state the operation acts on. The model documents, for each
//! mutator, the state its branches are about — "The subscription must be in an active state
//! that is not pending other changes"
//! (`smithy_query(query="doc", shape="AssociateResourcesToSubscription")`), "For active
//! subscriptions, the cancellation is scheduled to take effect at the end of the current
//! billing period … For subscriptions in `PENDING_APPROVAL` status, the subscription is
//! deleted immediately without scheduling"
//! (`smithy_query(query="doc", shape="CancelSubscription")`), "Approves a subscription that
//! is in `PENDING_APPROVAL` status, activating it and starting billing"
//! (`smithy_query(query="doc", shape="ApprovePaidSubscription")`), "Changes the plan tier of
//! an existing subscription. Upgrades take effect immediately. Downgrades are scheduled and
//! the current tier remains unchanged until the end of the billing cycle (calendar month)"
//! (`smithy_query(query="doc", shape="UpdateSubscription")`) — and it documents the
//! status a caller has to wait out before asking for anything else: "`SYNC_IN_PROGRESS` — A
//! change is being applied to the subscription. Wait for the operation to complete before
//! making additional changes." (`smithy_query(query="doc", shape="Status")`).
//!
//! So the record's STATUS is weighed before a mutator writes anything, and a status the
//! operation's own documentation names no branch for is the modelled business-rule refusal
//! (`ValidationException`, HTTP 400 — "The request failed a business rule validation … or
//! the subscription might not be in the required state for this operation"), which leaves
//! the stored record exactly as it stood.
//!
//! The mutators differ only in WHICH statuses the model names for them, so the statuses are
//! listed here, once per kind of change ([`SubscriptionChange`]), and the refusal is worded
//! from that same list: two mutators of one record cannot hold two readings of whether it
//! admits a change, and a caller reading a refusal reads the statuses the call it made is
//! admitted in.
//!
//! Whether a change may be STACKED on one the record already has pending is a question
//! about the pending change rather than about the status, and it is the modelled conflict
//! (`ConflictException`, HTTP 409) rather than this refusal: [`super::scheduled_change_pending`]
//! owns it.

use super::Status;
use crate::ops::types::ValidationException;

/// The status a change to a live subscription is admitted in: the one in which "the
/// subscription is active and resources are covered by flat-rate pricing"
/// (`smithy_query(query="doc", shape="Status")`). Every mutator that acts on a subscription
/// already in service admits it, and a mutator with a second documented branch adds that
/// branch's status to it ([`SubscriptionChange::admitted_statuses`]); the change that takes
/// a subscription INTO service — the approval — is the one the model names no active branch
/// for, so it is admitted in the status the create held the record in instead.
pub const CHANGE_ADMITTING_STATUS: Status = Status::Active;

/// What a request asks to change about a stored subscription.
///
/// One variant per kind of change this service's mutators make, because what decides the
/// request is the status the model names for THAT change: a cancellation has a documented
/// branch for a subscription still waiting for approval, the other changes have none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubscriptionChange {
    /// The subscription's resource set (`AssociateResourcesToSubscription`,
    /// `DisassociateResourcesFromSubscription`).
    Resources,
    /// The subscription's life (`CancelSubscription`).
    Cancellation,
    /// The subscription's entry into service (`ApprovePaidSubscription`).
    Approval,
    /// The subscription's plan tier (`UpdateSubscription`).
    PlanTier,
}

impl SubscriptionChange {
    /// The statuses this change is made from, in the order a refusal names them.
    pub fn admitted_statuses(self) -> &'static [Status] {
        match self {
            // "The subscription must be in an active state that is not pending other
            // changes" (`smithy_query(query="doc",
            // shape="AssociateResourcesToSubscription")`).
            Self::Resources => &[CHANGE_ADMITTING_STATUS],
            // Two documented branches, and no third: "For active subscriptions, the
            // cancellation is scheduled to take effect at the end of the current billing
            // period" and "For subscriptions in PENDING_APPROVAL status, the subscription is
            // deleted immediately without scheduling".
            Self::Cancellation => &[CHANGE_ADMITTING_STATUS, Status::PendingApproval],
            // One documented branch, and no other: "Approves a subscription that is in
            // PENDING_APPROVAL status, activating it and starting billing"
            // (`smithy_query(query="doc", shape="ApprovePaidSubscription")`) — there is
            // nothing to approve in a subscription that is not waiting for approval.
            Self::Approval => &[Status::PendingApproval],
            // One documented branch, about a subscription already in service and already
            // billed, in either direction the new tier can take it: "Upgrades take effect
            // immediately. Downgrades are scheduled and the current tier remains unchanged
            // until the end of the billing cycle (calendar month)"
            // (`smithy_query(query="doc", shape="UpdateSubscription")`) — there is no
            // billing cycle to move a tier at for a subscription that is not yet active, and
            // no second branch for one still applying a change.
            Self::PlanTier => &[CHANGE_ADMITTING_STATUS],
        }
    }

    /// How a refusal names what the request asked for, as the clause after "Cannot".
    fn asked_for(self) -> &'static str {
        match self {
            Self::Resources => "change the resources of",
            Self::Cancellation => "cancel",
            Self::Approval => "approve",
            Self::PlanTier => "change the plan tier of",
        }
    }

    /// How a refusal names what the admitting statuses allow, as the clause before "only
    /// while it is".
    fn allowed(self) -> &'static str {
        match self {
            Self::Resources => "its resources can be changed",
            Self::Cancellation => "it can be cancelled",
            Self::Approval => "it can be approved",
            Self::PlanTier => "its plan tier can be changed",
        }
    }
}

/// Whether a subscription in `status` admits `change` at all.
///
/// The one place the question is answered, for every operation that asks it: a growing
/// resource set, a shrinking one and a cancellation are never weighed against different
/// readings of the same record.
pub fn admits(change: SubscriptionChange, status: Status) -> bool {
    change.admitted_statuses().contains(&status)
}

/// The modelled business-rule refusal for `change` asked of the subscription `arn` names
/// while it is in `status` — the answer when [`admits`] says no.
///
/// The fixed text states the rule the request broke; its variable parts are the
/// subscription the request named, the status it stands in, and the statuses the change it
/// asked for is admitted in. `resourceId` is "the identifier of the resource that failed
/// validation", which for a failure about the subscription's own state is the subscription.
pub fn refusal(change: SubscriptionChange, arn: &str, status: Status) -> ValidationException {
    ValidationException {
        message: format!(
            "Cannot {} subscription {arn}: the subscription is {}; {} only while it is {}.",
            change.asked_for(),
            status.wire(),
            change.allowed(),
            admitted_wording(change.admitted_statuses()),
        ),
        resource_id: Some(arn.to_string()),
    }
}

/// The admitting statuses as one English list: "ACTIVE", "ACTIVE or PENDING_APPROVAL", and
/// so on, so one sentence states however many statuses a change is admitted in.
fn admitted_wording(statuses: &[Status]) -> String {
    let wires: Vec<&str> = statuses.iter().map(|status| status.wire()).collect();
    match wires.split_last() {
        None => String::new(),
        Some((last, [])) => (*last).to_string(),
        Some((last, leading)) => format!("{} or {last}", leading.join(", ")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The rule, stated per kind of change: the active status admits every change, the
    /// status the model tells callers to wait out admits none, and a status admits a change
    /// exactly when the model names a branch for it.
    #[test]
    fn a_status_admits_a_change_exactly_when_the_model_names_a_branch_for_it() {
        struct Case {
            change: SubscriptionChange,
            status: Status,
            admitted: bool,
        }

        let cases = [
            Case {
                change: SubscriptionChange::Resources,
                status: Status::Active,
                admitted: true,
            },
            Case {
                change: SubscriptionChange::Resources,
                status: Status::PendingApproval,
                admitted: false,
            },
            Case {
                change: SubscriptionChange::Resources,
                status: Status::SyncInProgress,
                admitted: false,
            },
            Case {
                change: SubscriptionChange::Resources,
                status: Status::Failed,
                admitted: false,
            },
            Case {
                change: SubscriptionChange::Cancellation,
                status: Status::Active,
                admitted: true,
            },
            Case {
                change: SubscriptionChange::Cancellation,
                status: Status::PendingApproval,
                admitted: true,
            },
            Case {
                change: SubscriptionChange::Cancellation,
                status: Status::SyncInProgress,
                admitted: false,
            },
            Case {
                change: SubscriptionChange::Cancellation,
                status: Status::Failed,
                admitted: false,
            },
            Case {
                change: SubscriptionChange::Approval,
                status: Status::PendingApproval,
                admitted: true,
            },
            Case {
                change: SubscriptionChange::Approval,
                status: Status::Active,
                admitted: false,
            },
            Case {
                change: SubscriptionChange::Approval,
                status: Status::SyncInProgress,
                admitted: false,
            },
            Case {
                change: SubscriptionChange::Approval,
                status: Status::Failed,
                admitted: false,
            },
            Case {
                change: SubscriptionChange::PlanTier,
                status: Status::Active,
                admitted: true,
            },
            Case {
                change: SubscriptionChange::PlanTier,
                status: Status::PendingApproval,
                admitted: false,
            },
            Case {
                change: SubscriptionChange::PlanTier,
                status: Status::SyncInProgress,
                admitted: false,
            },
            Case {
                change: SubscriptionChange::PlanTier,
                status: Status::Failed,
                admitted: false,
            },
        ];

        for case in cases {
            let actual = admits(case.change, case.status);
            assert_eq!(
                actual,
                case.admitted,
                "case {:?} in {}: expected admitted={}, got {actual}",
                case.change,
                case.status.wire(),
                case.admitted
            );
        }
    }

    /// The refusal states the status the record stands in and the statuses the change asked
    /// for is admitted in, however many of them there are.
    #[test]
    fn the_refusal_states_the_standing_status_and_the_admitting_ones() {
        const ARN: &str = "arn:aws:pricingplanmanager::123456789012:subscription:sub_example";

        let rows = [
            (
                SubscriptionChange::Resources,
                Status::SyncInProgress,
                format!(
                    "Cannot change the resources of subscription {ARN}: the subscription is \
                     SYNC_IN_PROGRESS; its resources can be changed only while it is ACTIVE."
                ),
            ),
            (
                SubscriptionChange::Resources,
                Status::Failed,
                format!(
                    "Cannot change the resources of subscription {ARN}: the subscription is \
                     FAILED; its resources can be changed only while it is ACTIVE."
                ),
            ),
            (
                SubscriptionChange::Cancellation,
                Status::SyncInProgress,
                format!(
                    "Cannot cancel subscription {ARN}: the subscription is SYNC_IN_PROGRESS; \
                     it can be cancelled only while it is ACTIVE or PENDING_APPROVAL."
                ),
            ),
            (
                SubscriptionChange::Approval,
                Status::Active,
                format!(
                    "Cannot approve subscription {ARN}: the subscription is ACTIVE; it can be \
                     approved only while it is PENDING_APPROVAL."
                ),
            ),
            (
                SubscriptionChange::Approval,
                Status::Failed,
                format!(
                    "Cannot approve subscription {ARN}: the subscription is FAILED; it can be \
                     approved only while it is PENDING_APPROVAL."
                ),
            ),
            (
                SubscriptionChange::PlanTier,
                Status::SyncInProgress,
                format!(
                    "Cannot change the plan tier of subscription {ARN}: the subscription is \
                     SYNC_IN_PROGRESS; its plan tier can be changed only while it is ACTIVE."
                ),
            ),
            (
                SubscriptionChange::PlanTier,
                Status::PendingApproval,
                format!(
                    "Cannot change the plan tier of subscription {ARN}: the subscription is \
                     PENDING_APPROVAL; its plan tier can be changed only while it is ACTIVE."
                ),
            ),
        ];

        for (change, status, expected) in rows {
            let answered = refusal(change, ARN, status);
            assert_eq!(
                answered.message, expected,
                "case {change:?} in {}: expected {expected:?}, got {:?}",
                status.wire(),
                answered.message
            );
            assert_eq!(
                answered.resource_id.as_deref(),
                Some(ARN),
                "case {change:?} in {}: the refusal identifies the subscription, got {:?}",
                status.wire(),
                answered.resource_id
            );
        }
    }
}
