Issue-Source: trace-sweep-divergence
Issue-Trace: rds-catalog-describe-db-major-engine-versions
Issue-Step: task#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: rds-catalog-describe-db-major-engine-versions rds-db-parameter-group-lifecycle rds-db-parameter-group-lifecycle-and-engine-defaults
Issue-Shape-Id: com.amazonaws.rds#AmazonRDSv19
Issue-Key: rds|DescribeDBMajorEngineVersions|2xx->2xx|$.DescribeDBMajorEngineVersionsResponse.DescribeDBMajorEngineVersionsResult.DBMajorEngineVersions.DBMajorEngineVersion[*]
Issue-Key: rds|DescribeDBParameters|2xx->2xx|$.DescribeDBParametersResponse.DescribeDBParametersResult.Parameters.Parameter[*]
Issue-Key: rds|DescribeEngineDefaultParameters|2xx->2xx|$.DescribeEngineDefaultParametersResponse.DescribeEngineDefaultParametersResult.EngineDefaults.Parameters.Parameter[*]
Issue-Key: rds|DescribeEngineDefaultParameters|2xx->2xx|$.DescribeEngineDefaultParametersResponse.DescribeEngineDefaultParametersResult.EngineDefaults.Parameters.Parameter[*].Description
Issue-Key: rds|DescribeEngineDefaultClusterParameters|2xx->2xx|$.DescribeEngineDefaultClusterParametersResponse.DescribeEngineDefaultClusterParametersResult.EngineDefaults.Parameters.Parameter[*].ParameterName
Issue-Key: rds|DescribeEngineDefaultClusterParameters|2xx->2xx|$.DescribeEngineDefaultClusterParametersResponse.DescribeEngineDefaultClusterParametersResult.EngineDefaults.Parameters.Parameter[*].ParameterValue
Issue-Key: rds|DescribeEngineDefaultClusterParameters|2xx->2xx|$.DescribeEngineDefaultClusterParametersResponse.DescribeEngineDefaultClusterParametersResult.EngineDefaults.Parameters.Parameter[*].Source
Issue-Related: 20261114T091417Z-rds-6-of-the-9-reference-catalog-causes-remain-open.md

# RDS: the MariaDB/MySQL/PostgreSQL major-version support calendars, and three catalog columns, still need AWS's published content

> _Split out of `issues/things-that-now-work/20261114T091417Z-rds-6-of-the-9-reference-catalog-causes-remain-open.md`, whose other causes are served and replay clean. This report carries the replay keys that do NOT pass, re-filed so they are not recorded as working. Everything below is what that fix established about them; a later fixer starts from here rather than from scratch._

## Operation
DescribeDBMajorEngineVersions

## Description

Three causes remain, and all three are the CONTENT of a reference table this emulator
publishes: values AWS states in its own published calendars and engine parameter lists, which
no rule over the model, the request or stored state yields. Every affected step answers HTTP
200 with the modelled envelope; only the content of the rows diverges, so nothing surfaces as
an error.

Cause 1 of 3: `DescribeDBMajorEngineVersions` reports the wrong major versions past index 12,
with the wrong support calendars.
AWS: the `(Engine, MajorEngineVersion)` pairs, their order, and each
`SupportedEngineLifecycle`'s name and start/end dates are AWS catalog facts, published per
engine as "Amazon RDS for <engine> major version release calendar" (the day the major version
was released on the service, the day standard support for it ends, and the day Amazon RDS
Extended Support for it ends).
Emulator: entries 0..12 match the recording unchanged — Aurora MySQL 5.7 and 8.0, Aurora MySQL
8.4 with an empty lifecycle list, and the Aurora PostgreSQL and Db2 families. Divergence
begins at index 13, the first MariaDB family, and runs over the MariaDB, MySQL and PostgreSQL
rows: which major versions AWS still lists, in what order, and each one's
release / standard-support-end / extended-support-end days.
What is established: the calendar's SHAPE is right and tested — a window opens at the first
instant of its published day and closes at the last instant of the day it closes on, Extended
Support opens the day after standard support closes, Amazon RDS for MariaDB carries the
standard window alone (`LifecycleSupportName` publishes only
`open-source-rds-standard-support` for it), and a commercial engine reports no lifecycle list
at all. Only the DAYS and the family set diverge. No recorded value for any MariaDB, MySQL or
PostgreSQL row exists anywhere in this checkout (the earlier reports quote only the Aurora
MySQL 5.7 window, which is served), so this needs AWS's published calendars; writing in dates
nothing publishes would be a worse divergence than the one it replaces.
Where: `LIFECYCLE_CALENDAR` and `families()` in
`services/service-com-amazonaws-rds-amazonrdsv19/src/ops/describe_db_major_engine_versions.rs`.
`families()` derives the pairs from the engine-version catalogue
(`crate::ops::describe_db_engine_versions::catalogue()`), so a family added or dropped there
moves this report too — that catalogue is owned by
`20261108T233943Z-rds-describedbengineversions-serves-a-synthetic-engine-version-catalog-for.md`,
and the family SET of this report cannot be settled before it.
Traces: rds-catalog-describe-db-major-engine-versions#task#1.

