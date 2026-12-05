Issue-Source: trace-sweep-divergence
Issue-Trace: cognito-idp-provisioned-limit-round-trip
Issue-Step: task#3
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: cognito-idp-provisioned-limit-round-trip cognito-idp-provisioned-limit-roundtrip
Issue-Shape-Id: com.amazonaws.cognitoidentityprovider#AWSCognitoIdentityProviderService
Issue-Key: cognito-idp|UpdateProvisionedLimit|4xx->2xx|$.__type
Issue-Key: cognito-idp|UpdateProvisionedLimit|4xx->2xx|$.message
Issue-Key: cognito-idp|UpdateProvisionedLimit|4xx->2xx|$headers.x-amzn-errortype
Issue-Key: cognito-idp|UpdateProvisionedLimit|4xx->2xx|status
Issue-Commit: c02a490fd49584857c3c81d7f1adee88582b11cf

# cognito-idp UpdateProvisionedLimit accepts a re-applied provisioned limit AWS refuses

> _Note: this issue was identified against the code base at commit `c02a490fd49584857c3c81d7f1adee88582b11cf`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateProvisionedLimit

## Description
1 net-new root cause in the cognito-idp service crate, grounded in the one wire-replay divergence cluster this replay marks neither ALREADY FILED (empty stub_path) nor OWNED (empty owned_by). A fixer must close this ONE cause before submitting.

Cause 1 of 1: UpdateProvisionedLimit accepts a request that re-sends the provisioned limit value already in force for the same LimitDefinition, where AWS refuses that request. The emulator answers HTTP 200 with a success body instead of the modelled client error, so the "value unchanged" refusal never happens.

AWS: Smithy (services/service-com-amazonaws-cognitoidentityprovider-awscognitoidentityproviderservice/smithy-model/com-amazonaws-cognitoidentityprovider-awscognitoidentityproviderservice.json) UpdateProvisionedLimit input {LimitDefinition: LimitDefinitionType required, RequestedLimitValue: IntegerType required default 0}, output {Limit: LimitType required}, modelled errors InvalidParameterException(400), NotAuthorizedException(403), ResourceNotFoundException(404), ServiceQuotaExceededException(400), TooManyRequestsException(429), InternalErrorException(500). The model does not state the no-change rule, so for this condition it is recorded behavior only: after a provisioned limit has been explicitly set for a LimitDefinition, re-sending the SAME RequestedLimitValue for that same definition is refused with HTTP 400, $.__type = "InvalidParameterException", x-amzn-errortype naming InvalidParameterException, and $.message = "Requested value is the same as the current provisioned limit". That whole sentence is FIXED text: it names no category, no definition and no integer, so it carries no variable part taken from the request or from state and must be reproduced verbatim. The requirement is the refusal rule and that error identity for the already-explicitly-provisioned, value-unchanged case — not any particular category or integer; the fixture's own category and value are its inputs, and the preceding step of the same fixture is what puts that value in force.

