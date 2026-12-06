Issue-Source: trace-sweep-divergence
Issue-Trace: cip-chal-session-single-use
Issue-Step: task#5
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: cip-chal-session-single-use cip-user-auth-password-preferred-challenge-outcomes cip-chal-select-challenge-srp-session-handoff cognito-idp-respond-to-auth-challenge-after-user-deleted
Issue-Shape-Id: com.amazonaws.cognitoidentityprovider#AWSCognitoIdentityProviderService
Issue-Key: cognito-idp|InitiateAuth|4xx->2xx|$.__type
Issue-Key: cognito-idp|InitiateAuth|4xx->2xx|$.message
Issue-Key: cognito-idp|InitiateAuth|4xx->2xx|$headers.x-amzn-errortype
Issue-Key: cognito-idp|InitiateAuth|4xx->2xx|status
Issue-Key: cognito-idp|RespondToAuthChallenge|4xx->2xx|$.__type
Issue-Key: cognito-idp|RespondToAuthChallenge|4xx->2xx|$.message
Issue-Key: cognito-idp|RespondToAuthChallenge|4xx->2xx|$headers.x-amzn-errortype
Issue-Key: cognito-idp|RespondToAuthChallenge|4xx->2xx|status
Issue-Key: cognito-idp|RespondToAuthChallenge|2xx->2xx|$.Session
Issue-Key: cognito-idp|InitiateAuth|2xx->2xx|$.AuthenticationResult
Issue-Key: cognito-idp|InitiateAuth|2xx->2xx|$.ChallengeName
Issue-Key: cognito-idp|RespondToAuthChallenge|4xx->4xx|$.__type
Issue-Key: cognito-idp|RespondToAuthChallenge|4xx->4xx|$.message
Issue-Key: cognito-idp|RespondToAuthChallenge|4xx->4xx|$headers.x-amzn-errortype
Issue-Commit: a6b33b3578116a83e3595d86dd7029c962489665

# cognito-idp: the InitiateAuth/RespondToAuthChallenge challenge-and-session state machine is not enforced (5 causes)

> _Note: this issue was identified against the code base at commit `a6b33b3578116a83e3595d86dd7029c962489665`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
InitiateAuth, RespondToAuthChallenge

## Description
5 net-new root causes in cognito-idp's runtime authentication path, grounded in wire fixture steps the replay marked neither already-filed nor OWNED. The causes are numbered below and ALL FIVE must be closed before this issue is submitted as fixed; each carries its own fixture and step. Smithy citations are from services/service-com-amazonaws-cognitoidentityprovider-awscognitoidentityproviderservice/smithy-model/com-amazonaws-cognitoidentityprovider-awscognitoidentityproviderservice.json.

=== Cause 1 of 5: InitiateAuth accepts a challenge-flow request whose AuthParameters omit the required PASSWORD credential, signing the caller in instead of refusing it. ===
AWS: Smithy InitiateAuth input carries AuthFlow (AuthFlowType, required) and AuthParameters (AuthParametersType, a sensitive string map), and models InvalidParameterException (errorKind client, httpError 400). When the selected flow needs the PASSWORD parameter and AuthParameters does not supply it, the request is refused before any authentication happens: recorded answer HTTP 400, body {"__type": "InvalidParameterException", "message": "Missing required parameter PASSWORD"} with the x-amzn-errortype response header present. The message is a template: the fixed text is "Missing required parameter " and the variable part is the name of the missing AuthParameters key (here PASSWORD) taken from the request's flow requirements — it is not an echoed value and carries no user data.
Emulator: answers HTTP 200 with a success body — no __type, no message and no x-amzn-errortype header — so the under-specified sign-in attempt is treated as a valid authentication request.
Why: a client relying on AWS's behavior gets a successful-looking authentication for a request AWS rejects outright. The 400 is what tells an SDK/UI that a credential is missing and must be collected; against the emulator that branch is dead code, the caller proceeds as authenticated, and the whole negative half of a sign-in test suite silently passes. Worse, a missing-credential request becoming a 200 is an authentication weakening: the emulator cannot be used to validate that a flow really demands its factor.
Fix: request validation in the InitiateAuth handler of the cognito-idp service — resolve the parameters the requested AuthFlow requires and refuse the request with InvalidParameterException and AWS's sentence when one is absent, before any session or token is minted. Related, does NOT carry this fixture step: open issue 20261130T072656Z-cognito-idp-accepts-control-plane-and-token-requests.md covers over-permissive control-plane writes, not the runtime auth parameter gate.
Traces: cip-chal-session-single-use#task#5 (representative), cip-user-auth-password-preferred-challenge-outcomes#task#8.

