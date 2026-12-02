# Local additions to the Smithy model snapshot

`com-amazonaws-devopsagent-devopsagent.json` in this directory is a snapshot of the
published AIDevOps model and is kept EXACTLY as shipped: it is a third-party artefact
consumed at build time by `#[smithy_macros::smithy]`, so an edit there would be invisible
to a reader of the crate's source and lost on the next refresh of the snapshot.

One shape of this service differs on the wire from what the snapshot declares. The
declaration that carries it names a small overlay model beside the snapshot
(`local-additions.json`), so it is generated the same way every modelled shape is — one
member list, one set of constraint traits, no hand-written schema, serializer or
validator. The same mechanism is used by
`services/service-com-amazonaws-guardduty-guarddutyapiservice`
(`smithy-model/local-additions.json` + `src/ops/types/shared_types.rs`) and by
`services/service-com-amazonaws-cloudwatchlogs-logs-20140328`.

## `Asset` carries the identity that created it and the one that last changed it

- **What AWS does**: every read of an asset reports who it belongs to — `creator`, the
  identity that created it, and `editor`, the identity that last changed it, absent while
  nothing has changed it since it was created. Each is an object naming the principal the
  request was signed as (`uid`) and the kind of identity it is (`displayName`).
- **What the snapshot declares**: `Asset` with its six other members only
  (`assetId`, `assetType`, `metadata`, `version`, `createdAt`, `updatedAt`), so neither
  member could be reported at all and every asset this service served was unattributed.
- **Where it is declared**: `src/ops/types/wire_schema.rs` for `Asset` and
  `src/ops/types/attribution_wire.rs` for `AssetIdentity`, both naming
  `local-additions.json`, which restates `Asset` against the snapshot's own member
  targets and `@required` markings with those two members added. Neither file carries
  `@generated`, so a refresh of the snapshot leaves both where they are.

## What else is in the overlay

Only the shapes those member lists target that the snapshot namespace declares, and only
as much of each as codegen reads: `ResourceId` and `AssetType`, each with the constraint
traits the snapshot spells for it, plus the `AssetIdentity` structure the two added
members target. Everything else they target is a prelude shape (`smithy.api#Document`,
`smithy.api#Integer`, `smithy.api#Timestamp`, `smithy.api#String`), which codegen resolves
without a declaration.

`tests/all/asset_attribution_overlay.rs` pins the overlay against the snapshot — what it
restates must still BE what the snapshot declares, and the only members it may add are
those two — beside `tests/all/asset_wire_projection.rs`, which pins the attribution on the
wire across every change that can be made to an asset. If the snapshot is ever refreshed
with these members, the local declarations should give way to it: declare both shapes
where the snapshot's own shapes live and delete this overlay.
