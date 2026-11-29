Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cognito-identity.deploy-cognito-identity-3-cfn-principal-tag-governs-tenant-access cognito-identity.role-mapping-ambiguous-resolution-deny-blocks-credentials
Issue-Shape-Id: com.amazonaws.cognitoidentity#AWSCognitoIdentityService
Issue-Key: cognito-identity.deploy-cognito-identity-3-cfn-principal-tag-governs-tenant-access|run#25|AssertionError|assert issuer == f"https://{provider}", (
Issue-Key: cognito-identity.role-mapping-ambiguous-resolution-deny-blocks-credentials|run#26|AssertionError|assert recheck["Credentials"]["AccessKeyId"].startswith("ASIA"), (
Issue-Commit: 651135b49fea19905577d11cbca330c9c55975b3

# cognito-identity: 2 net-new causes — a user-pool ID token's iss claim is the bare emulator endpoint instead of the pool's ProviderName, and GetCredentialsForIdentity vends an EMULATOR-class AccessKeyId instead of the ASIA class

> _Note: this issue was identified against the code base at commit `651135b49fea19905577d11cbca330c9c55975b3`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetCredentialsForIdentity

## Description
Two distinct net-new root causes, both grounded in failing behavioral checks listed under the suite's `### cognito-identity` heading. Both must be closed before this issue is submitted.

=== Cause 1 of 2: the ID token minted for a user pool carries an `iss` claim naming the emulator's own listener rather than the pool's ProviderName ===

AWS: a Cognito user pool's `ProviderName` is the issuer form `cognito-idp.<region>.<domain>/<userPoolId>` (Smithy: cognito-identity `CognitoIdentityProvider$ProviderName`, documented as "The provider name for an Amazon Cognito user pool. For example: cognito-idp.us-east-1.amazonaws.com/us-east-1_123456789"; it is also what `AWS::Cognito::UserPool`'s `ProviderName` attribute returns in CloudFormation). Every ID/access token that pool issues carries `iss` = `https://` + that ProviderName, so the string a relying party reads out of the token is byte-identical to the key it must use in `Logins` and to the OIDC provider it registered. The ProviderName/`iss` pair is the requirement; the region and pool id inside it are values taken from the request and the emulator's own state, and the port/host of any particular run is never part of it.

Emulator: the ID token returned by the pool's auth flow carries an `iss` of the form `https://<emulator-listen-host>:<port>/<userPoolId>` — a bare endpoint address with the pool id appended — while the same stack's `ProviderName` output is the correct `cognito-idp.<region>.amazonaws.com/<userPoolId>`. The two therefore disagree, and the token's issuer does not identify the pool as AWS identifies it.

Why: a client that trusts AWS's behavior validates the token by comparing `iss` against the provider it configured (the ProviderName it got from CreateUserPool/CFN) and uses that same string as the `Logins` map key for GetId/GetCredentialsForIdentity. With the emulator's `iss` the comparison fails, so federation, principal-tag mapping and role mapping keyed on the provider cannot be exercised at all; worse, the issuer value varies per run because it embeds the listener host and port, so nothing a client pins can ever match.

Fix: the user-pool token issuer/claim construction — the component that builds the JWT claim set for the pool's auth flows must derive `iss` from the pool's ProviderName (`cognito-idp.<region>.<dns-suffix>/<userPoolId>`), the same value the pool's describe/ARN/ProviderName surfaces already report, instead of from the server's bound listener address.

Note for the fixer: several RESOLVED reports claim this exact class of defect fixed (`issues/things-that-now-work/20261124T070730Z-cognito-identity-3-net-new-causes-a-user.md` cause "a user-pool ID token's iss is the bare emulator endpoint instead of the pool's ProviderName", and `issues/things-that-now-work/20261115T035031Z-cognito-identity-cognito-idp-the-cognito-id-token.md`). This is NOT a refusal regression, so it is filed as a live divergence rather than a REOPENS: the token is served with a 200 and simply carries the wrong issuer. Those fixes evidently did not cover the CFN-deployed-pool path this check drives.

Traces: cognito-identity.deploy-cognito-identity-3-cfn-principal-tag-governs-tenant-access.

=== Cause 2 of 2: GetCredentialsForIdentity vends temporary credentials whose AccessKeyId is in the EMULATOR class, not the ASIA class ===

AWS: every set of temporary security credentials vended for a Cognito identity carries an `AccessKeyId` whose leading four-character class token is `ASIA` (AWS IAM User Guide, "IAM identifiers" → unique identifier prefixes: `ASIA` for temporary (AWS STS) access key ids, `AKIA` for a long-term IAM user key). The Smithy model puts no prefix constraint on `Credentials$AccessKeyId` (GetCredentialsForIdentity output `Credentials`), so the class token is AWS's documented behavior rather than a model constraint. Only the leading four characters are the requirement; the characters after them are a per-mint random value and are NOT part of it.

