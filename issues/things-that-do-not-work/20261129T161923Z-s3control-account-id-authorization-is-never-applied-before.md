Issue-Source: trace-sweep-divergence
Issue-Trace: s3c-account-id-host-prefix-is-authorized-before-the-request
Issue-Step: task#4
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: s3c-account-id-host-prefix-is-authorized-before-the-request
Issue-Shape-Id: com.amazonaws.s3control#AWSS3ControlServiceV20180820
Issue-Key: s3control|GetAccessPoint|4xx->2xx|$.ErrorResponse
Issue-Key: s3control|GetAccessPoint|4xx->2xx|status
Issue-Key: s3control|GetAccessPoint|4xx->4xx|$.ErrorResponse.Error.AccountId
Issue-Key: s3control|GetAccessPoint|4xx->4xx|$.ErrorResponse.Error.Code
Issue-Key: s3control|GetAccessPoint|4xx->4xx|$.ErrorResponse.Error.Message
Issue-Key: s3control|GetAccessPoint|4xx->4xx|status
Issue-Key: s3control|ListAccessPoints|4xx->2xx|$.ErrorResponse
Issue-Key: s3control|ListAccessPoints|4xx->2xx|status
Issue-Commit: aa52de8489007bacfd71d450e4477d34e82cdde5

# s3control: account-id authorization is never applied before operation dispatch, so denied access-point reads succeed

> _Note: this issue was identified against the code base at commit `aa52de8489007bacfd71d450e4477d34e82cdde5`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetAccessPoint

## Description
Replaying the wire fixture s3c-account-id-host-prefix-is-authorized-before-the-request shows that the emulator performs NO authorization on the account-id dimension of an account-scoped S3 Control request. Every account-scoped s3control operation carries @endpoint(hostPrefix: "{AccountId}.") and binds AccountId as both @httpHeader("x-amz-account-id") and @hostLabel (pattern ^\d{12}$), and AWS evaluates authorization for that account id BEFORE it dispatches the operation or looks up the named resource. The emulator instead dispatches straight to its handlers, so a request AWS refuses with 403 AccessDenied is served as a normal success (or as a resource-existence error). This bundle has 3 causes; all 3 must be closed.

