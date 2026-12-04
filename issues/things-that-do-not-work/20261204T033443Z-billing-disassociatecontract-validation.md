Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: d334ee7f87a67dcc68dd564ec03449f2d4cee753

# A contract the account was NEVER associated with is answered an empty 200, although the operation's modelled doc states the account must have been associated previously

_Filed: 2026-12-04T03:34:43Z_
_Operation: DisassociateContract | Class: validation_

> _Note: this issue was identified against the code base at commit `d334ee7f87a67dcc68dd564ec03449f2d4cee753`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`DisassociateContract`'s own modelled documentation states a precondition on the request: "The account must have been associated with the contract previously." The handler never applies it. `clear_contract_association` hands back the association the record HELD, the handler binds it as `was_associated`, uses it only for a log field, and answers the same empty 200 whether the account held an association or never took one.

The idempotency sentence that follows in the same doc ("This operation is idempotent, so retrying is safe") covers a retry of a call that already succeeded — a contract that WAS associated and is no longer — and this crate stores exactly the fact that tells the two cases apart: `PrivatePricingContract::last_associated_at` is documented as "`None` for a contract the account has never associated; it survives a disassociation, since the association it dates did happen." So a never-associated contract is distinguishable from a repeated removal, and only the second is a retry. As written, the one request the modelled precondition rules out is accepted as a success, and the operation declares both `ValidationException` and `ResourceNotFoundException` for inputs it cannot act on.

## Evidence

The modelled sentence (`smithy_query(query="doc", shape="DisassociateContract")`):
```
Removes the association between a private pricing contract and your Amazon Web Services account. The account must have been associated with the contract previously. This operation is idempotent, so retrying is safe.
```
The handler does the opposite — services/service-com-amazonaws-billing-awsbilling/src/ops/disassociate_contract.rs:176-189:
```
        // A contract the account is not currently associated with is
        // left exactly as it was and answered the same success, which is what makes
        // repeating the removal safe.
        let was_associated = state.clear_contract_association(&input.contract_arn).ok_or_else(
```
`was_associated` is then used only as a log field — src/ops/disassociate_contract.rs:194-201 (`was_associated,` inside `tracing::info!`), and the handler returns `Ok(DisassociateContractOutput {})` at :203 for both values.

The fact the crate already stores, which distinguishes a retry from a never-associated contract — src/state/private_pricing_contracts.rs:92-96:
```
    /// When the account LAST associated the contract, which the modeled
    /// `ContractSummary$lastUpdatedAt` documents as "the time when the contract
    /// was last associated with your account". `None` for a contract the
    /// account has never associated; it survives a disassociation, since the
    /// association it dates did happen.
```
...and the writer that reports the prior state — src/state/private_pricing_contracts.rs:398-401:
```
    pub fn clear_contract_association(&mut self, arn: &str) -> Option<bool> {
        let contract = self.private_pricing_contracts.get_mut(arn)?;
        Some(std::mem::replace(&mut contract.associated, false))
```
Test coverage: the current behaviour is pinned by tests/all/contract_association_removal.rs:160-168 (row `case: "an other-arrangement contract the account never associated"`, `associated: false`, `last_associated_at: None`) asserted through `assert_empty_success` at :217, whose stated reason is the idempotency sentence (tests/all/contract_association_removal.rs:9-11: "It answers the same success however often it is repeated and whether or not the association is currently held") — the reason the modelled precondition contradicts for a record whose `last_associated_at` is `None`.

## Steps to Reproduce

1. Read the modelled doc: `smithy_query(query="doc", shape="DisassociateContract")` — "The account must have been associated with the contract previously."
2. Seed (or provision) a private pricing contract of the caller's account with `associated: false` and `last_associated_at: None`, the state src/state/private_pricing_contracts.rs:324-325 provisions every contract in.
3. Call DisassociateContract with that contract's ARN without ever calling AssociateContract for it.
4. Observe HTTP 200 with an empty body (src/ops/disassociate_contract.rs:203), although the account was never associated with the contract and the store records that it never was (`last_associated_at == None`).