Emulator: answers HTTP 200 for the re-applied value. The replay reports status expected 400, got 200, with $.__type (expected 'InvalidParameterException'), $.message (expected 'Requested value is the same as the current provisioned limit') and $headers.x-amzn-errortype (expected 'InvalidParameterException:') all absent from the response — i.e. a success payload where AWS returns an error envelope. Note the emulator previously diverged the OTHER way on this operation (it refused the first, in-range write at cognito-idp-provisioned-limit-round-trip#task#2, Cause 3 of open issue 20261204T151650Z-cognito-idp-custom-auth-trigger-gate-and-provisioned.md); that step now passes, and the gate has swung past AWS's rule so that the genuinely-redundant write is no longer refused at all. Hypothesis (stated by neither the model nor the recording): the no-op equality gate was removed or disabled wholesale rather than narrowed to the already-explicitly-provisioned case.

Why: a client relying on AWS's behavior uses this refusal as the server's authoritative "nothing changed" signal. Against AWS, a caller that re-sends the rate it already provisioned gets InvalidParameterException with that message and can treat the write as a no-op (and tooling that distinguishes "applied" from "unchanged" reports it correctly); against the emulator it gets a 200 that reads as a fresh, successful mutation. Audit trails, drift reporters and change-counting reconcilers therefore record a change that AWS says did not occur, and tests written to assert this refusal pass against the emulator while failing in production. It also masks the boundary between the three answers AWS gives the same operation — accepted in-range write (200), value-unchanged (InvalidParameterException), above the Service Quotas ceiling (ServiceQuotaExceededException) — collapsing two of them into one.

Fix: the accept/refuse gate in the UpdateProvisionedLimit handler of the cognito-idp service crate, together with the account-level provisioned-limit state it compares against (it must distinguish "a value has been explicitly provisioned for this LimitDefinition" from "the category's free-tier default is being reported"), plus the error serializer stamping InvalidParameterException into $.__type and x-amzn-errortype. Related, does NOT cover this: open issue 20261204T151650Z-cognito-idp-custom-auth-trigger-gate-and-provisioned.md (its Cause 3 asserts the opposite direction, the acceptance of the FIRST in-range write at task#2, and its replay key does not carry task#3), and open issue 20261204T113640Z-cognito-idp-updateprovisionedlimit-refuses-re-applying-the-limit.md (behavioral only: it asserts the re-apply of a value that was NEVER explicitly provisioned, where the read falls back to FreeLimitValue, must be accepted; it carries only a behavioral check id and no wire replay key, and this cluster's owned_by is empty). Narrowing rather than deleting the gate is what satisfies both.

Traces: cognito-idp-provisioned-limit-round-trip#task#3 (representative) and cognito-idp-provisioned-limit-roundtrip#task#4, the same cluster.

## Evidence
Wire-corpus replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout: 2612/2695 steps passed (96.9%), 69 mismatched, 14 blocked, 32 divergence clusters. This is the ONLY cluster with an empty stub_path AND an empty owned_by; every other cognito-idp cluster is owned by an existing open issue.

Cluster: service cognito-idp, operation UpdateProvisionedLimit, verdict mismatch, divergence_key "service=cognito-idp|UpdateProvisionedLimit|status=400->200|keys=$.__type,$.message,$headers.x-amzn-errortype,status", affected_count 2.
  Representative: fixture cognito-idp-provisioned-limit-round-trip, step task#3
  Also affected:  fixture cognito-idp-provisioned-limit-roundtrip,  step task#4

Detail as reported by the replay:
  status:                     expected 400, got 200
  $.__type:                   expected 'InvalidParameterException', got None (missing)
  $.message:                  expected 'Requested value is the same as the current provisioned limit', got None (missing)
  $headers.x-amzn-errortype:  expected 'InvalidParameterException:', got None (missing)

Message decomposition: 'Requested value is the same as the current provisioned limit' is entirely FIXED text — it interpolates no category, no LimitDefinition, no integer and no limit, so there is nothing in it taken from the request or from the emulator's state. The emulator does not emit a different wording; it emits no error at all. The expected error code is InvalidParameterException in both the body's $.__type and the x-amzn-errortype header, which must name the same type the body names.

Context: in the same fixture the immediately preceding step performs the UpdateProvisionedLimit that puts the value in force (that step, cognito-idp-provisioned-limit-round-trip#task#2, now passes — it is the step whose refusal was filed as Cause 3 of 20261204T151650Z). The diverging step re-sends that same value for the same LimitDefinition. No host, port, generated id, timestamp or request id is part of this finding.

Smithy citations used: UpdateProvisionedLimit input {LimitDefinition LimitDefinitionType required, RequestedLimitValue IntegerType required default 0}; output {Limit LimitType required}; errors InvalidParameterException(400), NotAuthorizedException(403), ResourceNotFoundException(404), ServiceQuotaExceededException(400), TooManyRequestsException(429), InternalErrorException(500).

## Steps to Reproduce
0. Clone this checkout, boot the emulator built from it and replay the wire corpus (trace set simparity-wire-aws-v1). The diverging steps are, verbatim:
     cognito-idp-provisioned-limit-round-trip#task#3   (representative)
     cognito-idp-provisioned-limit-roundtrip#task#4
   Both must pass before this issue is submitted as fixed.

1. Minimal reproduction (the provisioned limit is an account-level singleton, so no other setup is needed):
     import boto3
     idp = boto3.client('cognito-idp', endpoint_url=<emulator endpoint>)
     d = {'LimitClass': 'API_CATEGORY', 'Attributes': {'Category': <any supported category>}}
     # 1a. establish an explicitly provisioned value with an in-range request
     first = idp.update_provisioned_limit(LimitDefinition=d, RequestedLimitValue=<an in-range value>)['Limit']
     assert first['ProvisionedLimitValue'] == <that value>          # must still succeed (regression guard)
     # 1b. re-send the SAME value for the SAME definition
     idp.update_provisioned_limit(LimitDefinition=d, RequestedLimitValue=<the same value>)
   Expected (AWS, as recorded): step 1b fails with HTTP 400, $.__type 'InvalidParameterException',
   $.message exactly 'Requested value is the same as the current provisioned limit', and an
   x-amzn-errortype naming InvalidParameterException (so botocore raises
   idp.exceptions.InvalidParameterException).
   Observed: step 1b returns HTTP 200 with a success body and no error members at all.

2. Confirm it is the unchanged-value condition that must refuse, not the operation: re-run step 1b with a
   DIFFERENT in-range value and observe it is accepted with 200 and a complete LimitType
   (LimitDefinition as sent, ProvisionedLimitValue == the value sent, FreeLimitValue for that category);
   then re-send that new value and observe the refusal again.

3. Regression guards that must keep holding while the gate is narrowed:
   - the FIRST explicit in-range write for a definition must still be ACCEPTED (open issue
     20261204T151650Z Cause 3 / fixture cognito-idp-provisioned-limit-round-trip#task#2);
   - re-applying a value that was never explicitly provisioned (the read reports only FreeLimitValue)
     must still be ACCEPTED, per open issue 20261204T113640Z and behavioral check
     cognito-idp.update-provisioned-limit-out-of-range-value-rejected;
   - a RequestedLimitValue above the account's Service Quotas ceiling must still answer
     ServiceQuotaExceededException and leave the limit in force unchanged;
   - an unknown API_CATEGORY category must still answer InvalidParameterException.

4. Re-replay the whole wire corpus and confirm the two step keys above pass and that no previously passing
   cognito-idp provisioned-limit step regresses.
