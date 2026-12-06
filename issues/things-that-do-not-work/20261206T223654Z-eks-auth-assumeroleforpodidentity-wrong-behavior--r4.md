Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 218b7cc94d822c7e3dcca44975848e243a26449c

# Resolving a presented `kid` mints an RSA key pair for EVERY registered cluster, against the crate's own lazy-minting rule, and does it under the state lock

_Filed: 2026-12-06T22:36:54Z_
_Operation: AssumeRoleForPodIdentity | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `218b7cc94d822c7e3dcca44975848e243a26449c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

Every `AssumeRoleForPodIdentity` request resolves the presented token's `kid` through `ComAmazonawsEksauthEksauthfrontendState::resolves_signing_key`, which iterates EVERY registered cluster and asks each one `publishes_signing_key`. That accessor reaches `Cluster::signing_key_id()` -> `Cluster::signing_key()`, whose body is `self.signing_key.get_or_init(|| SigningKey::generate(TOKEN_SIGNING_ALGORITHM))`. So merely ASKING whether a cluster publishes a key id MINTS that cluster's RSA key pair as a side effect.

That contradicts the rule the same file states one screen above the accessor: the key is to be "Generated ONCE, on the first call that needs it — the first token this cluster signs, the first fetch of its key set, or the first token presented to it", precisely because "A key pair is CPU-bound work measured in milliseconds, and most clusters never have a token asked of them". None of the three stated triggers is met for the clusters the scan walks: a request addressed to cluster A signs no token for cluster B, fetches no key set of B, and presents no token to B — yet B's key pair is generated.

The consequences, both on the ordinary request path:

* the cost the comment says is avoided is simply moved from `CreateCluster` to this operation and multiplied: the FIRST exchange against a store holding N clusters performs up to N RSA-2048 generations. Because `.any(..)` only short-circuits once a cluster matches, a request whose `kid` resolves to nothing — the modelled `InvalidTokenException` path, which is every request against a store that has issued no token yet — walks ALL N clusters and generates ALL N keys;
* the whole scan runs while this service's state guard is held (`let guard = state.lock();` at `ops/assume_role_for_pod_identity.rs:290`, `guard.resolves_signing_key(..)` at `:299`), so those CPU-bound generations are serialized under the service-wide lock and block every concurrent exchange, including ones for clusters that already hold a key.

The handler's own per-cluster check (`cluster.publishes_signing_key(..)` at `:320`) is the one that legitimately needs the ADDRESSED cluster's key id; it is the unaddressed clusters' key material that is minted for nothing.

## Evidence

The rule the crate states for when a cluster's key pair is minted — `services/service-com-amazonaws-eksauth-eksauthfrontend/src/state.rs:446-453`:
```
    /// Generated ONCE, on the first call that needs it — the first token this cluster
    /// signs, the first fetch of its key set, or the first token presented to it — and the
    /// same key for the rest of the cluster's life. A key pair is CPU-bound work measured
    /// in milliseconds, and most clusters never have a token asked of them, so it is not
    /// minted on the registration that creates the cluster: that would make every
    /// `CreateCluster` pay for key material nothing reads.
```

The code that breaks it — `state.rs:239-243` walks every cluster:
```
    pub fn resolves_signing_key(&self, key_id: &str) -> bool {
        self.clusters
            .values()
            .any(|cluster| cluster.publishes_signing_key(key_id))
    }
```
and `publishes_signing_key` is not a read — `state.rs:720-722`:
```
    pub fn publishes_signing_key(&self, key_id: &str) -> bool {
        self.signing_key_id() == key_id
    }
```
`state.rs:510-512`:
```
    pub fn signing_key_id(&self) -> &str {
        self.signing_key().map_or("", |key| key.kid())
    }
```
`state.rs:493-499` — the generation:
```
    fn signing_key(&self) -> Option<&::service_common::jws_signing::SigningKey> {
        self.signing_key
            .get_or_init(|| ::service_common::jws_signing::SigningKey::generate(
                TOKEN_SIGNING_ALGORITHM,
            ))
            .as_ref()
    }
```

It runs on every request, inside the state guard — `services/service-com-amazonaws-eksauth-eksauthfrontend/src/ops/assume_role_for_pod_identity.rs:289-304`:
```
        let (association, identity, cluster_arn) = {
            let guard = state.lock();
            ...
            if !guard.resolves_signing_key(&token_headers.key_id) {
                refused(&caller_akid, &input.cluster_name, "InvalidTokenException");
                return Err(malformed_token(TokenMalformation::InvalidHeader(
                    KEY_ID_HEADER,
                )));
            }
```

The shared signer this crate mints through states the same expectation — `services/common/src/jws_signing.rs:119-120`:
```
    /// Generating a key pair is CPU-bound work measured in milliseconds, so a caller mints
    /// an issuer's keys when the issuer is created and never per request.
```

Test coverage: no test asserts WHICH clusters hold key material after an exchange. `tests/all/assume_role_for_pod_identity.rs:43-72` seeds only two clusters (`demo-cluster`, `Prod2`), and `tests/all/token_header_layers.rs:426` `an_unresolvable_key_id_is_refused_before_the_cluster_label_is_resolved` drives exactly the all-clusters-scanned path, so the behaviour is exercised but the per-cluster minting it causes is unpinned — nothing in the crate justifies the divergence from the quoted rule.

## Steps to Reproduce

1. Open `services/service-com-amazonaws-eksauth-eksauthfrontend/src/state.rs:446-453` and read the rule: a cluster's key pair is minted only on "the first token this cluster signs, the first fetch of its key set, or the first token presented to it", because "most clusters never have a token asked of them".
2. Follow `state.rs:239-243` (`resolves_signing_key`) -> `state.rs:720-722` (`publishes_signing_key`) -> `state.rs:510-512` (`signing_key_id`) -> `state.rs:493-499` (`signing_key`) and observe the chain ends in `get_or_init(|| SigningKey::generate(..))`: asking whether a cluster publishes a key id generates that cluster's key pair.
3. Register several clusters through `ComAmazonawsEksauthEksauthfrontendState::register_cluster` and have one of them issue a token (`Cluster::issue_service_account_token`), so only that cluster has a reason to hold key material.
4. POST one `/clusters/{thatCluster}/assume-role-for-pod-identity` with that token, as `tests/all/assume_role_for_pod_identity.rs` does.
5. Inspect every OTHER registered cluster: each now holds a generated key pair (its `signing_key_id()` is a 43-character thumbprint and its `jwks()` publishes an entry), although it signed no token, had no key set fetched and had no token presented to it — the three triggers the quoted rule names.
6. Repeat with a token whose `kid` no cluster publishes (the `InvalidTokenException` path of `tests/all/token_header_layers.rs:426`): because `.any(..)` never short-circuits, the single request generates a key pair for every registered cluster, all of it while the state guard taken at `ops/assume_role_for_pod_identity.rs:290` is held.