=== Cause 2 of 5: a challenge Session is reusable — RespondToAuthChallenge accepts the same Session a second time and issues tokens, where AWS refuses the replay. ===
AWS: Smithy RespondToAuthChallenge input carries Session (SessionType, @length min 20 max 4096, sensitive) and models NotAuthorizedException. A Session is single-use: once it has been consumed by a successful RespondToAuthChallenge, presenting it again is refused — recorded answer HTTP 400, body {"__type": "NotAuthorizedException", "message": "Invalid session for the user, session can only be used once."} with x-amzn-errortype present. The message is entirely fixed text with no variable part. Note the status: the model's @httpError on NotAuthorizedException is 403, but the recorded refusal for this condition is 400, and the recording is the requirement.
Emulator: answers HTTP 200 and completes the challenge again — no __type, no message, no error header — so one captured session can be redeemed repeatedly.
Why: a client relying on AWS's behavior treats a session as a one-shot credential. Making it replayable means a session value leaked from a log, a redirect or a proxy can be redeemed again for tokens, and the emulator cannot exercise the replay-protection path a real integration depends on; clients keyed on NotAuthorizedException plus this sentence to force a fresh InitiateAuth never see it.
Fix: session state in the cognito-idp challenge store — mark a Session consumed when RespondToAuthChallenge (and the admin variant) succeeds or fails terminally on it, and have the handler refuse an already-consumed session with NotAuthorizedException and AWS's sentence at HTTP 400. Related, does NOT carry this fixture step: 20261205T230920Z-cognito-idp-7-net-new-causes-mfa-without.md Cause 6 describes reuse of a STALLED custom-auth session expecting the different sentence "Invalid session for the user."; this cause is the successful-consumption case with its own sentence, and that issue is grounded in behavioral check ids only.
Traces: cip-chal-session-single-use#task#11.

=== Cause 3 of 5: a SELECT_CHALLENGE handoff answer omits Session, so the selected challenge can never be answered. ===
AWS: Smithy RespondToAuthChallengeResponse carries ChallengeName, Session (SessionType, @length min 20 max 4096, sensitive), ChallengeParameters, AuthenticationResult and AvailableChallenges. When the response to a SELECT_CHALLENGE answer is itself another challenge (here the SRP leg selected out of SELECT_CHALLENGE) rather than a completed authentication, the recorded 200 answer carries a Session member that the next RespondToAuthChallenge call must present. The requirement is the member's PRESENCE and a value satisfying the modeled length (min 20); the value itself is server-minted and per-run, which is why the fixture asserts its shape and not its text.
Emulator: answers HTTP 200 with Session absent (got None), so the handoff dead-ends: the caller has a challenge to answer and no session to answer it with.
Why: a client relying on AWS's behavior cannot complete any multi-leg sign-in that routes through SELECT_CHALLENGE — the SDK has no Session to pass on, so the next call is either impossible or is sent with no session and refused. Choice-based sign-in and every step-up flow built on it are unusable against the emulator.
Fix: the response serializer/state of the RespondToAuthChallenge handler — whenever the answer is a continuing challenge rather than a completed authentication, mint (or carry forward) the challenge session and emit it as Session.
Traces: cip-chal-select-challenge-srp-session-handoff#task#7.

