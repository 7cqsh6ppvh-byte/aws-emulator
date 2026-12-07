Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: athena.query-execution-result-reuse-ttl-window
Issue-Shape-Id: com.amazonaws.athena#AmazonAthena
Issue-Key: athena.query-execution-result-reuse-ttl-window|_run_with_reuse#6|AssertionError|assert state == "SUCCEEDED", f"query execution {qid} did not succeed, state={state}"
Issue-Commit: 8f9ef22d471065ba1c4ccee93246e281180e69ab

# athena: StartQueryExecution settles a SELECT over a ROW FORMAT DELIMITED external table FAILED under an engine-v3 workgroup with ResultReuseConfiguration enabled

> _Note: this issue was identified against the code base at commit `8f9ef22d471065ba1c4ccee93246e281180e69ab`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartQueryExecution

## Description
ONE cause, grounded in one athena check. Athena is bootstrapped and answers, and the divergence is in the query-execution path itself: the DDL that defines the table SUCCEEDS and the very next SELECT over that same table settles FAILED.

Cause 1 of 1: a DML SELECT over a freshly defined delimited-text external table settles FAILED instead of SUCCEEDED, so the result-reuse behavior behind it can never be reached.
Failing check ids for this cause: athena.query-execution-result-reuse-ttl-window.

AWS: Smithy: StartQueryExecution (POST /query-executions, 200) takes QueryString (required, @length 1..262144), WorkGroup (pattern ^[a-zA-Z0-9._-]{1,128}$) and ResultReuseConfiguration; its only modeled client refusal is InvalidRequestException (400) and its only server refusal InternalServerException (500). A submission the service accepts is reported by GetQueryExecution (GET /query-executions/{QueryExecutionId}), whose QueryExecution.Status.State is documented as "SUCCEEDED indicates that the query completed without errors. FAILED indicates that the query experienced an error and did not complete processing", with Status.StateChangeReason carrying "further detail about the status" and Status.AthenaError set only on a failure. On real AWS the sequence under test — CreateWorkGroup with Configuration.ResultConfiguration.OutputLocation and EngineVersion.SelectedEngineVersion "Athena engine version 3"; PutObject of a CSV body under a prefix; CREATE EXTERNAL TABLE t (id int, val string) ROW FORMAT DELIMITED FIELDS TERMINATED BY ',' LOCATION 's3://<bucket>/<prefix>/'; then SELECT count(*) AS marker FROM t with ResultReuseConfiguration.ResultReuseByAgeConfiguration {Enabled: true, MaxAgeInMinutes: 60} — reaches Status.State SUCCEEDED with no StateChangeReason and no AthenaError, and Statistics.ResultReuseInformation.ReusedPreviousResult false on that first run (Smithy: ResultReuseInformation.ReusedPreviousResult is "true if a previous query result was reused; false if the result was generated from a new run of the query", default false). Smithy also bounds ResultReuseByAgeConfiguration.MaxAgeInMinutes to @range 0..10080, so MaxAgeInMinutes 0 is a legal submission that simply reuses nothing.

Emulator: the CREATE EXTERNAL TABLE DDL submitted through the same workgroup and the same database ("default") SUCCEEDS — the check's DDL helper raises otherwise — and then the first SELECT count(*) AS marker FROM <table>, submitted with ResultReuseConfiguration.ResultReuseByAgeConfiguration {Enabled: true, MaxAgeInMinutes: 60}, polls to the terminal Status.State "FAILED" within 30 s. So the terminal state diverges: "FAILED" where AWS reports "SUCCEEDED". The check asserts on State alone and does not re-read Status.StateChangeReason / Status.AthenaError, so the failure class the emulator attached is not in the replay output. Hypothesis (neither the model nor the recording states it): the failing input is the delimited-text external table — the DDL carries ROW FORMAT DELIMITED FIELDS TERMINATED BY ',' with no STORED AS clause (AWS defaults such a table to TEXTFILE / LazySimpleSerDe), so the scan of the objects at the table's LOCATION, not the reuse bookkeeping, is the likely cause; the same submission also exercises a workgroup pinned to "Athena engine version 3" and a non-empty ResultReuseConfiguration, both of which are new to this path.

