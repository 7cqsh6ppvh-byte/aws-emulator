// SPDX-License-Identifier: CC0-1.0

//! The members an account-level limit reports as an INVARIANT, over DRAWN
//! sequences of `UpdateProvisionedLimit` calls, driven through the router exactly
//! as an SDK drives them (`POST /` with
//! `X-Amz-Target: AWSCognitoIdentityProviderService.<Op>`).
//!
//! THE RULE UNDER TEST: `LimitType` declares all three of its members
//! `@required` — `LimitDefinition`, `ProvisionedLimitValue` and `FreeLimitValue`
//! (`smithy_query(query="shape",shape="LimitType")`) — so every limit either
//! account-level limit operation answers on a 200 carries all three and nothing
//! else, whatever the account has provisioned. `ProvisionedLimitValue` is "the
//! rate that Amazon Cognito currently enforces for your account" (the same
//! shape), which is the rate the last accepted adjustment stored and otherwise
//! the rate the limit includes at no additional cost, so the reported rate is
//! never below the same answer's `FreeLimitValue` and a reader learns the rate in
//! force from that member alone. A REFUSED adjustment stores nothing, so it moves
//! no member of any limit, and a read moves none either.
//!
//! The sibling tables (`provisioned_limits.rs`, `provisioned_limit_enforced_rate.rs`)
//! pin the rule on hand-picked rows; this suite pins it as an invariant, so the
//! ORDER and the INTERLEAVING of the adjustments are drawn rather than chosen:
//! each case is a sequence of steps, each step one limit out of the account's
//! catalogue and one rate out of a position table spanning the account's range
//! for that limit (under its floor, on each bound, inside, and past the ceiling),
//! so repeats, refusals and adjustments of a second limit arrive in drawn order.
//! The expected rate of every limit is folded from the drawn sequence by the rule
//! above and never read back off the emulator, and after every step EVERY limit
//! the account holds is read — not only the one the step named — so a write that
//! leaked into another limit, or a refusal that stored anything, shows up as a
//! folded rate the emulator does not report.
//!
//! The generator is `proptest`, seeded from a constant that every assertion
//! names, so a failure is reproducible and nothing is written to disk (failure
//! persistence is off). The wire harness, the rendering of a limit and the
//! granted Service Quotas increase are the ones `provisioned_limit_reapply.rs`
//! already builds for these operations, and the refusal sentences the ones
//! `provisioned_limits.rs` words, both reached through the test crate root rather
//! than copied.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;
use service_com_amazonaws_cognitoidentityprovider_awscognitoidentityproviderservice as cognito_idp;

use super::log_delivery_configuration::{error_code, error_message};
use super::provisioned_limit_reapply::{
    granted_increase, provision, read_back, rendered, router_and_engine, FAR_PAST_ANY_CEILING,
    GRANTED_INCREASE,
};
use super::provisioned_limits::{
    above_ceiling_message, below_included_message, SAME_AS_PROVISIONED_MESSAGE,
};

/// The members a limit carries, all three `@required`
/// (`smithy_query(query="shape",shape="LimitType")`). A limit that drops one is
/// a limit a strict deserializer refuses, and a limit that carries a fourth is
/// one the model does not declare.
const REQUIRED_LIMIT_MEMBERS: [&str; 3] =
    ["LimitDefinition", "ProvisionedLimitValue", "FreeLimitValue"];

/// The longest drawn sequence of adjustments. Three steps is enough for a rate
/// to be stored, repeated (so refused) and then moved again, on drawn limits.
const MAX_STEPS: usize = 3;

/// How many sequences are drawn. Bounded: every step drives one adjustment and
/// then reads every limit the account holds back.
const DRAWN_SEQUENCES: usize = 8;

/// The generator's seed, 32 bytes, named by every assertion so a failure is
/// reproducible.
const SEQUENCE_SEED: &str = "cognito-idp-limit-members-inv-01";

/// A drawn step: which limit of the account's catalogue the adjustment names, and
/// which position of that limit's range it asks for.
type Step = (usize, usize);

/// How this operation answers one drawn adjustment, by the rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Expected {
    /// A rate inside the account's range the account has not provisioned: stored.
    Stored,
    /// The rate the account has already provisioned: no adjustment at all.
    NoOp,
    /// A rate under the rate the limit includes, the floor of the range.
    BelowIncluded,
    /// A rate above the account's Service Quotas ceiling for the limit.
    AboveCeiling,
}

