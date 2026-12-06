Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cognito-idp.op-contract-update-provisioned-limit cognito-idp.provisioned-limit-large-numeric-value-precision-preserved cognito-idp.provisioned-limit-numeric-precision-preserved cognito-idp.provisioned-limit-numeric-value-precision-round-trip cognito-idp.provisioned-limit-update-concurrent-modification-conflict cognito-idp.provisioned-limit-update-reflected cognito-idp.update-provisioned-limit-concurrent-writes-conflict cognito-idp.update-provisioned-limit-exceeds-quota-rejected cognito-idp.update-provisioned-limit-excessive-value-rejected
Issue-Shape-Id: com.amazonaws.cognitoidentityprovider#AWSCognitoIdentityProviderService
Issue-Key: cognito-idp.op-contract-update-provisioned-limit|_error#8|AssertionError|raise AssertionError(
Issue-Key: cognito-idp.provisioned-limit-large-numeric-value-precision-preserved|_error#9|AssertionError|raise AssertionError(f"expected UpdateProvisionedLimit to be rejected, but it succeeded: {result!r}")
Issue-Key: cognito-idp.provisioned-limit-numeric-precision-preserved|run#8|AssertionError|raise AssertionError(
Issue-Key: cognito-idp.provisioned-limit-numeric-value-precision-round-trip|run#7|AssertionError|raise AssertionError(
Issue-Key: cognito-idp.provisioned-limit-update-concurrent-modification-conflict|run#12|AssertionError|raise AssertionError(
Issue-Key: cognito-idp.provisioned-limit-update-reflected|run#10|AssertionError|raise AssertionError(
Issue-Key: cognito-idp.update-provisioned-limit-concurrent-writes-conflict|run#17|AssertionError|raise AssertionError(f"re-requesting the provisioned {free_value} was accepted, not refused as unchanged")
Issue-Key: cognito-idp.update-provisioned-limit-exceeds-quota-rejected|_error#15|AssertionError|raise AssertionError(f"expected UpdateProvisionedLimit to be rejected, but it succeeded: {result!r}")
Issue-Key: cognito-idp.update-provisioned-limit-excessive-value-rejected|_error#13|AssertionError|raise AssertionError(
Issue-Commit: f8c7c318c41cf85a1aa2007e4e6322a2f5be539e

# cognito-idp UpdateProvisionedLimit is over-permissive: the same-value no-op refusal and the Service Quotas ceiling refusal are both gone (2 causes)

> _Note: this issue was identified against the code base at commit `f8c7c318c41cf85a1aa2007e4e6322a2f5be539e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateProvisionedLimit

## Description
2 net-new root causes in the cognito-idp service crate, both on UpdateProvisionedLimit, grounded in the 9 failing behavioral checks the replay report lists under `### cognito-idp` and marks neither ALREADY FILED nor OWNED. Both are cognito-idp, so they are bundled; a fixer must close BOTH causes before submitting. The two causes are opposite ends of the same accept/refuse gate: neither refusal AWS makes on this operation is made any more, so UpdateProvisionedLimit now answers 200 to every request.

