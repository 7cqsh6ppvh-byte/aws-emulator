Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cognito-idp.update-provisioned-limit-out-of-range-value-rejected
Issue-Shape-Id: com.amazonaws.cognitoidentityprovider#AWSCognitoIdentityProviderService
Issue-Key: cognito-identity-provider|UpdateProvisionedLimit|InvalidParameterException
Issue-Commit: 9543ce63a2504f63f55cd061ac60a7b84951d85d

# REOPENS: cognito-idp UpdateProvisionedLimit again refuses re-applying the value GetProvisionedLimit reports (400 InvalidParameterException "Requested value is the same as the current provisioned limit")

> _Note: this issue was identified against the code base at commit `9543ce63a2504f63f55cd061ac60a7b84951d85d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateProvisionedLimit

## Description
REOPENS 20261119T121724Z-cognito-idp-reopens-cognito-idp-updateprovisionedlimit-again-refuses-re-applying.md: its fix left the call refused.

That issue carried this very check id (Issue-Trace-Ids: cognito-idp.update-provisioned-limit-out-of-range-value-rejected) and is marked fixed, yet the same call is refused again with the same status, error code and message. 1 cause.

Cause 1 of 1: the same-value / no-op gate in UpdateProvisionedLimit fires on a request AWS accepts — re-applying, for a LimitDefinition the account has never explicitly provisioned, the value GetProvisionedLimit itself just reported.
AWS: Smithy (com.amazonaws.cognitoidentityprovider#UpdateProvisionedLimit): input LimitDefinition (LimitDefinitionType, required) + RequestedLimitValue (IntegerType, required, default 0); output Limit (LimitType) required, whose members are LimitDefinition, ProvisionedLimitValue and FreeLimitValue, all required; modeled errors InvalidParameterException 400, NotAuthorizedException 403, ResourceNotFoundException 404, ServiceQuotaExceededException 400, TooManyRequestsException 429, InternalErrorException 500. The operation's own documentation states "Sets the provisioned limit for a specific API category. The value must be between the default limit and your account-level maximum limit in Service Quotas." — i.e. the admissible range is bounded by the default limit below and the account maximum above, and a value inside it is written. Recorded behavior: for LimitClass API_CATEGORY with Attributes {Category: <an adjustable category, here UserAuthentication>} that the account has not explicitly provisioned — the state in which Limit.ProvisionedLimitValue is simply the category's default and equals FreeLimitValue — reading the limit and then calling UpdateProvisionedLimit with RequestedLimitValue set to exactly that value SUCCEEDS with HTTP 200 and returns Limit.ProvisionedLimitValue equal to the requested value. The only refusal AWS makes for an out-of-range value on this operation is ServiceQuotaExceededException (400, "The request exceeded your account's service quota."), and it leaves the provisioned limit unchanged.
Emulator: that in-range re-apply is answered HTTP 400 InvalidParameterException with message "Requested value is the same as the current provisioned limit". The whole sentence is fixed text — it interpolates nothing from the request or from state — and AWS produces no refusal at all for this condition. Because this positive-control call raises, the check never reaches its out-of-range leg, so the ServiceQuotaExceededException verdict for RequestedLimitValue=2000000000 and the "stored limit unchanged afterwards" assertion are left unverified by this run (consequences of this cause, not separate findings).
Why: a client that reads the current limit and writes it back — the idempotent apply every reconciliation loop, retry and configuration tool performs — gets a hard 400 instead of the required Limit structure. No RequestedLimitValue derivable from the service's own GetProvisionedLimit answer is accepted, so the provisioned limit can never be written from observed state, and an over-quota request becomes indistinguishable from this benign one (both 400).
Fix: the same-value / no-op gate in the UpdateProvisionedLimit handler and the account-level provisioned-limit state of the cognito-idp crate. The gate must be conditioned on there being an EXPLICITLY provisioned value to collide with: when RequestedLimitValue equals the category's default (the value also reported as FreeLimitValue, i.e. nothing has been provisioned yet) the request is an in-range write that must be stored and echoed back in the required Limit output; only a value above the account ceiling belongs to ServiceQuotaExceededException. Note the pendulum this operation has been through: fixed issue 20261119T040922Z-cognito-idp-updateprovisionedlimit-accepts-a-requestedlimitvalue-equal-to.md requires the refusal for a value equal to an ALREADY-provisioned ProvisionedLimitValue (its check, cognito-idp.provisioned-limit-numeric-precision-preserved, passes in this run and must keep passing), so the fix is the conditional gate above, not flipping the gate on and off wholesale.
Traces: cognito-idp.update-provisioned-limit-out-of-range-value-rejected.

## Evidence
Verbatim from the replay (service heading: cognito-idp):

[error] cognito-idp.update-provisioned-limit-out-of-range-value-rejected
  File "client.py", line 1094, in _make_api_call
    raise error_class(parsed_response, operation_name)
  botocore.errorfactory.InvalidParameterException: An error occurred (InvalidParameterException) when calling the UpdateProvisionedLimit operation: Requested value is the same as the current provisioned limit

The raising call is the check's POSITIVE CONTROL, which re-applies the value GetProvisionedLimit just reported (check source):
  baseline = cognito.get_provisioned_limit(LimitDefinition={"LimitClass": "API_CATEGORY", "Attributes": {"Category": "UserAuthentication"}})["Limit"]
  current_value = baseline.get("ProvisionedLimitValue", baseline["FreeLimitValue"])
  control = cognito.update_provisioned_limit(LimitDefinition=..., RequestedLimitValue=current_value)["Limit"]
  assert control["ProvisionedLimitValue"] == current_value, "positive control failed: re-applying the current value ... was not accepted"

Expected: HTTP 200 with Limit.ProvisionedLimitValue == the requested value.
Actual: HTTP 400, code InvalidParameterException, message "Requested value is the same as the current provisioned limit".
Message anatomy of the diverging refusal: status 400, code InvalidParameterException; the entire message sentence is fixed text, no part of it comes from the request or from state. AWS emits no refusal for this condition.

Not reached because of the above (unverified this run): UpdateProvisionedLimit with RequestedLimitValue=2000000000 must answer ServiceQuotaExceededException, and GetProvisionedLimit afterwards must still report the step-1 value.

Prior filings of this exact check: 20261118T042515Z-cognito-idp-updateprovisionedlimit-now-refuses-re-applying-the.md and 20261119T121724Z-cognito-idp-reopens-cognito-idp-updateprovisionedlimit-again-refuses-re-applying.md, both marked fixed — the refusal is back, identical in status, code and message.

## Steps to Reproduce
1. GetProvisionedLimit with LimitDefinition={"LimitClass": "API_CATEGORY", "Attributes": {"Category": "UserAuthentication"}} on an account that has never explicitly provisioned that category; take ProvisionedLimitValue, falling back to FreeLimitValue when absent (both report the category's default rate).
2. UpdateProvisionedLimit with that same LimitDefinition and RequestedLimitValue = the value from step 1 -> expect HTTP 200 with Limit.ProvisionedLimitValue equal to the requested value. The emulator answers HTTP 400 InvalidParameterException "Requested value is the same as the current provisioned limit".
3. UpdateProvisionedLimit with the same LimitDefinition and RequestedLimitValue=2000000000 -> expect ServiceQuotaExceededException.
4. GetProvisionedLimit again -> the provisioned limit must be unchanged from step 1.
5. Re-replay cognito-idp.update-provisioned-limit-out-of-range-value-rejected to confirm, and re-replay cognito-idp.provisioned-limit-numeric-precision-preserved so the conditional gate is confirmed in both directions.
