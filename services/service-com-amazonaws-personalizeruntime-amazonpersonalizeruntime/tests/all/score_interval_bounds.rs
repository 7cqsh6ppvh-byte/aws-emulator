// SPDX-License-Identifier: CC0-1.0

//! The HALF-OPEN interval the user-specific part of every prediction score lives in.
//!
//! Every reported `score` of this service is `base_score` scaled by a user-specific
//! weight, and that weight is derived from a unit value read off a digest of the
//! request's seed parts (`crate::state::scoring`). Both are stated as half-open
//! intervals — the unit value in `[0.0, 1.0)`, the weight in `[floor, 1.0)` — so no
//! digest head whatsoever may let either reach its open end, `u64::MAX` included: a
//! value derived from hash bytes and held to a half-open interval has to be computed so
//! the quotient is EXACT in `f64`, which a numerator at or above `2^64 - 2^10` is not
//! (it rounds up to exactly `2^64`).
//!
//! That is an invariant over all `2^64` heads, so the heads it is asserted over are
//! DRAWN (`proptest`, bounded count, the seed printed and nothing persisted) on top of
//! a table of the heads the arithmetic turns on — the published `f64` boundaries around
//! `2^64` and the whole class of heads that rounds there, each bound and one past it.
//!
//! The consequence is then driven end to end through all three inference operations: an
//! equally popular catalog's reported shares are decided by the weights alone, so each
//! share has to land strictly INSIDE the open bounds the weight interval implies.

use proptest::strategy::{Strategy, ValueTree};
use proptest::test_runner::{Config, RngAlgorithm, TestRng, TestRunner};
use serde_json::{json, Value};

use service_com_amazonaws_personalizeruntime_amazonpersonalizeruntime::state::{
    self as registry, scoring, Action, Campaign, Item, RecipeType,
};

use crate::support::{
    assert_sums_to_one, scores, Emulator, ACTION_RECOMMENDATIONS, PERSONALIZE_RANKING,
    RECOMMENDATIONS,
};

/// The seed the drawn heads come from, printed in every assertion a drawn case makes so
/// a failure is reproducible. 32 bytes, the width `RngAlgorithm::ChaCha` takes.
const HEAD_SEED: &str = "personalize-score-interval-seed0";

/// How many heads one drawn suite covers: bounded, because the suite is a unit-speed
/// sweep over a pure function and the table beside it already holds the extremes.
const DRAWN_HEADS: usize = 1024;

/// The `f64` spacing of representable values in `[2^63, 2^64)`: binary64 carries a
/// 53-bit significand, so consecutive representable values there are `2^(64-53)` apart.
const SPACING_BELOW_2_POW_64: u64 = 1 << 11;

/// `u64` values at or above this one convert to exactly `2^64` — the half of
/// [`SPACING_BELOW_2_POW_64`] above the largest representable value below `2^64`, where
/// the conversion rounds UP (and the midpoint itself rounds to even, which is `2^64`).
const FIRST_HEAD_THAT_ROUNDS_UP: u64 = u64::MAX - SPACING_BELOW_2_POW_64 / 2 + 1;