/// The rates one drawn step may ask for, as positions of the account's range for
/// `category` — its floor is the rate the limit includes and its ceiling the
/// account's Service Quotas ceiling, which every case opens by
/// [`GRANTED_INCREASE`]. The table has the same length for every limit, so a
/// drawn position means the same thing whichever limit the step named while the
/// rate itself differs with the limit's own included rate.
fn rate_positions(category: &cognito_idp::state::ApiCategory) -> Vec<(&'static str, i32)> {
    let included = category.free_rate;
    let ceiling = included + GRANTED_INCREASE;
    vec![
        ("no rate at all", 0),
        ("one under the included rate", included - 1),
        ("the included rate", included),
        ("one above the included rate", included + 1),
        ("the midpoint of the range", (included + ceiling) / 2),
        ("one under the ceiling", ceiling - 1),
        ("the account's ceiling", ceiling),
        ("the first rate past the ceiling", ceiling + 1),
        ("a rate far past any ceiling", FAR_PAST_ANY_CEILING),
    ]
}

/// How many positions [`rate_positions`] offers, which is what a step draws over.
fn rate_position_count() -> usize {
    rate_positions(&cognito_idp::state::API_CATEGORIES[0]).len()
}

/// The drawn sequences. Nothing is written to disk — failure persistence is off
/// and a drawn case is a plain vector of indices.
fn drawn_sequences() -> Vec<Vec<Step>> {
    use proptest::strategy::{Strategy, ValueTree};
    use proptest::test_runner::{Config, RngAlgorithm, TestRng, TestRunner};

    assert_eq!(
        SEQUENCE_SEED.len(),
        32,
        "seed {SEQUENCE_SEED:?}: the generator's seed is 32 bytes, got {}",
        SEQUENCE_SEED.len()
    );
    let mut runner = TestRunner::new_with_rng(
        Config {
            // The case count is this function's own, which draws one value tree
            // per case; what this configuration contributes is that no failure
            // is persisted to disk.
            failure_persistence: None,
            ..Config::default()
        },
        TestRng::from_seed(RngAlgorithm::ChaCha, SEQUENCE_SEED.as_bytes()),
    );

    let limit_indices: Vec<usize> = (0..cognito_idp::state::API_CATEGORIES.len()).collect();
    let position_indices: Vec<usize> = (0..rate_position_count()).collect();
    let step = (
        proptest::sample::select(limit_indices),
        proptest::sample::select(position_indices),
    );
    let strategy = proptest::collection::vec(step, 1..=MAX_STEPS);
    (0..DRAWN_SEQUENCES)
        .map(|case| {
            strategy
                .new_tree(&mut runner)
                .unwrap_or_else(|error| {
                    panic!("seed {SEQUENCE_SEED:?}: case {case} could not be generated: {error}")
                })
                .current()
        })
        .collect()
}

/// The two rates a limit reports, read off an answer that must carry all three
/// required members and no other.
fn reported_rates(case: &str, limit: &Value) -> (i64, i64) {
    let members: BTreeSet<String> = limit
        .as_object()
        .unwrap_or_else(|| panic!("case {case:?}: a limit is an object, got {limit}"))
        .keys()
        .cloned()
        .collect();
    let required: BTreeSet<String> = REQUIRED_LIMIT_MEMBERS
        .iter()
        .map(|member| (*member).to_string())
        .collect();
    assert_eq!(
        members, required,
        "case {case:?}: a limit carries exactly the members the model declares \
         {REQUIRED_LIMIT_MEMBERS:?}, got {limit}"
    );

    let enforced = limit["ProvisionedLimitValue"]
        .as_i64()
        .unwrap_or_else(|| panic!("case {case:?}: the rate in force is an integer, got {limit}"));
    let included = limit["FreeLimitValue"]
        .as_i64()
        .unwrap_or_else(|| panic!("case {case:?}: the included rate is an integer, got {limit}"));
    (enforced, included)
}

/// Assert that `limit` reports `expected` as the rate in force beside the rate
/// `category` includes, with every required member present and the rate in force
/// never below the included one.
fn assert_reports(
    case: &str,
    limit: &Value,
    category: &cognito_idp::state::ApiCategory,
    expected: i32,
) {
    let (enforced, included) = reported_rates(case, limit);
    assert_eq!(
        enforced,
        i64::from(expected),
        "case {case:?}: expected the rate in force {expected}, got {enforced} in {limit}"
    );
    assert_eq!(
        included,
        i64::from(category.free_rate),
        "case {case:?}: expected the included rate {}, got {included} in {limit}",
        category.free_rate
    );
    assert!(
        enforced >= included,
        "case {case:?}: the rate in force must not be below the included rate {included}, got \
         {enforced}"
    );
    assert_eq!(
        limit,
        &rendered(category, expected),
        "case {case:?}: expected the limit rendered at {expected}, got {limit}"
    );
}

