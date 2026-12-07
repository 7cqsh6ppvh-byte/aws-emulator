// SPDX-License-Identifier: CC0-1.0

//! What the store records when AWS grants an allocation of a benefit the catalog no longer
//! offers — the ALLOCATION half of the status rule the parent suite states for an
//! application — read back end to end over the wire.
//!
//! Every assertion goes through the real request path — the shared
//! [`crate::benefit_application_lifecycle::Harness`], i.e. `MultiServiceRouter::dispatch`
//! with `awsJson1_0` bodies, `POST /` and `X-Amz-Target:
//! PartnerCentralBenefitsService.<Operation>` — except the grant itself, which the API
//! models no operation for (`crate::benefit_allocations::grant` stands in for AWS's own
//! fulfillment workflow); what the grant RECORDED is read over the wire.
//!
//! The rules under test, each stated over a CLASS of inputs and checked as a table whose
//! rows differ along what the rule generalises over:
//!
//! 1. **Nothing is allocated against a benefit the catalog no longer offers**:
//!    `BenefitStatus` is `ACTIVE | INACTIVE`
//!    (`smithy_query(query="shape",shape="BenefitStatus")`), and a benefit that is not
//!    `ACTIVE` is no longer offered, so every path that creates an allocation records none
//!    for such a benefit — the same reading that refuses an application for it (the parent
//!    suite's rule 1) and keeps it out of an allocation's `ApplicableBenefitIds` — while a
//!    grant naming an `ACTIVE` benefit is recorded and reported. Rows: every stored benefit
//!    of every seeded catalog, which spans both statuses, in both identifier forms the
//!    modelled `BenefitId` pattern admits (the bare `ben-...` id and the benefit ARN this
//!    service issues), and a benefit placed in each value of the modelled `BenefitStatus`
//!    enum.
//! 2. **No report contradicts the catalog**: no allocation `ListBenefitAllocations` or
//!    `GetBenefitAllocation` reports — the seeded ones included — names a `BenefitId` the
//!    catalog reports as not `ACTIVE`, and none of them lists such a benefit among its
//!    `ApplicableBenefitIds`. Rows: every allocation of every seeded catalog, after the
//!    grants of rule 1.

use std::collections::BTreeSet;

use serde_json::json;
use service_com_amazonaws_partnercentralbenefits_partnercentralbenefitsservice::ops::types::BENEFIT_STATUS_VALUES;
use service_com_amazonaws_partnercentralbenefits_partnercentralbenefitsservice::state::{
    benefit_arn, BENEFIT_STATUS_ACTIVE, DEFAULT_REGION, FULFILLMENT_TYPE_ACCESS, ID_BODY_LEN,
    MAX_PAGE_SIZE, SEEDED_CATALOGS,
};

use super::catalog_benefits;
use crate::allocation_fulfillment_type_recorded::add_benefit;
use crate::benefit_allocations::{grant, member, members, stored_allocations};
use crate::benefit_application_lifecycle::{Harness, CATALOG};
use crate::get_benefit_allocation::get;

/// The allocation ids `catalog` holds, in the order the store keys them, so a refused grant
/// can be shown to have changed nothing.
fn allocation_ids(harness: &Harness, catalog: &str) -> Vec<String> {
    stored_allocations(harness, catalog)
        .iter()
        .map(|allocation| allocation.id.clone())
        .collect()
}

/// The ids of the benefits `catalog` reports as NOT `ACTIVE`, i.e. the ones it no longer
/// offers, read through `ListBenefits` and `GetBenefit`.
async fn not_offered_benefit_ids(harness: &Harness, catalog: &str) -> BTreeSet<String> {
    catalog_benefits(harness, catalog)
        .await
        .iter()
        .filter(|benefit| benefit.status != BENEFIT_STATUS_ACTIVE)
        .map(|benefit| benefit.id.clone())
        .collect()
}

/// Rule 2, over every allocation `catalog` holds: neither report names a benefit the
/// catalog no longer offers, as its own `BenefitId` or among its applicable benefits.
async fn assert_no_report_names_a_benefit_the_catalog_dropped(
    harness: &Harness,
    catalog: &str,
    not_offered: &BTreeSet<String>,
) {
    let (summaries, token) = crate::benefit_allocations::list(
        harness,
        catalog,
        &json!({ "Catalog": catalog, "MaxResults": MAX_PAGE_SIZE }),
    )
    .await;
    assert_eq!(
        token, None,
        "case {catalog:?}: the modelled maximum page must carry every allocation of the \
         catalog, got a continuation token with {} summaries",
        summaries.len()
    );
    for summary in &summaries {
        let id = member(summary, "Id").unwrap_or_else(|| {
            panic!("case {catalog:?}: a summary must report an Id, got {summary:?}")
        });
        let case = format!("{catalog}: the allocation {id}");
        let reported = get(harness, &case, catalog, &id).await;
        for (report, body) in [("the summary", summary), ("the single report", &reported)] {
            let benefit_id = member(body, "BenefitId");
            assert!(
                benefit_id
                    .as_ref()
                    .is_none_or(|benefit| !not_offered.contains(benefit)),
                "case {case:?}: {report} must not name a benefit the catalog no longer \
                 offers ({not_offered:?}), got {benefit_id:?}"
            );
            let applicable = members(body, "ApplicableBenefitIds");
            let dropped: Vec<&String> = applicable
                .iter()
                .filter(|benefit| not_offered.contains(*benefit))
                .collect();
            assert!(
                dropped.is_empty(),
                "case {case:?}: {report} must list no benefit the catalog no longer offers \
                 among its applicable benefits, got {dropped:?} in {applicable:?}"
            );
        }
    }
}

