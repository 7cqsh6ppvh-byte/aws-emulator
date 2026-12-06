// SPDX-License-Identifier: CC0-1.0

//! Which modelled class a refused change to a subscription's resource set is answered with,
//! driven through BOTH operations that change that set.
//!
//! RULE: the class a refused resource change travels in is ONE rule for every operation that
//! asks for such a change — a request the record's own pending change refuses is the modelled
//! conflict (`ConflictException`, HTTP 409, "The request conflicts with the current state of
//! the resource"), and every other refusal of such a request is the modelled business-rule
//! failure (`ValidationException`, HTTP 400, "The request failed a business rule validation …
//! or the subscription might not be in the required state for this operation")
//! (`smithy_query(query="operation", operation="AssociateResourcesToSubscription,DisassociateResourcesFromSubscription")`)
//! — so the two operations answer the same refusal with the same class, whichever direction
//! the request asked the set to move in.
//!
//! The rows differ along what the rule generalises over: WHICH refusal met the change — every
//! one each direction can be met by, about the record's own state and about the resulting
//! resource set alike — and which operation asked for it. Every answer goes over the wire, so
//! what is pinned is the HTTP behaviour the two operations share.

use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_pricingplanmanager_awspricingplanmanager::state::MAX_SUBSCRIPTION_RESOURCES;

// The ARN builders and the `CreateSubscription` body builder are the sibling suites' — the
// ONE harness of this crate's integration tests — so this suite adds no second copy of them.
use super::subscription_lifecycle::{
    create_body_naming, distribution, hosted_zone, key_value_store, web_acl,
};
use super::subscription_wire_form::{call, create, router, Answer};

/// The plan family whose resource composition the model documents, used by every row that is
/// about the record's state or about a resource the composition requires.
const COMPOSED_FAMILY: &str = "CloudFront";

/// A plan family the model documents no composition for, used by the rows that are about the
/// SIZE of the resulting set rather than about its kinds.
const UNCOMPOSED_FAMILY: &str = "Route53";

/// A paid tier, so no row is refused by what the free tier does not cover: every row here is
/// about the resource-change rule rather than about tier coverage.
const TIER: &str = "PRO";

/// Which way a request asks a stored resource set to move — one operation each, and the
/// classification of its refusals used to be written out in each of them separately.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Direction {
    /// `AssociateResourcesToSubscription`.
    Add,
    /// `DisassociateResourcesFromSubscription`.
    Remove,
}

impl Direction {
    /// The operation that asks for this direction of change.
    fn operation(self) -> &'static str {
        match self {
            Self::Add => "AssociateResourcesToSubscription",
            Self::Remove => "DisassociateResourcesFromSubscription",
        }
    }
}

/// What refuses the change a row asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Refused {
    /// The record already has a change scheduled on it.
    ChangePending,
    /// A change of the record's own is still being applied, so its status admits no other.
    ChangeBeingApplied,
    /// The request names a resource the subscription already covers.
    AlreadyCovered,
    /// The request names a resource ANOTHER subscription covers.
    CoveredElsewhere,
    /// The request would leave the subscription covering more resources than one may hold.
    MoreThanTheMaximum,
    /// The request would strip a resource the plan family's composition requires.
    RequiredResource,
    /// The request would leave the subscription covering nothing at all.
    EveryResource,
}

/// The class the one rule answers `refused` with: the conflict for a change the record's own
/// pending change refuses, the business-rule failure for every other refusal.
fn expected_class(refused: Refused) -> (u16, &'static str) {
    match refused {
        Refused::ChangePending => (409, "ConflictException"),
        Refused::ChangeBeingApplied
        | Refused::AlreadyCovered
        | Refused::CoveredElsewhere
        | Refused::MoreThanTheMaximum
        | Refused::RequiredResource
        | Refused::EveryResource => (400, "ValidationException"),
    }
}

/// One direction of resource change over `resources`, under `if_match`.
async fn change(
    router: &MultiServiceRouter,
    direction: Direction,
    arn: &str,
    resources: &[String],
    if_match: &str,
) -> Answer {
    call(
        router,
        direction.operation(),
        json!({"arn": arn, "resourceArns": resources}),
        Some(if_match),
    )
    .await
}

