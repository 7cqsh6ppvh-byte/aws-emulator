Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudwatch.describe-alarms-invalid-next-token-is-ignored cloudwatch.describe-alarms-state-filter-and-invalid-next-token-ignored cloudwatch.op-contract-describeAlarms-dup
Issue-Shape-Id: com.amazonaws.cloudwatch#GraniteServiceVersion20100801
Issue-Key: cloudwatch.describe-alarms-invalid-next-token-is-ignored|run#10|AssertionError|assert token_names == baseline_names, (
Issue-Key: cloudwatch.describe-alarms-state-filter-and-invalid-next-token-ignored|run#18|AssertionError|assert names_token == {alarm_ok, alarm_in_alarm}, (
Issue-Key: cloudwatch.op-contract-describeAlarms-dup|run#18|AssertionError|assert names_token == {alarm_ok, alarm_in_alarm}, (
Issue-Commit: b99741aca46d012455e5bb97a30211cc2a10a209

# cloudwatch: DescribeAlarms answers an unissued/garbage NextToken with an EMPTY page instead of the first page, silently losing every matching alarm

> _Note: this issue was identified against the code base at commit `b99741aca46d012455e5bb97a30211cc2a10a209`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeAlarms

## Description
Cause 1 of 1: DescribeAlarms called with a NextToken this service never issued answers HTTP 200 with an EMPTY MetricAlarms list instead of serving the first page of the request's result set. Failing checks: cloudwatch.describe-alarms-invalid-next-token-is-ignored, cloudwatch.describe-alarms-state-filter-and-invalid-next-token-ignored, cloudwatch.op-contract-describeAlarms-dup.

NOTE ON PRIOR FILINGS: this exact behavior was filed twice before and both were marked fixed — 20261127T025942Z-cloudwatch-describealarms-with-an-unparseable-nexttoken-returns-an.md and 20261201T180812Z-cloudwatch-describealarms-answers-an-unissued-garbage-nexttoken-with.md. The call is NOT refused (it answers 200), so this is not a refusal regression; the fix simply did not change the served page, which is still empty. A resolved issue does not cover a still-failing check, so it is re-filed here with the three current replay keys.

AWS: Smithy (services/service-com-amazonaws-cloudwatch-graniteserviceversion20100801) binds DescribeAlarms to input member NextToken (target NextToken, no length or pattern constraint) and models exactly one error, InvalidNextToken (errorKind client, httpError 400, awsQueryError code InvalidNextToken), with pagination inputToken=NextToken / outputToken=NextToken / pageSize=MaxRecords. The model therefore permits only two outcomes for a token value: it is honoured as a cursor, or the request is refused 400 InvalidNextToken. Recorded behavior only for the specific case of an uninterpretable token: real CloudWatch neither refuses it nor empties the page — it answers HTTP 200 and returns the first page of the result set the other filters (AlarmNames, AlarmNamePrefix, StateValue, MaxRecords) select, i.e. the token is treated as absent. The three recordings show this: with AlarmNames scoped to the alarms the check created, the no-token call and the garbage-token call return the SAME set of alarms.

Emulator: the garbage-token call returns 200 with MetricAlarms == [] while the identical call without the token returns the alarms. Replay output: 'expected the garbage NextToken to be ignored and the same first page returned, got set() vs baseline {'<alarm-name>'}' and, on the two-alarm variants, 'expected the garbage NextToken to be ignored and both alarms returned, got set()'. The StateValue=ALARM and StateValue=OK filtering assertions that precede the token assertion in two of the three checks PASS, so the defect is isolated to how an undecodable NextToken is handled: the emulator decodes it into a position past the end of the result set rather than falling back to the start (or refusing it).

Why: a client that replays a stale, truncated, URL-mangled or cross-request NextToken — the normal outcome of a resumed or retried paginator, a cursor persisted across a process restart, or a token copied between filter sets — is told, with a 200 and no error, that NO alarms match. There is no signal to distinguish 'no alarms exist' from 'your cursor was not understood'. Alarm inventory tooling, drift detectors and dashboards that paginate DescribeAlarms silently report an empty estate and can delete or re-create alarms they believe are absent. A 400 InvalidNextToken would at least be detectable; a hollow 200 is not.

Fix: the DescribeAlarms handler's pagination/cursor decoding and the page-slicing it feeds. A NextToken the service cannot decode as one of its own cursors must not resolve to an out-of-range offset: it must either be treated as absent (serve the first page the remaining filters select, which is what the recordings show) or be refused with the modeled InvalidNextToken 400 — never answered 200 with an empty page. The same decode path must be shared by the filtered (StateValue/AlarmNames) and unfiltered forms, since all three checks exercise it through different filter combinations.

