Issue-Source: trace-sweep-divergence
Issue-Trace: fis-catalog-list-actions
Issue-Step: task#1
Issue-Severity: LOW
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: fis-catalog-list-actions
Issue-Shape-Id: com.amazonaws.fis#FaultInjectionSimulator
Issue-Key: fis|ListActions|2xx->2xx|$.actions[arn="arn:aws:fis:us-west-2:000000000000:action/aws:fis:inject-api-internal-error"].description
Issue-Key: fis|ListActions|2xx->2xx|$.actions[arn="arn:aws:fis:us-west-2:000000000000:action/aws:fis:inject-api-throttle-error"].description
Issue-Key: fis|ListActions|2xx->2xx|$.actions[arn="arn:aws:fis:us-west-2:000000000000:action/aws:fis:inject-api-unavailable-error"].description
Issue-Key: fis|ListActions|2xx->2xx|$.actions[arn="arn:aws:fis:us-west-2:000000000000:action/aws:fis:wait"].description
Issue-Key: fis|ListActions|2xx->2xx|$.actions[arn="arn:aws:fis:us-west-2:000000000000:action/aws:kinesis:stream-expired-iterator-exception"].description
Issue-Key: fis|ListActions|2xx->2xx|$.actions[arn="arn:aws:fis:us-west-2:000000000000:action/aws:kinesis:stream-provisioned-throughput-exception"].description
Issue-Key: fis|ListActions|2xx->2xx|$.actions[arn="arn:aws:fis:us-west-2:000000000000:action/aws:lambda:invocation-add-delay"].description
Issue-Key: fis|ListActions|2xx->2xx|$.actions[arn="arn:aws:fis:us-west-2:000000000000:action/aws:lambda:invocation-error"].description
Issue-Key: fis|ListActions|2xx->2xx|$.actions[arn="arn:aws:fis:us-west-2:000000000000:action/aws:lambda:invocation-http-integration-response"].description
Issue-Key: fis|ListActions|2xx->2xx|$.actions[arn="arn:aws:fis:us-west-2:000000000000:action/aws:memorydb:multi-region-cluster-pause-replication"].description
Issue-Key: fis|ListActions|2xx->2xx|$.actions[arn="arn:aws:fis:us-west-2:000000000000:action/aws:network:disrupt-connectivity"].description
Issue-Key: fis|ListActions|2xx->2xx|$.actions[arn="arn:aws:fis:us-west-2:000000000000:action/aws:network:disrupt-vpc-endpoint"].description
Issue-Key: fis|ListActions|2xx->2xx|$.actions[arn="arn:aws:fis:us-west-2:000000000000:action/aws:network:route-table-disrupt-cross-region-connectivity"].description
Issue-Key: fis|ListActions|2xx->2xx|$.actions[arn="arn:aws:fis:us-west-2:000000000000:action/aws:network:transit-gateway-disrupt-cross-region-connectivity"].description
Issue-Key: fis|ListActions|2xx->2xx|$.actions[arn="arn:aws:fis:us-west-2:000000000000:action/aws:rds:failover-db-cluster"].description
Issue-Key: fis|ListActions|2xx->2xx|$.actions[arn="arn:aws:fis:us-west-2:000000000000:action/aws:s3:bucket-pause-replication"].description
Issue-Commit: 6aa747a6324eaf01fc1d38d8379da81029c44300

# fis: ListActions action-catalog descriptions are paraphrases, not the published FIS action descriptions

> _Note: this issue was identified against the code base at commit `6aa747a6324eaf01fc1d38d8379da81029c44300`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListActions

## Description
Cause 1 of 1: the built-in FIS action catalog the emulator serves from carries re-worded `description` strings for at least 16 published actions, so `ListActions` (and `GetAction`, which reads the same table) reports text that is not the text AWS publishes for those actions.

AWS: `ListActions` (Smithy: ListActions, GET /actions, 200, output `actions: ActionSummaryList`) reports one `ActionSummary` per built-in FIS action; `ActionSummary.description` targets `ActionDescription` (@length 0..512, pattern ^[\s\S]+$) and is documented as "The description for the action." An action is service-owned data — no API creates, updates or deletes one — so each action's id, arn, targets and description are fixed, service-published values, identical on every call and in every account. The model constrains the field's shape but not its content, so the required content is recorded behavior only: the recorded AWS response is the authority for each action's description text. The recording shows, for example, `aws:fis:wait` described as "Wait for the specified duration. Stop condition monitoring will continue during this time.", `aws:fis:inject-api-internal-error` as "Cause an AWS service to return internal error responses for specific callers and operations.", `aws:fis:inject-api-throttle-error` as "Cause an AWS service to return throttled responses for specific callers and operations.", `aws:fis:inject-api-unavailable-error` as "Cause an AWS service to return unavailable error responses for specific callers and operations.", `aws:kinesis:stream-expired-iterator-exception` as "Returns expired iterator exception responses for requests for the targeted Kinesis Data Streams." and `aws:kinesis:stream-provisioned-throughput-exception` as "Returns provisioned throughput exception responses for requests for the targeted Kinesis Data Streams." These strings are entirely fixed text — the description of a built-in action has no variable part taken from the request or from state (the request carries only `maxResults`/`nextToken`), so no value in them is environment- or run-specific.

