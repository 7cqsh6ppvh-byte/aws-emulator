Issue-Source: trace-sweep-divergence
Issue-Trace: cognito-idp-admin-get-user-auth-factors-username-constraints
Issue-Step: task#3
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: cognito-idp-admin-get-user-auth-factors-username-constraints cognito-idp-admin-initiate-auth-custom-auth-without-trigger-error cognito-idp-choice-sign-in-refuses-unconfirmed-user cognito-idp-create-user-pool-verification-email-subject-length cognito-idp-list-users-filter-matches-case-insensitively
Issue-Shape-Id: com.amazonaws.cognitoidentityprovider#AWSCognitoIdentityProviderService
Issue-Key: cognito-idp|AdminGetUserAuthFactors|2xx->2xx|$.ConfiguredUserAuthFactors
Issue-Key: cognito-idp|DescribeUserPoolClient|2xx->2xx|$.UserPoolClient.ExplicitAuthFlows[*]
Issue-Key: cognito-idp|SignUp|2xx->2xx|$.Session
Issue-Key: cognito-idp|CreateUserPool|2xx->2xx|$.UserPool.EmailVerificationMessage
Issue-Key: cognito-idp|CreateUserPool|2xx->2xx|$.UserPool.EmailVerificationSubject
Issue-Key: cognito-idp|DescribeUserPool|2xx->2xx|$.UserPool.EmailVerificationMessage
Issue-Key: cognito-idp|DescribeUserPool|2xx->2xx|$.UserPool.EmailVerificationSubject
Issue-Key: cognito-idp|ListUsers|2xx->2xx|$.Users[*]
Issue-Commit: ea897784f02eb69bf7d54f9423044516cc9cafdb

# cognito-idp read paths drop modelled members, reorder a list and match ListUsers filters case-sensitively

> _Note: this issue was identified against the code base at commit `ea897784f02eb69bf7d54f9423044516cc9cafdb`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AdminGetUserAuthFactors

## Description
This bundle carries 6 CAUSES on cognito-idp 200-response paths: four omitted modelled members, one reordered list, and one filter whose matching semantics differ. All must be closed.

Cause 1 of 6: AdminGetUserAuthFactors omits ConfiguredUserAuthFactors.
AWS: Smithy: AdminGetUserAuthFactors output carries ConfiguredUserAuthFactors (a list of AuthFactorType). For a user with only a password credential AWS answers HTTP 200 with ConfiguredUserAuthFactors ['PASSWORD'] - the member name and the enum token 'PASSWORD' are fixed; the list contents follow from the user's enrolled factors in state.
Emulator: HTTP 200 with $.ConfiguredUserAuthFactors absent entirely.
Why: choice-based sign-in asks this operation which factors a user can present; with the member absent a client sees no available factor and cannot build the SELECT_CHALLENGE options, so passwordless/choice flows stall.
Fix: AdminGetUserAuthFactors' response serializer - project the user's enrolled auth factors.
Traces: cognito-idp-admin-get-user-auth-factors-username-constraints#task#3.

Cause 2 of 6: DescribeUserPoolClient returns ExplicitAuthFlows in the wrong order.
AWS: Smithy: UserPoolClientType.ExplicitAuthFlows -> ExplicitAuthFlowsListType, a list (order-bearing on the wire). AWS answers HTTP 200 with ['ALLOW_ADMIN_USER_PASSWORD_AUTH', 'ALLOW_CUSTOM_AUTH'].
Emulator: HTTP 200 with ['ALLOW_CUSTOM_AUTH', 'ALLOW_ADMIN_USER_PASSWORD_AUTH'] - the same membership, the two elements transposed.
Why: a client that compares the read-back flow list element-by-element against what it sent (a normal idempotency/drift check in infrastructure tooling) reports a spurious change on every poll and may issue a corrective UpdateUserPoolClient in a loop.
Fix: DescribeUserPoolClient's response serializer / the app-client state write - preserve a stable, AWS-matching ordering of ExplicitAuthFlows instead of emitting it from an unordered collection.
Traces: cognito-idp-admin-initiate-auth-custom-auth-without-trigger-error#task#5.

Cause 3 of 6: SignUp omits Session.
AWS: Smithy: SignUp output carries Session (SessionType @length 20..4096, @sensitive), the token a client passes to the follow-on challenge. AWS answers HTTP 200 with Session present.
Emulator: HTTP 200 with $.Session absent.
Why: without the Session the caller cannot continue into the confirmation or choice-sign-in challenge that SignUp started, so the whole self-service registration flow terminates after one step.
Fix: SignUp's handler/response serializer - mint and return the session.
Traces: cognito-idp-choice-sign-in-refuses-unconfirmed-user#task#3.

