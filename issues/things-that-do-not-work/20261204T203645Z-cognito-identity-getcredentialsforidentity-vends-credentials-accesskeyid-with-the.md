Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cognito-identity.get-credentials-for-identity-returns-sts-creds
Issue-Shape-Id: com.amazonaws.cognitoidentity#AWSCognitoIdentityService
Issue-Key: cognito-identity.get-credentials-for-identity-returns-sts-creds|run#18|AssertionError|assert c["AccessKeyId"].startswith("AS"), f"unexpected access key form: {c['AccessKeyId']!r}"
Issue-Commit: 2abd0761abca283e31435af30eefa01dc3b88547

# cognito-identity: GetCredentialsForIdentity vends Credentials.AccessKeyId with the literal 'EMULATOR' prefix instead of an STS temporary-credential ('ASIA') key id on the unauthenticated SetIdentityPoolRoles vend path

> _Note: this issue was identified against the code base at commit `2abd0761abca283e31435af30eefa01dc3b88547`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetCredentialsForIdentity

## Description
One net-new root cause, from the single failing behavioral check of this sweep that the replay report marked neither ALREADY FILED nor OWNED by an open issue.

=== Cause 1 of 1: the access key id of the credential vended by GetCredentialsForIdentity is an emulator literal, not an STS temporary-credential key id ===