Cause 2 of 3: two MySQL rows carry a record that is right for the 5.7 release line and wrong
for the 8.0 one.
AWS: a published record is the record of a parameter IN A FAMILY, so the same parameter can
carry different columns at two release lines of one engine.
Emulator: the 8.0-line page now matches the recording at every index except two:
`binlog_error_action` and `binlog_format`. Both rows match for the `mysql5.7` family (that
step's `ParameterName`, `ParameterValue`, `AllowedValues`, `ApplyType`, `DataType` and
`Source` keys all replay clean), and both diverge for the 8.0-line family, so AWS's record for
them is family-dependent in a column the replay withholds. The emulator reports one record for
both lines: dynamic/string, `IGNORE_ERROR,ABORT_SERVER` at `ABORT_SERVER` under
`engine-default`, and `ROW,STATEMENT,MIXED` at `MIXED` under `system`.
What a fixer needs: the recorded `Parameter` element for those two names on the 8.0-line
family. `crate::state::published_spec_for_family` is the seam a family-dependent record is
resolved through (it already resolves one for PostgreSQL's TLS parameter); the catalog needs no
new mechanism.
Where: `MYSQL_PARAMETERS` in `src/ops/describe_engine_default_parameters.rs`.
Traces: rds-db-parameter-group-lifecycle#task#3 and #task#4.

Cause 3 of 3: two engine-default sentences, and three columns of the Aurora MySQL cluster list.
AWS: `Parameter$Description` is the sentence the published list gives the parameter, reported
byte for byte, and a cluster family's list is the parameters that family publishes with their
own columns.
Emulator: on `mysql5.7` the engine-default report diverges in `Description` alone, at
`binlog_order_commits` and `binlog_row_image` (the rows at indices 17 and 18 of the first
page); every other column and the `Marker` replay clean. On `aurora-mysql5.7` the cluster
report's first page now ends where AWS's ends — at `aws_default_sagemaker_role`, which the
`Marker` names — and rows 0..7 and 16..19 carry their published records; `ParameterName`,
`ParameterValue` and `Source` still diverge somewhere in rows 8..15, where this emulator's
reading of the published cluster list (`aurora_lab_mode`, `aurora_load_from_s3_role`,
`aurora_parallel_query`, `aurora_select_into_s3_role`, `aurora_tmpdir_upgrade`,
`aurora_tmptable_enable_per_table_limit`, `auto_increment_increment`,
`auto_increment_offset`) may name a setting AWS does not, or miss one it does.
What a fixer needs: the two sentences as the published list writes them, and the recorded
`ParameterName` sequence of rows 8..15 of that cluster page. Both are table edits; the
machinery around them (membership per family, the projection of empty columns, the page
boundary) is tested in `tests/all/published_catalog_empty_columns.rs` and
`tests/all/engine_default_catalog_head.rs`.
Where: `MYSQL_PARAMETERS` and `MYSQL_CLUSTER_PARAMETERS`, as above.
Traces: rds-db-parameter-group-lifecycle-and-engine-defaults#task#10 and #task#11.

## Steps to Reproduce
1. git clone the repo and build/boot the emulator from this checkout.
2. Replay trace set simparity-wire-aws-v1.
3. Cause 1: `rds-catalog-describe-db-major-engine-versions#task#1` — compare
   `DBMajorEngineVersion` from index 13 on, including each lifecycle's name and start/end
   dates, and the pairs AWS lists for mariadb, mysql and postgres.
4. Cause 2: `rds-db-parameter-group-lifecycle#task#3` and `#task#4` — compare the `Parameter`
   elements at indices 14 and 16 (`binlog_error_action`, `binlog_format`) column by column
   against the recording; every other index of the page matches.
5. Cause 3: `rds-db-parameter-group-lifecycle-and-engine-defaults#task#10` — compare the
   `Description` of the rows at indices 17 and 18; and `#task#11` — compare the
   `ParameterName` sequence of rows 8..15 of the `aurora-mysql5.7` cluster page.
