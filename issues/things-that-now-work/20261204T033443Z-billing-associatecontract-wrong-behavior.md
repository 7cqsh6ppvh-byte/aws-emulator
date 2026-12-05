Issue-Severity: LOW
Issue-Gap-Class: wrong-behavior
Issue-Commit: d334ee7f87a67dcc68dd564ec03449f2d4cee753

# The contract-plane refusals resolve the caller's identity (locking the STS store) while holding this service's own state lock, which the crate states must never happen

_Filed: 2026-12-04T03:34:43Z_
_Operation: AssociateContract | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `d334ee7f87a67dcc68dd564ec03449f2d4cee753`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`crate::state::caller_identity_arn` takes ANOTHER service's store and locks it mutably (`&mut sts.lock()`). The crate states, in its own state module and in three sibling handlers, that composing a refusal through that helper must never happen inside this service's critical section — and the Enterprise Support reads were restructured around a helper (`enterprise_support_read_refusal`) precisely so that the billing guard is released before the identity lookup.

The two newest contract-plane handlers break that discipline: `AssociateContract` takes `state.lock()` and then, still under that guard, builds its 403 through the local `not_authorized`, which calls `caller_identity_arn`. `CreateContractualInvestmentAttestation` does the same twice (the self-service-restriction refusal and the contract-document-id refusal). Both refusals are reachable over the wire and both are exercised by the test suite, so the request path acquires billing's mutex and then STS's mutex inside it — the lock order `RedeemCredits` documents for the one other cross-store path, inverted. Nothing in either handler needs the identity lookup to happen under the billing guard: the decisions are taken from a `PrivatePricingContract` the handler can read (the create already clones the record) before the refusal is composed.

## Evidence

The rule, stated by this crate's own state module — services/service-com-amazonaws-billing-awsbilling/src/state/enterprise_support.rs:739-746:
```
    /// The decision needs one fact out of this service's store — which account pays
    /// for the family — so it is taken under a guard that is released again before
    /// anything else happens, and the refusal is composed with NO lock of this
    /// service held: building it resolves the caller's identity
    /// ([`caller_identity_arn`]), which reaches another service's store, and that
    /// must never happen inside this service's critical section.
```
...and restated by a sibling handler — src/ops/get_enterprise_support_charge_summary.rs:249-253:
```
        // profile's charges. The boundary is decided — and the refusal
        // composed — BEFORE the store is locked for the report below, because
        // resolving the caller's identity for that refusal reaches another
        // service's store, which this way never happens while this service's
        // own lock is held.
```
What the helper does — src/state.rs:1831-1836:
```
    let access_key_id = ::engine::extract_akid(&ctx.parts().headers);
    sts_state::service_state(engine)
        .and_then(|sts| {
            sts_state::resolve_caller(
                &mut sts.lock(),
```
The violation in AssociateContract — src/ops/associate_contract.rs:227 and 242-249 (the guard is live through the early return):
```
        let mut state = state.lock();
...
        if !confirms_access {
            return Err(not_authorized(
                "the contractDocumentId in the request does not match the contract document",
                &input.contract_arn,
                &*self.engine,
                ctx,
            ));
```
and what `not_authorized` builds — src/ops/associate_contract.rs:135-141:
```
    AssociateContractErrorModeled::AccessDeniedException(AccessDeniedException {
        message: format!(
            "User: {} is not authorized to perform: {}:AssociateContract on resource: \
             {contract_arn} because {because}",
            crate::state::caller_identity_arn(engine, ctx),
```
The same violation in the attestation create — src/ops/create_contractual_investment_attestation.rs:261 (`let mut state = state.lock();`) with the two refusals under it at 288-298 and 303-310:
```
        if contract.blocks_self_service_attestation() {
            return Err(not_authorized(
```
```
        if input.contract_document_id != contract.contract_document_id {
            return Err(not_authorized(
```
and its helper at src/ops/create_contractual_investment_attestation.rs:757 (`crate::state::caller_identity_arn(engine, ctx),`).

The explicit cross-service lock order the crate declares — src/ops/redeem_credits.rs:166-170:
```
        // LOCK ORDER, where this handler is the only holder of both: the billing ledger
        // FIRST, then the credit-code registry below. ... and a future reader of billing
        // state from the other service must take them in the same order.
```
Test coverage: both paths are reached over the wire — tests/all/contract_association.rs:413-415 asserts the 403 for "a document id that is not the …", and tests/all/contractual_investment_attestations.rs:843-861 asserts the 403 for a wrong `contractDocumentId` (`wrong_document["contractDocumentId"] = json!("CTR-0000000");`) — but no test asserts anything about lock discipline.

## Steps to Reproduce

1. Read src/state/enterprise_support.rs:739-746 and src/ops/get_enterprise_support_charge_summary.rs:249-253: the crate states that a refusal built through `caller_identity_arn` must be composed with no lock of this service held.
2. Read src/state.rs:1831-1836: `caller_identity_arn` locks the STS service's store (`&mut sts.lock()`).
3. Read src/ops/associate_contract.rs:227 then 242-249: the billing guard is taken first and the 403 — hence the STS lock — is acquired underneath it.
4. Read src/ops/create_contractual_investment_attestation.rs:261 then 288-298 and 303-310: the same shape, twice.
5. Call AssociateContract with a well-formed own-account `contractArn` the store holds and a `contractDocumentId` that is not the contract's (as tests/all/contract_association.rs does): the 403 is composed while the billing guard is held, taking the STS store's lock inside this service's critical section.
