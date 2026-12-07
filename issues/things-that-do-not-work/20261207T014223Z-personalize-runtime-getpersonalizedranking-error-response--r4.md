Issue-Severity: LOW
Issue-Gap-Class: error-response
Issue-Commit: 16d01b303b70106aa8b64adf55a85b81d4ab68be

# The inputList documented-maximum refusal is a bespoke "Length of 'inputList'…" sentence, not the one constraint clause this crate states for a handler-checked bound

_Filed: 2026-12-07T01:42:23Z_
_Operation: GetPersonalizedRanking | Class: error-response_

> _Note: this issue was identified against the code base at commit `16d01b303b70106aa8b64adf55a85b81d4ab68be`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

This crate states ONE dialect for a requirement a HANDLER measures a request member against — `Value at '<member path>' failed to satisfy constraint: <requirement>` — produced from one place (`Denied::constraint`), and names "a documented bound the model does not carry" as the first member of that class.

The two operations that carry a metadata-bounded member read their maximum off the SAME doc sentence through the SAME helper (`metadata_bounded_max`, whose doc says "one request means one bound in both"): `GetRecommendations$numResults` and `GetPersonalizedRanking$inputList`. `numResults` past that maximum is refused through `Denied::constraint` (`num_results_outside`), so the clause names the member path and the requirement in the boundary's own dialect. `inputList` past the very same maximum is refused through a second, bespoke sentence (`too_long`, built on `Denied::invalid`): `Length of 'inputList' cannot be greater than 500`. It carries no `Value at '<path>' failed to satisfy constraint:` clause and no member path in that form, so a client that lifts the clause out of the message gets the member and the requirement for `numResults` and nothing at all for `inputList` — two dialects from one service for two readings of one documented bound.

The crate's own constraint-clause suite confirms the omission rather than justifying it: its header claims to enumerate "Every constraint class of this service that a request can break", and it lists `numResults` (modelled minimum and documented maximum, including the lower metadata maximum) plus the three `metadataColumns` requirements — the `inputList` documented maximum, the only other handler-checked documented bound in the crate, has no row there at all. Nothing in the crate states a reason for the second dialect (no comment claims it is AWS's recorded wording, unlike `Denied::invalid_arn`, which the earlier pass explicitly scoped out as recorded-and-pinned).

## Evidence

The rule, from `Denied::constraint`'s own doc — `services/service-com-amazonaws-personalizeruntime-amazonpersonalizeruntime/src/state.rs:816-834`:
```
    /// The refusal for a value a HANDLER measured against a requirement — a documented
    /// bound the model does not carry, or a documented map key — stated as a
    /// constraint-violation clause: the member path and the requirement the value broke,
    /// and no byte of the value the request sent.
    ...
    /// A requirement checked in a handler is the same statement about the same request
    /// member, so it is stated the same way and from ONE place: a client that lifts the clause
    /// out of the message reads one dialect whichever side of the boundary refused its value,
```

Side A — `numResults` past the documented maximum goes through that one place, `src/state.rs:1048-1051` and `src/state.rs:1060-1065`:
```
    if requested > max {
        return Err(num_results_outside(ViolationKind::MaxValue(max.to_string())));
    }
...
fn num_results_outside(kind: ViolationKind) -> Denied {
    Denied::constraint(
        NUM_RESULTS_PATH,
        &::service_common::validation_message::requirement(kind),
    )
}
```

Side B — `inputList` past the SAME maximum gets its own sentence, `src/state.rs:1142-1151`:
```
/// The refusal for a list member carrying more entries than the documented maximum
/// that applies to this request: `Length of '<member>' cannot be greater than <max>`.
...
pub fn too_long(member: &str, max: usize) -> Denied {
    Denied::invalid(format!(
        "Length of '{member}' cannot be greater than {max}"
    ))
}
```

The two bounds are ONE reading of ONE doc sentence — `src/state.rs:1117-1123` (`metadata_bounded_max`):
```
/// The maximum a request's result or input list may carry, from the one doc sentence
/// that states both: [`MAX_NUM_RESULTS_WITH_METADATA`] when the request includes
/// metadata in recommendations, [`MAX_NUM_RESULTS`] otherwise
/// (`GetRecommendationsRequest$numResults` /
/// `GetPersonalizedRankingRequest$inputList` docs). The one reading of `metadataColumns`
/// both metadata-bounded operations bound their member with, so one request means one
/// bound in both.
```

