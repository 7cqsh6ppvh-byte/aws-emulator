Issue-Severity: LOW
Issue-Gap-Class: error-response
Issue-Commit: 16c1d8ca2c6c9c3c20e44e363e974224bd9dd432

# Cluster::verify_service_account_token refuses an unpublished `kid` with the catch-all "never issued" verdict its own doc says it does not use, and duplicates the handler's check

_Filed: 2026-12-04T16:45:42Z_
_Operation: AssumeRoleForPodIdentity | Class: error-response_

> _Note: this issue was identified against the code base at commit `16c1d8ca2c6c9c3c20e44e363e974224bd9dd432`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`AssumeRoleForPodIdentity` resolves every exchange through `Cluster::verify_service_account_token`. That method's documentation promises that the already-parsed JOSE header it is handed lets it tell apart two different refusals: a token signed by a key THIS cluster does not publish is "refused for that reason rather than for being unknown". The code directly under that sentence does the opposite: it returns `TokenRejection::Invalid`, the variant this same file documents as meaning exactly "the token is not one this cluster issued at all" — i.e. the "unknown" verdict the doc says is not used for this case. There is no third variant for the key-publication failure, so the distinction the doc asserts does not exist in the code at all.

The same rule is also implemented twice. The handler pre-checks `cluster.publishes_signing_key(&token_headers.key_id)` itself before calling `verify_service_account_token`, and answers it as a header failure (`TokenMalformation::InvalidHeader(KEY_ID_HEADER)` -> "The token included in the request has invalid header - kid."). `verify_service_account_token` then checks the very same predicate again and would answer it as "it must be a token the cluster issued for the audience pods.eks.amazonaws.com". The two copies therefore already disagree about what the failure IS, and the second copy is dead on the handler path precisely because the first one shadows it — so the promise in its doc can never be observed, and any other caller of this public method (it is `pub`) is given the misleading reason.

The defect is the contradiction itself: either the branch should produce a verdict distinct from `Invalid` (as its doc states), or the doc sentence and the redundant branch should go, with the handler's single check remaining the one place the rule is stated. Nothing in the crate justifies keeping both.

## Evidence

The doc promises a distinct reason — `services/service-com-amazonaws-eksauth-eksauthfrontend/src/state.rs:734-737`:
```
    /// `headers` is the already-parsed JOSE header of `token`, so a token signed by a key
    /// this cluster does not publish is refused for that reason rather than for being
    /// unknown. It is NOT what authenticates the token: the record lookup below is, which
    /// is why copying a cluster's `kid` into a token of one's own gains nothing.
```

The code immediately under it returns the "unknown" variant — `state.rs:743-751`:
```
    pub fn verify_service_account_token(
        &self,
        token: &str,
        headers: &JoseHeaders,
        now: SystemTime,
    ) -> Result<ServiceAccountIdentity, TokenRejection> {
        if !self.publishes_signing_key(&headers.key_id) {
            return Err(TokenRejection::Invalid);
        }
```
…which is the SAME value returned two lines later for a token the cluster has no record of at all — `state.rs:752-755`:
```
        let issued = self
            .issued_tokens
            .get(token)
            .ok_or(TokenRejection::Invalid)?;
```

And `TokenRejection::Invalid` is documented in this same file as meaning exactly "unknown" — `state.rs:1101-1103`:
```
    /// The token is not one this cluster issued at all: a value it never issued, or one
    /// whose characters were changed, so no claim of it was reached.
    Invalid,
```

The duplicated rule, copy 1 (the handler, which shadows the state check) — `services/service-com-amazonaws-eksauth-eksauthfrontend/src/ops/assume_role_for_pod_identity.rs:316-321`:
```
            if !cluster.publishes_signing_key(&token_headers.key_id) {
                refused(&caller_akid, &input.cluster_name, "InvalidTokenException");
                return Err(malformed_token(TokenMalformation::InvalidHeader(
                    KEY_ID_HEADER,
                )));
            }
```
called one statement before copy 2 — `ops/assume_role_for_pod_identity.rs:322-323`:
```
            let identity = cluster
                .verify_service_account_token(&input.token, &token_headers, now)
```

The two copies answer different sentences for one predicate — `ops/assume_role_for_pod_identity.rs:512-514`:
```
        TokenMalformation::InvalidHeader(name) => {
            format!("The token included in the request has invalid header - {name}.")
        }
```
versus `ops/assume_role_for_pod_identity.rs:565-571`:
```
        TokenRejection::Invalid => AssumeRoleForPodIdentityErrorModeled::InvalidTokenException(
            InvalidTokenException {
                message: Some(format!(
                    "The service account token is invalid: it must be a token the cluster \
                     issued for the audience {PODS_AUDIENCE}."
                )),
```

Test coverage: none pins the state-level branch. `grep` over the whole crate finds `verify_service_account_token` and `publishes_signing_key` only in `src/` (`src/ops/assume_role_for_pod_identity.rs:316,323`, `src/state.rs:721,743,749`) and never in `tests/all/`, so no test asserts which `TokenRejection` the key-publication branch yields. The HTTP-level behaviour that IS pinned exercises only the handler's copy: `tests/all/token_header_layers.rs:693` `the_key_id_resolves_only_against_the_cluster_that_publishes_it` asserts the kid-layer message for "the key id of {cluster} presented to {elsewhere}" via `Layer::UnresolvableKeyId` (`:728-735`), i.e. the handler's `InvalidHeader(kid)` sentence — so removing the redundant branch, or giving it a distinct verdict, changes no pinned response.

## Steps to Reproduce

1. Open `services/service-com-amazonaws-eksauth-eksauthfrontend/src/state.rs` and read lines 734-737 (the doc) immediately followed by lines 743-751 (the code), then lines 1101-1103 (what `TokenRejection::Invalid` is documented to mean).
2. Observe that the doc says a token signed by a key the cluster does not publish is "refused for that reason rather than for being unknown", while the code returns `TokenRejection::Invalid`, the variant documented as "the token is not one this cluster issued at all" — and that the enum has no other variant for this case.
3. Call `Cluster::verify_service_account_token` directly (it is `pub`) with a `JoseHeaders` whose `key_id` is another cluster's `signing_key_id()` and a token that cluster really issued: it returns `Err(TokenRejection::Invalid)`, the same value a token the cluster never issued returns, so the caller cannot tell the two apart as the doc promises.
4. Open `services/service-com-amazonaws-eksauth-eksauthfrontend/src/ops/assume_role_for_pod_identity.rs:316-323` and observe the handler evaluates `cluster.publishes_signing_key(&token_headers.key_id)` itself one statement before `verify_service_account_token` re-evaluates it, with a different answer ("invalid header - kid" at `:512-514` versus "it must be a token the cluster issued…" at `:565-571`).
5. Confirm the second copy is unreachable over HTTP: run `tests/all/token_header_layers.rs:693` `the_key_id_resolves_only_against_the_cluster_that_publishes_it`, which presents one cluster's `kid` to another registered cluster and gets the handler's kid-layer message — never the state module's sentence.
