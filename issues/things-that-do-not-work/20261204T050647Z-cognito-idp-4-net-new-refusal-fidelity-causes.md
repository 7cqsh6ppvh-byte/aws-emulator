Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cognito-idp.create-user-pool-schema-min-length-past-131072-chars-rejected cognito-idp.ui-customization-image-file-over-100-kib-rejected cognito-idp.verify-user-attribute-invalid-parameter-rejected cognito-idp.sign-up-rejects-auto-verify-email-for-a-user-without-an-email
Issue-Shape-Id: com.amazonaws.cognitoidentityprovider#AWSCognitoIdentityProviderService
Issue-Key: cognito-idp.create-user-pool-schema-min-length-past-131072-chars-rejected|run#20|AssertionError|assert refusal == ("InvalidParameterException",
Issue-Key: cognito-idp.ui-customization-image-file-over-100-kib-rejected|run#17|AssertionError|assert got == ("InvalidParameterException", _TOO_LARGE), (
Issue-Key: cognito-idp.verify-user-attribute-invalid-parameter-rejected|run#14|AssertionError|assert got == (
Issue-Key: cognito-idp.sign-up-rejects-auto-verify-email-for-a-user-without-an-email|run#28|AssertionError|assert got == expected, f"SignUp with autoVerifyEmail and no email gave {got!r}"
Issue-Commit: f3f781280ad34fb1e04245a1ded3d55c983ff50d

# cognito-idp: 4 net-new refusal-fidelity causes — schema MinLength, UICustomization image limit, VerifyUserAttribute unset attribute, and PreSignUp autoVerifyEmail misclassified

