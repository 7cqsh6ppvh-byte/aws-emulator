Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: 39f80bc6ad0d8ad84b0ff67845074de154ff5bb7

# The modelled ValidationException is assembled twice in this crate — once in state.rs for hand-applied @patterns, once in service/validation.rs for the boundary walk

_Filed: 2026-12-06T05:31:50Z_
_Operation: CreateEmailContact | Class: maintainability_

> _Note: this issue was identified against the code base at commit `39f80bc6ad0d8ad84b0ff67845074de154ff5bb7`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

This crate builds the SAME answer in two places: the modelled `ValidationException` for a set of `aws_smithy_schema_server::Violation`s — the framework envelope as its `message`, the `@required` `reason` set to `VALIDATION_REASON_FIELD`, and a `fieldList` of one `ValidationExceptionField { name: <violation path>, message: validation_message::requirement(<kind>) }` per violation, all capped at `service_common::validation::MAX_VIOLATIONS`.

Copy 1 is `crate::state::pattern_validation_failure`, reached from `CreateEmailContact` (and `TagResource`/`UntagResource`) through `crate::state::refuse_pattern_violations` for the three `@pattern`s this service applies by hand. Copy 2 is `crate::service::validation::boundary_exception`, used by the `ModelledValidation` front for every constraint the centralized walk applies.

Both copies exist to produce the identical shape — each one's own doc says so explicitly (quoted below) — so the two can drift, and they already have along the route they take to the `message`: copy 2 goes through `validation::refused`, which first asks `service_common::validation_message::property_count_refusal` and then withholds values per violation; copy 1 calls `service_common::validation_message::envelope_over` directly and carries a THIRD rendering as its fallback (`::aws_smithy_schema_server::envelope`). A correction to one route — the property-count branch, the withholding predicate, the clause cap — reaches only one of the two refusals this service answers for a `@pattern`.

The fix is a delegation, not a behaviour change: `pattern_validation_failure` already materialises `Vec<Violation>` (path, `ViolationKind::Pattern(unanchored(pattern))`, `value: None`, `sensitive: true`), which is exactly `boundary_exception`'s input, and `boundary_exception` is `pub(crate)` in the same crate. Responses stay byte-identical: `Violation::message()` short-circuits on `sensitive: true` to the `Value at '<path>' …` form (vendor/smithy-schema-server/src/constraints.rs:169-174) which is the same form copy 2's `withholds_value` predicate (`violation.value.is_some() || violation.sensitive`) selects, `property_count_refusal` does not fire for a `Pattern` violation, and `service_common::validation::unanchored` is a no-op on an already-unanchored expression (services/common/src/validation.rs:2367-2370 returns the input unchanged when there is no leading `^`).

## Evidence

Copy 1 — services/service-com-amazonaws-notificationscontacts-notificationscontacts/src/state.rs:970-1013:
```
fn pattern_validation_failure(offences: &[PatternViolation]) -> ValidationException {
    let stated: Vec<::aws_smithy_schema_server::Violation> = offences
        .iter()
        .take(::service_common::validation::MAX_VIOLATIONS)
        .map(|offence| ::aws_smithy_schema_server::Violation {
            path: offence.path.clone(),
            kind: ::aws_smithy_schema_server::ViolationKind::Pattern(
                ::service_common::validation::unanchored(offence.pattern),
            ),
            value: None,
            sensitive: true,
        })
        .collect();
    ...
    ValidationException {
        message: ::service_common::validation_message::envelope_over(&clauses)
            .or_else(|| ::aws_smithy_schema_server::envelope(&stated))
            .unwrap_or_default(),
        reason: VALIDATION_REASON_FIELD.to_string(),
        field_list: Some(
            stated
                .into_iter()
                .map(|violation| ValidationExceptionField {
                    name: violation.path,
                    message: ::service_common::validation_message::requirement(violation.kind),
                })
                .collect(),
        ),
    }
}
```

