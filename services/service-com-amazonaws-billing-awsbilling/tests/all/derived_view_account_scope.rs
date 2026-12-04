// SPDX-License-Identifier: CC0-1.0

//! The account scope of the DERIVED views of a billing view, end to end over the
//! awsJson1_0 wire.
//!
//! One rule: a read or write of this service that ENUMERATES the view store
//! applies the same caller-account boundary every ARN-addressed call of a view
//! decides, so a record the store holds under an ARN of another account is
//! neither reported, nor counted, nor rewritten by a call of the caller's
//! account. The views derived from a view — the count `GetBillingView` reports as
//! `derivedViewCount`, the resources `DeleteBillingView`'s conflict gate counts,
//! and the records a forced delete takes that source out of — are therefore the
//! caller's OWN views that draw from it, exactly the views `ListBillingViews`
//! reports and an ARN-addressed read resolves.
//!
//! The rows span what the rule generalises over: how many of the caller's own
//! views draw from the view under test (none, one, two), how many records of
//! another account draw from it (none, one, every foreign ARN form the boundary
//! table holds), and which `force` the delete carries. The control in the other
//! direction is pinned in every row: the caller's own derived views ARE counted,
//! DO make the unforced delete a conflict, and DO lose the source a forced delete
//! removed — so the rule is a boundary and not a blanket zero.
//!
//! The foreign-ARN table is `arn_account_boundary.rs`'s and the harness (`call`,
//! `emulator_with_engine`, `plant_view`, …) is `billing_views.rs`'s.

use std::sync::Arc;
use std::time::SystemTime;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_billing_awsbilling::state::BILLING_VIEW_TYPE_CUSTOM;
use service_com_amazonaws_billing_awsbilling::ComAmazonawsBillingAwsbillingState;

use crate::arn_account_boundary::FOREIGN_BILLING_VIEW_ARNS;
use crate::billing_views::{call, emulator_with_engine, error_code, plant_view, PRIMARY_ARN};
use crate::rejection_fidelity::message;
use crate::source_view_disassociation::create_view;

/// A marker carried by every field of a planted foreign record an answer could
/// report, so any part of such a record reaching a body is recognisable.
const FOREIGN_MARKER: &str = "foreign-derived-record";

/// One row: how many of the caller's own views draw from the view under test,
/// and how many records of other accounts draw from it.
struct Row {
    case: &'static str,
    own_derived: usize,
    foreign_derived: usize,
}

/// The rows the rule is asserted over. `foreign_derived` indexes
/// [`FOREIGN_BILLING_VIEW_ARNS`], which varies the foreign account id, the
/// partition and the resource id, so the rows vary the FORM of the foreign ARN
/// as well as how many such records there are.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "no derived view at all",
            own_derived: 0,
            foreign_derived: 0,
        },
        Row {
            case: "one record of another account and none of the caller's",
            own_derived: 0,
            foreign_derived: 1,
        },
        Row {
            case: "every foreign ARN form and none of the caller's",
            own_derived: 0,
            foreign_derived: FOREIGN_BILLING_VIEW_ARNS.len(),
        },
        Row {
            case: "one of the caller's own views and no foreign record",
            own_derived: 1,
            foreign_derived: 0,
        },
        Row {
            case: "one of the caller's own views beside one foreign record",
            own_derived: 1,
            foreign_derived: 1,
        },
        Row {
            case: "two of the caller's own views beside every foreign ARN form",
            own_derived: 2,
            foreign_derived: FOREIGN_BILLING_VIEW_ARNS.len(),
        },
    ]
}

/// Plant one billing-view record under `arn` — an ARN of ANOTHER account — that
/// draws from `source`, a view of the caller's own account.
///
/// `CreateBillingView` mints ARNs in the caller's own account only, so a record
/// of another account is written the way the service holds one, through the
/// harness's planting helper; that state is what this rule is about. Every field
/// an answer could report carries [`FOREIGN_MARKER`].
fn plant_foreign_derived(engine: &Arc<engine::InMemoryEngine>, arn: &str, source: &str) {
    plant_view(engine, arn, |view| {
        view.name = format!("{FOREIGN_MARKER}-name");
        view.description = Some(format!("{FOREIGN_MARKER}-description"));
        view.billing_view_type = BILLING_VIEW_TYPE_CUSTOM.to_string();
        // The owner of a view is the account its ARN embeds (an ARN's fifth
        // colon-separated segment).
        view.owner_account_id = arn.split(':').nth(4).unwrap_or_default().to_string();
        view.source_views = vec![source.to_string()];
        view.updated_at = None;
        view.view_definition_last_updated_at = None;
    });
}

/// The source views, and the two definition instants, the STORE holds for every
/// ARN in `arns` — the records no read of this service reports, read straight off
/// the store.
fn stored_definitions(
    engine: &Arc<engine::InMemoryEngine>,
    arns: &[String],
) -> Vec<(Vec<String>, Option<SystemTime>, Option<SystemTime>)> {
    let state = engine.state::<ComAmazonawsBillingAwsbillingState>();
    let state = state.lock();
    arns.iter()
        .map(|arn| {
            let view = state
                .billing_views
                .get(arn)
                .unwrap_or_else(|| panic!("the planted record under {arn} is gone"));
            (
                view.source_views.clone(),
                view.updated_at,
                view.view_definition_last_updated_at,
            )
        })
        .collect()
}

/// The `billingView` projection `GetBillingView` reports for `arn`.
async fn view_of(router: &MultiServiceRouter, case: &str, arn: &str) -> Value {
    let (status, got) = call(router, "GetBillingView", &json!({ "arn": arn })).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected GetBillingView to answer 200 for {arn}, got {status} {got}"
    );
    got["billingView"].clone()
}