> _Note: this issue was identified against the code base at commit `f3f781280ad34fb1e04245a1ded3d55c983ff50d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateUserPool

## Description
Four distinct root causes in the cognito-idp emulator, all grounded in failing behavioral checks that no open issue owns. Each cause must be closed before this issue is submitted.

=== Cause 1 of 4: CreateUserPool refuses an empty StringAttributeConstraints.MinLength with emulator-authored wording and the unprefixed attribute name ===
AWS: Smithy (com.amazonaws.cognitoidentityprovider): CreateUserPool.Schema -> SchemaAttributesListType @length(1,50) of SchemaAttributeType; SchemaAttributeType.StringAttributeConstraints -> StringAttributeConstraintsType, whose MinLength and MaxLength both target StringType @length(min 0, max 131072). An empty string therefore satisfies the wire constraint and reaches the service's own schema validation, which refuses the call with the modelled error InvalidParameterException (errorKind client, HTTP 400). The recorded response's message is "Invalid StringAttributeConstraintsType for schema attribute custom:dept". Its fixed text is "Invalid StringAttributeConstraintsType for schema attribute "; its single variable part is the attribute name AS COGNITO STORES IT, i.e. the request's SchemaAttributeType.Name with the service's prefix applied (custom:<Name> for a custom attribute, dev:<Name> when DeveloperOnlyAttribute is true) — the same prefixed form DescribeUserPool reports in SchemaAttributes. Note the sibling assertions in the same check pass: a 131072-character zero-padded MinLength is accepted and stored as its number, and a 131073-character one is refused with the standard validation-error message, so only the empty-value branch diverges.
Emulator: answers InvalidParameterException with 'Invalid schema attribute dept: MinLength must be a number'. Two divergences in one message: the fixed text is emulator-authored rather than AWS's "Invalid StringAttributeConstraintsType for schema attribute ", and the variable part is interpolated from the raw request Name instead of the stored, prefixed name.
Why: a client that branches on the refusal text (or that parses the attribute name out of it to point a user at the offending schema entry) cannot match AWS's wording, and the name it does extract is the unprefixed one, so it will not join against the SchemaAttributes DescribeUserPool returns. Operators and tests pinned to AWS's message classify this as an unknown failure.
Fix: CreateUserPool's schema validation in the cognito-idp handler — the branch that validates StringAttributeConstraintsType must emit AWS's message template and must apply the custom:/dev: prefix when naming the attribute.
Traces: cognito-idp.create-user-pool-schema-min-length-past-131072-chars-rejected

=== Cause 2 of 4: SetUICustomization's over-limit ImageFile refusal uses emulator-authored wording ===
AWS: Smithy: SetUICustomization.ImageFile is a blob @length(min 0, max 131072), so an image of 102401 bytes satisfies the wire constraint and reaches the service. The 100 KiB (102400-byte) logo ceiling is a service rule documented for hosted-UI classic branding, not a model constraint, and the recorded behavior shows exactly 102400 bytes accepted (GetUICustomization then reports an ImageUrl) and 102401 bytes refused with the modelled error InvalidParameterException (client, HTTP 400) and the message "The image must be less than 100KB." That message is entirely fixed text — it carries no value from the request or from state — and the refusal leaves the previously stored logo and its ImageUrl untouched.
Emulator: answers InvalidParameterException with 'Image file size exceeds maximum allowed size of 100KB' — the correct error code and status, but wholly emulator-authored text (and it drops AWS's trailing period).
Why: the limit is the same, so a client sees a refusal; but any client, SDK wrapper or test that matches on AWS's message to tell "logo too large" apart from the other InvalidParameterException causes of SetUICustomization (bad CSS, unknown ClientId) cannot do so.
Fix: SetUICustomization's validation in the cognito-idp handler — the ImageFile size check should raise InvalidParameterException with AWS's fixed message.
Related but separate: the same check's final assertion (that ImageUrl actually serves the stored bytes) is the already-open issue 20261129T131448Z-cognito-idp-uicustomization-imageurl-announces-a-cloudfront-net.md; this cause is only the refusal message, which that issue does not cover.
Traces: cognito-idp.ui-customization-image-file-over-100-kib-rejected

=== Cause 3 of 4: VerifyUserAttribute's unset-attribute refusal omits the attribute name and uses the wrong fixed text ===
AWS: Smithy: VerifyUserAttribute takes AccessToken, AttributeName (@length 1..32) and Code, and models InvalidParameterException (client, HTTP 400) among its errors. When the authenticated user has no value stored for the requested AttributeName, the recording shows AWS refuses before ever checking the code, with InvalidParameterException and the message "Unable to verify attribute: phone_number no value set to verify". Its fixed text is "Unable to verify attribute: " + " no value set to verify"; its single variable part is the AttributeName copied from the request. The control path confirms the ordering: for an attribute the user DOES have, the same call reaches the code check and is refused ExpiredCodeException "Invalid code provided, please request a code again.", and once the attribute is added the formerly-refused request reaches that same code check. The refusal must also leave no phone_number / phone_number_verified attribute behind.
Emulator: answers InvalidParameterException with 'Cannot verify an attribute that is not set' — right code and status, but emulator-authored fixed text that drops the AttributeName entirely, so the message no longer says WHICH attribute was unset.
Why: a client cannot tell from the refusal which attribute it must set first, and cannot match AWS's wording to distinguish this cause from VerifyUserAttribute's other InvalidParameterException causes. With multiple attributes in flight the message becomes non-actionable.
Fix: VerifyUserAttribute's validation in the cognito-idp handler — interpolate the requested AttributeName into AWS's message template.
Traces: cognito-idp.verify-user-attribute-invalid-parameter-rejected

=== Cause 4 of 4: SignUp misclassifies a PreSignUp reply that sets autoVerifyEmail with no email as a caller error ===
AWS: Smithy: SignUp models both InvalidLambdaResponseException and InvalidParameterException (both client, HTTP 400), and InvalidLambdaResponseException is documented as "thrown when Amazon Cognito encounters an invalid Lambda response." When a PreSignUp trigger answers response.autoVerifyEmail = true but the SignUp request carried no email attribute, the recording shows AWS refuses the SignUp with InvalidLambdaResponseException and the message "Email auto verified was set to true, but no email was provided during signup." — entirely fixed text, no request- or state-derived parts. The refused SignUp must leave no user behind (AdminGetUser then answers UserNotFoundException "User does not exist."), and re-sending the identical SignUp with an email attribute added succeeds and is auto-confirmed with email_verified = true. The positive control — the same trigger reply for a sign-up that DOES carry an email — already passes, so only the no-email branch diverges.
Emulator: answers InvalidParameterException with 'Cannot auto verify an attribute that is not set'. Both the error code and the message diverge.
Why: the error CLASS is the defect, not just the wording. InvalidLambdaResponseException tells the caller the pool's own Lambda trigger returned something the service could not apply — an operator/configuration fault to be fixed in the trigger code. InvalidParameterException tells the caller its OWN request was malformed. Clients that retry, alarm or route on that distinction (retrying caller errors, paging an owner on trigger-reply errors) take the wrong action, and SDK error-type dispatch never enters the InvalidLambdaResponseException branch at all.
Fix: the PreSignUp trigger-reply handling in the cognito-idp SignUp handler — validating the trigger's response.autoVerifyEmail against the submitted attributes must raise InvalidLambdaResponseException with AWS's message, not the request-validation error.
Traces: cognito-idp.sign-up-rejects-auto-verify-email-for-a-user-without-an-email

None of the four causes is named by any open issue. The closest open issues — 20261128T150754Z-cognito-idp-request-validation-refusal-messages-diverge-from.md and 20261130T072656Z-cognito-idp-refusals-for-collection-map-and-quota.md — carry a different set of replay keys and do not cover these operations.

## Evidence
Cause 1 — CreateUserPool, empty StringAttributeConstraints.MinLength on a custom String attribute named "dept":
  Expected: ('InvalidParameterException', 'Invalid StringAttributeConstraintsType for schema attribute custom:dept')
  Actual:   ('InvalidParameterException', 'Invalid schema attribute dept: MinLength must be a number')
  (AssertionError: an empty MinLength was refused with ('InvalidParameterException', 'Invalid schema attribute dept: MinLength must be a number'))
  Fixed text expected: "Invalid StringAttributeConstraintsType for schema attribute "; variable: the stored prefixed attribute name (custom:<Name>).

Cause 2 — SetUICustomization with a 102401-byte PNG (102400 bytes accepted immediately before):
  Expected: ('InvalidParameterException', 'The image must be less than 100KB.')
  Actual:   ('InvalidParameterException', 'Image file size exceeds maximum allowed size of 100KB')
  (AssertionError: a 102401-byte logo was answered with ('InvalidParameterException', 'Image file size exceeds maximum allowed size of 100KB'))
  The whole message is fixed text; nothing in it comes from the request.

Cause 3 — VerifyUserAttribute(AttributeName='phone_number') for a user holding only an email attribute:
  Expected: ('InvalidParameterException', 'Unable to verify attribute: phone_number no value set to verify')
  Actual:   ('InvalidParameterException', 'Cannot verify an attribute that is not set')
  (AssertionError: verifying a phone number the user lacks answered ('InvalidParameterException', 'Cannot verify an attribute that is not set'))
  Fixed text expected: "Unable to verify attribute: " ... " no value set to verify"; variable: the request's AttributeName. Control path (AttributeName the user has) correctly answers ExpiredCodeException 'Invalid code provided, please request a code again.'

Cause 4 — SignUp with no email attribute against a pool whose PreSignUp trigger returns autoConfirmUser=true and autoVerifyEmail=true:
  Expected: ('InvalidLambdaResponseException', 'Email auto verified was set to true, but no email was provided during signup.')
  Actual:   ('InvalidParameterException', 'Cannot auto verify an attribute that is not set')
  (AssertionError: SignUp with autoVerifyEmail and no email gave ('InvalidParameterException', 'Cannot auto verify an attribute that is not set'))
  Wrong error code (request-validation class instead of invalid-Lambda-response class) and wrong message; HTTP status 400 in both. Positive control (same trigger reply, email present) passes.

Smithy grounding used: CreateUserPool errors include InvalidParameterException (400); StringAttributeConstraintsType.MinLength/MaxLength target StringType @length(0,131072). SetUICustomization.ImageFile blob @length(0,131072); errors include InvalidParameterException (400). VerifyUserAttribute.AttributeName @length(1,32); errors include InvalidParameterException (400) and ExpiredCodeException (400). SignUp errors include BOTH InvalidLambdaResponseException (400) and InvalidParameterException (400); InvalidLambdaResponseException doc: "thrown when Amazon Cognito encounters an invalid Lambda response."

## Steps to Reproduce
Replay the four behavioral checks listed in trace_ids against the emulator.

Cause 1: CreateUserPool(PoolName=<unique>, UserPoolTier='LITE', Schema=[{Name:'dept', AttributeDataType:'String', Mutable:true, StringAttributeConstraints:{MinLength:'', MaxLength:'64'}}]) with botocore parameter_validation disabled. Observe the refusal code and message; expect InvalidParameterException 'Invalid StringAttributeConstraintsType for schema attribute custom:dept'. (Same call with MinLength of 131072 '0'-padded chars must succeed and store MinLength '1'.)

Cause 2: create a user pool, an app client and a prefix domain; wait for the domain to be ACTIVE. SetUICustomization(UserPoolId, ClientId, ImageFile=<PNG of exactly 102400 bytes>) — succeeds and GetUICustomization returns an ImageUrl. Then SetUICustomization with a PNG of exactly 102401 bytes; expect InvalidParameterException 'The image must be less than 100KB.' and the stored ImageUrl unchanged.

Cause 3: create a user pool and an app client with ALLOW_ADMIN_USER_PASSWORD_AUTH; AdminCreateUser with only an email attribute; AdminSetUserPassword(Permanent=true); AdminInitiateAuth ADMIN_USER_PASSWORD_AUTH to get an AccessToken. VerifyUserAttribute(AccessToken, AttributeName='email', Code='482913') -> ExpiredCodeException (control, passes). VerifyUserAttribute(AccessToken, AttributeName='phone_number', Code='482913') -> expect InvalidParameterException 'Unable to verify attribute: phone_number no value set to verify', and AdminGetUser must still show no phone_number / phone_number_verified.

Cause 4: create a Lambda whose handler sets event['response']['autoConfirmUser']=True and event['response']['autoVerifyEmail']=True; attach it as the pool's PreSignUp trigger (with lambda:InvokeFunction permission for cognito-idp.amazonaws.com); create an app client with ALLOW_USER_PASSWORD_AUTH. SignUp with an email attribute -> UserConfirmed true and email_verified 'true' (control). SignUp with NO UserAttributes -> expect InvalidLambdaResponseException 'Email auto verified was set to true, but no email was provided during signup.'; AdminGetUser for that username must answer UserNotFoundException 'User does not exist.'; re-running the same SignUp with an email attribute must then succeed.
