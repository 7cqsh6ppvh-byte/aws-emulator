Issue-Severity: LOW
Issue-Gap-Class: error-response
Issue-Commit: 80aeeba263a625959afe87f5d1562655beeeaed6

# The metadataColumns "metadata not enabled" refusal is free text, not the constraint clause every other metadataColumns requirement is stated as

_Filed: 2026-12-06T16:34:00Z_
_Operation: GetRecommendations | Class: error-response_

> _Note: this issue was identified against the code base at commit `80aeeba263a625959afe87f5d1562655beeeaed6`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

This crate states ONE dialect for a requirement a HANDLER measures a request member against: `Value at '<member path>' failed to satisfy constraint: <requirement>`, produced from one place (`Denied::constraint`). Three of the four `metadataColumns` requirements go through it — the documented map key, the documented 10-column cap, and "the column is not in the Items dataset". The fourth, "metadata in recommendations has to have been enabled on the campaign or recommender", is answered with a free-text `Denied::invalid` sentence that names no member path and carries no constraint clause at all — three lines above the sibling branch in the SAME function that does use the clause.

So the one member `metadataColumns` comes back two ways for two requirements of the same kind (both resource-dependent, both decided inside `metadata_columns_in_catalog`): a client that lifts `Value at '<path>' failed to satisfy constraint:` out of the message gets the member and the requirement for a bad column name and nothing at all for a campaign without metadata enabled. That is exactly the drift `Denied::constraint`'s own doc and the crate's own `constraint_clause_value_withholding` suite say cannot happen.

The divergent branch is reached from both `GetRecommendations` and `GetPersonalizedRanking`, and no test in the crate exercises it, which is why it survived the earlier pass that converted the other three clauses to `Denied::constraint`.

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
    /// and the same member cannot come back quoting the value under one requirement and
    /// withholding it under another.
```

The same rule restated by the suite that owns it — `tests/all/constraint_clause_value_withholding.rs:6-18`:
```
//! The rule, over every constraint class and every member that carries one: a clause names
//! the offending MEMBER PATH and the requirement the value broke — `Value at '<path>'
//! failed to satisfy constraint: <requirement>` — and states no byte of the value the
//! request sent. ... and a requirement a HANDLER checks — a documented bound the model
//! does not carry, a documented map key, a column the resolved Items dataset has to carry —
//! is the same statement about the same request member, so it is stated the same way.
//!
//! So one member cannot come back two ways
```

Both sides, in ONE function — `src/state.rs:1204-1218`:
```
    if !metadata_enabled {
        return Err(Denied::invalid(
            "metadataColumns was provided but metadata in recommendations is not enabled for this \
             resource"
                .to_string(),
        ));
    }
    let mut columns: Vec<String> = Vec::new();
    for column in requested {
        if !columns_in_catalog.contains(column) {
            return Err(Denied::constraint(
                METADATA_COLUMNS_PATH,
                "the column is not in the Items dataset",
            ));
        }
```
(and the function's own doc at `src/state.rs:1192-1194` groups the two as one class: "These are the `metadataColumns` rules that cannot be answered from the request: metadata in recommendations has to have been enabled on the campaign or recommender, and the columns come 'from your Items dataset'.")

Call sites: `src/ops/get_recommendations.rs:328-333`
```
        let metadata_columns = registry::metadata_columns_in_catalog(
            requested_metadata,
            resolved.metadata_enabled,
            &registry::catalog_columns(&catalog),
        )
        .map_err(deny)?;
```
and `src/ops/get_personalized_ranking.rs:307-312` (the identical call with `campaign.metadata_enabled`).

Test coverage: the clause form IS pinned — `tests/all/constraint_clause_value_withholding.rs:285` and `:300` carry rows whose `requirement` is `"the column is not in the Items dataset"`, and `tests/all/request_only_refusal_order.rs:917` asserts `refusal.message.contains("not in the Items dataset")`. The `!metadata_enabled` branch has NO coverage at all: every campaign the metadata suites register is built `.with_metadata_enabled()` (`tests/all/constraint_clause_value_withholding.rs:67-68`, `tests/all/request_only_refusal_order.rs:100`, `tests/all/metadata_member_presence.rs:87`, `tests/all/inference.rs:94`), and a repo-wide grep of `tests/` for `is not enabled` / `metadata in recommendations is not` returns no match. So nothing pins the divergent wording.

## Steps to Reproduce

1. Read `src/state.rs:816-834` and `tests/all/constraint_clause_value_withholding.rs:6-18`: a requirement this service's handler measures a request member against is stated as `Value at '<member path>' failed to satisfy constraint: <requirement>`, from one place, so one member cannot come back two ways.
2. Register a `USER_PERSONALIZATION` campaign through `registry::register_campaign` WITHOUT `Campaign::with_metadata_enabled()`, over an Items catalog whose rows carry a `GENRE` column.
3. POST `/recommendations` with `{"campaignArn": "<that campaign>", "userId": "user-1", "numResults": 5, "metadataColumns": {"ITEMS": ["GENRE"]}}`. `src/state.rs:1204-1210` answers HTTP 400 `InvalidInputException` with `metadataColumns was provided but metadata in recommendations is not enabled for this resource` — no `Value at 'metadataColumns' failed to satisfy constraint:` clause, no member path.
4. Register the same campaign WITH `.with_metadata_enabled()` and POST the same request with `"metadataColumns": {"ITEMS": ["DIRECTOR"]}` (a column no catalog row carries). `src/state.rs:1213-1218` answers the same code and status with `Value at 'metadataColumns' failed to satisfy constraint: the column is not in the Items dataset`.
5. Compare the two: the same member, the same error code, the same function, two dialects — and the first of the two is the one no test in `tests/all/` reaches.
