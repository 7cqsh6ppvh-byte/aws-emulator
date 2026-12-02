// SPDX-License-Identifier: CC0-1.0

//! The `BILLING_GROUP` billing views, projected from the billing groups Billing
//! Conductor holds.
//!
//! From the `ListBillingViews` doc: "Every Amazon Web Services account has a
//! unique PRIMARY billing view that represents the billing data available by
//! default. Accounts that use Billing Conductor also have BILLING_GROUP billing
//! views representing pro forma costs associated with each created billing
//! group." So a view of this type is not a resource this API mints — no
//! operation of this service creates, edits or deletes one — it is the
//! billing-view FACE of a Billing Conductor billing group: one view per group
//! that service holds, for as long as it holds it.
//!
//! The group is that service's record, so it is read there rather than copied
//! here, exactly as the account relationships a segment reports are
//! ([`super::account_relationships`]): a projection cannot then go stale against
//! the resource that produces it, and a group created, renamed or deleted over
//! there is reported by the very next read of this plane without anything having
//! to propagate. That is also what keeps the two reads of one billing group
//! AGREEING — `ListBillingViewSegments` already shapes the account's domain to
//! `PRO_FORMA` off that same store, and now the billing-view plane shows the
//! view of the group that did it.
//!
//! What a read of this plane reports is therefore the stored views and these
//! derived ones together ([`visible_billing_views`]); a handler resolves them
//! BEFORE it locks this service's own store, so serving one request never holds
//! two services' stores at once.

use std::collections::BTreeMap;

use service_com_amazonaws_billingconductor_awsbillingconductor::state as billing_conductor;

use super::{
    arn_account_id, billing_view_arn, instant_from_millis, is_account_id, BillingView,
    BILLING_VIEW_STATUS_HEALTHY, BILLING_VIEW_TYPE_BILLING_GROUP,
};

/// The first half of the resource id of a billing group's billing view: the
/// group's own id follows it, so the view a group has is addressable by an ARN
/// derived from the group's ARN and from nothing else.
const BILLING_GROUP_VIEW_ID_PREFIX: &str = "billing-group-";

/// The resource-type segment of a Billing Conductor billing group's ARN
/// (`arn:aws:billingconductor::<account>:billinggroup/<id>`), whose id half
/// names the group.
const BILLING_GROUP_ARN_PREFIX: &str = "billinggroup/";

/// The ARN of the billing view that projects the billing group `group_arn`
/// names, or `None` when that ARN is no billing-group ARN of the account this
/// emulator serves.
///
/// The view belongs to the account that owns the group, so it is addressable
/// only while that is the account whose views this surface answers for: a record
/// stored under an ARN of any other account projects no view here, the same way
/// a billing view stored under one is reported by no read
/// ([`super::is_caller_account_view`]).
pub fn billing_group_view_arn(group_arn: &str) -> Option<String> {
    let group_id = billing_group_id(group_arn)?;
    let account = arn_account_id(group_arn).filter(|account| is_account_id(account))?;
    if account != super::caller_account_id() {
        return None;
    }
    Some(billing_view_arn(&format!(
        "{BILLING_GROUP_VIEW_ID_PREFIX}{group_id}"
    )))
}

/// The id half of a billing group's ARN — the `<id>` of
/// `arn:aws:billingconductor::<account>:billinggroup/<id>` — or `None` for an
/// ARN that names no billing group.
///
/// The id has to be one the modelled `BillingViewArn` admits inside a resource
/// id (`[a-zA-Z0-9/:_\+=\.\-@]{0,75}[a-zA-Z0-9]`), and Billing Conductor's own
/// `BillingGroupArn` spells it `[a-zA-Z0-9]{10,12}`, so an id outside that
/// alphabet names no group this projection can address.
fn billing_group_id(group_arn: &str) -> Option<&str> {
    let resource = group_arn.split(':').nth(5)?;
    let id = resource.strip_prefix(BILLING_GROUP_ARN_PREFIX)?;
    let addressable = !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric());
    addressable.then_some(id)
}

