Issue-Source: trace-sweep-divergence
Issue-Trace: cognito-idp-create-user-pool-client-callback-url-length
Issue-Step: task#2
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: cognito-idp-create-user-pool-client-callback-url-length cognito-idp-create-user-pool-client-oauth-flow-values cognito-idp-get-client-token-scope-length cognito-idp-terms-link-value-length-bounds cognito-idp-admin-create-user-attribute-value-length cognito-idp-update-user-pool-client-allowed-scopes-bound cognito-idp-log-delivery-s3-bucket-arn-length-bounds
Issue-Shape-Id: com.amazonaws.cognitoidentityprovider#AWSCognitoIdentityProviderService
Issue-Key: cognito-idp|CreateUserPoolClient|4xx->4xx|$.message
Issue-Key: cognito-idp|GetClientToken|4xx->4xx|$.message
Issue-Key: cognito-idp|CreateTerms|4xx->4xx|$.message
Issue-Key: cognito-idp|AdminCreateUser|4xx->4xx|$.message
Issue-Key: cognito-idp|UpdateUserPoolClient|4xx->4xx|$.message
Issue-Key: cognito-idp|SetLogDeliveryConfiguration|4xx->4xx|$.message
Issue-Commit: ea897784f02eb69bf7d54f9423044516cc9cafdb

# cognito-idp refusals for collection, map and quota constraints use the wrong message shape

> _Note: this issue was identified against the code base at commit `ea897784f02eb69bf7d54f9423044516cc9cafdb`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateUserPoolClient

## Description
This bundle carries 6 CAUSES: three where a constraint on a LIST or MAP element is reported against the element rather than against the container, and three where a semantic/quota check is reported with an emulator-authored message instead of AWS's own.

Cause 1 of 6: CreateUserPoolClient reports a CallbackURLs element failure against the element, unwrapped.
AWS: Smithy: CreateUserPoolClient.CallbackURLs -> CallbackURLsListType (@length 0..100) of RedirectUrlType (@length 1..1024, @pattern ^[\p{L}\p{M}\p{S}\p{N}\p{P}]+$); error InvalidParameterException, HTTP 400. AWS names the CONTAINER member, quotes the whole list in brackets, and WRAPS the element's constraint set: "1 validation error detected: Value '[<url>]' at 'callbackURLs' failed to satisfy constraint: Member must satisfy constraint: [Member must have length less than or equal to 1024, Member must have length greater than or equal to 1, Member must satisfy regular expression pattern: [\p{L}\p{M}\p{S}\p{N}\p{P}]+]". Fixed text: the template, "Member must satisfy constraint: [", the three constraint sentences and the bracketing; variable: the list contents, the member name, the bounds and the pattern. Note AWS lists ALL THREE element constraints, not just the one that failed.
Emulator: names the element value directly - "1 validation error detected: Value '<url>' at 'callbackURLs' failed to satisfy constraint: ..." - with no bracketed list value and no wrapped constraint set.
Why: a client that locates the offending element by parsing the bracketed list, or that reads the full element constraint set out of the refusal, gets neither.
Fix: CreateUserPoolClient's validation layer - report list-element constraint failures against the container member with AWS's wrapped constraint-set rendering.
Traces: cognito-idp-create-user-pool-client-callback-url-length#task#2 (also #task#3, cognito-idp-create-user-pool-client-oauth-flow-values#task#2, #task#3).

Cause 2 of 6: GetClientToken reports a Scopes element failure against 'scopes.1.member'.
AWS: Smithy: ScopeListType (@length 0..50) of ScopeType (@length 1..256, @pattern ^[\x21\x23-\x5B\x5D-\x7E]+$). Message: "1 validation error detected: Value '[<scope>]' at 'scopes' failed to satisfy constraint: Member must satisfy constraint: [Member must have length less than or equal to 256, Member must have length greater than or equal to 1, Member must satisfy regular expression pattern: [\x21\x23-\x5B\x5D-\x7E]+]".
Emulator: "1 validation error detected: Value '<scope>' at 'scopes.1.member' failed to satisfy constraint: Member must have length less than or equal to 256" - element path, unbracketed value, single constraint.
Why: as Cause 1; additionally the member path 'scopes.1.member' is not a path AWS ever emits for this shape, so path-based error routing misfires.
Fix: GetClientToken's scopes validation.
Traces: cognito-idp-get-client-token-scope-length#task#5 (also #task#6).

Cause 3 of 6: CreateTerms reports a Links MAP VALUE failure without AWS's map-value wrapper.
AWS: Smithy: CreateTerms.Links map; the value constraint is reported as "1 validation error detected: Value '{<key>=<value>}' at 'links' failed to satisfy constraint: Map value must satisfy constraint: [Member must have length less than or equal to 1024, Member must have length greater than or equal to 1, Member must satisfy regular expression pattern: ^[\p{L}\p{M}\p{S}\p{N}\p{P}]+$]". Fixed text includes the distinct lead-in "Map value must satisfy constraint: [" and the braced key=value rendering of the map; variable: the map contents, the bounds and the pattern (quoted here WITH its anchors).
Emulator: emits the bare value with no braces and no "Map value must satisfy constraint" wrapper.
Why: a client cannot tell from the emulator's refusal whether the key or the value was at fault, and the AWS-specific map-value wording is absent.
Fix: CreateTerms' links validation - add the map-value constraint rendering.
Traces: cognito-idp-terms-link-value-length-bounds#task#3.

