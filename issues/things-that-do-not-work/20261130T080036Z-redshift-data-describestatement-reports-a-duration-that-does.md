Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: redshift.data-api-wait-time-seconds-returns-a-terminal-status-without-a-poll
Issue-Key: redshift.data-api-wait-time-seconds-returns-a-terminal-status-without-a-poll|run#27|AssertionError|assert duration_s >= _SLOW_FLOOR_S, (
Issue-Commit: 9d6916f4c7eb90dc17bbd3a33301a0aa32bff2f5

# redshift-data DescribeStatement reports a Duration that does not reflect the statement's execution, so an arbitrarily expensive query completes in ~0.1s and WaitTimeSeconds is never exercised (1 cause)

> _Note: this issue was identified against the code base at commit `9d6916f4c7eb90dc17bbd3a33301a0aa32bff2f5`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeStatement

## Description
Cause 1 of 1: a statement submitted through the Redshift Data API against a provisioned cluster is executed and reported as if it were trivial, whatever relational work it asks for, so `DescribeStatement.Duration` carries no relation to the statement's cost. Failing check: redshift.data-api-wait-time-seconds-returns-a-terminal-status-without-a-poll.

AWS: Smithy (com.amazonaws.redshiftdata) models `DescribeStatementResponse.Duration` as `Long` (default 0) documented as "The amount of time in nanoseconds that the statement ran." — i.e. the measured execution time of the submitted SQL, not a placeholder. `ExecuteStatement.WaitTimeSeconds` and `DescribeStatement.WaitTimeSeconds` are modelled `WaitTimeSeconds` integers with `@range min 1, max 30`; on AWS, supplying WaitTimeSeconds makes the submit block server-side up to that budget and only then report `Status`/`HasResultSet` in the ExecuteStatement response (and the response omits `Status` and `HasResultSet` entirely when WaitTimeSeconds is absent, since both are `BoxedBoolean`/`StatementStatusString` with no default). Both behaviours are only distinguishable on a statement whose execution time is longer than the requested wait. Beyond the model, recorded behavior only: on a real single-node provisioned cluster the check's self cross-join over an 80,000-row table with the non-equi predicate `a.n + b.n = <negative constant>` (6.4e9 candidate pairs, no usable hash key) reports a Duration of several seconds.

Emulator: the identical statement, run against an emulated `available` cluster after the emulator itself confirmed the table holds exactly 80,000 rows (`SELECT count(*)` returned 80000, so the data really is there), FINISHED with `DescribeStatement` reporting Duration = 0.12 s (1.2e8 ns). The replay output is: `AssertionError: the widener query must take at least 3.0s on this cluster for the WaitTimeSeconds floor below to test anything; DescribeStatement reported 0.12s.` Two sub-behaviours are indistinguishable from this single observation and either one is the defect to close: the statement executor does not evaluate the join over the rows it stored (it short-circuits a predicate whose truth depends on the joined rows), or `Duration` is not derived from the executor's own measured run and is filled from unrelated bookkeeping. Note that `Duration` being a per-run wall-clock number is NOT the complaint — the complaint is that its magnitude is independent of the statement, so no statement is ever slow.

Why: a client cannot use the Data API's synchronous mode at all against this emulator. Because every statement is terminal within milliseconds, `ExecuteStatement` with `WaitTimeSeconds` can never return a non-terminal `Status` from {SUBMITTED, PICKED, STARTED} and can never be observed to block, so an SDK/application that tunes WaitTimeSeconds, that distinguishes "wait expired, keep polling DescribeStatement" from "terminal, call GetStatementResult now", or that reports query cost from `Duration` (dashboards, cost/slow-query reporting, timeout logic) gets a uniformly ~0.1 s answer and either takes the wrong branch or reports fiction. It also makes the whole WaitTimeSeconds contract untestable: the check aborts on the premise and never reaches its three arms, so the no-wait/short-wait/long-wait behaviour of this emulator is unverified.

Fix: redshift-data's statement execution path and the statement record it writes — the ExecuteStatement handler's executor (the SQL engine that evaluates the statement, including join evaluation of non-equi predicates) and the statement state that records start/finish so DescribeStatement serialises a `Duration` measured from the executor's own run; and the WaitTimeSeconds blocking behaviour in the ExecuteStatement/DescribeStatement handlers that this premise gates.

