# Local additions to the Smithy model snapshot

`com-amazonaws-guardduty-guarddutyapiservice.json` in this directory is a snapshot of the
published model and is kept EXACTLY as shipped: it is a third-party artefact consumed at
build time by `#[smithy_macros::smithy]`, so an edit there would be invisible to a reader
of the crate's source and lost on the next refresh of the snapshot.

The deprecated `DataSources` view GuardDuty answers a detector read with carries two
things that snapshot does not declare. The shapes that carry them are declared from a
small overlay model beside the snapshot (`local-additions.json`), so each declaration is
generated the same way every modelled shape is — one member list, one set of constraint
traits, no hand-written schema, serializer or validator. The same mechanism is used by
`services/service-com-amazonaws-codeconnections-codeconnections-20231201`
(`smithy-model/local-additions.json` + `src/ops/types/connection_types.rs`).

## Every data-source node carries the instant its switch last changed

- **What AWS does**: each node of `dataSources` — `cloudTrail`, `dnsLogs`, `flowLogs`,
  `s3Logs`, `kubernetes.auditLogs` and
  `malwareProtection.scanEc2InstanceWithFindings.ebsVolumes` — carries `updatedAt` beside
  its `status`: the instant the switch governing that data source last changed, which is
  the instant the `Features` view reports for the governing feature. Recorded behaviour:
  the snapshot declares `status` (and, on the EBS node, `reason`) only.
- **Where it is declared**: `src/ops/types/shared_types.rs`, naming
  `local-additions.json`, which restates each result shape against the snapshot's own
  targets, `jsonName`s and `@required`/`@clientOptional` markings and adds `UpdatedAt`
  targeting the snapshot's `String` — GuardDuty models `CreatedAt`/`UpdatedAt` as text, so
  the instant is rendered by `state::iso8601`, the one rendering this crate reports every
  instant through.

## `dataSources` carries the RDS Protection branch

- **What AWS does**: `dataSources.database.rds.databaseEvents` reports the RDS-login
  protection switch — `{status, updatedAt}`, `DISABLED` on a detector that never enabled
  it. Recorded behaviour: the snapshot declares no `database` node and no shape for it.
- **Where it is declared**: the same overlay, as `DatabaseConfigurationResult`,
  `RdsConfigurationResult` and `RdsDatabaseEventsConfigurationResult`, each with the
  `jsonName`s the recorded body carries.

Both are filled by the ONE projection of a stored feature list,
`state::features::data_source_configurations_view`, which reads every node through
`state::features::feature_data_source` — the same (status, instant) pair the `Features`
view reports — so the two views of one switch cannot disagree, and `GetMemberDetectors`
reports the same tree for a member account through the same projection. Nothing there
reads a clock.

## What else is in the overlay

Only the shapes those member lists target, and only as much of each as codegen reads:
`DataSourceStatus` with its value set and length, `String`, and
`KubernetesConfigurationResult` and `MalwareProtectionConfigurationResult` as bare
structures — their own Rust types are generated from the snapshot, and a nested structure
serializes through that type's own declaration.

`tests/all/detector_data_source_instants.rs` pins both halves on the wire over a set of
create shapes, and `tests/all/detector_data_sources_projection.rs` and
`tests/all/member_detector_configuration.rs` pin that the two views of one switch agree.
If the snapshot is ever refreshed with these members, the local declarations should give
way to it: drop the `model = …` arguments and delete the overlay.
