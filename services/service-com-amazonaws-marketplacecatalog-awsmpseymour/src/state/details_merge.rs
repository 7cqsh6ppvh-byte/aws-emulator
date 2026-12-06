// SPDX-License-Identifier: CC0-1.0

//! What an entity's details hold once a change has been applied to them: the one
//! merge both the write path
//! ([`ComAmazonawsMarketplacecatalogAwsmpseymourState::apply_changes`]) and the
//! judgement that has to reach the same answer before anything is written
//! ([`ComAmazonawsMarketplacecatalogAwsmpseymourState::judge_change_set`]) go
//! through.
//!
//! A change's details are an opaque JSON document the catalog reads a few members
//! out of, so merging one into the entity is member by member: the change names
//! the members it is about and leaves the rest of the entity alone. The one
//! member that is not simply overwritten is the list a product's delivery options
//! live in ([`DELIVERY_OPTIONS_DETAIL_MEMBER`]): each entry there is an option the
//! catalog has NAMED with an id of its own and recorded an assessment for, and
//! those ids are what `FrameworkSummary$DeliveryOptionId` reports and
//! `AMISecurityFilters$DeliveryOptionId` selects assessments by — so the options
//! an entity carries accumulate across the changes applied to it, each change
//! adding the options it submits and updating in place the one whose id it
//! re-submits, and an option disappears from an entity only where a change names
//! it.

use super::*;

/// Merge the details one change submitted into the details the entity it names
/// holds, as applying that change leaves them.
///
/// Every member the change carries is the entity's afterwards: a member the
/// entity already held is overwritten by the change's value, since the change is
/// the later statement about it, and a member the change does not carry is left
/// as it was. The delivery-option list accumulates instead
/// ([`merge_delivery_options`]).
///
/// The work is bounded by the members the change submitted, whose document
/// `StartChangeSet` bounds at [`DETAILS_JSON_LIMIT`] characters before it stores
/// the change.
pub fn merge_change_details(held: &mut Map<String, Value>, submitted: &Map<String, Value>) {
    for (key, value) in submitted {
        if key == DELIVERY_OPTIONS_DETAIL_MEMBER {
            merge_delivery_options(held, value);
        } else {
            held.insert(key.clone(), value.clone());
        }
    }
}

/// Merge the delivery options one change submitted into the ones the entity
/// already carries: the options accumulate, in the order the changes that
/// submitted them were applied.
///
/// An option is addressed by its id ([`submitted_delivery_option_id`]), so an
/// option whose id the entity already carries UPDATES that option where it
/// stands — the change is about the option that id names — and an option whose
/// id the entity carries nowhere, or that carries no id at all, is added after
/// the ones already held. Nothing is dropped: an option the entity holds stays
/// held until a change names it.
///
/// A value that is not a list of options, on either side, is nothing to
/// accumulate: the member is then written as the change sent it, the way every
/// other details member is.
fn merge_delivery_options(held: &mut Map<String, Value>, submitted: &Value) {
    let Some(options) = submitted.as_array() else {
        held.insert(DELIVERY_OPTIONS_DETAIL_MEMBER.to_string(), submitted.clone());
        return;
    };
    let Some(Value::Array(carried)) = held.get_mut(DELIVERY_OPTIONS_DETAIL_MEMBER) else {
        held.insert(DELIVERY_OPTIONS_DETAIL_MEMBER.to_string(), submitted.clone());
        return;
    };
    for option in options {
        let position = submitted_delivery_option_id(option).and_then(|id| {
            carried
                .iter()
                .position(|kept| submitted_delivery_option_id(kept) == Some(id))
        });
        match position {
            Some(index) => carried[index] = option.clone(),
            None => carried.push(option.clone()),
        }
    }
}
