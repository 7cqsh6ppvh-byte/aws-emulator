Issue-Source: trace-sweep-divergence
Issue-Trace: admin-get-user-username-validation-errors
Issue-Step: task#4
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: admin-get-user-username-validation-errors cognito-idp-add-user-to-group-username-whitespace-refused cognito-idp-admin-get-user-auth-factors-username-constraints cognito-idp-admin-list-user-auth-events-constraint-refusals cognito-idp-auth-event-feedback-token-standard-base64-refused cognito-idp-confirm-forgot-password-secret-hash-grammar confirm-forgot-password-whitespace-inputs-rejected cognito-idp-token-reads-malformed-input get-user-auth-factors-access-token-validation-errors
Issue-Shape-Id: com.amazonaws.cognitoidentityprovider#AWSCognitoIdentityProviderService
Issue-Key: cognito-idp|AdminGetUser|4xx->4xx|$.message
Issue-Key: cognito-idp|AdminAddUserToGroup|4xx->4xx|$.message
Issue-Key: cognito-idp|AdminGetUserAuthFactors|4xx->4xx|$.message
Issue-Key: cognito-idp|AdminListUserAuthEvents|4xx->4xx|$.message
Issue-Key: cognito-idp|UpdateAuthEventFeedback|4xx->4xx|$.message
Issue-Key: cognito-idp|ConfirmForgotPassword|4xx->4xx|$.message
Issue-Key: cognito-idp|GetUser|4xx->4xx|$.message
Issue-Key: cognito-idp|GetUserAuthFactors|4xx->4xx|$.message
Issue-Commit: ea897784f02eb69bf7d54f9423044516cc9cafdb

# cognito-idp validation refusals echo the plaintext of sensitive members AWS redacts

> _Note: this issue was identified against the code base at commit `ea897784f02eb69bf7d54f9423044516cc9cafdb`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AdminGetUser

## Description
This bundle carries 8 CAUSES, all rooted in the same missing redaction rule, each on a distinct operation/member and each to be closed.

SHARED RULE. AWS's cognito-idp ValidationException template is "<N> validation error(s) detected: Value '<value>' at '<memberPath>' failed to satisfy constraint: <constraint sentence>" (HTTP 400, __type InvalidParameterException). For a member whose target shape carries the Smithy @sensitive trait, AWS SUPPRESSES the value and emits the value-less form "Value at '<memberPath>' failed to satisfy constraint: ...". Fixed text: "N validation error detected: ", "Value at '", "' failed to satisfy constraint: ", "Member must satisfy regular expression pattern: ", "Member must have length less than or equal to ". Variable: the member path, the pattern source and the numeric bound - never the value, for a @sensitive member.

EMULATOR (all eight causes). The formatter has no @sensitive branch: it interpolates the submitted plaintext for these members too, emitting "Value '<plaintext>' at '<memberPath>' ...". Status 400 and __type are correct; the message carries the secret.

WHY. Two separate harms. (1) Fidelity: any client asserting on or parsing AWS's value-less message for a sensitive member sees a different string. (2) Disclosure: the emulator writes a caller's username, HMAC secret hash, auth-event feedback token and full bearer access token into a 400 response body, which flows into client logs, proxies and CI artefacts. AWS deliberately does not, which is what the @sensitive trait encodes.

FIX. The cognito-idp request-validation layer's ValidationException message formatter: consult the target shape's @sensitive trait and emit the value-less "Value at '<path>'" form for sensitive members, instead of always interpolating the value.

Cause 1 of 8: AdminGetUser, username over the length bound.
AWS: Smithy: AdminGetUser.Username -> UsernameType @length min 1 max 128, @pattern ^[\p{L}\p{M}\p{S}\p{N}\p{P}]+$, @sensitive. Message: "1 validation error detected: Value at 'username' failed to satisfy constraint: Member must have length less than or equal to 128".
Emulator: "1 validation error detected: Value '<the 129+ character username>' at 'username' failed to satisfy constraint: Member must have length less than or equal to 128".
Traces: admin-get-user-username-validation-errors#task#4 (also #task#5).

Cause 2 of 8: AdminAddUserToGroup, username failing @pattern.
AWS: Smithy: UsernameType, @sensitive. Message: "1 validation error detected: Value at 'username' failed to satisfy constraint: Member must satisfy regular expression pattern: [\p{L}\p{M}\p{S}\p{N}\p{P}]+".
Emulator: same sentence with "Value '<the submitted username>' at 'username'".
Traces: cognito-idp-add-user-to-group-username-whitespace-refused#task#4.

