// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for the ONE classification predicate every list of this
//! service that models `pillar` / `awsService` / `source` selects with — the
//! check catalog (`ListChecks`), the account-level recommendation listing
//! (`ListRecommendations`) and the organization-level one
//! (`ListOrganizationRecommendations`) — driven over HTTP through the same
//! `MultiServiceRouter` the emulator serves with.
//!
//! The rule, over a TABLE of filter combinations rather than one call per
//! operation: `pillar` and `awsService` are MEMBERSHIP tests over the lists the
//! entry holds, `source` is an EQUALITY test on the entry's own member, and a
//! filter the request omitted keeps every entry. A seeded check and the
//! recommendations produced from it carry one classification, so for every
//! filter set the catalog and the recommendation listings keep the SAME checks
//! — which is what one predicate stated once buys, and what two copies of it
//! could not promise.
//!
//! The filter names come from the three operations
//! (`smithy_query(query="operation",operation="ListChecks,ListRecommendations,ListOrganizationRecommendations",
//! model_path="services/service-com-amazonaws-trustedadvisor-trustedadvisor/smithy-model/com-amazonaws-trustedadvisor-trustedadvisor.json")`),
//! and the rows span every value the two filtered enums declare
//! (`RECOMMENDATION_PILLAR_VALUES` and `RECOMMENDATION_SOURCE_VALUES` in
//! `ops::types::shared_types`) plus hand-written `awsService` values, since
//! that member is a length-constrained string and declares no enum. The wire
//! contract of each read is pinned by `tests/all/recommendation_loop.rs`,
//! `tests/all/shared_recommendation_filters.rs` and
//! `tests/all/organization_recommendations.rs`.
//!
//! Every call is made as an account whose support plan includes the Trusted
//! Advisor API; the gate ahead of every handler is pinned in
//! `tests/all/support_level_gate.rs`.

use service_com_amazonaws_trustedadvisor_trustedadvisor::ops::types::shared_types::{
    RECOMMENDATION_PILLAR_VALUES, RECOMMENDATION_SOURCE_VALUES,
};
use service_com_amazonaws_trustedadvisor_trustedadvisor::state::SupportPlan;
use smithy_server_runtime::MultiServiceRouter;

use crate::recommendation_loop::{call, emulator_on_plan, field_of_each};

/// The classification of one seeded check: the three members the filters under
/// test select on, which the check and the recommendations produced from it
/// carry identically. Written out by hand; its source is the `SEED` table in
/// `src/state.rs`.
struct Classified {
    check_id: &'static str,
    /// Whether this check's recommendation is PRIORITIZED, which is what gives
    /// it an organization-level entry at all (that rule is pinned on its own in
    /// `tests/all/organization_prioritized_only.rs`).
    prioritized: bool,
    pillars: &'static [&'static str],
    aws_services: &'static [&'static str],
    source: &'static str,
}

/// The seeded catalog, in check-id order — which is also the order all three
/// listings report it in, since every key is the check id or an ARN whose tail
/// is built from it.
const CLASSIFIED: &[Classified] = &[
    Classified {
        check_id: "amazon-ebs-snapshots",
        prioritized: false,
        pillars: &["fault_tolerance"],
        aws_services: &["ebs"],
        source: "ta_check",
    },
    Classified {
        check_id: "iam-access-key-rotation",
        prioritized: false,
        pillars: &["security"],
        aws_services: &["iam"],
        source: "ta_check",
    },
    Classified {
        check_id: "low-utilization-ec2-instances",
        prioritized: true,
        pillars: &["cost_optimizing"],
        aws_services: &["ec2"],
        source: "ta_check",
    },
    Classified {
        check_id: "rds-idle-db-instances",
        prioritized: true,
        pillars: &["cost_optimizing", "performance"],
        aws_services: &["rds"],
        source: "rds",
    },
];

/// The three listings the one classification rule is applied by.
#[derive(Debug, Clone, Copy)]
enum Listing {
    Checks,
    Recommendations,
    OrganizationRecommendations,
}

