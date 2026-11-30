Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: c61ce12cfd434ceb5c69b56599226c4276a9ba07

# A CreateCluster retry that overlaps the call it repeats is answered 409 ConflictException: the client-token ledger is read before the socket-opening await and never re-checked under the final lock

_Filed: 2026-11-30T03:52:47Z_
_Operation: CreateCluster | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `c61ce12cfd434ceb5c69b56599226c4276a9ba07`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

CreateCluster resolves its `@idempotencyToken` replay ONCE, under a lock it takes and releases before it awaits the data-plane socket, and the final lock — the one that refuses a cluster name already taken and that writes the ledger record — never consults the ledger again. The ledger record for a create is written at the very END of that final critical section (`remember_client_token`), so for the whole span between the replay check and that write there is a cluster being minted under the requested name with NO token record naming it.

A retry arriving inside that span (which is exactly when an SDK retries: it reuses the token verbatim when it never saw the first response, and the first call may still be executing) therefore:

* passes the replay check, because the ledger is still empty for that token;
* opens a second TCP/TLS socket through the core, which it then discards;
* reaches the final lock after the first call inserted the name, and is refused with HTTP 409 `ConflictException` / "A cluster already exists with given name" — the exact refusal the handler's own comment says a retry must never get.

The sibling minting path shows the shape of the fix the crate already uses for the same lock gap: `RestoreClusterFromSnapshot` re-judges the cluster name a second time after the socket await, with a comment saying why. `CreateCluster` re-judges the name but not the ledger, so the single thing the token exists to prevent is the one thing that is not re-judged.

## Evidence

The rule the handler states for a retry — src/ops/create_cluster.rs:256-262:
```
        // `clientToken` is this operation's `@idempotencyToken` and the operation is
        // `@idempotent`: an SDK reuses the token verbatim when it retries a call whose
        // response it never saw, so a request carrying a token this service has already
        // served is that retry and is answered with the cluster that call minted — not with
        // a second cluster, and not with the refusal of the name the first call took.
        // Resolved before anything is minted or opened, so a retry costs no cluster, no
        // identity and no socket.
```
The single consult, under a lock that is released at the end of the statement — src/ops/create_cluster.rs:263-270:
```
        let client_token = input.client_token.clone();
        if let Some(cluster) =
            store
                .lock()
                .replayed_cluster(Self::NAME, client_token.as_deref(), None)
        {
            return Ok(CreateClusterOutput { cluster });
        }
```
The await taken with the store deliberately unlocked — src/ops/create_cluster.rs:276-291:
```
        // The cluster's DATA PLANE, opened BEFORE any record is written and with the store NOT
        // locked (opening a socket is asynchronous and this service holds its store across no
        // await)
...
        let opened = state::cluster_data_plane::open_cluster_plane(
```
The final critical section: the name is refused, and only at its end is the token remembered — src/ops/create_cluster.rs:307-318 and :365:
```
        let cluster = {
            let mut guard = store.lock();
            state::ensure_cluster_capacity(guard.clusters.len())
                .map_err(CreateClusterErrorModeled::ServiceQuotaExceededException)?;
            if let Some(existing_arn) = guard.cluster_names.get(&cluster_name) {
                return Err(CreateClusterErrorModeled::ConflictException(
                    state::name_conflict(state::ResourceKind::Cluster, existing_arn),
                )
                .into());
            }
...
            guard.remember_client_token(Self::NAME, client_token.as_deref(), &cluster_arn);
```
The sibling path that DOES re-judge after the same lock gap — src/ops/restore_cluster_from_snapshot.rs:287-292:
```
        let cluster = {
            let mut guard = store.lock();
            // The lock was released while the socket was opened, so the name is judged again:
            // another call may have taken it in between, and exactly one of the two restores
            // may hold it.
            name_is_free(&guard, &cluster_name, &input.cluster_name)?;
```
Test coverage: the rule is pinned only for a SEQUENTIAL retry — tests/all/cluster_write_idempotency.rs:309-317: "The SDK's retry: the identical request with the identical token. It is answered with the cluster that token minted, byte for byte what the first call answered — no second cluster, no refusal of the name the first call took." No row of that suite issues the retry concurrently, while the crate does test overlapping calls elsewhere — tests/all/concurrent_cluster_modification.rs:396-400:
```
        // Both calls are in flight at once against the same cluster.
        let (first, second) = tokio::join!(
            update(&router, &cluster_arn, json!({"shardCapacity": left})),
            update(&router, &cluster_arn, json!({"shardCapacity": right})),
        );
```

## Steps to Reproduce

1. Mount the emulator as tests/all/cluster_write_idempotency.rs does.
2. Build one CreateCluster body with `clusterName: "overlap-retry"` and `clientToken: "11111111-1111-1111-1111-111111111111"`.
3. Issue that same request TWICE at once — `tokio::join!(create(&router, &body), create(&router, &body))`, the pattern tests/all/concurrent_cluster_modification.rs:397 uses — so the second call reaches src/ops/create_cluster.rs:264 while the first is still inside `open_cluster_plane(..).await` (src/ops/create_cluster.rs:283) and has not yet run `remember_client_token` (src/ops/create_cluster.rs:365).
4. Observe that one of the two is answered HTTP 409 `ConflictException` with message "A cluster already exists with given name", instead of the cluster its token minted — the refusal src/ops/create_cluster.rs:256-262 says a retry must never be answered with.
5. Contrast with the sequential retry of the same body, which is answered 200 with the minted cluster (tests/all/cluster_write_idempotency.rs:312).