Cause 3 of 8: AdminGetUserAuthFactors, username over the length bound.
AWS: Smithy: UsernameType @length max 128, @sensitive. Message: "1 validation error detected: Value at 'username' failed to satisfy constraint: Member must have length less than or equal to 128".
Emulator: interpolates the username.
Traces: cognito-idp-admin-get-user-auth-factors-username-constraints#task#5 (also #task#6).

Cause 4 of 8: AdminListUserAuthEvents, username failing @pattern.
AWS: Smithy: UsernameType, @sensitive. Message: "1 validation error detected: Value at 'username' failed to satisfy constraint: Member must satisfy regular expression pattern: [\p{L}\p{M}\p{S}\p{N}\p{P}]+".
Emulator: interpolates the username.
Traces: cognito-idp-admin-list-user-auth-events-constraint-refusals#task#5.

Cause 5 of 8: UpdateAuthEventFeedback, feedbackToken failing @pattern.
AWS: Smithy: FeedbackToken -> TokenModelType @pattern ^[A-Za-z0-9-_=.]+$, @sensitive. Message: "1 validation error detected: Value at 'feedbackToken' failed to satisfy constraint: Member must satisfy regular expression pattern: [A-Za-z0-9-_=.]+".
Emulator: interpolates the feedback token verbatim.
Traces: cognito-idp-auth-event-feedback-token-standard-base64-refused#task#3.

Cause 6 of 8: ConfirmForgotPassword, secretHash failing @pattern.
AWS: Smithy: SecretHashType @length min 1 max 128, @pattern ^[\w+=/]+$, @sensitive. Message: "1 validation error detected: Value at 'secretHash' failed to satisfy constraint: Member must satisfy regular expression pattern: [\w+=/]+".
Emulator: interpolates the submitted secret hash.
Traces: cognito-idp-confirm-forgot-password-secret-hash-grammar#task#6 (also #task#7 and confirm-forgot-password-whitespace-inputs-rejected#task#6).

Cause 7 of 8: GetUser, accessToken failing @pattern.
AWS: Smithy: GetUser.AccessToken -> TokenModelType @pattern ^[A-Za-z0-9-_=.]+$, @sensitive. Message: "1 validation error detected: Value at 'accessToken' failed to satisfy constraint: Member must satisfy regular expression pattern: [A-Za-z0-9-_=.]+".
Emulator: interpolates the submitted token.
Traces: cognito-idp-token-reads-malformed-input#task#7.

Cause 8 of 8: GetUserAuthFactors, accessToken failing @pattern.
AWS: as Cause 7. Message: "1 validation error detected: Value at 'accessToken' failed to satisfy constraint: Member must satisfy regular expression pattern: [A-Za-z0-9-_=.]+".
Emulator: interpolates the whole JWT access token (header.payload.signature) into the 400 body.
Traces: get-user-auth-factors-access-token-validation-errors#task#7.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout. Every cause is a $.message value_mismatch at the recorded HTTP 400 with the correct __type InvalidParameterException; the delta is the presence of the sensitive value.

Representative (AdminGetUser, admin-get-user-username-validation-errors#task#4):
  expected "1 validation error detected: Value at 'username' failed to satisfy constraint: Member must have length less than or equal to 128"
  actual   "1 validation error detected: Value 'sim2real-probe-username-held-at-the-documented-length-limit-xxxx8d2786728e20f980a3ea4f81061698ac4dcecf659341acbf45f14b62b0665a35z' at 'username' failed to satisfy constraint: Member must have length less than or equal to 128"

Cause 8 (get-user-auth-factors-access-token-validation-errors#task#7) shows the disclosure most sharply: expected "Value at 'accessToken' ...", actual echoes the complete signed JWT ('eyJhbGciOiJSUzI1NiIs...BbuDQw ') inside the error message.

Smithy confirms the redaction trigger: UsernameType, ClientIdType, SecretHashType and TokenModelType all carry @sensitive. The emulator renders non-sensitive members correctly (cognito-idp-attribute-verification-name-grammar#task#6 quotes attributeName on both sides), so the defect is specifically the absent @sensitive branch.

## Steps to Reproduce
1. Clone the repo and boot the emulator built from it.
2. Replay fixture admin-get-user-username-validation-errors, step task#4: AdminGetUser with a Username of 129+ characters.
3. Observe HTTP 400 / InvalidParameterException whose $.message interpolates the username, where AWS emits "Value at 'username' failed to satisfy constraint: Member must have length less than or equal to 128".
4. Replay get-user-auth-factors-access-token-validation-errors step task#7 (GetUserAuthFactors with a malformed AccessToken) and confirm the full bearer token appears in the 400 body.
5. Repeat for each fixture/step in trace_ids and diff $.message against the value-less form above.
