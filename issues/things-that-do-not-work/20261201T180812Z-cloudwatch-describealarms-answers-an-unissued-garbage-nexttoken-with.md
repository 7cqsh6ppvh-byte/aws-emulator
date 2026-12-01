Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudwatch.describe-alarms-invalid-next-token-is-ignored cloudwatch.describe-alarms-state-filter-and-invalid-next-token-ignored cloudwatch.op-contract-describeAlarms-dup
Issue-Shape-Id: com.amazonaws.cloudwatch#GraniteServiceVersion20100801
Issue-Key: cloudwatch.describe-alarms-invalid-next-token-is-ignored|run#10|AssertionError|assert token_names == baseline_names, (
Issue-Key: cloudwatch.describe-alarms-state-filter-and-invalid-next-token-ignored|run#18|AssertionError|assert names_token == {alarm_ok, alarm_in_alarm}, (
Issue-Key: cloudwatch.op-contract-describeAlarms-dup|run#18|AssertionError|assert names_token == {alarm_ok, alarm_in_alarm}, (
Issue-Commit: 5d4b3a14b960c26075ed90523acb3a9d71637d6d

# cloudwatch: DescribeAlarms answers an unissued/garbage NextToken with an empty page instead of serving the first page, silently losing every matching alarm

> _Note: this issue was identified against the code base at commit `5d4b3a14b960c26075ed90523acb3a9d71637d6d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeAlarms

## Description
One net-new root cause, grounded in the three failing checks the suite lists under `### cloudwatch` that are marked neither ALREADY FILED nor OWNED. Open issues that mention DescribeAlarms (20261109T223435Z-cloudformation-cloudwatch-alarms-a-stack-reports-create-complete.md, 20261111T030649Z-cloudformation-cloudwatch-lambda-logs-sq-...md, 20261114T080626Z-cloudformation-cloudwatch-2-net-new-causes-a-cfn.md) are all about CloudFormation-created alarms being invisible and do NOT carry these checks' replay keys, so they do not cover this; no open NextToken issue exists for cloudwatch.

Cause 1 of 1: a NextToken value this read never minted is resolved to a position PAST THE END of the selection, so the call answers 200 with an empty alarm list instead of the first page.
AWS: Smithy (DescribeAlarms): input member `NextToken` — "The token returned by a previous call to indicate that there is more data available"; output members `MetricAlarms`/`CompositeAlarms`/`LogAlarms` + `NextToken`; the operation's ONE modeled error is `InvalidNextToken` (client, HTTP 400, awsQueryError code `InvalidNextToken`); paginated inputToken=NextToken, outputToken=NextToken, pageSize=MaxRecords. Recorded behavior for an unparseable/garbage token: AWS does NOT refuse it with InvalidNextToken and does NOT treat it as a consumed cursor — the request is answered as if no token had been sent, i.e. HTTP 200 carrying the FIRST page of the selection as narrowed by the request's own selectors (`AlarmNames`, `AlarmNamePrefix`, `StateValue`, `MaxRecords`). So a request naming N existing alarms in `AlarmNames` plus a garbage `NextToken` returns those N alarms, exactly as the same request without the token does.
Emulator: the same request returns HTTP 200 with `MetricAlarms` EMPTY (the checks compare the token call's alarm-name set against the no-token baseline and get `set()` versus a baseline holding the alarms the check just created with PutMetricAlarm). The handler does this deliberately: `services/service-com-amazonaws-cloudwatch-graniteserviceversion20100801/src/ops/describe_alarms.rs:252` computes `crate::state::ResumedAt::of(input.next_token.as_deref())` and its comment states that "a value it can read no cursor out of names a position this read cannot locate, which is answered at the END of the selection"; `ResumedAt::page_of` (used at describe_alarms.rs:442-443, and on the Children/ParentsOfAlarmName path at :295-296) then yields the empty page with no NextToken. Neither AWS behavior is produced: no InvalidNextToken refusal, and not the first page either.
Why: a client that replays a request with a stale, truncated, logged or hand-edited token gets a successful 200 that says "this account has no alarms matching your filter". There is no error to catch and nothing to retry on, so the caller concludes the alarms do not exist — a monitoring dashboard renders empty, a reconciler recreates alarms that already exist, or an automated check reports "no alarms configured" while the alarms are present. A refusal would be recoverable; a silently empty page is not.
Fix: the DescribeAlarms handler's page-cursor decoding — the `ResumedAt::of` path used by `ops/describe_alarms.rs` must resolve a token this listing never issued to the FIRST page (the no-token behavior), not to a past-the-end position; the filtering/paging pass must then serve that page scoped by the request's selectors. The same decode rule governs the relationship (Children/ParentsOfAlarmName) path in the same handler, and any other alarm listing that shares `crate::state::ResumedAt`.
Traces: cloudwatch.describe-alarms-invalid-next-token-is-ignored, cloudwatch.describe-alarms-state-filter-and-invalid-next-token-ignored, cloudwatch.op-contract-describeAlarms-dup.

## Evidence
Suite: service token `cloudwatch` 706/732 (96%), 26 failed; 23 of those are OWNED/ALREADY FILED, the three below are not.

Expected (AWS): DescribeAlarms with a NextToken the service never minted is answered as though no token were sent — HTTP 200 whose MetricAlarms holds the first page of the selection named by the request's selectors (here: every alarm listed in AlarmNames, within MaxRecords).
Actual (mismatch, HTTP 200): MetricAlarms is empty.

1. cloudwatch.describe-alarms-invalid-next-token-is-ignored — after PutMetricAlarm creates one alarm, `describe_alarms(AlarmNames=[alarm], MaxRecords=5)` returns that alarm; the identical call plus `NextToken="not-a-real-token-xyz-123"` returns none:
   AssertionError: expected the garbage NextToken to be ignored and the same first page returned, got set() vs baseline {'<created-alarm-name>'}
2. cloudwatch.describe-alarms-state-filter-and-invalid-next-token-ignored — StateValue filtering passes; `describe_alarms(AlarmNames=[ok_alarm, alarm_alarm], NextToken="garbage-not-a-real-token")` then returns nothing:
   AssertionError: expected the garbage NextToken to be ignored and both alarms returned, got set()
3. cloudwatch.op-contract-describeAlarms-dup — same shape, same result: got set().

The alarm names, namespaces and the literal token strings above are per-run values that fill the template; the requirement is the SHAPE of the answer: status 200, no error code, and MetricAlarms carrying the request's selection rather than an empty list. No error is expected here, so the emulator must not emit InvalidNextToken either.

## Steps to Reproduce
1. cloudwatch PutMetricAlarm two alarms in a fresh minted namespace (Statistic=Average, Period=60, EvaluationPeriods=1, Threshold=1.0, ComparisonOperator=GreaterThanThreshold, ActionsEnabled=false), e.g. ALARM_OK and ALARM_FIRING.
2. Baseline: cloudwatch DescribeAlarms with AlarmNames=[ALARM_OK, ALARM_FIRING] (optionally MaxRecords=5) — note the AlarmNames returned.
3. Repeat the identical call adding NextToken="garbage-not-a-real-token" (any value the service never minted).
4. Observed: HTTP 200 with MetricAlarms=[] (and no NextToken). Expected: the same page as step 2.
5. Re-replay checks cloudwatch.describe-alarms-invalid-next-token-is-ignored, cloudwatch.describe-alarms-state-filter-and-invalid-next-token-ignored and cloudwatch.op-contract-describeAlarms-dup.
