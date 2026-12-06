Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: iam.get-open-id-connect-provider-contract iam.op-contract-create-openid-connect-provider
Issue-Shape-Id: com.amazonaws.iam#AWSIdentityManagementV20100508
Issue-Key: iam.get-open-id-connect-provider-contract|run#9|AssertionError|assert resp["Url"] == expected_url, f"expected scheme-stripped Url {expected_url!r}, got {resp['Url']!r}"
Issue-Key: iam.op-contract-create-openid-connect-provider|run#7|AssertionError|assert got["Url"] == oidc_url.removeprefix("https://"), (
Issue-Commit: 31871168c94c109a20ef1773787e4361f68d578b

# iam: GetOpenIDConnectProvider reports the emulator's own endpoint authority as the provider Url instead of the registered, scheme-stripped issuer URL

> _Note: this issue was identified against the code base at commit `31871168c94c109a20ef1773787e4361f68d578b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateOpenIDConnectProvider

## Description
Cause 1 of 1: an OIDC provider registered with an AWS-hosted issuer URL reads back with its host replaced by the address this emulator was reached on, so the Url a client gets is not the Url it registered. Failing checks: iam.get-open-id-connect-provider-contract, iam.op-contract-create-openid-connect-provider.

AWS: CreateOpenIDConnectProvider takes the issuer in `Url` (Smithy: CreateOpenIDConnectProviderRequest.Url, target OpenIDConnectProviderUrlType, @required, @length 1..255). Its documentation states "The URL of the identity provider. The URL must begin with https:// and should correspond to the iss claim in the provider's OpenID Connect ID tokens... Typically the URL consists of only a hostname... The URL should not contain a port number." GetOpenIDConnectProvider.Url is documented as "The URL that the IAM OIDC provider resource object is associated with" — i.e. the URL the provider was registered with. AWS stores and returns exactly that value with the `https://` scheme stripped and nothing else rewritten: register `https://<issuer-host>/<path>` and GetOpenIDConnectProvider answers 200 with `Url = <issuer-host>/<path>`. The host, port and path of the returned value are those of the REGISTERED issuer, never those of the IAM endpoint that served the call. (The scheme-stripping rule itself is recorded behavior plus the model's doc link; it is what both checks assert.)

Emulator: the create handler deliberately records the address it was served at alongside the provider and the read reports that address in place of the registered issuer host whenever the registered issuer is one of AWS's own hostnames. Registering the issuer `https://cognito-idp.<region>.amazonaws.com/<user-pool-id>` and reading the provider back yields `Url = "<emulator-host>:<emulator-port>/<user-pool-id>"` — the issuer hostname is gone, and a port number the request never carried has been introduced. Both replayed checks fail on exactly that member: expected `cognito-idp.us-west-2.amazonaws.com/us-west-2_29ed64a34`, got `127.0.0.1:34309/us-west-2_29ed64a34` (and the same for the second check's pool id). Only the host:port substitution is the requirement here; the specific host, port and pool id are per-run values.

