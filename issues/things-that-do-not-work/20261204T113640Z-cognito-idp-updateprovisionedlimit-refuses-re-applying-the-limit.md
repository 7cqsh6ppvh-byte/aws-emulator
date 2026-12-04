Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cognito-idp.update-provisioned-limit-out-of-range-value-rejected
Issue-Shape-Id: com.amazonaws.cognitoidentityprovider#AWSCognitoIdentityProviderService
Issue-Key: cognito-identity-provider|UpdateProvisionedLimit|InvalidParameterException
Issue-Commit: 60931c481eb2241f9e70bcc94c771b95a7c55e67

# cognito-idp UpdateProvisionedLimit refuses re-applying the limit currently in force with InvalidParameterException 'Requested value is the same as the current provisioned limit', so the out-of-range (ServiceQuotaExceededException) path is never reached

> _Note: this issue was identified against the code base at commit `60931c481eb2241f9e70bcc94c771b95a7c55e67`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateProvisionedLimit

## Description
REOPENS 20261029T182116Z-cognito-idp-provisioned-limit-api-diverges-no-default.md: its fix left the call refused.

1 net-new root cause in the cognito-idp service crate, grounded in 1 failing behavioral check the replay report marks neither ALREADY FILED nor OWNED.

Cause 1 of 1: UpdateProvisionedLimit refuses a request whose RequestedLimitValue equals the limit the account currently has in force, where the recording shows AWS accepting it and echoing that value back.
AWS: Smithy (services/service-com-amazonaws-cognitoidentityprovider-awscognitoidentityproviderservice) UpdateProvisionedLimit takes LimitDefinition (LimitDefinitionType, required) and RequestedLimitValue (IntegerType, required, default 0) and returns Limit (LimitType, required) on success; its modeled errors are InvalidParameterException(400), NotAuthorizedException(403), ResourceNotFoundException(404), ServiceQuotaExceededException(400), TooManyRequestsException(429) and InternalErrorException(500). Recorded behavior: for LimitDefinition {LimitClass: API_CATEGORY, Attributes: {Category: UserAuthentication}}, the check first reads the limit in force and then re-applies exactly that value as its positive control; against AWS that call SUCCEEDS and returns Limit.ProvisionedLimitValue equal to the value sent. Only the far-out-of-range value (2,000,000,000 RPS, beyond any account's Service Quotas ceiling) is refused, with Error.Code ServiceQuotaExceededException, after which the limit in force is unchanged. The requirement is therefore: a value inside the account's Service Quotas range — including the value already in force when nothing was explicitly provisioned — is accepted and echoed; only a value above the ceiling is refused ServiceQuotaExceededException.
Emulator: the control re-apply is refused HTTP 400 InvalidParameterException with the message 'Requested value is the same as the current provisioned limit' ('Requested value is the same as the current provisioned limit' is emulator-authored fixed text; it carries no variable part and names no value). The check aborts there, so the out-of-range request it exists to grade is never issued and the ServiceQuotaExceededException path stays unverified.
Hypothesis (neither the model nor the recording states this): the no-op gate added for Cause 3 of the fixed issue 20261029T182116Z fires on ANY equality between RequestedLimitValue and the stored value, including the case where nothing was ever explicitly provisioned and the stored value is just the category's free-tier default — so setting the account's first explicit provisioning at the free-tier rate is refused as redundant. The gate also compares against state the read path does not publish (open issue 20261204T010732Z-cognito-idp-getprovisionedlimit-omits-the-required-limit-provisionedlimitvalue.md: GetProvisionedLimit omits the required Limit.ProvisionedLimitValue), so a caller cannot even see the value the gate will compare it with.
Why: a client relying on AWS's behavior cannot make a convergent write. Every reconciler, IaC provider and console 'apply' re-sends the desired rate whether or not it differs; against AWS that is a successful idempotent write returning the Limit, against the emulator it is a hard 400 that fails the deployment. It also makes the genuine refusal class unreachable: a caller cannot tell 'your value is above the Service Quotas ceiling' (ServiceQuotaExceededException) from 'your value equals the current one' (InvalidParameterException), because the second answer arrives for inputs AWS accepts.
Fix: the accept/refuse gate in the UpdateProvisionedLimit handler and the account-level provisioned-limit state of the cognito-idp service crate — an in-range RequestedLimitValue must be accepted and the resulting LimitType returned, and the no-op condition must be narrowed so that it cannot refuse a value AWS accepts (and must be decided against the same value GetProvisionedLimit publishes). Related, does NOT cover this: open issue 20261204T010732Z names the missing GetProvisionedLimit member and carries 12 provisioned-limit check ids, but not the one below, and this refusal survives even once that member is served.
Traces: cognito-idp.update-provisioned-limit-out-of-range-value-rejected.

## Evidence
Behavioral suite replay against the emulator built from this checkout: 1026/1268 passed (80.9%), 203 mismatched, 39 errored. This is one of the 5 failures not marked OWNED/ALREADY FILED.

cognito-idp.update-provisioned-limit-out-of-range-value-rejected [error]:
```
File "context.py", line 123, in wrapper
  return func(*args, **kwargs)
File "client.py", line 1094, in _make_api_call
  raise error_class(parsed_response, operation_name)
botocore.errorfactory.InvalidParameterException: An error occurred (InvalidParameterException) when calling the UpdateProvisionedLimit operation: Requested value is the same as the current provisioned limit
```
The failing call is the check's positive control, line 22:
```
baseline = cognito.get_provisioned_limit(LimitDefinition={'LimitClass': 'API_CATEGORY', 'Attributes': {'Category': 'UserAuthentication'}})['Limit']
current_value = baseline.get('ProvisionedLimitValue', baseline['FreeLimitValue'])
control = cognito.update_provisioned_limit(LimitDefinition=<the same definition>, RequestedLimitValue=current_value)['Limit']
assert control['ProvisionedLimitValue'] == current_value
```
Expected (AWS, as recorded): HTTP 200 with Limit.ProvisionedLimitValue == the value sent. Actual (emulator): HTTP 400 InvalidParameterException 'Requested value is the same as the current provisioned limit'. No particular integer is part of the requirement — the value re-applied is whatever the preceding read reported (on this emulator the read omits ProvisionedLimitValue, so the check falls back to the response's FreeLimitValue), and the limit is an account-level singleton.

Unreached, and therefore still unverified behind this refusal: the check's actual subject — UpdateProvisionedLimit with RequestedLimitValue=2000000000 must answer Error.Code 'ServiceQuotaExceededException' and leave the limit in force unchanged (a following GetProvisionedLimit must report the same value as before).

Smithy citations used: UpdateProvisionedLimit input {LimitDefinition: LimitDefinitionType required, RequestedLimitValue: IntegerType required default 0}, output {Limit: LimitType required}, errors InvalidParameterException(400), NotAuthorizedException(403), ResourceNotFoundException(404), ServiceQuotaExceededException(400), TooManyRequestsException(429), InternalErrorException(500).

## Steps to Reproduce
1. Clone this checkout, boot the emulator from it and replay cognito-idp.update-provisioned-limit-out-of-range-value-rejected.
2. Minimal reproduction (no setup; the provisioned limit is an account-level singleton):
     import boto3
     idp = boto3.client('cognito-idp', endpoint_url=<emulator endpoint>)
     d = {'LimitClass': 'API_CATEGORY', 'Attributes': {'Category': 'UserAuthentication'}}
     limit = idp.get_provisioned_limit(LimitDefinition=d)['Limit']
     v = limit.get('ProvisionedLimitValue', limit['FreeLimitValue'])
     idp.update_provisioned_limit(LimitDefinition=d, RequestedLimitValue=v)
   Expected: 200 with Limit.ProvisionedLimitValue == v. Observed: 400 InvalidParameterException 'Requested value is the same as the current provisioned limit'.
3. Confirm it is the equality that refuses, not the value: re-run step 2 with RequestedLimitValue=v+1 (still far inside the range) and observe it is accepted, then re-send v+1 and observe the same refusal.
4. After the fix, re-replay the check end to end: the control re-apply must return the Limit, UpdateProvisionedLimit with RequestedLimitValue=2000000000 must answer ServiceQuotaExceededException, and a following GetProvisionedLimit must report the value the control left in force. Those last two assertions have never executed against this emulator and must be closed before the issue is submitted as fixed.
5. Keep the behaviors the fixed issue 20261029T182116Z also asserted intact while narrowing the gate: an unknown API_CATEGORY category must still answer InvalidParameterException, and the over-ceiling refusal message must still read 'Requested value <RequestedLimitValue> exceeds Service Quota ceiling of <ceiling>'.
