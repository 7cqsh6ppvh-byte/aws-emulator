Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cognito-idp.op-contract-get-provisioned-limit cognito-idp.op-contract-update-provisioned-limit cognito-idp.provisioned-limit-invalid-category-rejected cognito-idp.provisioned-limit-large-numeric-value-precision-preserved cognito-idp.provisioned-limit-numeric-value-precision-round-trip cognito-idp.provisioned-limit-update-concurrent-modification-conflict cognito-idp.provisioned-limit-update-reflected cognito-idp.update-get-provisioned-limit cognito-idp.update-provisioned-limit-concurrent-writes-conflict cognito-idp.update-provisioned-limit-exceeds-quota-rejected cognito-idp.update-provisioned-limit-excessive-value-rejected cognito-idp.update-provisioned-limit-over-quota-rejected
Issue-Shape-Id: com.amazonaws.cognitoidentityprovider#AWSCognitoIdentityProviderService
Issue-Key: cognito-idp.op-contract-get-provisioned-limit|run#7|KeyError|assert isinstance(limit["ProvisionedLimitValue"], int) and limit["ProvisionedLimitValue"] >= limit["FreeLimitValue"], (
Issue-Key: cognito-idp.op-contract-update-provisioned-limit|run#4|KeyError|original_value = before["ProvisionedLimitValue"]
Issue-Key: cognito-idp.provisioned-limit-invalid-category-rejected|run#6|KeyError|assert ok["ProvisionedLimitValue"] > 0, (
Issue-Key: cognito-idp.provisioned-limit-large-numeric-value-precision-preserved|run#3|KeyError|original_value = baseline["ProvisionedLimitValue"]
Issue-Key: cognito-idp.provisioned-limit-numeric-value-precision-round-trip|run#3|KeyError|original_value = original["ProvisionedLimitValue"]
Issue-Key: cognito-idp.provisioned-limit-update-concurrent-modification-conflict|_get_value#8|KeyError|return cognito.get_provisioned_limit(LimitDefinition=limit_definition)["Limit"][
Issue-Key: cognito-idp.provisioned-limit-update-reflected|run#4|KeyError|baseline_value = baseline["ProvisionedLimitValue"]
Issue-Key: cognito-idp.update-get-provisioned-limit|run#5|KeyError|original_value = before["Limit"]["ProvisionedLimitValue"]
Issue-Key: cognito-idp.update-provisioned-limit-concurrent-writes-conflict|run#4|KeyError|original_value = original["ProvisionedLimitValue"]
Issue-Key: cognito-idp.update-provisioned-limit-exceeds-quota-rejected|run#4|KeyError|original_value = original["ProvisionedLimitValue"]
Issue-Key: cognito-idp.update-provisioned-limit-excessive-value-rejected|run#3|KeyError|original_value = baseline["ProvisionedLimitValue"]
Issue-Key: cognito-idp.update-provisioned-limit-over-quota-rejected|run#3|KeyError|original_value = original["ProvisionedLimitValue"]
Issue-Commit: d6610a55562501f97b961358278f577cbfb38bef

# cognito-idp GetProvisionedLimit omits the required Limit.ProvisionedLimitValue, aborting all 12 provisioned-limit behavioral checks at their first read

> _Note: this issue was identified against the code base at commit `d6610a55562501f97b961358278f577cbfb38bef`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetProvisionedLimit

## Description
1 net-new root cause in the cognito-idp service crate, grounded in 12 failing behavioral checks that all abort at the identical point.

Cause 1 of 1: GetProvisionedLimit answers HTTP 200 with a Limit structure that has no ProvisionedLimitValue member, so every check that reads the account's currently enforced rate raises KeyError: 'ProvisionedLimitValue' on its first call and never reaches the UpdateProvisionedLimit behavior it exists to test.

AWS: Smithy (services/service-com-amazonaws-cognitoidentityprovider-awscognitoidentityproviderservice) GetProvisionedLimit takes LimitDefinition (LimitDefinitionType, required) and returns Limit (LimitType, required). LimitType declares THREE required members: LimitDefinition (required), ProvisionedLimitValue (IntegerType, required, default 0 - documented "The provisioned limit value, in requests per second (RPS). This is the rate that Amazon Cognito currently enforces for your account.") and FreeLimitValue (IntegerType, required, default 0 - "The default (free) limit value, in requests per second (RPS)."). AWS therefore always serializes ProvisionedLimitValue on a 200, and the integer it carries is whatever rate the account currently enforces for the queried LimitDefinition; that rate is always >= FreeLimitValue and is positive for a recognized API_CATEGORY category. The member's PRESENCE and its reporting of the enforced rate are the requirement - no particular integer is. For reference, the emulator does already serve FreeLimitValue correctly (the API_CATEGORY/UserAuthentication free-tier constant 120 asserted by op-contract-get-provisioned-limit passes), so only the provisioned member is dropped.

