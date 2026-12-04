Issue-Source: trace-sweep-divergence
Issue-Trace: cognito-idp-admin-initiate-auth-custom-auth-without-trigger-error
Issue-Step: task#6
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: cognito-idp-admin-initiate-auth-custom-auth-without-trigger-error cognito-idp-provisioned-limit-round-trip
Issue-Shape-Id: com.amazonaws.cognitoidentityprovider#AWSCognitoIdentityProviderService
Issue-Key: cognito-idp|AdminInitiateAuth|4xx->4xx|$.__type
Issue-Key: cognito-idp|AdminInitiateAuth|4xx->4xx|$headers.x-amzn-errortype
Issue-Key: cognito-idp|InitiateAuth|4xx->4xx|$.__type
Issue-Key: cognito-idp|InitiateAuth|4xx->4xx|$.message
Issue-Key: cognito-idp|InitiateAuth|4xx->4xx|$headers.x-amzn-errortype
Issue-Key: cognito-idp|UpdateProvisionedLimit|2xx->4xx|$.Limit
Issue-Key: cognito-idp|UpdateProvisionedLimit|2xx->4xx|status
Issue-Related: 20261130T072656Z-cognito-idp-validation-constants-diverge-wrong-username-grammar.md
Issue-Commit: e7974a000c95458c304a635536e504b1bf113dcc

# cognito-idp CUSTOM_AUTH trigger-gate and provisioned-limit writes diverge: wrong error identity and a refused in-range value (3 causes)

> _Note: this issue was identified against the code base at commit `e7974a000c95458c304a635536e504b1bf113dcc`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AdminInitiateAuth

## Description
3 net-new root causes in the cognito-idp service crate, each grounded in one wire-replay divergence cluster the replay report marks neither ALREADY FILED (no stub_path) nor OWNED (empty owned_by). All three are cognito-idp, so they are bundled; a fixer must close all THREE before submitting.

