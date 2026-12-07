Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudwatch__lambda.lambda-data-source-without-datasource-principal-permission-rejected
Issue-Key: cloudwatch__lambda.lambda-data-source-without-datasource-principal-permission-rejected|run#20|AssertionError|assert got == expected, f"granted connector: expected {expected!r}, got {got!r}"
Issue-Commit: 1050cb17ad4f9cab5baedb2b1742b1bae7a74b1e

# cloudwatch__lambda: GetMetricData over a Lambda data-source connector returns the function's off-grid data points and omits the "data points were dropped" message

> _Note: this issue was identified against the code base at commit `1050cb17ad4f9cab5baedb2b1742b1bae7a74b1e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetMetricData

## Description
One cause, grounded in a failing behavioral check.

Cause 1 of 1: a Lambda-backed metric data source's returned time series is not aligned to the request, and no alignment message is attached.
  AWS: Smithy (cloudwatch): GetMetricData answers MetricDataResult{Id, Label, Timestamps:list, Values:list, StatusCode, Messages:list<MessageData{Code, Value}>}, and Values' own documentation states "The number of values always matches the number of timestamps". Recorded behavior: for a metric served by a Lambda data-source connector, CloudWatch returns only the data points that fall on the request's own grid — StartTime + n * Period inside the requested range — and, when the function returned any point that is not on that grid, the result carries exactly one message with Code "Lambda" and Value "One or more data points were dropped from the time series returned by the Lambda function as not aligned with request range and period" (fixed text; it names no value of the request). StatusCode stays "Complete".
  Emulator: every point the function returned is passed through, including the one placed off the request grid (a timestamp halfway between two grid points, with its own value), so Timestamps/Values are one element longer than the grid, and Messages is empty.
  Why: a dashboard, metric-math expression or alarm over a Lambda-backed data source reads data points at timestamps CloudWatch never serves, and never sees the warning that points were dropped — so period-aligned maths and alarm evaluation diverge from AWS, in silence.
  Fix: the cloudwatch GetMetricData handler's Lambda data-source result projection — drop the points not aligned with the request range and period, and attach the Lambda alignment message when any were dropped.
  Traces: cloudwatch__lambda.lambda-data-source-without-datasource-principal-permission-rejected (its granted-connector leg; the withheld-connector Forbidden leg is not reached).

## Evidence
cloudwatch__lambda.lambda-data-source-without-datasource-principal-permission-rejected, check line 190:
AssertionError: granted connector: expected [('series-<id>', 'Complete', [t0, t0+300, t0+600], [2.5, 5.0, 7.5], [('Lambda', 'One or more data points were dropped from the time series returned by the Lambda function as not aligned with request range and period')])], got [('series-<id>', 'Complete', [t0, t0+150, t0+300, t0+600], [2.5, -1.0, 5.0, 7.5], [])].
The series label, the concrete epoch seconds and the values are per-run; the requirement is the grid (three points at Period=300 from StartTime), the dropping of the off-grid point, and the single ('Lambda', <the sentence above>) message.

## Steps to Reproduce
1. Create a Lambda function that serves a CloudWatch custom data-source (connector) query and returns a series containing the three points on the request grid PLUS one point halfway between the first two; grant CloudWatch's data-source principal lambda:InvokeFunction on it.
2. Call cloudwatch.get_metric_data for that connector with Period=300 and StartTime/EndTime spanning exactly three periods.
3. Expect one MetricDataResult with StatusCode 'Complete', three Timestamps/Values on the request grid, and one Messages entry {Code: 'Lambda', Value: 'One or more data points were dropped from the time series returned by the Lambda function as not aligned with request range and period'}; observe four Timestamps/Values (the off-grid point included) and an empty Messages list.
