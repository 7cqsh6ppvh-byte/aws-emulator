Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: redshift-data.secret-arn-statement-runs-as-the-secret-database-user redshift-data.get-statement-result-on-failed-cast-statement-rejected
Issue-Shape-Id: com.amazonaws.redshiftdata#RedshiftData
Issue-Key: redshift-data.secret-arn-statement-runs-as-the-secret-database-user|_run#23|AssertionError|assert final["Status"] == "FINISHED", (
Issue-Key: redshift-data.get-statement-result-on-failed-cast-statement-rejected|run#18|AssertionError|assert result["Records"] == [[{"stringValue": "42"}]], f"unexpected SUPER row: {result['Records']!r}"
Issue-Commit: 58cf0cc4cad9d138c511fec9e124838a549eef8e

# redshift-data: 2 net-new causes — pg_tables missing from a serverless workgroup's catalog, and a SUPER-typed column is returned as longValue instead of stringValue

> _Note: this issue was identified against the code base at commit `58cf0cc4cad9d138c511fec9e124838a549eef8e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ExecuteStatement

## Description
Replay of simparity-behavioral-aws-v1 against the emulated redshift-data data plane on a Redshift Serverless workgroup produced TWO net-new causes. Both must be closed before submitting. Neither check was marked ALREADY FILED or OWNED by the suite.

Related but NOT covering these: open issues 20261128T154847Z-redshift-data-describestatement-reports-a-resultsize-that-does.md, 20261201T013909Z-redshift-data-3-net-new-causes-unissued-nexttoken.md and 20261029T193810Z-redshift-cluster-sql-engine-multi-statement-sql-refused.md (the last is about the PROVISIONED cluster engine and names pg_user/stv_blocklist, not pg_tables, and not the serverless path). None of them names either face below.

=== Cause 1 of 2: pg_tables does not exist in a serverless workgroup's database, so table-ownership introspection fails ===
AWS: recorded behavior only — the Smithy model describes no SQL surface; ExecuteStatementInput.Sql is a @required StatementString with no constraint on the relations it names, and DescribeStatementResponse.Error is documented as the error message from the cluster. A Redshift Serverless database exposes the PostgreSQL catalog view pg_tables (schemaname, tablename, tableowner): the recording shows 'select tableowner from pg_tables where tablename = '<table>'' reaching Status FINISHED and returning one row whose stringValue is the database user that created the table — which is how a client proves a SecretArn-authenticated statement ran as the user the secret names.
Emulator: ExecuteStatement is accepted (200 with a UUID Id) and the statement goes terminal Status='FAILED' with Error='ERROR: relation "pg_tables" does not exist' (fixed text 'ERROR: relation "' + the relation named in the statement + '" does not exist'; the variable part here is pg_tables). No result set is produced.
Why: pg_tables is the standard way a client discovers which tables exist and who owns them, and it is the only way to observe which database user a statement actually ran as. Every such introspection query against the emulator fails outright, so a client cannot verify ownership, cannot enumerate tables through SQL, and sees a hard statement failure where AWS returns a row.
Fix: the serverless SQL engine's system-catalog component behind ExecuteStatement — back pg_tables (and the sibling pg_*/svv_* table-metadata views) with the emulator's own per-database table and owner state, so a SELECT over it FINISHES and reports schemaname/tablename/tableowner.
Traces: redshift-data.secret-arn-statement-runs-as-the-secret-database-user.

=== Cause 2 of 2: a SUPER-typed result column is serialized as Field.longValue instead of Field.stringValue ===
AWS: Smithy (com.amazonaws.redshiftdata): GetStatementResult returns Records as a list of lists of Field, a union of {isNull, booleanValue, longValue, doubleValue, stringValue, blobValue} — there is no SUPER member, so a SUPER value has to travel as one of those. Recorded behavior: 'SELECT 42::super' FINISHES with HasResultSet true and GetStatementResult Records == [[{"stringValue": "42"}]] — the SUPER value is carried as its JSON text in stringValue (the digits come from the statement; the requirement is the union member, not the literal 42).
Emulator: the same statement FINISHES but GetStatementResult returns Records == [[{"longValue": 42}]] — the cast to SUPER is silently treated as an integer and the value is emitted under the numeric union member.
Why: a client unmarshals Field by inspecting which union member is set. For SUPER columns (semi-structured JSON, the usual shape of which is an object or array, not an integer) it reads stringValue and parses JSON; against the emulator stringValue is absent and longValue is set, so the client either gets a missing-key/None or a type error, and any SUPER column whose value is not integral cannot be represented at all. It also means the emulator does not distinguish SUPER from a plain integer column, so ColumnMetadata.typeName and the value encoding disagree with AWS.
Fix: the redshift-data result serializer and the SQL engine's type mapping — carry the statement's result column types through to GetStatementResult and map a SUPER (and other semi-structured/JSON) column onto Field.stringValue holding the value's JSON text, rather than inferring the union member from the runtime value.
Traces: redshift-data.get-statement-result-on-failed-cast-statement-rejected.

## Evidence
Suite: simparity-behavioral-aws-v1 — redshift-data 46/53 (87%), 7 failed (5 of them OWNED by existing issues and skipped).

Cause 1 — check_redshift_data_secret_arn_statement_runs_as_the_secret_database_user.py:158/_run:97
  expected: ExecuteStatement(WorkgroupName=<wg>, Database=<db>, Sql="select tableowner from pg_tables where tablename = '<table>'") -> Status FINISHED, one row carrying the owning user in stringValue
  actual:   AssertionError: statement "select tableowner from pg_tables where tablename = 'sim2real_sec_t_673f2ac6b27d'" ended 'FAILED': 'ERROR: relation "pg_tables" does not exist'
  (the table name is a per-run generated name; the requirement is that a SELECT over pg_tables runs)

Cause 2 — check_redshift_data_get_statement_result_on_failed_cast_statement_rejected.py:46
  expected: get_statement_result(Id=<id of "SELECT 42::super">)["Records"] == [[{"stringValue": "42"}]]
  actual:   AssertionError: unexpected SUPER row: [[{'longValue': 42}]]
  (the FAILED-cast half of the same check passes: 'SELECT 1::uuid' lands FAILED with Error 'ERROR: type "uuid" does not exist' and GetStatementResult on it is refused ResourceNotFoundException / 'Query does not have result. Please check query status with DescribeStatement.')

Model corroboration (services/service-com-amazonaws-redshiftdata-redshiftdata/smithy-model/com-amazonaws-redshiftdata-redshiftdata.json): Field is a union of isNull/booleanValue/longValue/doubleValue/stringValue/blobValue (no SUPER member); ColumnMetadata.typeName is 'The database-specific data type of the column'; ExecuteStatementInput.Sql @required StatementString; DescribeStatementResponse.Error is the cluster's own error message.

## Steps to Reproduce
1. Clone the repo and boot the emulator.
2. redshift-serverless: create_namespace + create_workgroup and wait for the workgroup to be AVAILABLE.
3. Cause 1: redshift-data execute_statement(WorkgroupName=<wg>, Database=<db>, Sql="CREATE TABLE t (id INT)"), wait FINISHED; then execute_statement(Sql="select tableowner from pg_tables where tablename = 't'") and poll describe_statement.
   expected: FINISHED with one row whose stringValue is the creating database user.
   observed: FAILED, Error 'ERROR: relation "pg_tables" does not exist'.
4. Cause 2: execute_statement(Sql="SELECT 42::super"), poll to FINISHED (HasResultSet true), then get_statement_result(Id=<id>).
   expected: Records == [[{"stringValue": "42"}]].
   observed: Records == [[{"longValue": 42}]].
5. Re-replay redshift-data.secret-arn-statement-runs-as-the-secret-database-user and redshift-data.get-statement-result-on-failed-cast-statement-rejected to confirm the fix.
