Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 22e2634f8e42df56deb5db392d98feb9d1e3b5ca

# Sharded-collection update screening reads a non-document `u` as an empty replacement, so a command the engine refuses is answered ok:1 with a bogus shard-key write error

_Filed: 2026-12-01T22:13:12Z_
_Operation: CreateCluster | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `22e2634f8e42df56deb5db392d98feb9d1e3b5ca`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

Every elastic cluster's MongoDB data plane is opened by this handler (`state::cluster_data_plane::open_cluster_plane`, create_cluster.rs:285), and the endpoint's own `update` screening (src/state/cluster_data_plane/commands.rs:187-227) reads each statement's change with the local `document_member` helper, which collapses an `u` that is ABSENT or NOT a document (an aggregation-pipeline update, `u: [ {"$set": ...} ]`, which a driver may send at the wire version 13 this endpoint advertises) into an EMPTY document.

`sharding::changes_the_shard_key` then classifies that empty document as a whole-document replacement that would leave the stored document without its shard key, because an empty document carries no `$` modifier and no value at the key's path. So for a SHARDED collection the statement is screened out before the shared command layer ever reads it: the client is answered `ok: 1` with a `writeErrors` entry carrying code 20 and the sentence "Must run update to shard key field in a multi-statement transaction or with retryWrites: true.", and in an ordered batch every statement after it is silently dropped while the reply reports success.

The shared command layer, which owns reading that member, refuses the same command outright (`ok: 0`, "u must be an object"), and that IS what the same statement gets on an unsharded collection of the same cluster (the `keys.key_of(namespace)` early return in sharding.rs:227-229). So a refusal becomes a success plus a refusal about a rule the request never broke, and the local helper's own comment says this layer decides nothing of the kind. A statement carrying `txnNumber` (retryable) is passed through and does get the engine's `ok: 0`, so the two paths disagree about one command.

## Evidence

This crate's own comment says the shared layer decides the member, src/state/cluster_data_plane/commands.rs:305-313:
```
/// A document-valued member of a command, and the empty document for a member that is absent
/// or is not a document at all — which the shared command layer refuses for itself when it
/// runs the command, so nothing here decides that.
fn document_member(command: &Document, member: &str) -> Document {
    match command.get(member) {
        Some(Bson::Document(document)) => document.clone(),
        _ => Document::new(),
    }
}
```
but the code under it DOES decide — commands.rs:211-218 feeds that empty document into the shard-key rule:
```
                    sharding::statement_respects_the_shard_key(
                        &keys,
                        &namespace,
                        statement.get("upsert").is_some_and(query::truthy),
                        retryable,
                        &document_member(statement, "q"),
                        &document_member(statement, "u"),
                    )
```
and src/state/cluster_data_plane/sharding.rs:259-262 turns an empty change into "this replacement drops the shard key":
```
fn changes_the_shard_key(update: &Document, field: &str) -> bool {
    if !update.keys().any(|modifier| modifier.starts_with('$')) {
        return query::value_at(update, field).is_none();
    }
```
with sharding.rs:233-235 refusing it for any non-retryable write:
```
    if !retryable && changes_the_shard_key(update, field) {
        return Err(shard_key_update_needs_a_retryable_write());
    }
```
The screened-out entry is reported as a write error of an otherwise successful command (src/state/cluster_data_plane/sharded_writes.rs:99-111), and an ordered screening stops at it, dropping the rest (sharded_writes.rs:47-52).

Test coverage: tests/all/cluster_mongo_data_plane.rs:943-952 ("RULE: every entry of a write of a SHARDED collection is judged against that collection's shard key") tables only statements whose `u` IS a document (rows at lines 1085-1119), so no test pins the absent/non-document `u` case either way.

## Steps to Reproduce

1. CreateCluster with authType PLAIN_TEXT and poll GetCluster until status is ACTIVE; read `clusterEndpoint`.
2. Open a TLS session to that endpoint and authenticate as the administrator with SCRAM-SHA-1.
3. Send `{"shardCollection": "shop.keyed", "key": {"tenant": "hashed"}}` against `admin` and confirm ok:1.
4. Send an update against `shop` whose statement uses a pipeline change and no transaction number: `{"update": "keyed", "updates": [{"q": {"tenant": "acme"}, "u": [{"$set": {"total": 1}}]}]}`.
5. Observe `ok: 1` with a writeErrors entry of code 20 and the sentence "Must run update to shard key field in a multi-statement transaction or with retryWrites: true." — a shard-key refusal for a statement that names no shard key.
6. Send the same statement against the UNSHARDED collection `shop.carts`: the shared layer answers `ok: 0` "u must be an object". Re-send it against `shop.keyed` with a `txnNumber`: the engine's `ok: 0` comes back instead, so the two paths answer one command two ways.
