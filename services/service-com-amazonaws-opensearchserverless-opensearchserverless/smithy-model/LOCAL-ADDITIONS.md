# Local additions to the Smithy model snapshot

`com-amazonaws-opensearchserverless-opensearchserverless.json` in this directory is a
snapshot of the published OpenSearch Serverless model and is kept EXACTLY as shipped: it is
a third-party artefact consumed at build time by `#[smithy_macros::smithy]`, so an edit
there would be invisible to a reader of the crate's source and lost on the next refresh.

AWS answers some operations in ways that snapshot does not declare. Each is declared in
this crate's own source instead, from the small overlay model `local-additions.json` beside
the snapshot, so the declaration is generated the same way every modelled shape is — one
member list, one set of constraint traits, no hand-written schema or serializer. The same
mechanism is used by
`services/service-com-amazonaws-codeconnections-codeconnections-20231201`
(`smithy-model/local-additions.json` + `src/ops/types/connection_types.rs`).

## `storageConfiguration` on every collection-group representation

- **What AWS does**: every response that carries a representation of a collection group —
  `CreateCollectionGroup`'s `createCollectionGroupDetail`, the `collectionGroupDetails`
  entries `BatchGetCollectionGroup` answers with, and every `collectionGroupSummaries` row
  of `ListCollectionGroups` — carries a `storageConfiguration` object beside the group's
  other members, whose boolean `v2Enabled` says whether the group's data is held on the
  next-generation storage stack. Recorded in the wire fixtures, where a group created on the
  next generation reads back with `v2Enabled` true and a group on the classic generation with
  false.
- **What the snapshot declares**: `CreateCollectionGroupDetail`, `CollectionGroupDetail` and
  `CollectionGroupSummary` with the members `src/ops/types/collection_group_representation_types.rs`
  restates, no `storageConfiguration` member on any of them, and no shape for that object at
  all.
- **Where it is declared**: `src/ops/types/collection_group_representation_types.rs`, whose
  three structures are the ones every collection-group response is rendered into — all three
  from the single stored record (`state::CollectionGroupRecord`), so a create, a read and a
  listing row of one group cannot report it differently. They are generated from
  `local-additions.json`, which restates the members the snapshot declares — against their
  own targets, so every value set, length and pattern is captured exactly as the snapshot
  spells it — and adds the one AWS answers with. The object's `v2Enabled` is a
  `smithy.api#Boolean`, read off the group's stored `ServerlessGeneration`
  (`CollectionGroupRecord::storage_configuration`).

## What else is in the overlay

Only the shapes those members target, and only as much of each as codegen reads: the enums
carry their values (that is what validation enforces), the scalars their type, length and
pattern, the list its member and length. A nested structure a restated member targets is
named with its type alone — its own declaration stays in the generated module the snapshot
renders.

`tests/all/collection_group_storage_configuration.rs` pins both halves: the member on the
wire, through the create, the read and the listing of groups on both storage stacks, and the
overlay against the snapshot it restates — compared declaration for declaration (type,
members, enum values and constraint traits, documentation aside) in
`the_local_additions_overlay_restates_the_snapshot_but_for_what_aws_answers`. If the snapshot
is ever refreshed with `storageConfiguration`, with a member the overlay does not restate, or
with a changed target, value set or constraint, that test fails — and the local declarations
should then give way to the modelled shapes.

`tests/all/list_collection_group_rows_storage_configuration.rs` pins the half the listing
owns: the member on every `collectionGroupSummaries` row of every page, whatever page bound
the request named, and after a write that moved the group.
