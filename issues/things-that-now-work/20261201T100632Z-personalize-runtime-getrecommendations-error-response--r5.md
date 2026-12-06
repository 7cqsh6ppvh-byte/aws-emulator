Issue-Severity: LOW
Issue-Gap-Class: error-response
Issue-Commit: 3b6d675e832baaaba666ab8dedc554583bd7d8fc

# Handler-side "failed to satisfy constraint" clauses quote the caller's value, which the crate states a refusal of this service never does

_Filed: 2026-12-01T10:06:32Z_
_Operation: GetRecommendations | Class: error-response_

> _Note: this issue was identified against the code base at commit `3b6d675e832baaaba666ab8dedc554583bd7d8fc`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

This crate states ONE rule for how it words a constraint-violation clause, and states it twice: the clause names the member path and the requirement and echoes NO byte of the value the caller sent. `src/service.rs` implements that for the boundary refusals by passing `|_| true` to the shared withholding renderer ("this service withholds the value in every clause, whatever constraint the value broke"), and `src/state/filter.rs` repeats the rule as the reason the unorderable-comparison refusal names the parameter instead of its value ("A refusal of this service states no byte of the member it refuses — it names the member path and what the value had to satisfy (`crate::service`)").

Four handler-side refusals in `src/state.rs` copy the boundary's clause TEMPLATE verbatim and then put the caller's value back into it:

* `effective_num_results` -> `Value '<numResults>' at 'numResults' failed to satisfy constraint: Member must have value less than or equal to <max>`;
* `capped_items_columns` -> `Value '<count>' at 'metadataColumns' failed to satisfy constraint: at most 10 columns can be provided`;
* `requested_metadata_columns` -> `Value '<the caller's map key>' at 'metadataColumns' failed to satisfy constraint: the map key must be ITEMS`;
* `metadata_columns_in_catalog` -> `Value '<the caller's column name>' at 'metadataColumns' failed to satisfy constraint: the column is not in the Items dataset`.

The result is that this service answers the SAME clause template two ways for the SAME member and even the SAME requirement sentence: `numResults` below the modelled minimum comes back as `Value at 'numResults' failed to satisfy constraint: Member must have value greater than or equal to 0` (value withheld, pinned by the suite) while `numResults` past the documented maximum comes back as `Value '501' at 'numResults' failed to satisfy constraint: Member must have value less than or equal to 500` (value quoted). A client that lifts the clause out of the message sees two dialects from one service.

Scope note: the registry's ARN sentences (`Denied::invalid_arn` / `Denied::invalid_reference`, `The given campaign ARN is invalid: <arn>`) are AWS's recorded wording for this plane and are pinned as such (`tests/all/request_only_refusal_order.rs:151-154`); they are deliberately NOT part of this finding. Only the four clauses above, which imitate the boundary's `failed to satisfy constraint` template, break the crate's own withholding rule.

## Evidence