/// One row's world: the router and the engine it was built over, the view under
/// test, the caller's own views drawing from it, and the planted records of other
/// accounts drawing from it.
struct World {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
    source: String,
    own_derived: Vec<String>,
    foreign: Vec<String>,
}

/// The world one row reads over: a `CUSTOM` view of the caller's account, the
/// caller's own views drawing from it (each holding the account's `PRIMARY` view
/// as a second source, so a delete of the first leaves a record a create could
/// have produced), and one planted record of another account per foreign ARN the
/// row asks for.
async fn world(row: &Row) -> World {
    let (router, engine) = emulator_with_engine();
    let source = create_view(
        &router,
        &engine,
        row.case,
        "derived-scope-source",
        &[PRIMARY_ARN.to_string()],
    )
    .await;

    let mut own_derived = Vec::new();
    for nth in 0..row.own_derived {
        own_derived.push(
            create_view(
                &router,
                &engine,
                row.case,
                &format!("derived-scope-own-{nth}"),
                &[source.clone(), PRIMARY_ARN.to_string()],
            )
            .await,
        );
    }

    let foreign: Vec<String> = FOREIGN_BILLING_VIEW_ARNS
        .iter()
        .take(row.foreign_derived)
        .map(|arn| (*arn).to_string())
        .collect();
    for arn in &foreign {
        plant_foreign_derived(&engine, arn, &source);
    }

    World {
        router,
        engine,
        source,
        own_derived,
        foreign,
    }
}

#[tokio::test]
async fn derived_view_count_counts_the_callers_own_derived_views_only() {
    for row in rows() {
        let case = row.case;
        let world = world(&row).await;
        let (router, source, foreign) = (&world.router, &world.source, &world.foreign);

        let view = view_of(router, case, source).await;
        assert_eq!(
            view["derivedViewCount"].as_u64(),
            Some(row.own_derived as u64),
            "case {case:?}: expected derivedViewCount to count the {} own derived view(s) and no \
             record of another account, got {}",
            row.own_derived,
            view["derivedViewCount"]
        );
        let rendered = serde_json::to_string(&view).expect("the projection serializes");
        assert!(
            !rendered.contains(FOREIGN_MARKER),
            "case {case:?}: no part of a record stored under another account's ARN may reach the \
             answer, got {rendered:?}"
        );

        // The same handler, asked about one of those records by ARN, discloses
        // nothing of it — which is the boundary the count above now agrees with.
        for arn in foreign {
            let (status, refused) = call(router, "GetBillingView", &json!({ "arn": arn })).await;
            assert_eq!(
                (status, error_code(&refused).as_str()),
                (403, "AccessDeniedException"),
                "case {case:?}: naming the foreign record {arn} is refused, got {status} {refused}"
            );
        }
    }
}

#[tokio::test]
async fn the_delete_conflict_gate_counts_the_callers_own_derived_views_only() {
    for row in rows() {
        let case = row.case;
        let world = world(&row).await;
        let (router, source, foreign) = (&world.router, &world.source, &world.foreign);
        let before = stored_definitions(&world.engine, foreign);

        let (status, body) = call(
            router,
            "DeleteBillingView",
            &json!({ "arn": source, "force": false }),
        )
        .await;

        if row.own_derived == 0 {
            // Nothing the caller can see or address draws from the view, so the
            // delete has no conflict to report however many records of other
            // accounts the store holds.
            assert_eq!(
                (status, body["arn"].as_str()),
                (200, Some(source.as_str())),
                "case {case:?}: expected the unforced delete to answer 200, got {status} {body}"
            );
        } else {
            assert_eq!(
                (status, error_code(&body).as_str(), message(&body).as_str()),
                (
                    409,
                    "ConflictException",
                    format!(
                        "Billing view {source} is a source view of {} billing view(s); retry with \
                         force set to true",
                        row.own_derived
                    )
                    .as_str()
                ),
                "case {case:?}: expected the conflict to count the {} own derived view(s), got \
                 {status} {body}",
                row.own_derived
            );
            let (status, forced) = call(
                router,
                "DeleteBillingView",
                &json!({ "arn": source, "force": true }),
            )
            .await;
            assert_eq!(
                (status, forced["arn"].as_str()),
                (200, Some(source.as_str())),
                "case {case:?}: expected the forced delete to answer 200, got {status} {forced}"
            );
        }

        // Whichever delete ran, it removed the view…
        let (status, gone) = call(router, "GetBillingView", &json!({ "arn": source })).await;
        assert_eq!(
            (status, error_code(&gone).as_str()),
            (404, "ResourceNotFoundException"),
            "case {case:?}: the deleted view must be gone, got {status} {gone}"
        );
        // …and the cascade reached the caller's own views: each keeps the one
        // source the delete did not name, and both instants a definition change
        // moves are now reported for it.
        for arn in &world.own_derived {
            let view = view_of(router, case, arn).await;
            assert_eq!(
                view["sourceViewCount"].as_u64(),
                Some(1),
                "case {case:?}: an own derived view keeps the source the delete did not name, got \
                 {view}"
            );
            assert!(
                view["updatedAt"].is_number() && view["viewDefinitionLastUpdatedAt"].is_number(),
                "case {case:?}: an own view whose source set changed reports both instants, got \
                 {view}"
            );
        }

        // Nothing of another account changed: every planted record still draws
        // from the deleted ARN and neither definition instant moved.
        let after = stored_definitions(&world.engine, foreign);
        assert_eq!(
            after, before,
            "case {case:?}: a delete of this account rewrites no record of another account, got \
             {after:?}"
        );
    }
}
