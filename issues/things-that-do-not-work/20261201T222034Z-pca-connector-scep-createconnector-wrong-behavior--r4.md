Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: e6b67c6e7fea11bf76358a910f515b4f8f04168b

# CreateConnector anchors the connector's pending transition, timestamps and settle to an instant captured before two cross-service await hops

_Filed: 2026-12-01T22:20:34Z_
_Operation: CreateConnector | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `e6b67c6e7fea11bf76358a910f515b4f8f04168b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`CreateConnector` captures `now` as the FIRST statement of `handle`, then makes two in-process cross-service round trips (`private_ca::resolve(..).await` into ACM-PCA's own front door, and `vpc_endpoint::resolve(..).await` into EC2's) before it ever takes this service's lock. That same stale `now` is then used for three things:

1. `store.settle(now)` — so a transition the clock made due DURING the hops is not materialised by this call, even though `settle`'s own doc says a handler "may write only a change that was already due at this instant"; the instant passed is not the instant of the write.
2. `due_at: now + crate::state::TRANSITION_SPAN` — the new connector's `CREATING -> ACTIVE/FAILED` transition is scheduled relative to a point in the past. `TRANSITION_SPAN` is 500 ms, so whenever the two SDK hops together take longer than that, the record is inserted with its transition ALREADY due and the first reader after the 202 settles it instantly. That directly breaks the rule the constant's own doc states: the span "is deliberately non-zero, so a caller reading straight after the call still observes the transient status — and the state errors that go with it". Whether a caller ever sees `CREATING` (and the `ValidationException` / `INVALID_STATE` refusals that go with it on `CreateChallenge` and `GetChallengePassword`) therefore depends on how long an unrelated peer service took to answer, which is nondeterministic.
3. `created_at: now, updated_at: now` — the connector reports an instant from before the hops rather than the instant its record was written.

Every sibling handler in this crate captures the instant immediately before taking the lock, with nothing awaited in between, so this handler is the only place in the crate where the "now" a record is stamped and scheduled with is separated from the write by unbounded I/O. The defect is the separation, not the value of the span.

## Evidence

The rule the code breaks, in this crate's own state module — services/service-com-amazonaws-pcaconnectorscep-pcaconnectorscep/src/state.rs:159-165:

```
/// teardown) and is deliberately non-zero, so a caller reading straight after the call still
/// observes the transient status — and the state errors that go with it — as it does against
/// the real service. The instant it comes due is stored on the record
/// ([`PendingTransition::due_at`]) and materialised by [`StoredConnector::settle`];
/// nothing sleeps.
pub const TRANSITION_SPAN: Duration = Duration::from_millis(500);
```

and state.rs:508-510:

```
    /// Called at the top of each handler, reporting ones included: they may write only a
    /// change that was already due at this instant.
    pub fn settle(&mut self, now: SystemTime) {
```

The handler that breaks it — src/ops/create_connector.rs:209:

```
        let now = ::std::time::SystemTime::now();
```

followed, BEFORE the lock, by two awaited hops into other emulated services — create_connector.rs:266-268:

```
            let private_ca =
                crate::service::private_ca::resolve(ctx, &region, &input.certificate_authority_arn)
                    .await;
```

and create_connector.rs:313-315:

```
                            crate::service::vpc_endpoint::resolve(ctx, &region, vpc_endpoint_id)
                                .await
                                .failure_reason()
```

and only then create_connector.rs:322-324:

```
        let state = crate::state::service_state(&*self.engine).ok_or_else(store_unavailable)?;
        let mut store = state.lock();
        store.settle(now);
```

with the stale instant reused at create_connector.rs:483 and 486-487:

```
                due_at: now + crate::state::TRANSITION_SPAN,
...
            created_at: now,
            updated_at: now,
```

The sibling handlers of the SAME crate capture the instant immediately before the lock, with nothing awaited in between — src/ops/create_challenge.rs:185 and 191-193:

```
        let now = ::std::time::SystemTime::now();
...
        let state = crate::state::service_state(&*self.engine).ok_or_else(store_unavailable)?;
        let mut store = state.lock();
        store.settle(now);
```

and src/ops/delete_connector.rs:168 and 173-175:

```
        let now = ::std::time::SystemTime::now();
...
        let mut store = state.lock();
        store.settle(now);
```

Test coverage of the area, and why it does not catch this: tests/all/harness.rs:22-28 states the clock helpers exist so "a case about a transient status neither sleeps for the transition span nor races it", and tests/all/connector_reference_resolution.rs:382 — the one suite where the ACM-PCA and EC2 hops actually run — reaches into state with `harness::hold_pending(&emulator.engine, &arn);` before asserting `STATUS_CREATING` (connector_reference_resolution.rs:386), so no case ever measures the real elapsed hop time against the 500 ms span.

## Steps to Reproduce

1. Register the SCEP service alongside the ACM-PCA and EC2 emulators on one router, as tests/all/connector_reference_resolution.rs:89-93 does.
2. Create an ACTIVE private CA and a VPC endpoint, then call CreateConnector naming both, so both `private_ca::resolve(..).await` (create_connector.rs:266) and `vpc_endpoint::resolve(..).await` (create_connector.rs:313) run between the `now` captured at create_connector.rs:209 and the `due_at: now + TRANSITION_SPAN` stored at create_connector.rs:483.
3. Immediately call GetConnector with the returned ConnectorArn, without touching the engine state.
4. Observe that whether `Status` is `CREATING` or already settled depends on how long those two peer-service hops took: once they exceed crate::state::TRANSITION_SPAN (500 ms, state.rs:165), the record was inserted with `due_at` already in the past, so the first read settles it and the transient status the constant's doc promises ("a caller reading straight after the call still observes the transient status", state.rs:159-161) is never observable.
5. Compare with DeleteConnector (delete_connector.rs:168-175), which captures the instant and locks with nothing awaited in between, so its DELETING window is always the full span.
