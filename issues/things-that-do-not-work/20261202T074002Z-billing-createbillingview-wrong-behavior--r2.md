Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: dea8a38e0bc8e4faabf23126526e6473e3ce038b

# A clientToken replayed with DIFFERENT parameters is answered 200 with the first view's ARN, although the crate's two other idempotency-token writers compare the request against the recorded one

_Filed: 2026-12-02T07:40:01Z_
_Operation: CreateBillingView | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `dea8a38e0bc8e4faabf23126526e6473e3ce038b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`CreateBillingView` remembers an idempotency token as nothing but `clientToken -> ARN` (`state.idempotency_tokens`, a `HashMap<String, String>`). The replay branch therefore looks the token up and returns the stored ARN whatever the rest of the request says: a second call carrying the same `clientToken` but a different `name`, `description`, `sourceViews`, `dataFilterExpression` or `resourceTags` is answered HTTP 200 with the ARN (and `createdAt`) of the FIRST view, creates no view for the parameters it actually sent, and gives the caller no way to tell. A client that reuses a token by mistake is told its view exists; `GetBillingView` on the returned ARN then reports another view's name, sources and tags.

This is the one check the crate's two other writers of an `@idempotencyToken` member DO make. `TransferCredit` resolves the recorded transfer and refuses a token that performed a different one (`done.was_made_by(&input.credit_id, &input.destination_account_id)`), and `CreateContractualInvestmentAttestation` compares nine recorded fields of the held submission against the request (`same_submission`) and refuses a mismatch with the modeled `ConflictException`. Only this handler stores no parameters beside the token and so cannot make the comparison. `CreateBillingView` declares `ConflictException` (HTTP 409) — "The requested operation would cause a conflict with the current state of a service resource associated with the request" — so the modeled channel for the refusal exists on this operation too.

## Evidence

The replay branch, which consults nothing but the token — services/service-com-amazonaws-billing-awsbilling/src/ops/create_billing_view.rs:290-303:
```
        // An idempotent replay: the token already named a view that still
        // exists, so answer with that view and create nothing.
        if let Some(arn) = client_token
            .as_deref()
            .and_then(|token| state.idempotency_tokens.get(token))
            .cloned()
        {
            if let Some(view) = state.billing_views.get(&arn) {
                return Ok(CreateBillingViewOutput {
                    arn,
                    created_at: Some(crate::state::timestamp(view.created_at)),
                });
            }
        }
```
what the store keeps for a token — services/service-com-amazonaws-billing-awsbilling/src/state.rs:866-870:
```
    /// `clientToken` -> the ARN its first `CreateBillingView` minted, so a
    /// replayed create returns that ARN instead of making a second view.
    /// Bounded by [`MAX_IDEMPOTENCY_TOKENS`]: an entry is reclaimed by
    /// [`Self::forget_view`] when its view is deleted.
    pub idempotency_tokens: HashMap<String, String>,
```

Sibling writer 1 — services/service-com-amazonaws-billing-awsbilling/src/ops/transfer_credit.rs:219-230:
```
        if !dry_run {
            if let Some(done) = input
                .client_token
                .as_deref()
                .and_then(|token| store.credit_transfer_of_token(token))
            {
                if !done.was_made_by(&input.credit_id, &input.destination_account_id) {
                    return Err(field_validation_failed(
                        CLIENT_TOKEN_FIELD,
                        CLIENT_TOKEN_REUSED_MESSAGE,
                    ));
                }
```
Sibling writer 2 — services/service-com-amazonaws-billing-awsbilling/src/ops/create_contractual_investment_attestation.rs:375-399:
```
        if let Some(token) = input.client_token.as_deref() {
            if let Some(held) = state.attestation_of_client_token(token) {
                let same_submission = held.contract_arn == input.contract_arn
                    && held.investment_summary_id == input.investment_summary_id
                    && held.investment_id == input.investment_id
                    ... 
                if !same_submission {
                    return Err(
                        CreateContractualInvestmentAttestationErrorModeled::ConflictException(
                            ConflictException {
                                message: "The clientToken in the request was already used to \
                                          submit a different attestation."
```
The modeled channel this operation already declares — services/service-com-amazonaws-billing-awsbilling/OPERATIONS.md:53 (CreateBillingView): "**Errors:** `AccessDeniedException (HTTP 403)`, `BillingViewHealthStatusException (HTTP 400)`, `ConflictException (HTTP 409)`, ...".

Test coverage: the replay suite only ever replays the IDENTICAL body — services/service-com-amazonaws-billing-awsbilling/tests/all/billing_views.rs:734-775 (`a_replayed_create_with_the_same_client_token_creates_no_second_view`: `let body = row.create_body("replayed-token");` then three calls with that same `body`, plus a "different token with the same attributes" case) — so no test pins the same-token/different-parameters answer, while the siblings' equivalents are pinned (tests/all/credit_transfer.rs:496 `a_retry_with_the_same_client_token_performs_nothing_further`, tests/all/contractual_investment_attestations.rs:680).

## Steps to Reproduce

1. Boot the emulator with this service mounted and a caller that is the organization management account (the harness in tests/all/billing_views.rs::emulator), and point an awsJson1_0 `billing` client at it.
2. POST / with `X-Amz-Target: AWSBilling.CreateBillingView` and body {"name":"first-view","sourceViews":[<PRIMARY ARN>],"clientToken":"tok-1"}; note the returned `arn` (call it A) — 200.
3. POST the same target with a DIFFERENT request under the same token: {"name":"second-view","description":"other","sourceViews":[<PRIMARY ARN>],"clientToken":"tok-1"}.
4. Observe HTTP 200 carrying `arn` = A and the first view's `createdAt`: nothing was created for the second request, and the answer does not say so.
5. Call GetBillingView(arn=A) and observe `name` = "first-view" and no description — the attributes of the first request, not the ones the second request asked for; ListBillingViews shows only the PRIMARY view and A.
6. Compare with TransferCredit: a `clientToken` already used for another (creditId, destinationAccountId) pair is refused 400 ValidationException "clientToken was already used for a request with different parameters" (transfer_credit.rs:225-230), and with CreateContractualInvestmentAttestation, which refuses the same reuse with 409 ConflictException (create_contractual_investment_attestation.rs:387-399).
