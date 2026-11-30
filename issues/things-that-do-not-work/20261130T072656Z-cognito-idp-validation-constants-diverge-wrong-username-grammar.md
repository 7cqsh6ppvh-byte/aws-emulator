Issue-Source: trace-sweep-divergence
Issue-Trace: cognito-idp-admin-delete-user-username-validation
Issue-Step: task#3
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: cognito-idp-admin-delete-user-username-validation cognito-idp-admin-set-user-settings-mfa-attribute-name-length cognito-idp-admin-sign-in-app-client-id-length-bounds cognito-idp-attribute-verification-name-grammar cognito-idp-delete-managed-login-branding-id-pattern cognito-idp-admin-respond-to-auth-challenge-name-outside-enum
Issue-Shape-Id: com.amazonaws.cognitoidentityprovider#AWSCognitoIdentityProviderService
Issue-Key: cognito-idp|AdminDeleteUser|4xx->4xx|$.__type
Issue-Key: cognito-idp|AdminDeleteUser|4xx->4xx|$.message
Issue-Key: cognito-idp|AdminDeleteUser|4xx->4xx|$headers.x-amzn-errortype
Issue-Key: cognito-idp|AdminSetUserSettings|4xx->4xx|$.message
Issue-Key: cognito-idp|AdminInitiateAuth|4xx->4xx|$.message
Issue-Key: cognito-idp|GetUserAttributeVerificationCode|4xx->4xx|$.message
Issue-Key: cognito-idp|DeleteManagedLoginBranding|4xx->4xx|$.message
Issue-Key: cognito-idp|AdminRespondToAuthChallenge|4xx->4xx|$.message
Issue-Commit: ea897784f02eb69bf7d54f9423044516cc9cafdb

# cognito-idp validation constants diverge: wrong username grammar refuses valid callers, wrong patterns and enum sets quoted

> _Note: this issue was identified against the code base at commit `ea897784f02eb69bf7d54f9423044516cc9cafdb`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AdminDeleteUser

## Description
This bundle carries 7 CAUSES. All concern the CONSTANT the emulator validates against and quotes back - a character class, a pattern's anchors, or an enum value set. Cause 1 additionally refuses a request AWS accepts, which is why the bundle is HIGH.

Cause 1 of 7: AdminDeleteUser refuses a username containing a space that AWS accepts.
AWS: recorded behavior only. The published model gives AdminDeleteUser.Username -> UsernameType @pattern ^[\p{L}\p{M}\p{S}\p{N}\p{P}]+$, but the recording shows the live service admitting 'sim2real-probe-member-98339289 spaced' past validation and answering HTTP 400 __type UserNotFoundException, message 'User does not exist.' - fixed text, no variable part. Cause 2 below shows the grammar the live service actually quotes for this member: [\p{L}\p{M}\p{S}\p{N}\p{P}\t\n\r \xa0\u3000]+, i.e. whitespace (tab, newline, carriage return, space, NBSP, ideographic space) is admitted.
Emulator: HTTP 400 __type InvalidParameterException, message "1 validation error detected: Value 'sim2real-probe-member-98339289 spaced' at 'username' failed to satisfy constraint: Member must satisfy regular expression pattern: [\p{L}\p{M}\p{S}\p{N}\p{P}]+", and header x-amzn-errortype 'InvalidParameterException:'.
Why: a caller deleting a user whose name contains a space is told the name is malformed instead of being told the user does not exist; existence probing, idempotent-delete and cleanup paths take the wrong branch, and the user is never deleted.
Fix: AdminDeleteUser's username validation - widen the username character class for this operation to the whitespace-admitting form, so the handler proceeds to the user lookup.
Traces: cognito-idp-admin-delete-user-username-validation#task#3.

Cause 2 of 7: AdminDeleteUser quotes the wrong username pattern (and orders the clauses differently).
AWS: recorded behavior only. For username = "": "2 validation errors detected: Value at 'username' failed to satisfy constraint: Member must satisfy regular expression pattern: [\p{L}\p{M}\p{S}\p{N}\p{P}\t\n\r \xa0\u3000]+; Value at 'username' failed to satisfy constraint: Member must have length greater than or equal to 1". Fixed text: the template and the two constraint sentences; variable: the pattern source and the bound. The value is absent because UsernameType is @sensitive.
Emulator: "2 validation errors detected: Value at 'username' failed to satisfy constraint: Member must have length greater than or equal to 1; Value at 'username' failed to satisfy constraint: Member must satisfy regular expression pattern: [\p{L}\p{M}\p{S}\p{N}\p{P}]+" - the quoted class omits the six whitespace code points, and the pattern clause is emitted after the length clause instead of before it.
Why: the message tells a client an incorrect grammar, so a client that reads the pattern out of the refusal to repair its input repairs it wrongly.
Fix: AdminDeleteUser's username validation constant and the clause ordering in its validation accumulator.
Traces: cognito-idp-admin-delete-user-username-validation#task#4 (also #task#5).

