Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: 588bdd263ec28cb545ede40f876f5879ae131af6

# AmendBenefitApplication answers its own unmodelled amendment-count bound before the application lookup, the status gate and the revision gate

_Filed: 2026-12-01T08:24:38Z_
_Operation: AmendBenefitApplication | Class: error-response_

> _Note: this issue was identified against the code base at commit `588bdd263ec28cb545ede40f876f5879ae131af6`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`AmendBenefitApplication` enforces a bound that is this service's OWN on a member the model constrains not at all: how many amendments one request may carry (`MIN_AMENDMENTS_PER_REQUEST`..`MAX_AMENDMENTS_PER_REQUEST`, the model declares `Amendments` `@required` with no `@length` at all — `smithy_query(query="operation",operation="AmendBenefitApplication")` reports `"Amendments": {"target": "AmendmentList", "required": true, "type": "list"}`).

The handler answers that bound at the top of the body — before it takes the store lock — and therefore before every refusal the MODELLED service owns for the same request further down the same body: the `ResourceNotFoundException` for an `Identifier` that satisfies the modelled pattern but names no application of the catalog, the `ConflictException` the application's terminal status owns, and the `ConflictException` optimistic concurrency owns for a stale `Revision`.

So an amendment that carries 21 amendments (or zero) AND names an application the catalog does not hold is answered 400 `ValidationException` about a list length the model states nowhere, where the modelled service — which has no such bound — answers 404; the same request aimed at a CANCELED application, or carrying a stale `Revision`, is told about the amendment count instead of being refused 409 about the record it aims at. One logical request therefore gets a different answer on the amend path than the same class of request gets on the update path, which answers its own unmodelled bounds only after those gates.

This is not a request to drop or weaken the bound — a sibling FIXED issue introduced it, and `tests/all/write_gate_order.rs` pins it as the answer once the gates pass — only to answer it after the refusals the modelled service owns, exactly as `UpdateBenefitApplication` does. The same file's `AmendmentReason`/`ClientToken` length checks sitting beside it are restatements of bounds the model DOES state, so the centralized walk refuses those first and their position changes no answer.

## Evidence

The amend header claims its answer order is the sibling writes' order, with this service's own bounds as step 3, ABOVE the lookup, the status gate and the revision gate — src/ops/amend_benefit_application.rs:8-9 and :20-31:
```
//! The operation answers in this order, which is the order its sibling write paths answer
//! in (`crate::ops::update_benefit_application`, and the resource writes beside it):
...
//! 3. the bounds this service puts on the members the model leaves unconstrained — how
//!    many amendments one request carries, and the two strings the record keeps;
//! 4. the `ClientToken` replay check ...
//! 5. the application itself — one the named catalog does not hold is
//!    `ResourceNotFoundException`;
//! 6. the application's status — AWS has finished with a terminal application
//!    ([`crate::state::TERMINAL_STATUSES`]), so amending one is `ConflictException`;
//! 7. optimistic concurrency — the request's `Revision` must be the application's
//!    current one, else `ConflictException`;
```

