Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: redshift.data-api-wait-time-seconds-returns-a-terminal-status-without-a-poll
Issue-Key: redshift.data-api-wait-time-seconds-returns-a-terminal-status-without-a-poll|run#29|AssertionError|assert "Status" not in async_response, (
Issue-Commit: 0551ad464360e0d40b8ebd2523f68414715c3f5e

# redshift Data API: ExecuteStatement without WaitTimeSeconds returns Status='SUBMITTED' in the submit response, which AWS omits entirely (1 cause)

> _Note: this issue was identified against the code base at commit `0551ad464360e0d40b8ebd2523f68414715c3f5e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ExecuteStatement

## Description
Cause 1 of 1: ExecuteStatement populates the optional output member `Status` on a purely asynchronous submit — one made with NO `WaitTimeSeconds` in the request.

AWS: Smithy (services/service-com-amazonaws-redshiftdata-redshiftdata) models ExecuteStatementInput.WaitTimeSeconds as an optional integer with @range min 1, max 30, documented as "The number of seconds to wait for the SQL statement to complete execution before returning the response. If the SQL statement does not complete within the specified time, the response returns the current status." ExecuteStatementOutput.Status (StatementStatusString: SUBMITTED|PICKED|STARTED|FINISHED|ABORTED|FAILED) and ExecuteStatementOutput.HasResultSet are both OPTIONAL members. Recorded behavior only for the presence rule: real Redshift Data API computes and returns Status (and HasResultSet) ONLY when the caller asked it to wait — i.e. when WaitTimeSeconds is present. A submit with no WaitTimeSeconds is fire-and-forget and its 200 response carries Id, CreatedAt, ClusterIdentifier, DbUser, Database (plus SecretArn/WorkgroupName/DbGroups/SessionId/RedshiftPid as applicable) and NO Status and NO HasResultSet key at all; the caller is expected to learn the status from DescribeStatement.

Emulator: the same call returns HTTP 200 with `Status` always present. Replay observed response={'Id': <uuid>, 'CreatedAt': <ts>, 'ClusterIdentifier': <cluster>, 'DbUser': <user>, 'Database': <db>, 'Status': 'SUBMITTED', 'RedshiftPid': <pid>} — the fixed divergence is the presence of the `Status` member (its value here was the literal string 'SUBMITTED'; the cluster id, user, db, pid, uuid and timestamp in that response are per-run values, not part of the requirement). The emulator fills Status unconditionally rather than only on the waited path.

Why: a client distinguishes a synchronous submit from an asynchronous one by whether the submit response carries Status/HasResultSet. Against the emulator every submit looks like it was waited on, so code that branches on `'Status' in response` (or that trusts a returned Status as a server-side status check) takes the synchronous branch for a statement that was never checked, reads 'SUBMITTED' as a real observation of execution state, and may call GetStatementResult or skip the DescribeStatement poll it needs. Fidelity tests that assert the asynchronous contract fail against the emulator.

Fix: the redshift-data ExecuteStatement handler's response construction/serializer — make `Status` (and `HasResultSet`) conditional on the request carrying WaitTimeSeconds, emitting them only on the waited path and leaving both members absent otherwise.

Traces: behavioral check redshift.data-api-wait-time-seconds-returns-a-terminal-status-without-a-poll asserts at its arm-1 step `assert "Status" not in async_response` and fails with "ExecuteStatement with no WaitTimeSeconds must not report a Status at all; got Status='SUBMITTED'". The check aborts there, so the later arms of the same check (WaitTimeSeconds=2 must genuinely block and return a non-terminal Status; WaitTimeSeconds=30 on a trivial SELECT must return FINISHED + HasResultSet=True in the submit response) were never exercised and are NOT claimed here — re-replay the same check after the fix to reach them.

## Evidence
Expected (AWS): ExecuteStatement with no WaitTimeSeconds -> HTTP 200, body contains Id/CreatedAt/ClusterIdentifier/DbUser/Database (+RedshiftPid), and contains NEITHER a `Status` member NOR a `HasResultSet` member.

Actual (emulator): HTTP 200, content-type application/x-amz-json-1.1, body = {'Id': '66e3430b-75ef-4ba1-a941-6944dd85ac5a', 'CreatedAt': 2026-12-05T13:26:32.931Z, 'ClusterIdentifier': 'sim2real-behav-rs-waittime-de0d12b0e16a', 'DbUser': 'adminuser', 'Database': 'devdb', 'Status': 'SUBMITTED', 'RedshiftPid': 1000} — `Status` present with value 'SUBMITTED'.

Assertion raised by the check:
AssertionError: ExecuteStatement with no WaitTimeSeconds must not report a Status at all; got Status='SUBMITTED' in response={...}
(ids, cluster name, timestamp and pid above are per-run values; the requirement is the absence of the member.)

## Steps to Reproduce
1. Create a Redshift cluster and wait for it to be available (admin user 'adminuser', database 'devdb').
2. Call redshift-data ExecuteStatement with ClusterIdentifier/DbUser/Database and any Sql, and with NO WaitTimeSeconds parameter.
3. Inspect the response body keys: AWS returns no 'Status' and no 'HasResultSet'; the emulator returns 'Status': 'SUBMITTED'.
4. Equivalent replay: behavioral check redshift.data-api-wait-time-seconds-returns-a-terminal-status-without-a-poll (arm 1).