#[tokio::test]
async fn every_limit_answers_all_three_required_members_through_a_drawn_sequence_of_adjustments() {
    let categories = cognito_idp::state::API_CATEGORIES;

    for (case_index, steps) in drawn_sequences().into_iter().enumerate() {
        let setup = format!("seed {SEQUENCE_SEED:?} case {case_index}");
        let (router, engine) = router_and_engine();

        // One account per case, with the range of every limit opened by a
        // granted Service Quotas increase — the only thing that moves that
        // ceiling — so a rate above the included one can be provisioned at all.
        let mut ceilings: BTreeMap<&str, i32> = BTreeMap::new();
        for category in categories {
            let ceiling = granted_increase(&engine, category, category.free_rate + GRANTED_INCREASE);
            assert_eq!(
                ceiling,
                category.free_rate + GRANTED_INCREASE,
                "case {setup:?}: the granted increase must be {}'s ceiling, got {ceiling}",
                category.name
            );
            ceilings.insert(category.name, ceiling);
        }

        // The fold of the sequence so far: the rate this account has itself
        // provisioned for a limit, or `None` while it has provisioned none.
        let mut provisioned: BTreeMap<&str, Option<i32>> =
            categories.iter().map(|c| (c.name, None)).collect();

        // The state every account starts in, before a single adjustment: each
        // limit is enforced at the rate it includes, reported as a whole limit.
        for category in categories {
            let reported = read_back(&router, &setup, category.name).await;
            assert_reports(
                &format!("{setup}: {} before any adjustment", category.name),
                &reported,
                category,
                category.free_rate,
            );
        }

        for (step_index, (limit_index, position_index)) in steps.iter().enumerate() {
            let category = &categories[*limit_index];
            let ceiling = ceilings[category.name];
            let (position, requested) = rate_positions(category)[*position_index];
            let held = provisioned[category.name];

            // What the rule says this adjustment is, decided before it is sent:
            // a rate the account already holds adjusts nothing, and otherwise
            // the rate is placed against the bounds of the account's range.
            let expectation = if held == Some(requested) {
                Expected::NoOp
            } else if requested < category.free_rate {
                Expected::BelowIncluded
            } else if requested > ceiling {
                Expected::AboveCeiling
            } else {
                Expected::Stored
            };
            let case = format!(
                "{setup} step {step_index}: {} asked for {requested} ({position}, ceiling \
                 {ceiling}, holding {held:?}) — expected {expectation:?}",
                category.name
            );

            let (status, payload) = provision(&router, category.name, requested).await;
            match expectation {
                Expected::Stored => {
                    assert_eq!(
                        status, 200,
                        "case {case:?}: a rate inside the range the account does not hold is \
                         stored, got {status} with {payload}"
                    );
                    let answered = payload.get("Limit").cloned().unwrap_or_else(|| {
                        panic!("case {case:?}: the adjustment must answer a limit: {payload}")
                    });
                    assert_reports(
                        &format!("{case} (the adjustment's own answer)"),
                        &answered,
                        category,
                        requested,
                    );
                    provisioned.insert(category.name, Some(requested));
                }
                Expected::NoOp => assert_eq!(
                    (
                        status,
                        error_code(&payload),
                        error_message(&payload).to_string()
                    ),
                    (
                        400,
                        "InvalidParameterException",
                        SAME_AS_PROVISIONED_MESSAGE.to_string()
                    ),
                    "case {case:?}: got {status} with {payload}"
                ),
                Expected::BelowIncluded => assert_eq!(
                    (
                        status,
                        error_code(&payload),
                        error_message(&payload).to_string()
                    ),
                    (
                        400,
                        "InvalidParameterException",
                        below_included_message(
                            i64::from(requested),
                            i64::from(category.free_rate)
                        )
                    ),
                    "case {case:?}: got {status} with {payload}"
                ),
                Expected::AboveCeiling => assert_eq!(
                    (
                        status,
                        error_code(&payload),
                        error_message(&payload).to_string()
                    ),
                    (
                        400,
                        "ServiceQuotaExceededException",
                        above_ceiling_message(i64::from(requested), i64::from(ceiling))
                    ),
                    "case {case:?}: got {status} with {payload}"
                ),
            }

            // EVERY limit the account holds is read after the step, the one the
            // step named and the ones it did not: each reports the fold of the
            // sequence so far, so a refusal that stored a rate or an adjustment
            // that reached a second limit shows up here.
            for other in categories {
                let case = format!("{case} (reading {} back)", other.name);
                let reported = read_back(&router, &case, other.name).await;
                let in_force = provisioned[other.name].unwrap_or(other.free_rate);
                assert_reports(&case, &reported, other, in_force);

                // The read is a pure report: reading again answers the same
                // limit, so nothing about the account moved by being read.
                let again = read_back(&router, &format!("{case}, twice"), other.name).await;
                assert_eq!(
                    again, reported,
                    "case {case:?}: reading twice must answer the same limit, got {again}"
                );
            }
        }
    }
}
