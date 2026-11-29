Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cognito-identity.deep-cognito-identity-2-oidc-token-integrity-sts-detects-one-byte-tamper cognito-identity.get-credentials-for-identity-returns-sts-creds
Issue-Shape-Id: com.amazonaws.cognitoidentity#AWSCognitoIdentityService
Issue-Key: cognito-identity.deep-cognito-identity-2-oidc-token-integrity-sts-detects-one-byte-tamper|run#45|AssertionError|assert msg.startswith(MSG_UNVALIDATED_PREFIX) and msg.endswith(MSG_UNVALIDATED_SUFFIX), msg
Issue-Key: cognito-identity.get-credentials-for-identity-returns-sts-creds|run#18|AssertionError|assert c["AccessKeyId"].startswith("AS"), f"unexpected access key form: {c['AccessKeyId']!r}"
Issue-Commit: 5859e54109586f39b2d948fb204d2a16d9b110b7

# cognito-identity: 2 net-new causes — a tampered Cognito OpenID token is refused with the key-retrieval message instead of the token-validation message, and GetCredentialsForIdentity vends an EMULATOR-class AccessKeyId

> _Note: this issue was identified against the code base at commit `5859e54109586f39b2d948fb204d2a16d9b110b7`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AssumeRoleWithWebIdentity

## Description
Two net-new root causes, clustered from the only two failing checks under the behavioral suite's `### cognito-identity` heading that the replay report marked neither ALREADY FILED nor OWNED.

=== Cause 1 of 2: a Cognito OpenID token whose payload was tampered with is refused InvalidIdentityToken with the KEY-RETRIEVAL message, not the token-VALIDATION message ===

