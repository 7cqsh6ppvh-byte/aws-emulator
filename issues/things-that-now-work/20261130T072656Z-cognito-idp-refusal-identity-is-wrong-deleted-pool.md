Issue-Source: trace-sweep-divergence
Issue-Trace: cognito-idp-confirm-device-after-forget-and-deletion
Issue-Step: task#17
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: cognito-idp-confirm-device-after-forget-and-deletion cognito-idp-admin-forget-device-unknown-username-errors cognito-idp-admin-list-devices-after-pool-deletion cognito-idp-confirm-forgot-password-secret-hash-grammar cognito-idp-global-sign-out-on-deleted-pool cognito-idp-resend-confirmation-code-deleted-client cognito-idp-respond-to-auth-challenge-after-user-deleted cognito-idp-set-user-settings-after-user-pool-deleted delete-user-pool-domain-prefix-character-set verify-software-token-credential-forms
Issue-Shape-Id: com.amazonaws.cognitoidentityprovider#AWSCognitoIdentityProviderService
Issue-Key: cognito-idp|ConfirmDevice|4xx->4xx|$.__type
Issue-Key: cognito-idp|ConfirmDevice|4xx->4xx|$.message
Issue-Key: cognito-idp|ConfirmDevice|4xx->4xx|$headers.x-amzn-errortype
Issue-Key: cognito-idp|AdminForgetDevice|4xx->4xx|$.__type
Issue-Key: cognito-idp|AdminForgetDevice|4xx->4xx|$.message
Issue-Key: cognito-idp|AdminForgetDevice|4xx->4xx|$headers.x-amzn-errortype
Issue-Key: cognito-idp|AdminListDevices|4xx->4xx|$.__type
Issue-Key: cognito-idp|AdminListDevices|4xx->4xx|$headers.x-amzn-errortype
Issue-Key: cognito-idp|ConfirmForgotPassword|4xx->4xx|$.__type
Issue-Key: cognito-idp|ConfirmForgotPassword|4xx->4xx|$headers.x-amzn-errortype
Issue-Key: cognito-idp|GlobalSignOut|4xx->4xx|$.__type
Issue-Key: cognito-idp|GlobalSignOut|4xx->4xx|$.message
Issue-Key: cognito-idp|GlobalSignOut|4xx->4xx|$headers.x-amzn-errortype
Issue-Key: cognito-idp|ResendConfirmationCode|4xx->4xx|$.__type
Issue-Key: cognito-idp|ResendConfirmationCode|4xx->4xx|$.message
Issue-Key: cognito-idp|ResendConfirmationCode|4xx->4xx|$headers.x-amzn-errortype
Issue-Key: cognito-idp|RespondToAuthChallenge|4xx->4xx|$.__type
Issue-Key: cognito-idp|RespondToAuthChallenge|4xx->4xx|$.message
Issue-Key: cognito-idp|RespondToAuthChallenge|4xx->4xx|$headers.x-amzn-errortype
Issue-Key: cognito-idp|SetUserSettings|4xx->4xx|$.__type
Issue-Key: cognito-idp|SetUserSettings|4xx->4xx|$.message
Issue-Key: cognito-idp|SetUserSettings|4xx->4xx|$headers.x-amzn-errortype
Issue-Key: cognito-idp|DeleteUserPoolDomain|4xx->4xx|$.message
Issue-Key: cognito-idp|VerifySoftwareToken|4xx->4xx|$.__type
Issue-Key: cognito-idp|VerifySoftwareToken|4xx->4xx|$.message
Issue-Key: cognito-idp|VerifySoftwareToken|4xx->4xx|$headers.x-amzn-errortype
Issue-Related: 20261130T072656Z-cognito-idp-validation-refusals-echo-the-plaintext-of.md
Issue-Commit: ea897784f02eb69bf7d54f9423044516cc9cafdb

# cognito-idp refusal identity is wrong: deleted-pool, unknown-device and session checks pick the wrong error

> _Note: this issue was identified against the code base at commit `ea897784f02eb69bf7d54f9423044516cc9cafdb`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ConfirmDevice

