# Local additions to the Smithy model snapshot

`com-amazonaws-outposts-outpostsolafservice.json` in this directory is a snapshot of the
published model and is kept EXACTLY as shipped: it is a third-party artefact consumed at
build time by `#[smithy_macros::smithy]`, so an edit there would be invisible to a reader
of the crate's source and lost on the next refresh of the snapshot.

One member `CreateSite` answers with is absent from that snapshot. The shape that carries
it is declared from a small overlay model beside the snapshot (`local-additions.json`), so
the declaration is generated the same way every modelled shape is — one member list, one
set of constraint traits, no hand-written schema, serializer or validator. The same
mechanism is used by `services/service-com-amazonaws-codeconnections-codeconnections-20231201`
(`smithy-model/local-additions.json` + `src/ops/types/connection_types.rs`).

## `CreateSiteOutput` carries the minted site id at the top level

- **What AWS does**: the recorded 200 for `CreateSite` carries `SiteId` beside `Site`,
  holding the same site identifier the response's `Site.SiteId` reports. Recorded
  behaviour: the snapshot declares `Site` alone. The id a client reads off the create is
  the handle it feeds its next call.
- **What the snapshot declares**: `Site` only.
- **Where it is declared**: `src/ops/types/create_site_types.rs`, naming
  `local-additions.json`, which restates `Site` against its own target and adds `SiteId`
  targeting the snapshot's `SiteId` — so the id the response carries is held to the same
  shape every other `SiteId` on the wire is. `src/ops/create_site.rs` fills it from the
  same minted id it writes onto the stored site, so the two cannot disagree.

## What else is in the overlay

Only the shapes that member list targets, and only as much of each as codegen reads:
`SiteId` with the length and pattern the snapshot spells for it, and `Site` as a bare
structure — its own Rust type is generated from the snapshot, and a nested structure
serializes through that type's own declaration.

`tests/all/created_identity_and_tag_state.rs` pins the member set and that the top-level
id is the one the created site carries. If the snapshot is ever refreshed with the member,
the local declaration should give way to it: drop the `model = …` argument and delete the
overlay.