Cause 4 of 6: CreateUserPool omits EmailVerificationMessage and EmailVerificationSubject from its response.
AWS: Smithy: UserPoolType.EmailVerificationMessage (EmailVerificationMessageType) and EmailVerificationSubject (EmailVerificationSubjectType). AWS answers HTTP 200 echoing both as submitted - here the message 'Your code is {####}' (the {####} code placeholder is fixed text in AWS's templating; the surrounding wording is the caller's) and the subject exactly as sent.
Emulator: HTTP 200 with both members absent.
Why: the caller cannot confirm from the create response that its verification templates were stored, and a client that reads the pool configuration back to render or validate the template has nothing to read.
Fix: CreateUserPool's response serializer and the pool state write for the two verification members.
Traces: cognito-idp-create-user-pool-verification-email-subject-length#task#4.

Cause 5 of 6: DescribeUserPool omits the same two members.
AWS: HTTP 200 with EmailVerificationMessage and EmailVerificationSubject as stored.
Emulator: HTTP 200 with both absent - so the omission is in the stored pool, not only the create response.
Why: as Cause 4; listed separately because the describe projection is a distinct serializer and must be closed too.
Fix: DescribeUserPool's response serializer / the pool state record.
Traces: cognito-idp-create-user-pool-verification-email-subject-length#task#6.

Cause 6 of 6: ListUsers matches its Filter case-sensitively.
AWS: Smithy: ListUsers.Filter (FilterType) with an AttributeFilter grammar; the AWS documentation for ListUsers states that attribute-value matching in the filter is CASE-INSENSITIVE. AWS answers HTTP 200 with the matching user in Users[0], carrying its Attributes (email, family_name, sub), Enabled, UserStatus and the server-set UserCreateDate/UserLastModifiedDate.
Emulator: HTTP 200 with $.Users[0] absent - a filter whose literal differs from the stored attribute only in letter case matches nothing.
Why: email and name lookups are the primary use of ListUsers and emails are routinely stored with mixed case; a client searching for a user it just created fails to find it, so de-duplication and admin search both report the user as non-existent.
Fix: ListUsers' filter evaluation in the user-search path - compare attribute values case-insensitively.
Traces: cognito-idp-list-users-filter-matches-case-insensitively#task#3 (also #task#4, #task#5).

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout. All six causes are HTTP 200 on both sides.

Cause 1 (representative, cognito-idp-admin-get-user-auth-factors-username-constraints#task#3):
  $.ConfiguredUserAuthFactors missing - expected ['PASSWORD'], got None

Cause 2 (cognito-idp-admin-initiate-auth-custom-auth-without-trigger-error#task#5):
  $.UserPoolClient.ExplicitAuthFlows[0] expected 'ALLOW_ADMIN_USER_PASSWORD_AUTH', got 'ALLOW_CUSTOM_AUTH'
  $.UserPoolClient.ExplicitAuthFlows[1] expected 'ALLOW_CUSTOM_AUTH', got 'ALLOW_ADMIN_USER_PASSWORD_AUTH'

Cause 3 (cognito-idp-choice-sign-in-refuses-unconfirmed-user#task#3): $.Session missing.
Cause 4 (cognito-idp-create-user-pool-verification-email-subject-length#task#4): $.UserPool.EmailVerificationMessage missing (expected 'Your code is {####}'); $.UserPool.EmailVerificationSubject missing (expected the subject as submitted).
Cause 5 (same fixture, task#6, DescribeUserPool): the identical two members missing.
Cause 6 (cognito-idp-list-users-filter-matches-case-insensitively#task#3): $.Users[0] missing - expected the user with Attributes [{'Name':'email','Value':'Mary.Major@Example.com'}, {'Name':'family_name','Value':'Major'}, {'Name':'sub', ...}], Enabled true, UserStatus 'FORCE_CHANGE_PASSWORD'. The fixture filters on a differently-cased spelling of the stored email.

Smithy cross-check: UserPoolClientType.ExplicitAuthFlows -> ExplicitAuthFlowsListType (a list); SignUp output carries Session -> SessionType @length 20..4096 @sensitive; UserPoolType carries EmailVerificationMessage and EmailVerificationSubject. The recorded usernames, subs and email spellings are the fixture's values, not requirements.

## Steps to Reproduce
1. Clone the repo and boot the emulator built from it.
2. Cause 1: replay cognito-idp-admin-get-user-auth-factors-username-constraints step task#3 - AdminGetUserAuthFactors for a password-only user; expect ConfiguredUserAuthFactors ['PASSWORD'].
3. Cause 2: replay cognito-idp-admin-initiate-auth-custom-auth-without-trigger-error step task#5 - DescribeUserPoolClient and compare ExplicitAuthFlows element order against the create request.
4. Cause 3: replay cognito-idp-choice-sign-in-refuses-unconfirmed-user step task#3 - SignUp; expect a Session in the 200 body.
5. Causes 4 and 5: replay cognito-idp-create-user-pool-verification-email-subject-length steps task#4 then task#6 - CreateUserPool with EmailVerificationMessage/EmailVerificationSubject, then DescribeUserPool; expect both echoed.
6. Cause 6: replay cognito-idp-list-users-filter-matches-case-insensitively step task#3 - ListUsers with a Filter literal differing from the stored email only in case; expect the user in Users[0].
