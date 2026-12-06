Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: athena__cloudwatch.publish-cloudwatch-metrics-enabled-delivers-processedbytes-for-the-workgroup
Issue-Key: athena__cloudwatch.publish-cloudwatch-metrics-enabled-delivers-processedbytes-for-the-workgroup|run#21|AssertionError|assert state == "SUCCEEDED", (
Issue-Commit: cfe54784acb55b15b8dc821407c3322100132bf2

# athena__cloudwatch: the ProcessedBytes metric differential never runs — the SELECT in the metrics-enabled workgroup settles FAILED with TABLE_NOT_FOUND over its own DDL-created table (1 cause)

> _Note: this issue was identified against the code base at commit `cfe54784acb55b15b8dc821407c3322100132bf2`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartQueryExecution

## Description
Cause 1 of 1: the twin-workgroup CloudWatch differential cannot reach a verdict because the graded query itself fails: `SELECT count(*) AS n FROM "<db>"."<tbl>"` over a table created moments earlier by a SUCCEEDED `CREATE EXTERNAL TABLE` settles FAILED with "TABLE_NOT_FOUND: line <l>:<c>: Table '<catalog>.<database>.<table>' does not exist", so no scan happens in the PublishCloudWatchMetricsEnabled workgroup and no AWS/Athena ProcessedBytes datapoint can be emitted or compared.
AWS: StartQueryExecution (Smithy: QueryString @length 1..262144; errors InvalidRequestException/TooManyRequestsException/InternalServerException) resolves the statement against `awsdatacatalog`; a table committed by a DDL that reached SUCCEEDED resolves and the execution reaches Status.State == SUCCEEDED with Statistics.DataScannedInBytes > 0, and a workgroup whose Configuration.PublishCloudWatchMetricsEnabled is true then publishes the AWS/Athena ProcessedBytes metric (dimension WorkGroup) for that execution while the twin with it disabled publishes nothing. AWS reserves "TABLE_NOT_FOUND: line <line>:<col>: Table '<catalog>.<database>.<table>' does not exist" (fixed text "TABLE_NOT_FOUND: line", ": Table '", "' does not exist"; the offsets and name parts come from the submitted statement) for a name the catalog genuinely does not hold.
Emulator: the CREATE DATABASE and CREATE EXTERNAL TABLE legs report SUCCEEDED, but the counting SELECT in the metrics-enabled workgroup settles FAILED, so the check stops at "the query in workgroup '<wg>' must SUCCEED so that both twins really ran; got 'FAILED'" and the metric differential is never exercised.
Why: a client that enables workgroup CloudWatch metrics to track scanned bytes gets neither the query result nor any ProcessedBytes datapoint; the whole metrics-publishing behavior is unobservable.
Fix: the Athena query-execution path's catalog resolution — the DDL handler must commit the database/table into the same catalog state the SQL engine resolves `awsdatacatalog.<db>.<table>` against; the CloudWatch publisher is downstream of a successful scan and never runs.
Traces: athena__cloudwatch.publish-cloudwatch-metrics-enabled-delivers-processedbytes-for-the-workgroup.

Same underlying defect as the catalog-resolution cause filed in this sweep against the athena service; filed separately because the suite attributes this check to the athena__cloudwatch heading. The resolved '20261111T064629Z-athena-cloudwatch-athena-never-publishes-aws-athena-processedbytes-for-a.md' concerned the publishing itself; this run never gets far enough to publish, because the query is refused resolution of its own table.

## Evidence
Replay of suite simparity-behavioral-aws-v1 against the emulator built from this checkout (athena__cloudwatch 0/1).

The check creates a results bucket, two workgroups (one with PublishCloudWatchMetricsEnabled true, its twin false), then `CREATE DATABASE \`<db>\`` and `CREATE EXTERNAL TABLE \`<db>\`.\`<tbl>\` ... LOCATION 's3://<bucket>/<prefix>'` (both SUCCEEDED), then submits `SELECT count(*) AS n FROM "<db>"."<tbl>"` in each workgroup:
  AssertionError: the query in workgroup '<wg>' must SUCCEED so that both twins really ran; got 'FAILED'
Sibling athena checks show the reason for the identical submission verbatim: StateChangeReason "TABLE_NOT_FOUND: line 1:<col>: Table 'awsdatacatalog.<db>.<tbl>' does not exist" with Statistics.DataScannedInBytes 0.
Expected: Status.State SUCCEEDED with DataScannedInBytes > 0, and an AWS/Athena ProcessedBytes datapoint for the metrics-enabled workgroup only. Workgroup, database, table and bucket names and the metric window are per-run.

## Steps to Reproduce
1. git_clone() and boot the emulator built from this checkout.
2. run_behavioral_suite() and read the athena__cloudwatch section.
3. Create a results bucket and two workgroups differing only in Configuration.PublishCloudWatchMetricsEnabled (true/false).
4. StartQueryExecution `CREATE DATABASE \`<db>\`` and `CREATE EXTERNAL TABLE \`<db>\`.\`<tbl>\` (id int, val string) ROW FORMAT DELIMITED FIELDS TERMINATED BY ',' STORED AS TEXTFILE LOCATION 's3://<bucket>/<prefix>'`; both settle SUCCEEDED.
5. StartQueryExecution `SELECT count(*) AS n FROM "<db>"."<tbl>"` in the metrics-enabled workgroup and poll GetQueryExecution: it settles FAILED with "TABLE_NOT_FOUND: line 1:<col>: Table 'awsdatacatalog.<db>.<tbl>' does not exist" and DataScannedInBytes 0, so cloudwatch:GetMetricStatistics for AWS/Athena ProcessedBytes (dimension WorkGroup) has no datapoint to return.
