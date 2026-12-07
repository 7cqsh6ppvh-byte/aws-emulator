# Local additions to the Smithy model snapshot

`com-amazonaws-lightsail-lightsail-20161128.json` in this directory is a snapshot
of the published Lightsail model and is kept EXACTLY as shipped: it is a
third-party artefact consumed at build time by `#[smithy_macros::smithy]`, so an
edit there would be invisible to a reader of the crate's source and lost on the
next refresh.

AWS answers some operations with members that snapshot does not declare. Each is
declared in this crate's own source instead, from the small overlay model
`local-additions.json` beside the snapshot, so the declaration is generated the
same way every modelled shape is — one member list, one set of constraint
traits, no hand-written schema or serializer. The same mechanism is used by
`services/service-com-amazonaws-workspaces-workspacesservice`
(`smithy-model/local-additions.json` +
`src/ops/types/workspace_properties_types.rs`) and by
`services/service-com-amazonaws-cloudwatchlogs-logs-20140328`
(`smithy-model/local-additions.json` + `src/ops/types/shared_types.rs`).

## `StaticIp$tags`

- **What AWS does**: every recorded read of a static IP carries `tags` — the
  recorded `GetStaticIp` response of the `simparity-wire-aws-v1` wire fixture
  `lightsail-gui-session-and-verification-refusals` (step `task#2`) reports
  `staticIp.tags` as `[]`, present rather than omitted. A client that reads the
  tag list off the resource without a null guard — the natural shape when the
  member is always there — would otherwise fault on a resource that simply has
  no tags.
- **What the snapshot declares**: `com.amazonaws.lightsail#StaticIp` with nine
  members (`name`, `arn`, `supportCode`, `createdAt`, `location`,
  `resourceType`, `ipAddress`, `attachedTo`, `isAttached`) and no `tags` among
  them. The shape `TagList` the member targets IS declared there, for the many
  other Lightsail resources that carry tags.
- **Where it is declared**: `src/ops/types/shared_types.rs`, whose `StaticIp` is
  the single type every reader of a static IP reports it through (`GetStaticIp`,
  `GetStaticIps`). It is generated from `local-additions.json`, which restates
  the nine modelled members — with their own targets, so each pattern is
  captured as the snapshot spells it — and adds the tenth.
- **What else is in the overlay**: only the shapes those ten members target, and
  only as much of each as codegen reads. `ResourceLocation` and `Tag` are
  restated with their own members, `ResourceType` with its value set (that is
  what validation enforces), and the scalars with their type and pattern.
  `RegionName` is restated as the `string` it is on the wire rather than as the
  snapshot's closed enum: it is reached only as the target of
  `ResourceLocation$regionName`, whose own modelled type in `shared_types.rs` is
  what that member reads and writes, so the overlay needs the shape's kind and
  nothing more.
- **Why the stored record holds the member**: a static IP is not one of the
  resource kinds this service's tag plane resolves a name to
  (`crate::state::ComAmazonawsLightsailLightsail20161128State::with_tagged_record`),
  so nothing can put a tag on one and the list the record holds stays empty.

`tests/all/static_ip_tag_list.rs` pins both halves: the member on the wire,
through both readers and whether or not the address is attached, and the refusal
of a tag change naming a static IP. If the snapshot is ever refreshed with the
member, the local declaration should give way to the modelled shape.

## Keeping the two models in step

`#[smithy_macros::smithy]` reads the overlay during macro expansion, and a file a
proc macro reads is invisible to cargo. `shared_types.rs` therefore `include_str!`s
the overlay as well, so editing it recompiles the declaration rather than leaving
the previous build's member list in place.

A model refresh renders the service's types from the snapshot alone, so it writes
`StaticIp` back into the `@generated` `src/ops/types/shared_types.rs` without the
member and without the `model =` argument above. Both have to be put back until
the snapshot declares the member itself, when this file goes away entirely.