Emulator: answers HTTP 200; Limit is present and Limit.LimitDefinition echoes the request and Limit.FreeLimitValue is correct, but the JSON body carries no ProvisionedLimitValue key at all. Replay output for all 12 checks is the same Python-level failure, taken at whichever line first touches the member - e.g. check_cognito_idp_op_contract_get_provisioned_limit.py line 31 `limit["ProvisionedLimitValue"]` -> KeyError: 'ProvisionedLimitValue'; check_cognito_idp_op_contract_update_provisioned_limit.py line 20 `before["ProvisionedLimitValue"]` -> KeyError; check_cognito_idp_provisioned_limit_invalid_category_rejected.py line 29 -> KeyError; check_cognito_idp_update_get_provisioned_limit.py line 33 `before["Limit"]["ProvisionedLimitValue"]` -> KeyError. This reproduces for both API categories the checks exercise (API_CATEGORY/UserAuthentication and API_CATEGORY/UserCreation) and on a freshly booted emulator as well as after an UpdateProvisionedLimit write.

Why: a client relying on AWS's behavior gets a required integer that is absent. An SDK that applies the modelled default hands the caller ProvisionedLimitValue = 0, so the account reads as throttled to zero where AWS reports the rate actually in force; a strict @required deserializer fails the call outright. Any reconciliation loop, console view or IaC provider that compares the enforced rate against a desired rate concludes the limit was never applied and re-applies it forever. It also makes the account's provisioned state unreadable through the only operation that publishes it, which is the same state UpdateProvisionedLimit's same-value no-op gate must consult - so the whole provisioned-limit surface (the no-op InvalidParameterException "Requested value is the same as the current provisioned limit", the ServiceQuotaExceededException "Requested value <n> exceeds Service Quota ceiling of ..." ceiling check, the below-free-limit refusal, and the concurrent-write conflict) is untestable and unverified behind this one missing member.

Hypothesis: the handler encodes "this LimitDefinition was never explicitly provisioned" by leaving the member unset rather than reporting the rate currently in force, so the absence is a state encoding rather than a serializer slip. Neither the model nor the replay output states this.