/// Every `BILLING_GROUP` billing view this account has, keyed and ordered by the
/// view's ARN: one per billing group Billing Conductor holds for it.
///
/// A group that store no longer holds — one a delete took — is no resource of
/// that service any more, so it has no billing view here either: this answers
/// the groups as they stand at the instant of the read, which is the whole point
/// of reading them rather than copying them.
///
/// Empty on an engine where Billing Conductor is not mounted at all, and for an
/// account that uses no billing group — the account the `ListBillingViews` doc
/// describes as having its `PRIMARY` view alone.
///
/// `engine` is the handler's own `&*self.engine`; the other store is read under
/// its own guard and released before this answers, so a caller holds none of it
/// while it locks its own.
pub fn billing_group_views<Eng: Send + Sync + 'static>(
    engine: &Eng,
) -> BTreeMap<String, BillingView> {
    let Some(billing_conductor) = billing_conductor::service_state(engine) else {
        return BTreeMap::new();
    };
    let billing_conductor = billing_conductor.lock();
    billing_conductor
        .billing_groups
        .values()
        .filter_map(|group| {
            let arn = billing_group_view_arn(&group.arn)?;
            Some((arn.clone(), billing_group_view(arn, group)))
        })
        .collect()
}

/// The billing view that projects one billing group: the group's own name,
/// description and creation instant, under the view ARN derived from the
/// group's.
///
/// Every member a caller could otherwise have written is EMPTY, because no
/// request of this service writes this view: it draws from no other billing view
/// (its data is the group's pro forma costs, not an aggregation of views this
/// service holds), it carries no data filter expression and no tags of this
/// plane (a managed view's tags are the service's own, see
/// [`BillingView::is_managed`]), and its definition has never been updated here.
///
/// Its `created_at` is the instant the GROUP was created, so the period the view
/// is active over is the group's own — what the `activeTimeRange` filter
/// selects on: "BILLING_GROUP billing views are listed for time ranges when the
/// associated billing group resource in Billing Conductor is active."
///
/// The owner is the account the group belongs to, which is the account this
/// surface answers for: [`billing_group_view_arn`] projects a view for no other.
fn billing_group_view(
    arn: String,
    group: &billing_conductor::BillingGroupRecord,
) -> BillingView {
    BillingView {
        name: billing_group_view_name(group),
        description: group.description.clone(),
        billing_view_type: BILLING_VIEW_TYPE_BILLING_GROUP.to_string(),
        owner_account_id: super::caller_account_id().to_string(),
        source_views: Vec::new(),
        data_filter_expression: None,
        created_at: instant_from_millis(group.creation_time_millis),
        updated_at: None,
        view_definition_last_updated_at: None,
        health_status_code: BILLING_VIEW_STATUS_HEALTHY.to_string(),
        health_status_reasons: Vec::new(),
        tags: BTreeMap::new(),
        arn,
    }
}

/// The name the projected view carries: the billing group's own name.
///
/// `BillingViewName` is `@length` 1..128 and `BillingGroupName` is too, so the
/// name a group carries is a name the view can carry; a group record holding no
/// name at all would name the view with the empty string, which is no name, so
/// such a record is reported under the view's own resource id instead.
fn billing_group_view_name(group: &billing_conductor::BillingGroupRecord) -> String {
    if !group.name.is_empty() {
        return group.name.clone();
    }
    format!(
        "{BILLING_GROUP_VIEW_ID_PREFIX}{}",
        billing_group_id(&group.arn).unwrap_or_default()
    )
}

/// Every billing view a read of this plane answers from, keyed and ordered by
/// ARN: the ones this service STORES, plus the `BILLING_GROUP` views derived
/// from Billing Conductor's groups.
///
/// One sequence, so a read that enumerates views walks it in ARN order with a
/// stable page boundary, and a read that addresses one view by ARN resolves
/// exactly the views that enumeration reports. A stored record wins over a
/// derived one under the same ARN: nothing of this service writes a view under a
/// derived ARN, and a store that holds one anyway is reported as it is held
/// rather than twice.
pub fn visible_billing_views<'views>(
    stored: &'views BTreeMap<String, BillingView>,
    derived: &'views BTreeMap<String, BillingView>,
) -> BTreeMap<&'views str, &'views BillingView> {
    derived
        .iter()
        .chain(stored.iter())
        .map(|(arn, view)| (arn.as_str(), view))
        .collect()
}
