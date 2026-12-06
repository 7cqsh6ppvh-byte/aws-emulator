Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 77dc43250a956b7be2382e4ebe3b53742bd3a239

# ListCertificateAuthorityReplicas reports a deleted replica, with Status DELETED

_Filed: 2026-12-04T14:42:41Z_
_Operation: ListCertificateAuthorityReplicas | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `77dc43250a956b7be2382e4ebe3b53742bd3a239`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The listing is built from every Region the primary remembers, mapping each one through `crate::state::reported_replica`, which reports a replica whenever a CA RECORD still exists under the replica's ARN and copies that record's status verbatim. A replica that was deleted with `DeleteCertificateAuthority` is still a record (status `DELETED`) for the whole of its restoration window, so `ListCertificateAuthorityReplicas` keeps reporting it — with `Status: "DELETED"`, a value `Replica$Status` does not declare as valid.

The operation's own Smithy documentation says the opposite, and the crate's own module documentation quotes that sentence and claims to implement it by reading each replica off its own record — but record EXISTENCE is not the same as the replica not being deleted: a soft-deleted replica's record is still there, and a replica deleted from `CREATING` gets no restoration window at all (`UNRESTORABLE_DELETION_STATUSES`), so its record is never reaped (`is_permanently_deleted` requires `restorable_until.is_some()`) and the listing reports it as `DELETED` forever.

## Evidence

Smithy, `ListCertificateAuthorityReplicas` operation doc (smithy_query query="doc" shape="ListCertificateAuthorityReplicas"): "Lists the replicas of a multi-Region private certificate authority (CA). Call this operation in the Region of the primary CA, and specify the ARN of the primary CA. **The response does not include deleted replicas.**"

Smithy, `Replica$Status` doc (smithy_query query="shape" shape="Replica"): "The status of the replica. Valid values: CREATING ... ACTIVE ... DISABLED ... FAILED" — `DELETED` is not among them.

The crate says it implements that rule — services/service-com-amazonaws-acmpca-acmprivateca/src/state/multi_region.rs:12-16:
```
//! there like any other CA. What the PRIMARY keeps is only the Regions it has replicas in,
//! and every replica is reported from its OWN record ([`replicas_of`]), so a Region whose
//! replica is no longer registered drops out of the listing rather than being reported from
//! what the primary remembers: "the response does not include deleted replicas"
//! (`ListCertificateAuthorityReplicas` docs).
```

The code applies no status filter — services/service-com-amazonaws-acmpca-acmprivateca/src/state/multi_region.rs:332-343:
```
pub fn reported_replica(
    state: &ComAmazonawsAcmpcaAcmprivatecaState,
    arn: &str,
) -> Option<Replica> {
    let record = state.certificate_authorities.get(arn)?;
    let region = parse_certificate_authority_arn(arn)?.region;
    Some(Replica {
        arn: Some(arn.to_string()),
        region: Some(region),
        status: Some(record.status.clone()),
```
and services/service-com-amazonaws-acmpca-acmprivateca/src/state/multi_region.rs:364-370 keeps every Region whose record resolves:
```
    regions
        .into_iter()
        .filter_map(|region| {
            let arn = replica_arn(primary_arn, region)?;
            reported_replica(state, &arn)
        })
```
The handler serialises that list unchanged — services/service-com-amazonaws-acmpca-acmprivateca/src/ops/list_certificate_authority_replicas.rs:248-251:
```
        Ok(ListCertificateAuthorityReplicasOutput {
            next_token,
            replicas: Some(page[..emitted].to_vec()),
        })
```
A deleted record survives the window — src/state.rs:1430-1432 `is_permanently_deleted` returns false whenever `restorable_until` is `None`, and src/state.rs:115 `UNRESTORABLE_DELETION_STATUSES: &[&str] = &[STATUS_CREATING, STATUS_FAILED];` means a replica deleted while `CREATING` keeps that record (and so its listing entry) indefinitely.

Test coverage: the replica listing is exercised in tests/all/private_ca_lifecycle.rs:2546-2572 (`replicas_once_settled`, every replica `ACTIVE`) and :3082-3089 (invalid `NextToken`); no test covers a replica that has been deleted, so nothing pins the current output.

## Steps to Reproduce

1. Create a ROOT CA and activate it (CreateCertificateAuthority → GetCertificateAuthorityCsr → IssueCertificate under template/RootCACertificate/V1 → ImportCertificateAuthorityCertificate) so it is ACTIVE.
2. Call CreateCertificateAuthorityReplica with ReplicaRegion=us-west-2 and wait for the replica to settle to ACTIVE.
3. Call UpdateCertificateAuthority on the replica's ARN (the primary's ARN with the region replaced) with Status=DISABLED, then DeleteCertificateAuthority on that same replica ARN with PermanentDeletionTimeInDays=7.
4. Call ListCertificateAuthorityReplicas with the PRIMARY's CertificateAuthorityArn.
5. Observed: the us-west-2 replica is still in `Replicas`, carrying Status "DELETED". Expected per the operation doc: "The response does not include deleted replicas."
6. Variant that never clears: delete a replica while it is still CREATING (no restoration period is assigned, so the record is never reaped) — the listing reports it as DELETED for the life of the process.
