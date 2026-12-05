// SPDX-License-Identifier: CC0-1.0

//! The delivery-option id this catalog reads out of a change's details: the one
//! read of that member, the contract the members reporting it hold it to, and
//! the ids an id this catalog assigns may not be one of.
//!
//! A delivery option is addressed by its id: `FrameworkSummary$DeliveryOptionId`
//! reports it, `AMISecurityFilters$DeliveryOptionId` selects by it and the
//! entity's own details carry it. Those members target `ResourceId`
//! ([`DELIVERY_OPTION_ID`]), so an id a change submits is judged against that
//! shape before it is adopted, the way every other details value the catalog
//! reads out is judged against the member reporting it ([`details_defects`]).
//! The id is documented UNIQUE on those members as well, so an id this catalog
//! assigns names ONE option — which is what reading every id already held or
//! reserved, here in one place, is what the minter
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
        .filter_map(submitted_delivery_option_id)
        .map(str::to_string)
        .collect()
}

/// The id a submitted delivery option carries, as the catalog READS it: the
/// non-empty string the option holds at [`DELIVERY_OPTION_ID_MEMBER`].
///
/// This is the one read of that member, so what it answers is the id the
/// catalog adopts, judges ([`delivery_option_id_defects`]) and reports. An
/// option holding nothing there, an empty string or a value that is not a
/// string carries no id of its own, which is what makes the catalog assign it
/// one ([`ComAmazonawsMarketplacecatalogAwsmpseymourState::identify_delivery_options`]).
pub fn submitted_delivery_option_id(option: &Value) -> Option<&str> {
    option
        .get(DELIVERY_OPTION_ID_MEMBER)
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
}

/// The `ErrorDetail`s the delivery-option ids a change's details submit carry.
///
/// The catalog reads such an id to REPORT it — `FrameworkSummary` names it on
/// every assessment of that option — so the contract it is judged against is
/// the one the model declares for the members reporting it
/// ([`DELIVERY_OPTION_ID`]), exactly as every other details value the catalog
/// reads out is judged against the contract of the summary member reporting it
/// ([`details_defects`]). An option carrying no id of its own
/// ([`submitted_delivery_option_id`]) is assigned one inside that contract, so
/// there is nothing of the change to judge there.
///
/// The work is bounded by [`MAX_DELIVERY_OPTIONS_PER_CHANGE`], the number of
/// options one change may submit, the way applying the change is.
pub fn delivery_option_id_defects(details: &Map<String, Value>) -> Vec<ErrorDetail> {
    let Some(options) = details
        .get(DELIVERY_OPTIONS_DETAIL_MEMBER)
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };
    options
        .iter()
        .take(MAX_DELIVERY_OPTIONS_PER_CHANGE)
        .enumerate()
        .filter_map(|(index, option)| {
            let submitted = submitted_delivery_option_id(option)?;
            (!DELIVERY_OPTION_ID.admits_text(submitted)).then(|| {
                invalid_detail_value(
                    &format!(
                        "{DELIVERY_OPTIONS_DETAIL_MEMBER}[{index}].{DELIVERY_OPTION_ID_MEMBER}"
                    ),
                    &DELIVERY_OPTION_ID.accepts(),
                    &Value::String(submitted.to_string()),
                )
            })
        })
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
