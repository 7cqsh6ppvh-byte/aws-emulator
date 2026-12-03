# Local additions to the Smithy model snapshot

`com-amazonaws-codedeploy-codedeploy-20141006.json` in this directory is a
snapshot of the published AWS CodeDeploy model and is kept EXACTLY as shipped: it
is a third-party artefact consumed at build time by `#[smithy_macros::smithy]`,
so an edit there would be invisible to a reader of the crate's source and lost on
the next refresh of the snapshot.

AWS answers one of this service's shapes WIDER than that snapshot declares: a
read of a deployment group carries two members the snapshot's member list does
not have. Such a shape is declared in this crate's own source instead, from a
small overlay model beside the snapshot (`local-additions.json`), so the
declaration is generated the same way every modelled shape is — one member list,
one set of constraint traits, no hand-written schema and no hand-written
serializer. The same mechanism is used by
`services/service-com-amazonaws-ecr-amazonec2containerregistry-v20150921`
(`smithy-model/local-additions.json` + `src/ops/types/image_types.rs`), by
`services/service-com-amazonaws-workspaces-workspacesservice` and by
`services/service-com-amazonaws-artifact-artifact`.

## `DeploymentGroupInfo.bakeTime` and `DeploymentGroupInfo.managedHookConfig`

- **What AWS does**: every read of a deployment group describes the group's whole
  configuration, the members the service supplies itself included.
  `GetDeploymentGroup` and `BatchGetDeploymentGroups` report `bakeTime` as a
  number — the minutes a deployment of the group bakes for, `0` for a group with
  no bake time — and `managedHookConfig` as a structure carrying
  `executionRoleArn`, the role the group's managed hooks run under or the fixed
  sentinel `NONE` for a group that has none. Both are reported whatever the group
  was created with, so a client can read the number and dereference the structure
  instead of telling an absent member from an unconfigured one.
- **What the snapshot declares**: `DeploymentGroupInfo` with the twenty-four
  members from `applicationName` to `terminationHookEnabled`, and no member for
  either; nor does it declare a `ManagedHookConfig` shape at all.
- **Where it is declared**: `src/ops/types/deployment_group_info_types.rs`,
  generated from `local-additions.json`, which restates `DeploymentGroupInfo`
  with those two members beside the twenty-four the snapshot declares, each
  against the snapshot's own target, so every length, pattern and default trait is
  captured exactly as the snapshot spells it. `src/ops/types/shared_types.rs` —
  which is rendered from the snapshot — therefore declares every other
  multi-operation shape but not this one, and `types/mod.rs` re-exports the local
  declaration like any other, so `DeploymentGroupInfo` resolves unchanged wherever
  it is named.
- **What the members carry**: `crate::state::bake_and_managed_hook`, read where a
  stored group is projected (`crate::state::deployment_group_info`) — the one
  projection both operations answer from, so a group never describes itself
  differently per operation.

## What else is in the overlay

Only the shapes that member list targets, and only as much of each as codegen
reads: the strings with their length and pattern traits as the snapshot spells
them, the lists with their own element targets, the two enums with their value
sets, the `Boolean` and `Duration` primitives with their defaults, and the nested
structures — reached only as a structure member, where codegen takes the member
list from the nested shape's own Rust type, generated from the snapshot in
`src/ops/types/shared_types.rs` — declared as the structures they are with no
member of them restated. `ManagedHookConfig` is the one shape the overlay adds
outright, with its own member.

`tests/all/deployment_group_bake_and_managed_hook.rs` pins both members on the
wire, over a set of deployment groups, and holds the overlay to the snapshot:
every restated member, shape, value set and constraint is compared with the
snapshot's own. If the snapshot is ever refreshed WITH these members on
`DeploymentGroupInfo`, the local declaration should give way to the modelled shape:
delete `deployment_group_info_types.rs` and its overlay entries and let
`shared_types.rs` declare the shape again — the test fails until that is done.
