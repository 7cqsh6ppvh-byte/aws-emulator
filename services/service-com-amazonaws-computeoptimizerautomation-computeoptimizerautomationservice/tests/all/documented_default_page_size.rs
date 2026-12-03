// SPDX-License-Identifier: CC0-1.0

//! The DEFAULT page every paginated listing of this service serves a request
//! that names no `maxResults`.
//!
//! The rule: a listing serves a request carrying no `maxResults` the page size
//! that operation's own `maxResults` member documents as its default — so the
//! page holds `min(that default, what remains)` items and carries a `nextToken`
//! exactly while items remain past it. Two of this service's members document a
//! default of 1,000 ("The maximum number of organizational units to return in a
//! single response. If you don't specify a value, the default is 1,000", and the
//! same sentence about organization enrollment configurations —
//! `smithy_query(query="shape",shape="ListOrganizationalUnitsRequest,ListOrganizationEnrollmentConfigurationsRequest")`);
//! the rest document 100, and `ListAccountsRequest$maxResults` documents none at
//! all, so it takes the default the others document.
//!
//! The rows below span what the rule generalises over: both documented defaults,
//! a member documenting none, both modelled ceilings (`range(min: 1, max: 100)`
//! and `range(min: 1, max: 1000)`), and four different kinds of item — the nodes
//! of the organization hierarchy, the stored organization enrollment
//! configurations, the enrolled accounts and the analysed recommended actions.
//! Each row is left [`SEEDED`] items, which is more than the 100 the shared
//! default serves and fewer than the 1,000 the two organization listings
//! document, so a listing that took the wrong default serves a visibly different
//! page.
//!
//! Every case drives the service the way a client does — an awsJson1_0 `POST /`
//! through the same [`MultiServiceRouter`] the emulator binary mounts — using the
//! harness `automation_rule_lifecycle` owns. The page size the other listings
//! share is pinned in [`crate::page_size_rule`]; this suite is about the default
//! each member documents.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_computeoptimizerautomation_computeoptimizerautomationservice::state as automation_state;
use service_com_amazonaws_organizations_awsorganizationsv20161128::state as organizations_state;
use smithy_server_runtime::MultiServiceRouter;

use crate::account_association::seed_enrollment;
use crate::automation_rule_lifecycle::{call_ok, emulator_with_engine, is_next_token};
use crate::recommended_actions::{record, stored as stored_action};

/// The default page size this service's `maxResults` members mostly document,
/// and the one the two organization-wide listings document instead.
const DEFAULT_MAX_RESULTS: i32 = automation_state::DEFAULT_MAX_RESULTS;
const ORGANIZATION_LISTING_DEFAULT_MAX_RESULTS: i32 =
    automation_state::ORGANIZATION_LISTING_DEFAULT_MAX_RESULTS;

/// How many items the fixture leaves each listing: more than the 100 a member
/// documenting the shared default serves, and fewer than the 1,000 the two
/// organization listings document. So the page a request naming no `maxResults`
/// is served tells the two defaults apart.
const SEEDED: usize = 150;

/// The page size the totals are walked at: neither default nor one, so the total
/// a case compares against cannot be the computation under test.
const WALK_PAGE_SIZE: i32 = 7;

/// A ceiling on the pages of one walk, so a non-advancing token fails a case
/// instead of hanging it.
const MAX_PAGES: usize = 1_000;

/// One `RecommendedActionType` the model declares
/// (`smithy_query(query="shape",shape="RecommendedActionType")`).
const UPGRADE: &str = "UpgradeEbsVolumeType";

/// One `OrganizationRuleMode` value
/// (`smithy_query(query="shape",shape="OrganizationRuleMode")`), stored on each
/// seeded organization enrollment configuration.
const ANY_ALLOWED: &str = "AnyAllowed";

/// One paginated listing: the operation, the request that selects everything it
/// reports, the output member its page lands in, the default its own
/// `maxResults` member documents, and the largest page its modelled `@range`
/// admits.
struct Listing {
    operation: &'static str,
    request: Value,
    items: &'static str,
    documented_default: i32,
    modelled_ceiling: i32,
}