/// The heads the arithmetic of the bound turns on, each named with what it is.
///
/// The `f64` facts these rows are chosen by are binary64's: a 53-bit significand, so
/// every non-negative integer below `2^53` is representable exactly, while the spacing
/// just below `2^64` is `2^11` ([`SPACING_BELOW_2_POW_64`]).
fn boundary_heads() -> Vec<(String, u64)> {
    let mut heads = vec![
        ("the smallest head".to_string(), 0),
        ("the smallest non-zero head".to_string(), 1),
        ("one below 2^52".to_string(), (1_u64 << 52) - 1),
        ("2^52".to_string(), 1_u64 << 52),
        ("one below 2^53".to_string(), (1_u64 << 53) - 1),
        (
            "2^53, the largest power of two f64 holds with its neighbours".to_string(),
            1_u64 << 53,
        ),
        (
            "one past 2^53, the first odd integer f64 cannot hold".to_string(),
            (1_u64 << 53) + 1,
        ),
        ("2^63, the midpoint of the head space".to_string(), 1_u64 << 63),
        (
            "the largest head that is representable exactly".to_string(),
            u64::MAX - SPACING_BELOW_2_POW_64 + 1,
        ),
        (
            "one past it, the first head whose conversion rounds".to_string(),
            u64::MAX - SPACING_BELOW_2_POW_64 + 2,
        ),
        (
            "one below the class that converts to 2^64".to_string(),
            FIRST_HEAD_THAT_ROUNDS_UP - 1,
        ),
        (
            "the first head that converts to exactly 2^64".to_string(),
            FIRST_HEAD_THAT_ROUNDS_UP,
        ),
        ("one past it".to_string(), FIRST_HEAD_THAT_ROUNDS_UP + 1),
        ("the largest head of all".to_string(), u64::MAX),
    ];
    // The WHOLE class the issue of this suite is about: every head that converts to
    // exactly 2^64, plus the representable neighbour below the class.
    for head in (u64::MAX - SPACING_BELOW_2_POW_64)..=u64::MAX {
        heads.push((format!("the sweep head {head}"), head));
    }
    heads
}

/// `DRAWN_HEADS` heads drawn from the whole `u64` space.
///
/// Nothing is written to disk — failure persistence is off and a drawn case is one
/// integer, reproducible from [`HEAD_SEED`], which every assertion prints.
fn drawn_heads() -> Vec<u64> {
    assert_eq!(
        HEAD_SEED.len(),
        32,
        "seed {HEAD_SEED:?}: the generator's seed is 32 bytes, got {}",
        HEAD_SEED.len()
    );
    let mut runner = TestRunner::new_with_rng(
        Config {
            // The count is the caller's below, which draws one value tree per case; what
            // this configuration contributes is that no failure is persisted to disk.
            failure_persistence: None,
            ..Config::default()
        },
        TestRng::from_seed(RngAlgorithm::ChaCha, HEAD_SEED.as_bytes()),
    );
    let strategy = proptest::num::u64::ANY;
    (0..DRAWN_HEADS)
        .map(|case| {
            strategy
                .new_tree(&mut runner)
                .unwrap_or_else(|error| {
                    panic!("seed {HEAD_SEED:?}: case {case} could not be generated: {error}")
                })
                .current()
        })
        .collect()
}

/// The floor of the weight interval: the share a head of 0 keeps, which is the smallest
/// share any weight keeps. Read off the helper rather than restated, so the suite
/// asserts the INTERVAL and not the number chosen for its lower end.
fn weight_floor() -> f64 {
    scoring::weight(0)
}

/// Assert the two half-open intervals one head has to land in.
fn assert_in_the_half_open_intervals(case: &str, head: u64) {
    let unit = scoring::unit_interval(head);
    assert!(
        (0.0..1.0).contains(&unit),
        "case {case} (head {head}): the unit value lands in [0.0, 1.0), got {unit:?}"
    );
    let weight = scoring::weight(head);
    let floor = weight_floor();
    assert!(
        weight >= floor && weight < 1.0,
        "case {case} (head {head}): the weight lands in [{floor:?}, 1.0), got {weight:?}"
    );
}

