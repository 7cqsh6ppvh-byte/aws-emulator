# Local additions to the Smithy model snapshot

`com-amazonaws-customerprofiles-customerprofiles-20200815.json` in this directory is a
snapshot of the published Customer Profiles model and is kept EXACTLY as shipped: it is a
third-party artefact consumed at build time by `#[smithy_macros::smithy]`, so an edit there
would be invisible to a reader of the crate's source and lost on the next refresh.

AWS answers one operation with a member that snapshot does not declare. It is declared in
this crate's own source instead, from the small overlay model `local-additions.json` beside
the snapshot, so the declaration is generated the same way every modelled shape is — one
member list, one set of traits, no hand-written schema or serializer. The same mechanism is
used by `services/service-com-amazonaws-workspaces-workspacesservice`
(`smithy-model/local-additions.json` + `src/ops/types/workspace_properties_types.rs`).

## `DomainStats$PendingIngestionObjectCount`

- **What AWS does**: `GetDomain` reports `Stats.PendingIngestionObjectCount` beside the
  other counters of `DomainStats` — recorded in the `simparity-wire-aws-v1` wire fixtures
  (`customer-profiles-get-stream-for-segments-not-found-without-an-associated-stream`,
  step `task#2`, and
  `get-stream-for-segments-rejects-a-domain-name-outside-its-pattern`, step `task#4`),
  where the body carries it at `0` for a domain with nothing queued.
- **What the snapshot declares**: `com.amazonaws.customerprofiles#DomainStats` with four
  members — `ProfileCount`, `MeteringProfileCount`, `ObjectCount`, `TotalSize` — and no
  `PendingIngestionObjectCount`.
- **Where it is declared**: `src/ops/types/domain_stats_types.rs`, whose `DomainStats` is
  the single type this crate counts and reports those statistics through. It is generated
  from `local-additions.json`, which restates the four modelled members — with their own
  target and `@default`, so the wire form is captured exactly as the snapshot spells it —
  and adds the fifth, a `long` defaulting to `0` like the others.
- **What else is in the overlay**: only the shape those five members target
  (`com.amazonaws.customerprofiles#long`), and only as much of it as codegen reads.
- **What backs the counter**: `crate::state::Domain::pending_ingestion_objects` — the
  records of the files written to this domain's upload jobs that no call has started yet.
  Profile data reaches a domain to be ingested by being written to an upload job's upload
  target, and it is `StartUploadJob` that performs the ingest, so those records are what the
  domain still owes an ingest; a domain with nothing waiting counts none.

`tests/all/domain_stats_local_member.rs` pins both halves: the counter on the wire, and the
snapshot's own `DomainStats` declaration, which the overlay must restate in full and which
must still not declare the member. If the snapshot is ever refreshed with
`PendingIngestionObjectCount`, with a member the overlay does not restate, or with a changed
target or default, that suite fails — and the local declaration should then give way to the
modelled shape.

## Keeping the two models in step

Two things follow from the overlay being a second model file:

- The scaffold generator renders this service's types from the snapshot AND this overlay
  together, so a refresh can write `DomainStats` back into the `@generated`
  `src/ops/types/get_domain_types.rs` carrying the member the overlay adds. That rendering
  cannot compile there: the module is generated against the snapshot alone, which declares
  neither the member nor its default. The shape therefore stays declared once, in
  `src/ops/types/domain_stats_types.rs` against the overlay, and the duplicate a refresh
  writes is removed, leaving the comment that points at this file.
- `smithy_model!` reads the overlay during macro expansion, and a file a proc macro reads is
  invisible to cargo. `domain_stats_types.rs` therefore `include_str!`s the overlay as well,
  so editing it recompiles the declaration rather than leaving the previous build's in
  place.
