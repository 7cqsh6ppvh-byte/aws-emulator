Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: eks.irsa-web-identity-rejected-when-the-oidc-provider-is-deregistered
Issue-Shape-Id: com.amazonaws.eks#AWSWesleyFrontend
Issue-Key: eks.irsa-web-identity-rejected-when-the-oidc-provider-is-deregistered|run#29|AssertionError|assert message == expected, f"expected the refusal {expected!r}, got {message!r}"
Issue-Commit: 1aa0f142fcc01b0e354e6520426c02d260d3074c

# STS AssumeRoleWithWebIdentity's InvalidIdentityToken message leaks the emulator's own 'No OpenIDConnect provider found...' wording instead of AWS's generic token-validation sentence

> _Note: this issue was identified against the code base at commit `1aa0f142fcc01b0e354e6520426c02d260d3074c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AssumeRoleWithWebIdentity

## Description
Cause 1 of 1: when the IAM OIDC provider for a cluster's issuer has been deregistered, AssumeRoleWithWebIdentity correctly refuses with InvalidIdentityToken but carries the wrong message.
  AWS:      Smithy (services/service-com-amazonaws-sts-awssecuritytokenservicev20110615/smithy-model/com-amazonaws-sts-awssecuritytokenservicev20110615.json): AssumeRoleWithWebIdentity errors include InvalidIdentityTokenException, errorKind client, httpError 400, awsQueryError code InvalidIdentityToken / httpResponseCode 400. Recorded behavior for the message: STS answers HTTP 400 InvalidIdentityToken with the single generic sentence 'The web identity token provided could not be validated. See the AssumeRoleWithWebIdentity documentation for requirements.' — the whole sentence is fixed text with NO variable part. It is deliberately generic: STS does not attribute the refusal to a particular cause, and in particular does not disclose whether an identity provider exists in the account or what its URL is.
  Emulator: HTTP 400 InvalidIdentityToken (the code is right) with the message 'No OpenIDConnect provider found in your account for <issuer URL>' — the emulator's own wording, built from the request's token issuer (the URL in the recorded message is a per-run value and is not part of any requirement).
  Why:      the message is part of the error contract. A client, SDK or log pipeline that matches or surfaces STS's token-validation sentence sees unfamiliar text, so error-message assertions, support runbooks and user-facing messages all diverge; and the emulator discloses account federation state (that no provider is registered for that issuer) that real STS deliberately withholds, which trains callers to depend on information AWS never returns.
  Fix:      the error construction of the AssumeRoleWithWebIdentity handler in the STS service crate — when no registered OIDC provider matches the token's issuer, return InvalidIdentityToken with AWS's fixed sentence rather than an issuer-specific explanation. Note the sequence around the refusal is already correct: the same token and role are accepted before the provider is deleted and again after the same issuer URL is re-registered.
  Traces:   eks.irsa-web-identity-rejected-when-the-oidc-provider-is-deregistered.

## Evidence
Behavioral suite simparity-behavioral-aws-v1, check eks.irsa-web-identity-rejected-when-the-oidc-provider-is-deregistered [mismatch] (listed by the report under service heading '### eks'):

AssertionError: expected the refusal 'The web identity token provided could not be validated. See the AssumeRoleWithWebIdentity documentation for requirements.', got 'No OpenIDConnect provider found in your account for https://<emulated issuer host>/id/<provider id>'

The check first asserts the error CODE and reaches it: the refusal is InvalidIdentityToken (via a bounded poll for that code), and the message is non-empty. Only the message text diverges. Fixed text required: the whole sentence above. Variable parts: none. The issuer URL in the emulator's message (host, port and id) is a per-run value.

Smithy consulted: AssumeRoleWithWebIdentity input (RoleArn, RoleSessionName, WebIdentityToken required) and errors — InvalidIdentityTokenException httpError 400, awsQueryError InvalidIdentityToken/400; IDPRejectedClaimException 403. The message text itself is recorded behavior.

## Steps to Reproduce
1. Build and boot the emulator from this checkout. CreateCluster and wait ACTIVE; register the cluster's OIDC issuer with IAM CreateOpenIDConnectProvider(Url=<issuer>, ClientIDList=[sts.amazonaws.com]); create a role whose trust policy federates that provider for a ServiceAccount subject.
2. Mint a projected ServiceAccount token for that subject and confirm AssumeRoleWithWebIdentity(RoleArn=<role>, RoleSessionName=..., WebIdentityToken=<token>) succeeds.
3. DeleteOpenIDConnectProvider for that provider ARN and confirm it is no longer listed.
4. Call AssumeRoleWithWebIdentity again with the same role and token -> HTTP 400 InvalidIdentityToken with message 'No OpenIDConnect provider found in your account for <issuer>'. Expected message: 'The web identity token provided could not be validated. See the AssumeRoleWithWebIdentity documentation for requirements.'
5. Re-register the same issuer URL and confirm the same role and token are accepted again (this already works).
6. Replay eks.irsa-web-identity-rejected-when-the-oidc-provider-is-deregistered.
