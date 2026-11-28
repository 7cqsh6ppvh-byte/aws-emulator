# Local additions to the Smithy model snapshot

`com-amazonaws-mediapackagevod-mediapackagevod.json` in this directory is the
upstream AWS Elemental MediaPackage VOD model, kept EXACTLY as the model update
wrote it: it is a third-party artefact consumed at build time by
`#[smithy_macros::smithy]`, so an edit there would be invisible to a reader of
the crate's source and lost on the next refresh.

AWS answers two of the packaging-group writes with one member that snapshot does
not declare on their output shapes. It is declared in this crate's own source
instead, from the small overlay model `local-additions.json` beside the snapshot,
so the declaration is generated the same way every modelled shape is — one member
list, one set of wire traits, no hand-written schema or serializer. The same
mechanism is used by
`services/service-com-amazonaws-cloudwatchomni-cloudwatchomnifrontend`
(`smithy-model/local-additions.json` + `src/ops/types/get_view_types.rs`) and by
`services/service-com-amazonaws-artifact-artifact`
(`smithy-model/local-additions.json` + `src/ops/types/report_catalog_types.rs`).

## `ConfigureLogsResponse$ApproximateAssetCount` and `CreatePackagingGroupResponse$ApproximateAssetCount`

- **What AWS does**: every packaging-group read and write answers with the same
  group projection — `approximateAssetCount` among its members, `0` for a group
  holding no assets.
- **What the snapshot declares**: `ApproximateAssetCount` (`jsonName`
  `approximateAssetCount`, target `__integer`) on
  `DescribePackagingGroupResponse` and `UpdatePackagingGroupResponse`, but not on
  `ConfigureLogsResponse` or `CreatePackagingGroupResponse`.
- **Where it is declared**: `src/ops/types/configure_logs_types.rs` and
  `src/ops/types/create_packaging_group_types.rs`, each naming
  `local-additions.json` on its output shape only
  (`model = "smithy-model/local-additions.json"`); their inputs, and every other
  shape of this crate, are still declared from the snapshot. The overlay restates
  the two shapes with the snapshot's own member targets and `jsonName` traits, and
  adds the one member the snapshot lacks.
- **What else is in the overlay**: only the shapes those members target —
  `Authorization`, `EgressAccessLogs`, `Tags`, `__string` and `__integer` — and
  only as much of each as codegen reads.
- **How the value is produced**: counted from the assets stored in the group at
  answer time (`crate::state`'s `asset_count`), exactly as every other read of
  that member counts it. It is never stored, so neither of these calls can change
  it.

`tests/all/packaging_group_asset_count.rs` pins both halves: the member on the
wire for every packaging-group write and read that projects it, and the
snapshot's own member list, which the local declarations must cover in full. If
the snapshot is ever refreshed with `ApproximateAssetCount` on those two output
shapes, or with a member the overlay does not restate, that suite fails — and the
local declarations should then give way to the modelled shapes.
