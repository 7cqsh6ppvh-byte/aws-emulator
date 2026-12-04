Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 5a5c25d4fc3e3ae795f5f2770e9ca47ea204c3b5

# AssociateAccounts replays a clientToken for 24 hours, although the member documents the token as "Valid for 30 minutes after creation"

_Filed: 2026-11-29T15:16:18Z_
_Operation: AssociateAccounts | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `5a5c25d4fc3e3ae795f5f2770e9ca47ea204c3b5`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`AssociateAccountsRequest$clientToken` is the one `@idempotencyToken` of this service whose member documentation states a LIFETIME: "Valid for 30 minutes after creation." The crate's idempotency ledger ignores that number and uses a single service-wide 24-hour window for every tokened operation, and the comment that chose it asserts the model carries no such number at all.

Consequences for a caller that reuses a token between 30 minutes and 24 hours after the first `AssociateAccounts`:

* reusing it with a DIFFERENT `accountIds` list is answered `IdempotentParameterMismatchException` (HTTP 409) instead of being treated as a fresh token and served — the ledger still holds the record, so `classify_token` returns `ParameterMismatch` (`associate_accounts.rs:274-285`);
* reusing it with the SAME list is replayed (`TokenOutcome::Replay` ⇒ the handler stores nothing and recomputes the answer, `associate_accounts.rs:273`) instead of re-applying the association and re-stamping each account's `lastUpdatedTimestamp`;
* `record_token`/`evict_expired_tokens` keep the entry for 24 hours as well (`state.rs:4235-4248`), so the record occupies one of the `MAX_IDEMPOTENCY_ENTRIES` slots 48× longer than the documented window.

The divergence is not an acknowledged choice: the only comment in the crate that addresses the window states a premise the model contradicts, and the handler's own "Modeled contract" header — which the file declares is "What AWS documents for this operation, from this service's Smithy model" — renders the sentence with the wrong number.

## Evidence

Smithy model — `smithy_query(query="doc",shape="AssociateAccountsRequest",member="clientToken")`:

  "A unique identifier to ensure idempotency of the request. Valid for 30 minutes after creation."

The crate's window, services/service-com-amazonaws-computeoptimizerautomation-computeoptimizerautomationservice/src/state.rs:323-326 — the comment denies the modelled rule exists:

  "/// How long a client token stays replayable. CHOSEN bound: the model gives no
   /// lifetime for `ClientToken`, and an entry that no retry will ever ask about
   /// must not be kept for the life of the process.
   pub const IDEMPOTENCY_TTL: Duration = Duration::from_secs(24 * 60 * 60);"

Where that window decides a retry, state.rs:4181-4196 (one rule for every tokened operation, with no per-operation window):

  "match self.idempotency.get(token) {
       None => TokenOutcome::Fresh,
       // Past its replay window: the token is as good as unseen.
       Some(record)
           if record
               .recorded_at
               .elapsed()
               .is_ok_and(|age| age > IDEMPOTENCY_TTL) =>
       { TokenOutcome::Fresh }
       Some(record) if record.operation != operation => TokenOutcome::TokenInUse,
       Some(record) if record.request_fingerprint != request_fingerprint => { TokenOutcome::ParameterMismatch }
       Some(record) => TokenOutcome::Replay(record.clone()),"

reached from src/ops/associate_accounts.rs:237:

  "match guard.classify_token(client_token, Self::NAME, &request_fingerprint) {"

Second, repo-internal side: this handler's generated contract header claims to be the model's own text, src/ops/associate_accounts.rs:47-49:

  "//! What AWS documents for this operation, from this service's Smithy model. HTML is
   //! stripped and long entries are clipped at ` …`. For the FULL text of any one item,
   //! ask the model rather than reading the raw JSON:"

and then renders that very member with the wrong number, src/ops/associate_accounts.rs:69-70:

  "//! * `clientToken` (ClientToken, pattern ^[a-zA-Z0-9_-]{1,64}$, @idempotencyToken) — A unique
   //!   identifier to ensure idempotency of the request. Valid for 24 hours after creation."

`grep -n "Valid for 24 hours|Valid for 30 minutes"` over the crate matches that header line and the model JSON only — "24 hours" exists nowhere else in the crate, and the model's sentence says 30 minutes.

Test coverage: none. `grep -n "IDEMPOTENCY_TTL|30 minutes|24 hour"` over services/.../tests/ returns no matches, so no test pins the 24-hour window or states a reason for it; `tests/all/client_token_request_spellings.rs` exercises the fingerprint, not the lifetime.

## Steps to Reproduce

1. Opt the caller in: POST / with `X-Amz-Target: ComputeOptimizerAutomationService.UpdateEnrollmentConfiguration` and body `{"status":"Active"}`.
2. POST / with `X-Amz-Target: ComputeOptimizerAutomationService.AssociateAccounts` and body `{"accountIds":["111111111111"],"clientToken":"tok-1"}` — 200.
3. Let more than 30 minutes but less than 24 hours of wall clock pass (the ledger stamps `recorded_at: SystemTime::now()` at state.rs:4221 and compares with `elapsed()`), so the token is past the window `AssociateAccountsRequest$clientToken` documents.
4. POST the same target again with the SAME token and a DIFFERENT list: `{"accountIds":["222222222222"],"clientToken":"tok-1"}`.
5. Observe HTTP 409 `IdempotentParameterMismatchException`: the token is still live although the member documents it as "Valid for 30 minutes after creation", so the request is refused instead of being served as a fresh association.
6. Equivalently, re-POST with the SAME token and the SAME list after the same delay and observe that nothing is re-stored — `ListAccounts` reports the account's original `lastUpdatedTimestamp` — because `classify_token` returned `Replay`.