=== Cause 4 of 5: InitiateAuth AuthFlow=USER_AUTH with PREFERRED_CHALLENGE=PASSWORD and the password supplied answers a PASSWORD challenge instead of issuing tokens. ===
AWS: Smithy InitiateAuthResponse carries ChallengeName (ChallengeNameType), Session, ChallengeParameters, AuthenticationResult (AuthenticationResultType: AccessToken, IdToken, RefreshToken, ExpiresIn, TokenType) and AvailableChallenges; the InitiateAuth input documents USER_AUTH as USERNAME plus an optional PREFERRED_CHALLENGE, with AvailableChallenges returned only when no preference is given. When PREFERRED_CHALLENGE names a first factor the pool's sign-in policy allows and that factor's credential is supplied in the SAME AuthParameters, the recorded answer is HTTP 200 with a complete AuthenticationResult (AccessToken, IdToken, RefreshToken, ExpiresIn, TokenType "Bearer") and NO ChallengeName — the token strings and ExpiresIn are per-run values, the requirement is that the member set is present and no challenge is raised.
Emulator: answers HTTP 200 with ChallengeName "PASSWORD" and no AuthenticationResult at all, i.e. it re-asks for the factor whose credential the request already carried.
Why: a client relying on AWS's behavior cannot sign in in one round through the choice-based flow AWS's own SDK guidance recommends: it receives a challenge for a factor it already answered, so it must either loop or be rewritten to a round trip AWS does not require, and everything downstream of a USER_AUTH sign-in (passkey registration, device confirmation, step-up) never starts.
Fix: the USER_AUTH branch of the InitiateAuth handler — when PREFERRED_CHALLENGE selects an allowed first factor and AuthParameters already carries that factor's credential, verify it and complete authentication in the same call, returning AuthenticationResult instead of ChallengeName. Related, does NOT carry this fixture step: 20261205T230920Z-cognito-idp-7-net-new-causes-mfa-without.md Cause 3 reports the same emulator behaviour from the behavioral suite, but it is grounded in behavioral check ids and carries no wire replay key, so this fixture step is not covered by it.
Traces: cip-user-auth-password-preferred-challenge-outcomes#task#6.

=== Cause 5 of 5: a challenge answered after its user was deleted is refused with the wrong error identity — NotAuthorizedException/"Invalid session for the user." instead of CodeMismatchException/"Invalid code or auth state for the user." ===
AWS: Smithy RespondToAuthChallenge models both CodeMismatchException (errorKind client, httpError 400, documented "thrown if the provided code doesn't match what the server was expecting") and NotAuthorizedException. When the challenge is answered and the auth state behind it is no longer resolvable because the user was deleted mid-challenge, the recorded answer is HTTP 400 with body {"__type": "CodeMismatchException", "message": "Invalid code or auth state for the user."} — entirely fixed text, no variable part, and deliberately non-disclosing (it does not reveal that the user is gone).
Emulator: same HTTP 400 but Error type "NotAuthorizedException", message "Invalid session for the user.", and the response header x-amzn-errortype is "NotAuthorizedException:" — so both the code and the sentence diverge.
Why: a client relying on AWS's behavior branches on the error code: CodeMismatchException means "re-prompt for the code / restart the challenge", NotAuthorizedException means "credentials rejected, stop". Swapping them sends a retryable condition down a terminal path (or the reverse), and the different sentence breaks log filters, support runbooks and user-facing message maps. It also changes the disclosure surface, since the two sentences say different things about why the attempt failed.
Fix: the error classification in the RespondToAuthChallenge handler of the cognito-idp service — when the challenge's auth state cannot be resolved to a live user, raise CodeMismatchException with AWS's sentence (and the matching x-amzn-errortype) rather than the generic invalid-session NotAuthorizedException.
Traces: cognito-idp-respond-to-auth-challenge-after-user-deleted#task#16.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout (emulator_up=true, bootstrap_signal=false, 2695 steps, score 97.8%). All five clusters below carry stub_path="" and owned_by=[] — the replay marked none of them already-filed or owned.

Cause 1 — fixture cip-chal-session-single-use step task#5, operation InitiateAuth (also affects cip-user-auth-password-preferred-challenge-outcomes#task#8):
  status: expected 400, got 200
  $.__type: missing (expected 'InvalidParameterException', got None)
  $.message: missing (expected 'Missing required parameter PASSWORD', got None)
  $headers.x-amzn-errortype: missing (expected <present>, got None)

Cause 2 — fixture cip-chal-session-single-use step task#11, operation RespondToAuthChallenge:
  status: expected 400, got 200
  $.__type: missing (expected 'NotAuthorizedException', got None)
  $.message: missing (expected 'Invalid session for the user, session can only be used once.', got None)
  $headers.x-amzn-errortype: missing (expected <present>, got None)

