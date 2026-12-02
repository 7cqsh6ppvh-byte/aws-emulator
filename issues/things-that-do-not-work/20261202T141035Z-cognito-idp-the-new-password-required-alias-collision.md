Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cognito-idp.admin-respond-new-password-preferred-username-taken-alias-rejected cognito-idp.new-password-challenge-taken-preferred-username-rejected
Issue-Shape-Id: com.amazonaws.cognitoidentityprovider#AWSCognitoIdentityProviderService
Issue-Key: cognito-idp.admin-respond-new-password-preferred-username-taken-alias-rejected|run#16|AssertionError|assert got == _TAKEN, f"claiming a held preferred_username in the challenge answered {got!r}"
Issue-Key: cognito-idp.new-password-challenge-taken-preferred-username-rejected|run#17|AssertionError|assert got == _ALIAS_TAKEN, (
Issue-Commit: ca82a4b0a421af6fa4822ddba069aca197eb4ac6

# cognito-idp: the NEW_PASSWORD_REQUIRED alias-collision refusal uses the short AliasExistsException text instead of AWS's relayed identity-store ConflictException message

> _Note: this issue was identified against the code base at commit `ca82a4b0a421af6fa4822ddba069aca197eb4ac6`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
RespondToAuthChallenge

## Description
One net-new root cause, grounded in two failing behavioral checks on the NEW_PASSWORD_REQUIRED challenge-answer path (both the public RespondToAuthChallenge and the admin AdminRespondToAuthChallenge entry points).

Cause 1 of 1: answering the NEW_PASSWORD_REQUIRED challenge with a `userAttributes.preferred_username` that another user already holds (as its own preferred_username alias, or as its username) is refused with the right error code but the wrong message.

AWS: Smithy: RespondToAuthChallenge and AdminRespondToAuthChallenge both model AliasExistsException (errorKind client, httpError 400); the challenge answer is carried in ChallengeResponses (ChallengeResponsesType, sensitive map) with the attribute keyed `userAttributes.preferred_username`. In a pool whose AliasAttributes include preferred_username, claiming a handle that is already another user's alias or username while completing NEW_PASSWORD_REQUIRED is refused HTTP 400 AliasExistsException. On this path AWS does NOT emit the short fixed sentence it uses on the AdminUpdateUserAttributes/UpdateUserAttributes alias-conflict path; it relays the underlying identity-store conflict. Recorded behavior: the message is the fixed text
  "User account already exists: com.amazonaws.services.identitystoreservice.model.ConflictException: Duplicate unique attribute value for aws:cognito:system.userAlias (Service: AWSIdentityStoreService; Status Code: 400; Error Code: ConflictException; Request ID: <uuid>; Proxy: null)"
where every word above is fixed text and the ONLY variable part is the identity-store request id (a UUID, per request — both checks mask it before comparing, so no single run's UUID is part of the requirement).

Emulator: answers AliasExistsException with the message 'User account already exists for the alias.' — the short sentence, with none of the relayed identity-store clause. The code (AliasExistsException) and the fact of refusal are correct; only the message text diverges. This is the same text that the now-fixed issue 20261117T112621Z-cognito-idp-9-net-new-causes-forcealiascreation-refused.md established (correctly) for the AdminUpdateUserAttributes/UpdateUserAttributes alias-conflict path; the defect is that the challenge-answer path reuses it, where AWS words the refusal differently. That issue's checks are a different pair of operations, so it does not cover these two checks, and this is not a refusal its fix left behind — AWS refuses here too.

Why: a client (or an operator-facing log, or SDK error mapping) that matches on AWS's message text for this refusal class does not recognise the emulator's refusal, and a client that distinguishes the challenge-path relayed conflict from the plain attribute-update conflict — e.g. to decide whether to retry the identity-store write — cannot tell the two apart.

Fix: the message emitted by the alias-conflict branch of the NEW_PASSWORD_REQUIRED challenge-answer handling in the cognito-idp crate (the RespondToAuthChallenge and AdminRespondToAuthChallenge handlers and the shared preferred_username alias-uniqueness check they call), which must word this refusal with the relayed identity-store ConflictException template rather than the short attribute-update sentence.

Traces: cognito-idp.new-password-challenge-taken-preferred-username-rejected (public RespondToAuthChallenge, both the taken-alias and taken-username cases), cognito-idp.admin-respond-new-password-preferred-username-taken-alias-rejected (AdminRespondToAuthChallenge, taken alias).

## Evidence
cognito-idp.admin-respond-new-password-preferred-username-taken-alias-rejected — AssertionError: claiming a held preferred_username in the challenge answered ('AliasExistsException', 'User account already exists for the alias.'); expected ('AliasExistsException', 'User account already exists: com.amazonaws.services.identitystoreservice.model.ConflictException: Duplicate unique attribute value for aws:cognito:system.userAlias (Service: AWSIdentityStoreService; Status Code: 400; Error Code: ConflictException; Request ID: <request-id>; Proxy: null)').

cognito-idp.new-password-challenge-taken-preferred-username-rejected — AssertionError: a preferred_username equal to another user's alias answered ('AliasExistsException', 'User account already exists for the alias.'), expected ('AliasExistsException', 'User account already exists: com.amazonaws.services.identitystoreservice.model.ConflictException: Duplicate unique attribute value for aws:cognito:system.userAlias (Service: AWSIdentityStoreService; Status Code: 400; Error Code: ConflictException; Request ID: <id>; Proxy: null)').

In both checks the error CODE and the 400 refusal match AWS; only the message text diverges. The expected message is fixed text apart from the identity-store request id, which both checks mask (regex substitution to <request-id>/<id>) before comparing, so the per-run UUID is explicitly not asserted. Because the assertion fires on the first refusal, the checks' later assertions (the newcomer stays FORCE_CHANGE_PASSWORD with no preferred_username stored, the holder keeps the alias, and a free handle completes the challenge and yields tokens) were never reached and are not claimed here as divergences.

## Steps to Reproduce
Re-replay the two checks in trace_ids against the emulator. In outline, for each of RespondToAuthChallenge and AdminRespondToAuthChallenge:
1. CreateUserPool with AliasAttributes=['preferred_username'], then CreateUserPoolClient with ExplicitAuthFlows allowing the password flow used (ALLOW_USER_PASSWORD_AUTH for the public path, ALLOW_ADMIN_USER_PASSWORD_AUTH for the admin path).
2. AdminCreateUser a holder (MessageAction='SUPPRESS') and give it preferred_username=<held> (via AdminCreateUser UserAttributes or AdminUpdateUserAttributes).
3. AdminCreateUser a second user with a TemporaryPassword, then InitiateAuth/AdminInitiateAuth with that temporary password; the answer carries ChallengeName='NEW_PASSWORD_REQUIRED' and a Session.
4. Answer that session with ChallengeName='NEW_PASSWORD_REQUIRED' and ChallengeResponses={'USERNAME': <newcomer>, 'NEW_PASSWORD': <a valid password>, 'userAttributes.preferred_username': <held>} (and, for the public check, repeat with the holder's USERNAME in place of <held>).
5. Observe the refusal: code AliasExistsException, HTTP 400, message 'User account already exists for the alias.' instead of the relayed identity-store ConflictException message quoted in the evidence (compare with the request id masked).