impl Listing {
    /// The modelled URI of this listing, with the row's filters as its query.
    fn path(self, query: &str) -> String {
        match self {
            Self::Checks => format!("/v1/checks{query}"),
            Self::Recommendations => format!("/v1/recommendations{query}"),
            Self::OrganizationRecommendations => format!("/v1/organization-recommendations{query}"),
        }
    }

    /// The response member this listing wraps its summaries in, and the member
    /// of one summary that names the entry.
    fn summaries(self) -> (&'static str, &'static str) {
        match self {
            Self::Checks => ("checkSummaries", "id"),
            Self::Recommendations => ("recommendationSummaries", "arn"),
            Self::OrganizationRecommendations => ("organizationRecommendationSummaries", "arn"),
        }
    }

    /// Whether the store holds an entry of THIS listing for `row`: the
    /// organization surface supports only prioritized recommendations, so a
    /// standard check has no organization-level entry to filter at all.
    fn holds(self, row: &Classified) -> bool {
        match self {
            Self::Checks | Self::Recommendations => true,
            Self::OrganizationRecommendations => row.prioritized,
        }
    }

    /// The check behind one identifier this listing reported: the catalog
    /// reports the check id itself, and a recommendation ARN's tail is that id
    /// with the suffix the recommendation of that level carries.
    fn check_id_of(self, reported: &str) -> String {
        let suffix = match self {
            Self::Checks => "",
            Self::Recommendations => "-recommendation",
            Self::OrganizationRecommendations => "-organization-recommendation",
        };
        let tail = reported.rsplit('/').next().unwrap_or(reported);
        tail.strip_suffix(suffix).unwrap_or(tail).to_string()
    }
}

/// A mounted emulator on an entitled plan, reporting the seeded store.
fn emulator() -> MultiServiceRouter {
    emulator_on_plan(SupportPlan::Business).0
}

/// The checks `listing` keeps for `query`, as their check ids, asserting 200
/// first.
async fn kept_check_ids(
    router: &MultiServiceRouter,
    case: &str,
    listing: Listing,
    query: &str,
) -> Vec<String> {
    let (status, body) = call(router, "GET", &listing.path(query), None).await;
    assert_eq!(
        status, 200,
        "case {case}: expected 200 from the {listing:?} listing, got {status} with {body}"
    );
    let (list, member) = listing.summaries();
    field_of_each(&body, list, member)
        .iter()
        .map(|reported| listing.check_id_of(reported))
        .collect()
}

/// The check ids the rule keeps at `listing` under `keep`, in the order the
/// listing reports them.
fn expected_check_ids(listing: Listing, keep: &dyn Fn(&Classified) -> bool) -> Vec<String> {
    CLASSIFIED
        .iter()
        .filter(|row| listing.holds(row) && keep(row))
        .map(|row| row.check_id.to_string())
        .collect()
}

