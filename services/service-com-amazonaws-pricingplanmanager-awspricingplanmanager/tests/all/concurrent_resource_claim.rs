// SPDX-License-Identifier: CC0-1.0

//! A resource is covered by at most ONE subscription even when the callers that would take
//! it on arrive at the same time.
//!
//! RULE: the question "does another subscription already cover this resource" decides a
//! write, so it is answered in the SAME critical section as that write — a writer that gives
//! up the store guard in between (this service's resource-eligibility gate asks another
//! service, and no lock of the store may be held across that call) asks it again before it
//! stores anything. Whatever the arrival order of concurrent callers, exactly one of them
//! ends up covering a contested resource and every other one is refused with the
//! business-rule sentence that states the rule, naming the resource THE REQUEST sent.
//!
//! Without that, an answer weighed under a guard that is then released says nothing about
//! the store the write lands in: two subscriptions would both list the resource, and no
//! client could repair either, since each one reports covering it.
//!
//! The rows differ along what the rule generalises over: how many callers race, the kind of
//! the contested resource, the plan family and tier each caller's own subscription is on —
//! including a race between subscriptions of DIFFERENT families, the family whose
//! eligibility gate suspends the call and the one whose does not — and whether a caller
//! names a resource of its own ahead of the contested one.

use std::collections::BTreeSet;
use std::sync::Arc;

use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

// The ARN forms the owning services mint and the `CreateSubscription` body that names them
// exactly are `subscription_lifecycle`'s; the HTTP harness is `subscription_wire_form`'s —
// the ONE harness of this crate's integration tests — so this suite adds no second copy of
// either.
use super::subscription_lifecycle::{
    create_body_naming, distribution, hosted_zone, key_value_store, web_acl,
};
use super::subscription_wire_form::{call, create, router, Answer};

/// The plan family whose resources carry a prerequisite another service holds, so a call
/// about them suspends inside the eligibility gate — the window this rule is about.
const CLOUDFRONT: &str = "CloudFront";

/// The other family this service offers plans for, whose resources need nobody's answer.
const ROUTE_53: &str = "Route53";

/// The lowest published tier, which does not cover a CloudFront KeyValueStore.
const FREE_TIER: &str = "FREE";

/// How many times each row runs its race.
///
/// A race has no arrival order to fix, so a row is run several times, each on an account of
/// its own, and the rule has to hold in every run. The calls are in-process and nothing
/// here waits on a clock, so the suite stays fast.
const RUNS_PER_ROW: usize = 8;

/// One race: the callers that take part, and how each one words its request.
struct Row {
    case: &'static str,
    /// `(plan family, plan tier)` for each racing caller's OWN subscription, one entry per
    /// caller.
    racers: Vec<(&'static str, &'static str)>,
    /// Whether every caller names a resource of its own AHEAD of the contested one, so the
    /// refusal has to pick the contested entry out of a longer list.
    own_resource_first: bool,
}

impl Row {
    /// Whether every caller in this race is on a tier that covers a KeyValueStore — the one
    /// resource kind the tier gate places, which the free tier does not carry.
    fn every_tier_covers_a_key_value_store(&self) -> bool {
        self.racers.iter().all(|(_family, tier)| *tier != FREE_TIER)
    }
}

/// What one racing caller was asked about, and what it answered.
struct Outcome {
    /// The subscription the call was addressed at.
    arn: String,
    /// The entity tag the call was made under.
    etag: String,
    /// The resources that subscription covered before the race.
    held: Vec<String>,
    /// The resources the call named, the contested one last.
    named: Vec<String>,
    answer: Answer,
}

/// The resources a caller's own subscription is created over: the pair the CloudFront
/// family's composition requires ("exactly one Amazon CloudFront distribution and exactly
/// one WAF web ACL"), or a hosted zone for a family with no required composition.
fn held_by(family: &str, racer: usize) -> Vec<String> {
    if family.eq_ignore_ascii_case(CLOUDFRONT) {
        vec![
            distribution(&format!("E{racer}CLAIMRACE")),
            web_acl(&format!("acl-claim-race-{racer}")),
        ]
    } else {
        vec![hosted_zone(&format!("Z{racer}CLAIMHELD"))]
    }
}

/// The business-rule sentence a caller that lost the race is told, as AWS words this
/// refusal for the operation that would ADD the resource.
///
/// Written out here rather than taken from the handler's own formatter, so a drift in that
/// formatter is a failure rather than a silently agreeing pair.
fn used_by_another_subscription(resource: &str, arn: &str) -> String {
    format!(
        "Cannot add {resource} to subscription {arn}: resource must belong to your account \
         and not be used in another subscription."
    )
}

