Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cognito-idp.mfa-setup-challenge-flow-software-token
Issue-Shape-Id: com.amazonaws.cognitoidentityprovider#AWSCognitoIdentityProviderService
Issue-Key: cognito-identity-provider|AdminRespondToAuthChallenge|ExpiredCodeException
Issue-Commit: 706ffc80a88d092a3f43c8e9804236f7f428385d

# cognito-idp: completing a sign-in's MFA_SETUP challenge after a successful VerifySoftwareToken is refused ExpiredCodeException 'Your software token has already been used once.', so TOTP enrolment can never finish a sign-in

> _Note: this issue was identified against the code base at commit `706ffc80a88d092a3f43c8e9804236f7f428385d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AdminRespondToAuthChallenge

## Description
REOPENS 20261115T175613Z-cognito-idp-4-net-new-causes-a-spent.md: its fix left the call refused. That issue's Cause 1 required AdminRespondToAuthChallenge to refuse a REPLAYED software-token code with ExpiredCodeException and the fixed sentence 'Your software token has already been used once.'. The emulator now raises exactly that refusal on the call that legitimately COMPLETES an MFA_SETUP challenge after VerifySoftwareToken has already consumed the enrolment code — a call that presents no code at all — so the spent-code rule is applied to a path AWS answers with tokens.

Cause 1 of 1: the MFA_SETUP completion is judged against the code VerifySoftwareToken spent.

AWS: with the pool's MfaConfiguration ON and software-token MFA enabled and nothing enrolled, (Admin)InitiateAuth answers ChallengeName=MFA_SETUP with a Session. AssociateSoftwareToken(Session) returns a SecretCode and a new Session; VerifySoftwareToken(Session, UserCode=<current TOTP>) answers Status=SUCCESS and a further Session (Smithy: VerifySoftwareTokenResponse{Status: VerifySoftwareTokenResponseType, Session: SessionType @length 20..4096}). The sign-in is then completed by (Admin)RespondToAuthChallenge with ChallengeName=MFA_SETUP, that Session and ChallengeResponses carrying only USERNAME — no SOFTWARE_TOKEN_MFA_CODE is sent, and none is re-validated, because the factor was just proven to VerifySoftwareToken. That call answers HTTP 200 with AuthenticationResult (Smithy: AdminRespondToAuthChallengeResponse{ChallengeName, Session, ChallengeParameters, AuthenticationResult}), whose AccessToken identifies the signing-in user on GetUser. Smithy: ChallengeNameType includes MFA_SETUP; ExpiredCodeException @httpError 400, documented as 'This exception is thrown if a code has expired' — it is the refusal for a code that was presented and is no longer usable, not for a completion that presents no code.

Emulator: that AdminRespondToAuthChallenge is refused HTTP 400 ExpiredCodeException with the message 'Your software token has already been used once.' (the whole message is fixed text; nothing in it comes from the request or state). The legs before it all succeed — the MFA_SETUP challenge is issued, AssociateSoftwareToken returns a SecretCode and Session, and VerifySoftwareToken answers Status=SUCCESS — so the divergence is isolated to the completion step: the handler treats the time-step/code consumed by VerifySoftwareToken during enrolment as a replay by the MFA_SETUP answer, although that answer carries only USERNAME. Because the sign-in never completes, the rest of the recorded behavior is unreachable too: no access token is issued for the enrolling sign-in, and the subsequent login that AWS challenges with SOFTWARE_TOKEN_MFA is never reached.

Why: a pool with MFA ON and TOTP as its only factor is unusable. Every first sign-in is challenged MFA_SETUP, and the documented enrolment sequence (AssociateSoftwareToken -> VerifySoftwareToken -> RespondToAuthChallenge(MFA_SETUP)) ends in a 400 instead of tokens, so no user can ever enrol and sign in. A client that keys on ExpiredCodeException is told to wait for the next 30-second TOTP window and retry, which can never help: the failing call sends no code, so the next window changes nothing and the enrolment session is burned.

Fix: the MFA_SETUP branch of the AdminRespondToAuthChallenge handler and its RespondToAuthChallenge sibling, over the per-user spent-software-token-code state that VerifySoftwareToken writes. The already-used-code refusal must be reached only for an answer that actually presents SOFTWARE_TOKEN_MFA_CODE (the SOFTWARE_TOKEN_MFA challenge); an MFA_SETUP answer whose Session is the one VerifySoftwareToken returned on Status=SUCCESS must complete the sign-in and return AuthenticationResult, and must leave the factor enrolled so the next sign-in is challenged SOFTWARE_TOKEN_MFA.

Traces: cognito-idp.mfa-setup-challenge-flow-software-token. Related but NOT covering this: open issue 20261128T150754Z-cognito-idp-challenge-answers-and-mfa-state-are.md covers other challenge-answer misclassifications (its Cause 1 is MFA_SETUP answered on a pool with MFA OFF being classed CodeMismatchException, and its Cause 4 TOTP enrolment not being gated on the pool configuration); neither owns this check and neither concerns the completion of a successful enrolment.

## Evidence
Failing check cognito-idp.mfa-setup-challenge-flow-software-token, verbatim from the replay:

  File "client.py", line 1094, in _make_api_call
    raise error_class(parsed_response, operation_name)
  botocore.errorfactory.ExpiredCodeException: An error occurred (ExpiredCodeException) when calling the AdminRespondToAuthChallenge operation: Your software token has already been used once.

Raised at the check's completion step:
  completed = c.admin_respond_to_auth_challenge(UserPoolId=pool_id, ClientId=client_id, ChallengeName="MFA_SETUP", Session=final_session, ChallengeResponses={"USERNAME": username})
where final_session is the Session returned by the VerifySoftwareToken call that answered Status="SUCCESS" (the check asserts that status before proceeding, and that assertion passed).

Expected (AWS): HTTP 200 with AuthenticationResult; the AccessToken must identify the signing-in user on GetUser (check: whoami["Username"] == username). Then a SUBSEQUENT AdminInitiateAuth must answer ChallengeName='SOFTWARE_TOKEN_MFA' and an answer carrying a fresh SOFTWARE_TOKEN_MFA_CODE must again return tokens.
Actual (emulator): HTTP 400, code ExpiredCodeException, message 'Your software token has already been used once.' — the message is entirely fixed text, with no part taken from the request or from state; the defect is that this refusal is reached at all for an answer that presents no code. No AuthenticationResult is returned and the enrolment sign-in cannot be completed, so the SOFTWARE_TOKEN_MFA leg was never exercised.
(Pool ids, client ids, usernames, the TOTP secret and the derived codes are per-run values and are not part of the requirement.)

## Steps to Reproduce
1. CreateUserPool with a lenient password policy; CreateUserPoolClient with GenerateSecret=False and ExplicitAuthFlows=['ALLOW_ADMIN_USER_PASSWORD_AUTH','ALLOW_USER_PASSWORD_AUTH','ALLOW_REFRESH_TOKEN_AUTH'].
2. SetUserPoolMfaConfig(UserPoolId, SoftwareTokenMfaConfiguration={'Enabled': True}, MfaConfiguration='ON').
3. AdminCreateUser with MessageAction='SUPPRESS' and an email attribute, then AdminSetUserPassword(Permanent=True).
4. AdminInitiateAuth(AuthFlow='ADMIN_USER_PASSWORD_AUTH', AuthParameters={USERNAME, PASSWORD}) -> ChallengeName='MFA_SETUP' with a Session.
5. AssociateSoftwareToken(Session=<that session>) -> SecretCode + Session.
6. VerifySoftwareToken(Session=<assoc session>, UserCode=<RFC 6238 code derived from SecretCode>, FriendlyDeviceName='probe-device') -> Status='SUCCESS' + Session.
7. AdminRespondToAuthChallenge(UserPoolId, ClientId, ChallengeName='MFA_SETUP', Session=<the session from step 6>, ChallengeResponses={'USERNAME': <username>}). Expect HTTP 200 with AuthenticationResult; observe HTTP 400 ExpiredCodeException 'Your software token has already been used once.'.
8. GetUser(AccessToken=<token from step 7>) must report that username.
9. AdminInitiateAuth again: expect ChallengeName='SOFTWARE_TOKEN_MFA', and AdminRespondToAuthChallenge with a fresh SOFTWARE_TOKEN_MFA_CODE must return tokens whose AccessToken also identifies that user.