/// The filter table: a query string and the rule that says which stored
/// classification it keeps. Rows differ along the filter in force, the value it
/// names, its case, the combination of filters and the number of matches (all,
/// several, one, none).
#[allow(clippy::type_complexity)]
fn rows() -> Vec<(String, Box<dyn Fn(&Classified) -> bool>)> {
    let mut rows: Vec<(String, Box<dyn Fn(&Classified) -> bool>)> = vec![
        // No filter at all keeps every stored entry.
        (String::new(), Box::new(|_: &Classified| true)),
        // `awsService` is a MEMBERSHIP test like `pillar`. The member declares
        // no enum (`RecommendationAwsService`, a 2..30 string), so these values
        // are hand-written: the four the seed carries, one no row carries, and
        // one differing from a stored value only in case.
        (
            "?awsService=ebs".to_string(),
            Box::new(|row: &Classified| row.aws_services.contains(&"ebs")),
        ),
        (
            "?awsService=iam".to_string(),
            Box::new(|row: &Classified| row.aws_services.contains(&"iam")),
        ),
        (
            "?awsService=ec2".to_string(),
            Box::new(|row: &Classified| row.aws_services.contains(&"ec2")),
        ),
        (
            "?awsService=rds".to_string(),
            Box::new(|row: &Classified| row.aws_services.contains(&"rds")),
        ),
        (
            "?awsService=lambda".to_string(),
            Box::new(|row: &Classified| row.aws_services.contains(&"lambda")),
        ),
        // The membership test is exact: a value differing from a stored one
        // only in case keeps nothing. `awsService` is where that is visible,
        // because `pillar` and `source` are enum-constrained, so a value
        // outside the enum never reaches the filter at all — that refusal is
        // pinned in `tests/all/validation_message_rendering.rs`.
        (
            "?awsService=EC2".to_string(),
            Box::new(|row: &Classified| row.aws_services.contains(&"EC2")),
        ),
        // Combinations: filters that hold together, and filters that cannot.
        (
            "?pillar=cost_optimizing&source=ta_check".to_string(),
            Box::new(|row: &Classified| {
                row.pillars.contains(&"cost_optimizing") && row.source == "ta_check"
            }),
        ),
        (
            "?pillar=cost_optimizing&awsService=rds".to_string(),
            Box::new(|row: &Classified| {
                row.pillars.contains(&"cost_optimizing") && row.aws_services.contains(&"rds")
            }),
        ),
        (
            "?pillar=performance&awsService=rds&source=rds".to_string(),
            Box::new(|row: &Classified| {
                row.pillars.contains(&"performance")
                    && row.aws_services.contains(&"rds")
                    && row.source == "rds"
            }),
        ),
        (
            "?pillar=security&awsService=ebs".to_string(),
            Box::new(|row: &Classified| {
                row.pillars.contains(&"security") && row.aws_services.contains(&"ebs")
            }),
        ),
    ];
    // One row per value the two filtered enums declare, so a value added to
    // either is not silently left untested — and the pillars no seeded check
    // carries, like the sources, keep nothing at any of the three listings.
    for pillar in RECOMMENDATION_PILLAR_VALUES {
        rows.push((
            format!("?pillar={pillar}"),
            Box::new(move |row: &Classified| row.pillars.contains(pillar)),
        ));
    }
    for source in RECOMMENDATION_SOURCE_VALUES {
        rows.push((
            format!("?source={source}"),
            Box::new(move |row: &Classified| row.source == *source),
        ));
    }
    rows
}

#[tokio::test]
async fn the_catalog_and_both_recommendation_listings_select_alike_on_classification() {
    let router = emulator();

    for (query, keep) in rows() {
        let catalog = {
            let case = format!("catalog {query:?}");
            let expected = expected_check_ids(Listing::Checks, keep.as_ref());
            let reported = kept_check_ids(&router, &case, Listing::Checks, &query).await;
            assert_eq!(
                reported, expected,
                "case {case}: expected the filters to keep {expected:?}, got {reported:?}"
            );
            reported
        };
        let account = {
            let case = format!("account-level {query:?}");
            let expected = expected_check_ids(Listing::Recommendations, keep.as_ref());
            let reported = kept_check_ids(&router, &case, Listing::Recommendations, &query).await;
            assert_eq!(
                reported, expected,
                "case {case}: expected the filters to keep {expected:?}, got {reported:?}"
            );
            reported
        };
        let organization = {
            let case = format!("organization-level {query:?}");
            let expected = expected_check_ids(Listing::OrganizationRecommendations, keep.as_ref());
            let reported =
                kept_check_ids(&router, &case, Listing::OrganizationRecommendations, &query).await;
            assert_eq!(
                reported, expected,
                "case {case}: expected the filters to keep {expected:?}, got {reported:?}"
            );
            reported
        };

        // The one boolean, read off three kinds of entry: the catalog and the
        // account-level listing keep the same checks, and the
        // organization-level listing keeps exactly those of them the store
        // holds an organization recommendation for.
        assert_eq!(
            catalog, account,
            "case {query:?}: the catalog kept {catalog:?} but the account-level listing kept \
             {account:?}"
        );
        let prioritized: Vec<String> = catalog
            .iter()
            .filter(|id| {
                CLASSIFIED
                    .iter()
                    .any(|row| row.check_id == **id && row.prioritized)
            })
            .cloned()
            .collect();
        assert_eq!(
            organization, prioritized,
            "case {query:?}: expected the organization-level listing to keep {prioritized:?}, got \
             {organization:?}"
        );
    }
}
