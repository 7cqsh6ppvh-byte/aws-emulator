Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: athena__s3.unload-into-non-empty-s3-prefix-rejected athena__s3.data-manifest-lists-exactly-the-objects-unload-wrote athena__s3.ctas-partitioned-output-layout-matches-show-partitions
Issue-Key: athena__s3.unload-into-non-empty-s3-prefix-rejected|_run_sql#37|AssertionError|raise AssertionError(
Issue-Key: athena__s3.data-manifest-lists-exactly-the-objects-unload-wrote|_run_sql#14|AssertionError|raise AssertionError(
Issue-Key: athena__s3.ctas-partitioned-output-layout-matches-show-partitions|_run_sql#14|AssertionError|raise AssertionError(
Issue-Commit: cfe54784acb55b15b8dc821407c3322100132bf2

# athena__s3: a DML over a table created by Athena DDL settles FAILED with TABLE_NOT_FOUND, so no UNLOAD/CTAS artifact is ever written to S3 (1 cause)

> _Note: this issue was identified against the code base at commit `cfe54784acb55b15b8dc821407c3322100132bf2`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartQueryExecution

## Description
Cause 1 of 1: in the Athena-to-S3 checks, a SELECT or UNLOAD over a table registered moments earlier by a SUCCEEDED `CREATE EXTERNAL TABLE` settles FAILED with StateChangeReason "TABLE_NOT_FOUND: line <l>:<c>: Table '<catalog>.<database>.<table>' does not exist", so none of the S3-side artifacts (the UNLOAD data objects and their manifest, the CTAS partition prefixes) are ever produced and the S3 assertions are never reached.
AWS: StartQueryExecution (Smithy: QueryString @length 1..262144; errors InvalidRequestException/TooManyRequestsException/InternalServerException) runs the statement against the Glue/`awsdatacatalog` catalog; a table committed by a DDL statement that reached SUCCEEDED resolves, the execution reaches Status.State == SUCCEEDED (GetQueryExecution.QueryExecution.Status.State) and UNLOAD/CTAS write their objects under the given external_location/TO prefix, with UNLOAD additionally writing the <QueryExecutionId>-manifest.csv listing exactly the objects it wrote. AWS reserves "TABLE_NOT_FOUND: line <line>:<col>: Table '<catalog>.<database>.<table>' does not exist" (fixed text "TABLE_NOT_FOUND: line", ": Table '", "' does not exist"; line:column and the three name parts come from the submitted statement) for a name the catalog does not hold.
Emulator: the DDL legs report SUCCEEDED but the following DML settles FAILED with that TABLE_NOT_FOUND text (DataScannedInBytes 0), so the UNLOAD into a vacant prefix never happens (and its non-empty-prefix refusal can never be exercised), the manifest is never written, and SHOW PARTITIONS has no CTAS layout to match.
Why: a client that lands query output in S3 — the standard Athena ETL pattern — gets no objects and no manifest, while the control plane claims the table exists.
Fix: the Athena query-execution path's catalog resolution — the DDL handler must commit the database/table into the same catalog state the SQL engine resolves `awsdatacatalog.<db>.<table>` against; the S3 writer is downstream and never runs.
Traces: athena__s3.unload-into-non-empty-s3-prefix-rejected, athena__s3.data-manifest-lists-exactly-the-objects-unload-wrote, athena__s3.ctas-partitioned-output-layout-matches-show-partitions.

This is the same underlying defect as the athena-service issue filed in this sweep for the DDL/engine catalog split; it is filed separately because the suite attributes these checks to the athena__s3 service heading. No open issue covers it ('20261127T092512Z-athena-s3-6-net-new-causes-trino-scalar.md' is resolved and concerned Trino function/syntax support, not name resolution).

## Evidence
Replay of suite simparity-behavioral-aws-v1 against the emulator built from this checkout (athena__s3 16/19).

athena__s3.unload-into-non-empty-s3-prefix-rejected:
  AssertionError: statement reached FAILED, expected SUCCEEDED: 'UNLOAD (SELECT id, name FROM "<db>"."<src>" ORDER BY id) TO 's3://<bucket>/vacant/' WITH (format = 'PARQUET')' -- TABLE_NOT_FOUND: line 1:30: Table 'awsdatacatalog.<db>.<src>' does not exist
athena__s3.data-manifest-lists-exactly-the-objects-unload-wrote:
  AssertionError: statement reached FAILED, expected SUCCEEDED: 'SELECT id, name FROM "<db>"."<tbl>" ORDER BY id' -- TABLE_NOT_FOUND: line 1:22: Table 'awsdatacatalog.<db>.<tbl>' does not exist
athena__s3.ctas-partitioned-output-layout-matches-show-partitions:
  AssertionError: statement reached FAILED, expected SUCCEEDED: 'SELECT count(*) FROM "<db>"."<src>"' -- TABLE_NOT_FOUND: line 1:22: Table 'awsdatacatalog.<db>.<src>' does not exist

Expected in each case: Status.State SUCCEEDED and the S3 objects/manifest the statement writes. The database, table and bucket names and the line:column offsets are per-run; the requirement is that a table committed by a SUCCEEDED CREATE EXTERNAL TABLE resolves in the following DML.

## Steps to Reproduce
1. git_clone() and boot the emulator built from this checkout.
2. run_behavioral_suite() and read the athena__s3 section.
3. Create an S3 bucket with a small CSV object; StartQueryExecution `CREATE DATABASE \`<db>\`` then `CREATE EXTERNAL TABLE \`<db>\`.\`<src>\` (id int, name string) ROW FORMAT DELIMITED FIELDS TERMINATED BY ',' STORED AS TEXTFILE LOCATION 's3://<bucket>/data/'`, both of which settle SUCCEEDED.
4. StartQueryExecution `UNLOAD (SELECT id, name FROM "<db>"."<src>" ORDER BY id) TO 's3://<bucket>/vacant/' WITH (format = 'PARQUET')` and poll GetQueryExecution: it settles FAILED with "TABLE_NOT_FOUND: line 1:30: Table 'awsdatacatalog.<db>.<src>' does not exist" and nothing is written under s3://<bucket>/vacant/, where AWS settles SUCCEEDED and writes the data objects plus <QueryExecutionId>-manifest.csv.
