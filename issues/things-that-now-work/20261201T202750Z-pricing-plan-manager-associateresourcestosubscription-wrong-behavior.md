Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 5b6db355c360c89cbde0c48ca576f23e9c9961e9

# The "resource is on at most ONE pricing plan" check is weighed in a guard that is released before the write, unlike CreateSubscription's

_Filed: 2026-12-01T20:27:50Z_
_Operation: AssociateResourcesToSubscription | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `5b6db355c360c89cbde0c48ca576f23e9c9961e9`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`AssociateResourcesToSubscription` enforces the crate's "a resource is covered by at most one subscription" rule in a store guard of its OWN (`src/ops/associate_resources_to_subscription.rs:246-260`), then releases that guard, awaits the CloudFront eligibility gate, and only afterwards takes a third guard in which it writes the new resource set (`:284-296`). The write guard re-runs `apply_due_changes` and re-checks the caller's `If-Match`, but it does NOT re-ask whether another subscription has meanwhile taken one of the named resources.

The sibling writer of the same rule does the opposite: `CreateSubscription` drops its guard across the identical `await` and, on re-acquiring it, re-runs the clock, the capacity gate AND `resource_in_another_subscription` in the SAME critical section as the insert (`src/ops/create_subscription.rs:310-347`), explicitly so that "a refused call leaves no subscription behind".

Consequence: while an `AssociateResourcesToSubscription` for a CloudFront-family subscription is suspended inside the eligibility `await` (the only suspension point in the handler, reached whenever the plan family is CloudFront), another in-flight `CreateSubscription` or `AssociateResourcesToSubscription` can take resource R for a different subscription. The suspended call then resumes, finds its own record's eTag unchanged (its own record was never written), and writes `covering` — which still contains R. The store is left with R listed in the `resourceArns` of TWO live subscriptions, the state the crate's own rule says cannot exist, and every later `resource_in_another_subscription` scan, every `GetSubscription`/`ListSubscriptions` answer and the flat-rate coverage they report are computed from that corrupted set. Neither subscription can be repaired by the client: each reports covering R.

The fix is to ask the question in the guard that performs the write (where `CreateSubscription` already asks it); the existing sequential refusal, its message and its `resourceId` are unchanged by that move.

## Evidence

The rule, stated once for the whole crate — `src/state/subscription_resources.rs:356-363` (doc of `resource_in_another_subscription`):
"A resource is on at most ONE pricing plan: the business-rule failure this service models is documented \"the specified resource might already be associated with another subscription\" (`smithy_query(query=\"shape\", shape=\"ValidationException\")`), so a subscription may be sold over a resource only while no other subscription covers it."

This handler, checking it in a guard it then drops — `src/ops/associate_resources_to_subscription.rs:242-260`:
```rust
        // A resource is on at most ONE pricing plan, so a subscription takes a resource on
        // only while no other subscription covers it — the same rule `CreateSubscription`
        // mints under. Weighed under a guard of its own, taken after the record's own state
        // has admitted the change and released before the gate below asks another service.
        {
            let store = state.lock();
            if let Some(taken) = crate::state::resource_in_another_subscription(
                store.subscriptions.values(),
                &resource_arns,
                Some(&arn),
            ) {
```

The suspension point that follows it — `src/ops/associate_resources_to_subscription.rs:269-277`:
```rust
        let ineligible = crate::state::ineligible_resources(
            ctx,
            &region,
            &plan_family,
            &plan_tier,
            &covering,
        )
        .await
        .only_named(&resource_arns);
```

The write guard, which re-checks only the clock and the eTag — `src/ops/associate_resources_to_subscription.rs:284-296`:
```rust
        let mut store = state.lock();
        // Up to the clock first, exactly as the read above was: a change that fell due
        // while the gate ran has happened, with or without this call.
        store.apply_due_changes(crate::state::now());
        // The eTag moves on every write, so a record that still answers to the caller's
        // `If-Match` is the one read above, unchanged while the gate ran.
        let record = resolve(&mut store, &arn, &if_match)?;
        ...
        record.resource_arns = covering;
        record.begin_sync(now);
```
(The eTag comment is true of THIS record and says nothing about other subscriptions' resource sets.)

The sibling that re-asks the question inside the write's own guard — `src/ops/create_subscription.rs:310-347`:
```rust
        let mut store = state.lock();
        // Up to the clock first, exactly as the read above was: ...
        store.apply_due_changes(crate::state::now());
        ...
        // A resource is on at most ONE pricing plan, so a subscription is sold over a
        // resource only while no other subscription covers it — "the specified resource
        // might already be associated with another subscription". The scan is over the
        // stored sets, so it holds for every resource kind and every plan family, and it
        // runs before anything is minted: a refused call leaves no subscription behind.
        if let Some(taken) = crate::state::resource_in_another_subscription(
            store.subscriptions.values(),
            &resource_arns,
            None,
        ) {
```

Test coverage: `tests/all/subscription_refusal_surface.rs:1100-1174` drives the refusal SEQUENTIALLY (holder created, then `AssociateResourcesToSubscription` naming the taken resource → 400 "Cannot add {offending} to subscription {subject_arn}: resource must belong to your account and not be used in another subscription."). No test places a second writer inside this handler's `await`, so nothing pins the released-guard placement, and moving the scan into the write guard leaves every assertion in that table unchanged.

## Steps to Reproduce

1. POST /v1/CreateSubscription {"planFamily":"CloudFront","planTier":"PRO","resourceArns":[<distribution D1>,<web ACL A1>],"approvalMode":"IMMEDIATE"} — note arn S1 and its ETag.
2. POST /v1/CreateSubscription {"planFamily":"CloudFront","planTier":"PRO","resourceArns":[<distribution D2>,<web ACL A2>],"approvalMode":"IMMEDIATE"} — note arn S2 and its ETag.
3. Concurrently (both calls in flight at the same time, which is what makes one of them suspend inside the CloudFront eligibility await): POST /v1/AssociateResourcesToSubscription {"arn":"S1","resourceArns":[<hosted zone Z>]} with S1's ETag, and POST /v1/AssociateResourcesToSubscription {"arn":"S2","resourceArns":[<hosted zone Z>]} with S2's ETag.
4. Observe both answer HTTP 200: each one's `resource_in_another_subscription` scan ran before the other's write, and neither write re-asks the question.
5. GET the two records: POST /v1/GetSubscription {"arn":"S1"} and POST /v1/GetSubscription {"arn":"S2"} — both report Z in `resourceArns`, i.e. one resource is covered by two subscriptions, the state `src/state/subscription_resources.rs:356-363` says cannot exist and that CreateSubscription refuses in its own write guard.
6. For contrast, run the same two-calls-at-once experiment with CreateSubscription over a shared resource: the second call is refused 400 "resource must belong to your account and not be used in another subscription", because that handler re-runs the scan in the guard that inserts.