Fix: the GetProvisionedLimit handler and the account-level provisioned-limit state of the cognito-idp service crate. LimitType must be serialized with all three required members on every 200, with ProvisionedLimitValue taken from the rate the account currently enforces for the requested LimitDefinition (falling back to the category's free-tier value when nothing was ever explicitly provisioned, so the value is always present and never below FreeLimitValue), and the crate's "never explicitly provisioned" condition represented some way other than an absent member so that this read and UpdateProvisionedLimit's no-op gate agree on the same value.

Related, does NOT cover this: open issue 20261203T231632Z-cognito-idp-read-responses-publish-wrong-server-managed.md describes the same emulator behavior as its Cause 1, but it is a WIRE finding keyed to fixtures cognito-idp-provisioned-limit-and-signing-certificate#task#2 and cognito-idp-provisioned-limit-round-trip#task#1 and carries none of the 12 behavioral check ids below, so none of them was reported as owned. Every other ProvisionedLimit issue in the tracker is about UpdateProvisionedLimit's accept/refuse gate and is marked fixed; none is about this read path.

Traces: the 12 failing behavioral checks listed under trace_ids, all of service cognito-idp, all [error] verdicts with the identical KeyError: 'ProvisionedLimitValue'.

## Evidence
Behavioral suite replay against the emulator built from this checkout: 994/1268 passed (78.4%), 211 mismatched, 63 errored. 262 of the 274 failures came back marked OWNED/ALREADY FILED; the 12 unowned ones are all these provisioned-limit checks and all carry the same diagnosis.

Expected (AWS, per Smithy LimitType): GetProvisionedLimit -> 200 with body
  {"Limit": {"LimitDefinition": {"LimitClass": "API_CATEGORY", "Attributes": {"Category": "UserAuthentication"}}, "FreeLimitValue": <free-tier constant for that category>, "ProvisionedLimitValue": <integer, the rate the account currently enforces, >= FreeLimitValue>}}
All three members are @required; ProvisionedLimitValue is IntegerType with default 0.

Actual (emulator): GetProvisionedLimit -> 200 with Limit.LimitDefinition echoed and Limit.FreeLimitValue correct, and NO ProvisionedLimitValue key in the body. Status matched at 200 in every case; the divergence is purely the absent required member.

Per-check replay details (all verdict [error], all service cognito-idp):
- cognito-idp.op-contract-get-provisioned-limit — check_cognito_idp_op_contract_get_provisioned_limit.py line 31: `assert isinstance(limit["ProvisionedLimitValue"], int) and limit["ProvisionedLimitValue"] >= limit["FreeLimitValue"]` -> KeyError: 'ProvisionedLimitValue'. Note the preceding assertion `limit["FreeLimitValue"] == 120` PASSED, so FreeLimitValue is served correctly and only the provisioned member is missing.
- cognito-idp.op-contract-update-provisioned-limit — line 20: `original_value = before["ProvisionedLimitValue"]` -> KeyError (Category UserCreation).
- cognito-idp.provisioned-limit-invalid-category-rejected — line 29: `assert ok["ProvisionedLimitValue"] > 0` -> KeyError, after the positive control confirmed Category 'UserCreation' is echoed back.
- cognito-idp.provisioned-limit-large-numeric-value-precision-preserved — line 25: `original_value = baseline["ProvisionedLimitValue"]` -> KeyError (Category UserAuthentication).
- cognito-idp.provisioned-limit-numeric-value-precision-round-trip — line 21: `original_value = original["ProvisionedLimitValue"]` -> KeyError.
- cognito-idp.provisioned-limit-update-concurrent-modification-conflict — line 25 in _get_value: `cognito.get_provisioned_limit(LimitDefinition=limit_definition)["Limit"]["ProvisionedLimitValue"]` -> KeyError.
- cognito-idp.provisioned-limit-update-reflected — line 23: `baseline_value = baseline["ProvisionedLimitValue"]` -> KeyError.
- cognito-idp.update-get-provisioned-limit — line 33: `original_value = before["Limit"]["ProvisionedLimitValue"]` -> KeyError.
- cognito-idp.update-provisioned-limit-concurrent-writes-conflict — line 27: `original_value = original["ProvisionedLimitValue"]` -> KeyError.
- cognito-idp.update-provisioned-limit-exceeds-quota-rejected — line 25: `original_value = original["ProvisionedLimitValue"]` -> KeyError.
- cognito-idp.update-provisioned-limit-excessive-value-rejected — line 21: `original_value = baseline["ProvisionedLimitValue"]` -> KeyError.
- cognito-idp.update-provisioned-limit-over-quota-rejected — line 28: `original_value = original["ProvisionedLimitValue"]` -> KeyError.

Because every one of these checks reads the baseline before it writes, none of them ever issues an UpdateProvisionedLimit call: the behavior they assert (the same-value InvalidParameterException "Requested value is the same as the current provisioned limit", the ServiceQuotaExceededException whose message begins "Requested value 2000000000 exceeds Service Quota ceiling of ", the below-free-limit refusal, the unknown-category InvalidParameterException "Unknown API_CATEGORY category: <value>", and the concurrent-write conflict) is entirely unexercised and may hold additional divergences that only become visible once this member is served.

Smithy citations used: GetProvisionedLimit input {LimitDefinition: LimitDefinitionType required}, output {Limit: LimitType required}, errors InvalidParameterException(400)/NotAuthorizedException(403)/ResourceNotFoundException(404)/TooManyRequestsException(429)/InternalErrorException(500); LimitType members LimitDefinition(required), ProvisionedLimitValue(IntegerType, required, default 0), FreeLimitValue(IntegerType, required, default 0).

## Steps to Reproduce
1. Clone this checkout and boot the emulator from it, then replay the behavioral suite simparity-behavioral-aws-v1.
2. Minimal reproduction, no setup required (the provisioned limit is an account-level singleton, so no user pool is needed):
     import boto3
     idp = boto3.client("cognito-idp", endpoint_url=<emulator endpoint>)
     resp = idp.get_provisioned_limit(LimitDefinition={"LimitClass": "API_CATEGORY", "Attributes": {"Category": "UserAuthentication"}})
     print(resp["Limit"])
   Observe HTTP 200 and that resp["Limit"] contains LimitDefinition and FreeLimitValue but no "ProvisionedLimitValue" key; resp["Limit"]["ProvisionedLimitValue"] raises KeyError. Repeat with Attributes={"Category": "UserCreation"} for the second category the checks use - same result.
3. Confirm it is not a post-write-only gap: call update_provisioned_limit(LimitDefinition=<the same definition>, RequestedLimitValue=<the FreeLimitValue just read>) and then get_provisioned_limit again; the member is still absent.
4. Replay the 12 failing checks directly: cognito-idp.op-contract-get-provisioned-limit, cognito-idp.op-contract-update-provisioned-limit, cognito-idp.provisioned-limit-invalid-category-rejected, cognito-idp.provisioned-limit-large-numeric-value-precision-preserved, cognito-idp.provisioned-limit-numeric-value-precision-round-trip, cognito-idp.provisioned-limit-update-concurrent-modification-conflict, cognito-idp.provisioned-limit-update-reflected, cognito-idp.update-get-provisioned-limit, cognito-idp.update-provisioned-limit-concurrent-writes-conflict, cognito-idp.update-provisioned-limit-exceeds-quota-rejected, cognito-idp.update-provisioned-limit-excessive-value-rejected, cognito-idp.update-provisioned-limit-over-quota-rejected. Each aborts with KeyError: 'ProvisionedLimitValue' on its first get_provisioned_limit read.
5. Confirm the fix by checking that Limit.ProvisionedLimitValue is serialized on EVERY 200 and reports the rate the account currently enforces for the requested LimitDefinition - a positive integer never below the same response's FreeLimitValue, and equal to whatever UpdateProvisionedLimit last wrote. Do not confirm by matching any particular integer: the free-tier constant 120 asserted by op-contract-get-provisioned-limit is that category's fixed AWS value, but the provisioned value is account state.
6. Then re-replay all 12 checks together, not just one: each goes on from the baseline read into UpdateProvisionedLimit assertions that have never yet executed against this emulator, so further divergences in those refusal paths may surface only after this member is served and must be closed before the issue is submitted as fixed.
