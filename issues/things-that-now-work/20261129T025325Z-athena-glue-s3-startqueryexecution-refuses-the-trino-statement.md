Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: athena__glue__s3.prepare-statement-sql-creates-a-workgroup-prepared-statement
Issue-Key: athena|StartQueryExecution|InvalidRequestException
Issue-Commit: 2edaf8a666782ae71f42776fad73843f3700ee97

# athena__glue__s3: StartQueryExecution refuses the Trino statement `PREPARE <name> FROM <query>` with a parser diagnostic, so SQL-side prepared-statement creation (and DEALLOCATE PREPARE) is unreachable

> _Note: this issue was identified against the code base at commit `2edaf8a666782ae71f42776fad73843f3700ee97`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartQueryExecution

## Description
REOPENS 20261109T192206Z-athena-2-net-new-causes-startqueryexecution-accepts-malformed.md: its fix left the call refused.

Cause 1 of 1: the submit-time statement parser added for that issue's Cause 1 does not implement Trino's `PREPARE <name> FROM <statement>` form, so StartQueryExecution refuses a statement AWS accepts, synchronously and with no execution minted. Failing check id: athena__glue__s3.prepare-statement-sql-creates-a-workgroup-prepared-statement.

AWS:      Smithy (services/service-com-amazonaws-athena-amazonathena/smithy-model/com-amazonaws-athena-amazonathena.json): StartQueryExecution input QueryString required, @length min 1 max 262144; modeled errors InternalServerException (500), InvalidRequestException (400), TooManyRequestsException (400). The model carries no SQL grammar, so for the statement forms this is recorded behavior only. Athena's Trino parser accepts `PREPARE <statement_name> FROM <query>` as a statement-start form — the very keyword list the fixed issue above quotes as AWS's own parser vocabulary contains both 'PREPARE' and 'DEALLOCATE'. Submitting `PREPARE <stmt> FROM SELECT <cols> FROM <db>.<tbl> WHERE <col> = ?` is accepted (HTTP 200, a QueryExecutionId is minted), the execution settles Status.State 'SUCCEEDED', and it creates a prepared statement in the submitting workgroup: GetPreparedStatement(StatementName=<stmt>, WorkGroup=<wg>) then returns PreparedStatement.QueryStatement holding the prepared query text (the table name and the `?` placeholder are preserved). The companion `DEALLOCATE PREPARE <stmt>` likewise SUCCEEDS and removes it, after which GetPreparedStatement is refused with HTTP 400 / ResourceNotFoundException and the message `No Prepared Statement with statement name <StatementName> exists in WorkGroup <WorkGroup>` — fixed text `No Prepared Statement with statement name `, then the request's StatementName, then ` exists in WorkGroup `, then the request's WorkGroup; nothing else in that message is variable.

Emulator: StartQueryExecution refuses the submission synchronously with HTTP 400 / Error.Code `InvalidRequestException` and Error.Message `line 1:40: mismatched input 'FROM'`. The fixed part of that message is `mismatched input` plus the quoted offending token; `line 1:40` and `'FROM'` are positions/tokens derived from the submitted QueryString (the column is where the submitted statement's own FROM lands, so it moves with the generated statement name — it is not part of the requirement). No execution id is minted, so the statement never runs, no prepared statement is created, and the whole SQL-side prepared-statement lifecycle in this check (PREPARE -> GetPreparedStatement -> DEALLOCATE PREPARE -> the ResourceNotFoundException read-back) is unreachable. Note the shape of the diagnostic: the emulator's parser admits `PREPARE` as a statement start and then fails at the `FROM` that must follow the statement name, i.e. the PREPARE production is absent from its grammar rather than the keyword being unknown.

Why:      PREPARE/DEALLOCATE PREPARE in SQL is the documented way to manage Athena parameterized queries from a SQL client (a JDBC/ODBC session, a notebook, a BI tool) that has no access to the CreatePreparedStatement/DeletePreparedStatement API calls. Against the emulator every such client gets a hard 400 at submit time for valid SQL, with a parser message that names a mistake in a statement AWS parses, so the client reports the user's SQL as syntactically invalid. Because the refusal is synchronous there is no execution to inspect and no FAILED state to classify, and the prepared statement the following GetPreparedStatement depends on never exists.

Fix:      the submit-time statement parser/validation on StartQueryExecution's path (services/service-com-amazonaws-athena-amazonathena, the start_query_execution handler and the SQL front end it calls — the component the fixed issue's Cause 1 introduced) must parse the `PREPARE <name> FROM <query>` and `DEALLOCATE PREPARE <name>` forms instead of refusing them, and the execution path must route them to the workgroup's prepared-statement state so the statement is created/removed and the execution settles SUCCEEDED.