Cause 3 of 7: AdminSetUserSettings quotes a whitespace-admitting attributeName pattern where AWS quotes the narrow one.
AWS: recorded behavior only (the model's AttributeNameType is ^[\p{L}\p{M}\p{S}\p{N}\p{P}\t\n\r ]+$, but the live service quotes the narrow class here). Message: "2 validation errors detected: Value '' at 'mFAOptions.1.member.attributeName' failed to satisfy constraint: Member must have length greater than or equal to 1; Value '' at 'mFAOptions.1.member.attributeName' failed to satisfy constraint: Member must satisfy regular expression pattern: [\p{L}\p{M}\p{S}\p{N}\p{P}]+".
Emulator: quotes "[\p{L}\p{M}\p{S}\p{N}\p{P}\t\n\r ]+" and also drops the "''" value token (the empty-string renderer defect filed separately).
Why: the advertised grammar for MFAOptions attribute names is wider than the one actually enforced by AWS, so a client that trusts it sends names AWS rejects.
Fix: AdminSetUserSettings' MFAOptions validation constant.
Traces: cognito-idp-admin-set-user-settings-mfa-attribute-name-length#task#5 (also #task#6, #task#7).

Cause 4 of 7: AdminInitiateAuth quotes the wrong clientId pattern.
AWS: recorded behavior only (the model's ClientIdType is ^[\w+]+$; the live service quotes a hyphen-admitting class for this member). Message for clientId = "": "2 validation errors detected: Value '' at 'clientId' failed to satisfy constraint: Member must have length greater than or equal to 1; Value '' at 'clientId' failed to satisfy constraint: Member must satisfy regular expression pattern: [\w+-]+".
Emulator: quotes "[\w+]+" and drops the "''" value token.
Why: a client cannot tell from the refusal that a hyphen-bearing app client id is admissible on this operation.
Fix: AdminInitiateAuth's clientId validation constant.
Traces: cognito-idp-admin-sign-in-app-client-id-length-bounds#task#8.

Cause 5 of 7: GetUserAttributeVerificationCode quotes a whitespace-admitting attributeName pattern.
AWS: recorded behavior only. Message: "1 validation error detected: Value 'email\x0b' at 'attributeName' failed to satisfy constraint: Member must satisfy regular expression pattern: [\p{L}\p{M}\p{S}\p{N}\p{P}]+" - fixed template, variable value/member/pattern.
Emulator: identical except the quoted pattern is "[\p{L}\p{M}\p{S}\p{N}\p{P}\t\n\r ]+" (the model's AttributeNameType source).
Why: as Cause 3 - the refusal advertises a grammar wider than the enforced one.
Fix: GetUserAttributeVerificationCode's attributeName validation constant.
Traces: cognito-idp-attribute-verification-name-grammar#task#6 (also #task#7, #task#8).

Cause 6 of 7: DeleteManagedLoginBranding strips the ^ and $ anchors when quoting the pattern.
AWS: Smithy: ManagedLoginBrandingIdType @pattern ^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[4][0-9a-fA-F]{3}-[89abAB][0-9a-fA-F]{3}-[0-9a-fA-F]{12}$. AWS quotes the pattern source VERBATIM, anchors included: "1 validation error detected: Value '<the submitted id>' at 'managedLoginBrandingId' failed to satisfy constraint: Member must satisfy regular expression pattern: ^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[4][0-9a-fA-F]{3}-[89abAB][0-9a-fA-F]{3}-[0-9a-fA-F]{12}$".
Emulator: quotes the same source with the leading ^ and trailing $ removed.
Why: the emulator's message implies an unanchored match, i.e. that a UUIDv4 embedded in a longer string would be accepted; the real constraint is a whole-string match.
Fix: the pattern-clause renderer for this operation must emit the @pattern source unmodified rather than trimming anchors.
Traces: cognito-idp-delete-managed-login-branding-id-pattern#task#4 (also #task#5).

Cause 7 of 7: AdminRespondToAuthChallenge quotes an enum value set missing two members.
AWS: recorded behavior only (the model's ChallengeNameType lists 16 values; the live service enumerates 18 in this order): "1 validation error detected: Value 'NEW_PASSWORD_CHANGE' at 'challengeName' failed to satisfy constraint: Member must satisfy enum value set: [SELECT_CHALLENGE, SMS_MFA, NEW_PASSWORD_REQUIRED, ADMIN_NO_SRP_AUTH, SMS_OTP, MFA_SETUP, EMAIL_OTP, SOFTWARE_TOKEN_MFA, PASSWORD_SRP, EMAIL_MAGIC_LINK, DEVICE_PASSWORD_VERIFIER, MFA_BACKUP_CODE, SELECT_MFA_TYPE, CUSTOM_CHALLENGE, PASSWORD_VERIFIER, WEB_AUTHN, PASSWORD, DEVICE_SRP_AUTH]". Fixed text: the template plus "Member must satisfy enum value set: "; variable: the rejected value and the bracketed set.
Emulator: the same set with EMAIL_MAGIC_LINK and MFA_BACKUP_CODE absent (16 entries, order otherwise preserved).
Why: Hypothesis - the emulator's enum set is derived from the checked-in model rather than the two newer challenge names the service accepts, so a client that drives EMAIL_MAGIC_LINK or MFA_BACKUP_CODE is told, incorrectly, that the value is not a challenge name at all.
Fix: AdminRespondToAuthChallenge's challengeName enum set (and the shared ChallengeNameType value list behind it).
Traces: cognito-idp-admin-respond-to-auth-challenge-name-outside-enum#task#5 (also #task#6).

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout.

Cause 1 (representative, cognito-idp-admin-delete-user-username-validation#task#3), HTTP 400 both sides:
  $.__type expected 'UserNotFoundException', actual 'InvalidParameterException'
  $.message expected 'User does not exist.', actual "1 validation error detected: Value 'sim2real-probe-member-98339289 spaced' at 'username' failed to satisfy constraint: Member must satisfy regular expression pattern: [\p{L}\p{M}\p{S}\p{N}\p{P}]+"
  $headers.x-amzn-errortype actual 'InvalidParameterException:'

Cause 2: expected pattern clause "[\p{L}\p{M}\p{S}\p{N}\p{P}\t\n\r \xa0\u3000]+" emitted FIRST; actual "[\p{L}\p{M}\p{S}\p{N}\p{P}]+" emitted second.
Cause 3: expected "[\p{L}\p{M}\p{S}\p{N}\p{P}]+"; actual "[\p{L}\p{M}\p{S}\p{N}\p{P}\t\n\r ]+".
Cause 4: expected "[\w+-]+"; actual "[\w+]+".
Cause 5: expected "[\p{L}\p{M}\p{S}\p{N}\p{P}]+"; actual "[\p{L}\p{M}\p{S}\p{N}\p{P}\t\n\r ]+" (value 'email\x0b' quoted identically on both sides).
Cause 6: expected "^[0-9a-fA-F]{8}-...-[0-9a-fA-F]{12}$"; actual the same source with anchors stripped.
Cause 7: expected enum set has 18 entries including EMAIL_MAGIC_LINK and MFA_BACKUP_CODE; actual has 16.

Smithy cross-check: UsernameType ^[\p{L}\p{M}\p{S}\p{N}\p{P}]+$ @sensitive; AttributeNameType ^[\p{L}\p{M}\p{S}\p{N}\p{P}\t\n\r ]+$; ClientIdType ^[\w+]+$; ManagedLoginBrandingIdType anchored UUIDv4; ChallengeNameType 16 values.

## Steps to Reproduce
1. Clone the repo and boot the emulator built from it.
2. Cause 1: replay cognito-idp-admin-delete-user-username-validation step task#3 - AdminDeleteUser with a Username containing a space against an existing pool. Expect HTTP 400 UserNotFoundException 'User does not exist.'; observe InvalidParameterException with a pattern-failure message.
3. Cause 2: same fixture, step task#4 - AdminDeleteUser with Username ""; diff the quoted pattern and the clause order.
4. Cause 3: replay cognito-idp-admin-set-user-settings-mfa-attribute-name-length step task#5.
5. Cause 4: replay cognito-idp-admin-sign-in-app-client-id-length-bounds step task#8.
6. Cause 5: replay cognito-idp-attribute-verification-name-grammar step task#6.
7. Cause 6: replay cognito-idp-delete-managed-login-branding-id-pattern step task#4 and check for the ^/$ anchors in the quoted pattern.
8. Cause 7: replay cognito-idp-admin-respond-to-auth-challenge-name-outside-enum step task#5 and diff the bracketed enum set.