Why: a client that defines an external table over its own S3 data and then queries it gets a FAILED execution instead of a result set, so the most common Athena shape there is — CREATE EXTERNAL TABLE over delimited text, then SELECT — is unusable. Because the first execution never succeeds, nothing is ever cached, so the whole result-reuse contract downstream of it is unobservable: a second identical submission inside the MaxAgeInMinutes window can never report Statistics.ResultReuseInformation.ReusedPreviousResult true, and a submission with MaxAgeInMinutes 0 can never be shown to run fresh. Clients polling GetQueryExecution see a failure they did not cause and cannot act on.

Fix: the StartQueryExecution run path in the athena service crate — the statement/scan layer that resolves a catalog table and decodes the objects at its location for a plain delimited-text (TEXTFILE / LazySimpleSerDe) external table defined with ROW FORMAT DELIMITED and no STORED AS, and the reuse decision taken beside it on the same submission; the execution must settle SUCCEEDED with Status.StateChangeReason and Status.AthenaError unset and Statistics.ResultReuseInformation.ReusedPreviousResult false on a first run, then report ReusedPreviousResult true for an identical later submission inside the window and false for MaxAgeInMinutes 0. While fixing, surface the failure class the current path attaches (Status.StateChangeReason / AthenaError) — it is the fastest localization and is not visible in the replay output. Relevant components: services/service-com-amazonaws-athena-amazonathena/src/ops/start_query_execution.rs (the submission and the reuse decision, around the ReuseRequest/reusable_result call), services/service-com-amazonaws-athena-amazonathena/src/state/catalog_sql.rs and services/service-com-amazonaws-athena-amazonathena/src/state/catalog_sql/data.rs (the delimited-text decode path).

Traces: athena.query-execution-result-reuse-ttl-window.

## Evidence
Expected (AWS): the first StartQueryExecution of `SELECT count(*) AS marker FROM <table>` against the just-created external table reaches QueryExecution.Status.State "SUCCEEDED" (no StateChangeReason, no AthenaError), with Statistics.ResultReuseInformation.ReusedPreviousResult false.
Actual (emulator): that execution reaches QueryExecution.Status.State "FAILED".
Replay output: athena.query-execution-result-reuse-ttl-window — AssertionError: query execution <query-execution-id> did not succeed, state=FAILED (raised at check_athena_query_execution_result_reuse_ttl_window.py line 186, from run() line 40, the FIRST _run_with_reuse call). The preceding CREATE EXTERNAL TABLE DDL through the same workgroup/database did not raise, so it settled SUCCEEDED. The query-execution id in the message is a per-run value, not part of the requirement.

## Steps to Reproduce
1. s3:CreateBucket a results/data bucket.
2. athena:CreateWorkGroup with Configuration.ResultConfiguration.OutputLocation = s3://<bucket>/ and Configuration.EngineVersion.SelectedEngineVersion = "Athena engine version 3".
3. s3:PutObject a CSV body (e.g. "1,a\n2,b\n3,c\n") at s3://<bucket>/reuse-data/sample.csv.
4. athena:StartQueryExecution in that workgroup, QueryExecutionContext.Database="default": CREATE EXTERNAL TABLE <t> (id int, val string) ROW FORMAT DELIMITED FIELDS TERMINATED BY ',' LOCATION 's3://<bucket>/reuse-data/'. Poll athena:GetQueryExecution to terminal — it reaches SUCCEEDED.
5. athena:StartQueryExecution in the same workgroup and database: QueryString = "SELECT count(*) AS marker FROM <t>", ResultConfiguration.OutputLocation = s3://<bucket>/, ResultReuseConfiguration.ResultReuseByAgeConfiguration = {Enabled: true, MaxAgeInMinutes: 60}.
6. Poll athena:GetQueryExecution for that id: observe Status.State "FAILED" (AWS: "SUCCEEDED"). Read Status.StateChangeReason / Status.AthenaError to see the class the emulator attached.
7. Re-submit the identical query within the window and observe Statistics.ResultReuseInformation.ReusedPreviousResult — on AWS it becomes true; here the prerequisite success never happens. Submit once more with MaxAgeInMinutes 0 and observe it must be false.