Traces:   athena__glue__s3.prepare-statement-sql-creates-a-workgroup-prepared-statement.

## Evidence
Check athena__glue__s3.prepare-statement-sql-creates-a-workgroup-prepared-statement, verdict mismatch, replay of suite simparity-behavioral-aws-v1 against the emulator built from this checkout (428/488 passed; every other failure in this service is marked OWNED or ALREADY FILED).

Setup (all succeeding): an S3 bucket with `data/orders/part-0.csv`; an Athena workgroup whose Configuration.ResultConfiguration.OutputLocation is `s3://<bucket>/athena-results/`; a Glue database and an EXTERNAL_TABLE (LazySimpleSerDe, field.delim=',') over `s3://<bucket>/data/orders/` with columns (id int, name string, amount double).

Request: StartQueryExecution(QueryString="PREPARE <stmt> FROM SELECT name FROM <db>.<tbl> WHERE id = ?", WorkGroup=<wg>).
  Expected (AWS): accepted (200, a QueryExecutionId), the execution polls to Status.State 'SUCCEEDED', and GetPreparedStatement(StatementName=<stmt>, WorkGroup=<wg>).PreparedStatement.QueryStatement contains the table name and the `?` placeholder.
  Actual (emulator): ClientError at submit time — {'Code': 'InvalidRequestException', 'Message': "line 1:40: mismatched input 'FROM'"} (HTTP 400). Replay failure: `AssertionError: PREPARE sim2real_behav_ps_<suffix> FROM ... was refused: {'Message': "line 1:40: mismatched input 'FROM'", 'Code': 'InvalidRequestException'}` (check line 35). The statement name and the 1:40 column are per-run values.

Not reached because of that refusal, and part of the same cause: StartQueryExecution(QueryString="DEALLOCATE PREPARE <stmt>", WorkGroup=<wg>) must settle SUCCEEDED, and the following GetPreparedStatement(StatementName=<stmt>, WorkGroup=<wg>) must be refused with ('ResourceNotFoundException', 'No Prepared Statement with statement name <stmt> exists in WorkGroup <wg>').

## Steps to Reproduce
1. Let the behavioral suite build and boot the emulator; point botocore `s3`, `glue` and `athena` clients at it.
2. s3:CreateBucket <bucket>; s3:PutObject <bucket>/data/orders/part-0.csv with a few comma-delimited rows.
3. athena:CreateWorkGroup(Name=<wg>, Configuration={ResultConfiguration:{OutputLocation:'s3://<bucket>/athena-results/'}}).
4. glue:CreateDatabase(<db>); glue:CreateTable(<db>, EXTERNAL_TABLE over 's3://<bucket>/data/orders/' with columns id int, name string, amount double, LazySimpleSerDe field.delim=',').
5. athena:StartQueryExecution(QueryString="PREPARE <stmt> FROM SELECT name FROM <db>.<tbl> WHERE id = ?", WorkGroup=<wg>) — observe the synchronous 400 InvalidRequestException "line 1:<col>: mismatched input 'FROM'" where AWS accepts the statement, settles it SUCCEEDED and creates the prepared statement in <wg>.
6. athena:GetPreparedStatement(StatementName=<stmt>, WorkGroup=<wg>) — on AWS returns PreparedStatement.QueryStatement with the table name and the `?` placeholder; on the emulator nothing was ever created.
7. athena:StartQueryExecution(QueryString="DEALLOCATE PREPARE <stmt>", WorkGroup=<wg>) — must settle SUCCEEDED; then GetPreparedStatement must be refused with ResourceNotFoundException / 'No Prepared Statement with statement name <stmt> exists in WorkGroup <wg>'.
8. Positive control: a plain `SELECT name FROM <db>.<tbl>` in the same workgroup is still accepted, isolating the PREPARE/DEALLOCATE grammar.
9. Re-replay athena__glue__s3.prepare-statement-sql-creates-a-workgroup-prepared-statement to confirm the fix.
