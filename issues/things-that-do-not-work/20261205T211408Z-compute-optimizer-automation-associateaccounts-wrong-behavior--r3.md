Issue-Severity: LOW
Issue-Gap-Class: wrong-behavior
Issue-Commit: 63c00c40f55f6f1d4bfb6f6acf3c90373f49be47

# The client-token ledger's eviction queue is not the oldest-first order it documents, and expiry eviction only scans its prefix

_Filed: 2026-12-05T21:14:08Z_
_Operation: AssociateAccounts | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `63c00c40f55f6f1d4bfb6f6acf3c90373f49be47`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The idempotency ledger keeps a side queue, `idempotency_order`, whose documented invariant is "oldest first, so the ledger can evict", and the eviction helper over it is documented as forgetting "every token past the replay window of the operation that recorded it". Two things in this crate's own code break both statements.

(1) The replay window is PER OPERATION: `AssociateAccounts` gets 30 minutes and every other tokened operation 24 hours. Insertion order is therefore not expiry order. `evict_expired_tokens` walks only the FRONT of the queue and `return`s at the first entry that is not expired, so an `AssociateAccounts` entry that expired 30 minutes after being recorded is never forgotten while any older 24-hour entry still sits in front of it — exactly the token the helper says it forgets.

(2) `record_token` pushes onto `idempotency_order` only when the map insert was NEW. A token whose record has expired is classified `TokenOutcome::Fresh` by `classify_token` and is then re-recorded: the map entry is overwritten with a fresh `recorded_at`, but the queue keeps that token's ORIGINAL position. After that the queue no longer orders by `recorded_at` at all, so the field's stated invariant is false for the very tokens the ledger re-records.

The consequence of (2) plus the cap loop — which pops the FRONT of the queue once it exceeds `MAX_IDEMPOTENCY_ENTRIES` — is that the ledger can evict a token recorded seconds ago while already-expired entries behind it keep their slots. A caller that retries inside the window its own member documents is then classified `Fresh` and the request is applied a second time, which is the one thing the client token exists to prevent. Nothing here asks for the cap or either TTL to change: what is wrong is that the queue the eviction relies on is not kept in the order it claims, and that expiry eviction stops at the prefix instead of covering the entries it documents.

## Evidence

The two stated rules, in this crate:

- `services/service-com-amazonaws-computeoptimizerautomation-computeoptimizerautomationservice/src/state.rs:3602-3603`: "/// The tokens in `idempotency`, oldest first, so the ledger can evict." / `idempotency_order: VecDeque<String>,`
- same file:4196-4197: "/// Forget every token past the replay window of the operation that recorded it ([`idempotency_ttl`])."

The code under them:

- same file:4198-4211 — `fn evict_expired_tokens(&mut self, now: SystemTime) { while let Some(oldest) = self.idempotency_order.front() { let expired = … .is_none_or(|record| record.is_expired_at(now)); if !expired { return; } … } }` — a prefix walk that stops at the first unexpired FRONT entry.
- same file:4174-4188 — `if self.idempotency.insert(token.to_string(), IdempotencyRecord { … recorded_at: now, }).is_none() { self.idempotency_order.push_back(token.to_string()); }` — the queue position is appended ONLY for a token the map did not already hold, while `recorded_at` is refreshed either way.
- same file:4152 — `Some(record) if record.is_expired_at(now) => TokenOutcome::Fresh,` — which is how an already-queued token reaches that re-record path.
- same file:4189-4193 — `while self.idempotency_order.len() > MAX_IDEMPOTENCY_ENTRIES { if let Some(oldest) = self.idempotency_order.pop_front() { self.idempotency.remove(&oldest); } }` — the cap drops the FRONT, i.e. whatever the (now unordered) queue happens to hold there.

Why insertion order is not expiry order, from the crate's own constants:

- same file:383 — `pub const DEFAULT_IDEMPOTENCY_TTL: Duration = Duration::from_secs(24 * 60 * 60);`
- same file:396-397 — `pub const DOCUMENTED_IDEMPOTENCY_TTLS: &[(&str, Duration)] = &[("AssociateAccounts", Duration::from_secs(30 * 60))];`
- same file:3554-3557 — `pub fn is_expired_at(&self, now: SystemTime) -> bool { now.duration_since(self.recorded_at).is_ok_and(|age| age > idempotency_ttl(self.operation)) }`

Test coverage that must stay unchanged: `tests/all/client_token_lifetime.rs` pins the observable windows — `a_reused_token_is_a_mismatch_while_it_is_live_and_fresh_once_its_window_has_passed`, `the_window_a_reused_token_is_judged_by_is_the_recording_operations`, `the_same_request_is_replayed_inside_the_window_and_applied_again_past_it` — and `tests/all/account_association.rs::a_client_token_makes_an_association_idempotent` pins the replay itself. None of them exercises the queue's ordering or the cap, so the mismatch above is unpinned.

## Steps to Reproduce

1. Read `state.rs:3602-3603` and `state.rs:4196-4197` for the two documented rules (queue is oldest-first; expiry eviction forgets every expired token).
2. Issue a tokened call of any 24-hour-TTL operation (for example `CreateAutomationRule` with `clientToken: "a"`), then an `AssociateAccounts` call with `clientToken: "b"`. The queue is now [a, b] and `b` expires 30 minutes later while `a` expires in 24 hours (`state.rs:383`, `state.rs:396-397`).
3. Wait past 30 minutes and record any further token: `evict_expired_tokens` (`state.rs:4198-4211`) inspects the front entry `a`, finds it unexpired and returns, so the expired `b` is retained — contradicting state.rs:4196-4197.
4. Re-use `b` after its window: `classify_token` answers `Fresh` (`state.rs:4152`) and `record_token` overwrites the map entry without re-queueing it (`state.rs:4174-4188`), so `b` keeps its old position with a brand-new `recorded_at` — the queue is no longer oldest-first, contradicting state.rs:3602.
5. Drive the ledger past `MAX_IDEMPOTENCY_ENTRIES` distinct tokens: the cap loop (`state.rs:4189-4193`) pops the front, which can now be the most recently recorded token, so a retry inside its documented window is served as a fresh request and the action is applied twice.
