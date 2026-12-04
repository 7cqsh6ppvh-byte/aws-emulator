Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudwatchomni__logs__observabilityadmin.log-group-the-integration-role-does-not-grant-is-not-forwarded
Issue-Key: cloudwatchomni__logs__observabilityadmin.log-group-the-integration-role-does-not-grant-is-not-forwarded|run#19|TimeoutError|raise TimeoutError("forwarding to start: the run budget ended first; not graded")
Issue-Commit: 50a43c49022f24834b8ce7dbfa4651be8e1bafe2

# cloudwatchomni__logs__observabilityadmin: dataset-integration forwarding never starts, so the role-scoped negative-delivery check never reaches a verdict

> _Note: this issue was identified against the code base at commit `50a43c49022f24834b8ce7dbfa4651be8e1bafe2`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutLogEvents

## Description
Cause 1 of 1: a log line written to a log group an active observabilityadmin dataset integration is allowed to forward never becomes queryable in the CloudWatch Omni default dataset, so the check that must distinguish a granted log group from a withheld one burns its entire 300 s arrival budget on the warm-up line and ends with no verdict.
AWS: recorded behavior only — the model binds no member for this cross-service hop (Smithy: observabilityadmin CreateDatasetIntegration takes RoleArn and makes the account's single dataset integration; logs PutLogEvents accepts the events; cloudwatchomni StartTelemetryQuery/GetTelemetryQueryResults read the default dataset). The recording shows that a short while after CreateDatasetIntegration, a line written with PutLogEvents to a log group the integration's execution role grants logs:IntegrateWithDataset on becomes readable from the default dataset: SELECT `@logGroupName`, `@message` FROM default WHERE <bounded window> AND `@logGroupName` = '<granted group>' AND `@message` LIKE '<marker> %' returns one row per forwarded event, while a line written to a log group the role does not grant never appears.
Emulator: no line ever appears. The warm-up loop writes a line and queries for it every 3 s until the budget is spent; the query always answers status Complete with rows=[], so the check is cut off with TimeoutError('forwarding to start: the run budget ended first; not graded') and neither the positive nor the negative delivery assertion is ever evaluated. The emulator forwards no log event from CloudWatch Logs into the Omni dataset at all (services/service-com-amazonaws-cloudwatchomni-cloudwatchomnifrontend/src/state/telemetry_query.rs states in its own doc that nothing ingests a telemetry record and this emulator forwards none from another service), and the query plane itself returns no rows (see the sibling issue filed in this sweep for cloudwatchomni GetTelemetryQueryResults).
Why: a client that wires log ingestion into the Omni default dataset through a dataset integration sees its integration accepted and its PutLogEvents accepted, but can never read a single forwarded event back; the role scoping that is supposed to keep a non-granted log group OUT of the dataset is also untestable, so an authorization regression there would be invisible. Any pipeline that polls the dataset for arrival hangs until its own timeout.
Fix: the dataset-integration ingest path — the forwarding that an active observabilityadmin dataset integration must perform from CloudWatch Logs into the cloudwatchomni default dataset, and the datastore the query scan reads (cloudwatchomni state/telemetry_query.rs, which currently holds an always-empty datastore), with the integration's execution-role grant deciding which log groups are forwarded. The related ARN defect of the integration resource itself is already open as 20261129T073933Z-cloudwatchomni-logs-observabilityadmin-observabilityadmin-createdatasetintegration-mints-a-random-per-call-arn.md and does not cover this ingest gap.
Traces: cloudwatchomni__logs__observabilityadmin.log-group-the-integration-role-does-not-grant-is-not-forwarded.

## Evidence
Replay output: cloudwatchomni__logs__observabilityadmin.log-group-the-integration-role-does-not-grant-is-not-forwarded — TimeoutError: forwarding to start: the run budget ended first; not graded (raised at check line 186, inside the warm-up loop that repeats PutLogEvents to the GRANTED log group every 3 s and queries the default dataset for it).
Expected: after CreateDatasetIntegration(RoleArn=<role granting logs:IntegrateWithDataset on the granted group>), a warm-up line written with PutLogEvents to that group becomes queryable within the arrival budget — rows_of(granted, 'warm-up') returns at least one row — after which the check compares a granted line (expected exactly [{'@logGroupName': <granted>, '@message': 'event granted-line'}]) against a withheld line (expected []).
Actual: every poll of GetTelemetryQueryResults for the warm-up line answers status 'Complete' with rows=[], for the whole 300 s cap, so the check is killed by the run budget with no verdict on either delivery.

## Steps to Reproduce
1. oa.list_dataset_integrations() -> empty.
2. Create an IAM role whose policy grants logs:IntegrateWithDataset on log group A only, and oa.create_dataset_integration(RoleArn=<that role>).
3. logs.create_log_group(A); logs.create_log_stream(A, 'app'); same for log group B (not granted).
4. cwo.start_telemetry_query_session(...) -> sessionId.
5. Loop: logs.put_log_events(logGroupName=A, logStreamName='app', logEvents=[{timestamp: now_ms, message: 'warm-up 1'}]), then StartTelemetryQuery "SELECT `@logGroupName`, `@message` FROM default WHERE <bounded window> AND `@logGroupName` = 'A' AND `@message` LIKE 'warm-up %'" and poll GetTelemetryQueryResults.
6. Observed: the query settles Complete with rows=[] on every iteration until the 300 s budget is exhausted; AWS returns the forwarded line, after which a line put to B must stay absent from the dataset.