Cause 4 of 6: AdminCreateUser reports an over-length custom attribute value as a generic framework validation error.
AWS: recorded behavior only - the length of a user attribute value is a SCHEMA check, not an input-shape check, so AWS answers HTTP 400 InvalidParameterException with its own sentence: "The value of the attribute custom:memo must have a length less than or equal to 2048 characters". Fixed text: "The value of the attribute ", " must have a length less than or equal to ", " characters"; variable: the attribute name from the request and the limit from the pool's schema (StringAttributeConstraints.MaxLength, defaulting to 2048).
Emulator: answers the generic "1 validation error detected: Value '<the whole 2049-character value>' at ... failed to satisfy constraint: ..." form instead.
Why: a client cannot tell which schema attribute exceeded its configured MaxLength, and the response needlessly echoes the entire rejected attribute value.
Fix: AdminCreateUser's attribute-schema validation - enforce per-attribute MaxLength in the handler and emit AWS's schema-attribute sentence.
Traces: cognito-idp-admin-create-user-attribute-value-length#task#4.

Cause 5 of 6: UpdateUserPoolClient reports the 50-scope quota as a generic validation error.
AWS: Smithy: AllowedOAuthScopes -> ScopeListType @length max 50; AWS reports exceeding it as HTTP 400 InvalidParameterException "The limit for user pool total allowed oauth scopes is: 50." Fixed text: "The limit for user pool total allowed oauth scopes is: " and the trailing period; variable: the limit.
Emulator: emits "1 validation error detected: Value '[<all 51+ scopes>]' at ... failed to satisfy constraint: ...", echoing the entire scope list.
Why: the quota refusal is not recognisable as a quota refusal, and the message grows with the request instead of naming the limit.
Fix: UpdateUserPoolClient's AllowedOAuthScopes validation.
Traces: cognito-idp-update-user-pool-client-allowed-scopes-bound#task#4.

Cause 6 of 6: SetLogDeliveryConfiguration refuses a malformed S3 bucket ARN with its own message.
AWS: recorded behavior only. HTTP 400 InvalidParameterException with message "Invalid ARN, please check the arn : <the submitted ARN>" - fixed text "Invalid ARN, please check the arn : " (note the space before the colon), variable: the ARN from the request.
Emulator: HTTP 400 with message 'Invalid destination in the input.' - an emulator-authored sentence that names neither the ARN nor that it is an ARN problem.
Why: a client cannot tell which of the configuration's destinations was rejected or why, so a multi-destination log-delivery configuration cannot be repaired from the refusal.
Fix: SetLogDeliveryConfiguration's destination validation.
Traces: cognito-idp-log-delivery-s3-bucket-arn-length-bounds#task#4.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout. All six causes are $.message value_mismatch at HTTP 400 (both sides 400) with the correct __type.

Cause 1 (representative, cognito-idp-create-user-pool-client-callback-url-length#task#2):
  expected "1 validation error detected: Value '[https://example.com/ccc...d]' at 'callbackURLs' failed to satisfy constraint: Member must satisfy constraint: [Member must have length less than or equal to 1024, Member must have length greater than or equal to 1, Member must satisfy regular expression pattern: [\p{L}\p{M}\p{S}\p{N}\p{P}]+]"
  actual   "1 validation error detected: Value 'https://example.com/ccc...' at 'callbackURLs' failed to satisfy constraint: ..." (no brackets, no wrapped constraint set)

Cause 2: expected "Value '[...]' at 'scopes' ... Member must satisfy constraint: [length<=256, length>=1, pattern [\x21\x23-\x5B\x5D-\x7E]+]"; actual "Value '...' at 'scopes.1.member' ... Member must have length less than or equal to 256".
Cause 3: expected "Value '{cognito:default=https://example.com/terms/tt...}' at 'links' ... Map value must satisfy constraint: [...]"; actual the unbraced bare value with no map-value wrapper.
Cause 4: expected 'The value of the attribute custom:memo must have a length less than or equal to 2048 characters'; actual the generic "1 validation error detected: Value 'nnnn...' at ..." form.
Cause 5: expected 'The limit for user pool total allowed oauth scopes is: 50.'; actual "1 validation error detected: Value '[sim2real-probe-idp-api-998e6420/r01, ... /r50, ...]' at ...".
Cause 6: expected 'Invalid ARN, please check the arn : arn:aws:s3:::bbbb...'; actual 'Invalid destination in the input.'

Smithy cross-check: ScopeListType @length max 50 of ScopeType @length 1..256 @pattern ^[\x21\x23-\x5B\x5D-\x7E]+$; CreateUserPoolClient.CallbackURLs -> CallbackURLsListType @length 0..100; CreateUserPoolClient/UpdateUserPoolClient both model AllowedOAuthScopes -> ScopeListType.

## Steps to Reproduce
1. Clone the repo and boot the emulator built from it.
2. Cause 1: replay cognito-idp-create-user-pool-client-callback-url-length step task#2 - CreateUserPoolClient with a CallbackURLs entry longer than 1024 characters; diff $.message against the bracketed, wrapped form.
3. Cause 2: replay cognito-idp-get-client-token-scope-length step task#5.
4. Cause 3: replay cognito-idp-terms-link-value-length-bounds step task#3.
5. Cause 4: replay cognito-idp-admin-create-user-attribute-value-length step task#4 - AdminCreateUser with custom:memo of 2049 characters.
6. Cause 5: replay cognito-idp-update-user-pool-client-allowed-scopes-bound step task#4 - UpdateUserPoolClient with 51 AllowedOAuthScopes.
7. Cause 6: replay cognito-idp-log-delivery-s3-bucket-arn-length-bounds step task#4 - SetLogDeliveryConfiguration with an over-long S3 bucket ARN.