## Description
This bundle carries 10 CAUSES. Each is a refusal the emulator answers with the WRONG error code and message at the recorded HTTP status - the shared pattern is that the emulator's refusal ladder checks the wrong thing first (token validity, or input grammar) instead of resolving the resource the way AWS does. All ten must be closed.

Cause 1 of 10: ConfirmDevice on a deleted user pool reports an invalid token instead of a missing pool.
AWS: Smithy: ConfirmDevice has modeled ResourceNotFoundException and NotAuthorizedException. AWS answers HTTP 400 __type ResourceNotFoundException, message 'User pool <userPoolId> does not exist.' - fixed text 'User pool ' and ' does not exist.', with the pool id taken from the access token's issuer.
Emulator: HTTP 400 __type NotAuthorizedException, message 'Invalid Access Token', header x-amzn-errortype 'NotAuthorizedException:'.
Why: the client is told its credentials are bad when the pool itself is gone, so it retries authentication forever instead of recreating the pool. This is the shared mis-ordering: the emulator validates the token before resolving the pool.
Fix: ConfirmDevice's handler - resolve the user pool named by the token BEFORE validating the token, and refuse with ResourceNotFoundException when it is absent.
Traces: cognito-idp-confirm-device-after-forget-and-deletion#task#17.

Cause 2 of 10: AdminForgetDevice reports the user missing when the DEVICE is missing.
AWS: Smithy: AdminForgetDevice has modeled ResourceNotFoundException (404-class, served 400 here) and UserNotFoundException. AWS checks the device first and answers HTTP 400 __type ResourceNotFoundException, message 'Device does not exist.' - entirely fixed text.
Emulator: HTTP 400 __type UserNotFoundException, message 'User does not exist.', header x-amzn-errortype 'UserNotFoundException:'.
Why: a client distinguishing a stale device key from a stale username branches wrongly - it re-resolves the user instead of re-registering the device.
Fix: AdminForgetDevice's refusal ordering - resolve the device before the user.
Traces: cognito-idp-admin-forget-device-unknown-username-errors#task#3.

Cause 3 of 10: AdminListDevices reports the pool missing where AWS reports the user missing.
AWS: recorded behavior only - the model binds ResourceNotFoundException to AdminListDevices but not UserNotFoundException, yet the live service answers HTTP 400 __type UserNotFoundException here.
Emulator: HTTP 400 __type ResourceNotFoundException, header x-amzn-errortype 'ResourceNotFoundException:'.
Why: the opposite mis-ordering to Cause 2 - the caller is told the pool is gone when AWS attributes the failure to the user, so cleanup logic deletes or recreates the wrong resource.
Fix: AdminListDevices' refusal ordering.
Traces: cognito-idp-admin-list-devices-after-pool-deletion#task#4.

Cause 4 of 10: ConfirmForgotPassword reports an expired code instead of a secret-hash configuration error.
AWS: Smithy: ConfirmForgotPassword has modeled InvalidParameterException and ExpiredCodeException. When a SecretHash is supplied for an app client that has no secret, AWS refuses on that ground first: HTTP 400 __type InvalidParameterException, message 'App client <clientId> is not configured for secret but secret hash was received' - fixed text 'App client ' and ' is not configured for secret but secret hash was received', with the app client id taken from the request.
Emulator: HTTP 400 __type ExpiredCodeException, message 'Invalid code provided, please request a code again.', header x-amzn-errortype 'ExpiredCodeException:'.
Why: the caller is told to request a new confirmation code when the real fault is that it should not be sending a SecretHash at all - a loop that never terminates.
Fix: ConfirmForgotPassword's refusal ordering - check the app client's secret configuration against the presence of SecretHash before validating the code.
Traces: cognito-idp-confirm-forgot-password-secret-hash-grammar#task#5.

Cause 5 of 10: GlobalSignOut on a deleted user pool reports an invalid token.
AWS: HTTP 400 __type ResourceNotFoundException, message 'User pool <userPoolId> does not exist.' - fixed text as Cause 1, pool id from the token's issuer.
Emulator: HTTP 400 __type NotAuthorizedException, message 'Invalid Access Token', header x-amzn-errortype 'NotAuthorizedException:'.
Why and Fix: as Cause 1, in GlobalSignOut's handler.
Traces: cognito-idp-global-sign-out-on-deleted-pool#task#15.