The sibling it claims parity with answers the opposite way, and says so — src/ops/update_benefit_application.rs:441-448:
```rust
        // [`crate::state::unconstrained_members_refusal`]. The model states none of these
        // bounds, so AWS refuses such a value on nothing of its own: they judge the CONTENT
        // of the write, so they are answered here, after the gates on the state of the
        // record above and after the catalog and entitlement answers further up — every
        // refusal the modelled service owns for this request — so a request the modelled
        // service would answer with one of those still gets that answer. This is the place
        // `crate::ops::amend_benefit_application` answers the same bound on the same stored
        // members, below its own status and revision gates.
```
(update's own bounds sit at src/ops/update_benefit_application.rs:449-472, below the lookup at :398-400, the status gate at :409-420 and the revision gate at :422-433.)

The crate states the rule for this class generally, naming BOTH write paths — tests/all/write_gate_order.rs:13-25:
```
//! The second rule, from the same family: a bound this service puts on a member the model
//! constrains NOT AT ALL is the emulator's own and no refusal the modelled service has, so
//! it is answered only after every refusal the modelled service owns for that request —
...
//! puts such a bound below the refusals that record's own state owns as well: the
//! application's STATUS and its `Revision` each answer the modelled `ConflictException`, so
//! a request aimed at a record that admits no content change is answered about that record
//! whatever content it carries, and one logical request gets ONE answer on either write
//! path.
```

The amend body that breaks it — src/ops/amend_benefit_application.rs:869-875, ahead of the store lock at :904:
```rust
        // An amendment request has to name what it amends, and no more fields than this
        // service applies in one request: the model requires the list but constrains no
        // length, so both bounds live here — ahead of the store lock, so the loop that
        // applies them runs under the lock with a cited bound.
        if let Some(clause) = amendments_length_clause(input.amendments.len()) {
            return Err(refused(AMENDMENTS_MEMBER, &clause));
        }
```
and the modelled refusals it pre-empts, further down the SAME body — src/ops/amend_benefit_application.rs:966-968, :977-988 and :990-1001:
```rust
        let application = store
            .require_application_mut(&input.catalog, &input.identifier)
            .map_err(AmendBenefitApplicationErrorModeled::ResourceNotFoundException)?;
...
        if application.is_terminal() {
            return Err(AmendBenefitApplicationErrorModeled::ConflictException(
...
        if application.revision_text() != input.revision {
            return Err(AmendBenefitApplicationErrorModeled::ConflictException(
```

Test coverage leaves this order unpinned for the amend path: the amendment row of the bound table (tests/all/write_gate_order.rs:411-417, `requirement: max_length(MAX_AMENDMENTS_PER_REQUEST)`) is crossed only with an unheld catalog (:563-569) and an un-entitled caller (:577-587), and with a stored draft at its CURRENT revision (:594-626). The record-state gates are asserted for the update rows only — tests/all/write_gate_order.rs:762-767 filters the table to `UpdateBenefitApplication` (`fn update_rows`), and both `the_status_gate_outranks_a_bound_this_service_owns` (:786-828) and `the_revision_gate_outranks_a_bound_this_service_owns` (:839-...) drive only those rows. So no test pins the amend path's order, and making it match the update path changes no existing assertion.

## Steps to Reproduce

1. Start the emulator and grant the emulator account the partner entitlement (`state::grant_partner_entitlement`), so the entitlement gate passes.
2. POST `/` with `X-Amz-Target: PartnerCentralBenefitsService.AmendBenefitApplication` and body `{"Catalog":"AWS","ClientToken":"order-1","Identifier":"benappl-00000000000000","Revision":"1","AmendmentReason":"r","Amendments":[ ...21 entries... ]}` — the identifier satisfies the modelled `^(arn:.+|benappl-[0-9a-z]{14})$` and names no application of the catalog.
3. Observe 400 `ValidationException` naming `amendments` with `Member must have length less than or equal to 20` — a bound the model states nowhere on this input.
4. Send the same body with 20 amendments and observe 404 `ResourceNotFoundException` (``BenefitApplication `benappl-00000000000000` not found``): the modelled refusal step 2 pre-empted.
5. Second symptom: create an application, cancel it (so it is CANCELED/terminal), then amend it with 21 amendments: the answer is the 400 about `amendments` instead of the 409 `ConflictException` (``benefit application benappl-… is CANCELED, so it cannot be amended``) that the same request with 20 amendments returns.
6. Third symptom: on a PENDING_SUBMISSION draft at revision 1, amend with `Revision: "7"` and 21 amendments: 400 about `amendments`, where the same body with 20 amendments answers 409 ``benefit application benappl-… is at revision 1, not 7``.
7. Compare the update path: src/ops/update_benefit_application.rs:398-433 answers the lookup and both gates before the service-owned bounds at :449-472, so the equivalent update request is answered 404/409.
