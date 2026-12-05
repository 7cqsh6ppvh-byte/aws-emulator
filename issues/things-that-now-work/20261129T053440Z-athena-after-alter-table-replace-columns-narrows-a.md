Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: athena.schemaevo-narrowing-past-a-stored-value-fails-instead-of-truncating
Issue-Shape-Id: com.amazonaws.athena#AmazonAthena
Issue-Key: athena.schemaevo-narrowing-past-a-stored-value-fails-instead-of-truncating|run#40|AssertionError|assert good_cols == [("id", "tinyint"), ("name", "varchar")], (
Issue-Commit: 631d3efe0a51cfb245a792593992c203bf9758fd

# athena: after ALTER TABLE ... REPLACE COLUMNS narrows a column, GetQueryResults ColumnInfo.Type still reports the pre-narrowing type (`integer` instead of `tinyint`)

> _Note: this issue was identified against the code base at commit `631d3efe0a51cfb245a792593992c203bf9758fd`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetQueryResults

## Description
One net-new root cause.

Cause 1 of 1: the result-set metadata of a SELECT does not follow a Hive column type narrowed by `ALTER TABLE ... REPLACE COLUMNS`; it keeps reporting the column's pre-narrowing type.

AWS:      Athena/Glue DDL `ALTER TABLE <db>.<tbl> REPLACE COLUMNS (`id` tinyint, `name` string)` replaces the table's declared column list, and from then on every read of that table is driven by the DECLARED catalog type, not by the physical type in the stored files (https://docs.aws.amazon.com/athena/latest/ug/types-of-updates.html). Consequently GetQueryResults' `ResultSet.ResultSetMetadata.ColumnInfo[*].Type` for `SELECT id, name FROM <tbl>` reports the narrowed declaration — the Athena type name `tinyint` for the Hive `tinyint` column, and `varchar` for the Hive `string` column. Smithy: GetQueryResults output -> ResultSet.ResultSetMetadata.ColumnInfo, member `Type` (String, @required, "The data type of the column."); the type-name vocabulary itself is recorded behavior only (the model types it as a free String), and the recording shows `tinyint` for a tinyint column and `varchar` for a string column, both HTTP 200.

Emulator: for the identical table, after the SAME `REPLACE COLUMNS (`id` tinyint, `name` string)` succeeded, a `SELECT id, name` returns ColumnInfo `[('id', 'integer'), ('name', 'varchar')]` — i.e. the `id` column is still described with its pre-narrowing type `integer`, while `name` is correct. The narrowing IS otherwise honoured by the engine: the sibling table that stores a value above the tinyint ceiling (300) fails the read as AWS does, reaching FAILED with StateChangeReason `HIVE_CURSOR_ERROR: Failed to read Parquet file: s3://<bucket>/<key>` and AthenaError ErrorCategory=2/ErrorType=1001/Retryable=false, and GetQueryResults on it is refused with InvalidRequestException "Query did not finish successfully. Final query state: FAILED". So the declared type is known for read-time enforcement but is not the type the serializer puts in ColumnInfo — the physical/original column type is used there instead.

Why:      a client that binds result columns from ResultSetMetadata (JDBC/ODBC drivers choosing a SQL type, generated row structs, schema-diff and schema-evolution tooling that verifies an applied narrowing by reading back the column type) sees a 32-bit integer column where AWS declares an 8-bit tinyint. Code paths keyed on the declared type (range checks, downstream column widths, assertions that a migration took effect) silently take the wrong branch, and a successful narrowing looks like a no-op.

Fix:      the ColumnInfo/ResultSetMetadata construction on the SELECT path of GetQueryResults' handler (services/service-com-amazonaws-athena-amazonathena/src/ops/get_query_results.rs) together with the Hive→Athena column-type mapping it reads from catalog state: the column's CURRENT declared catalog type (as last set by ALTER TABLE ... REPLACE COLUMNS / ADD COLUMNS) must drive ColumnInfo.Type, not the physical type of the stored data file or the type captured when the table was created. tinyint/smallint/int/bigint must each map to their own Athena type name (`tinyint`, `smallint`, `integer`, `bigint`) rather than collapsing to `integer`.

Traces:   athena.schemaevo-narrowing-past-a-stored-value-fails-instead-of-truncating (the check's earlier FAILED/HIVE_CURSOR_ERROR assertions on the spilling arm all pass; only the positive-control arm's ColumnInfo type diverges).

## Evidence
Check: athena.schemaevo-narrowing-past-a-stored-value-fails-instead-of-truncating [mismatch]

Setup (abridged, from the replayed check): CREATE DATABASE; a Parquet table `fits` created as `(`id` int, `name` string) STORED AS PARQUET`, holding only tinyint-range ids; then `ALTER TABLE `<db>`.`fits` REPLACE COLUMNS (`id` tinyint, `name` string)` (SUCCEEDED); then `SELECT id, name FROM "<db>"."fits" ORDER BY id`.

Expected (AWS): ResultSetMetadata.ColumnInfo = [("id", "tinyint"), ("name", "varchar")]
Actual (emulator): ResultSetMetadata.ColumnInfo = [("id", "integer"), ("name", "varchar")]

Assertion text from the replay:
  AssertionError: the surviving table must report the narrowed type it was given, got [('id', 'integer'), ('name', 'varchar')]

Note the narrowing is enforced elsewhere in the same run, which pins the defect to the metadata and not to DDL handling: the sibling table storing 300 through the same tinyint declaration does reach FAILED with StateChangeReason `HIVE_CURSOR_ERROR: Failed to read Parquet file: s3://<data-bucket>/<object-key>` (fixed text `HIVE_CURSOR_ERROR: Failed to read Parquet file: ` plus the s3 URI of the object the reader gave up on, taken from the table's LOCATION/state), AthenaError {ErrorCategory: 2, ErrorType: 1001, Retryable: false}, and its GetQueryResults is refused with code `InvalidRequestException` and message `Query did not finish successfully. Final query state: FAILED` (entirely fixed text apart from the state name taken from the execution). Bucket names, object keys, database/table names and the per-run marker in the rows are generated per run and are not part of the requirement.

## Steps to Reproduce
1. Create an S3 results bucket and a data bucket.
2. Via Athena, CREATE DATABASE <db>; write a Parquet dataset under s3://<data>/fits/ whose `id` values are all within signed-8-bit range (e.g. 7 and 100) — the check does this with UNLOAD (... ) TO 's3://<data>/stage-fits/' WITH (format='PARQUET') and copies the objects under the table location.
3. CREATE EXTERNAL TABLE `<db>`.`fits` (`id` int, `name` string) STORED AS PARQUET LOCATION 's3://<data>/fits/'.
4. Run `SELECT id, name FROM "<db>"."fits" ORDER BY id` and note ColumnInfo reports ('id','integer') — correct at this point.
5. Run `ALTER TABLE `<db>`.`fits` REPLACE COLUMNS (`id` tinyint, `name` string)` and wait for SUCCEEDED.
6. Re-run `SELECT id, name FROM "<db>"."fits" ORDER BY id`, wait for SUCCEEDED, then call GetQueryResults and read ResultSet.ResultSetMetadata.ColumnInfo.
7. Observe Type for `id` is still `integer`; AWS reports `tinyint`.