The rule, stated at the service seam — `services/service-com-amazonaws-personalizeruntime-amazonpersonalizeruntime/src/service.rs:50-55`:
```
/// The envelope is AWS's (`N validation error(s) detected: ` over one clause per violated
/// constraint, joined with `; `), and two things about a CLAUSE are this service family's own:
///
/// * a clause names the offending MEMBER PATH and the CONSTRAINT it broke and states NO
///   value — `Value at '<path>' failed to satisfy constraint: <requirement>` — neither the
///   bytes a present member submitted nor the `null` an absent member would otherwise be
///   stated with;
```
and enforced there — `src/service.rs:69-73`:
```
fn refused(refusal: &Refusal) -> Option<Refused> {
    // `true` for EVERY member path: this service withholds the value in every clause, whatever
    // constraint the value broke and whether or not the model marks that member `@sensitive`.
    ::service_common::validation_message::aws_validation_refusal_withholding(refusal, |_| true)
}
```
The same rule restated inside the state module — `src/state/filter.rs:685-690`:
```
/// A refusal of this service states no byte of the member it refuses — it names the
/// member path and what the value had to satisfy (`crate::service`) — and the
/// `filterValues` map value is a member the model marks `@sensitive`, so quoting it
/// would put the caller's own secret in the response body and in every log of that
/// response. Nothing is lost: the member, the parameter and the clause are what the
/// caller has to change.
```
The clauses that break it — `src/state.rs:910-915` (reached from `GetRecommendations` at `src/ops/get_recommendations.rs:263-268` and from `GetActionRecommendations` at `src/ops/get_action_recommendations.rs:207-212`):
```
    if requested > max {
        return Err(Denied::invalid(format!(
            "Value '{requested}' at 'numResults' failed to satisfy constraint: Member must have \
             value less than or equal to {max}"
        )));
    }
```
`src/state.rs:960-966`:
```
    if requested.len() > MAX_METADATA_COLUMNS {
        return Err(Denied::invalid(format!(
            "Value '{}' at 'metadataColumns' failed to satisfy constraint: at most \
             {MAX_METADATA_COLUMNS} columns can be provided",
            requested.len()
        )));
    }
```
`src/state.rs:1032-1037`:
```
            if dataset != METADATA_DATASET_ITEMS {
                return Err(Denied::invalid(format!(
                    "Value '{dataset}' at 'metadataColumns' failed to satisfy constraint: the map \
                     key must be {METADATA_DATASET_ITEMS}"
                )));
            }
```
`src/state.rs:1067-1071`:
```
        if !columns_in_catalog.contains(column) {
            return Err(Denied::invalid(format!(
                "Value '{column}' at 'metadataColumns' failed to satisfy constraint: the column is \
                 not in the Items dataset"
            )));
```
Both dialects are pinned side by side by the suite, with no stated reason for the echo. Value WITHHELD (boundary) — `tests/all/request_only_refusal_order.rs:970-975`:
```
/// The clause the BOUNDARY answers for such a value — one validation error naming the
/// member and the requirement, and quoting no value
/// (`refusal_wording.rs` owns that wording).
const MODELLED_RANGE_CLAUSE: &str = "1 validation error detected: Value at 'numResults' failed \
                                     to satisfy constraint: Member must have value greater than \
                                     or equal to 0";
```
Value QUOTED (handler) — `tests/all/request_only_refusal_order.rs:156-162`:
```
/// The refusal for `numResults` past the maximum that applies to the request.
fn num_results_past(requested: usize, max: usize) -> String {
    format!(
        "Value '{requested}' at 'numResults' failed to satisfy constraint: Member must have value \
         less than or equal to {max}"
    )
}
```
and `tests/all/request_only_refusal_order.rs:175-189` for the two `metadataColumns` clauses (`metadata_key_past`, `metadata_columns_past`).

## Steps to Reproduce

1. Read `src/service.rs:50-55` and `src/service.rs:69-73`: this service's constraint clause is declared to name the member path and the requirement and to state NO value, for EVERY member path and every constraint class.
2. Read `src/state/filter.rs:685-690`: the same rule again — "A refusal of this service states no byte of the member it refuses".
3. POST `/recommendations` with `{"campaignArn": "<an ACTIVE campaign>", "userId": "user-1", "numResults": -1}`: the boundary answers `1 validation error detected: Value at 'numResults' failed to satisfy constraint: Member must have value greater than or equal to 0` — the value withheld (pinned by `tests/all/request_only_refusal_order.rs:970-1008`).
4. POST the same request with `"numResults": 501`: `src/state.rs:910-915` answers `Value '501' at 'numResults' failed to satisfy constraint: Member must have value less than or equal to 500` — the same member, the same clause template, the caller's value quoted back.
5. POST with `"metadataColumns": {"USERS": ["GENRE"]}` and with an 11-column `ITEMS` list: `src/state.rs:1032-1037` and `src/state.rs:960-966` likewise quote the caller's map key and column count inside the same template.
