# Local additions to the Smithy model snapshot

`com-amazonaws-elasticsearchservice-amazonelasticsearchservice2015.json` in this directory
is a snapshot of the published Amazon Elasticsearch Service model and is kept EXACTLY as
shipped: it is a third-party artefact consumed at build time by `#[smithy_macros::smithy]`,
so an edit there would be invisible to a reader of the crate's source and lost on the next
refresh of the snapshot.

Two ENUMERATED TYPES of this service admit values the snapshot does not declare. The shapes
that carry them are declared in this crate's own source from a small overlay model beside
the snapshot (`local-additions.json`), so the declaration is generated the same way every
modelled shape is — one member list, one set of constraint traits, no hand-written schema,
serializer or validator. The same mechanism is used by
`services/service-com-amazonaws-iot-awsiotservice`
(`smithy-model/local-additions.json` + `src/ops/types/set_v2_logging_level_types.rs`) and by
`services/service-com-amazonaws-bedrockdataautomation-amazonbedrockkeystonebuildtimeservice`.

## `ESPartitionInstanceType` carries the service's whole published hardware catalog

- **What AWS does**: a domain is created on any instance type the service offers, and a
  string outside that catalog is refused `400 ValidationException` with the whole set listed
  in the clause — which is how a caller discovers it. The catalog includes the burstable
  `t3.*` family (the cheapest class, and the one a cost-capped harness asks for), the
  Graviton families (`c6g.*`, `m6g.*`, `r6g.*`, `r6gd.*`, `t4g.*`) and the later sizes of
  families the snapshot already carries (`m5.24xlarge`, `r5.24xlarge`, `ultrawarm1.xlarge`).
- **What the snapshot declares**: 58 members, stopping at the `i3.*` family with no `t3.*`
  member at all — so a create or an update naming one of the types above is refused before
  any handler runs, for a value the service accepts, and every refusal advertises a catalog
  narrower than the one the service holds hardware for.
- **Where the catalog is checked**: a domain is ONE resource published through two API
  versions of this service, and each version spells the same hardware with its own engine
  suffix, so the member set here is the one the 2021-01-01 surface publishes in this repo
  (`services/service-com-amazonaws-opensearch-amazonopensearchservice`,
  `OpenSearchPartitionInstanceType`) with this surface's `.elasticsearch` suffix, less the
  `or1.*` family, which that surface publishes and this one's enum has no member for.
- **Where it is declared**: the cluster configuration every create, update and read carries
  the type on (`src/ops/types/shared_types.rs`, `ElasticsearchClusterConfig`) and the one
  input that names an instance type on its own path
  (`src/ops/types/describe_elasticsearch_instance_type_limits_types.rs`), each naming
  `local-additions.json`, which restates those shapes against the snapshot's own members,
  `@required` markings and `@httpLabel`/`@httpQuery` bindings so each request is read
  exactly as the snapshot binds it, with the wider value set on the two enums. The value set
  a caller reads off a refusal is stated in the order the front door walks its table of the
  admissible values, which is derived from the values themselves — so the added values need
  nothing beyond this declaration.

## `ESWarmPartitionInstanceType` carries the third warm size

The warm catalog is the same three sizes the 2021-01-01 surface publishes
(`ultrawarm1.medium`, `ultrawarm1.large`, `ultrawarm1.xlarge`); the snapshot declares the
first two, so a cluster asking for the third was refused for a size the service offers.

## What else is in the overlay

Only the shapes those member lists target, and only as much of each as codegen reads:
`DomainName` and `ElasticsearchVersionString` with the `@length` and `@pattern` the snapshot
spells for them, `IntegerClass` and `Boolean` with their type alone, `ZoneAwarenessConfig`
and `ColdStorageOptions` with their type alone — their own members are read from the
snapshot through their own declarations, which this overlay does not replace — and the
`DescribeElasticsearchInstanceTypeLimits` operation restated with its input, its output and
its `@http` trait and nothing else: codegen bakes the operation's method and URI onto the
INPUT shape's schema, which is what the protocol fills an `@httpLabel` placeholder from, so
an input declared from a model carrying no operation would read every label as absent.
Everything else about that operation — its errors, its other traits, its place in the
routing table — the generated service definition keeps reading from the snapshot.

`tests/all/cluster_instance_types.rs` pins the wider catalog on the wire — one member of
every family created and read back, every size of the burstable family, the dedicated master
and warm members over their own catalogs, and the ways a string falls outside a catalog
refused with nothing stored — and pins this overlay against the snapshot: every shape it
restates, compared declaration for declaration with the snapshot's, with the two enums
required to carry everything the snapshot declares and the published catalog besides. If the
snapshot is ever refreshed with the full catalog, the local declarations should give way to
it: drop the `model = …` argument from the two declarations and delete the overlay.