Cause 1 of 2: UpdateProvisionedLimit accepts a RequestedLimitValue equal to the value already provisioned for the category, where AWS refuses it as a redundant no-op.
AWS: Smithy (services/service-com-amazonaws-cognitoidentityprovider-awscognitoidentityproviderservice/smithy-model/com-amazonaws-cognitoidentityprovider-awscognitoidentityproviderservice.json) UpdateProvisionedLimit input {LimitDefinition: LimitDefinitionType required, RequestedLimitValue: IntegerType required default 0}, output {Limit: LimitType required}; LimitType members LimitDefinition / ProvisionedLimitValue / FreeLimitValue are ALL required; modeled errors InvalidParameterException(400), NotAuthorizedException(403), ResourceNotFoundException(404), ServiceQuotaExceededException(400), TooManyRequestsException(429), InternalErrorException(500). The model does not state the no-op rule, so for the rule itself this is recorded behavior only, and all 9 recordings agree on it: an API_CATEGORY limit that was never explicitly provisioned accepts the value it currently reports ONCE (that first write is what provisions it, and every recording performs it as a precondition, tolerating the refusal below); a SECOND write of that same value is refused HTTP 400 with Error.Code InvalidParameterException and Error.Message 'Requested value is the same as the current provisioned limit'. That whole sentence is FIXED text: it names no category, no value and no limit, so it must be reproduced verbatim, and it is the state comparison (RequestedLimitValue == the provisioned value) and not any particular integer that selects it. The recordings also show the comparison runs BEFORE the ceiling check, so it fires on every account whatever its Service Quotas headroom.
Emulator: answers HTTP 200 with a fully populated Limit echoing the definition sent, e.g. {'LimitDefinition': {'LimitClass': 'API_CATEGORY', 'Attributes': {'Category': 'UserCreation'}}, 'ProvisionedLimitValue': 50, 'FreeLimitValue': 50} — the no-op condition is not evaluated at all, so the InvalidParameterException is unreachable for any category and any value.
Why: a client relying on AWS's behavior uses this refusal to tell a converged limit from a changed one. A reconciler or console 'apply' that re-sends the rate already in force expects the idempotency refusal and treats it as 'already at the desired value'; against the emulator every such pass reports a successful mutation, so change-detection, audit trails and 'nothing to do' short-circuits all record writes that never happened. It also hides the operation's own ordering guarantee: a caller can no longer distinguish 'this value is already in force' (InvalidParameterException) from a genuine re-provisioning.
Fix: the accept/refuse gate in the UpdateProvisionedLimit handler of the cognito-idp service crate and the account-level provisioned-limit state it compares against — the gate must distinguish 'never explicitly provisioned, stored value is just the category's free-tier default' (accept once) from 'already provisioned at exactly this value' (refuse InvalidParameterException with AWS's fixed sentence), and must be decided against the same value GetProvisionedLimit publishes. History to respect, none of it covering this: fixed issue 20261119T040922Z-cognito-idp-updateprovisionedlimit-accepts-a-requestedlimitvalue-equal-to.md filed this exact cause and its fix no longer holds; fixed issue 20261129T221101Z-cognito-idp-updateprovisionedlimit-no-longer-refuses-re-applying.md reports the gate removed; fixed issue 20261204T113640Z-cognito-idp-updateprovisionedlimit-refuses-re-applying-the-limit.md asked for the gate to be NARROWED so it cannot refuse the FIRST explicit write, and the fix that closed it appears to have removed the condition outright instead — the narrowing it asked for is what Cause 1 needs, not a re-added blanket gate. Open issue 20261204T151650Z-cognito-idp-custom-auth-trigger-gate-and-provisioned.md (Cause 3) and open issues 20261204T010732Z / 20261203T231632Z concern the write being refused outright and the READ path's missing ProvisionedLimitValue member; neither asserts the no-op refusal and none of their keys replay these checks.
Traces (check ids): cognito-idp.op-contract-update-provisioned-limit, cognito-idp.provisioned-limit-large-numeric-value-precision-preserved, cognito-idp.provisioned-limit-numeric-precision-preserved, cognito-idp.provisioned-limit-numeric-value-precision-round-trip, cognito-idp.provisioned-limit-update-concurrent-modification-conflict, cognito-idp.provisioned-limit-update-reflected, cognito-idp.update-provisioned-limit-concurrent-writes-conflict.