/// Run one race on `router`: create each caller's own subscription, then fire every
/// `AssociateResourcesToSubscription` at once, all of them naming `contested`.
async fn race(
    router: &Arc<MultiServiceRouter>,
    row: &Row,
    contested: &str,
    case: &str,
) -> Vec<Outcome> {
    // Each caller's own subscription first, sequentially: what the race is about is the
    // contested resource, so everything else each caller covers is its own.
    let mut subjects = Vec::new();
    for (racer, (family, tier)) in row.racers.iter().enumerate() {
        let held = held_by(family, racer);
        let created = create(
            router,
            create_body_naming(family, tier, &held, Some("IMMEDIATE")),
        )
        .await;
        assert_eq!(
            created.status, 200,
            "case {case:?}: caller {racer}'s own subscription must be created, got {} {:?}",
            created.status, created.body
        );
        let mut named = Vec::new();
        if row.own_resource_first {
            named.push(hosted_zone(&format!("Z{racer}CLAIMOWN")));
        }
        named.push(contested.to_string());
        subjects.push(Outcome {
            arn: created.string("arn"),
            etag: created.require_etag(case),
            held,
            named,
            answer: created,
        });
    }

    // ...then every association at once, each under its own subscription's current tag.
    // No caller sends until every one of them is ready to send, so the calls are in flight
    // together rather than one after another: the barrier is a CONDITION the tasks wait on,
    // not a delay.
    let ready = Arc::new(tokio::sync::Barrier::new(subjects.len()));
    let mut tasks = Vec::new();
    for subject in &subjects {
        let router = Arc::clone(router);
        let ready = Arc::clone(&ready);
        let arn = subject.arn.clone();
        let etag = subject.etag.clone();
        let named = subject.named.clone();
        tasks.push(tokio::spawn(async move {
            ready.wait().await;
            call(
                &router,
                "AssociateResourcesToSubscription",
                json!({"arn": arn, "resourceArns": named}),
                Some(&etag),
            )
            .await
        }));
    }

    let mut outcomes = Vec::new();
    for (subject, task) in subjects.into_iter().zip(tasks) {
        let answer = task.await.expect("the racing call completed");
        outcomes.push(Outcome { answer, ..subject });
    }
    outcomes
}

