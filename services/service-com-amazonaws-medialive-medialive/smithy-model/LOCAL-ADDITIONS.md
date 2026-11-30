# Local additions to the Smithy model snapshot

`com-amazonaws-medialive-medialive.json` in this directory is a snapshot of the
published MediaLive model and is kept EXACTLY as shipped: it is a third-party
artefact consumed at build time by `#[smithy_macros::smithy]`, so an edit there
would be invisible to a reader of the crate's source and lost on the next
refresh.

AWS answers some operations with members that snapshot does not declare. Each is
declared in this crate's own source instead, from the small overlay model
`local-additions.json` beside the snapshot, so the declaration is generated the
same way every modelled shape is — one member list, one set of constraint
traits, no hand-written schema or serializer. The same mechanism is used by
`services/service-com-amazonaws-workspaces-workspacesservice`
(`smithy-model/local-additions.json` +
`src/ops/types/workspace_properties_types.rs`).

## `SdiSource$Tags`

- **What AWS does**: an operation that reports an SdiSource reports the source's
  tag set with it. Recorded in the `simparity-wire-aws-v1` wire fixtures
  `medialive-sdi-source-lifecycle` (step `task#1`),
  `medialive-sdi-source-quad-mode-transition` (step `task#1`) and
  `medialive-sdi-source-update-changes-type` (step `task#1`), whose
  `CreateSdiSource` body carries `sdiSource.tags` — the empty map, for a create
  that named no tags.
- **What the snapshot declares**: `com.amazonaws.medialive#SdiSource` with seven
  members (`Arn`, `Id`, `Inputs`, `Mode`, `Name`, `State`, `Type`), none of them
  `Tags`.
- **Where it is declared**: `src/ops/types/sdi_source_types.rs`, whose
  `SdiSource` is the single type every operation of this crate reports a source
  through (`CreateSdiSource`, `DescribeSdiSource`, `UpdateSdiSource`,
  `DeleteSdiSource`). It is generated from `local-additions.json`, which restates
  the seven modelled members — with their own targets and `jsonName`s, so every
  enum value and the wire spelling of each key is captured exactly as the
  snapshot spells it — and adds the eighth, targeting the snapshot's own
  `com.amazonaws.medialive#Tags` map.
- **What else is in the overlay**: only the shapes those eight members target,
  and only as much of each as codegen reads — the three enums carry their values
  (that is what validation enforces), the map and the list their key, value and
  member targets, and `__string` its type.

`tests/all/sdi_source_tags_and_statuses.rs` pins both halves: the member on the
wire (the tag set a create reports, tracking the tag writers and agreeing with
`ListTagsForResource`), and that a reported source carries no key outside the
eight the overlay declares. If the snapshot is ever refreshed with `Tags`, the
local declaration should give way to the modelled shape.

## Keeping the two models in step

Two things follow from the overlay being a second model file:

- The scaffold generator renders the service's types from the snapshot AND this
  overlay together, so a refresh can write `SdiSource` back into the `@generated`
  `src/ops/types/shared_types.rs`, carrying the member the overlay adds. That
  rendering cannot compile: the module it lands in is generated against the
  snapshot alone, which declares neither the member nor its target. The shape
  therefore stays declared once, in `src/ops/types/sdi_source_types.rs` against
  the overlay, and the duplicate a refresh writes into `shared_types.rs` is
  removed, leaving the comment that points at this file.
- `smithy_model!` reads the overlay during macro expansion, and a file a proc
  macro reads is invisible to cargo. `sdi_source_types.rs` therefore
  `include_str!`s the overlay as well, so editing it recompiles the declaration —
  and the value sets it validates against — rather than leaving the previous
  build's constraints in place.
