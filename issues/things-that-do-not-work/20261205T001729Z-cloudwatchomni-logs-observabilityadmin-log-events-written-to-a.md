Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudwatchomni__logs__observabilityadmin.log-events-forwarded-by-the-dataset-integration-query-back-exactly
Issue-Key: cloudwatchomni__logs__observabilityadmin.log-events-forwarded-by-the-dataset-integration-query-back-exactly|run#24|TimeoutError|raise TimeoutError("forwarding to start: the run budget ended first; not graded")
Issue-Commit: a0a7e2dd596164d8ae7ff65f2ea4fa8a45b55b08

# cloudwatchomni__logs__observabilityadmin: log events written to a log group an active dataset integration forwards never become queryable in the Omni default dataset, so the exact-readback check never reaches a verdict

> _Note: this issue was identified against the code base at commit `a0a7e2dd596164d8ae7ff65f2ea4fa8a45b55b08`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutLogEvents

## Description
Cause 1 of 1: with an observabilityadmin dataset integration active for the account, a log line written with CloudWatch Logs PutLogEvents to a log group the integration's execution role grants logs:IntegrateWithDataset on never becomes readable from the cloudwatchomni `default` dataset. The check that must read written events back EXACTLY (`@timestamp`, `@logGroupName`, `@logStream`, `@message`, plus a GROUP BY count) burns its whole 300 s arrival budget polling for a warm-up line and is cut off before any readback assertion runs.

AWS: recorded behavior only for the cross-service forwarding hop — no modeled member binds it. The modeled surface around it is: observabilityadmin CreateDatasetIntegration (POST /CreateDatasetIntegration, 201; input RoleArn required, ResourceArn @length 1..1011 with the ARN pattern; output Arn/RoleArn/CreatedAt/UpdatedAt all required; errors AccessDeniedException 400, ConflictException 409, InternalServerException 500, TooManyRequestsException 429, ValidationException 400) and GetDatasetIntegration (POST /GetDatasetIntegration, 200; ResourceNotFoundException 404); CloudWatch Logs PutLogEvents accepts the events; cloudwatchomni StartTelemetryQuery / GetTelemetryQueryResults read the dataset. The recording shows that a short while after CreateDatasetIntegration succeeds, a line put to a granted log group becomes queryable from the default dataset: a SELECT over `default` with a bounded `@timestamp` window filtered on `@logGroupName`/`@logStream` returns one row per forwarded event, with `@message` byte-identical to what was written and `@timestamp` rendered as `YYYY-MM-DDTHH:MM:SS.mmm` from the event's epoch-millisecond timestamp (fixed text is the format itself; the date, time and millisecond part are values taken from the submitted event). An aggregate over the same window returns the per-stream count as a string.

Emulator: no forwarded line ever appears. Each iteration of the warm-up loop puts one event and runs the query; GetTelemetryQueryResults settles `status: "Complete"` with `rows: []` every time, for the full 300 s cap, so the check dies with `TimeoutError: forwarding to start: the run budget ended first; not graded` (check line 176) and the exact-readback comparison, the `@timestamp` text, and the GROUP BY aggregate are never evaluated. CreateDatasetIntegration/GetDatasetIntegration answer and PutLogEvents is accepted, so the gap is purely in the ingest/forwarding path and in the dataset the query scan reads.

Why: a client that routes CloudWatch Logs into the Omni `default` dataset via a dataset integration gets a 201 for the integration and a success for every PutLogEvents, yet can never read a single forwarded event back. Pipelines that poll the dataset for arrival hang until their own timeout instead of returning the written events, and nothing about field fidelity (message text, millisecond-precision `@timestamp`, log-group/stream attribution, aggregates) is observable at all.

Fix: the dataset-integration ingest path — the forwarding an active observabilityadmin dataset integration must perform from CloudWatch Logs into the cloudwatchomni `default` dataset, together with the datastore the telemetry-query scan reads (the cloudwatchomni telemetry-query state, which currently holds an always-empty datastore) and the projection of the `@timestamp`/`@logGroupName`/`@logStream`/`@message` columns for a forwarded log event.

