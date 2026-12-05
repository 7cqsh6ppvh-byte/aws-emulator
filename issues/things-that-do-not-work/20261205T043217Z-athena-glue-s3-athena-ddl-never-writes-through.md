Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: athena__glue__s3.athena-create-database-comment-lands-as-the-glue-description athena__glue__s3.athena-ddl-surfaces-external-table-in-the-glue-data-catalog-and-reads-it
Issue-Key: athena__glue__s3|GetDatabase|EntityNotFoundException
Issue-Commit: cfe54784acb55b15b8dc821407c3322100132bf2

# athena__glue__s3: Athena DDL never writes through to the Glue Data Catalog — glue:GetDatabase refuses a database a SUCCEEDED CREATE DATABASE just created with EntityNotFoundException (1 cause)

> _Note: this issue was identified against the code base at commit `cfe54784acb55b15b8dc821407c3322100132bf2`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetDatabase

## Description
Cause 1 of 1: a `CREATE DATABASE <db> [COMMENT '<text>'] [LOCATION '<s3-uri>']` statement submitted through Athena StartQueryExecution settles SUCCEEDED, but the database is never created in the Glue Data Catalog: glue:GetDatabase(Name=<db>) is refused HTTP 400 EntityNotFoundException with message "Database <db> not found.", and the external table created under it is likewise absent, so the Athena-DDL-to-Glue surfacing path reaches no verdict.
AWS: the AwsDataCatalog Athena writes to IS the Glue Data Catalog. After a SUCCEEDED Athena `CREATE DATABASE`, glue:GetDatabase returns 200 with Database.Name == the DDL name, Database.Description == the DDL COMMENT text, and LocationUri present only when the DDL carried LOCATION; after a SUCCEEDED `CREATE EXTERNAL TABLE`, glue:GetTable returns that table. Smithy: Glue GetDatabase output Database (members Name, Description, LocationUri), error EntityNotFoundException (client, 400); Athena GetQueryExecution QueryExecution.Status.State / StatementType. EntityNotFoundException with "Database <name> not found." is what AWS answers only AFTER `DROP DATABASE` — that leg of the same recording pins the template (fixed text "Database " + " not found.", with the name taken from the request).
Emulator: the Athena executions report SUCCEEDED, but the immediately following glue:GetDatabase raises EntityNotFoundException "Database <db> not found." — Athena's DDL state and the Glue catalog state are disjoint stores, so the COMMENT -> Description mapping, the absence/presence of LocationUri, and the Athena-created table's Glue representation can never be observed, and a later DROP DATABASE is indistinguishable from the create having never happened.
Why: the Glue Data Catalog is the shared metastore. A client that defines its tables with Athena SQL and then reads, crawls, or runs Spark/EMR/Lake Formation over them via Glue sees nothing; and a pipeline that uses EntityNotFoundException as "not created yet" loops forever or re-creates.
Fix: the Athena DDL handler's catalog write-through — the DDL must create/drop the database and table in the shared Glue Data Catalog state that glue:GetDatabase/GetTable read. Glue's not-found message itself is already correct.
Traces: athena__glue__s3.athena-create-database-comment-lands-as-the-glue-description, athena__glue__s3.athena-ddl-surfaces-external-table-in-the-glue-data-catalog-and-reads-it.

Same underlying defect as the Glue write-through cause filed in this sweep against the athena service; filed separately because the suite attributes these two checks to the athena__glue__s3 heading. No open issue covers it; the resolved '20261111T064644Z-glue-gettable-drops-the-hive-compatibility-defaults-aws.md' concerned members missing from a 200 GetTable for an Athena-created table — here the catalog entry does not exist at all.

## Evidence
Replay of suite simparity-behavioral-aws-v1 against the emulator built from this checkout (athena__glue__s3 60/65).

athena__glue__s3.athena-create-database-comment-lands-as-the-glue-description: the check submits `CREATE DATABASE <db> COMMENT 'CloudFront distribution logs'` and asserts Status.State == SUCCEEDED (passes), then calls glue.get_database(Name=<db>):
  botocore.errorfactory.EntityNotFoundException: An error occurred (EntityNotFoundException) when calling the GetDatabase operation: Database <db> not found.
Expected: 200 with Database.Name == <db>, Database.Description == the COMMENT text, and no LocationUri (no LOCATION was given). The same check expects EntityNotFoundException "Database <db> not found." only after the later `DROP DATABASE`.

athena__glue__s3.athena-ddl-surfaces-external-table-in-the-glue-data-catalog-and-reads-it:
  botocore.errorfactory.EntityNotFoundException: An error occurred (EntityNotFoundException) when calling the GetDatabase operation: Database <db> not found.
Expected: the Athena-created database and its external table are both readable through Glue.

The database names are per-run; the requirement is that a database/table committed by a SUCCEEDED Athena DDL is present in Glue with the DDL's COMMENT as Description and LocationUri only when LOCATION was given.

## Steps to Reproduce
1. git_clone() and boot the emulator built from this checkout.
2. run_behavioral_suite() and read the athena__glue__s3 section.
3. Create an S3 result bucket and a workgroup; StartQueryExecution `CREATE DATABASE <db> COMMENT 'CloudFront distribution logs'` and poll GetQueryExecution to SUCCEEDED.
4. Call glue:GetDatabase(Name=<db>): the emulator refuses 400 EntityNotFoundException "Database <db> not found." where AWS returns 200 with Description == 'CloudFront distribution logs' and no LocationUri.
5. Repeat with `CREATE EXTERNAL TABLE <db>.<tbl> ... LOCATION 's3://<bucket>/data/'` and glue:GetTable — the table is absent too.
6. Only after `DROP DATABASE <db>` is EntityNotFoundException "Database <db> not found." the correct answer.
