Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cognito-idp.provisioned-limit-numeric-precision-preserved
Issue-Shape-Id: com.amazonaws.cognitoidentityprovider#AWSCognitoIdentityProviderService
Issue-Key: cognito-idp.provisioned-limit-numeric-precision-preserved|run#8|AssertionError|raise AssertionError(
Issue-Commit: f104537a1aab27d6beff8f7f179845ff627d34ba

# cognito-idp UpdateProvisionedLimit no longer refuses re-applying an already-provisioned ProvisionedLimitValue: the same-value no-op gate was removed wholesale instead of made conditional

> _Note: this issue was identified against the code base at commit `f104537a1aab27d6beff8f7f179845ff627d34ba`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateProvisionedLimit

## Description
1 cause.

Cause 1 of 1: UpdateProvisionedLimit accepts a RequestedLimitValue that is already the account's enforced ProvisionedLimitValue, instead of refusing that no-op with InvalidParameterException. Failing check id: cognito-idp.provisioned-limit-numeric-precision-preserved.

AWS: Smithy (com.amazonaws.cognitoidentityprovider#UpdateProvisionedLimit): input LimitDefinition (LimitDefinitionType, required: LimitClass enum LimitClass + Attributes StringToStringMapType, both required) and RequestedLimitValue (IntegerType, required, default 0); output Limit (LimitType, required) whose members LimitDefinition, ProvisionedLimitValue and FreeLimitValue are all required integers (ProvisionedLimitValue documented as "the rate that Amazon Cognito currently enforces for your account", FreeLimitValue as "the default (free) limit value"); modeled errors InvalidParameterException 400, NotAuthorizedException 403, ResourceNotFoundException 404, ServiceQuotaExceededException 400, TooManyRequestsException 429, InternalErrorException 500. The model does not state the no-op rule, so for that part this is recorded behavior only: when GetProvisionedLimit for a LimitDefinition reports a ProvisionedLimitValue and UpdateProvisionedLimit is then called with RequestedLimitValue set to exactly that already-enforced value, AWS refuses the request with HTTP 400, code InvalidParameterException, message "Requested value is the same as the current provisioned limit". That whole sentence is fixed text: it interpolates nothing from the request or from state, so no requested value, category name or limit number appears in it. The adjoining positive rule (what AWS accepts) is unchanged and is NOT this issue: a value inside the admissible range that is not the currently enforced one is written and echoed in the required Limit output, and a value above the account ceiling is refused ServiceQuotaExceededException.

Emulator: that same-value request is answered HTTP 200 with a Limit whose ProvisionedLimitValue equals the requested value — no refusal at all. Replay output for cognito-idp.provisioned-limit-numeric-precision-preserved: "AssertionError: UpdateProvisionedLimit accepted RequestedLimitValue=50 even though it already equals the current ProvisionedLimitValue -- real AWS rejects this as a no-op". The check first read the limit back with GetProvisionedLimit (LimitClass API_CATEGORY, Attributes {Category: UserCreation}); the emulator returned a present ProvisionedLimitValue equal to FreeLimitValue, so the check re-applied exactly that integer and expected the InvalidParameterException above. The value 50 is this environment's default rate for that category and is not part of the requirement — the requirement is that whatever integer GetProvisionedLimit reports as ProvisionedLimitValue must be refused when re-requested.

This is the reverse swing of a gate this operation has oscillated on. Fixed issue 20261119T040922Z-cognito-idp-updateprovisionedlimit-accepts-a-requestedlimitvalue-equal-to.md required exactly this refusal and is marked fixed; open issue 20261129T014435Z-cognito-idp-reopens-cognito-idp-updateprovisionedlimit-again-refuses-re-applying--r2.md requires the complementary acceptance for a LimitDefinition the account has never explicitly provisioned, and it explicitly warned that cognito-idp.provisioned-limit-numeric-precision-preserved was passing and had to keep passing. It no longer does, so the gate has been switched off wholesale rather than made conditional. Neither of those issues carries this check id, so this cause is unowned; it is an acceptance (HTTP 200), not a refusal, so it is not a REOPENS of a fix that left a call refused.

Why: the operation becomes non-authoritative about its own state. A client (console, reconciliation loop, IaC provider) that detects "requested == currently enforced" by submitting the write and reading the error sees a 200 and concludes it just changed the account's rate limit, so it reports a configuration change, bumps a generation/revision counter, or logs a quota adjustment that never happened. Conversely a client that relies on the refusal to make its apply idempotent-with-detection loses the only signal distinguishing "already at this rate" from "rate newly set".

Fix: the same-value / no-op gate in the UpdateProvisionedLimit handler and the account-level provisioned-limit state of the cognito-idp crate. The gate must be conditional, not absent: when the LimitDefinition HAS an enforced ProvisionedLimitValue and RequestedLimitValue equals it, refuse 400 InvalidParameterException with the fixed message above and leave state untouched; when the account has never explicitly provisioned that LimitDefinition, the in-range re-apply must still succeed per the companion open issue; a value above the account ceiling stays ServiceQuotaExceededException. Whichever of the two states the handler reports from GetProvisionedLimit must be the one the gate consults, so the two checks agree.

Traces: cognito-idp.provisioned-limit-numeric-precision-preserved (the example above); re-replay cognito-idp.update-provisioned-limit-out-of-range-value-rejected alongside it so the gate is confirmed in both directions.

## Evidence
Verbatim from the replay (service heading: cognito-idp):

[mismatch] cognito-idp.provisioned-limit-numeric-precision-preserved
  File "check_cognito_idp_provisioned_limit_numeric_precision_preserved.py", line 42, in run
    raise AssertionError(
  AssertionError: UpdateProvisionedLimit accepted RequestedLimitValue=50 even though it already equals the current ProvisionedLimitValue -- real AWS rejects this as a no-op

The assertion sits in the check's refusal branch, which is entered only when GetProvisionedLimit returned a PRESENT ProvisionedLimitValue equal to FreeLimitValue (check source):
  before = idp.get_provisioned_limit(LimitDefinition={"LimitClass": "API_CATEGORY", "Attributes": {"Category": "UserCreation"}})["Limit"]
  default_value = before["FreeLimitValue"]
  original_provisioned = before.get("ProvisionedLimitValue")
  if original_provisioned == default_value:
      try:
          idp.update_provisioned_limit(LimitDefinition=..., RequestedLimitValue=default_value)
      except idp.exceptions.InvalidParameterException as exc:
          assert exc.response["Error"]["Message"] == "Requested value is the same as the current provisioned limit"
      else:
          raise AssertionError(...)

Expected: HTTP 400, code InvalidParameterException, message "Requested value is the same as the current provisioned limit", and GetProvisionedLimit afterwards still reporting the same integer.
Actual: HTTP 200 with Limit.ProvisionedLimitValue equal to the requested value; no error raised.

Message anatomy of the missing refusal: status 400; error code InvalidParameterException; the entire message sentence is fixed text — no segment of it is taken from the request or from state, so no category name, requested value or limit number is interpolated. The integer 50 in the replay line is this environment's default rate for Category=UserCreation (a value from state, not part of the required message or of the requirement).

## Steps to Reproduce
1. GetProvisionedLimit with LimitDefinition={"LimitClass": "API_CATEGORY", "Attributes": {"Category": "UserCreation"}}. Note Limit.ProvisionedLimitValue (the integer Cognito says it currently enforces) and Limit.FreeLimitValue.
2. With ProvisionedLimitValue present, call UpdateProvisionedLimit with the same LimitDefinition and RequestedLimitValue = that exact integer -> expect HTTP 400 InvalidParameterException with message "Requested value is the same as the current provisioned limit". The emulator answers HTTP 200 and echoes Limit.ProvisionedLimitValue = the requested value.
3. GetProvisionedLimit again -> the reported ProvisionedLimitValue must be unchanged from step 1.
4. Re-replay cognito-idp.provisioned-limit-numeric-precision-preserved to confirm this cause, and re-replay cognito-idp.update-provisioned-limit-out-of-range-value-rejected (the never-explicitly-provisioned LimitDefinition, which must still be ACCEPTED) so the conditional gate is confirmed in both directions and the operation does not swing back.