Cause 6 of 10: SetUserSettings on a deleted user pool reports an invalid token.
AWS: HTTP 400 __type ResourceNotFoundException, message 'User pool <userPoolId> does not exist.'
Emulator: HTTP 400 __type NotAuthorizedException, message 'Invalid Access Token', header x-amzn-errortype 'NotAuthorizedException:'.
Why and Fix: as Cause 1, in SetUserSettings' handler.
Traces: cognito-idp-set-user-settings-after-user-pool-deleted#task#13.

Cause 7 of 10: ResendConfirmationCode gives the wrong reason for refusing.
AWS: Smithy: ResendConfirmationCode has modeled NotAuthorizedException and InvalidParameterException. AWS answers HTTP 400 __type NotAuthorizedException, message 'Cannot resend codes. Auto verification not turned on.' - entirely fixed text.
Emulator: HTTP 400 __type InvalidParameterException, message 'Cannot resend codes. No registered/verified email or phone_number', header x-amzn-errortype 'InvalidParameterException:'.
Why: both the error class (authorization vs parameter) and the remedy differ - AWS points at the pool's AutoVerifiedAttributes configuration, the emulator points at the user's contact attributes, so the caller fixes the wrong thing.
Fix: ResendConfirmationCode's handler - refuse on the pool's auto-verification configuration with NotAuthorizedException.
Traces: cognito-idp-resend-confirmation-code-deleted-client#task#5.

Cause 8 of 10: RespondToAuthChallenge reports a code mismatch for an invalid session.
AWS: Smithy: RespondToAuthChallenge has modeled NotAuthorizedException and CodeMismatchException. For a session whose user no longer exists AWS answers HTTP 400 __type NotAuthorizedException, message 'Invalid session for the user.' - entirely fixed text.
Emulator: HTTP 400 __type CodeMismatchException, message 'Invalid code/session provided', header x-amzn-errortype 'CodeMismatchException:'.
Why: CodeMismatchException is a RETRYABLE condition for a client (prompt the user for the code again); NotAuthorizedException is terminal and means restart the auth flow. The emulator sends the client into a retry loop it can never leave.
Fix: RespondToAuthChallenge's session validation - refuse an unresolvable session with NotAuthorizedException before comparing the challenge response.
Traces: cognito-idp-respond-to-auth-challenge-after-user-deleted#task#11.

Cause 9 of 10: DeleteUserPoolDomain validates the domain grammar where AWS resolves the domain.
AWS: recorded behavior only - the model does carry Domain -> DomainType @pattern ^[a-z0-9](?:[a-z0-9\-]{0,61}[a-z0-9])?$, but the live service answers HTTP 400 InvalidParameterException with message 'No such domain or user pool exists.' (entirely fixed text) rather than a pattern-failure message.
Emulator: HTTP 400 with the message 'The domain name contains an invalid character. Domain names can only contain lower-case letters, numbers, and hyphens. Please enter a different name that follows this format: ^[a-z0-9](?:[a-z0-9\-]{0,61}[a-z0-9])?$'.
Why: delete is idempotent-shaped in AWS - any unresolvable domain, well-formed or not, answers the same not-found sentence; a client that treats 'No such domain or user pool exists.' as success-on-cleanup instead sees an unexpected validation error and aborts the teardown.
Fix: DeleteUserPoolDomain's handler - resolve the domain and answer the not-found sentence instead of refusing on grammar.
Traces: delete-user-pool-domain-prefix-character-set#task#4.

Cause 10 of 10: VerifySoftwareToken refuses both-credentials-supplied instead of verifying the code.
AWS: Smithy: VerifySoftwareToken models AccessToken and Session as OPTIONAL (neither required, no mutual exclusion) and binds CodeMismatchException. AWS validates the user code and answers HTTP 400 __type CodeMismatchException, message 'Invalid code/session provided' - entirely fixed text.
Emulator: HTTP 400 __type InvalidParameterException, message 'Invalid request. You can provide either an access token or a session ID in the request.', header x-amzn-errortype 'InvalidParameterException:'.
Why: the emulator invents a mutual-exclusion rule the model does not state, so a client that supplies both an access token and a session (legal) can never complete software-token MFA registration.
Fix: VerifySoftwareToken's validation - drop the AccessToken/Session exclusivity check and proceed to code verification.
Traces: verify-software-token-credential-forms#task#9.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout. All ten causes are HTTP 400 on both sides; the divergence is $.__type, $.message and the x-amzn-errortype header.