Cause 1 of 3 - GetAccessPoint on an existing access point is served instead of denied (fixture s3c-account-id-host-prefix-is-authorized-before-the-request, step task#4).
AWS: recorded behavior only - Smithy (com.amazonaws.s3control#AWSS3ControlServiceV20180820, restXml; GetAccessPoint GET /v20180820/accesspoint/{Name}, endpoint.hostPrefix "{AccountId}.", AccountId required @httpHeader("x-amz-account-id") + @hostLabel pattern ^\d{12}$) models no errors for this operation, so the refusal is taken from the recording: HTTP 403 with a restXml ErrorResponse whose Error element is Code=AccessDenied, Message=Access Denied and an AccountId element. Fixed text: the status 403, the code "AccessDenied" and the message "Access Denied" (exact, two words, capitalised as shown). Variable parts taken from the request: the Error/AccountId element value is the 12-digit account id the request addressed (the @hostLabel / x-amz-account-id value); RequestId and HostId are per-response values and are not requirements. The deny is decided on the account-id authorization of the request, not on the access point, so it happens whatever the access point's state.
Emulator: answered HTTP 200 with the normal GetAccessPoint success body and no ErrorResponse at all ($.ErrorResponse missing).
Why: a client that relies on S3 Control refusing a request it is not authorised to make for that account id sees the access point's configuration (bucket, alias, ARN, network origin, VPC configuration, public-access-block) instead of an AccessDenied. Any code that treats 403 as "not permitted" and 200 as "permitted" - permission probes, least-privilege tests, multi-account tooling - reaches the opposite conclusion, and the emulator leaks the configuration AWS withholds.
Fix: the s3control request pipeline - the account-id authorization step that must run in front of operation dispatch (before GetAccessPoint's handler and before any access-point lookup), plus the restXml error serializer so the 403 body carries Error/Code, Error/Message and the Error/AccountId element.
Traces: s3c-account-id-host-prefix-is-authorized-before-the-request#task#4.

Cause 2 of 3 - the same denied GetAccessPoint, but for a name that does not exist, leaks existence as 404 NoSuchAccessPoint instead of 403 AccessDenied (fixture s3c-account-id-host-prefix-is-authorized-before-the-request, step task#5).
AWS: recorded behavior only (GetAccessPoint models no errors; see the Smithy citation in Cause 1). The recording shows AWS answering HTTP 403, Error/Code=AccessDenied, Error/Message=Access Denied, Error/AccountId=<the request's 12-digit account id> for this step too - identical to Cause 1 even though the access point named in the URI is absent. That is the point of the ordering: account-id authorization is resolved first, so existence is never consulted and an unauthorised caller cannot distinguish a missing access point from a present one.
Emulator: answered HTTP 404 with Error/Code="NoSuchAccessPoint", Error/Message="The specified accesspoint does not exist" and no Error/AccountId element - i.e. it ran the access-point lookup and reported its outcome.
Why: the emulator inverts AWS's ordering and turns a uniform denial into an existence oracle: a caller AWS refuses can enumerate which access-point names exist in the account by reading 404 vs 200. Clients that branch on the error code also mis-handle the response - NoSuchAccessPoint reads as "create it" while AccessDenied reads as "fix the credentials/account id".
Fix: the same account-id authorization step must short-circuit before the access-point lookup in GetAccessPoint's handler, so the 403 AccessDenied is produced regardless of whether the named access point exists; the error serializer must emit Error/AccountId on these denials.
Traces: s3c-account-id-host-prefix-is-authorized-before-the-request#task#5.

Cause 3 of 3 - ListAccessPoints is served instead of denied (fixture s3c-account-id-host-prefix-is-authorized-before-the-request, step task#8).
AWS: recorded behavior only - Smithy: ListAccessPoints GET /v20180820/accesspoint, endpoint.hostPrefix "{AccountId}.", AccountId required @httpHeader("x-amz-account-id") + @hostLabel pattern ^\d{12}$, optional bucket/nextToken/maxResults/dataSourceId query bindings, no modeled errors. The recording shows HTTP 403 with Error/Code=AccessDenied, Error/Message=Access Denied and Error/AccountId=<the request's 12-digit account id>; the fixed/variable split is exactly as in Cause 1.
Emulator: answered HTTP 200 with a ListAccessPoints success body and no ErrorResponse.
Why: the denial applies to the whole account-scoped collection API, so a client that is not authorised for that account id receives the account's access-point inventory (names, buckets, ARNs) rather than AccessDenied. This is the same authorization gap as Causes 1-2 on a list operation, which makes it a bulk disclosure rather than a single-resource one.
Fix: the account-id authorization step in front of s3control dispatch must cover the collection operations too (ListAccessPoints and its siblings), not only the resource-addressed ones; same restXml error serializer change for the 403 body.
Traces: s3c-account-id-host-prefix-is-authorized-before-the-request#task#8.

Relation to open issues: the open s3control issues about the "{AccountId}." host prefix being unserved (e.g. 20261116T222947Z-s3control-the-account-id-host-prefix-every-operation.md and the behavioral bundles naming it) describe REACHABILITY - the host is not announced at all. This issue is the opposite situation: over the address the corpus does reach, the request IS dispatched, and the defect is that the account-id authorization decision AWS makes before dispatch is missing. 20261022T213144Z-s3control-access-points-directory-bucket-listing-job-object.md and 20261103T080052Z-s3control-s3-policy-enforcement-and-batch-operations-diverge.md cover access-point response bodies and bucket/access-point policy evaluation, not this pre-dispatch account-id denial, so neither covers these three causes. 20261029T192817Z-s3control-batch-operations-jobs-never-settle-and-refuse.md owns the five Batch Operations divergences in this replay (DescribeJob, ListJobs, UpdateJobPriority, UpdateJobStatus), which are therefore not re-filed here.

## Evidence
Wire replay of trace set simparity-wire-aws-v1 (score 94.7%, 18 mismatched steps of 341). Three unowned s3control clusters, all in fixture s3c-account-id-host-prefix-is-authorized-before-the-request:

1) step task#4, GetAccessPoint - expected 403, got 200.
   Expected body: {'ErrorResponse': {'Error': {'Code': 'AccessDenied', 'Message': 'Access Denied', 'AccountId': '<12-digit account id from the request>'}, 'RequestId': ..., 'HostId': ...}}
   Actual: $.ErrorResponse missing (got None) - a 200 GetAccessPoint success body was returned instead.

2) step task#5, GetAccessPoint (name that does not exist) - expected 403, got 404.
   $.ErrorResponse.Error.Code: expected 'AccessDenied', got 'NoSuchAccessPoint'
   $.ErrorResponse.Error.Message: expected 'Access Denied', got 'The specified accesspoint does not exist'
   $.ErrorResponse.Error.AccountId: expected the request's account id, got None (element absent)

3) step task#8, ListAccessPoints - expected 403, got 200.
   Expected body: {'ErrorResponse': {'Error': {'Code': 'AccessDenied', 'Message': 'Access Denied', 'AccountId': '<12-digit account id from the request>'}, ...}}
   Actual: $.ErrorResponse missing (got None) - a 200 ListAccessPoints success body was returned instead.

The RequestId/HostId values in the recorded bodies (e.g. 'TNP1FNCDS6D35K51', 'TNP8X0ZCNH5V66X4' and their HostId strings) and the account id literal in that one recording are per-run values and are NOT requirements; the requirements are the 403 status, the code 'AccessDenied', the message 'Access Denied', the presence of Error/AccountId carrying the account id the request addressed, and that the denial precede the access-point lookup (step task#5 proves the ordering: AWS denies a name that does not exist with the same 403 AccessDenied).

Model basis: smithy_query(operation=GetAccessPoint,ListAccessPoints) on services/service-com-amazonaws-s3control-awss3controlservicev20180820/smithy-model/com-amazonaws-s3control-awss3controlservicev20180820.json - both operations: AccountId required, @httpHeader('x-amz-account-id'), @hostLabel, pattern ^\d{12}$, endpoint.hostPrefix '{AccountId}.', errors: [] (hence 'recorded behavior only' for the AccessDenied shape).

## Steps to Reproduce
1. Clone the repo and boot the emulator (health endpoint answers, data listener accepts).
2. Replay the wire fixture s3c-account-id-host-prefix-is-authorized-before-the-request from trace set simparity-wire-aws-v1 (replay_wire_corpus()).
3. Observe step task#4: GET /v20180820/accesspoint/{Name} with the account-scoped addressing the fixture records - the emulator answers 200 with a GetAccessPoint success body; AWS answers 403 with ErrorResponse/Error Code=AccessDenied, Message=Access Denied and an AccountId element.
4. Observe step task#5: the same GET for an access-point name that does not exist - the emulator answers 404 NoSuchAccessPoint ('The specified accesspoint does not exist'); AWS answers the identical 403 AccessDenied, proving the account-id authorization is resolved before the existence lookup.
5. Observe step task#8: GET /v20180820/accesspoint (ListAccessPoints) - the emulator answers 200 with the account's access-point list; AWS answers 403 AccessDenied.
6. After the fix, all three steps must answer 403 with Error/Code=AccessDenied, Error/Message=Access Denied and Error/AccountId set to the 12-digit account id the request addressed, and task#5 must not reveal the access point's absence.
7. Re-replay the fixture/step bindings in Issue-Trace/Issue-Step and in trace_ids (task#4, task#5, task#8) to confirm all three causes are closed.
