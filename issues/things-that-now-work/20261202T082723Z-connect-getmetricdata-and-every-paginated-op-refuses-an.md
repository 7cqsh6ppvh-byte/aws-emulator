Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: connect.metric-data-unissued-next-token-rejected
Issue-Shape-Id: com.amazonaws.connect#AmazonConnectService
Issue-Key: connect.metric-data-unissued-next-token-rejected|run#18|AssertionError|assert got == _TOKEN_REFUSAL, f"{label} answered a forged NextToken with {got!r}"
Issue-Commit: a6f00b4409533ab726a6a8d38d04d537b85552cf

# connect GetMetricData (and every paginated op) refuses an unissued NextToken with InvalidRequestException "NextToken is not a token this service issued" instead of AWS's InvalidParameterException "Invalid NextToken. The value of NextToken in the request must be the value of the NextToken returned in the response from the previous request."

> _Note: this issue was identified against the code base at commit `a6f00b4409533ab726a6a8d38d04d537b85552cf`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetMetricData

## Description
Cause 1 of 1: a NextToken the service never issued is refused under the wrong modelled error shape and in the emulator's own sentence rather than Amazon Connect's.

AWS: Smithy: GetMetricData (POST /metrics/historical/{InstanceId}) is @paginated with inputToken/outputToken NextToken and pageSize MaxResults; its modelled client errors are InvalidParameterException (httpError 400), InvalidRequestException (httpError 400) and ResourceNotFoundException (404). GetCurrentMetricData (POST /metrics/current/{InstanceId}) has exactly the same paginated config and the same error set. The model does not state which of the two 400 shapes carries a bad page token, so the refusal is recorded behavior only: a request repeating an otherwise-valid GetMetricData/GetCurrentMetricData body with a NextToken this service never issued is refused HTTP 400 with error code InvalidParameterException and Message "Invalid NextToken. The value of NextToken in the request must be the value of the NextToken returned in the response from the previous request." That whole sentence is fixed text — AWS quotes neither the rejected token nor the member's value back — so it is the entire requirement; there is no variable part to fill from the request or from state.

Emulator: answers the same request 400 but with error code InvalidRequestException and Message "NextToken is not a token this service issued" — a sentence the emulator authors for itself. It is the crate-wide spelling: services/service-com-amazonaws-connect-amazonconnectservice/src/state/refusals.rs defines NEXT_TOKEN_NOT_ISSUED_MESSAGE and next_token_not_issued() -> InvalidRequestException, documented as "the sentence this service states for a page token it cannot resume a scan from, which every paginated operation of this service answers for that one cause". So every paginated operation in this crate — not only GetMetricData — diverges in both class and wording for this cause; the behavioural check pins it on GetMetricData, which is the first of the two metric readers it exercises (it never reached its GetCurrentMetricData leg).

Why: a client that distinguishes a stale/forged page cursor (InvalidParameterException, retry the page from scratch) from a structurally bad request (InvalidRequestException, fix the request) routes this refusal into the wrong branch; paginator wrappers and tests that match on the AWS code or on the documented sentence do not recognise it, and a caller is given no hint that the value it must send is the NextToken from the previous response.

Fix: the shared page-token refusal in this crate's refusals module (the next_token_not_issued constructor and its message constant) plus the paginated handlers that raise it — it must raise the operation's modelled InvalidParameterException carrying AWS's invalid-NextToken sentence verbatim, so the single spelling stays single while matching AWS.

Traces: behavioural check connect.metric-data-unissued-next-token-rejected (failing assertion: "GetMetricData answered a forged NextToken with ('InvalidRequestException', 'NextToken is not a token this service issued')").

Related but NOT covering this: the open issue 20261202T043653Z-connect-getmetricdata-refusal-paths-diverge-validation-order-refusal.md bundles four other GetMetricData refusal divergences (instance-ownership 404 wording, time-range sentence, missing queue in Filters, over-strict window). None of its four causes concerns NextToken, and this check is not owned by it.

## Evidence
Behavioral suite simparity-behavioral-aws-v1, check connect.metric-data-unissued-next-token-rejected [mismatch]:

  File "check_connect_metric_data_unissued_next_token_rejected.py", line 170, in run
    assert got == _TOKEN_REFUSAL, f"{label} answered a forged NextToken with {got!r}"
  AssertionError: GetMetricData answered a forged NextToken with ('InvalidRequestException', 'NextToken is not a token this service issued')

Expected (the check's _TOKEN_REFUSAL, recorded from AWS):
  code    = "InvalidParameterException"
  Message = "Invalid NextToken. The value of NextToken in the request must be the value of the NextToken returned in the response from the previous request."   (fixed text in full; no variable part)
Actual:
  code    = "InvalidRequestException"
  Message = "NextToken is not a token this service issued"
HTTP status agrees (400); the error code and the message diverge.

The calls before and after the forged-token call (the same GetMetricData body without NextToken) succeeded and returned MetricResults == [] with no NextToken, so only the token-refusal leg diverges.

Corroborating code in the checkout: services/service-com-amazonaws-connect-amazonconnectservice/src/state/refusals.rs line 342 (`pub const NEXT_TOKEN_NOT_ISSUED_MESSAGE: &str = "NextToken is not a token this service issued";`) and lines 353-359 (`pub fn next_token_not_issued() -> InvalidRequestException`), whose own doc comment says it is what "every paginated operation of this service answers for that one cause".

Smithy (services/service-com-amazonaws-connect-amazonconnectservice/smithy-model/com-amazonaws-connect-amazonconnectservice.json): GetMetricData errors = InternalServiceException(500), InvalidParameterException(400), InvalidRequestException(400), ResourceNotFoundException(404), ThrottlingException(429); paginated {inputToken: NextToken, outputToken: NextToken, pageSize: MaxResults}. GetCurrentMetricData: identical error set and paginated config.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the behavioral check connect.metric-data-unissued-next-token-rejected.
2. CreateInstance (CONNECT_MANAGED) and wait for InstanceStatus ACTIVE; CreateHoursOfOperation and CreateQueue inside it.
3. Call GetMetricData with InstanceId=<instance>, a valid 1-hour window ending on a 5-minute mark, Filters={Queues:[<queueId>],Channels:["VOICE"]}, Groupings=["QUEUE"], HistoricalMetrics=[{Name:CONTACTS_HANDLED,Unit:COUNT,Statistic:SUM}], MaxResults=1 — it answers 200 with MetricResults [] and no NextToken.
4. Repeat the same call adding NextToken="sim2real-never-issued-page-token" (any value the emulator never issued).
5. Observe HTTP 400 with code InvalidRequestException and Message "NextToken is not a token this service issued", where AWS answers HTTP 400 with code InvalidParameterException and Message "Invalid NextToken. The value of NextToken in the request must be the value of the NextToken returned in the response from the previous request.".
6. The same divergence is reachable on GetCurrentMetricData (POST /metrics/current/{InstanceId}) and on the crate's other paginated operations, since they all raise the one shared refusal; re-replay the check after the fix — both of its legs (GetMetricData and GetCurrentMetricData) must pass.