The call sites: `src/ops/get_personalized_ranking.rs:238-242`
```
        let max_input_list =
            registry::metadata_bounded_max(input.metadata_columns.as_ref()).map_err(deny)?;
        if input.input_list.len() > max_input_list {
            return Err(deny(registry::too_long("inputList", max_input_list)));
        }
```
against `src/ops/get_recommendations.rs:264-271`
```
        let max_num_results =
            registry::metadata_bounded_max(input.metadata_columns.as_ref()).map_err(deny)?;
        let num_results = registry::effective_num_results(
            input.num_results,
            registry::DEFAULT_NUM_RESULTS,
            max_num_results,
        )
        .map_err(deny)?;
```

Test coverage, which pins both dialects side by side with no stated reason for the second. The constraint dialect is declared the only one — `tests/all/request_only_refusal_order.rs:156-165`:
```
/// The refusal for `numResults` past the maximum that applies to the request: the member
/// path and the bound it broke, and no byte of the value the caller sent — the one
/// constraint-clause dialect this service states, in a handler exactly as at its boundary
/// (`constraint_clause_value_withholding.rs` owns that rule).
fn num_results_past(max: usize) -> String {
    format!(
        "Value at 'numResults' failed to satisfy constraint: Member must have value \
         less than or equal to {max}"
    )
}
```
and the same file hands the sibling member the other dialect — `tests/all/request_only_refusal_order.rs:494-502`:
```
/// The refusal the bounded member of `route` earns past the maximum `max`: the member
/// path and the bound, in neither case the size the request sent.
fn past_the_bound(route: &str, max: usize) -> String {
    match route {
        RECOMMENDATIONS => num_results_past(max),
        PERSONALIZE_RANKING => format!("Length of 'inputList' cannot be greater than {max}"),
```
(also `tests/all/refusal_wording.rs:640`, `tests/all/empty_input_list_entries.rs:514`, `tests/all/repeated_input_list_ids.rs:517`).

The suite that owns the rule claims to cover every class and omits this one — `tests/all/constraint_clause_value_withholding.rs:6-13`:
```
//! The rule, over every constraint class and every member that carries one: a clause names
//! the offending MEMBER PATH and the requirement the value broke — `Value at '<path>'
//! failed to satisfy constraint: <requirement>` — and states no byte of the value the
//! request sent. ... and a requirement a HANDLER checks — a documented bound the model
//! does not carry, a documented map key, a column the resolved Items dataset has to carry —
//! is the same statement about the same request member, so it is stated the same way.
```
and `tests/all/constraint_clause_value_withholding.rs:121-125`:
```
/// Every constraint class of this service that a request can break, on both sides of the
/// boundary: the modelled `@range` minimum of `numResults`, the documented maximum of the
/// same member on two operations and under the lower maximum a metadata request gets, the
/// documented `metadataColumns` key, its documented column cap, and a column the resolved
/// Items dataset does not carry.
```
A grep of that file for `inputList` returns only two rows that merely supply the required member for a `metadataColumns` case (`:233`, `:264`) — no row asserts the `inputList` bound's clause.

## Steps to Reproduce

1. Read `src/state.rs:816-834` and `tests/all/constraint_clause_value_withholding.rs:6-13`: a requirement a handler measures a request member against — explicitly including "a documented bound the model does not carry" — is stated as `Value at '<member path>' failed to satisfy constraint: <requirement>`, from ONE place, so one requirement class cannot come back two ways.
2. Read `src/state.rs:1117-1123`: `numResults`'s maximum and `inputList`'s maximum are the SAME reading of the SAME doc sentence, produced by one helper.
3. Register an ACTIVE `USER_PERSONALIZATION` campaign and POST `/recommendations` with `{"campaignArn": "<it>", "userId": "user-1", "numResults": 501}`: `src/state.rs:1048-1065` answers HTTP 400 `InvalidInputException` with `Value at 'numResults' failed to satisfy constraint: Member must have value less than or equal to 500`.
4. Register an ACTIVE `PERSONALIZED_RANKING` campaign and POST `/personalize-ranking` with `{"campaignArn": "<it>", "userId": "user-1", "inputList": [<501 ids>]}`: `src/ops/get_personalized_ranking.rs:240-242` answers the same code and status with `Length of 'inputList' cannot be greater than 500` — no `Value at '<path>' failed to satisfy constraint:` clause, no member path in that dialect.
5. Compare the two: one doc sentence, one bound helper, one error code, two dialects — and the `inputList` form is the one the crate's own "every constraint class" suite has no row for.