/// Rule 1 over the catalog's own records, and rule 2 over every allocation they leave
/// behind: a grant is recorded for a benefit the catalog offers and for no other, in either
/// identifier form.
#[tokio::test]
async fn a_grant_records_an_allocation_only_against_a_benefit_the_catalog_offers() {
    for catalog in SEEDED_CATALOGS {
        let harness = Harness::new();
        let benefits = catalog_benefits(&harness, catalog).await;
        let statuses: Vec<String> = benefits
            .iter()
            .map(|benefit| benefit.status.clone())
            .collect();
        assert!(
            statuses.iter().any(|status| status == BENEFIT_STATUS_ACTIVE)
                && statuses.iter().any(|status| status != BENEFIT_STATUS_ACTIVE),
            "case {catalog:?}: the catalog must hold a benefit it offers and one it no \
             longer offers for the table to span the rule, got {statuses:?}"
        );

        for benefit in &benefits {
            // Both forms the modelled `BenefitId` pattern admits (`^(arn:.+|ben-[0-9a-z]{14})$`):
            // the bare id, and the benefit ARN this service issues — which a grant resolves
            // against `DEFAULT_REGION`, the region an ARN carries when no request names one.
            let forms = [
                ("a bare id", benefit.id.clone()),
                (
                    "a benefit ARN",
                    benefit_arn(DEFAULT_REGION, catalog, &benefit.id),
                ),
            ];
            for (form, identifier) in forms {
                let case =
                    format!("{catalog}: a {} benefit named by {form}", benefit.status);
                let before = allocation_ids(&harness, catalog);
                let granted = grant(&harness, catalog, &identifier, None, &case);

                if benefit.status != BENEFIT_STATUS_ACTIVE {
                    assert_eq!(
                        granted, None,
                        "case {case:?}: nothing can be allocated against a benefit the \
                         catalog no longer offers, so the grant must record no allocation, \
                         got {granted:?}"
                    );
                    assert_eq!(
                        allocation_ids(&harness, catalog),
                        before,
                        "case {case:?}: a grant that records nothing must leave the \
                         catalog's allocations as they were"
                    );
                    continue;
                }

                let id = granted.clone().unwrap_or_else(|| {
                    panic!(
                        "case {case:?}: a grant of a benefit the catalog offers must record \
                         an allocation, got {granted:?}"
                    )
                });
                let reported = get(&harness, &case, catalog, &id).await;
                assert_eq!(
                    member(&reported, "BenefitId"),
                    Some(benefit.id.clone()),
                    "case {case:?}: the allocation must report the benefit it was granted \
                     against, got {reported:?}"
                );
            }
        }

        let not_offered = not_offered_benefit_ids(&harness, catalog).await;
        assert!(
            !not_offered.is_empty(),
            "case {catalog:?}: the catalog must report a benefit it no longer offers for \
             rule 2 to have something to exclude"
        );
        assert_no_report_names_a_benefit_the_catalog_dropped(&harness, catalog, &not_offered)
            .await;
    }
}

/// Rule 1 over the modelled value set: a benefit placed in each `BenefitStatus` the model
/// declares is allocated against only while that status is `ACTIVE`.
#[tokio::test]
async fn a_grant_reads_the_benefit_s_status_whichever_value_the_model_declares() {
    let harness = Harness::new();

    // Rows: every value of the modelled `BenefitStatus` enum (source:
    // `smithy_query(query="shape",shape="BenefitStatus")`, re-exported as
    // BENEFIT_STATUS_VALUES), so the table spans the member's whole value set rather than
    // the statuses the seeded catalog happens to carry.
    for status in BENEFIT_STATUS_VALUES {
        let name: String = status
            .to_lowercase()
            .chars()
            .filter(|c| c.is_ascii_lowercase())
            .take(ID_BODY_LEN)
            .collect();
        // Offers a fulfillment type, so the status is the only reason a grant could record
        // nothing.
        let benefit_id = add_benefit(
            &harness,
            CATALOG,
            &name,
            &[FULFILLMENT_TYPE_ACCESS],
            status,
        );
        let case = format!("a benefit whose status is {status}");
        let before = allocation_ids(&harness, CATALOG);
        let granted = grant(&harness, CATALOG, &benefit_id, None, &case);

        if *status != BENEFIT_STATUS_ACTIVE {
            assert_eq!(
                granted, None,
                "case {case:?}: a benefit the catalog no longer offers can be allocated \
                 against with nothing, so the grant must record no allocation, got \
                 {granted:?}"
            );
            assert_eq!(
                allocation_ids(&harness, CATALOG),
                before,
                "case {case:?}: a grant that records nothing must leave the catalog's \
                 allocations as they were"
            );
            continue;
        }

        let id = granted.clone().unwrap_or_else(|| {
            panic!("case {case:?}: a grant of an offered benefit must record an allocation")
        });
        let reported = get(&harness, &case, CATALOG, &id).await;
        assert_eq!(
            member(&reported, "BenefitId"),
            Some(benefit_id.clone()),
            "case {case:?}: the allocation must report the benefit it was granted against, \
             got {reported:?}"
        );
    }
}