Cause 3 — fixture cip-chal-select-challenge-srp-session-handoff step task#7, operation RespondToAuthChallenge (expected 200, got 200):
  $.Session: missing (expected a shaped session value, got None)

Cause 4 — fixture cip-user-auth-password-preferred-challenge-outcomes step task#6, operation InitiateAuth (expected 200, got 200):
  $.AuthenticationResult: missing (expected {'AccessToken','IdToken','RefreshToken','ExpiresIn': 3600,'TokenType': 'Bearer'}, got None)
  $.ChallengeName: unexpected_present (expected None, got 'PASSWORD')

Cause 5 — fixture cognito-idp-respond-to-auth-challenge-after-user-deleted step task#16, operation RespondToAuthChallenge (expected 400, got 400):
  $.__type: value_mismatch (expected 'CodeMismatchException', got 'NotAuthorizedException')
  $.message: value_mismatch (expected 'Invalid code or auth state for the user.', got 'Invalid session for the user.')
  $headers.x-amzn-errortype: expected a shaped value, got 'NotAuthorizedException:'

Token strings, ExpiresIn, session values, pool/client ids and usernames in these fixtures are per-run values; the requirements asserted above are the HTTP status, the error type, the error message text and the presence of the response members.

## Steps to Reproduce
0. Clone this checkout, boot the emulator from it and replay wire trace set simparity-wire-aws-v1. Re-replay ALL of the fixture steps named in the Traces lines together after fixing — causes 1 and 2 are two legs of the same fixture, and cause 4's fixture also carries cause 1's second instance.
1. Cause 1 (cip-chal-session-single-use#task#5): create a pool and an app client, create a user with a permanent password, then call InitiateAuth for a flow that requires the PASSWORD AuthParameter while omitting PASSWORD from AuthParameters. Expected HTTP 400, __type InvalidParameterException, message "Missing required parameter PASSWORD", x-amzn-errortype header present. Observed HTTP 200 with a success body. Control that must keep working: the same call WITH PASSWORD still authenticates.
2. Cause 2 (cip-chal-session-single-use#task#11): drive a challenge to get a Session, answer it successfully with RespondToAuthChallenge, then send RespondToAuthChallenge AGAIN with the identical Session. Expected HTTP 400, __type NotAuthorizedException, message "Invalid session for the user, session can only be used once.", x-amzn-errortype present. Observed HTTP 200 completing the challenge a second time. Control: a freshly minted Session must still be answerable exactly once.
3. Cause 3 (cip-chal-select-challenge-srp-session-handoff#task#7): InitiateAuth USER_AUTH with no PREFERRED_CHALLENGE to obtain ChallengeName SELECT_CHALLENGE plus a Session, then RespondToAuthChallenge with ChallengeName SELECT_CHALLENGE selecting the SRP factor. Expected HTTP 200 whose body carries the next challenge AND a Session member of at least 20 characters. Observed a 200 with no Session, so the selected challenge cannot be answered.
4. Cause 4 (cip-user-auth-password-preferred-challenge-outcomes#task#6): on a pool whose sign-in policy allows PASSWORD as a first factor and a client whose ExplicitAuthFlows include ALLOW_USER_AUTH, call InitiateAuth with AuthFlow=USER_AUTH and AuthParameters {USERNAME, PREFERRED_CHALLENGE: PASSWORD, PASSWORD: <permanent password>}. Expected HTTP 200 with a complete AuthenticationResult (AccessToken/IdToken/RefreshToken/ExpiresIn/TokenType Bearer) and NO ChallengeName. Observed ChallengeName PASSWORD and no AuthenticationResult. Then re-run task#8 of the same fixture, which is cause 1's missing-PASSWORD refusal.
5. Cause 5 (cognito-idp-respond-to-auth-challenge-after-user-deleted#task#16): start a challenge for a user, delete that user while the challenge is outstanding, then answer the challenge with RespondToAuthChallenge. Expected HTTP 400, __type CodeMismatchException, message "Invalid code or auth state for the user." Observed __type NotAuthorizedException with message "Invalid session for the user." and header x-amzn-errortype "NotAuthorizedException:". Do not fix by renaming the generic invalid-session error globally: the invalid-session sentence is still correct for a session that was never valid.
