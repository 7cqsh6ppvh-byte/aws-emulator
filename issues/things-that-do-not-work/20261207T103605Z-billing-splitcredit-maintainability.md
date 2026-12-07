Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: b671ffb4de07db77a78efba0c36fac491918b5d2

# The clientToken-record admission rule is written out twice — once for credit splits, once for credit transfers

_Filed: 2026-12-07T10:36:05Z_
_Operation: SplitCredit | Class: maintainability_

> _Note: this issue was identified against the code base at commit `b671ffb4de07db77a78efba0c36fac491918b5d2`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The two idempotency-record stores of the credit plane (`credit_splits` and `credit_transfers`) implement the SAME admission rule twice, in two modules of this crate, with the same bound and the same wording:

  * the read-only predicate: "a token this store already remembers takes the slot it is already using, and a request carrying no token is remembered under none, so neither needs room" — `Some(token) => map.contains_key(token) || map.len() < MAX`, `None => true`;
  * the writer: refuse without writing when `!map.contains_key(&token) && map.len() >= MAX`, otherwise `insert`.

Both bounds are the same number (`MAX_CREDIT_SPLITS = MAX_CREDITS` and `MAX_CREDIT_TRANSFERS = MAX_CREDITS`), and both pairs are called the same way by their handlers: the handler asks the predicate before it performs the write, then asserts the writer cannot refuse (`debug_assert!(remembered, ...)` in both `split_credit.rs:438` and `transfer_credit.rs:381`). Because the rule lives in two places, the two copies can drift — a change to the "a token already held needs no room" branch, or to the pre-check/insert agreement the handlers' `debug_assert!`s rely on, has to be made twice, and a change made once leaves one of the two handlers asserting an invariant its store no longer keeps.

Single-homing it (one helper over the token map, as this crate already single-homes the tagging decision in `state/tagging.rs` and the page-size rule in `crate::state::page_limit`) changes no response and no stored value: the predicate, the refusal and the bound are identical today.

## Evidence

Copy 1 — services/service-com-amazonaws-billing-awsbilling/src/state/credit_splits.rs:301-326:
```
    pub fn has_room_for_a_credit_split(&self, client_token: Option<&str>) -> bool {
        match client_token {
            Some(token) => {
                self.credit_splits.contains_key(token)
                    || self.credit_splits.len() < MAX_CREDIT_SPLITS
            }
            None => true,
        }
    }
...
    pub fn record_credit_split(&mut self, client_token: String, split: CreditSplit) -> bool {
        if !self.credit_splits.contains_key(&client_token)
            && self.credit_splits.len() >= MAX_CREDIT_SPLITS
        {
            return false;
        }
        self.credit_splits.insert(client_token, split);
        true
    }
```

Copy 2 — services/service-com-amazonaws-billing-awsbilling/src/state/credit_transfers.rs:104-133:
```
    pub fn has_room_for_a_credit_transfer(&self, client_token: Option<&str>) -> bool {
        match client_token {
            Some(token) => {
                self.credit_transfers.contains_key(token)
                    || self.credit_transfers.len() < MAX_CREDIT_TRANSFERS
            }
            None => true,
        }
    }
...
    pub fn record_credit_transfer(
        &mut self,
        client_token: String,
        transfer: CreditTransfer,
    ) -> bool {
        if !self.credit_transfers.contains_key(&client_token)
            && self.credit_transfers.len() >= MAX_CREDIT_TRANSFERS
        {
            return false;
        }
        self.credit_transfers.insert(client_token, transfer);
        true
    }
```

The same bound in both: `services/service-com-amazonaws-billing-awsbilling/src/state/credit_splits.rs:89` — `pub const MAX_CREDIT_SPLITS: usize = MAX_CREDITS;` and `services/service-com-amazonaws-billing-awsbilling/src/state/credit_transfers.rs:52` — `pub const MAX_CREDIT_TRANSFERS: usize = MAX_CREDITS;`.

The same doc sentence in both: credit_splits.rs:298-300 and credit_transfers.rs:101-103 — "A token this store already remembers takes the slot it is already using, and a request carrying no token is remembered under none, so neither needs room."

The two call sites that rely on the pre-check/insert agreement: `services/service-com-amazonaws-billing-awsbilling/src/ops/split_credit.rs:388` (`if !store.has_room_for_a_credit_split(input.client_token.as_deref()) { return Err(split_record_full()); }`) and `services/service-com-amazonaws-billing-awsbilling/src/ops/transfer_credit.rs:354` (`if !store.has_room_for_a_credit_transfer(input.client_token.as_deref()) { return Err(transfer_record_full()); }`).

This crate already single-homes rules of exactly this kind rather than repeating them: `services/service-com-amazonaws-billing-awsbilling/src/state/tagging.rs:7-13` — "`TagResource`, `UntagResource` and `ListTagsForResource` all identify their target the same way and draw the same two lines on it ... so the decision lives here once ... instead of beside each of the three handlers, which cannot then drift apart".

Test coverage of both copies (responses must stay unchanged): `services/service-com-amazonaws-billing-awsbilling/tests/all/credit_split.rs:583` `a_retry_with_the_same_client_token_performs_no_further_split` and `services/service-com-amazonaws-billing-awsbilling/tests/all/credit_transfer.rs:496` `a_retry_with_the_same_client_token_performs_nothing_further`.

## Steps to Reproduce

1. Open services/service-com-amazonaws-billing-awsbilling/src/state/credit_splits.rs and read `has_room_for_a_credit_split` (line 301) and `record_credit_split` (line 318).
2. Open services/service-com-amazonaws-billing-awsbilling/src/state/credit_transfers.rs and read `has_room_for_a_credit_transfer` (line 104) and `record_credit_transfer` (line 121): the same two branches, the same refusal condition and the same bound (`MAX_CREDITS` under two names).
3. Note both handlers call the predicate before the write and then `debug_assert!` the write cannot refuse (split_credit.rs:388/438, transfer_credit.rs:354/381), so the agreement between predicate and writer has to be maintained in two places.
4. Confirm the behaviour is pinned by tests/all/credit_split.rs:583 and tests/all/credit_transfer.rs:496, which a single-homed helper must leave passing unchanged.