#[test]
fn every_boundary_head_stays_inside_the_half_open_intervals() {
    let floor = weight_floor();
    assert!(
        floor > 0.0 && floor < 1.0,
        "the weight floor is a share strictly between none and all of base_score, got {floor:?}"
    );
    assert_eq!(
        scoring::unit_interval(0),
        0.0,
        "the smallest head reads as the closed end of the unit interval, got {:?}",
        scoring::unit_interval(0)
    );

    let heads = boundary_heads();
    for (case, head) in &heads {
        assert_in_the_half_open_intervals(case, *head);
    }

    // The read is monotone: a larger head never reads as a smaller unit value, which is
    // what makes the largest head the only one that could reach the open end.
    let mut sorted: Vec<u64> = heads.iter().map(|(_, head)| *head).collect();
    sorted.sort_unstable();
    sorted.dedup();
    for pair in sorted.windows(2) {
        let (lower, higher) = (
            scoring::unit_interval(pair[0]),
            scoring::unit_interval(pair[1]),
        );
        assert!(
            lower <= higher,
            "case heads {} and {}: a larger head may not read as a smaller unit value, got \
             {lower:?} and {higher:?}",
            pair[0],
            pair[1]
        );
    }

    // The largest head of all is the supremum of the read, and it is still below 1.0.
    let largest = scoring::unit_interval(u64::MAX);
    for (case, head) in &heads {
        let unit = scoring::unit_interval(*head);
        assert!(
            unit <= largest,
            "case {case} (head {head}): no head reads above the largest head's {largest:?}, \
             got {unit:?}"
        );
    }
    assert!(
        largest < 1.0 && scoring::weight(u64::MAX) < 1.0,
        "the largest head reads as {largest:?} with weight {:?}; both are below the open end",
        scoring::weight(u64::MAX)
    );
}

#[test]
fn every_drawn_head_stays_inside_the_half_open_intervals() {
    for (case, head) in drawn_heads().into_iter().enumerate() {
        assert_in_the_half_open_intervals(&format!("seed {HEAD_SEED:?} case {case}"), head);
    }
}

#[test]
fn every_seeded_affinity_stays_inside_the_unit_interval() {
    // Seed-part sequences spanning the forms a part can take: none at all, an empty
    // part, parts that could imitate one another's boundary, bytes outside ASCII, a
    // long part, and many parts.
    let long = "x".repeat(4096);
    let rows: Vec<(&str, Vec<&str>)> = vec![
        ("no parts", vec![]),
        ("one empty part", vec![""]),
        ("two empty parts", vec!["", ""]),
        ("a plain pair", vec!["campaign", "user-1"]),
        ("the same bytes split differently", vec!["ab", "c"]),
        ("and the other way round", vec!["a", "bc"]),
        ("a part carrying the framing bytes", vec!["3:abc", "1:d"]),
        ("non-ASCII parts", vec!["ünicode", "日本語"]),
        ("a long part", vec![long.as_str()]),
        (
            "many parts",
            vec!["a", "b", "c", "d", "e", "f", "g", "h", "i", "j"],
        ),
    ];
    for (case, parts) in rows {
        let affinity = scoring::affinity(&parts);
        assert!(
            (0.0..1.0).contains(&affinity),
            "case {case}: affinity lands in [0.0, 1.0), got {affinity:?}"
        );
    }

    // And over a whole sweep of seeded users and entries, which is the shape the
    // operations seed with.
    for user in 0..64 {
        for entry in 0..8 {
            let (user, entry) = (format!("user-{user}"), format!("item-{entry}"));
            let parts = [
                "arn:aws:personalize:us-east-1:000000000000:campaign/interval",
                user.as_str(),
                "",
                entry.as_str(),
            ];
            let affinity = scoring::affinity(&parts);
            assert!(
                (0.0..1.0).contains(&affinity),
                "case {user}/{entry}: affinity lands in [0.0, 1.0), got {affinity:?}"
            );
        }
    }
}

/// An equally popular catalog of `size` Items: every entry carries the SAME popularity,
/// so the shares a response reports are decided by the user-specific weights alone.
fn equally_popular_items(size: usize) -> Vec<Item> {
    (0..size)
        .map(|index| Item::new(format!("item-{index}"), 1.0))
        .collect()
}

/// An equally popular catalog of `size` Actions.
fn equally_popular_actions(size: usize) -> Vec<Action> {
    (0..size)
        .map(|index| Action::new(format!("action-{index}"), 1.0))
        .collect()
}

