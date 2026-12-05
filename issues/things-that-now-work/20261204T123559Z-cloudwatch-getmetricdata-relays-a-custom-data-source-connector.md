Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudwatch.get-metric-data-lambda-source-error-reports-internal-error-series
Issue-Shape-Id: com.amazonaws.cloudwatch#GraniteServiceVersion20100801
Issue-Key: cloudwatch.get-metric-data-lambda-source-error-reports-internal-error-series|run#33|AssertionError|assert messages == sorted([
Issue-Commit: d9ae1d961e990c81b555c1d20a368ca565fc6900

# cloudwatch: GetMetricData relays a custom data-source connector's Error object but omits CloudWatch's own 'Lambda' note on the translated StatusCode

> _Note: this issue was identified against the code base at commit `d9ae1d961e990c81b555c1d20a368ca565fc6900`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetMetricData

## Description
One net-new root cause, grounded in one failing behavioral check.

Cause 1 of 1: when a CloudWatch custom (Lambda-backed) data-source connector answers a GetMetricData query with the documented Error object instead of data, the emulator produces the right StatusCode and an empty series but attaches only the connector's own message, dropping the second message CloudWatch itself adds to explain the status it translated the connector error into. Failing check: cloudwatch.get-metric-data-lambda-source-error-reports-internal-error-series.

  AWS: Smithy (services/service-com-amazonaws-cloudwatch-graniteserviceversion20100801): GetMetricData answers MetricDataResult{Id, Label, Timestamps, Values, StatusCode, Messages:list<MessageData{Code, Value}>}; StatusCode is the enum [Complete, InternalError, PartialData, Forbidden] and 'InternalError' is documented as "indicates that an error occurred"; MessageData.Code is "The error code or status code associated with the message" and MessageData.Value is "The message text", and Messages is "A list of messages with additional information about the data returned". The model does not enumerate the individual messages, so the message set itself is recorded behavior only (refs: CloudWatch_MultiDataSources-Connect-Custom / CloudWatch_MultiDataSources-Custom-Use). The recording requires: a connector returning {"Error": {"Code": <code>, "Value": <text>}} for a query yields a MetricDataResult with StatusCode 'InternalError' for any code that is not one of CloudWatch's own status names, empty Timestamps/Values, and TWO Messages in unspecified order — the connector's own {Code: <the code the function returned>, Value: <the text the function returned>}, relayed verbatim, PLUS CloudWatch's own note {Code: 'Lambda', Value: "The Lambda function returned StatusCode '<status>'"}. In that note 'Lambda' and "The Lambda function returned StatusCode '" ... "'" are fixed text; the only variable part is the StatusCode CloudWatch translated the connector error into, quoted in single quotes (here 'InternalError'). A sibling query on the same connector in the same request is unaffected and returns its complete series (that leg passed).
  Emulator: the result carries exactly ONE message — the connector's own Error object, e.g. [{'Code': 'UpstreamStoreUnreachable', 'Value': 'store <token> did not answer'}]. The 'Lambda' note is never appended. StatusCode ('InternalError'), the empty Timestamps/Values, and the healthy sibling series were all correct, so this is solely a missing message. Because the assertion on the error leg fails first, the Forbidden leg of the same scenario (a connector error with Code 'Forbidden' surfacing as StatusCode 'Forbidden') is never graded in this run and may hide the same gap.
  Why: a client that reads MetricDataResult.Messages to tell WHY a series came back empty cannot distinguish a connector-reported fault from CloudWatch's own translation of it: the Code 'Lambda' entry is the only part of the response that attributes the InternalError status to the data-source function rather than to CloudWatch. Dashboards, metric-math pipelines and alarm-diagnosis tooling that key off that entry (or that count the messages) see one message where AWS serves two, and report the wrong cause — silently, since the HTTP status and StatusCode are both correct.
  Fix: the cloudwatch GetMetricData handler's custom data-source (Lambda connector) result projection — where a connector's returned Error object is mapped onto StatusCode plus Messages. It must append CloudWatch's own MessageData{Code: 'Lambda', Value: "The Lambda function returned StatusCode '<translated status>'"} alongside the relayed connector Error, for every connector error it translates (both the InternalError and the Forbidden translations).
  Related but NOT covering: open issue 20261204T062417Z-cloudwatch-lambda-getmetricdata-over-a-lambda-data-source.md concerns the same connector path but a different cause (off-grid points not dropped, and the missing 'One or more data points were dropped ...' alignment message) and carries only cloudwatch__lambda.lambda-data-source-without-datasource-principal-permission-rejected as its replay key, so this message gap is filed here.
  Traces: cloudwatch.get-metric-data-lambda-source-error-reports-internal-error-series.

## Evidence
Check cloudwatch.get-metric-data-lambda-source-error-reports-internal-error-series, verdict [mismatch], at check line 233:
  AssertionError: failed series messages were [{'Code': 'UpstreamStoreUnreachable', 'Value': 'store tcf982f5094bc did not answer'}]

Expected (sorted (Code, Value) pairs for the 'broken' query's MetricDataResult.Messages):
  [(<the code the connector returned>, <the text the connector returned>),
   ('Lambda', "The Lambda function returned StatusCode 'InternalError'")]
Actual: only the first pair.

What already matched and is NOT part of this defect: broken['StatusCode'] == 'InternalError'; broken['Timestamps'] == [] and broken['Values'] == []; the sibling 'healthy' query on the same connector in the same request returned StatusCode 'Complete' with one aligned point per period.

Per-run values in the quoted message — the connector function name, the run token ('tcf982f5094bc'), the fault code chosen by the check ('UpstreamStoreUnreachable') and the connector's sentence ('store <token> did not answer') — are inputs the check supplies and the function echoes; they are not part of the requirement. The requirement is that a SECOND message exists whose Code is the fixed string 'Lambda' and whose Value is the fixed sentence "The Lambda function returned StatusCode '<status>'" with the translated StatusCode as its only variable part.

## Steps to Reproduce
1. Create an IAM role assumable by lambda.amazonaws.com, then create a python3.12 Lambda function whose handler reads event['GetMetricDataRequest'] and, for a first Argument other than 'series', returns {"Error": {"Code": <that first argument>, "Value": "store " + <second argument> + " did not answer"}}; for 'series' it returns a normal MetricDataResults list with one aligned point per period.
2. Wait for the function to reach State 'Active', then lambda.add_permission(Action='lambda:InvokeFunction', Principal='lambda.datasource.cloudwatch.amazonaws.com', SourceAccount=<account>).
3. Call cloudwatch.get_metric_data with three MetricDataQueries over the same connector, Period=60 and a 5-period window: Id='healthy' with Expression LAMBDA("<fn>", "series", "<token>", <base>); Id='broken' with LAMBDA("<fn>", "UpstreamStoreUnreachable", "<token>", <base>); Id='denied' with LAMBDA("<fn>", "Forbidden", "<token>", <base>).
4. Inspect the result with Id='broken': StatusCode must be 'InternalError' with empty Timestamps/Values (both hold), and Messages must contain TWO entries — the connector's own {Code: 'UpstreamStoreUnreachable', Value: 'store <token> did not answer'} AND {Code: 'Lambda', Value: "The Lambda function returned StatusCode 'InternalError'"}. Observe only the first entry.
5. Also inspect Id='denied': StatusCode 'Forbidden' with the connector's {Code: 'Forbidden', Value: 'store <token> did not answer'} relayed; this leg is unreached once step 4 fails and should be re-checked with the fix.
6. Re-replay cloudwatch.get-metric-data-lambda-source-error-reports-internal-error-series to confirm.