Copy 2 — services/service-com-amazonaws-notificationscontacts-notificationscontacts/src/service/validation.rs:94-111:
```
pub(crate) fn boundary_exception(violations: &[Violation]) -> Option<ValidationException> {
    let stated = refused(&Refusal::Invalid(violations.to_vec()))?;
    Some(ValidationException {
        message: stated.message,
        reason: crate::state::VALIDATION_REASON_FIELD.to_string(),
        field_list: Some(
            violations
                .iter()
                .take(service_common::validation::MAX_VIOLATIONS)
                .map(blamed_field)
                .collect(),
        ),
    })
}
```
with services/.../src/service/validation.rs:120-131 `fn blamed_field` producing the same `ValidationExceptionField { name: violation.path.clone(), message: service_common::validation_message::requirement(stated) }`.

Each side's own doc states that the two must be one rule:
* state.rs:957-961 — "the envelope and the requirement half are the framework's and the cross-service validation-message renderings', so a `@pattern` this service has to apply itself is refused in exactly the words a `@pattern` the centralized walk could apply is."
* service/validation.rs:91-93 — "each entry states the member path and the requirement broken, exactly as the hand-applied `@pattern` refusals this service builds itself do (`crate::state::refuse_pattern_violations`)."

The divergent route already present — service/validation.rs:71-79:
```
pub(crate) fn refused(refusal: &Refusal) -> Option<Refused> {
    if let Some(refused) = service_common::validation_message::property_count_refusal(refusal) {
        return Some(refused);
    }
    service_common::validation_message::aws_validation_refusal_withholding_violations(
        refusal,
        |violation| violation.value.is_some() || violation.sensitive,
    )
}
```
which copy 1 never reaches.

Caller that reaches copy 1: services/.../src/ops/create_email_contact.rs:192-193 — `crate::state::refuse_pattern_violations(&offences).map_err(CreateEmailContactErrorModeled::ValidationException)?;`

Test coverage that must stay green and unchanged: `src/service/validation.rs` unit tests `a_submitted_value_is_withheld_and_an_absent_member_is_not` (line 299), `a_map_over_its_entry_maximum_is_stated_by_the_schema_layer` (line 339) and `the_modelled_shape_states_the_reason_and_every_blamed_member` (line 375); and the wire suites `tests/all/hand_applied_pattern_refusals.rs` (whose header at lines 10-16 transcribes the envelope, the `Value at '<path>' failed to satisfy constraint: …` clause and the `fieldList` requirement half for the hand-applied side) and `tests/all/error_message_templates.rs` for the walk side.

## Steps to Reproduce

1. Open services/service-com-amazonaws-notificationscontacts-notificationscontacts/src/state.rs and read `fn pattern_validation_failure` (lines 970-1013): it maps violations under `MAX_VIOLATIONS`, renders the envelope, sets `reason` to `VALIDATION_REASON_FIELD` and builds one `fieldList` entry per violation from `validation_message::requirement`.
2. Open services/service-com-amazonaws-notificationscontacts-notificationscontacts/src/service/validation.rs and read `pub(crate) fn boundary_exception` (lines 94-111) with `fn blamed_field` (lines 120-131): the same four decisions, written again.
3. Compare the two `message` routes: validation.rs:71-79 `refused` asks `property_count_refusal` first and withholds values per violation, while state.rs:995-1000 calls `envelope_over` directly and falls back to `::aws_smithy_schema_server::envelope` — a branch copy 2 has no counterpart for, so a change to either route reaches only one of this service's two ValidationException paths.
4. Confirm the delegation is behaviour-preserving: vendor/smithy-schema-server/src/constraints.rs:169-174 shows `Violation::message()` returns the `Value at '<path>' …` form whenever `sensitive` is true (the flag state.rs:987 always sets), which is the same form copy 2's predicate `violation.value.is_some() || violation.sensitive` selects; and services/common/src/validation.rs:2367-2370 shows `unanchored` returns its input unchanged when there is no leading `^`, so re-applying it in `blamed_field` changes nothing.
5. Run the crate's tests (`src/service/validation.rs` unit tests plus `tests/all/hand_applied_pattern_refusals.rs` and `tests/all/error_message_templates.rs`) before and after collapsing copy 1 onto `boundary_exception`: every response and every assertion must be identical.