AWS: Smithy (com.amazonaws.sts#AssumeRoleWithWebIdentity) models `InvalidIdentityTokenException` with `errorKind: client`, `httpError: 400`, `awsQueryError {code: InvalidIdentityToken, httpResponseCode: 400}`, documented as "The web identity token that was passed could not be validated by Amazon Web Services. Get a new identity token from the identity provider and then retry the request." The operation's input member `WebIdentityToken` targets `clientTokenType` (@length 4..20000, @sensitive, required). AWS distinguishes the token-integrity refusals it words for distinct conditions, and a token whose signature does not check out against the issuer's published key is refused with the token-validation wording: fixed leading text `The web identity token provided could not be validated. See the `, then a variable part naming the documentation the caller is pointed at (for this operation, the `AssumeRoleWithWebIdentity` documentation reference), then the fixed trailing text ` documentation for requirements.` The emulator's own handler documentation states the same split (services/service-com-amazonaws-sts-awssecuritytokenservicev20110615/src/ops/assume_role_with_web_identity.rs:17-28): an unsigned JWT, a signature that failed to check out, and a key that could not be read are three DIFFERENT answers. Beyond the status, code and this message wording, nothing here is a requirement — the flipped byte offset, the identity id, the pool id, the role name and the request id are per-run values.

Emulator: GetOpenIdToken mints a token for the identity; the untouched token redeems (the check's positive control before the tamper passed, and the header/issuer/sub/aud assertions passed). With exactly ONE byte of the payload segment flipped (the payload still parses as JSON, so this cannot be a parse-level refusal) the emulator does return error code `InvalidIdentityToken` — the code assertion passed — but the message is `Couldn't retrieve verification key from your identity provider, please reference AssumeRoleWithWebIdentity documentation for requirements`. That is the message AWS words for the condition "the issuer publishes its keys somewhere unreachable", not for "this token's signature failed to validate". Hypothesis: the emulator resolves a token it minted itself by exact lookup in the `service_common::web_identity_tokens` registry rather than verifying the RS512 signature the token carries, so any byte change makes the token un-findable, the issuer `cognito-identity.amazonaws.com` falls through to the "issuer outside the emulator / no key retrievable" branch, and the key-retrieval refusal is emitted for what is really a signature-validation failure.

Why: a client that classifies the refusal by message — a token-integrity or audit harness distinguishing "your IdP is unreachable, retry" (transient, operator-facing) from "this token was altered and is not valid" (terminal, security-facing) — reads a tamper as an IdP connectivity problem and retries instead of rejecting the credential. It also means the emulator never proves the token it vends is actually signed: the only thing it checks is registry membership, so any integrity test of the vended token grades the wrong property.

Fix: the web-identity token verifier the operation delegates to — `crate::state::web_identity` in the STS crate, reached from the `AssumeRoleWithWebIdentity` handler — must verify the signature of a token this emulator minted against the key it minted it with, and when that verification fails emit the token-validation wording rather than falling through to the key-retrieval branch. The condition-to-message mapping, not the status or the error code, is what is wrong. (The check's two later assertions — the `alg:none` unsigned-token refusal `We don't accept unsigned JWTs` and the post-tamper positive controls — were never reached, so this issue claims nothing about them.)

Traces: cognito-identity.deep-cognito-identity-2-oidc-token-integrity-sts-detects-one-byte-tamper.

=== Cause 2 of 2: GetCredentialsForIdentity vends a Credentials.AccessKeyId outside the STS temporary-credential class ===

AWS: Smithy (com.amazonaws.cognitoidentity#GetCredentialsForIdentity) returns `Credentials.AccessKeyId` targeting `AccessKeyString`, which carries NO @pattern and NO @length, so the key-id form is recorded behavior only. What an identity pool actually vends is the credential of an `sts:AssumeRoleWithWebIdentity` session, and every set of temporary security credentials STS vends carries an `AccessKeyId` whose leading four-character key-type class is `ASIA` (a long-term IAM user key is `AKIA`) — AWS IAM User Guide, "IAM identifiers", unique identifier prefixes. The call succeeds with HTTP 200 and no error envelope; the requirement is the key-type CLASS only. The characters after the class token, the secret, the session token, the expiration and the identity id are per-run random values and are NOT requirements.

Emulator: the 200 response's `Credentials.AccessKeyId` begins with the fixed literal `EMULATOR` — observed form `EMULATORAS…` — so it is of no AWS key-type class at all. The check asserts only the leading class characters and fails on it.

Why: clients classify a credential by the key-type prefix of its access key id. SDK/CLI credential-type detection, audit and compliance tooling, and any code that must prove a caller is a role session rather than a long-term key read a Cognito-vended credential as a non-AWS, non-session credential; code that fails closed on "this is not a temporary credential" breaks, and code that asserts the session nature of the vend passes only by accident.

Fix: the shared vended-role-session minting path the cognito-identity `GetCredentialsForIdentity` handler calls after it resolves the role (services/service-com-amazonaws-cognitoidentity-awscognitoidentityservice/src/ops/get_credentials_for_identity.rs), whose vended key id is returned verbatim. Per the analysis already recorded in the related reports, the class is chosen in the core credential store (vendor/server/src/aws_credentials.rs, the sealed `CredentialKind` of vendor/server/src/credential_store.rs), so a service crate cannot fix it alone — the core must mint the published classes, after which every vending path is fixed at once.

Related open issues that do NOT carry this check's replay key (the report marked it neither OWNED nor ALREADY FILED, so none of them covers it): 20261125T014344Z-cognito-identity-getcredentialsforidentity-vends-a-credentials-accesskeyid-that.md (same cause, raised against the WIRE corpus simparity-wire-aws-v1, so its keys are fixture steps, not this check), 20261026T234020Z-cognito-identity-a-web-identity-session-still-vends-an-emul-class-accesskeyid.md (the classic-flow AssumeRoleWithWebIdentity path), 20261028T040721Z-cognito-identity-cognito-idp-iam-getcredentialsforidentity-vends-an.md, 20261029T071507Z-cognito-identity-getcredentialsforidentity-under-a-token-role-mapping.md and 20261028T221339Z-cognito-identity-3-net-new-getcredentialsforidentity-root-causes.md. One core change closes all of them together with this one.

Traces: cognito-identity.get-credentials-for-identity-returns-sts-creds.

## Evidence
Replay of simparity-behavioral-aws-v1 against the emulator built from this checkout: 329/353 passed (93.2%), 23 mismatched, 1 errored, bootstrap_signal false. 22 of the 24 failures were marked OWNED by an open issue and skipped; the two below were marked neither OWNED nor ALREADY FILED.

Cause 1 — check cognito-identity.deep-cognito-identity-2-oidc-token-integrity-sts-detects-one-byte-tamper (verdict mismatch):
  AssertionError raised at check line 226, `assert msg.startswith(MSG_UNVALIDATED_PREFIX) and msg.endswith(MSG_UNVALIDATED_SUFFIX), msg`
  Expected Error.Code: InvalidIdentityToken (HTTP 400) — MATCHED, the code assertion on the preceding line passed.
  Expected Error.Message: fixed prefix "The web identity token provided could not be validated. See the " + a variable documentation reference + fixed suffix " documentation for requirements."
  Actual Error.Message: "Couldn't retrieve verification key from your identity provider, please reference AssumeRoleWithWebIdentity documentation for requirements"
  Controls that isolate the cause: the untouched token's header (alg RS512 / typ JWS / regional kid), its 256-byte signature, its global `https://cognito-identity.<domain>` issuer, and `sub`/`aud` all passed; the positive-control sts:AssumeRoleWithWebIdentity on the untouched token succeeded and its AssumedRoleUser.Arn, SubjectFromWebIdentityToken, Audience and Provider all matched; the tamper changed exactly one byte and the tampered payload still parses as JSON. So the only divergence is which refusal CONDITION the emulator reports for a signature that does not check out.
  Not requirements and excluded: the flipped byte offset, the identity id, the pool id, the role name, the request id.

Cause 2 — check cognito-identity.get-credentials-for-identity-returns-sts-creds (verdict mismatch):
  AssertionError raised at check line 70, `assert c["AccessKeyId"].startswith("AS"), f"unexpected access key form: {c['AccessKeyId']!r}"`
  AssertionError: unexpected access key form: 'EMULATORASJA2AWGE3CY'
  Expected: HTTP 200 whose Credentials.AccessKeyId carries the STS temporary-credential key-type class (leading `ASIA`).
  Actual: HTTP 200 whose Credentials.AccessKeyId begins with the fixed literal `EMULATOR` followed by a random body.
  Controls that isolate the cause: CreateIdentityPool, CreateRole, SetIdentityPoolRoles, GetId and GetCredentialsForIdentity all succeeded, the response's IdentityId echo matched, and the failure is on the key-id class alone — the later assertions on SecretKey, SessionToken, Expiration and the re-signed GetCallerIdentity were never reached.
  Not requirements and excluded: the body characters after the class token, the secret, the session token, the expiration and the identity id.

## Steps to Reproduce
Cause 1:
1. Clone the repo, build and boot the emulator; replay check cognito-identity.deep-cognito-identity-2-oidc-token-integrity-sts-detects-one-byte-tamper.
2. Manually: CreateIdentityPool with AllowUnauthenticatedIdentities=true and AllowClassicFlow=true; create an IAM role whose trust policy federates cognito-identity.amazonaws.com for sts:AssumeRoleWithWebIdentity with condition cognito-identity.amazonaws.com:aud = the pool id.
3. GetId, then GetOpenIdToken for that IdentityId; confirm sts:AssumeRoleWithWebIdentity accepts the returned Token (the positive control).
4. Base64url-decode the token's payload segment, flip the low bit of one byte so the payload is still well-formed JSON, re-encode, and reassemble the token with the ORIGINAL header and signature segments.
5. Call sts:AssumeRoleWithWebIdentity with the tampered token and read Error.Code and Error.Message. AWS: 400 InvalidIdentityToken, "The web identity token provided could not be validated. See the <doc reference> documentation for requirements." Emulator: 400 InvalidIdentityToken, "Couldn't retrieve verification key from your identity provider, please reference AssumeRoleWithWebIdentity documentation for requirements".

Cause 2:
1. Replay check cognito-identity.get-credentials-for-identity-returns-sts-creds.
2. Manually: CreateIdentityPool with AllowUnauthenticatedIdentities=true; create a role trusting cognito-identity.amazonaws.com for sts:AssumeRoleWithWebIdentity (amr unauthenticated) and SetIdentityPoolRoles Roles={"unauthenticated": <role arn>}.
3. GetId, then GetCredentialsForIdentity with that IdentityId.
4. Read Credentials.AccessKeyId from the 200 response: AWS's leading four characters are `ASIA`; the emulator's are `EMUL` (observed 'EMULATORASJA2AWGE3CY').