Cause 1 of 3: AdminInitiateAuth with AuthFlow=CUSTOM_AUTH against a pool that has no DefineAuthChallenge Lambda trigger is refused with the wrong error identity and an emulator-authored message.
AWS: Smithy (services/service-com-amazonaws-cognitoidentityprovider-awscognitoidentityproviderservice) AdminInitiateAuth takes UserPoolId (required), ClientId (required), AuthFlow (AuthFlowType, required) and models BOTH InvalidParameterException(400) and InvalidUserPoolConfigurationException(400) among its errors; the AuthFlow member's own documentation describes CUSTOM_AUTH as "Custom authentication with Lambda triggers". The model does not say which of the two errors covers a missing trigger, so for the error identity and message this is recorded behavior only: AWS answers HTTP 400 with $.__type = "InvalidParameterException" and $.message = "Custom auth lambda trigger is not configured for the user pool." — that whole sentence is FIXED text with NO variable part (it names neither the pool, the client nor the trigger), so it must be reproduced verbatim. The x-amzn-errortype header must name the same error type the body's $.__type names (the fixture asserts only the header's shape, not a literal value, so the requirement is the type name, not any suffix a particular recording carries). In the recording the app client does permit the flow — the immediately preceding DescribeUserPoolClient reports ExplicitAuthFlows containing ALLOW_CUSTOM_AUTH alongside ALLOW_ADMIN_USER_PASSWORD_AUTH — so this refusal is specifically the pool-level "no DefineAuthChallenge trigger" gate and not a client-flow gate.
Emulator: answers HTTP 400 (so the status is right) but with $.__type = "InvalidUserPoolConfigurationException", $.message = "User pool does not have the DefineAuthChallenge Lambda trigger configured." and x-amzn-errortype = "InvalidUserPoolConfigurationException:". Both the error code and the full message text are the emulator's own wording.
Why: a client relying on AWS's behavior branches on the error code, not on prose. Every AWS SDK maps $.__type / x-amzn-errortype onto a distinct modelled exception type, so a caller that catches InvalidParameterException (the type AWS raises here, and the type the SDK's CUSTOM_AUTH examples and retry/fallback logic are written against) does not catch the emulator's InvalidUserPoolConfigurationException at all — the call escapes as an unhandled exception instead of taking the "custom auth not configured, fall back to USER_SRP_AUTH" path. Conversely, code that treats InvalidUserPoolConfigurationException as a hard pool-is-broken condition (AWS raises it for things like a missing SMS role) is driven down an unrecoverable path by a condition AWS reports as a plain bad parameter. The reworded message also breaks anything that surfaces or asserts on AWS's text.
Fix: the error selection in the CUSTOM_AUTH branch of the AdminInitiateAuth handler of the cognito-idp service crate (the pre-flight gate that checks the pool's DefineAuthChallenge trigger before starting the custom-auth challenge chain) — it must raise InvalidParameterException with AWS's fixed message, and the serializer must stamp that type into both $.__type and x-amzn-errortype. Related, does NOT cover this: open issue 20261025T014422Z-apigateway-cognito-idp-lambda-the-defineauthchallenge-trigger-chain.md and open issue 20261024T114943Z-cognito-idp-lambda-the-pool-s-jwks-document.md both describe CUSTOM_AUTH answering NotImplemented — the operation now answers, with the wrong refusal identity, which neither issue asserts and whose replay key neither carries.
Traces: cognito-idp-admin-initiate-auth-custom-auth-without-trigger-error#task#6.

Cause 2 of 3: the same wrong refusal identity on the non-admin entry point, InitiateAuth.
AWS: Smithy InitiateAuth takes AuthFlow (required), ClientId (required) and likewise models both InvalidParameterException(400) and InvalidUserPoolConfigurationException(400). Recorded behavior only: with AuthFlow=CUSTOM_AUTH against the same pool, AWS answers HTTP 400, $.__type = "InvalidParameterException", $.message = "Custom auth lambda trigger is not configured for the user pool." — identical fixed text, no variable part — and an x-amzn-errortype naming that same type.
Emulator: HTTP 400 with $.__type = "InvalidUserPoolConfigurationException", $.message = "User pool does not have the DefineAuthChallenge Lambda trigger configured.", x-amzn-errortype = "InvalidUserPoolConfigurationException:".
Why: same client consequence as Cause 1, on the unauthenticated/public path that browser and mobile SDKs actually use — the code path where a graceful fallback matters most, because there is no server-side operator to interpret the wrong exception type. It is listed as its own cause because InitiateAuth is a separate handler with its own gate: fixing AdminInitiateAuth alone leaves this one diverging.
Fix: the error selection in the CUSTOM_AUTH branch of the InitiateAuth handler of the cognito-idp service crate; if the two handlers share a trigger-precondition helper, the helper must return InvalidParameterException with AWS's message and both call sites must be re-replayed.
Traces: cognito-idp-admin-initiate-auth-custom-auth-without-trigger-error#task#7.

Cause 3 of 3: UpdateProvisionedLimit refuses a request AWS accepts, so an API_CATEGORY provisioned-limit write never succeeds and no Limit is returned.
AWS: Smithy UpdateProvisionedLimit takes LimitDefinition (LimitDefinitionType, required: LimitClass enum required + Attributes map required) and RequestedLimitValue (IntegerType, required, default 0), and returns Limit (LimitType, required) whose members LimitDefinition, ProvisionedLimitValue and FreeLimitValue are ALL required; its modelled errors are InvalidParameterException(400), NotAuthorizedException(403), ResourceNotFoundException(404), ServiceQuotaExceededException(400), TooManyRequestsException(429), InternalErrorException(500). Recorded behavior: for a well-formed LimitDefinition with LimitClass=API_CATEGORY and an Attributes Category key, a RequestedLimitValue inside the account's Service Quotas range is ACCEPTED — HTTP 200 with a fully populated Limit echoing the definition sent and reporting ProvisionedLimitValue equal to the requested value alongside the category's FreeLimitValue. The requirement is that shape and that acceptance rule; the particular category and integer in the recording (Category=UserRead, value 120) are the fixture's inputs and the account's free-tier rate, not part of the requirement.
Emulator: answers HTTP 400 and no Limit member at all, so the round trip never completes and the write that should have taken effect does not.
Why: a client relying on AWS's behavior cannot provision a limit at all on this category. Reconcilers, IaC providers and console "apply" flows re-send the desired rate on every pass and read Limit.ProvisionedLimitValue back to confirm convergence; against AWS that is a successful idempotent write, against the emulator it is a hard 400, so the deployment fails and the required output member is absent for anything that reads it. It also makes the genuine refusal class indistinguishable: a caller cannot tell "above the Service Quotas ceiling" (ServiceQuotaExceededException) from this 400, because the 400 arrives for an input AWS accepts.
Fix: the accept/refuse gate in the UpdateProvisionedLimit handler and the account-level provisioned-limit state of the cognito-idp service crate — an in-range RequestedLimitValue must be accepted, committed, and returned as a complete LimitType (LimitDefinition + ProvisionedLimitValue + FreeLimitValue). Related, does NOT cover this: open issue 20261204T113640Z-cognito-idp-updateprovisionedlimit-refuses-re-applying-the-limit.md describes the same refusal from the BEHAVIORAL corpus on Category=UserAuthentication and carries only a behavioral check id (Issue-Trace-Ids: cognito-idp.update-provisioned-limit-out-of-range-value-rejected) — it carries no wire replay key, and the replay report leaves this cluster's owned_by empty, so the fixture below is not re-run by that issue; open issue 20261204T010732Z-cognito-idp-getprovisionedlimit-omits-the-required-limit-provisionedlimitvalue.md and open issue 20261203T231632Z-cognito-idp-read-responses-publish-wrong-server-managed.md cover only the READ path's missing member and do not make this write succeed.
Traces: cognito-idp-provisioned-limit-round-trip#task#2.

## Evidence
Wire-corpus replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout: 2573/2695 steps passed (95.5%), 108 mismatched, 14 blocked, 63 divergence clusters. The three clusters below are the only ones with an empty stub_path AND an empty owned_by.

Cause 1 — fixture cognito-idp-admin-initiate-auth-custom-auth-without-trigger-error, step task#6, operation AdminInitiateAuth, verdict mismatch, status 400 -> 400:
  $.__type:   expected 'InvalidParameterException', got 'InvalidUserPoolConfigurationException'
  $.message:  expected 'Custom auth lambda trigger is not configured for the user pool.',
              got 'User pool does not have the DefineAuthChallenge Lambda trigger configured.'
  $headers.x-amzn-errortype: expected the error type AWS names (fixture asserts shape only), got 'InvalidUserPoolConfigurationException:'
  Message decomposition: AWS's text is entirely fixed — 'Custom auth lambda trigger is not configured for the user pool.' contains no name, id, value or limit taken from the request or from state. The emulator's text is a different sentence, not a different interpolation.
  Context from the same fixture: step task#5 DescribeUserPoolClient reports ExplicitAuthFlows containing ALLOW_CUSTOM_AUTH, so the app client permits the flow and the pool-level missing-trigger gate is what fires.

Cause 2 — fixture cognito-idp-admin-initiate-auth-custom-auth-without-trigger-error, step task#7, operation InitiateAuth, verdict mismatch, status 400 -> 400:
  $.__type:   expected 'InvalidParameterException', got 'InvalidUserPoolConfigurationException'
  $.message:  expected 'Custom auth lambda trigger is not configured for the user pool.',
              got 'User pool does not have the DefineAuthChallenge Lambda trigger configured.'
  $headers.x-amzn-errortype: expected the error type AWS names (fixture asserts shape only), got 'InvalidUserPoolConfigurationException:'

Cause 3 — fixture cognito-idp-provisioned-limit-round-trip, step task#2, operation UpdateProvisionedLimit, verdict mismatch, status 200 -> 400:
  status:   expected 200, got 400
  $.Limit:  expected {'LimitDefinition': {'LimitClass': 'API_CATEGORY', 'Attributes': {'Category': 'UserRead'}}, 'ProvisionedLimitValue': 120, 'FreeLimitValue': 120}, got None
  The requirement is the acceptance and the complete LimitType echoed back (LimitDefinition as sent, ProvisionedLimitValue == RequestedLimitValue, FreeLimitValue for that category). The literal 'UserRead' and 120 are this recording's request values and the account's free-tier rate; they are template fill, not part of the requirement.

Smithy citations used (services/service-com-amazonaws-cognitoidentityprovider-awscognitoidentityproviderservice/smithy-model/com-amazonaws-cognitoidentityprovider-awscognitoidentityproviderservice.json):
  AdminInitiateAuth input {UserPoolId required, ClientId required, AuthFlow AuthFlowType required}; errors include InvalidParameterException(400) and InvalidUserPoolConfigurationException(400). AuthFlow member doc: CUSTOM_AUTH = "Custom authentication with Lambda triggers".
  InitiateAuth input {AuthFlow required, ClientId required}; errors include InvalidParameterException(400) and InvalidUserPoolConfigurationException(400).
  UpdateProvisionedLimit input {LimitDefinition LimitDefinitionType required, RequestedLimitValue IntegerType required default 0}, output {Limit LimitType required}; LimitType members LimitDefinition/ProvisionedLimitValue/FreeLimitValue all required; LimitDefinitionType members LimitClass (enum, required) / Attributes (map, required); errors InvalidParameterException(400), NotAuthorizedException(403), ResourceNotFoundException(404), ServiceQuotaExceededException(400), TooManyRequestsException(429), InternalErrorException(500).

## Steps to Reproduce
0. Clone this checkout and boot the emulator built from it, then replay the wire corpus (trace set simparity-wire-aws-v1). The three diverging steps are, verbatim:
     cognito-idp-admin-initiate-auth-custom-auth-without-trigger-error#task#6  (Cause 1, representative)
     cognito-idp-admin-initiate-auth-custom-auth-without-trigger-error#task#7  (Cause 2)
     cognito-idp-provisioned-limit-round-trip#task#2                           (Cause 3)
   All three must pass before this issue is submitted as fixed.

1. Causes 1 and 2 — CUSTOM_AUTH with no DefineAuthChallenge trigger:
     import boto3
     idp = boto3.client('cognito-idp', endpoint_url=<emulator endpoint>)
     pool = idp.create_user_pool(PoolName='probe')['UserPool']          # no LambdaConfig at all
     client = idp.create_user_pool_client(
         UserPoolId=pool['Id'], ClientName='probe',
         ExplicitAuthFlows=['ALLOW_CUSTOM_AUTH', 'ALLOW_ADMIN_USER_PASSWORD_AUTH',
                            'ALLOW_REFRESH_TOKEN_AUTH'])['UserPoolClient']
     # confirm the client permits the flow (mirrors the fixture's task#5)
     idp.describe_user_pool_client(UserPoolId=pool['Id'], ClientId=client['ClientId'])
     # Cause 1
     idp.admin_initiate_auth(UserPoolId=pool['Id'], ClientId=client['ClientId'],
                             AuthFlow='CUSTOM_AUTH',
                             AuthParameters={'USERNAME': '<any username>'})
     # Cause 2
     idp.initiate_auth(ClientId=client['ClientId'], AuthFlow='CUSTOM_AUTH',
                       AuthParameters={'USERNAME': '<any username>'})
   Expected for both: HTTP 400, $.__type 'InvalidParameterException', $.message exactly
   'Custom auth lambda trigger is not configured for the user pool.', and x-amzn-errortype naming
   InvalidParameterException (so botocore raises idp.exceptions.InvalidParameterException).
   Observed for both: HTTP 400, $.__type 'InvalidUserPoolConfigurationException', $.message
   'User pool does not have the DefineAuthChallenge Lambda trigger configured.',
   x-amzn-errortype 'InvalidUserPoolConfigurationException:'.
   Regression guard: with a DefineAuthChallenge trigger configured, CUSTOM_AUTH must still start the
   challenge chain rather than refuse, and InvalidUserPoolConfigurationException must still be raised for
   the pool misconfigurations AWS does use it for.

2. Cause 3 — UpdateProvisionedLimit on an API_CATEGORY limit (account-level singleton, no setup):
     d = {'LimitClass': 'API_CATEGORY', 'Attributes': {'Category': 'UserRead'}}
     idp.update_provisioned_limit(LimitDefinition=d, RequestedLimitValue=<an in-range value>)
   Expected: HTTP 200 with Limit = {LimitDefinition: d, ProvisionedLimitValue: <the value sent>,
   FreeLimitValue: <that category's free rate>} — all three members present.
   Observed: HTTP 400 and no Limit member.
   Then confirm the write took effect: get_provisioned_limit(LimitDefinition=d) must report the value just
   applied. Repeat with other Category values (e.g. UserAuthentication, UserCreation) — the behavioral
   counterpart issue 20261204T113640Z records the same refusal on UserAuthentication, so the fix must not be
   category-specific. Regression guard: a RequestedLimitValue above the account's Service Quotas ceiling must
   still be refused ServiceQuotaExceededException and leave the limit in force unchanged, and an unknown
   API_CATEGORY category must still answer InvalidParameterException.

3. Re-replay the whole wire corpus and confirm the three step keys above pass and the other cognito-idp
   clusters (all of which are OWNED by existing issues) are unchanged.
