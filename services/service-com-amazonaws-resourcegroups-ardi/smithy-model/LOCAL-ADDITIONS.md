# Local additions to the Smithy model snapshot

`com-amazonaws-resourcegroups-ardi.json` in this directory is a snapshot of the published
model and is kept EXACTLY as shipped: it is a third-party artefact consumed at build time
by `#[smithy_macros::smithy]`, so an edit there would be invisible to a reader of the
crate's source and lost on the next refresh of the snapshot.

Four members Resource Groups answers with are absent from that snapshot. The shapes that
carry them are declared from a small overlay model beside the snapshot
(`local-additions.json`), so each declaration is generated the same way every modelled
shape is — one member list, one set of constraint traits, no hand-written schema,
serializer or validator. The same mechanism is used by
`services/service-com-amazonaws-codeconnections-codeconnections-20231201`
(`smithy-model/local-additions.json` + `src/ops/types/connection_types.rs`).

## `Group` carries the account that owns it

- **What AWS does**: every response that carries a `Group` reports `OwnerId`, the
  12-digit account that owns the group — the same account the group's own `GroupArn`
  names. Recorded behaviour: the snapshot declares no such member.
- **Where it is declared**: `src/ops/types/shared_types.rs`, naming
  `local-additions.json`, which restates the seven members the snapshot declares against
  their own targets and adds `OwnerId`. `GroupRecord::to_group` fills it from the account
  segment of the group's stored ARN (`state::owner_account_of`), so the owner and the ARN
  cannot disagree, and `CreateGroup`, `GetGroup`, `UpdateGroup` and `DeleteGroup` all
  report it through that one projection.

## `GroupConfiguration` carries the parameters in force

- **What AWS does**: a reported group configuration carries `GroupParameters`, the
  parameters the configuration sets, beside the items that declare them. Recorded
  behaviour: the snapshot declares `Configuration`, `ProposedConfiguration`, `Status` and
  `FailureReason` only.
- **Where it is declared**: `src/ops/types/shared_types.rs`, from the same overlay.
  `GroupRecord::configuration_parameters` fills it by flattening the parameters of the
  configuration in effect across its items — the same document
  `GroupRecord::configuration_parameter_values` reads one parameter from — so the two
  readings cannot disagree, and a configuration that sets none reports none.

## A configuration response names the group it is about

- **What AWS does**: `GetGroupConfiguration` carries `GroupIdentifier` beside the
  document, and an accepted `PutGroupConfiguration` answers `GroupIdentifier` plus the
  configuration it took from the request rather than an empty body. Recorded behaviour:
  the snapshot declares `GroupConfiguration` alone on the read and no member at all on the
  put.
- **Where it is declared**: `src/ops/types/get_group_configuration_types.rs` and
  `src/ops/types/put_group_configuration_types.rs`, from the same overlay.
  `GroupRecord::to_addressing_identifier` fills the identifier with the pair that
  ADDRESSES a group — its name and its ARN — so a caller that addressed the group by one
  form learns the other.

## What else is in the overlay

Only the shapes those member lists target, and only as much of each as codegen reads: the
scalar, enum, list and map targets with the traits the snapshot spells for them, and
`GroupConfigurationItem`, `GroupConfigurationParameter` and `GroupIdentifier` as bare
structures — their own Rust types are generated from the snapshot, and a nested structure
serializes through that type's own declaration.

`tests/all/group_owner_configuration_and_update.rs`,
`tests/all/group_configuration_projection.rs` and `tests/all/put_group_configuration.rs`
pin all four members on the wire. If the snapshot is ever refreshed with them, the local
declarations should give way to it: drop the `model = …` arguments and delete the overlay.