Related open issues that do NOT cover this one: 20261204T134230Z-cloudwatchomni-logs-observabilityadmin-dataset-integration-forwarding-never-starts.md carries only the role-scoped negative-delivery check's replay key (`log-group-the-integration-role-does-not-grant-is-not-forwarded`) and is about the withheld-vs-granted distinction; this check is the exact-readback/aggregate path and its replay key is not on that issue. 20261204T200507Z-cloudwatchomni-telemetry-query-runs-report-no-result-rows.md and 20261204T134230Z-cloudwatchomni-a-completed-telemetry-query-answers-no-rows.md concern the cloudwatchomni query plane in isolation, not the cross-service forwarding that must populate the dataset.

Traces: cloudwatchomni__logs__observabilityadmin.log-events-forwarded-by-the-dataset-integration-query-back-exactly.

## Evidence
Replay output: [error] cloudwatchomni__logs__observabilityadmin.log-events-forwarded-by-the-dataset-integration-query-back-exactly — `TimeoutError: forwarding to start: the run budget ended first; not graded`, raised at check line 176 inside the warm-up loop that repeats PutLogEvents to the granted log group every 3 s and queries the default dataset for it.

Expected (AWS, per the recording): after oa.create_dataset_integration(RoleArn=<role granting logs:IntegrateWithDataset on the log group>) returns 201 with Arn = arn:aws:observabilityadmin:<region>:<account>:dataset-integration/default and RoleArn echoed, a warm-up line put to that group becomes queryable within the arrival budget (the SELECT over `default` filtered on `@logGroupName`/`@logStream` = 'warm-up' returns >= 1 row). The check then puts three events with distinct millisecond parts and expects the ordered query to return exactly one row per event: [{'@timestamp': <YYYY-MM-DDTHH:MM:SS.mmm of the event's timestamp>, '@logGroupName': <group>, '@logStream': 'orders', '@message': <the exact message written>} x3], and the GROUP BY query to return exactly [{'stream': 'orders', 'n': '3'}] (the count serialized as a string).

Actual (emulator): every GetTelemetryQueryResults poll for the warm-up line answers status 'Complete' with rows=[], repeatedly for the whole 300 s cap, so forwarding is never observed and the exact-readback and aggregate assertions are never reached. No HTTP error and no error code is returned by any call — every operation answers 2xx; the divergence is the permanently empty dataset.

## Steps to Reproduce
1. oa.list_dataset_integrations() -> DatasetIntegrationSummaries == [].
2. Create an IAM role trusted by logs.amazonaws.com whose inline policy allows logs:IntegrateWithDataset on log group G and cloudwatch:PutRecords on *.
3. oa.create_dataset_integration(RoleArn=<that role ARN>) -> 201; assert Arn == arn:aws:observabilityadmin:<region>:<account>:dataset-integration/default and RoleArn echoed; oa.get_dataset_integration(Arn=<that ARN>) reads the same pair back.
4. logs.create_log_group(logGroupName=G); logs.create_log_stream(G, 'warm-up'); logs.create_log_stream(G, 'orders').
5. cwo.start_telemetry_query_session(sessionName=...) -> sessionId.
6. Loop every 3 s: logs.put_log_events(logGroupName=G, logStreamName='warm-up', logEvents=[{timestamp: now_ms, message: 'warm-up <n>'}]), then cwo.start_telemetry_query(sessionId, "SELECT `@message` FROM default WHERE `@timestamp` BETWEEN to_timestamp(<start>) AND to_timestamp(<end>) AND `@logGroupName` = 'G' AND `@logStream` = 'warm-up'") and poll cwo.get_telemetry_query_results(queryId).
7. Observed: each query settles status 'Complete' with rows=[] forever; after 300 s the check aborts with TimeoutError('forwarding to start: ...'). On AWS the warm-up line appears, and the subsequent three 'order=...' events put to stream 'orders' read back in `@timestamp` order with their exact messages and millisecond-precision timestamps, and the GROUP BY query returns [{'stream': 'orders', 'n': '3'}].