Traces: cloudwatch.describe-alarms-invalid-next-token-is-ignored (token 'not-a-real-token-xyz-123', AlarmNames=[one created alarm], MaxRecords=5); cloudwatch.describe-alarms-state-filter-and-invalid-next-token-ignored and cloudwatch.op-contract-describeAlarms-dup (token 'garbage-not-a-real-token', AlarmNames=[two created alarms] after SetAlarmState OK/ALARM).

## Evidence
Expected (real AWS), per the recordings: two calls that differ ONLY by an uninterpretable NextToken return the same first page.
  describe_alarms(AlarmNames=[A], MaxRecords=5)                                   -> 200, MetricAlarms names == {A}
  describe_alarms(AlarmNames=[A], MaxRecords=5, NextToken='not-a-real-token-xyz-123') -> 200, MetricAlarms names == {A}
  describe_alarms(AlarmNames=[A_ok, A_alarm], NextToken='garbage-not-a-real-token')   -> 200, MetricAlarms names == {A_ok, A_alarm}
If AWS instead refuses such a token, the only modeled refusal is HTTP 400 with error code InvalidNextToken (fixed text: the error code 'InvalidNextToken' and the 400 status; no variable parts). What the emulator does is neither of those two permitted outcomes.

Actual (emulator): HTTP 200 with an empty MetricAlarms list.
  File "check_cloudwatch_describe_alarms_invalid_next_token_is_ignored.py", line 48, in run
    assert token_names == baseline_names, (
  AssertionError: expected the garbage NextToken to be ignored and the same first page returned, got set() vs baseline {'sim2real-behav-cwprobe-alarm-d1e07db5999f'}

  File "check_cloudwatch_describe_alarms_state_filter_and_invalid_next_token_ignored.py", line 47, in run
    assert names_token == {alarm_ok, alarm_in_alarm}, (
  AssertionError: expected the garbage NextToken to be ignored and both alarms returned, got set()

  File "check_cloudwatch_op_contract_describeAlarms_dup.py", line 45, in run
    assert names_token == {alarm_ok, alarm_in_alarm}, (
  AssertionError: expected the garbage NextToken to be ignored and both alarms returned, got set()

Controls that PASSED in the same replays, so the alarms exist and the non-token filters work: PutMetricAlarm succeeded for every alarm; the no-token DescribeAlarms returned exactly the created alarm(s); SetAlarmState to OK and to ALARM succeeded; describe_alarms(AlarmNames=[A_ok, A_alarm], StateValue='ALARM') returned exactly {A_alarm} with StateValue 'ALARM' and StateValue='OK' returned exactly {A_ok}. Only the call carrying the undecodable NextToken empties. (The alarm name 'sim2real-behav-cwprobe-alarm-d1e07db5999f' above is this run's generated value filling the template, not a requirement.)

## Steps to Reproduce
1. cloudwatch.PutMetricAlarm(AlarmName=<A>, Namespace=<unique ns>, MetricName='CPUUtilization', Statistic='Average', Period=60, EvaluationPeriods=1, Threshold=80.0, ComparisonOperator='GreaterThanThreshold', ActionsEnabled=False).
2. Baseline: cloudwatch.DescribeAlarms(AlarmNames=[<A>], MaxRecords=5). Observe 200 and MetricAlarms containing <A>.
3. Repeat the identical call with NextToken='not-a-real-token-xyz-123' — a value this service never issued.
4. Observe HTTP 200 with MetricAlarms == [] instead of the same first page (or, failing that, a 400 InvalidNextToken).
5. Two-alarm variant: create <A_ok> and <A_alarm> in one namespace, SetAlarmState(<A_ok>, 'OK') and SetAlarmState(<A_alarm>, 'ALARM'). Confirm DescribeAlarms(AlarmNames=[<A_ok>,<A_alarm>], StateValue='ALARM') -> {<A_alarm>} and StateValue='OK' -> {<A_ok>} (both pass today).
6. Call DescribeAlarms(AlarmNames=[<A_ok>,<A_alarm>], NextToken='garbage-not-a-real-token'). Observe 200 with an empty MetricAlarms list instead of both alarms.

Replay: run_behavioral_suite and re-run checks cloudwatch.describe-alarms-invalid-next-token-is-ignored, cloudwatch.describe-alarms-state-filter-and-invalid-next-token-ignored, cloudwatch.op-contract-describeAlarms-dup.
