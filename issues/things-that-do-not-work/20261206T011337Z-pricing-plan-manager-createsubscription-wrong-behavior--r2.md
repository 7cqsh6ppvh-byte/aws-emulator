Issue-Severity: LOW
Issue-Gap-Class: wrong-behavior
Issue-Commit: 061b7a390e1114d905b1eabda12bfc9db4acb17a

# CreateSubscription dates the record it writes by a clock read BEFORE the awaited eligibility gate, the instant its sibling writer explicitly refuses to use

_Filed: 2026-12-06T01:13:37Z_
_Operation: CreateSubscription | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `061b7a390e1114d905b1eabda12bfc9db4acb17a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`CreateSubscription` reads the clock once, before it suspends on the CloudFront eligibility gate, and then uses that stale instant for everything it writes: the minted ARN digest, `createdAt`, `updatedAt` and the activation touch. The same handler re-reads the clock for the store it writes into (`store.apply_due_changes(crate::state::now())`), so one call ends up using two different instants for the same store — the store is advanced to the real clock, while the record inserted into it is stamped with an instant from before the gate ran.

The crate states the opposite rule for the other handler that suspends on the same gate. `AssociateResourcesToSubscription` deliberately re-reads the clock after its await and dates its write by that instant, with a comment saying why: the write must be dated by "the state it lands in rather than from an instant the gate has since left behind". `CreateSubscription` skips exactly that normalisation, so the `createdAt`/`updatedAt` a brand-new subscription reports precede the write by however long the in-process CloudFront `GetDistribution` call took.

## Evidence

The clock read BEFORE the await — `src/ops/create_subscription.rs:270`:
```rust
        let now = crate::state::now();
```
The await it is read across — `src/ops/create_subscription.rs:308-315`:
```rust
        let ineligible = crate::state::ineligible_resources(
            ctx,
            &region,
            &plan_family,
            &plan_tier,
            &resource_arns,
        )
        .await;
```
A FRESH clock for the store, in the same call — `src/ops/create_subscription.rs:320-325`:
```rust
        let mut store = state.lock();
        // Up to the clock first, exactly as the read above was: a change that fell due while
        // the eligibility gate ran has happened, with or without this call. ...
        store.apply_due_changes(crate::state::now());
```
but the STALE one for the record that is written — `src/ops/create_subscription.rs:381` and `:386-405`:
```rust
        let arn = crate::state::mint_subscription_arn(sequence, now);
...
            created_at: now,
            updated_at: now,
...
        record.record_initial_activation(now);
```

The sibling writer that states the rule this one breaks — `src/ops/associate_resources_to_subscription.rs:264-271`:
```rust
        let mut store = state.lock();
        // Up to the clock first, exactly as the read above was: a change that fell due
        // while the gate ran has happened, with or without this call. The instant is read
        // HERE and is the one the write below is dated by, so the change this call starts
        // is owed its span from the state it lands in rather than from an instant the gate
        // has since left behind.
        let applied_at = crate::state::now();
        store.apply_due_changes(applied_at);
```
and it dates its write by that instant — `src/ops/associate_resources_to_subscription.rs:306`:
```rust
        record.begin_sync(applied_at);
```

The members affected are modelled `@required` instants — `smithy_query(query="shape", shape="Subscription")`:
> `createdAt` — "The date and time when the subscription was created, in ISO 8601 format."
> `updatedAt` — "The date and time when the subscription was last modified, in ISO 8601 format."

Test coverage: `tests/all/subscription_wire_form.rs` and `tests/all/list_subscriptions_summary_wire_form.rs` pin the FORM of the published instants, and `tests/all/listed_token_is_the_if_match_token.rs:300-304` pins that the listing and the read name the same instants; no test pins WHICH clock read a create stamps, so nothing in the crate justifies the divergence from the sibling's stated rule.

## Steps to Reproduce

1. POST /v1/CreateSubscription {"planFamily":"CloudFront","planTier":"PRO","resourceArns":[<a CloudFront distribution the emulated CloudFront holds>,<the WAF web ACL fronting it>],"approvalMode":"IMMEDIATE"} — the handler suspends on `ineligible_resources` to ask CloudFront `GetDistribution`.
2. Observe the returned `subscription.createdAt`/`updatedAt`: they carry the instant read at `create_subscription.rs:270`, before that suspension, not the instant the record was inserted at line 411.
3. Compare with `AssociateResourcesToSubscription` on the same subscription, which re-reads the clock after its own gate (`associate_resources_to_subscription.rs:270`) and dates its write by that later instant.
4. Within the one CreateSubscription call, note that `store.apply_due_changes` is given `crate::state::now()` at line 325 while the record written three statements later is stamped `now` from line 270 — two different instants for one call.