Cause 2 of 2: UpdateProvisionedLimit enforces no Service Quotas ceiling — a RequestedLimitValue far above any account's approved maximum is answered 200, and the response reports the OLD value rather than refusing.
AWS: Smithy models ServiceQuotaExceededException (errorKind client, httpError 400) on this operation, documented as 'The request exceeded your account's service quota. To increase your limit, use ... or submit a Service Quotas increase request.' Recorded behavior for the message: a RequestedLimitValue above the account's ceiling is refused HTTP 400 Error.Code ServiceQuotaExceededException with Error.Message 'Requested value <RequestedLimitValue> exceeds Service Quota ceiling of <ceiling>' — the fixed text is 'Requested value ' ... ' exceeds Service Quota ceiling of ' ...; <RequestedLimitValue> is the integer taken from the request and <ceiling> is the account's Service Quotas value for that category taken from state (no read on this API returns it). With no quota increase on file the ceiling equals the category's free-tier rate, so even FreeLimitValue + 1 is refused this way. The refusal must leave no effect: an independent GetProvisionedLimit must still report the value that was in force.
Emulator: answers HTTP 200 to RequestedLimitValue = 2000000000 and returns {'LimitDefinition': {'LimitClass': 'API_CATEGORY', 'Attributes': {'Category': 'UserCreation'}}, 'ProvisionedLimitValue': 50, 'FreeLimitValue': 50} — i.e. it neither refuses the request nor applies it: the requested value is silently discarded and the previously provisioned value is echoed back as if it had been set. ServiceQuotaExceededException is never raised for any value.
Why: a client relying on AWS's behavior cannot learn that its requested rate exceeds the account's quota — the one condition this error exists to report. A caller that asks for a rate above its ceiling is told the write succeeded and is handed a Limit whose ProvisionedLimitValue is NOT what it asked for, so capacity planning, IaC convergence loops and retry-after-quota-increase logic all conclude the rate is provisioned when it is not; a 'success' whose echoed value silently contradicts the request is worse than the refusal, because nothing in the response signals the divergence. It also collapses the operation's two distinct 400 classes (over-ceiling vs. no-op) into no error at all.
Fix: range validation in the UpdateProvisionedLimit handler of the cognito-idp service crate — the requested value must be compared against the account's Service Quotas ceiling for the category in the service's provisioned-limit state (defaulting to the category's free-tier rate when no increase is recorded), refused with ServiceQuotaExceededException and AWS's message template, and the stored value left untouched; a value the handler does accept must be the value it stores and echoes. Still unverified behind these two causes and to be closed with them: a RequestedLimitValue BELOW FreeLimitValue must be refused InvalidParameterException (asserted by cognito-idp.provisioned-limit-large-numeric-value-precision-preserved, which never reaches that leg today), and an unknown API_CATEGORY Attributes.Category must still answer InvalidParameterException.
Traces (check ids): cognito-idp.update-provisioned-limit-exceeds-quota-rejected, cognito-idp.update-provisioned-limit-excessive-value-rejected.

## Evidence
Behavioral suite replay (simparity-behavioral-aws-v1) against the emulator built from this checkout: 1081/1268 passed (85.3%), 152 mismatched, 35 errored. Service pass rate cognito-idp 845/980 (86%). Of the 135 cognito-idp failures, all but the 9 below are marked OWNED by an open issue; these 9 are the cluster filed here.

Cause 1 — the same-value write is accepted (all failures raised on the second, post-provisioning write of the value the preceding GetProvisionedLimit reported):

cognito-idp.op-contract-update-provisioned-limit [mismatch]:
  AssertionError: expected UpdateProvisionedLimit to be rejected, but it SUCCEEDED and returned {'Limit': {'LimitDefinition': {'LimitClass': 'API_CATEGORY', 'Attributes': {'Category': 'UserCreation'}}, 'ProvisionedLimitValue': 50, 'FreeLimitValue': 50}, 'ResponseMetadata': {'HTTPStatusCode': 200, ...}}
  Expected: HTTP 400, Error.Code 'InvalidParameterException', Error.Message 'Requested value is the same as the current provisioned limit'.

cognito-idp.provisioned-limit-numeric-precision-preserved [mismatch]:
  AssertionError: UpdateProvisionedLimit accepted RequestedLimitValue=50 even though it already equals the current ProvisionedLimitValue -- real AWS rejects this as a no-op

cognito-idp.provisioned-limit-numeric-value-precision-round-trip [mismatch]:
  AssertionError: UpdateProvisionedLimit(RequestedLimitValue=50) succeeded when re-requesting the account's own current value -- real AWS rejects this as a redundant no-op

cognito-idp.provisioned-limit-update-concurrent-modification-conflict [mismatch]:
  AssertionError: a same-value UpdateProvisionedLimit(50) unexpectedly succeeded -- expected it to be rejected as a no-op request

cognito-idp.provisioned-limit-update-reflected [mismatch]:
  AssertionError: a same-value UpdateProvisionedLimit request on a provisioned value unexpectedly succeeded; AWS rejects it with InvalidParameterException ('same as current')

cognito-idp.update-provisioned-limit-concurrent-writes-conflict [mismatch]:
  AssertionError: re-requesting the provisioned 50 was accepted, not refused as unchanged

cognito-idp.provisioned-limit-large-numeric-value-precision-preserved [mismatch]:
  AssertionError: expected UpdateProvisionedLimit to be rejected, but it succeeded: {'Limit': {'LimitDefinition': {'LimitClass': 'API_CATEGORY', 'Attributes': {'Category': 'UserAuthentication'}}, 'ProvisionedLimitValue': 120, 'FreeLimitValue': 120}, ... 'HTTPStatusCode': 200}
  (Category UserAuthentication, so the cause is not category-specific; the integers 50 and 120 are the account's free-tier rates for UserCreation / UserAuthentication and are template fill, not part of the requirement.)

Cause 2 — the over-ceiling write is accepted, and the response reports the old value:

cognito-idp.update-provisioned-limit-exceeds-quota-rejected [mismatch], on RequestedLimitValue=2000000000:
  AssertionError: expected UpdateProvisionedLimit to be rejected, but it succeeded: {'Limit': {'LimitDefinition': {'LimitClass': 'API_CATEGORY', 'Attributes': {'Category': 'UserCreation'}}, 'ProvisionedLimitValue': 50, 'FreeLimitValue': 50}, ... 'HTTPStatusCode': 200}

cognito-idp.update-provisioned-limit-excessive-value-rejected [mismatch], on RequestedLimitValue=2000000000:
  AssertionError: expected this call to be rejected, but it SUCCEEDED and returned {'Limit': {'LimitDefinition': {'LimitClass': 'API_CATEGORY', 'Attributes': {'Category': 'UserCreation'}}, 'ProvisionedLimitValue': 50, 'FreeLimitValue': 50}, ... 'HTTPStatusCode': 200}
  Expected: HTTP 400, Error.Code 'ServiceQuotaExceededException', Error.Message starting 'Requested value 2000000000 exceeds Service Quota ceiling of ' and ending with the account's ceiling for the category; a following GetProvisionedLimit must report the value previously in force. Note the response also contradicts itself as a success: ProvisionedLimitValue comes back 50, not the 2000000000 requested.

Smithy citations used (services/service-com-amazonaws-cognitoidentityprovider-awscognitoidentityproviderservice/smithy-model/com-amazonaws-cognitoidentityprovider-awscognitoidentityproviderservice.json):
  UpdateProvisionedLimit input {LimitDefinition: LimitDefinitionType required, RequestedLimitValue: IntegerType required default 0}; output {Limit: LimitType required}; errors InvalidParameterException(400), NotAuthorizedException(403), ResourceNotFoundException(404), ServiceQuotaExceededException(400), TooManyRequestsException(429), InternalErrorException(500).
  LimitType {LimitDefinition required, ProvisionedLimitValue IntegerType required, FreeLimitValue IntegerType required} — ProvisionedLimitValue doc: 'the rate that Amazon Cognito currently enforces for your account'; FreeLimitValue doc: 'The default (free) limit value, in requests per second (RPS)'.
  LimitDefinitionType {LimitClass enum required, Attributes map required} — Attributes doc: 'specify the Category key with a value like UserAuthentication or UserCreation'.
  ServiceQuotaExceededException: errorKind client, httpError 400, member message.
  InvalidParameterException: errorKind client, httpError 400, members message + reasonCode.
GetProvisionedLimit now serves Limit.ProvisionedLimitValue (every failure above is raised past that read), so open issues 20261204T010732Z and 20261203T231632Z no longer block this cluster.

## Steps to Reproduce
0. Clone this checkout, boot the emulator built from it and replay the 9 check ids in trace_ids. All 9 must pass before this issue is submitted as fixed; a fix that closes only one of the two causes leaves the other set failing.

1. Cause 1 — the no-op refusal (no setup: the provisioned limit is an account-level singleton):
     import boto3
     idp = boto3.client('cognito-idp', endpoint_url=<emulator endpoint>)
     d = {'LimitClass': 'API_CATEGORY', 'Attributes': {'Category': 'UserCreation'}}
     cur = idp.get_provisioned_limit(LimitDefinition=d)['Limit']['ProvisionedLimitValue']
     idp.update_provisioned_limit(LimitDefinition=d, RequestedLimitValue=cur)   # 1st write: MUST be accepted (this is what provisions the value) -> 200 with Limit.ProvisionedLimitValue == cur
     idp.update_provisioned_limit(LimitDefinition=d, RequestedLimitValue=cur)   # 2nd, identical write
   Expected for the 2nd call: HTTP 400, Error.Code 'InvalidParameterException', Error.Message exactly 'Requested value is the same as the current provisioned limit' (so botocore raises idp.exceptions.InvalidParameterException).
   Observed: HTTP 200 with Limit = {LimitDefinition: d, ProvisionedLimitValue: cur, FreeLimitValue: cur}.
   Repeat with Attributes.Category = 'UserAuthentication' — the divergence is not category-specific.
   Regression guard (this is what fixed issue 20261204T113640Z asked for and must stay fixed): the FIRST explicit write of the reported value must still be ACCEPTED, so the gate has to be narrowed to 'already explicitly provisioned at this value', not re-added as blanket equality against the free-tier default.

2. Cause 2 — the Service Quotas ceiling:
     idp.update_provisioned_limit(LimitDefinition=d, RequestedLimitValue=2000000000)
   Expected: HTTP 400, Error.Code 'ServiceQuotaExceededException', Error.Message 'Requested value 2000000000 exceeds Service Quota ceiling of <the account's ceiling for this category>' — fixed text 'Requested value ' / ' exceeds Service Quota ceiling of ', the first value taken from the request, the second from the account's quota state.
   Observed: HTTP 200 with Limit.ProvisionedLimitValue = the previously provisioned value (50 in this run), i.e. neither refused nor applied.
   Then: idp.get_provisioned_limit(LimitDefinition=d) must report the value that was in force before the rejected call (effect absent).
   With no quota increase recorded, also confirm the ceiling is enforced at the boundary: RequestedLimitValue = FreeLimitValue + 1 must be refused the same way, with the ceiling in the message equal to the value currently in force.

3. Still-unexercised legs these two causes hide, which must also pass once they are fixed:
   - RequestedLimitValue = FreeLimitValue - 1 must be refused InvalidParameterException and leave the value unchanged (cognito-idp.provisioned-limit-large-numeric-value-precision-preserved).
   - Two concurrent UpdateProvisionedLimit calls for two distinct, both-non-current values must end with GetProvisionedLimit reporting one of the two requested values and nothing else (cognito-idp.provisioned-limit-update-concurrent-modification-conflict, cognito-idp.update-provisioned-limit-concurrent-writes-conflict).
   - An unknown API_CATEGORY Attributes.Category must still answer InvalidParameterException, and GetProvisionedLimit must keep returning all three required LimitType members as exact integers.

4. Re-replay the full behavioral suite and confirm the 9 check ids pass and the other cognito-idp failures (all OWNED by existing issues) are unchanged.
