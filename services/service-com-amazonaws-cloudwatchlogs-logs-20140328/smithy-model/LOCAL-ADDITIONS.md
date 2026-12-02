# Local additions to the Smithy model snapshot

`com-amazonaws-cloudwatchlogs-logs-20140328.json` in this directory is a snapshot of the
published Amazon CloudWatch Logs model and is kept EXACTLY as shipped: it is a third-party
artefact consumed at build time by `#[smithy_macros::smithy]`, so an edit there would be
invisible to a reader of the crate's source and lost on the next refresh of the snapshot.

Two shapes of this service differ on the wire from what the snapshot declares. The
declarations that carry them live in this crate's own source and name a small overlay model
beside the snapshot (`local-additions.json`), so each is generated the same way every
modelled shape is — one member list, one set of constraint traits, no hand-written schema,
serializer or validator. The same mechanism is used by
`services/service-com-amazonaws-iot-awsiotservice`
(`smithy-model/local-additions.json` + `src/ops/types/shared_types.rs`) and by
`services/service-com-amazonaws-ecr-amazonec2containerregistry-v20150921`.

## `DateTimeConverter` carries an `overwriteIfExists` switch

- **What AWS does**: a `dateTimeConverter` processor of a log transformer is stored with the
  boolean switch that decides whether the conversion overwrites a target key that already
  holds a value, materialised to its default, and `GetTransformer` reports it with the rest
  of the processor — so a client that round-trips a transformer configuration reads back the
  switch the service is running the processor under. It is the same switch, under the same
  name and the same default, that the snapshot declares on the entries of `addKeys`,
  `moveKeys`, `copyValue` and `renameKeys` (`OverwriteIfExists`, `@default false`).
- **What the snapshot declares**: `DateTimeConverter` with its seven other members only, so
  the member could not be reported at all and a read of a stored transformer was missing it.
- **Where it is declared**: `src/ops/types/shared_types.rs`, naming `local-additions.json`,
  which restates the structure against the snapshot's own member targets and `@required`
  markings with that one member added.

## `ResourceIdentifier` admits `#`

- **What AWS does**: `AssociateKmsKey` and `DisassociateKmsKey` accept a
  `resourceIdentifier` whose character class admits `#`, and the refusal a value outside the
  class is answered with states that class. A log group name may contain `#`
  (`LogGroupName`, `@pattern ^[\.\-_/#A-Za-z0-9]+$`), so the ARN of such a group is a
  resource identifier the service takes — and a KMS key can be associated with it.
- **What the snapshot declares**: `ResourceIdentifier` with `#` missing from the class, so
  the ARN of a log group whose name carries one was refused and no key could be associated
  with that group.
- **Where it is declared**: the two inputs that carry the member —
  `src/ops/types/associate_kms_key_types.rs` and
  `src/ops/types/disassociate_kms_key_types.rs` — each naming `local-additions.json`, which
  restates those inputs against the snapshot's own member targets and `@required` markings
  with the wider class on the one string shape.

## What else is in the overlay

Only the shapes those member lists target, and only as much of each as codegen reads:
`LogGroupName`, `KmsKeyId`, `Source`, `Target`, `TargetFormat`, `MatchPatterns` (and its
`MatchPattern` member), `SourceTimezone`, `TargetTimezone`, `Locale` and
`OverwriteIfExists`, each with the constraint traits the snapshot spells for it.

`tests/all/read_projections_materialise_members.rs` pins both on the wire — the switch
reported for a `dateTimeConverter` that named it and one that did not, and a KMS key
associated with a log group whose name carries `#` and then reported by
`DescribeLogGroups` — beside `tests/all/transformers.rs`, which round-trips every processor
member of the pipeline. If the snapshot is ever refreshed with either of these, the local
declarations should give way to it: drop the `model = …` argument from the three
declarations and delete the overlay entries.
