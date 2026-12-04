Issue-Source: trace-sweep-divergence
Issue-Trace: add-client-secret-custom-value-beyond-word-characters-accepted
Issue-Step: task#4
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: add-client-secret-custom-value-beyond-word-characters-accepted admin-mfa-preference-after-pool-deletion cognito-idp-mfa-preference-unconfirmed-user cognito-idp-admin-create-user-long-validation-data-accepted cognito-idp-update-group-precedence-bounds
Issue-Shape-Id: com.amazonaws.cognitoidentityprovider#AWSCognitoIdentityProviderService
Issue-Key: cognito-idp|AddUserPoolClientSecret|2xx->4xx|$.ClientSecretDescriptor
Issue-Key: cognito-idp|AddUserPoolClientSecret|2xx->4xx|status
Issue-Key: cognito-idp|ListUserPoolClientSecrets|2xx->2xx|$.ClientSecrets[*]
Issue-Key: cognito-idp|AdminSetUserMFAPreference|2xx->4xx|$
Issue-Key: cognito-idp|AdminSetUserMFAPreference|2xx->4xx|status
Issue-Key: cognito-idp|AdminGetUser|2xx->2xx|$.PreferredMfaSetting
Issue-Key: cognito-idp|AdminGetUser|2xx->2xx|$.UserMFASettingList
Issue-Key: cognito-idp|AdminCreateUser|2xx->4xx|$.User
Issue-Key: cognito-idp|AdminCreateUser|2xx->4xx|status
Issue-Key: cognito-idp|AdminGetUser|2xx->4xx|$.Enabled
Issue-Key: cognito-idp|AdminGetUser|2xx->4xx|$.UserAttributes
Issue-Key: cognito-idp|AdminGetUser|2xx->4xx|$.UserCreateDate
Issue-Key: cognito-idp|AdminGetUser|2xx->4xx|$.UserLastModifiedDate
Issue-Key: cognito-idp|AdminGetUser|2xx->4xx|$.UserStatus
Issue-Key: cognito-idp|AdminGetUser|2xx->4xx|$.Username
Issue-Key: cognito-idp|AdminGetUser|2xx->4xx|status
Issue-Key: cognito-idp|UpdateGroup|2xx->4xx|$.Group
Issue-Key: cognito-idp|UpdateGroup|2xx->4xx|status
Issue-Commit: ea897784f02eb69bf7d54f9423044516cc9cafdb

# cognito-idp refuses admissible requests with HTTP 400, so the dependent reads never observe the object

> _Note: this issue was identified against the code base at commit `ea897784f02eb69bf7d54f9423044516cc9cafdb`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AddUserPoolClientSecret

## Description
This bundle carries 7 CAUSES: four requests the emulator refuses with HTTP 400 although AWS answers 200, and three dependent read paths that consequently report nothing. Each must be closed.

Cause 1 of 7: AddUserPoolClientSecret refuses a client secret value AWS accepts.
AWS: Smithy: AddUserPoolClientSecret returns a ClientSecretDescriptor (ClientSecretId, ClientSecretCreateDate, ClientSecretValue); the client-secret value is constrained by ClientSecretType @length 24..64, @pattern ^[\w+]+$, @sensitive. The recording shows AWS answering HTTP 200 for the submitted value, returning a ClientSecretDescriptor whose ClientSecretId is a generated identifier and whose ClientSecretCreateDate is a server timestamp.
Emulator: HTTP 400 and no ClientSecretDescriptor at all.
Why: a caller cannot add a second secret to an app client, so credential-rotation flows (add new secret, roll clients, remove old secret) are unreachable.
Fix: AddUserPoolClientSecret's validation - its custom-value acceptance rule is narrower than AWS's and rejects an admissible secret.
Traces: add-client-secret-custom-value-beyond-word-characters-accepted#task#4.

Cause 2 of 7: ListUserPoolClientSecrets reports only one secret because Cause 1 refused the second.
AWS: Smithy: ListUserPoolClientSecrets.ClientSecrets -> a list of ClientSecretListEntry (ClientSecretId, ClientSecretCreateDate). AWS answers 200 with BOTH secrets, the added one appearing as a second entry.
Emulator: HTTP 200 with $.ClientSecrets[1] missing.
Why: the state gap from Cause 1 is observable on the read path; a rotation client enumerating secrets never sees the new one. Listed as its own cause because closing Cause 1 must also make this list entry appear.
Fix: AddUserPoolClientSecret's state write (the list projection follows from it).
Traces: add-client-secret-custom-value-beyond-word-characters-accepted#task#6.

Cause 3 of 7: AdminSetUserMFAPreference refuses SMS_MFA for a user AWS accepts.
AWS: Smithy: AdminSetUserMFAPreference takes SMSMfaSettings (Enabled, PreferredMfa) and returns an EMPTY body with HTTP 200. The recording shows AWS accepting SMS_MFA as the preference and answering 200 with {}.
Emulator: HTTP 400, __type InvalidParameterException, message 'User does not have delivery config set to turn on SMS_MFA'.
Why: the emulator imposes a precondition (a verified SMS delivery configuration) that AWS does not apply at this call, so no caller can set an SMS MFA preference administratively; MFA-enrolment flows stop at this step.
Fix: AdminSetUserMFAPreference's handler - drop the SMS delivery-config precondition and record the preference.
Traces: admin-mfa-preference-after-pool-deletion#task#3 (also cognito-idp-mfa-preference-unconfirmed-user#task#4).