Cause 1 (representative, cognito-idp-confirm-device-after-forget-and-deletion#task#17):
  $.__type expected 'ResourceNotFoundException', actual 'NotAuthorizedException'
  $.message expected 'User pool us-west-2_cfd8887f7 does not exist.', actual 'Invalid Access Token'
  $headers.x-amzn-errortype actual 'NotAuthorizedException:'
(The pool id is the fixture's value filling AWS's 'User pool <id> does not exist.' template.)

Cause 2: expected ResourceNotFoundException / 'Device does not exist.'; actual UserNotFoundException / 'User does not exist.'
Cause 3: expected __type 'UserNotFoundException'; actual 'ResourceNotFoundException'.
Cause 4: expected InvalidParameterException / 'App client ac09421098174b7aae36a8951d is not configured for secret but secret hash was received'; actual ExpiredCodeException / 'Invalid code provided, please request a code again.'
Cause 5: expected ResourceNotFoundException / 'User pool us-west-2_5b39bf74a does not exist.'; actual NotAuthorizedException / 'Invalid Access Token'.
Cause 6: expected ResourceNotFoundException / 'User pool us-west-2_137c29037 does not exist.'; actual NotAuthorizedException / 'Invalid Access Token'.
Cause 7: expected NotAuthorizedException / 'Cannot resend codes. Auto verification not turned on.'; actual InvalidParameterException / 'Cannot resend codes. No registered/verified email or phone_number'.
Cause 8: expected NotAuthorizedException / 'Invalid session for the user.'; actual CodeMismatchException / 'Invalid code/session provided'.
Cause 9: expected 'No such domain or user pool exists.'; actual the domain-grammar sentence quoting ^[a-z0-9](?:[a-z0-9\-]{0,61}[a-z0-9])?$.
Cause 10: expected CodeMismatchException / 'Invalid code/session provided'; actual InvalidParameterException / 'Invalid request. You can provide either an access token or a session ID in the request.'

Smithy cross-check: AdminForgetDevice binds both ResourceNotFoundException and UserNotFoundException; AdminListDevices binds ResourceNotFoundException but NOT UserNotFoundException (so Cause 3 is recorded behavior only); VerifySoftwareToken declares AccessToken and Session as non-required members and binds CodeMismatchException; DeleteUserPoolDomain binds InvalidParameterException and ResourceNotFoundException.

## Steps to Reproduce
1. Clone the repo and boot the emulator built from it.
2. Cause 1: replay cognito-idp-confirm-device-after-forget-and-deletion step task#17 - ConfirmDevice with an access token issued by a pool that has since been deleted; expect ResourceNotFoundException 'User pool <id> does not exist.'
3. Cause 2: replay cognito-idp-admin-forget-device-unknown-username-errors step task#3.
4. Cause 3: replay cognito-idp-admin-list-devices-after-pool-deletion step task#4.
5. Cause 4: replay cognito-idp-confirm-forgot-password-secret-hash-grammar step task#5 - ConfirmForgotPassword with a SecretHash against a secret-less app client.
6. Cause 5: replay cognito-idp-global-sign-out-on-deleted-pool step task#15. Cause 6: replay cognito-idp-set-user-settings-after-user-pool-deleted step task#13.
7. Cause 7: replay cognito-idp-resend-confirmation-code-deleted-client step task#5.
8. Cause 8: replay cognito-idp-respond-to-auth-challenge-after-user-deleted step task#11.
9. Cause 9: replay delete-user-pool-domain-prefix-character-set step task#4 - DeleteUserPoolDomain with a domain containing an invalid character.
10. Cause 10: replay verify-software-token-credential-forms step task#9 - VerifySoftwareToken with BOTH AccessToken and Session supplied.