Why: a client reads Url back to compare it with the `iss` claim of the ID tokens it is validating, to build the provider's `sts:...:oidc-provider/<url>` condition keys, to key a web-identity role trust policy, or to re-register/diff the provider in infrastructure code. With the issuer host rewritten to the emulator's listener address, every one of those comparisons fails and nothing the caller registered is retrievable from the control plane — a web-identity trust policy or token-issuer check built from the read-back Url can never match the real issuer. Because both checks abort on this member, the rest of each contract is also left unverified by this run: the EntityAlreadyExists refusal for a duplicate Url (`Provider with url <Url> already exists.`, with `<Url>` the request's Url verbatim as fixed text + request value), the NoSuchEntity refusal for an unknown provider ARN (`OpenIDConnect Provider not found for arn <arn>`, `<arn>` taken from the request), the auto-fetched 40-hex-character SHA-1 ThumbprintList, and the no-op-on-refusal guarantee that a rejected duplicate leaves Url and ThumbprintList untouched.

Fix: in the CreateOpenIDConnectProvider handler and the provider record's reported-Url rule — the handler must store the caller's `Url` with only the `https://` scheme stripped, and the Get/List read path must report that stored value as-is. The "announce this emulator's endpoint when the issuer is an AWS-owned host" rewrite must not reach the control-plane `Url` member; if a served issuer address is needed for discovery-document fetching, keep it out of the record's reported Url.

Traces: iam.get-open-id-connect-provider-contract and iam.op-contract-create-openid-connect-provider. Code: services/service-com-amazonaws-iam-awsidentitymanagementv20100508/src/ops/create_open_id_connect_provider.rs lines 396-432 (the record write, where `announced_authority` is captured from the reached endpoint and commented as the address a read announces the issuer on) and `crate::state::OpenIdConnectProviderRecord::reported_url` in that crate's src/state.rs, which the GetOpenIDConnectProvider read path uses. Related but NOT the same cause, and not covering this: open issue 20261121T200646Z-cloudformation-eks-nothing-serves-the-oidc-discovery-document.md and 20261204T225653Z-cognito-idp-4-net-new-causes-the-pool.md both concern unserved OIDC/Cognito hosts, not IAM's stored provider Url.

## Evidence
Check iam.get-open-id-connect-provider-contract:
  request: CreateOpenIDConnectProvider Url="https://cognito-idp.us-west-2.amazonaws.com/us-west-2_29ed64a34", ClientIDList=["sts.amazonaws.com"]
  then GetOpenIDConnectProvider on the returned ARN
  expected: Url == "cognito-idp.us-west-2.amazonaws.com/us-west-2_29ed64a34" (registered URL, scheme stripped)
  actual:   Url == "127.0.0.1:34309/us-west-2_29ed64a34"
  AssertionError: expected scheme-stripped Url 'cognito-idp.us-west-2.amazonaws.com/us-west-2_29ed64a34', got '127.0.0.1:34309/us-west-2_29ed64a34'

Check iam.op-contract-create-openid-connect-provider:
  request: CreateOpenIDConnectProvider Url="https://cognito-idp.us-west-2.amazonaws.com/us-west-2_fbaa4b710" with NO ThumbprintList
  then GetOpenIDConnectProvider on the returned ARN
  expected: Url == "cognito-idp.us-west-2.amazonaws.com/us-west-2_fbaa4b710"
  actual:   Url == "127.0.0.1:44635/us-west-2_fbaa4b710"
  AssertionError: expected Url 'https://cognito-idp.us-west-2.amazonaws.com/us-west-2_fbaa4b710' (scheme stripped), got '127.0.0.1:44635/us-west-2_fbaa4b710'

In both responses the status was 200; the divergence is the value of the Url member. The generic defect is that the registered issuer's authority (host, and absence of a port) is replaced by the authority of the emulator endpoint that served the create; the literal host/port/pool-id above are per-run values, not requirements.

Emulator source confirming the rewrite is intentional: services/service-com-amazonaws-iam-awsidentitymanagementv20100508/src/ops/create_open_id_connect_provider.rs:400-417 stores `announced_authority` from `reached_emulator_endpoint_of_parts(ctx.parts())` with the comment "a read of the provider announces its issuer on that address whenever the registered issuer is one of AWS's own hosts".

## Steps to Reproduce
1. Boot the emulator and point an IAM client at it.
2. Pick any issuer URL on an AWS-owned host, e.g. create a Cognito user pool and use its issuer: Url = "https://cognito-idp.<region>.amazonaws.com/<user-pool-id>".
3. iam.create_open_id_connect_provider(Url=Url, ClientIDList=["sts.amazonaws.com"]) -> note OpenIDConnectProviderArn.
4. iam.get_open_id_connect_provider(OpenIDConnectProviderArn=<arn>).
5. Observe Url is "<emulator-host>:<emulator-port>/<user-pool-id>" instead of "cognito-idp.<region>.amazonaws.com/<user-pool-id>" (the registered URL with only the https:// scheme stripped).
6. Re-replay to confirm a fix: behavioral checks iam.get-open-id-connect-provider-contract and iam.op-contract-create-openid-connect-provider. Both also go on to assert the auto-fetched 40-hex thumbprint, the EntityAlreadyExists duplicate-Url message "Provider with url <Url> already exists.", the NoSuchEntity message "OpenIDConnect Provider not found for arn <arn>", and that a rejected duplicate leaves Url and ThumbprintList unchanged.
