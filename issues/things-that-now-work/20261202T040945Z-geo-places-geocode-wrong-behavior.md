Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 1ef9b350e9de0aefeef508aa8f36f06aed2a747c

# A blank QueryText is refused with Reason "Missing" naming a member the request supplied

_Filed: 2026-12-02T04:09:45Z_
_Operation: Geocode | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `1ef9b350e9de0aefeef508aa8f36f06aed2a747c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

Geocode trims `QueryText` and, when the trimmed text is empty, treats the member as though it had never been sent: the handler refuses the request with `REASON_MISSING` and the message "At least one of the following fields must be set: 'QueryText', 'QueryComponents'.", naming both members in the `FieldList`. But the request DID set `QueryText` (a whitespace value satisfies the member's modelled `@length 1..200`), so the reason is wrong twice over: the model defines `Missing` as "The required input is missing", and this crate's own `violation_reason` restates that an absent `@required` member is the only thing `Missing` covers.

The crate states the opposite rule for the same input in its sibling handlers: Autocomplete and Suggest both say a query that "spells no word at all (separators only)" "matches no record" and answers "an empty `ResultItems`, never a refusal the model does not declare" — pinned by Autocomplete's own test for the exact value `"   "`.

Geocode is also inconsistent with itself: the discard is keyed on `str::trim`, so only WHITESPACE-only text is treated as unsent. A punctuation-only query (`"."`) passes the `is_empty()` test, reaches `state.text_candidates(".")` and — because `score_against` returns `None` for an empty token list — is answered 200 with an empty `ResultItems`. Two queries that both spell no word get opposite answers (400 Missing vs 200 empty) purely on which separator characters the caller typed.

## Evidence

Handler — services/service-com-amazonaws-geoplaces-placesservice/src/ops/geocode.rs:227-238:
```
        let query_text = input.query_text.as_deref().unwrap_or_default().trim();
        let components = supplied_components(input.query_components.as_ref());
        if query_text.is_empty() && components.is_empty() {
            return Err(GeocodeErrorModeled::ValidationException(
                crate::state::validation_exception_for(
                    crate::state::REASON_MISSING,
                    &["QueryText", "QueryComponents"],
                    crate::state::at_least_one_of(&["QueryText", "QueryComponents"]),
                ),
            )
            .into());
        }
```
(`at_least_one_of` → "At least one of the following fields must be set: {}.", state.rs:2535-2540; `validation_exception_for` copies that message into every named `FieldList` entry, state.rs:2423-2437.)

Smithy, `ValidationExceptionReason` member `MISSING` (smithy_query shape=ValidationExceptionReason): doc "The required input is missing.", value "Missing".

The crate's own statement of what that reason is for — services/service-com-amazonaws-geoplaces-placesservice/src/state.rs:2740-2748:
```
/// An absent `@required` member is the reason the model documents as "the
/// required input is missing"; every other violation is a value the service
/// read and found outside its declared rule, which is a field validation
/// failure.
pub fn violation_reason(violation: &::smithy_server_runtime::Violation) -> &'static str {
    match &violation.kind {
        ::smithy_server_runtime::ViolationKind::MissingRequiredMember => REASON_MISSING,
        _ => REASON_FIELD_VALIDATION_FAILED,
```
Geocode's `QueryText` is not even `@required` (smithy_query operation=Geocode: `"QueryText": {"target": "SensitiveString", "length": {"min": 1, "max": 200}}`, no `required`), and here it was supplied.

The sibling rule this path breaks — services/service-com-amazonaws-geoplaces-placesservice/src/ops/autocomplete.rs:229-233: "A query that satisfies that length but spells no word at all (separators only) names no term to complete, so it matches no record and completes to nothing — which is an empty `ResultItems`, never a refusal the model does not declare nor the catalog unfiltered." — and services/service-com-amazonaws-geoplaces-placesservice/src/ops/suggest.rs:240-244, worded the same way.

Why a punctuation-only Geocode query is answered 200 instead — services/service-com-amazonaws-geoplaces-placesservice/src/state.rs:2285-2288: `if query_tokens.is_empty() { return None; }`.

Test coverage: the only row for this message is `geocode-no-query` with `body: Some(json!({"MaxResults": 5}))` — QueryText ABSENT — at tests/all/catalog_coverage_and_position_resolution.rs:1073-1080; the blank-but-present case is untested, while tests/all/autocomplete_completions.rs:771-780 pins the 200-with-no-items answer for `"   "` on Autocomplete.

## Steps to Reproduce

1. POST /v2/geocode with {"QueryText": "   "} (present, satisfies the modelled @length 1..200).
2. Observe HTTP 400 ValidationException with reason "Missing" and Message "At least one of the following fields must be set: 'QueryText', 'QueryComponents'.", naming a member the request supplied — while the model defines Missing as "The required input is missing".
3. POST /v2/geocode with {"QueryText": "."} — observe HTTP 200 with an empty ResultItems, so the same word-less query is answered two different ways by the same handler.
4. POST /v2/autocomplete with {"QueryText": "   "} — observe HTTP 200 with an empty ResultItems, the rule autocomplete.rs:229-233 states and tests/all/autocomplete_completions.rs:771 pins.
