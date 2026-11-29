Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 8565bd0ec89e2366fe173af47a88d7e42266b5ba

# The client-token ledger key omits the cluster, so one token used on two clusters evicts the first record and its retry is answered with a 409 instead of a replay

_Filed: 2026-11-29T20:00:07Z_
_Operation: UpdateCluster | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `8565bd0ec89e2366fe173af47a88d7e42266b5ba`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`IdempotencyLedger` is keyed by `(operation, clientToken)` ALONE, while `replayed_cluster` filters the record it finds by the cluster the request addresses (`on_cluster`). The two disagree: when the same `clientToken` is carried on `UpdateCluster` for a SECOND cluster, the lookup correctly declines to replay (the ARNs differ) and the update is applied to that second cluster — but `remember` then writes the SAME key again, overwriting the ARN of the first cluster and silently dropping the only record of the first call.

From that moment the SDK's retry of the FIRST update is no longer recognised as a retry: `replayed_cluster` finds the second cluster's ARN, the `on_cluster` filter rejects it, and the handler falls through and applies the change a second time. Because the first cluster's change is still in flight (the record carries `change_in_flight_until`), `ensure_modifiable` refuses that retry with `ConflictException` (HTTP 409, `Can't perform operation on cluster as it's in use`) — precisely the outcome the handler's own comment says resolving the token first exists to prevent, and precisely the outcome the ledger's module doc says the ledger exists to prevent.

The same eviction also leaves the LRU bookkeeping inconsistent: `order` is only pushed when the insert is new, so the overwritten key keeps the first call's position in the eviction queue.

## Evidence

The rule, stated by the ledger itself — src/state/idempotency.rs:13-17:
```
//! The ledger below is that record — `(operation, clientToken)` -> the `clusterArn` the call
//! it served acted on — and it is what makes a retry of a create answer the cluster
//! that token already minted rather than refusing the name it took, and a retry of an
//! update answer the cluster that token already changed rather than refusing it as a
//! second modification of a cluster whose change is still in flight.
```

And restated by the handler at the point of use — src/ops/update_cluster.rs:238-243:
```
// `clientToken` is this operation's `@idempotencyToken` and the operation is
// `@idempotent`: a request carrying a token this service has already applied to
// this cluster is the SDK's retry of that call, so it is answered with the cluster
// that call produced and applies nothing again. Resolved BEFORE the status gate
// below, because the change such a retry repeats is the very change still in
// flight — gating it would answer a retry with a conflict.
```

The code that breaks it — src/state/idempotency.rs:63-71 (an insert under an existing key overwrites the ARN, and `order` is not re-pushed):
```
    pub fn remember(&mut self, operation: &str, token: &str, cluster_arn: &str) {
        let key = (operation.to_string(), token.to_string());
        if self
            .by_token
            .insert(key.clone(), cluster_arn.to_string())
            .is_none()
        {
            self.order.push_back(key);
        }
```

…together with the cluster filter that makes the surviving record useless for the first cluster — src/state/idempotency.rs:121-124:
```
        let cluster_arn = self.client_tokens.cluster_arn_for(operation, client_token?)?;
        if on_cluster.is_some_and(|requested| requested != cluster_arn) {
            return None;
        }
```

The fall-through path that then answers the retry — src/ops/update_cluster.rs:244-263:
```
        if let Some(cluster) = guard.replayed_cluster(
            Self::NAME,
            input.client_token.as_deref(),
            Some(&input.cluster_arn),
        ) {
            return Ok(UpdateClusterOutput { cluster });
        }
        ...
        state::ensure_modifiable(record).map_err(UpdateClusterErrorModeled::ConflictException)?;
```
with the refusal text at src/state.rs:1105: `pub const CLUSTER_IN_USE: &str = "Can't perform operation on cluster as it's in use";`

Test coverage: tests/all/cluster_write_idempotency.rs:588-625 (`an_update_token_remembered_against_one_cluster_does_not_answer_another`) pins only the first two calls — that the second cluster's update is applied to and answered about THAT cluster. It never retries the first update afterwards, so the eviction is unpinned and a per-cluster ledger key leaves that test passing unchanged.

## Steps to Reproduce

1. POST /cluster twice to create clusters `token-scope-one` and `token-scope-two`; poll GET /cluster/{arn} until both report ACTIVE.
2. PUT /cluster/{arnOne} with body {"clientToken":"33333333-3333-3333-3333-333333333333","shardCapacity":4} → 200, cluster A reported UPDATING.
3. PUT /cluster/{arnTwo} with the SAME clientToken and {"shardCapacity":4} → 200, applied to cluster B (this overwrites the ledger entry for that token).
4. Immediately replay step 2 byte for byte (the SDK's retry of a call whose response it never saw).
5. Expected (per src/state/idempotency.rs:13-17 and src/ops/update_cluster.rs:238-243): 200 with the cluster that token already changed, applying nothing again.
6. Actual: the ledger no longer names cluster A, so the retry is treated as a new modification; cluster A's change is still in flight, so `ensure_modifiable` answers 409 ConflictException "Can't perform operation on cluster as it's in use".
