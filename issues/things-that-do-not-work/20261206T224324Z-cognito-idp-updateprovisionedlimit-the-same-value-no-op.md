Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cognito-idp.provisioned-limit-numeric-precision-preserved
Issue-Shape-Id: com.amazonaws.cognitoidentityprovider#AWSCognitoIdentityProviderService
Issue-Key: cognito-idp.provisioned-limit-numeric-precision-preserved|run#8|AssertionError|raise AssertionError(
Issue-Commit: ce7cb6d043a6e300d0f33ef6bf77ad405eb49a5a

# cognito-idp UpdateProvisionedLimit: the same-value no-op refusal is not decided against the ProvisionedLimitValue GetProvisionedLimit publishes, so re-requesting the reported value is accepted 200

> _Note: this issue was identified against the code base at commit `ce7cb6d043a6e300d0f33ef6bf77ad405eb49a5a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateProvisionedLimit

## Description
1 net-new root cause in the cognito-idp service crate. It is the only failing behavioral check in this replay that the report marks neither ALREADY FILED nor OWNED by an open issue; every other cognito-idp, cloudformation__cognito-idp, apigateway__*, cognito-identity__* and cognito-idp__sesv2 failure in this run is OWNED. A fixer must close this ONE cause before submitting.

Cause 1 of 1: UpdateProvisionedLimit accepts a RequestedLimitValue that is equal to the ProvisionedLimitValue the service's own GetProvisionedLimit reports for the same LimitDefinition, instead of refusing it as a redundant no-op. The emulator's no-op gate is evidently keyed on internal 'this value was explicitly written in this session' bookkeeping rather than on the value the read path publishes: the eight sibling provisioned-limit checks that first perform an explicit write and then repeat it now pass, while this check — which reads the current value and immediately re-requests it, performing no explicit write of its own — is answered 200. So the refusal exists but is unreachable whenever the published ProvisionedLimitValue was not set by a preceding write in the same run.

AWS: Smithy (services/service-com-amazonaws-cognitoidentityprovider-awscognitoidentityproviderservice/smithy-model/com-amazonaws-cognitoidentityprovider-awscognitoidentityproviderservice.json) UpdateProvisionedLimit input {LimitDefinition: LimitDefinitionType required, RequestedLimitValue: IntegerType required default 0}, output {Limit: LimitType required}; modeled errors InvalidParameterException(errorKind client, httpError 400), NotAuthorizedException(403), ResourceNotFoundException(404), ServiceQuotaExceededException(client, 400), TooManyRequestsException(429), InternalErrorException(500). GetProvisionedLimit input {LimitDefinition required}, output {Limit: LimitType required}. The model does not state the no-change rule, so for the rule itself this is recorded behavior only: a RequestedLimitValue equal to the ProvisionedLimitValue currently in force for that LimitDefinition is refused with HTTP 400, Error.Code 'InvalidParameterException' and Error.Message 'Requested value is the same as the current provisioned limit'. That whole sentence is FIXED text — it interpolates no category, no LimitDefinition, no integer and no limit, so it has no variable part taken from the request or from state and must be reproduced verbatim. The condition that selects the refusal is the state comparison RequestedLimitValue == the ProvisionedLimitValue the service publishes for that definition; the particular category (API_CATEGORY / Category=UserCreation here) and the particular integer are the check's inputs filling that template, not part of the requirement. The refusal must leave no effect: an independent GetProvisionedLimit must still report the value that was in force.

Emulator: answers HTTP 200 with a success body and no error envelope. GetProvisionedLimit reports ProvisionedLimitValue equal to FreeLimitValue for the definition, the check re-requests exactly that integer, and UpdateProvisionedLimit accepts it — the replay raises 'AssertionError: UpdateProvisionedLimit accepted RequestedLimitValue=50 even though it already equals the current ProvisionedLimitValue -- real AWS rejects this as a no-op' (50 is this account's free-tier rate for the category in this run, template fill, not part of the requirement). No InvalidParameterException and no 400 is produced on this path for any category.

Why: a client relying on AWS's behavior uses this refusal as the server's authoritative 'nothing changed' signal, and it reaches it exactly the way this check does — read the limit, then apply the desired rate. Against AWS a reconciler, console 'apply' or IaC convergence loop that re-sends the rate the read just reported gets InvalidParameterException with that sentence and records a no-op; against the emulator it gets a 200 that reads as a fresh, successful mutation, so drift reporters, audit trails and change-counting short-circuits all record a write AWS says did not occur. Because the gate fires only after an explicit write in the same session, the divergence is also non-deterministic from the client's point of view: the same request on the same published value is refused or accepted depending on hidden server bookkeeping the client cannot observe through any read on this API.

Fix: the accept/refuse gate in the UpdateProvisionedLimit handler of the cognito-idp service crate and the account-level provisioned-limit state it compares against. The comparison must be made against the same ProvisionedLimitValue GetProvisionedLimit publishes for that LimitDefinition, not against a separate 'was explicitly provisioned in this process' flag, so that whenever the read reports a value, re-requesting that value is refused with InvalidParameterException and AWS's fixed sentence; the error serializer must stamp InvalidParameterException into Error.Code / $.__type and the x-amzn-errortype header, and the stored value must be left untouched. Named here and NOT covering this: fixed issue 20261205T071638Z-cognito-idp-updateprovisionedlimit-is-over-permissive-the-same.md lists this very check id in its trace ids and its Cause 1 fix no longer holds for this path (its other eight checks pass, this one does not); fixed issue 20261204T113640Z-cognito-idp-updateprovisionedlimit-refuses-re-applying-the-limit.md asked for the gate to be narrowed so a first explicit write is not refused, and that narrowing must be preserved — this cause asks for the gate to be keyed on the PUBLISHED value, not re-added as a blanket equality or removed; open wire issue 20261205T181516Z-cognito-idp-updateprovisionedlimit-accepts-a-re-applied-provisioned.md carries only wire step keys (cognito-idp-provisioned-limit-round-trip#task#3, cognito-idp-provisioned-limit-roundtrip#task#4) for the post-explicit-write case and does not carry this behavioral check id, so this check is not replayed by it; open issues 20261204T010732Z and 20261203T231632Z concern the READ path's missing ProvisionedLimitValue, which is now served (this failure is raised past that read).

Traces (check ids): cognito-idp.provisioned-limit-numeric-precision-preserved.

## Evidence
Behavioral suite replay (simparity-behavioral-aws-v1) against the emulator built from this checkout: 1144/1268 passed (90.2%), 104 mismatched, 20 errored, 0 skipped, 0 unloadable. Service pass rate cognito-idp 890/980 (91%), 90 failed. Of the 124 failing checks in the whole run, 123 are marked OWNED by an existing open issue; the single unowned failure is the one filed here.

### cognito-idp
#### [mismatch] cognito-idp.provisioned-limit-numeric-precision-preserved
  File "check_cognito_idp_provisioned_limit_numeric_precision_preserved.py", line 42, in run
    raise AssertionError(
  AssertionError: UpdateProvisionedLimit accepted RequestedLimitValue=50 even though it already equals the current ProvisionedLimitValue -- real AWS rejects this as a no-op

What the check does, from its source as replayed:
  before = idp.get_provisioned_limit(LimitDefinition={'LimitClass': 'API_CATEGORY', 'Attributes': {'Category': 'UserCreation'}})['Limit']
  default_value = before['FreeLimitValue']; original_provisioned = before.get('ProvisionedLimitValue')
  # original_provisioned == default_value in this run, so the check takes the no-op branch:
  idp.update_provisioned_limit(LimitDefinition=..., RequestedLimitValue=default_value)
  expecting idp.exceptions.InvalidParameterException whose Error.Message == 'Requested value is the same as the current provisioned limit'

Expected (AWS, as the recording asserts): HTTP 400, Error.Code 'InvalidParameterException', Error.Message exactly 'Requested value is the same as the current provisioned limit'.
Observed (emulator): HTTP 200, a success body carrying Limit, and no error members at all — the call returned instead of raising, which is what the assertion above reports.

Message decomposition: 'Requested value is the same as the current provisioned limit' is entirely FIXED text; it interpolates no category, no LimitDefinition, no integer and no ceiling, so nothing in it comes from the request or from the emulator's state. The emulator does not emit a differently worded message — it emits no error at all. The expected error code is InvalidParameterException in both the body's Error.Code/$.__type and the x-amzn-errortype header, which must name the same type the body names.

Value provenance: 50 is this account's FreeLimitValue for API_CATEGORY/UserCreation in this run and is the integer the check echoed back; it is template fill, not part of the requirement. No host, port, generated name or id, timestamp or request id is part of this finding.

Discriminating evidence that the gate is keyed on session bookkeeping rather than the published value: the sibling provisioned-limit checks that perform an explicit UpdateProvisionedLimit and then repeat it (cognito-idp.op-contract-update-provisioned-limit, cognito-idp.provisioned-limit-update-reflected, cognito-idp.update-provisioned-limit-concurrent-writes-conflict, cognito-idp.provisioned-limit-numeric-value-precision-round-trip, cognito-idp.provisioned-limit-update-concurrent-modification-conflict, cognito-idp.provisioned-limit-large-numeric-value-precision-preserved, cognito-idp.update-provisioned-limit-exceeds-quota-rejected, cognito-idp.update-provisioned-limit-excessive-value-rejected) all PASS in this run; only this check, which re-requests the value the read reported without first writing it, is answered 200.

Smithy citations used (services/service-com-amazonaws-cognitoidentityprovider-awscognitoidentityproviderservice/smithy-model/com-amazonaws-cognitoidentityprovider-awscognitoidentityproviderservice.json):
  UpdateProvisionedLimit input {LimitDefinition: LimitDefinitionType required, RequestedLimitValue: IntegerType required default 0}; output {Limit: LimitType required}; errors InvalidParameterException(client, 400), NotAuthorizedException(403), ResourceNotFoundException(404), ServiceQuotaExceededException(client, 400), TooManyRequestsException(429), InternalErrorException(server, 500, defaulted).
  GetProvisionedLimit input {LimitDefinition: LimitDefinitionType required}; output {Limit: LimitType required}; errors InvalidParameterException(400), NotAuthorizedException(403), ResourceNotFoundException(404), TooManyRequestsException(429), InternalErrorException(500).
  The no-change rule itself is not modeled — recorded behavior only.

## Steps to Reproduce
0. Clone this checkout, boot the emulator built from it and replay the behavioral check id in trace_ids:
     cognito-idp.provisioned-limit-numeric-precision-preserved
   It must pass before this issue is submitted as fixed.

1. Minimal reproduction — re-request the value the read publishes, with NO explicit write first (the provisioned limit is an account-level singleton, so no other setup is needed). Use a freshly booted emulator so no earlier write has happened:
     import boto3
     idp = boto3.client('cognito-idp', endpoint_url=<emulator endpoint>)
     d = {'LimitClass': 'API_CATEGORY', 'Attributes': {'Category': 'UserCreation'}}
     cur = idp.get_provisioned_limit(LimitDefinition=d)['Limit']['ProvisionedLimitValue']
     idp.update_provisioned_limit(LimitDefinition=d, RequestedLimitValue=cur)
   Expected (AWS, as recorded): HTTP 400 with Error.Code 'InvalidParameterException' and Error.Message exactly 'Requested value is the same as the current provisioned limit' (so botocore raises idp.exceptions.InvalidParameterException), and a following GetProvisionedLimit still reports cur.
   Observed: HTTP 200 with a success Limit body and no error members, so the call returns normally.
   Repeat with Attributes.Category = 'UserAuthentication' — the divergence is not category-specific.

2. Confirm the gate is keyed on session bookkeeping rather than the published value: on the same freshly booted emulator, instead write a DIFFERENT in-range value first and then re-send it:
     idp.update_provisioned_limit(LimitDefinition=d, RequestedLimitValue=<another in-range value>)   # accepted, 200
     idp.update_provisioned_limit(LimitDefinition=d, RequestedLimitValue=<the same value again>)     # refused today
   The second call IS refused with the correct error, which is why the other provisioned-limit checks pass; step 1 must be refused the same way.

3. Regression guards that must keep holding while the gate is re-keyed to the published ProvisionedLimitValue:
   - the refusal must be decided against the value GetProvisionedLimit publishes for that LimitDefinition, not against an internal 'explicitly written in this process' flag, and must be reachable on a freshly booted emulator;
   - a request for a DIFFERENT in-range value must still be ACCEPTED with 200 and a complete LimitType (LimitDefinition as sent, ProvisionedLimitValue == the value sent, FreeLimitValue for the category), all three members exact integers (fixed issue 20261204T113640Z asked that an in-range write not be refused outright — do not satisfy this issue by refusing everything);
   - a RequestedLimitValue above the account's Service Quotas ceiling must still answer ServiceQuotaExceededException with 'Requested value <RequestedLimitValue> exceeds Service Quota ceiling of <ceiling>' and leave the value in force unchanged;
   - an unknown API_CATEGORY Attributes.Category must still answer InvalidParameterException;
   - a refused UpdateProvisionedLimit must have no effect: an independent GetProvisionedLimit must report the value that was in force.

4. Re-replay the full behavioral suite and confirm cognito-idp.provisioned-limit-numeric-precision-preserved passes, that the eight sibling provisioned-limit checks named in the Evidence still pass, and that no other previously passing cognito-idp check regresses.
