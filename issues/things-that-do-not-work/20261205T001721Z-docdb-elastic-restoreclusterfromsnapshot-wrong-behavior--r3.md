Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: b1dda6e4da0f84b435ee830a51b19956d76d741d

# A restore that names no kmsKeyId inherits the snapshot's key, where the member documents the account default encryption key

_Filed: 2026-12-05T00:17:21Z_
_Operation: RestoreClusterFromSnapshot | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `b1dda6e4da0f84b435ee830a51b19956d76d741d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`RestoreClusterFromSnapshot` resolves an absent `kmsKeyId` by INHERITING the source snapshot's key. The member's own documentation states the opposite behaviour for exactly that case: "If an encryption key is not specified here, Amazon DocumentDB uses the default encryption key that KMS creates for your account."

The crate already implements that documented rule — `state::AWS_OWNED_KMS_KEY` exists for nothing else, and its doc comment quotes the identical sentence off `CreateClusterInput$kmsKeyId` — and `CreateCluster` applies it for an absent `kmsKeyId`. The restore path, which mints a CLUSTER just as `CreateCluster` does and holds every other cluster member to the same rules `CreateCluster` holds them to (it calls `validate_cluster_name`, `validate_shard_capacity`, `validate_kms_key_id`, … "The restored cluster is a NEW cluster, so every value the request may carry for it is held to the same rule `CreateCluster` holds it to"), skips that one helper and falls back to inheritance instead.

The inheritance rule it applies is the one `CopyClusterSnapshotInput$kmsKeyId` documents ("If you don't specify a value for KmsKeyId, then the copy of the elastic cluster snapshot is encrypted with the same AWS KMS key as the source elastic cluster snapshot") — which `CopyClusterSnapshot` correctly implements and quotes in its own comment. So one of the two sentences is being applied to both members: a restore under an absent `kmsKeyId` reports the source snapshot's customer key where the modelled member says it reports the account default key (which this crate reports as `AWS_OWNED_KMS_KEY`).

Observable only when the source snapshot carries an explicit key: a snapshot of a cluster created without `kmsKeyId` already carries the `AWS_OWNED_KMS_KEY` sentinel, so inheritance and the documented default coincide there.

## Evidence

The model sentence for the member — `smithy_query(query="doc", shape="RestoreClusterFromSnapshotInput", member="kmsKeyId")`:
```
<p>If an encryption key is not specified here, Amazon DocumentDB uses the
        default encryption key that KMS creates for your account. Your account
        has a different default encryption key for each Amazon Region.</p>
```

What the handler does instead — src/ops/restore_cluster_from_snapshot.rs:336 (inside the record it mints):
```
                kms_key_id: input.kms_key_id.unwrap_or(snapshot_kms_key_id),
```
under its general inheritance comment, src/ops/restore_cluster_from_snapshot.rs:309-311:
```
            // Everything the request does not carry comes from the snapshot's record of the
            // cluster it was taken from; the members `RestoreClusterFromSnapshot` models are
            // the ones a restore may change.
```

The crate already holds the rule the member documents — src/state.rs:693-699:
```
/// The default `kmsKeyId` a cluster created without one reports.
///
/// `CreateClusterInput$kmsKeyId` documents that "If an encryption key is not
/// specified, Amazon DocumentDB uses the default encryption key that KMS creates for
/// your account"; DocumentDB reports that case as this sentinel rather than as an
/// account-specific key ARN.
pub const AWS_OWNED_KMS_KEY: &str = "AWS_OWNED_KMS_KEY";
```
and the sibling minting handler applies it — src/ops/create_cluster.rs:356-358:
```
                kms_key_id: input
                    .kms_key_id
                    .unwrap_or_else(|| state::AWS_OWNED_KMS_KEY.to_string()),
```
while the restore path, which states it holds every member to `CreateCluster`'s rules (src/ops/restore_cluster_from_snapshot.rs:190-192 "The restored cluster is a NEW cluster, so every value the request may carry for it is held to the same rule `CreateCluster` holds it to"), does not.

The inheritance rule belongs to the OTHER operation, whose own doc says so — src/ops/copy_cluster_snapshot.rs:218-222:
```
        // Absent a `kmsKeyId` the copy is encrypted with the same key as the source
        // snapshot, as `CopyClusterSnapshotInput$kmsKeyId` documents. Every snapshot
        // this service holds carries a key — an explicit one or the AWS-owned sentinel
        // — so there is no unencrypted source for which a named key is refused.
        let kms_key_id = input.kms_key_id.unwrap_or_else(|| source.kms_key_id.clone());
```

Test coverage: the current choice is pinned by tests/all/maintenance_and_restore.rs:838-859, whose stated reason is the generic inheritance rule rather than this member's own sentence —
```
        for member in [
            "shardCapacity",
            "shardInstanceCount",
            "kmsKeyId",
            ...
            "case {label_of_case:?}: {member} must be the request's value when it \
             carries one and the snapshot's otherwise, ..."
```
with the row that exercises it at tests/all/maintenance_and_restore.rs:724-739 (source `"kmsKeyId": "arn:aws:kms:eu-west-2:000000000000:key/abc"`, `overrides: json!({})`). No comment, constant or test in the crate states a reason for departing from this member's documented absent-case behaviour.

## Steps to Reproduce

1. POST /cluster with {"clusterName":"sourcebravo","authType":"PLAIN_TEXT","adminUserName":"dbadmin","adminUserPassword":"Secret123","shardCapacity":2,"shardCount":1,"kmsKeyId":"arn:aws:kms:eu-west-2:000000000000:key/abc"} — the cluster reports kmsKeyId arn:aws:kms:eu-west-2:000000000000:key/abc.
2. POST /cluster-snapshot with {"clusterArn":"<that ARN>","snapshotName":"restorable"} — the snapshot carries the same kmsKeyId.
3. POST /cluster-snapshot/{snapshotArn}/restore with {"clusterName":"restoredone"} and NO kmsKeyId member.
4. Read the response's cluster.kmsKeyId: it is arn:aws:kms:eu-west-2:000000000000:key/abc (the source snapshot's key), where RestoreClusterFromSnapshotInput$kmsKeyId documents the account's default KMS key — the case this crate reports as AWS_OWNED_KMS_KEY and which POST /cluster with no kmsKeyId does report.
5. For the contrast, POST /cluster with no kmsKeyId: that cluster reports kmsKeyId AWS_OWNED_KMS_KEY from the identical doc sentence.
