Issue-Severity: LOW
Issue-Gap-Class: wrong-behavior
Issue-Commit: e14ca395aac5e1aad60bfe1ef7948ccc8cf51b72

# scoring::affinity can return exactly 1.0, breaking the [0.0, 1.0) bound its own comment says it cannot leave

_Filed: 2026-12-06T05:33:11Z_
_Operation: GetPersonalizedRanking | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `e14ca395aac5e1aad60bfe1ef7948ccc8cf51b72`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

Every reported prediction score of this service is computed through `scoring::Seed::relevance` -> `relevance` -> `affinity`. `affinity` is documented to return a value in the half-open interval `[0.0, 1.0)`, and the inline comment under it states WHY the quotient cannot reach 1.0 — the denominator `u64::MAX as f64 + 1.0` is exactly 2^64. That reasoning accounts for the denominator only: the NUMERATOR is also converted to `f64`, and that conversion rounds. Near 2^64 the f64 spacing is 2^11 = 2048, so the largest representable value below 2^64 is 2^64-2048; every `u64` in `[2^64-1024, 2^64-1]` (1024 values, including `u64::MAX`, and the midpoint rounds to even = 2^64) converts to exactly 2^64. For such a digest head the quotient is 2^64/2^64 = 1.0, i.e. `affinity` returns 1.0 — the one value its doc comment excludes.

The consequence propagates one line further: `relevance` computes `weight = FLOOR_WEIGHT + (1.0 - FLOOR_WEIGHT) * affinity(parts)`, whose own doc states "The weight lands in `[FLOOR_WEIGHT, 1.0)`". With `affinity` = 1.0 the weight is exactly 1.0, so that documented half-open range is broken too.

There is no incorrect response here (a weight of 1.0 simply scores the entry at its full `base_score`, and `normalize_by` still produces a share in [0,1]), so the defect is the stated invariant and the comment's stated reason being wrong, not a wrong recommendation list. Filed LOW for that reason: the fix is to make the code match the documented interval (or the comment match the code), not to change any response.

## Evidence

The documented invariant and the reason the comment gives for it, both in the same file:

services/service-com-amazonaws-personalizeruntime-amazonpersonalizeruntime/src/state/scoring.rs:94-101
```
/// A stable value in `[0.0, 1.0)` derived from `parts`.
pub fn affinity(parts: &[&str]) -> f64 {
    let digest = digest(parts);
    let mut head = [0_u8; 8];
    head.copy_from_slice(&digest[..8]);
    // `u64::MAX + 1` as f64 is exact (2^64), so the quotient stays below 1.0.
    u64::from_be_bytes(head) as f64 / (u64::MAX as f64 + 1.0)
}
```
The comment reasons about the denominator (`u64::MAX as f64 + 1.0` == 2^64) but not about `u64::from_be_bytes(head) as f64`, which rounds to 2^64 for every head in [2^64-1024, 2^64-1] — so the quotient is exactly 1.0, not "below 1.0".

The second documented range the same value breaks, one function above:

services/service-com-amazonaws-personalizeruntime-amazonpersonalizeruntime/src/state/scoring.rs:72-79, 112-115
```
/// The weight lands in `[FLOOR_WEIGHT, 1.0)`, so a strictly more popular entry can
/// still be out-ranked for a given user (that is personalization) ...
const FLOOR_WEIGHT: f64 = 0.5;
...
fn relevance(base_score: f64, parts: &[&str]) -> f64 {
    let weight = FLOOR_WEIGHT + (1.0 - FLOOR_WEIGHT) * affinity(parts);
    base_score.max(0.0) * weight
}
```

The path from this operation's handler into that helper:

services/service-com-amazonaws-personalizeruntime-amazonpersonalizeruntime/src/ops/get_personalized_ranking.rs:343-361
```
        let seed = scoring::Seed::with_context(
            &campaign.arn,
            &input.user_id,
            input.context.as_ref(),
        );
...
        let ranked = scoring::ranked_by(
            catalog.iter(),
            &seed,
            ...
```
and scoring.rs:361 `let score = seed.relevance(entry.base_score(), entry.entry_id());`.

Test coverage: the crate's score invariants are pinned by `tests/all/score_denominator.rs` and `tests/all/support.rs:373-403`, which assert only `(0.0..=1.0).contains(score)` and the sum — i.e. the CLOSED interval — so no existing test pins (or would change under) the half-open bound the two comments above state.

## Steps to Reproduce

1. Read `services/service-com-amazonaws-personalizeruntime-amazonpersonalizeruntime/src/state/scoring.rs:94-101`: the doc states the result is in `[0.0, 1.0)` and the comment states the quotient "stays below 1.0" because the denominator is exactly 2^64.
2. Evaluate the expression for a digest whose first 8 big-endian bytes are `0xFFFFFFFFFFFFFFFF` (or any value >= 2^64-1024): `u64::from_be_bytes(head) as f64` rounds to 2^64, because the f64 spacing in [2^63, 2^64) is 2048 and the nearest representable neighbours are 2^64-2048 and 2^64.
3. Divide by `u64::MAX as f64 + 1.0`, which is also exactly 2^64 — the quotient is 1.0, the value the doc and the comment both exclude.
4. Follow it into `relevance` (scoring.rs:112-115): `weight = 0.5 + 0.5 * 1.0 = 1.0`, outside the `[FLOOR_WEIGHT, 1.0)` range documented at scoring.rs:72-79.
5. Observe that `tests/all/support.rs:376-393` only asserts the closed interval `[0.0, 1.0]` for reported scores, so the broken half-open invariant is unpinned.
