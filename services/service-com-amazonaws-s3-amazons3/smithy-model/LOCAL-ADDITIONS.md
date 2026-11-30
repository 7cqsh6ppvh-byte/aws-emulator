# Local additions to the Smithy model snapshot

`com-amazonaws-s3-amazons3.json` in this directory is a snapshot of the
published Amazon S3 model and is kept EXACTLY as shipped: it is a third-party
artefact consumed at build time by `#[smithy_macros::smithy]`, so an edit there
would be invisible to a reader of the crate's source and lost on the next
refresh.

One member of the service admits values the snapshot does not declare. It is
declared in this crate's own source instead, from the small overlay model
`local-additions.json` beside the snapshot, so the declaration is generated the
same way every modelled shape is — one member list, one set of constraint
traits, no hand-written schema or serializer. The same mechanism is used by
`services/service-com-amazonaws-xray-awsxray`
(`smithy-model/local-additions.json` +
`src/ops/types/update_trace_segment_destination_types.rs`), by
`services/service-com-amazonaws-ecrpublic-spencerfrontendservice` and by
`services/service-com-amazonaws-connectcampaigns-amazonconnectcampaignservice`,
whose overlay restates an operation input whose enforced constraint is not the
published one.

## `TargetGrant$Permission`

- **What AWS does**: a `PutBucketLogging` `TargetGrants` grant is a grant on the
  delivered log objects, and S3 accepts for it any permission of its access
  control list vocabulary — `com.amazonaws.s3#Permission`, which the service
  declares as `FULL_CONTROL`, `WRITE`, `WRITE_ACP`, `READ` and `READ_ACP`. The
  grant every server-access-logging setup needs is one to the log delivery group
  (`http://acs.amazonaws.com/groups/s3/LogDelivery`) with `READ_ACP`, which S3
  stores and `GetBucketLogging` reports back unchanged.
- **What the snapshot declares**: `com.amazonaws.s3#BucketLogsPermission` with
  `FULL_CONTROL`, `READ` and `WRITE` only, so the two `_ACP` permissions would be
  refused as values outside the type — `MalformedXML`, the refusal this service
  words for a document the published schema does not admit — and server access
  logging could not be configured at all.
- **Where it is declared**: `src/ops/types/target_grant_types.rs`, the ONE
  `TargetGrant` type of this crate, which the `LoggingEnabled` container of both
  `PutBucketLogging` and `GetBucketLogging` reaches through `TargetGrants`, so
  the permissions a request may carry and the ones a report brings back are the
  same set. The values a grant is admitted from is
  `ADMITTED_TARGET_GRANT_PERMISSIONS`, beside it; a grant is then judged by the
  one rule every grant of this service is judged by
  (`crate::state::validate_acl_grants`, over `PERMISSION_VALUES`).
- **What else is in the overlay**: only the shapes that type's members target —
  the permission enum with the set the service admits, and `Grantee` as the
  structure it is, which is all codegen reads of a structure-typed member's
  target (the `Grantee` type itself is declared from the snapshot, in
  `src/ops/types/shared_types.rs`). The member traits are restated exactly as
  the snapshot spells them, the `xsi` namespace on the grantee included.

`tests/all/bucket_logging_target_grant_permissions.rs` pins both halves: the
overlay against the snapshot, so a restatement that drops a member or a value
fails; and the wire, where every admitted permission is configured and reported
back and a value outside the set is refused. If the snapshot is ever refreshed
with the wider set, that suite fails — and the local declaration should then
give way to the modelled shape.
