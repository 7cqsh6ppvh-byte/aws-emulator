Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: redshift.rdapi-failed-statement-reports-error-and-result-read-rejected
Issue-Key: redshift.rdapi-failed-statement-reports-error-and-result-read-rejected|_run_sql#14|AssertionError|assert described["Status"] == "FINISHED", (
Issue-Commit: 58cf0cc4cad9d138c511fec9e124838a549eef8e

# redshift cluster SQL engine: the pg_tables catalog view does not exist, so every table-introspection statement lands FAILED

> _Note: this issue was identified against the code base at commit `58cf0cc4cad9d138c511fec9e124838a549eef8e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ExecuteStatement

## Description
Replay of simparity-behavioral-aws-v1 against the emulated Redshift provisioned-cluster data plane (redshift-data ExecuteStatement reaching a cluster by ClusterIdentifier + DbUser) produced ONE net-new cause. The suite marked this check neither ALREADY FILED nor OWNED.

Related but NOT covering it: open issue 20261029T193810Z-redshift-cluster-sql-engine-multi-statement-sql-refused.md. That issue lists this same check id, but for a different face — its Cause 2 (the FAILED statement's Error text was SQLite's 'no such table: <t>') and Cause 3 (pg_user / stv_blocklist). The error-text face now passes: the emulator returns Redshift's own 'ERROR: relation "..." does not exist'. The check now fails further down, on a catalog relation that issue does not name (pg_tables), and the suite did not mark it OWNED, so it is filed here.

=== Cause 1 of 1: pg_tables is not a relation in the cluster's catalog ===
AWS: recorded behavior only — the Smithy model (com.amazonaws.redshiftdata) describes no SQL surface; ExecuteStatementInput.Sql is a @required StatementString with no constraint on the relations it may name, and DescribeStatementResponse.Error is 'The error message from the cluster if the SQL statement encountered an error while running'. A Redshift database exposes the PostgreSQL catalog view pg_tables (columns include schemaname, tablename, tableowner): the recording shows 'SELECT count(*) FROM pg_tables WHERE tablename = '<name>'' reaching Status FINISHED and returning a count — 0 for a relation that was never created, 1 for one that was — which is how a client proves a failed statement did not bring its relation into existence.
Emulator: the statement is accepted (ExecuteStatement returns 200 with an Id) and then goes terminal with Status='FAILED' and Error='ERROR: relation "pg_tables" does not exist' (fixed text 'ERROR: relation "' + the relation named in the statement + '" does not exist'; here the variable part is pg_tables). No rows are ever returned, so no table-existence or table-ownership probe can be answered.
Why: pg_tables is the standard way a client discovers which tables exist and who owns them. Against the emulator every such introspection query fails outright, and a client cannot distinguish 'the table is absent' from 'the catalog is absent' — it sees a hard statement failure where AWS returns a row. It also hides the contract the rest of this check asserts (a FAILED statement reports ResultRows/ResultSize -1, HasResultSet false, and GetStatementResult on it is refused 400 ResourceNotFoundException with 'Query does not have result. Please check query status with DescribeStatement.'), because the run cannot get past the catalog probe.
Fix: the cluster SQL engine's system-catalog component behind ExecuteStatement — back pg_tables (and the sibling pg_*/svv_* table-metadata views) with the emulator's own per-database table state, so a SELECT over it FINISHES and reports schemaname/tablename/tableowner for the tables the session created.
Traces: redshift.rdapi-failed-statement-reports-error-and-result-read-rejected.

## Evidence
Suite: simparity-behavioral-aws-v1 — redshift 27/32 (84%), 5 failed (4 of them OWNED by existing issues and skipped).

Cause 1 — check_redshift_rdapi_failed_statement_reports_error_and_result_read_rejected.py:293/_run_sql:271
  expected: ExecuteStatement(Sql="SELECT count(*) FROM pg_tables WHERE tablename = '<absent table>'") -> Status FINISHED, Records [[{"longValue": 0}]]
  actual:   AssertionError: DATAPLANE_UNIMPLEMENTED: SQL "SELECT count(*) FROM pg_tables WHERE tablename = 'sim2real_rdapi_absent_table'" did not FINISH: status='FAILED' error='ERROR: relation "pg_tables" does not exist'

The table name in the message is a per-run generated name; the requirement is that a SELECT over pg_tables runs and returns a count, not that any particular name appear. The earlier faces of this same check (Error text 'no such table: ...' from SQLite) now pass, so the remaining divergence is the missing catalog relation alone.

Model corroboration (services/service-com-amazonaws-redshiftdata-redshiftdata/smithy-model/com-amazonaws-redshiftdata-redshiftdata.json): ExecuteStatementInput.Sql @required StatementString; DescribeStatementResponse.Error documented as the cluster's own error message; StatementStatusString = [SUBMITTED, PICKED, STARTED, FINISHED, ABORTED, FAILED].

## Steps to Reproduce
1. Clone the repo and boot the emulator.
2. CreateCluster a single-node Redshift cluster and wait for 'available'.
3. Point a botocore redshift-data client at the emulator and execute_statement(ClusterIdentifier=<cluster>, DbUser=<admin>, Database=<db>, Sql="CREATE TABLE t (id INT)"); wait for FINISHED.
4. execute_statement(Sql="SELECT count(*) FROM pg_tables WHERE tablename = 't'") and poll describe_statement.
   expected: Status FINISHED and get_statement_result Records [[{"longValue": 1}]].
   observed: Status FAILED, Error 'ERROR: relation "pg_tables" does not exist'.
5. Re-replay redshift.rdapi-failed-statement-reports-error-and-result-read-rejected to confirm the fix.
