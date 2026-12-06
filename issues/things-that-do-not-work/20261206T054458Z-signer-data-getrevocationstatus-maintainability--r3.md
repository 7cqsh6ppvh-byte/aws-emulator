Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: 0e98b20c043230d28f65c9131f796b7a2d8cd74d

# The "absent required LIST member" rule is written three times in service.rs, and one copy spells its own separator the sibling's doc says is never spelled in this crate

_Filed: 2026-12-06T05:44:58Z_
_Operation: GetRevocationStatus | Class: maintainability_

> _Note: this issue was identified against the code base at commit `0e98b20c043230d28f65c9131f796b7a2d8cd74d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`src/service.rs` words a refusal of an input member the request supplied nothing for through three functions, and all three re-derive the SAME predicate — "this violation is a required LIST member the request supplied nothing for" (`violation.kind == ViolationKind::MissingRequiredMember && is_list_member(&violation.path)`) — in three separate places, two of which also rebuild that member's clause with `missing_list_member_constraint(&violation.path)`. One of the three, `absent_list_member_refusal`, already names the predicate as a helper (`fn absent_list_member`), but the two paths that need the identical test do not call it; they spell it inline (once inverted, once inverted-and-negated).

The copies can drift, and one already differs: `missing_member_refusal` joins its clauses with a hand-spelled `"; "`, while `absent_list_member_refusal`'s own doc states that for this crate "neither the count word nor the separator is spelled in this crate" because it reads them back out of the framework's rendering via `service_common::validation_message::envelope_over`. Today the divergence is invisible only because this model binds exactly ONE list member (`certificateHashes`), so `missing_member_refusal` can never collect more than one clause and its separator is dead text; the moment a second list member exists (or the predicate is tightened in one place only) the two paths word the same refusal differently.

The fix is confined to this crate's `service.rs`: hoist the existing `absent_list_member` predicate to module scope and have all three functions ask it, and let the one multi-clause path keep using the framework's envelope. No response body changes and no test expectation changes.

## Evidence

Copy 1 — `services/service-com-amazonaws-signerdata-signerdataplane/src/service.rs:318-334`:
```
fn missing_member_refusal(violations: &[Violation]) -> Option<Refused> {
    if violations.is_empty() {
        return None;
    }
    let mut clauses = Vec::with_capacity(violations.len());
    for violation in violations {
        if violation.kind != ViolationKind::MissingRequiredMember || !is_list_member(&violation.path)
        {
            return None;
        }
        clauses.push(missing_list_member_constraint(&violation.path));
    }
    Some(Refused {
        code: VALIDATION_EXCEPTION_CODE.to_string(),
        message: clauses.join("; "),
    })
}
```
Copy 2 — `services/service-com-amazonaws-signerdata-signerdataplane/src/service.rs:345-351`:
```
fn absent_member_refusal(violations: &[Violation]) -> Option<Refused> {
    let [violation] = violations else {
        return None;
    };
    if violation.kind != ViolationKind::MissingRequiredMember || is_list_member(&violation.path) {
        return None;
    }
```
Copy 3, the one that NAMES the rule as a helper the other two do not call — `services/service-com-amazonaws-signerdata-signerdataplane/src/service.rs:377-395`:
```
fn absent_list_member_refusal(violations: &[Violation]) -> Option<Refused> {
    /// Whether `violation` reports a required LIST member the request supplied nothing
    /// for — the one class whose clause this wording replaces.
    fn absent_list_member(violation: &Violation) -> bool {
        violation.kind == ViolationKind::MissingRequiredMember && is_list_member(&violation.path)
    }
...
            if absent_list_member(violation) {
                missing_list_member_constraint(&violation.path)
```
The doc immediately above copy 3 states the rule copy 1 breaks — `services/service-com-amazonaws-signerdata-signerdataplane/src/service.rs:372-376`:
```
/// The clause of every OTHER violation is the framework's own
/// ([`Violation::message`]), asked of the violation rather than rebuilt here, and the
/// envelope is the framework's too — read back out of its own rendering by
/// [`service_common::validation_message::envelope_over`], so neither the count word nor
/// the separator is spelled in this crate.
```
and `clauses.join("; ")` at `src/service.rs:333` is a separator spelled in this crate.

That only one list member exists today (why copy 1's loop/separator is currently dead) is stated by the crate's own comment — `services/service-com-amazonaws-signerdata-signerdataplane/tests/all/refusal_clause_wording.rs:75-84`:
```
    // The model marks all five input members `@required` + `@httpQuery`, and
    // `certificateHashes` is the one it targets at a list
...
    let list_member = "certificateHashes";
```
Tests that pin every response these three functions produce (all must stay green and unchanged): `tests/all/refusal_clause_wording.rs:62` `a_member_the_request_supplied_nothing_for_is_refused_in_this_endpoint_voice` (bare `"{list_member} must not be null or empty"` at lines 116-120, `"Invalid {omitted}: value must not be null"` at lines 98-102), `tests/all/refusal_clause_wording.rs:162` `an_absent_list_member_keeps_its_sentence_beside_other_absent_members` (the `"{n} validation errors detected: "` envelope at lines 213-217), and `tests/all/revocation_status.rs:907` `a_missing_required_query_parameter_is_a_validation_error` together with the required-member wording assertions at `tests/all/revocation_status.rs:1147-1171`.

## Steps to Reproduce

1. Open `services/service-com-amazonaws-signerdata-signerdataplane/src/service.rs` and read `missing_member_refusal` (lines 318-334), `absent_member_refusal` (lines 345-356) and `absent_list_member_refusal` (lines 377-400).
2. Observe the predicate `kind == ViolationKind::MissingRequiredMember` combined with `is_list_member(&violation.path)` appears at lines 324, 349 and 380-382 — three independent spellings of one rule, the third already factored into a named helper the first two ignore.
3. Observe the clause builder `missing_list_member_constraint(&violation.path)` appears at lines 328 and 391.
4. Observe that line 333 joins clauses with a hand-written `"; "`, while the doc at lines 372-376 states that neither the count word nor the separator is spelled in this crate (the sibling path uses `service_common::validation_message::envelope_over`).
5. Note the drift is latent only because this model binds one list member (`tests/all/refusal_clause_wording.rs:75-84`), so line 333's separator is never emitted today: a second list member, or a change to the predicate in one place, makes the two paths word the same refusal differently.
6. Hoist `absent_list_member` to module scope, call it from all three functions, and run `cargo test -p service-com-amazonaws-signerdata-signerdataplane` — every expectation listed in the evidence must still pass byte for byte.