/// The ARN of the campaign one row reads.
fn campaign_arn(name: &str) -> String {
    format!("arn:aws:personalize:us-east-1:000000000000:campaign/{name}")
}

/// The open bounds a reported share of an equally popular catalog of `size` entries has
/// to land strictly inside, derived from the weight interval `[floor, 1.0)`: the share
/// is `w / sum(w)`, which is largest when this entry's weight approaches 1.0 while every
/// other sits at the floor, and smallest the other way round.
fn open_share_bounds(size: usize) -> (f64, f64) {
    let floor = weight_floor();
    let others = (size - 1) as f64;
    (floor / (floor + others), 1.0 / (1.0 + floor * others))
}

#[tokio::test]
async fn an_equally_popular_catalog_reports_shares_inside_the_weight_bounds() {
    let emulator = Emulator::new();
    let engine = &*emulator.engine;

    // The rows differ along what the rule generalizes over: which operation serves the
    // request, how many equally popular entries the catalog holds, and which user the
    // request personalizes for.
    let sizes = [2_usize, 3, 8];
    for size in sizes {
        for (name, recipe) in [
            (
                format!("interval-ranking-{size}"),
                RecipeType::PersonalizedRanking,
            ),
            (
                format!("interval-user-{size}"),
                RecipeType::UserPersonalization,
            ),
        ] {
            assert!(
                registry::register_campaign(
                    engine,
                    Campaign::new(
                        campaign_arn(&name),
                        name.clone(),
                        recipe,
                        equally_popular_items(size),
                    ),
                ),
                "case {name}: the campaign seam must register the campaign"
            );
        }
        let actions = format!("interval-actions-{size}");
        assert!(
            registry::register_campaign(
                engine,
                Campaign::new_actions(
                    campaign_arn(&actions),
                    actions.clone(),
                    equally_popular_actions(size),
                ),
            ),
            "case {actions}: the campaign seam must register the actions campaign"
        );
    }

    for size in sizes {
        let (lower, upper) = open_share_bounds(size);
        assert!(
            lower < upper,
            "case size {size}: the derived bounds must be an interval, got ({lower:?}, {upper:?})"
        );
        let every_id: Vec<String> = (0..size).map(|index| format!("item-{index}")).collect();
        for user in ["user-1", "user-2", "user-33", "user-512"] {
            let rows: Vec<(String, &str, Value, &str)> = vec![
                (
                    format!("ranking of {size} entries for {user}"),
                    PERSONALIZE_RANKING,
                    json!({
                        "campaignArn": campaign_arn(&format!("interval-ranking-{size}")),
                        "userId": user,
                        "inputList": every_id,
                    }),
                    "personalizedRanking",
                ),
                (
                    format!("recommendations of {size} entries for {user}"),
                    RECOMMENDATIONS,
                    json!({
                        "campaignArn": campaign_arn(&format!("interval-user-{size}")),
                        "userId": user,
                        "numResults": size,
                    }),
                    "itemList",
                ),
                (
                    format!("action recommendations of {size} entries for {user}"),
                    ACTION_RECOMMENDATIONS,
                    json!({
                        "campaignArn": campaign_arn(&format!("interval-actions-{size}")),
                        "userId": user,
                        "numResults": size,
                    }),
                    "actionList",
                ),
            ];
            for (case, route, body, member) in rows {
                let response = emulator.ok(route, body).await;
                let reported = scores(&response, member);
                assert_eq!(
                    reported.len(),
                    size,
                    "case {case}: expected {size} scored entries, got {reported:?}"
                );
                assert_sums_to_one(&case, &reported);
                for score in &reported {
                    assert!(
                        *score > lower && *score < upper,
                        "case {case}: an equally popular entry's share lands strictly inside \
                         ({lower:?}, {upper:?}) — the open bounds the weight interval implies — \
                         got {score:?} in {reported:?}"
                    );
                }
            }
        }
    }
}
