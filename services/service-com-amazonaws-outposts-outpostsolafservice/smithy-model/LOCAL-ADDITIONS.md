# Local additions to the Smithy model snapshot

`com-amazonaws-outposts-outpostsolafservice.json` in this directory is a snapshot of the
published model and is kept EXACTLY as shipped: it is a third-party artefact consumed at
build time by `#[smithy_macros::smithy]`, so an edit there would be invisible to a reader
of the crate's source and lost on the next refresh of the snapshot.

Some members the recorded responses carry are absent from that snapshot. Each shape that
carries one is declared from a small overlay model beside the snapshot
(`local-additions.json`), so the declaration is generated the same way every modelled
shape is — one member list, one set of constraint traits, no hand-written schema,
serializer or validator. The same mechanism is used by
`services/service-com-amazonaws-codeconnections-codeconnections-20231201`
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

## `CatalogItem` carries the rack descriptors of the hardware it publishes

- **What AWS does**: the recorded 200 for a published rack SKU reports, beside the
  members the snapshot declares, what KIND of hardware the item is and how it is built:
  `ItemClass` (rack or server), `Dimensions` (its form factor), `CurrentType` (the power
  current its hardware takes), `RackUnitHeight` (its height in rack units) and
  `SupportedUplinkGiB` (the same uplink speeds the item reports in `SupportedUplinkGbps`).
  Recorded behaviour: the snapshot declares none of the five. A client choosing hardware
  filters and displays on exactly those facts.
- **What the snapshot declares**: `CatalogItemId`, `ItemStatus`, `EC2Capacities`,
  `PowerKva`, `WeightLbs`, `SupportedUplinkGbps`, `SupportedStorage` and `RackScalingType`.
- **Where it is declared**: `src/ops/types/shared_types.rs`, naming
  `local-additions.json`, which restates the snapshot's member list against its own
  targets and adds the five — `ItemClass` against the snapshot's own `CatalogItemClass`
  value set, the uplink list against the integer the snapshot's uplink list is of, and the
  three descriptor codes as strings, because the snapshot spells no value set for them.
  `src/state/catalog.rs` publishes each item's own values, so `GetCatalogItem` and
  `ListCatalogItems` report one catalog.

## What else is in the overlay

Only the shapes those member lists target, and only as much of each as codegen reads:
`SiteId` and `SkuCode` with the length and pattern the snapshot spells for them, the
snapshot's enums and lists restated, and `Site` and `EC2Capacity` as bare structures —
their own Rust types are generated from the snapshot, and a nested structure serializes
through that type's own declaration.

`tests/all/created_identity_and_tag_state.rs` pins the create's member set and that the
top-level id is the one the created site carries;
`tests/all/catalog_item_specification.rs` and
`tests/all/catalog_item_rack_descriptors.rs` pin the catalog item's. If the snapshot is
ever refreshed with a member, the local declaration should give way to it: drop the
`model = …` argument once the overlay declares nothing the snapshot does not.
