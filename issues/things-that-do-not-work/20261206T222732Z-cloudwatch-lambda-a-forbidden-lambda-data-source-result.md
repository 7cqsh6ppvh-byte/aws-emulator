Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudwatch__lambda.lambda-data-source-without-datasource-principal-permission-rejected
Issue-Key: cloudwatch__lambda.lambda-data-source-without-datasource-principal-permission-rejected|run#28|AssertionError|assert denied == [(None, "Forbidden", [], [], refusal)], (
Issue-Commit: e24582bdf5eadbb2e17da9b2a6cac93db78f6f7b

# cloudwatch__lambda: a Forbidden LAMBDA() data-source result carries the query Id as Label and no access-denied message

> _Note: this issue was identified against the code base at commit `e24582bdf5eadbb2e17da9b2a6cac93db78f6f7b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetMetricData

## Description
One net-new cause, grounded in one failing behavioral check.

NOTE ON OVERLAP: open issue 20261204T062417Z-cloudwatch-lambda-getmetricdata-over-a-lambda-data-source.md was grounded in the GRANTED-connector leg of this same check (off-grid points returned, alignment message missing). That leg now passes and the check advances to its WITHHELD-connector leg, which fails on a different assertion and a different code path (the Forbidden branch). That issue does not cover this cause, and the replay report did not mark this check as owned.

Cause 1 of 1: the MetricDataResult for a LAMBDA() expression naming a function CloudWatch may not invoke is shaped wrongly — it is labelled, and it carries no refusal message.
  AWS: Smithy (cloudwatch): GetMetricData answers MetricDataResult{Id, Label, Timestamps:list, Values:list, StatusCode, Messages:list<MessageData{Code, Value}>}; StatusCode is the enum [Complete, InternalError, PartialData, Forbidden]; MessageData is documented as "A message returned by the GetMetricData API, including a code and a description", and its own documentation describes a result that "fails with a code of Forbidden and a value of" a descriptive sentence — i.e. a Forbidden result is expected to carry a MessageData. Recorded behavior: when a MetricDataQuery Expression is LAMBDA("<function>", ...) and that function's resource policy does NOT let CloudWatch's data-source principal (lambda.datasource.cloudwatch.amazonaws.com) invoke it, GetMetricData answers HTTP 200 with exactly ONE MetricDataResult in which StatusCode is "Forbidden", Timestamps is empty, Values is empty, the Label member is ABSENT (the result is unlabelled, because no series was ever served and no label was computed), and Messages holds exactly one entry {Code: "Forbidden", Value: "Access denied when getting data. Check that the Lambda function exists and it has a policy to authorize your access"}. That Value is fixed text in full: it interpolates no function name, no query id and no account.
  Emulator: StatusCode "Forbidden" and the empty Timestamps/Values are right, but the result carries a Label whose value is the Id of the requesting MetricDataQuery (the recording's query id was "q1" — the general defect is that the query's own Id is copied into Label), and Messages is returned EMPTY, with no Forbidden MessageData at all.
  Why: a client cannot tell a permission failure from an empty series. The published contract is that a Forbidden result explains itself through Messages[0].Code/Value; a consumer (dashboard, metric-math expression, alarm, or an operator script checking a connector's wiring) that reads Messages sees nothing to report, and a consumer that keys series by Label sees a result labelled with its own query id, which on AWS never happens for a refused connector — so an unlabelled-refusal branch is never taken and the access-denied condition is silently rendered as "no data".
  Fix: the cloudwatch GetMetricData handler's Lambda data-source result projection, specifically its permission-refusal branch: do not populate Label from the query Id when the connector invoke is refused, and attach the single Forbidden MessageData.
  Traces: cloudwatch__lambda.lambda-data-source-without-datasource-principal-permission-rejected (the withheld-connector leg; its granted-connector leg and its GetPolicy assertion both pass).

## Evidence
Failing check cloudwatch__lambda.lambda-data-source-without-datasource-principal-permission-rejected, check line 207:

  AssertionError: withheld connector: expected one unlabelled Forbidden series, got [('q1', 'Forbidden', [], [], [])]

The tuples are (Label, StatusCode, [Timestamps], [Values], [(Message.Code, Message.Value)]).

Expected (AWS): [(None, 'Forbidden', [], [], [('Forbidden', 'Access denied when getting data. Check that the Lambda function exists and it has a policy to authorize your access')])]
Actual (emulator): [('q1', 'Forbidden', [], [], [])]

Fixed vs variable parts: the message Value above is fixed text in its entirety — no part of it comes from the request or from state. The error code is the fixed string 'Forbidden' in both MetricDataResult.StatusCode and MessageData.Code; the HTTP status is 200 (GetMetricData itself succeeds). 'q1' is not a requirement of any kind: it is the Id the request gave its MetricDataQuery, and the divergence is that it appears in Label at all — AWS omits Label on this result whatever the Id is.

## Steps to Reproduce
1. Create a Lambda function that serves CloudWatch custom data-source (connector) GetMetricData events.
2. Do NOT call lambda:AddPermission for principal 'lambda.datasource.cloudwatch.amazonaws.com' on it (lambda:GetPolicy on it must answer 404 ResourceNotFoundException 'The resource you requested does not exist.' — that part already matches).
3. Call cloudwatch.get_metric_data with MetricDataQueries=[{Id: 'q1', Expression: 'LAMBDA("<function>", "<label>", 2.5)', Period: 300, ReturnData: true}] over any three-period window.
4. Expect exactly one MetricDataResult: StatusCode 'Forbidden', no Label member, Timestamps [] and Values [], and Messages [{Code: 'Forbidden', Value: 'Access denied when getting data. Check that the Lambda function exists and it has a policy to authorize your access'}].
5. Observe instead Label == the query's Id ('q1') and Messages == [].