Emulator: the step returns the correct status (200), the correct action set, the correct arns and the correct page shape, but `$.actions[...].description` carries a differently-worded summary for each of the following 16 actions: aws:fis:inject-api-internal-error ("Injects internal errors into the API requests made with a set of IAM roles."), aws:fis:inject-api-throttle-error ("Injects throttling errors into the API requests made with a set of IAM roles."), aws:fis:inject-api-unavailable-error ("Injects unavailable errors into the API requests made with a set of IAM roles."), aws:fis:wait ("Waits for the specified duration."), aws:kinesis:stream-expired-iterator-exception ("Injects ExpiredIteratorException into the read requests of a Kinesis data stream."), aws:kinesis:stream-provisioned-throughput-exception ("Injects ProvisionedThroughputExceededException into the requests of a Kinesis data stream."), aws:lambda:invocation-add-delay, aws:lambda:invocation-error, aws:lambda:invocation-http-integration-response, aws:memorydb:multi-region-cluster-pause-replication, aws:network:disrupt-connectivity, aws:network:disrupt-vpc-endpoint, aws:network:route-table-disrupt-cross-region-connectivity, aws:network:transit-gateway-disrupt-cross-region-connectivity, aws:rds:failover-db-cluster and aws:s3:bucket-pause-replication. Every one of these is a value_mismatch on a fixed string, not a per-run or per-account value.

Why: the action catalog is reference data clients read and display. A console, a catalog browser, a docs generator or a test that pins the published description of a built-in action against the emulator reads text AWS never returns, and a diff of the emulator's catalog against the real one reports 16 spurious changes — while the actions themselves are present and correctly identified, so the problem surfaces only as wrong user-visible copy. Because `GetAction` reads the same table, a client that cross-checks the two is consistently wrong in both.

Fix: this is the service's constant catalog data, not request handling: the `description` field of the affected entries in the FIS action catalog table (`crate::state::ACTION_CATALOG` in services/service-com-amazonaws-fis-faultinjectionsimulator/src/state.rs, which both `ListActions` and `GetAction` report from) must carry each action's published description verbatim rather than a re-worded summary. The `ListActions` handler itself (services/service-com-amazonaws-fis-faultinjectionsimulator/src/ops/list_actions.rs, which only pages the catalog and maps each entry through `to_summary`) needs no change.

Traces: fis-catalog-list-actions#task#1 (ListActions, expected 200 / actual 200, 16 `$.actions[...].description` value_mismatch keys).

## Evidence
Fixture fis-catalog-list-actions, step task#1, operation ListActions, verdict mismatch, expected_status 200, actual_status 200.

Diverging JSON paths (all value_mismatch on ActionSummary.description):
- $.actions[arn=...action/aws:fis:inject-api-internal-error].description: expected 'Cause an AWS service to return internal error responses for specific callers and operations.', got 'Injects internal errors into the API requests made with a set of IAM roles.'
- $.actions[arn=...action/aws:fis:inject-api-throttle-error].description: expected 'Cause an AWS service to return throttled responses for specific callers and operations.', got 'Injects throttling errors into the API requests made with a set of IAM roles.'
- $.actions[arn=...action/aws:fis:inject-api-unavailable-error].description: expected 'Cause an AWS service to return unavailable error responses for specific callers and operations.', got 'Injects unavailable errors into the API requests made with a set of IAM roles.'
- $.actions[arn=...action/aws:fis:wait].description: expected 'Wait for the specified duration. Stop condition monitoring will continue during this time.', got 'Waits for the specified duration.'
- $.actions[arn=...action/aws:kinesis:stream-expired-iterator-exception].description: expected 'Returns expired iterator exception responses for requests for the targeted Kinesis Data Streams.', got 'Injects ExpiredIteratorException into the read requests of a Kinesis data stream.'
- $.actions[arn=...action/aws:kinesis:stream-provisioned-throughput-exception].description: expected 'Returns provisioned throughput exception responses for requests for the targeted Kinesis Data Streams.', got 'Injects ProvisionedThroughputExceededException into the requests of a Kinesis data stream.'
- plus the same value_mismatch on .description for: aws:lambda:invocation-add-delay, aws:lambda:invocation-error, aws:lambda:invocation-http-integration-response, aws:memorydb:multi-region-cluster-pause-replication, aws:network:disrupt-connectivity, aws:network:disrupt-vpc-endpoint, aws:network:route-table-disrupt-cross-region-connectivity, aws:network:transit-gateway-disrupt-cross-region-connectivity, aws:rds:failover-db-cluster, aws:s3:bucket-pause-replication (16 keys total).

Status, action set, arns and pagination all matched; only the description text diverged. Smithy reference: ListActions -> ListActionsResponse.actions : ActionSummaryList; ActionSummary.description -> ActionDescription (@length 0..512, pattern ^[\s\S]+$).

Not covered by the open fis issues: '20261127T221209Z-fis-safetylever-responses-omit-the-accountid-field.md' (SafetyLever accountId) and '20261127T111958Z-fis-scheduler-an-enabled-one-time-eventbridge-scheduler.md' (Scheduler -> FIS universal target) concern different operations.

## Steps to Reproduce
1. Boot the emulator from this checkout.
2. Replay fixture fis-catalog-list-actions, step task#1 — or call FIS ListActions directly: GET /actions (no query parameters), SigV4-signed for us-west-2.
3. Inspect the returned `actions` list and compare each entry's `description` with the published description of that built-in action (e.g. the entry whose arn ends in `action/aws:fis:wait`).
4. Observe 200 with the correct 16+ actions and arns, but a re-worded `description` on each of the 16 actions listed in the evidence — e.g. `aws:fis:wait` reports 'Waits for the specified duration.' instead of 'Wait for the specified duration. Stop condition monitoring will continue during this time.'
5. GET /actions/aws:fis:wait (GetAction) to confirm the same table backs both operations and reports the same wrong text.