/// The subscriptions a listing of `router` reports covering `resource`.
async fn subscriptions_covering(
    router: &Arc<MultiServiceRouter>,
    resource: &str,
    case: &str,
) -> BTreeSet<String> {
    let listed = call(router, "ListSubscriptions", json!({}), None).await;
    assert_eq!(
        listed.status, 200,
        "case {case:?}: ListSubscriptions must answer, got {} {:?}",
        listed.status, listed.body
    );
    listed.body["subscriptionSummaries"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter(|summary| {
            summary["resourceArns"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default()
                .iter()
                .any(|covered| covered.as_str() == Some(resource))
        })
        .map(|summary| {
            summary["arn"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: a summary without an arn: {summary:?}"))
                .to_string()
        })
        .collect()
}

/// The invariant the whole rule exists for, asserted on the store a race left behind:
/// exactly one subscription covers the contested resource, and it is the caller whose call
/// was admitted.
async fn assert_one_subscription_covers_it(
    router: &Arc<MultiServiceRouter>,
    outcomes: &[Outcome],
    contested: &str,
    case: &str,
) {
    let covering = subscriptions_covering(router, contested, case).await;
    assert_eq!(
        covering.len(),
        1,
        "case {case:?}: {contested} must be covered by exactly one subscription, got \
         {covering:?}"
    );
    let admitted: BTreeSet<String> = outcomes
        .iter()
        .filter(|outcome| outcome.answer.status == 200)
        .map(|outcome| outcome.arn.clone())
        .collect();
    assert_eq!(
        admitted, covering,
        "case {case:?}: the subscription covering {contested} must be the caller that was \
         admitted, got {admitted:?} against {covering:?}"
    );
}

/// Exactly one of the racing callers takes the contested resource on; every other one is
/// refused with the sentence that states the rule, naming the resource it sent.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn one_subscription_takes_a_contested_resource_and_the_rest_are_refused() {
    let rows = vec![
        Row {
            case: "two CloudFront subscriptions",
            racers: vec![(CLOUDFRONT, "PRO"), (CLOUDFRONT, "PRO")],
            own_resource_first: false,
        },
        Row {
            case: "three CloudFront subscriptions, the contested resource named last",
            racers: vec![
                (CLOUDFRONT, "PRO"),
                (CLOUDFRONT, "BUSINESS"),
                (CLOUDFRONT, "PREMIUM"),
            ],
            own_resource_first: true,
        },
        Row {
            case: "four subscriptions of a family with no required composition",
            racers: vec![
                (ROUTE_53, FREE_TIER),
                (ROUTE_53, "PRO"),
                (ROUTE_53, "BUSINESS"),
                (ROUTE_53, "PREMIUM"),
            ],
            own_resource_first: false,
        },
        Row {
            case: "subscriptions of different plan families",
            racers: vec![
                (CLOUDFRONT, "PRO"),
                (ROUTE_53, "PRO"),
                (CLOUDFRONT, FREE_TIER),
            ],
            own_resource_first: true,
        },
    ];

    // (what makes the contested resource a different input, the resource, whether every
    //  published tier covers it)
    //
    // The two resource kinds a subscription may also cover beside the pair the CloudFront
    // family requires: "other supported resources, such as Amazon Route 53 hosted zones,
    // and CloudFront KeyValueStores"
    // (`smithy_query(query="doc",shape="CreateSubscriptionInput",member="resourceArns")`).
    let contested: [(&str, String, bool); 2] = [
        ("a hosted zone", hosted_zone("ZCONTESTED"), true),
        ("a KeyValueStore", key_value_store("kvs-contested"), false),
    ];

    for row in &rows {
        for (kind, resource, every_tier_covers_it) in &contested {
            // A resource the tier does not cover is refused for the TIER rather than for
            // the race, which is the tier gate's subject and not this suite's.
            if !every_tier_covers_it && !row.every_tier_covers_a_key_value_store() {
                continue;
            }
            for run in 0..RUNS_PER_ROW {
                let case = format!("{} / {kind} / run {run}", row.case);
                // An account of its own per run: a resource is covered by at most one
                // subscription, so each run is an independent account rather than one.
                let router = Arc::new(router());
                let outcomes = race(&router, row, resource, &case).await;

                let admitted = outcomes
                    .iter()
                    .filter(|outcome| outcome.answer.status == 200)
                    .count();
                assert_eq!(
                    admitted,
                    1,
                    "case {case:?}: exactly one caller may take {resource} on, got {:?}",
                    outcomes
                        .iter()
                        .map(|outcome| (outcome.arn.clone(), outcome.answer.status))
                        .collect::<Vec<_>>()
                );
                assert_one_subscription_covers_it(&router, &outcomes, resource, &case).await;

                for outcome in &outcomes {
                    let arn = &outcome.arn;
                    if outcome.answer.status == 200 {
                        // The caller that won covers what it covered plus what it named, in
                        // the order it named them.
                        let covering: Vec<String> = outcome
                            .held
                            .iter()
                            .chain(outcome.named.iter())
                            .cloned()
                            .collect();
                        assert_eq!(
                            outcome.answer.body["resourceArns"],
                            json!(covering),
                            "case {case:?}: the admitted caller {arn} must cover {covering:?}, \
                             got {:?}",
                            outcome.answer.body["resourceArns"]
                        );
                        continue;
                    }
                    assert_eq!(
                        outcome.answer.status, 400,
                        "case {case:?}: a caller that lost the race for {resource} must be \
                         refused 400, got {} {:?}",
                        outcome.answer.status, outcome.answer.body
                    );
                    assert_eq!(
                        outcome.answer.error_code.as_deref(),
                        Some("ValidationException"),
                        "case {case:?}: unexpected error class for {:?}",
                        outcome.answer.body
                    );
                    let expected = used_by_another_subscription(resource, arn);
                    let message = outcome.answer.message(&case);
                    assert_eq!(
                        message, expected,
                        "case {case:?}: expected the message {expected:?}, got {message:?}"
                    );
                    assert_eq!(
                        outcome.answer.opt_string("resourceId").as_deref(),
                        Some(resource.as_str()),
                        "case {case:?}: the refusal must name the contested resource, got {:?}",
                        outcome.answer.body
                    );
                }
            }
        }
    }
}

/// A caller refused in the race is left able to carry on: its subscription still covers
/// exactly what it covered, still publishes the tag it published, and that tag still admits
/// a resource nothing else covers.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_caller_refused_in_the_race_keeps_its_subscription_and_its_tag() {
    let row = Row {
        case: "two CloudFront subscriptions",
        racers: vec![(CLOUDFRONT, "PRO"), (CLOUDFRONT, "PRO")],
        own_resource_first: false,
    };
    let contested = hosted_zone("ZCONTESTEDTAG");

    for run in 0..RUNS_PER_ROW {
        let case = format!("{} / run {run}", row.case);
        let router = Arc::new(router());
        let outcomes = race(&router, &row, &contested, &case).await;
        assert_one_subscription_covers_it(&router, &outcomes, &contested, &case).await;

        for (refused, outcome) in outcomes
            .iter()
            .filter(|outcome| outcome.answer.status != 200)
            .enumerate()
        {
            let arn = &outcome.arn;
            let read = call(&router, "GetSubscription", json!({"arn": arn}), None).await;
            assert_eq!(
                read.status, 200,
                "case {case:?}: GetSubscription must answer for refused caller {refused} \
                 ({arn}), got {} {:?}",
                read.status, read.body
            );
            assert_eq!(
                read.body["resourceArns"],
                json!(outcome.held),
                "case {case:?}: a refused caller must keep exactly the resources it covered, \
                 got {:?}",
                read.body["resourceArns"]
            );
            assert_eq!(
                read.require_etag(&case),
                outcome.etag,
                "case {case:?}: a refused caller's entity tag must not move"
            );
            assert_eq!(
                read.body["status"].as_str(),
                Some("ACTIVE"),
                "case {case:?}: a refused caller's status must be left alone, got {:?}",
                read.body
            );

            // ...so the unmoved tag still admits a resource nothing else covers.
            let free = hosted_zone(&format!("ZFREEAFTERRACE{refused}"));
            let admitted = call(
                &router,
                "AssociateResourcesToSubscription",
                json!({"arn": arn, "resourceArns": [free.clone()]}),
                Some(&outcome.etag),
            )
            .await;
            assert_eq!(
                admitted.status, 200,
                "case {case:?}: the unmoved tag must still admit a free resource, got {} {:?}",
                admitted.status, admitted.body
            );
            let covering: Vec<String> = outcome.held.iter().cloned().chain([free]).collect();
            assert_eq!(
                admitted.body["resourceArns"],
                json!(covering),
                "case {case:?}: expected the subscription to cover {covering:?}, got {:?}",
                admitted.body["resourceArns"]
            );
        }
    }
}

/// The sequential statement of the same rule, for contrast: a resource a subscription
/// already covers is refused to a second one whose caller arrives afterwards, and the
/// refusal is the same sentence the racing callers are told.
#[tokio::test]
async fn the_rule_reads_the_same_when_the_callers_arrive_one_after_the_other() {
    let contested = hosted_zone("ZCONTESTEDSEQUENTIAL");
    let router = Arc::new(router());

    let holder_held = held_by(CLOUDFRONT, 0);
    let holder = create(
        &router,
        create_body_naming(CLOUDFRONT, "PRO", &holder_held, Some("IMMEDIATE")),
    )
    .await;
    let holder_arn = holder.string("arn");
    let holder_etag = holder.require_etag("the holder");

    let second_held = held_by(CLOUDFRONT, 1);
    let second = create(
        &router,
        create_body_naming(CLOUDFRONT, "PRO", &second_held, Some("IMMEDIATE")),
    )
    .await;
    let second_arn = second.string("arn");
    let second_etag = second.require_etag("the second subscription");

    let took_it = call(
        &router,
        "AssociateResourcesToSubscription",
        json!({"arn": holder_arn.clone(), "resourceArns": [contested.clone()]}),
        Some(&holder_etag),
    )
    .await;
    assert_eq!(
        took_it.status, 200,
        "the first caller must take the resource on, got {} {:?}",
        took_it.status, took_it.body
    );

    let refused = call(
        &router,
        "AssociateResourcesToSubscription",
        json!({"arn": second_arn.clone(), "resourceArns": [contested.clone()]}),
        Some(&second_etag),
    )
    .await;
    assert_eq!(
        refused.status, 400,
        "the second caller must be refused 400, got {} {:?}",
        refused.status, refused.body
    );
    assert_eq!(
        refused.error_code.as_deref(),
        Some("ValidationException"),
        "unexpected error class for {:?}",
        refused.body
    );
    let expected = used_by_another_subscription(&contested, &second_arn);
    let message = refused.message("the sequential refusal");
    assert_eq!(
        message, expected,
        "expected the message {expected:?}, got {message:?}"
    );

    // ...and the store holds the same one covering subscription a race leaves behind.
    let covering = subscriptions_covering(&router, &contested, "the sequential refusal").await;
    assert_eq!(
        covering,
        BTreeSet::from([holder_arn.clone()]),
        "{contested} must be covered by the first caller alone, got {covering:?}"
    );
    let second_read = call(
        &router,
        "GetSubscription",
        json!({"arn": second_arn.clone()}),
        None,
    )
    .await;
    assert_eq!(
        second_read.body["resourceArns"],
        json!(second_held),
        "the refused subscription must keep exactly the resources it covered, got {:?}",
        second_read.body["resourceArns"]
    );
    assert_eq!(
        second_read.require_etag("the second subscription"),
        second_etag,
        "the refused subscription's entity tag must not move"
    );
}