/// The listings this suite drives: the two whose members document 1,000, the one
/// that documents no default, and one of the many that document 100.
fn listings() -> Vec<Listing> {
    vec![
        Listing {
            operation: "ListOrganizationalUnits",
            request: json!({}),
            items: "organizationalUnits",
            documented_default: ORGANIZATION_LISTING_DEFAULT_MAX_RESULTS,
            modelled_ceiling: 1_000,
        },
        Listing {
            operation: "ListOrganizationEnrollmentConfigurations",
            request: json!({}),
            items: "organizationEnrollmentConfigurations",
            documented_default: ORGANIZATION_LISTING_DEFAULT_MAX_RESULTS,
            modelled_ceiling: 1_000,
        },
        // `maxResults` documents no default here, so the listing takes the one
        // its siblings document; its ceiling is the larger of the two.
        Listing {
            operation: "ListAccounts",
            request: json!({}),
            items: "accounts",
            documented_default: DEFAULT_MAX_RESULTS,
            modelled_ceiling: 1_000,
        },
        Listing {
            operation: "ListRecommendedActions",
            request: json!({}),
            items: "recommendedActions",
            documented_default: DEFAULT_MAX_RESULTS,
            modelled_ceiling: 100,
        },
    ]
}

/// The items one response reports under `member_name`.
fn items_of(body: &Value, member_name: &str) -> Vec<Value> {
    body.get(member_name)
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// The `nextToken` one response carries, asserting its modelled form.
fn token_of(body: &Value, case: &str) -> Option<String> {
    let token = body.get("nextToken").and_then(Value::as_str)?;
    assert!(
        is_next_token(token),
        "case {case:?}: nextToken must match ^[A-Za-z0-9+/=]+$, got {token:?}"
    );
    Some(token.to_string())
}

/// Every item `listing` reports, walked at `page_size` — a size that is neither
/// default, so the sequence a case compares against is known independently of the
/// page the default sizes.
async fn walk_every_item(
    router: &MultiServiceRouter,
    listing: &Listing,
    page_size: i32,
) -> Vec<Value> {
    let case = listing.operation;
    let limit = usize::try_from(page_size).expect("the walk page size is a positive count");
    let mut walked: Vec<Value> = Vec::new();
    let mut token: Option<String> = None;
    let mut pages = 0usize;
    loop {
        let mut request = listing.request.clone();
        request["maxResults"] = json!(page_size);
        if let Some(token) = &token {
            request["nextToken"] = json!(token);
        }
        let page = call_ok(router, listing.operation, &request, case).await;
        let items = items_of(&page, listing.items);
        assert!(
            items.len() <= limit,
            "case {case:?}: a page holds at most maxResults={page_size} items, got {}",
            items.len()
        );
        walked.extend(items);
        pages += 1;
        assert!(
            pages <= MAX_PAGES,
            "case {case:?}: the walk must terminate, walked {} items over {pages} pages",
            walked.len()
        );
        token = token_of(&page, case);
        if token.is_none() {
            return walked;
        }
    }
}

/// `n` distinct member account ids in the modelled `AccountId` form
/// (`^[0-9]{12}$`), none of them the calling account.
fn member_account_ids(n: usize) -> Vec<String> {
    (0..n)
        .map(|index| format!("{:012}", 700_000_000_000u64 + index as u64))
        .collect()
}

/// Seed an organization with `units` organizational units directly under its
/// root, and answer their ids.
///
/// A test PRECONDITION written where the Organizations control plane writes it —
/// the root and the OUs are records THAT service owns, which this one only reads
/// (`state::OrganizationHierarchy`) — so this suite needs no second service
/// mounted to give `ListOrganizationalUnits` a hierarchy to report. The OU ids,
/// paths and ARNs are minted by that store's own writers, so the fixture
/// describes a hierarchy `CreateOrganizationalUnit` could have produced.
fn seed_organization_with_units(
    engine: &Arc<engine::InMemoryEngine>,
    units: usize,
) -> Vec<String> {
    let organizations = organizations_state::service_state(&**engine)
        .expect("the engine bears the Organizations store");
    let mut guard = organizations.lock();
    guard.create_organization(organizations_state::DEFAULT_FEATURE_SET);
    let root = guard
        .root()
        .expect("a created organization has a root")
        .clone();
    let organization_id = guard
        .organization
        .as_ref()
        .expect("a created organization has a record")
        .id
        .clone();
    let mut created: Vec<String> = Vec::with_capacity(units);
    for index in 0..units {
        let id = guard
            .mint_organizational_unit_id(root.suffix())
            .expect("an organizational unit id is minted");
        let path = guard
            .path_under(&root.id, &id)
            .expect("the root has a path in the organization");
        guard.insert_organizational_unit(organizations_state::OrganizationalUnitRecord {
            arn: engine::emulator_arn(
                organizations_state::ARN_SERVICE,
                organizations_state::ARN_REGION,
                &format!("ou/{organization_id}/{id}"),
            ),
            id: id.clone(),
            name: format!("default-page-ou-{index}"),
            parent_id: root.id.clone(),
            path,
            tags: Vec::new(),
        });
        created.push(id);
    }
    created
}

/// A router with every listing of this suite left [`SEEDED`] items: an
/// organization of that many OUs under its root, one organization enrollment
/// configuration on each of those OUs (stored over the wire, through
/// `PutOrganizationEnrollmentConfiguration`), that many enrolled member accounts
/// and that many analysed recommended actions.
async fn emulator_with_more_than_a_default_page() -> MultiServiceRouter {
    let (router, engine) = emulator_with_engine();

    let unit_ids = seed_organization_with_units(&engine, SEEDED);
    for unit_id in &unit_ids {
        call_ok(
            &router,
            "PutOrganizationEnrollmentConfiguration",
            &json!({
                "target": {"organizationalUnitId": unit_id},
                "organizationRuleMode": ANY_ALLOWED,
            }),
            "seed-configurations",
        )
        .await;
    }

    for account_id in member_account_ids(SEEDED) {
        seed_enrollment(
            &engine,
            &account_id,
            automation_state::ENROLLED_STATUS,
            None,
            Some(automation_state::ORGANIZATION_RULE_MODE_ANY_ALLOWED),
        );
    }

    record(
        &engine,
        (0..SEEDED)
            .map(|index| {
                stored_action(
                    index,
                    &format!("vol-{index:06}"),
                    engine::EMULATOR_ACCOUNT_ID,
                    "us-east-1",
                    14,
                    UPGRADE,
                    Some("gp2"),
                    false,
                    &[("env", "prod")],
                )
            })
            .collect(),
    );

    router
}

/// A request naming no `maxResults` is served the page its own member documents
/// as the default: every item while fewer than that many remain (and then no
/// continuation token), and exactly that many while more do.
#[tokio::test]
async fn an_absent_max_results_takes_the_default_the_member_documents() {
    let router = emulator_with_more_than_a_default_page().await;

    for listing in listings() {
        let case = listing.operation;
        let every_item = walk_every_item(&router, &listing, WALK_PAGE_SIZE).await;
        let total = every_item.len();
        let default = usize::try_from(listing.documented_default)
            .expect("a documented default page size is a positive count");
        let shared_default = usize::try_from(DEFAULT_MAX_RESULTS)
            .expect("the shared default page size is a positive count");
        assert!(
            total > shared_default && total < 1_000,
            "case {case:?}: the fixture must leave this listing more than {shared_default} and \
             fewer than 1000 items, so the two documented defaults differ observably, got {total}"
        );

        let defaulted = call_ok(&router, listing.operation, &listing.request, case).await;
        let served = items_of(&defaulted, listing.items);
        assert_eq!(
            served.len(),
            total.min(default),
            "case {case:?}: a request naming no maxResults must be served min({default}, {total}) \
             items, got {}",
            served.len()
        );
        assert_eq!(
            served,
            every_item[..served.len()].to_vec(),
            "case {case:?}: the default page must be the front of the sequence this listing \
             pages, got {served:?}"
        );
        assert_eq!(
            token_of(&defaulted, case).is_some(),
            total > served.len(),
            "case {case:?}: a token belongs on the default page exactly while items remain past \
             it, got {defaulted}"
        );
    }
}

/// The default is what an ABSENT `maxResults` takes, not a cap: the same listing
/// serves the smallest page, the shared default of 100 and the largest page its
/// modelled range admits, each exactly as asked.
#[tokio::test]
async fn a_named_max_results_is_served_as_asked_whatever_the_default() {
    let router = emulator_with_more_than_a_default_page().await;

    for listing in listings() {
        let operation = listing.operation;
        let total = walk_every_item(&router, &listing, WALK_PAGE_SIZE).await.len();

        // (case, the maxResults the request names) — the smallest page every
        // model admits, the default the other listings document, and the
        // largest page this one's own `@range` admits.
        let sizes: [(&str, i32); 3] = [
            ("the-smallest-page", 1),
            ("the-shared-default", DEFAULT_MAX_RESULTS),
            ("the-modelled-ceiling", listing.modelled_ceiling),
        ];

        for (named, max_results) in sizes {
            let case = format!("{operation}/{named}");
            let mut request = listing.request.clone();
            request["maxResults"] = json!(max_results);
            let page = call_ok(&router, operation, &request, &case).await;
            let served = items_of(&page, listing.items).len();
            let asked = usize::try_from(max_results).expect("a named page size is positive");
            assert_eq!(
                served,
                total.min(asked),
                "case {case:?}: maxResults={max_results} must be served min({asked}, {total}) \
                 items, got {served}"
            );
            assert_eq!(
                token_of(&page, &case).is_some(),
                total > served,
                "case {case:?}: a token belongs on the page exactly while items remain, got {page}"
            );
        }
    }
}
