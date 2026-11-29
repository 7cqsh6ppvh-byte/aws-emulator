Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudwatch__dynamodb__lambda.lambda-ddb-throttle-triggers-cloudwatch-alarm
Issue-Key: cloudwatch__dynamodb__lambda.lambda-ddb-throttle-triggers-cloudwatch-alarm|run#11|AssertionError|assert total_throttled > 0, (
Issue-Commit: 351d2c907a2c3341531f1f53ecd485ad66a3a01f

# cloudwatch__dynamodb__lambda: a 1-WCU DynamoDB table never throttles a 240-write burst, so no ProvisionedThroughputExceededException (and no ThrottledRequests datapoint) is ever produced

> _Note: this issue was identified against the code base at commit `351d2c907a2c3341531f1f53ecd485ad66a3a01f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutItem

## Description
Cause 1 of 1: sustained writes past a provisioned table's write capacity are never throttled.

AWS:      Smithy (com.amazonaws.dynamodb#DynamoDB_20120810): PutItem declares ProvisionedThroughputExceededException (errorKind client, httpError 400), documented "The request was denied due to request throttling", whose `message` member is documented "You exceeded your maximum allowed provisioned throughput." and which may carry ThrottlingReasons. A table created with ProvisionedThroughput ReadCapacityUnits=1 / WriteCapacityUnits=1 serves roughly 1 KB of writes per second plus whatever burst allowance it has accrued, so a burst of 240 single-item PutItem calls of ~1 KB each (3 Lambda invocations x 80 items), issued back-to-back with the SDK's retries disabled, draws at least one ProvisionedThroughputExceededException. AWS then publishes that minute in the AWS/DynamoDB ThrottledRequests metric (Statistic Sum, Dimensions TableName=<table>, Operation=PutItem), which is what the check's pre-created alarm (EvaluationPeriods 1, Period 60, Threshold 0, GreaterThanThreshold, TreatMissingData notBreaching) evaluates to ALARM. The item count, the table name and the request ids are per-run values; the requirement is that writes beyond the configured and accrued capacity are refused with that error code.

Emulator: every one of the 240 PutItem calls is answered 200 — the handler counts ProvisionedThroughputExceededException itself (botocore Config(retries={"max_attempts": 0}), so no retry can mask a refusal) and reports throttled=0 across all three invocations, so the check fails at its first assertion with total_throttled=0. Capacity is effectively unlimited for a 1/1 provisioned table.

Why:      a client cannot exercise or regression-test its back-pressure path at all: retry-with-backoff code, batch splitters and consumed-capacity-driven autoscaling logic never see the refusal they exist for, so an application that silently loses or stalls writes against real DynamoDB passes here. Every monitoring behaviour layered on the throttle (the ThrottledRequests datapoint, the alarm's transition to ALARM and its StateUpdate history item) is unreachable and stays ungraded in this check.

Fix:      the write-throughput metering (token-bucket / burst accounting) in the DynamoDB state consulted by the PutItem handler — a provisioned table must meter writes against its ProvisionedThroughput and refuse with ProvisionedThroughputExceededException once the steady rate and the accrued burst are spent — plus emission of the AWS/DynamoDB ThrottledRequests datapoint for the throttled minute.

RELATED, NOT COVERING: open issue 20261129T110836Z-dynamodb-8-net-new-causes-index-creation-never.md touches the same throughput-metering state from the opposite side (its Cause 2: the FIRST large write on a fresh 1-WCU table is always refused as throttled). It is filed under service `dynamodb`, carries none of this check's ids, and describes the inverse symptom, so it does not cover this cause; a fix that only restores burst capacity would make this one worse.

Traces:   cloudwatch__dynamodb__lambda.lambda-ddb-throttle-triggers-cloudwatch-alarm.

## Evidence
Failing check (verdict mismatch) cloudwatch__dynamodb__lambda.lambda-ddb-throttle-triggers-cloudwatch-alarm:

  File "check_cloudwatch__dynamodb__lambda_lambda_ddb_throttle_triggers_cloudwatch_alarm.py", line 79, in run
    assert total_throttled > 0, (
  AssertionError: expected at least one ProvisionedThroughputExceededException from the burst; actual total_throttled=0

Expected (AWS): at least one of the 240 PutItem calls refused HTTP 400 with Error.Code ProvisionedThroughputExceededException; then a positive AWS/DynamoDB ThrottledRequests Sum for dimensions TableName=<table>,Operation=PutItem, the alarm moving to StateValue ALARM, and a DescribeAlarmHistory StateUpdate item mentioning ALARM.
Actual (emulator): 3 x 80 PutItem calls all answered 200; the in-function counter reports {"throttled": 0, "succeeded": 80} per invocation, so total_throttled=0 and the metric/alarm steps are never reached.

## Steps to Reproduce
1. Build and boot the emulator from this checkout.
2. dynamodb CreateTable with a single S partition key `pk` and ProvisionedThroughput {ReadCapacityUnits: 1, WriteCapacityUnits: 1}; wait for TableStatus ACTIVE.
3. Create a Lambda execution role trusting lambda.amazonaws.com with dynamodb:PutItem on *, plus the usual logs grants.
4. Create a python3.12 function whose handler builds a dynamodb client with botocore Config(retries={"max_attempts": 0}) and, for i in range(80), calls PutItem(TableName=<table>, Item={"pk": {"S": "item-%d-%s" % (i, context.aws_request_id)}, "val": {"S": "x"}}), counting ClientErrors whose Error.Code is ProvisionedThroughputExceededException and returning {"throttled": n, "succeeded": m}.
5. Invoke the function three times with {"count": 80} and sum the returned `throttled` values. Against AWS the sum is > 0; against the emulator it is 0.
6. (Blocked by 5) PutMetricAlarm on AWS/DynamoDB ThrottledRequests (Sum, Period 60, EvaluationPeriods 1, Threshold 0, GreaterThanThreshold, TreatMissingData notBreaching, Dimensions TableName/Operation=PutItem) before the burst, then poll GetMetricStatistics for a positive Sum and DescribeAlarms for StateValue ALARM and a DescribeAlarmHistory StateUpdate item naming ALARM.
7. Or replay the check id in trace_ids.
