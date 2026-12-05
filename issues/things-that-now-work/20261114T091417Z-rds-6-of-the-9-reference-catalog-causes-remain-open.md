Issue-Source: trace-sweep-divergence
Issue-Trace: rds-catalog-describe-orderable-db-instance-options-db-c6gd-12xlarge-db-r5d-4xlarge
Issue-Step: task#1
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: rds-catalog-describe-orderable-db-instance-options-db-c6gd-12xlarge-db-r5d-4xlarge rds-catalog-describe-orderable-db-instance-options-db-r5d-8xlarge-db-x2iedn-xlarge rds-catalog-describe-db-major-engine-versions rds-cluster-parameter-group-mutation-envelopes rds-db-parameter-group-lifecycle rds-db-parameter-group-lifecycle-and-engine-defaults
Issue-Shape-Id: com.amazonaws.rds#AmazonRDSv19
Issue-Key: rds|DescribeDBClusterParameters|2xx->2xx|$.DescribeDBClusterParametersResponse.DescribeDBClusterParametersResult.Parameters.Parameter[*]
Issue-Key: rds|DescribeEngineDefaultParameters|2xx->2xx|$.DescribeEngineDefaultParametersResponse.DescribeEngineDefaultParametersResult.EngineDefaults.Marker
Issue-Key: rds|DescribeEngineDefaultParameters|2xx->2xx|$.DescribeEngineDefaultParametersResponse.DescribeEngineDefaultParametersResult.EngineDefaults.Parameters.Parameter[*].AllowedValues
Issue-Key: rds|DescribeEngineDefaultParameters|2xx->2xx|$.DescribeEngineDefaultParametersResponse.DescribeEngineDefaultParametersResult.EngineDefaults.Parameters.Parameter[*].ApplyType
Issue-Key: rds|DescribeEngineDefaultParameters|2xx->2xx|$.DescribeEngineDefaultParametersResponse.DescribeEngineDefaultParametersResult.EngineDefaults.Parameters.Parameter[*].DataType
Issue-Key: rds|DescribeEngineDefaultParameters|2xx->2xx|$.DescribeEngineDefaultParametersResponse.DescribeEngineDefaultParametersResult.EngineDefaults.Parameters.Parameter[*].ParameterName
Issue-Key: rds|DescribeEngineDefaultParameters|2xx->2xx|$.DescribeEngineDefaultParametersResponse.DescribeEngineDefaultParametersResult.EngineDefaults.Parameters.Parameter[*].ParameterValue
Issue-Key: rds|ModifyDBClusterParameterGroup|4xx->2xx|$.ErrorResponse
Issue-Key: rds|ModifyDBClusterParameterGroup|4xx->2xx|status
Issue-Related: 20261202T090000Z-rds-the-major-version-support-calendars-and-three-catalog-columns-still-need.md

# RESOLVED: the published parameter record of a family is now the one that family's list states, including the columns it leaves empty

> _This report was filed as "6 of the 9 reference-catalog causes are still open". The causes
> that are now served are listed below with what fixed them; the ones that still need AWS's
> published content are re-filed, with everything established about them, as
> `issues/things-that-do-not-work/20261202T090000Z-rds-the-major-version-support-calendars-and-three-catalog-columns-still-need.md`
> so nothing open is recorded here as working._

## Operation
DescribeEngineDefaultParameters

## The rule this closed under

A parameter report carries, for every parameter of the named family, exactly the record that
family's own published list states — and a column that list leaves EMPTY is reported as an
ABSENT member, never filled in from another family's value, from the engine manual or from a
paraphrase: no `Description` where the list carries no text, no `ParameterValue` where it pins
none, no `MinimumEngineVersion` where the bound is the published catalog's rather than an
engine release, and `Source` `system` only where the value is one the managed SERVICE imposes
(a value the engine's own build settles is `engine-default`). Each LEVEL of a cluster engine
publishes only the settings that level configures — the cluster list the cluster-wide ones,
the DB-parameter list the per-instance ones — and the page boundary and `Marker` follow from
that membership.

## What is now served

* `DescribeDBParameters` / `DescribeEngineDefaultParameters` for a family of the engine's 8.0
  release line report `big_tables` with no `Description` and unmodifiable, and carry the
  `bind_address` entry (value `*`, `engine-default`, unmodifiable, no text, no domain) at its
  published position, so the page is no longer shifted by one from that name on. Both rows
  match the recording.
* `DescribeEngineDefaultParameters` reports no `MinimumEngineVersion` for
  `activate_all_roles_on_login` — the published lists carry it only from the 8.0 line, which
  is a bound on the CATALOG and not a release the entry names — and no `ParameterValue` for
  `auto_increment_increment` / `auto_increment_offset`, which the published list pins none
  for. Its `Marker`, `ParameterName`, `ParameterValue`, `AllowedValues`, `ApplyType` and
  `DataType` keys replay clean.
* `DescribeEngineDefaultClusterParameters` for the Aurora MySQL families publishes the
  cluster-WIDE settings alone: the two per-instance restart settings (`aurora_enable_zdr`,
  `aurora_enable_staggered_replica_restart`) are out of that list,
  `aurora_full_double_precision_in_json` is in it with the release its record names, the
  write-forwarding pair names the release that introduced it, and the replication-payload
  compression row carries its published sentence. The page therefore ends where AWS's ends
  and the `Marker` names that row.
* `ModifyDBClusterParameterGroup` / `DescribeDBClusterParameters`: the
  `rds-cluster-parameter-group-mutation-envelopes` fixture replays clean.

Where: `MYSQL_PARAMETERS`, `CATALOG_PUBLISHED_FROM` and `SERVICE_SUPPLIED_PARAMETERS` in
`services/service-com-amazonaws-rds-amazonrdsv19/src/ops/describe_engine_default_parameters.rs`;
`MYSQL_CLUSTER_PARAMETERS` in `src/ops/describe_engine_default_cluster_parameters.rs`;
`MYSQL_SETTINGS` in `src/state/engine_settings.rs`. Tests:
`tests/all/published_catalog_empty_columns.rs`, plus the named-exception tables of the
existing parameter suites.

## What was re-filed, and why

The remaining divergences are reference-table CONTENT that no rule over the model, the
request or stored state yields, and that no recorded or in-tree source states: the MariaDB,
MySQL and PostgreSQL major-version support calendars, the published record of two MySQL rows
for the 8.0 release line, two engine-default sentences, and three columns of the Aurora MySQL
cluster list. They are described, with the evidence a later fixer starts from, in the re-filed
report named above. The `DescribeOrderableDBInstanceOptions` element content is owned by
`20261201T231231Z-rds-static-reference-catalog-reads-serve-emulator-authored.md`.