Traces: redshift.data-api-wait-time-seconds-returns-a-terminal-status-without-a-poll (assertion at check line 384, `duration_s >= _SLOW_FLOOR_S`).

## Evidence
Check: redshift.data-api-wait-time-seconds-returns-a-terminal-status-without-a-poll (verdict: mismatch).

Setup the emulator accepted successfully: CreateCluster single-node + wait for `available`; CREATE TABLE <filler> (n INT); INSERT INTO <filler> SELECT a.n*10000 + b.n*1000 + c.n*100 + d.n*10 + e.n FROM <seed> a,<seed> b,<seed> c,<seed> d,<seed> e WHERE ... < 80000; then SELECT count(*) FROM <filler> returned exactly 80000 (the emulator's own read confirms the 80,000 rows are stored).

Expected (AWS): ExecuteStatement of `SELECT count(*) FROM <filler> a, <filler> b WHERE a.n + b.n = -1` reaches FINISHED and DescribeStatement reports Duration (nanoseconds) corresponding to seconds of execution — multi-second on a single-node dc2.large — because the predicate is an arithmetic expression over both relations and the join must be evaluated over ~6.4e9 pairs.

Actual (emulator): Status FINISHED, DescribeStatement Duration = 1.2e8 ns (0.12 s) — the same order as a trivial single-row SELECT. Replay message verbatim:
  AssertionError: the widener query must take at least 3.0s on this cluster for the WaitTimeSeconds floor below to test anything; DescribeStatement reported 0.12s. RAISE _WIDENER_ROWS (currently 80000) rather than weakening the assertion

Consequence observed: the check aborts here, so the three WaitTimeSeconds arms it exists to assert are never issued against the emulator — (1) no-WaitTimeSeconds submit must omit `Status` and `HasResultSet`; (2) WaitTimeSeconds=2 on a slow statement must return a non-terminal Status after blocking >= ~1 s and <= 22 s; (3) WaitTimeSeconds=30 on a trivial SELECT must return Status=FINISHED and HasResultSet=true in the ExecuteStatement response so GetStatementResult is callable with no DescribeStatement poll. None of these are claimed broken here; they are unverified because the premise failed.

Smithy cited: DescribeStatementResponse.Duration -> Long (default 0), doc "The amount of time in nanoseconds that the statement ran."; ExecuteStatementInput.WaitTimeSeconds / DescribeStatementRequest.WaitTimeSeconds -> WaitTimeSeconds integer @range{min:1,max:30}; ExecuteStatementOutput.Status -> StatementStatusString and HasResultSet -> BoxedBoolean, both un-defaulted (omittable).

## Steps to Reproduce
1. redshift: CreateCluster a single-node cluster (NodeType from DescribeOrderableClusterOptions, DBName devdb, MasterUsername adminuser) and wait until DescribeClusters reports ClusterStatus=available.
2. redshift-data ExecuteStatement (ClusterIdentifier=<cluster>, Database=devdb, DbUser=adminuser): `CREATE TABLE seed (n INT)`, then `INSERT INTO seed VALUES (0),(1),...,(9)`.
3. ExecuteStatement: `CREATE TABLE filler (n INT)`, then `INSERT INTO filler SELECT a.n*10000 + b.n*1000 + c.n*100 + d.n*10 + e.n FROM seed a, seed b, seed c, seed d, seed e WHERE a.n*10000 + b.n*1000 + c.n*100 + d.n*10 + e.n < 80000`.
4. ExecuteStatement `SELECT count(*) FROM filler` and confirm via GetStatementResult that it is 80000.
5. ExecuteStatement `SELECT count(*) FROM filler a, filler b WHERE a.n + b.n = -1` (no WaitTimeSeconds), poll DescribeStatement until Status=FINISHED, and read `Duration`.
   Observed: Duration ~= 1.2e8 ns (0.12 s), independent of the join's size.
   Expected: a Duration reflecting the statement's actual execution of the ~6.4e9-pair join (seconds, not ~0.1 s).
6. With a statement whose execution does exceed 2 s, re-run the gated arms: ExecuteStatement with no WaitTimeSeconds must omit Status and HasResultSet; with WaitTimeSeconds=2 it must block ~>=1 s and return a non-terminal Status (SUBMITTED/PICKED/STARTED); with WaitTimeSeconds=30 on `SELECT id FROM <one-row table> ORDER BY id` it must return Status=FINISHED and HasResultSet=true, and GetStatementResult must then succeed with no intervening DescribeStatement.