AWS: Smithy (com.amazonaws.cognitoidentity#AWSCognitoIdentityService) — GetCredentialsForIdentity{IdentityId required (@length 1..55, @pattern ^[\w-]+:[0-9a-f-]+$), Logins, CustomRoleArn} -> GetCredentialsForIdentityResponse{IdentityId, Credentials}. Credentials.AccessKeyId targets AccessKeyString and carries NO @pattern and NO @length, so the key-id SHAPE itself is recorded behavior only: what a real identity pool returns is the credential of an sts:AssumeRoleWithWebIdentity session against the role wired by SetIdentityPoolRoles, and the access key id of ANY AWS temporary/session credential carries the STS temporary-credential key-type prefix 'ASIA' followed by uppercase-alphanumeric ([A-Z0-9]) body characters — never a long-term 'AKIA' key id and never a vendor literal. The recorded response status is HTTP 200 with no error envelope. The requirement is the key-type CLASS of the key id (its fixed leading prefix); the body characters after the prefix, the secret key, the session token, the expiration instant and the identity id are per-run values and are NOT requirements.

Emulator: the call answers HTTP 200 and returns a populated Credentials envelope, but Credentials.AccessKeyId is a value whose fixed leading text is the literal 'EMULATOR' followed by a random uppercase-alphanumeric body (observed 'EMULATORAS6QO4OZ3GFI' — only the 'EMULATOR' prefix is the requirement-relevant part; the trailing body is a per-run value). The check fails on `assert c["AccessKeyId"].startswith("AS")` with AssertionError: unexpected access key form. No AWS key-type prefix is present, so the vended credential is not a temporary-credential key id of any AWS class. This is the plain unauthenticated vend path: CreateIdentityPool(AllowUnauthenticatedIdentities=true) + an IAM role trusting cognito-identity.amazonaws.com for sts:AssumeRoleWithWebIdentity + SetIdentityPoolRoles{unauthenticated} + GetId + GetCredentialsForIdentity, with no role mapping, no developer provider and no CustomRoleArn involved — i.e. the shared minting path, not a mapping-specific branch.

Why: clients classify a credential by the key-type prefix of its access key id. SDK/CLI credential-type detection, audit and compliance tooling, and any code that must prove a caller is a role session rather than a long-term key will read a Cognito-vended credential as a non-session, non-AWS credential. Code that fails closed on "this is not a temporary credential" breaks against the emulator; code that asserts the session nature of a Cognito vend passes only by accident. Policy/condition logic keyed on credential type sees the wrong class.

Fix: the shared vended-role-session minting component that the cognito-identity GetCredentialsForIdentity handler calls after it resolves the role, and whose vended access key id is returned verbatim as Credentials.AccessKeyId. It must generate the key id with the STS temporary-credential key-type prefix instead of an emulator literal. Nothing else in this response is at fault: IdentityId matched the requested identity, SecretKey/SessionToken were non-empty, Expiration was in the future, and the status was the recorded 200.

Related open issues that do NOT cover this check (the replay report marked it neither OWNED nor ALREADY FILED, so none of them carries its replay key): 20261125T014344Z-cognito-identity-getcredentialsforidentity-vends-a-credentials-accesskeyid-that.md (same symptom, raised against the wire corpus simparity-wire-aws-v1, keyed on different fixtures), 20261029T071507Z-cognito-identity-getcredentialsforidentity-under-a-token-role-mapping.md (Token role-mapping path), 20261028T221339Z-cognito-identity-3-net-new-getcredentialsforidentity-root-causes.md (developer-identity and Rules-mapping paths), 20261028T040721Z-cognito-identity-cognito-idp-iam-getcredentialsforidentity-vends-an.md (IAM-OIDC-registered-issuer path) and 20261026T234020Z-cognito-identity-a-web-identity-session-still-vends-an-emul-class-accesskeyid.md (AssumeRoleWithWebIdentity session). A single fix in the shared minting component would close this one together with those.

Traces: behavioral check cognito-identity.get-credentials-for-identity-returns-sts-creds.

## Evidence
Replay of simparity-behavioral-aws-v1 against the emulator built from this checkout: 341/353 passed (96.6%), 12 mismatched, 0 errored, bootstrap_signal false (the emulator served; cognito-identity scored 282/289).

Failing check (mismatch): cognito-identity.get-credentials-for-identity-returns-sts-creds
  File "check_cognito_identity_get_credentials_for_identity_returns_sts_creds.py", line 70, in run
    assert c["AccessKeyId"].startswith("AS"), f"unexpected access key form: {c['AccessKeyId']!r}"
  AssertionError: unexpected access key form: 'EMULATORAS6QO4OZ3GFI'

Expected: HTTP 200 with $.Credentials.AccessKeyId being an STS temporary-credential access key id — fixed key-type prefix 'ASIA' followed by uppercase-alphanumeric body characters (the body is per-run and not asserted).
Actual:   HTTP 200 with $.Credentials.AccessKeyId whose fixed leading text is the literal 'EMULATOR' plus a random body; no AWS key-type prefix.

Controls that isolate the cause: the call itself succeeded on the first poll (no ClientError, no 4xx/5xx), IdentityId in the response equalled the IdentityId from GetId, SecretKey and SessionToken were both non-empty, Expiration was in the future, and all the preceding steps (CreateIdentityPool, iam:CreateRole, SetIdentityPoolRoles, GetId, sts:GetCallerIdentity) passed. The only divergence is the key-id class, and the scenario uses no role mapping, no developer provider and no CustomRoleArn, so the defect is in the shared vend path.

Deliberately excluded as non-requirements: the key-id body characters after the prefix, the secret key, the session token, the expiration timestamp, the identity id and the request id — all differ on every run. The check's later assertions (re-signing with the vended credentials and asserting the caller ARN references the role) were never reached and are not claimed here.

## Steps to Reproduce
1. git clone the repo, build and boot the emulator from this checkout.
2. CreateIdentityPool with IdentityPoolName=<any> and AllowUnauthenticatedIdentities=true.
3. iam:CreateRole with an AssumeRolePolicyDocument whose Principal is {"Federated": "cognito-identity.amazonaws.com"}, Action sts:AssumeRoleWithWebIdentity, Condition StringEquals cognito-identity.amazonaws.com:aud = the pool id and ForAnyValue:StringLike cognito-identity.amazonaws.com:amr = "unauthenticated".
4. SetIdentityPoolRoles(IdentityPoolId=<pool>, Roles={"unauthenticated": <role arn>}).
5. GetId(IdentityPoolId=<pool>) to obtain an IdentityId.
6. GetCredentialsForIdentity(IdentityId=<that id>) and read $.Credentials.AccessKeyId from the 200 response: AWS returns an STS temporary-credential key id whose fixed prefix is 'ASIA'; the emulator returns one whose fixed prefix is the literal 'EMULATOR' (observed 'EMULATORAS6QO4OZ3GFI').
7. Equivalently, replay the behavioral check cognito-identity.get-credentials-for-identity-returns-sts-creds; it fails at line 70 on the key-id prefix assertion.