Cause 4 of 7: AdminGetUser omits the MFA projection because Cause 3 refused the preference.
AWS: Smithy: AdminGetUser output includes PreferredMfaSetting (string) and UserMFASettingList (list of string). AWS answers 200 with PreferredMfaSetting 'SMS_MFA' and UserMFASettingList ['SMS_MFA'] once the preference is set.
Emulator: HTTP 200 with both members absent.
Why: a client reading back the user's MFA state sees no MFA configured; listed separately because closing Cause 3 must also populate these two members.
Fix: AdminSetUserMFAPreference's state write and AdminGetUser's MFA projection.
Traces: admin-mfa-preference-after-pool-deletion#task#4 (also cognito-idp-mfa-preference-unconfirmed-user#task#5).

Cause 5 of 7: AdminCreateUser refuses a long ValidationData payload AWS accepts.
AWS: Smithy: AdminCreateUser.ValidationData -> AttributeListType of AttributeType whose Value is AttributeValueType @length 0..2048, @sensitive. The recording shows AWS answering HTTP 200 and returning a User whose Attributes contain the generated 'sub', Enabled=true, UserStatus 'FORCE_CHANGE_PASSWORD' and server-set UserCreateDate/UserLastModifiedDate.
Emulator: HTTP 400 with no User member.
Why: ValidationData is the documented channel for passing data to the pre-sign-up Lambda trigger; refusing a payload AWS accepts makes administrative user creation with trigger context impossible.
Fix: AdminCreateUser's ValidationData validation.
Traces: cognito-idp-admin-create-user-long-validation-data-accepted#task#2.

Cause 6 of 7: AdminGetUser 400s for the user Cause 5 never created.
AWS: HTTP 200 with Username, Enabled, UserAttributes (containing 'sub'), UserStatus 'FORCE_CHANGE_PASSWORD', UserCreateDate and UserLastModifiedDate.
Emulator: HTTP 400 with all six members absent.
Why: the whole flow after Cause 5 is unreachable. Listed separately because closing Cause 5 must also make this read answer 200.
Fix: AdminCreateUser's state write (this read follows from it).
Traces: cognito-idp-admin-create-user-long-validation-data-accepted#task#3.

Cause 7 of 7: UpdateGroup refuses Precedence at the top of its modeled range.
AWS: Smithy: UpdateGroup.Precedence -> PrecedenceType, an integer with @range min 0 and NO maximum. AWS answers HTTP 200 and returns the Group with Precedence echoed, plus GroupName, UserPoolId and server-set CreationDate/LastModifiedDate.
Emulator: HTTP 400 with no Group member.
Why: the emulator imposes an upper bound the model does not carry, so a caller that uses the top of the signed 32-bit integer range as a lowest-priority sentinel - a normal way to order group precedence - cannot update the group at all.
Fix: UpdateGroup's Precedence validation - enforce only @range min 0.
Traces: cognito-idp-update-group-precedence-bounds#task#9.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout.

Cause 1 (representative, add-client-secret-custom-value-beyond-word-characters-accepted#task#4):
  status expected 200, got 400
  $.ClientSecretDescriptor missing - expected a descriptor with ClientSecretId and ClientSecretCreateDate, got None

Cause 2 (same fixture, task#6): $.ClientSecrets[1] missing - expected a second ClientSecretListEntry, got None.
Cause 3 (admin-mfa-preference-after-pool-deletion#task#3): status expected 200, got 400; expected body {}, got {'__type': 'InvalidParameterException', 'message': 'User does not have delivery config set to turn on SMS_MFA'}.
Cause 4 (same fixture, task#4): $.PreferredMfaSetting missing (expected 'SMS_MFA'); $.UserMFASettingList missing (expected ['SMS_MFA']).
Cause 5 (cognito-idp-admin-create-user-long-validation-data-accepted#task#2): status expected 200, got 400; $.User missing.
Cause 6 (same fixture, task#3): status expected 200, got 400; $.Enabled, $.UserAttributes, $.UserCreateDate, $.UserLastModifiedDate, $.UserStatus, $.Username all missing.
Cause 7 (cognito-idp-update-group-precedence-bounds#task#9): status expected 200, got 400; $.Group missing (expected Precedence 2147483647 echoed).

Smithy cross-check: PrecedenceType is an integer with @range {min: 0} and no max, so no upper bound is modeled for Cause 7. AdminSetUserMFAPreference's output shape is empty, matching the expected {} body in Cause 3.

## Steps to Reproduce
1. Clone the repo and boot the emulator built from it.
2. Causes 1 and 2: replay add-client-secret-custom-value-beyond-word-characters-accepted steps task#4 then task#6 - AddUserPoolClientSecret with the fixture's custom secret value, then ListUserPoolClientSecrets; expect 200 and two entries.
3. Causes 3 and 4: replay admin-mfa-preference-after-pool-deletion steps task#3 then task#4 - AdminSetUserMFAPreference with SMSMfaSettings{Enabled:true,PreferredMfa:true}, then AdminGetUser; expect 200/{} then PreferredMfaSetting 'SMS_MFA'.
4. Causes 5 and 6: replay cognito-idp-admin-create-user-long-validation-data-accepted steps task#2 then task#3.
5. Cause 7: replay cognito-idp-update-group-precedence-bounds step task#9 - UpdateGroup with Precedence 2147483647; expect 200 with the Group echoed.
