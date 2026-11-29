# Local additions to the Smithy model snapshot

`com-amazonaws-codeartifact-codeartifactcontrolplaneservice.json` in this directory is a
snapshot of the published model and is kept EXACTLY as shipped: it is a third-party
artefact consumed at build time by `#[smithy_macros::smithy]`, so an edit there would be
invisible to a reader of the crate's source and lost on the next refresh of the snapshot.

One member CodeArtifact answers with is absent from that snapshot. The shape that carries
it is declared from a small overlay model beside the snapshot (`local-additions.json`), so
the declaration is generated the same way every modelled shape is — one member list, one
set of constraint traits, no hand-written schema, serializer or validator. The same
mechanism is used by `services/service-com-amazonaws-codeconnections-codeconnections-20231201`
(`smithy-model/local-additions.json` + `src/ops/types/connection_types.rs`).

## `PackageVersionSummary` carries the publish instant

- **What AWS does**: every entry of a `ListPackageVersions` page carries `publishedTime`,
  the instant that version was published — the same instant `DescribePackageVersion`
  reports for the same version, serialized as this protocol's epoch-seconds number.
  Recorded behaviour: the snapshot declares the member on `PackageVersionDescription` and
  not on the summary, while the recorded 200 for the listing carries it on every entry.
- **What the snapshot declares**: `version`, `revision`, `status` and `origin` only.
- **Where it is declared**: `src/ops/types/list_package_versions_types.rs`, naming
  `local-additions.json`, which restates the four members the snapshot declares against
  their own targets — so every length, pattern, value set and `@required` marking is the
  snapshot's own — and adds `publishedTime` targeting the snapshot's `Timestamp`.
  `PackageVersion::summary` fills it from the stored publish instant, the one
  `PackageVersion::description` reports, so a listing and a per-version read cannot
  disagree.

## What else is in the overlay

Only the shapes that member list targets, and only as much of each as codegen reads:
`PackageVersion`, `PackageVersionRevision` and `PackageVersionStatus` with the traits the
snapshot spells for them, `Timestamp`, and `PackageVersionOrigin` as a bare structure —
its own Rust type is generated from the snapshot, and a nested structure serializes
through that type's own declaration.

`tests/all/package_version_summary_published_time.rs` pins the rule on the wire. If the
snapshot is ever refreshed with `publishedTime` on the summary, the local declaration
should give way to it: drop the `model = …` argument and delete the overlay.
