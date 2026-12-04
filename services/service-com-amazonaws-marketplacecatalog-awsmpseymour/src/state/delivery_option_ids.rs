// SPDX-License-Identifier: CC0-1.0

//! The delivery-option ids this catalog already has in play — the ids an id it
//! assigns to a new option may not be one of.
//!
//! A delivery option is addressed by its id: `FrameworkSummary$DeliveryOptionId`
//! reports it, `AMISecurityFilters$DeliveryOptionId` selects by it and the
//! entity's own details carry it. The id is documented UNIQUE on those members,
//! so an id this catalog assigns names ONE option — which is what reading every
//! id already held or reserved, here in one place, is what the minter
//! ([`ComAmazonawsMarketplacecatalogAwsmpseymourState::mint_delivery_option_id`])
//! skips past.

use super::*;

/// Every delivery-option id a details document carries, in the order its
/// options are held in.
///
/// A product's delivery options accumulate in its details under
/// [`DELIVERY_OPTIONS_DETAIL_MEMBER`], each entry carrying the id the catalog
/// assigned it (or the one the change submitted it with) under
/// [`DELIVERY_OPTION_ID_MEMBER`]. A details value carrying no option list, or
/// an option carrying no id yet, contributes nothing.
pub fn delivery_option_ids(details: &Value) -> Vec<String> {
    let Some(options) = details
        .get(DELIVERY_OPTIONS_DETAIL_MEMBER)
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };
    options
        .iter()
        .filter_map(|option| option.get(DELIVERY_OPTION_ID_MEMBER))
        .filter_map(Value::as_str)
        .filter(|id| !id.is_empty())
        .map(str::to_string)
        .collect()
}

impl ComAmazonawsMarketplacecatalogAwsmpseymourState {
    /// Every delivery-option id this catalog holds or has reserved: the ids a
    /// new option may NOT be given, because each of them already names an
    /// option of some entity.
    ///
    /// Three places hold such an id, and all three are read here so that one
    /// scan answers for the whole catalog:
    ///
    /// * an entity's details, which is what `DescribeEntity` and `ListEntities`
    ///   report the option by;
    /// * an assessment record, which is what `ListAssessments` filters and
    ///   `DescribeAssessment` reports by — kept beside the entities because the
    ///   assessment store is bounded ([`ASSESSMENT_QUOTA`]) independently of
    ///   them;
    /// * a change set still in flight, whose changes submitted ids of their
    ///   own, which the entities they write will carry when the clock applies
    ///   them — the same reservation [`Self::mint_entity_id`] skips through
    ///   [`Self::locking_change_set`], so two runs in flight never name one
    ///   option either.
    pub fn delivery_option_ids_in_use(&self) -> HashSet<String> {
        let mut in_use: HashSet<String> = HashSet::new();
        for entity in self.entities.values() {
            in_use.extend(delivery_option_ids(&entity.details));
        }
        in_use.extend(
            self.assessments
                .values()
                .filter_map(|record| record.delivery_option_id.clone()),
        );
        for record in self.change_sets.values().filter(|held| held.is_running()) {
            for change in &record.changes {
                if let Some(details) = change.details_value() {
                    in_use.extend(delivery_option_ids(&details));
                }
            }
        }
        in_use
    }
}
