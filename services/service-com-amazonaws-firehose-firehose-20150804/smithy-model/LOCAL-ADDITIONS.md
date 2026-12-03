# Local additions to the Smithy model snapshot

`com-amazonaws-firehose-firehose-20150804.json` in this directory is a snapshot
of the published Firehose model and is kept EXACTLY as shipped: it is a
third-party artefact consumed at build time by `#[smithy_macros::smithy]`, so an
edit there would be invisible to a reader of the crate's source and lost on the
next refresh.

The service admits one value the snapshot does not declare. It is declared in
this crate's own source instead, from the small overlay model
`local-additions.json` beside the snapshot, so the declaration is generated the
same way every modelled shape is — one member list, one set of constraint
traits, no hand-written schema or serializer. The same mechanism is used by
`services/service-com-amazonaws-xray-awsxray`
(`smithy-model/local-additions.json` + `smithy-model/LOCAL-ADDITIONS.md`), by
`services/service-com-amazonaws-ecrpublic-spencerfrontendservice` and by
`services/service-com-amazonaws-connectcampaigns-amazonconnectcampaignservice`.

## `CompressionFormat$ZSTD`

- **What AWS does**: a destination may ask for `ZSTD` compression, and a request
  naming a value outside the type is refused with the constraint clause
  `Member must satisfy enum value set: [ZIP, ZSTD, HADOOP_SNAPPY, Snappy, GZIP,
  UNCOMPRESSED]` — the service's own statement of the values its compression
  type admits. A stream configured that way reports the value back and delivers
  objects compressed with it.
- **What the snapshot declares**: `com.amazonaws.firehose#CompressionFormat`
  with `UNCOMPRESSED`, `GZIP`, `ZIP`, `Snappy` and `HADOOP_SNAPPY` only, so a
  destination asking for `ZSTD` would be refused as a value outside the type and
  the refusal of any other value would state a set short of what the service
  admits.
- **Where it is declared**: the four shapes whose `CompressionFormat` member a
  REQUEST carries, each declared from the overlay —
  `S3DestinationConfiguration` (`src/ops/types/shared_types.rs`),
  `ExtendedS3DestinationConfiguration`
  (`src/ops/types/create_delivery_stream_types.rs`), `S3DestinationUpdate` and
  `ExtendedS3DestinationUpdate` (`src/ops/types/update_destination_types.rs`).
  The value catalogue those shapes are validated against is
  `ADMITTED_COMPRESSION_FORMATS`, beside the first of them. The two
  `…DestinationDescription` shapes are answers rather than requests: an output
  carries no enforced constraint, and the value one reports is the value its
  configuration was admitted with, so they stay declared from the snapshot. The
  ORDER a refusal states the set in is not a property of the model and lives
  where every other value-set order of this service does, in
  `src/service/enum_value_sets.rs`.
- **What else is in the overlay**: only the shapes those four structures'
  members target, and only as much of each as codegen reads — a string its
  length bound and pattern, the other enum its values, and a structure its type
  alone, because a structure member is serialized and validated through the
  nested Rust type's own schema, which is still generated from the snapshot.

`tests/all/admitted_compression_formats.rs` pins both halves: the overlay
against the snapshot, declaration for declaration, so a restatement that drops a
member, a bound or a value fails; and the wire, where every admitted format is
configured — on a create and on an update, at every member that carries one —
reported back and delivered, and a value outside the set is refused stating the
whole set. If the snapshot is ever refreshed with `ZSTD`, that suite fails — and
the local declaration should then give way to the modelled shape.