/// Drive one row: a subscription of its own, put into the state the row is about, then asked
/// for `direction`'s change over the resources that row's refusal is about.
async fn drive(direction: Direction, refused: Refused, case: &str) -> Answer {
    // A router of its own per row: a resource is covered by at most one subscription, so two
    // rows over the same resources are independent accounts rather than one.
    let router = router();

    let dist = distribution("E1CLASS");
    let acl = web_acl("acl-class");
    let held_zone = hosted_zone("Z1CLASS");
    let held_store = key_value_store("kvs-class");
    // A resource nothing covers yet, and a second one for a row that needs two of them.
    let free_zone = hosted_zone("Z2CLASS");
    let other_free_zone = hosted_zone("Z3CLASS");
    // The pair a subscription of a family with no documented composition covers, for the row
    // whose removal empties the set.
    let only_zones = vec![hosted_zone("Z1ONLY"), hosted_zone("Z2ONLY")];

    let (family, held) = match refused {
        // Already covering as many resources as one subscription may hold.
        Refused::MoreThanTheMaximum => (
            UNCOMPOSED_FAMILY,
            (0..MAX_SUBSCRIPTION_RESOURCES)
                .map(|index| hosted_zone(&format!("Z{index}FULL")))
                .collect::<Vec<String>>(),
        ),
        Refused::EveryResource => (UNCOMPOSED_FAMILY, only_zones.clone()),
        _ => (
            COMPOSED_FAMILY,
            vec![
                dist.clone(),
                acl.clone(),
                held_zone.clone(),
                held_store.clone(),
            ],
        ),
    };

    let created = create(
        &router,
        create_body_naming(family, TIER, &held, Some("IMMEDIATE")),
    )
    .await;
    let arn = created.string("arn");
    let mut if_match = created.require_etag(case);

    // Into the state the row's refusal comes from, where the row is about the store rather
    // than about the resources the asserted call names.
    match refused {
        Refused::ChangePending => {
            let scheduled = call(
                &router,
                "CancelSubscription",
                json!({"arn": arn.clone()}),
                Some(&if_match),
            )
            .await;
            assert_eq!(
                scheduled.status, 200,
                "case {case:?}: the cancellation must be scheduled, got {} {:?}",
                scheduled.status, scheduled.body
            );
            if_match = scheduled.require_etag(case);
        }
        Refused::ChangeBeingApplied => {
            // A change of the record's own, in the same direction the asserted call asks
            // for, so the row's subject is busy applying one when that call arrives.
            let blocking = match direction {
                Direction::Add => std::slice::from_ref(&free_zone).to_vec(),
                Direction::Remove => std::slice::from_ref(&held_store).to_vec(),
            };
            let syncing = change(&router, direction, &arn, &blocking, &if_match).await;
            assert_eq!(
                (syncing.status, syncing.string("status").as_str()),
                (200, "SYNC_IN_PROGRESS"),
                "case {case:?}: the blocking change must be accepted and be applying, got {} {:?}",
                syncing.status,
                syncing.body
            );
            if_match = syncing.require_etag(case);
        }
        Refused::CoveredElsewhere => {
            // A second subscription, covering the resource the asserted call names.
            create(
                &router,
                create_body_naming(
                    UNCOMPOSED_FAMILY,
                    TIER,
                    std::slice::from_ref(&free_zone),
                    Some("IMMEDIATE"),
                ),
            )
            .await;
        }
        _ => {}
    }

    let named = match (direction, refused) {
        (Direction::Add, Refused::AlreadyCovered) => vec![held_zone.clone()],
        // The resource the blocking change already took, so the asserted call names one the
        // row's refusal is not about.
        (Direction::Add, Refused::ChangeBeingApplied) => vec![other_free_zone],
        (Direction::Add, _) => vec![free_zone],
        (Direction::Remove, Refused::RequiredResource) => vec![dist],
        (Direction::Remove, Refused::EveryResource) => only_zones,
        (Direction::Remove, _) => vec![held_zone],
    };

    change(&router, direction, &arn, &named, &if_match).await
}

/// Both operations answer a refused resource change with the class the one rule chooses: the
/// modelled conflict for a change the record's own pending change refuses, the modelled
/// business-rule failure for every other refusal — and the two directions answer the arm they
/// share with the identical status and class.
#[tokio::test]
async fn both_resource_change_operations_classify_a_refusal_by_one_rule() {
    let rows = [
        (Direction::Add, Refused::ChangePending),
        (Direction::Add, Refused::ChangeBeingApplied),
        (Direction::Add, Refused::AlreadyCovered),
        (Direction::Add, Refused::CoveredElsewhere),
        (Direction::Add, Refused::MoreThanTheMaximum),
        (Direction::Remove, Refused::ChangePending),
        (Direction::Remove, Refused::ChangeBeingApplied),
        (Direction::Remove, Refused::RequiredResource),
        (Direction::Remove, Refused::EveryResource),
    ];

    // What each row answered, beside the refusal it was met by, so the refusals the two
    // directions share can be compared against each other.
    let mut answered: Vec<(Direction, Refused, (u16, Option<String>))> = Vec::new();

    for (direction, refused) in rows {
        let label = format!("{direction:?} refused by {refused:?}");
        let case = label.as_str();
        let answer = drive(direction, refused, case).await;
        let (status, code) = expected_class(refused);

        assert_eq!(
            (answer.status, answer.error_code.as_deref()),
            (status, Some(code)),
            "case {case:?}: expected {status} {code}, got {} {:?}",
            answer.status,
            answer.body
        );
        let message = answer.message(case);
        assert!(
            !message.is_empty(),
            "case {case:?}: a refusal states why it refused, got {:?}",
            answer.body
        );
        assert_eq!(
            answer.etag, None,
            "case {case:?}: a refused change publishes no token, got {:?}",
            answer.etag
        );

        answered.push((direction, refused, (answer.status, answer.error_code)));
    }

    // ...and the refusals both directions can be met by were not merely each correct: the two
    // operations answered them with the same status and the same class.
    for shared in [Refused::ChangePending, Refused::ChangeBeingApplied] {
        let classes: Vec<(Direction, (u16, Option<String>))> = answered
            .iter()
            .filter(|(_, refused, _)| *refused == shared)
            .map(|(direction, _, class)| (*direction, class.clone()))
            .collect();
        let [(first, adding), (second, removing)] = classes.try_into().unwrap_or_else(
            |rows: Vec<_>| panic!("{shared:?}: {} directions driven", rows.len()),
        );
        assert_eq!(
            adding, removing,
            "case {shared:?}: {first:?} and {second:?} must answer one refusal identically, \
             got {adding:?} and {removing:?}"
        );
    }
}