Emulator: GetCredentialsForIdentity answers 200 with `Credentials.AccessKeyId` beginning with the literal `EMULATOR` (observed form `EMULATORAS…`). The surrounding role-mapping behavior in this check is correct — the AmbiguousRoleResolution=Deny refusal (403 NotAuthorizedException, "The ambiguous role mapping rules for: <providerName> denied this request.") is served correctly, and the mapped login is still vended afterwards — so the only divergence is the credential's class token.

Why: a client relying on AWS's behavior distinguishes a temporary session from a long-term key by that prefix (session-vs-key branching, credential-scanner and policy tooling, assertions in deployment smoke tests). An `EMULATOR`-class id is in neither class, so such a client classifies a legitimately vended Cognito session as neither temporary nor long-term.

Fix: the credential-minting component the Cognito identity vending path uses. Per the existing analysis in `issues/things-that-do-not-work/20261026T234020Z-cognito-identity-a-web-identity-session-still-vends-an-emul-class-accesskeyid.md` (and the sibling STS reports it lists, e.g. `20261115T051545Z-sts-assumerole-inside-a-function-still-vends-an-emul-class-accesskeyid.md`), the class is chosen in the core credential store, not in a service crate — a handler cannot fabricate the prefix without making the credential unusable for subsequently signed calls. Those open issues cover other checks; NONE of them carries this check's replay key, which is why this cause is filed here. One change to the session-minting class closes all of them together.

Traces: cognito-identity.role-mapping-ambiguous-resolution-deny-blocks-credentials.

## Evidence
Cause 1 — check `cognito-identity.deploy-cognito-identity-3-cfn-principal-tag-governs-tenant-access`:
  AssertionError: the ID token issuer 'https://127.0.0.1:32877/us-west-2_ed9e3f827' is not the pool's ProviderName 'cognito-idp.us-west-2.amazonaws.com/us-west-2_ed9e3f827'
  Expected: the ID token's `iss` claim == 'https://' + the pool's ProviderName, i.e. 'https://cognito-idp.<region>.amazonaws.com/<userPoolId>'. Fixed text of the requirement: the scheme 'https://' followed by 'cognito-idp.', the region, '.amazonaws.com/', and the pool id; the region and pool id are values from the request/state. Actual: 'https://<emulator host>:<port>/<userPoolId>' — the host and port are the per-run listener address and are not part of any requirement, the defect is that the issuer is the listener at all.
  The same stack's CFN output `ProviderName` was the correct issuer form, so the two surfaces of the same fact disagree inside one run.

Cause 2 — check `cognito-identity.role-mapping-ambiguous-resolution-deny-blocks-credentials`:
  AssertionError: the mapped login stopped working after the denial: {'IdentityId': 'us-west-2:…', 'Credentials': {'AccessKeyId': 'EMULATORASZDYU2IG2O7', 'SecretKey': '…', 'SessionToken': '…', 'Expiration': …}, 'ResponseMetadata': {'HTTPStatusCode': 200, …}}
  The assertion is `recheck["Credentials"]["AccessKeyId"].startswith("ASIA")`.
  Expected: AccessKeyId[:4] == 'ASIA'. Actual: 'EMUL' (full observed id 'EMULATORASZDYU2IG2O7'; the characters after the class token are a per-mint value and are not part of the requirement).
  Everything earlier in the check passed, including the 403 NotAuthorizedException with message 'The ambiguous role mapping rules for: cognito-idp.<region>.amazonaws.com/<userPoolId> denied this request.' — so the Deny path itself is correct and the sole divergence is the credential class.

## Steps to Reproduce
Cause 1:
1. Deploy a CloudFormation stack containing an AWS::Cognito::UserPool, an AWS::Cognito::UserPoolClient (ADMIN_USER_PASSWORD_AUTH enabled), an AWS::Cognito::IdentityPool wired to that pool, and an AWS::Cognito::IdentityPoolPrincipalTag; output the pool's `ProviderName`.
2. AdminCreateUser + AdminSetUserPassword(Permanent=true), then AdminInitiateAuth with AuthFlow=ADMIN_USER_PASSWORD_AUTH.
3. Base64-decode the `AuthenticationResult.IdToken` payload and read `iss`.
   Expected: 'https://' + the stack's `ProviderName` output ('https://cognito-idp.<region>.amazonaws.com/<userPoolId>').
   Actual: 'https://<emulator host>:<port>/<userPoolId>'.

Cause 2:
1. Create a user pool with a custom attribute `custom:tier` plus an app client; mint an ID token for a user whose `custom:tier` is 'admin'.
2. CreateIdentityPool wired to that provider/client; create authenticated/unauthenticated/rule roles trusting cognito-identity.amazonaws.com for sts:AssumeRoleWithWebIdentity.
3. SetIdentityPoolRoles with RoleMappings[{provider}:{clientId}] = Type=Rules, AmbiguousRoleResolution=Deny, one rule matching custom:tier == 'admin' → the rule role.
4. GetId, then GetCredentialsForIdentity for that identity with the matching login.
5. Inspect `Credentials.AccessKeyId[:4]`: the emulator yields 'EMUL'; AWS yields 'ASIA'.
