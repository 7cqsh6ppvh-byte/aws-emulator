Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: befb0ab333cae41f28d570dc2938bcb23e7f1293

# The claim a token is read for its PRINCIPAL is also reported as an attribute of that principal, which CONSUMED_CLAIMS' own rule says it must not be

_Filed: 2026-12-03T19:35:42Z_
_Operation: BatchIsAuthorizedWithToken | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `befb0ab333cae41f28d570dc2938bcb23e7f1293`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`crate::state::token::principal_attributes` maps every claim of a verified token onto the principal entity the decision is made over, excluding only (a) the claims listed in `CONSUMED_CLAIMS` and (b) the claim the identity source maps to the principal's PARENTS. The claim the same module reads to decide WHICH principal the token names is in neither exclusion, so it is copied onto the entity as an attribute:

* for a Cognito user pool source that claim is `sub` (`SUBJECT_CLAIM`), and `CONSUMED_CLAIMS` does not list it;
* for an OpenID Connect source it is the source's configured `principalIdClaim`, which no list can name because the caller chooses it.

`CONSUMED_CLAIMS`' own doc states the rule being broken: the claims the service reads "to decide whether a token is valid and whose principal it names" are "therefore not mapped to principal attributes". The code applies exactly that rule to the OTHER claim it consumes — the group claim, excluded at token.rs:793 because it became the hierarchy rather than an attribute — and not to the claim it consumed for the principal's entity id. So the two claims this module consumes in the same way are treated differently, under one comment that says both are excluded.

The observable effect is that the principal entity every token-based authorization decision is evaluated against carries an attribute the crate's own stated rule says it does not have (`principal.sub` for a user-pool source, `principal.<principalIdClaim>` for an OIDC one), so a policy can branch on it and, under a store schema that does not declare that attribute, the whole entity slice fails to type and is evaluated untyped (`crate::state::cedar::build_entities`). Either the exclusion is missing or the rule the comment states is not the rule the service applies; one of the two sides is wrong and they cannot both stand.

## Evidence

The rule, stated on the constant that implements it — services/service-com-amazonaws-verifiedpermissions-verifiedpermissions/src/state/token.rs:105-123:

```
/// The claims this service READS to decide whether a token is valid and whose principal
/// it names, and which are therefore not mapped to principal attributes: the registered
/// JWT claims the validation uses, the two claims naming the app client and the token's
/// purpose, and the per-token identifiers an issuer stamps on a token so it can be told
/// apart from the next one. Everything else a token claims is an attribute of the
/// principal it names.
const CONSUMED_CLAIMS: [&str; 11] = [
    AUDIENCE_CLAIM,
    CLIENT_ID_CLAIM,
    EXPIRY_CLAIM,
    ISSUER_CLAIM,
    NOT_BEFORE_CLAIM,
    TOKEN_USE_CLAIM,
    "auth_time",
    "event_id",
    "iat",
    "jti",
    "origin_jti",
];
```

— `SUBJECT_CLAIM` is absent from that list, although the same file says it is the claim that names the principal (token.rs:73-75):

```
/// The claim naming a token's subject (RFC 7519 §4.1.2): the immutable id of the user an
/// Amazon Cognito user pool issued the token for, and so the id its principal carries.
const SUBJECT_CLAIM: &str = "sub";
```

and it is in fact read for exactly that purpose (token.rs:666-680, `principal_entity`):

```
    let (claim, prefix) = match &source.configuration {
        IdentitySourceConfiguration::CognitoUserPool(cognito) => {
            (SUBJECT_CLAIM, Some(cognito.user_pool_id.clone()))
        }
        IdentitySourceConfiguration::OpenIdConnect(oidc) => {
            let claim = match (&oidc.token_selection, kind) { ... principal_id_claim.as_str() };
            (claim, oidc.entity_id_prefix.clone())
        }
    };
```

The attribute mapping excludes the group claim but nothing for the principal claim (token.rs:788-795, `principal_attributes`):

```
    let mut attributes = Map::new();
    for (claim, value) in &read.claims {
        if CONSUMED_CLAIMS.contains(&claim.as_str()) {
            continue;
        }
        if mapping.is_some_and(|mapping| mapping.claim == claim) {
            continue;
        }
```

That second exclusion is the sibling treatment the principal claim does not get; its reason is stated at token.rs:780-781: "the claim `mapping` maps to the principal's PARENTS — it is the hierarchy then, not an attribute".

The attributes then travel onto the principal entity the decision is evaluated against (token.rs:219-229, `TokenIdentity::entities`):

```
        let mut entities = vec![serde_json::json!({
            "uid": uid_json(&self.principal.entity_type, &self.principal.entity_id),
            "attrs": Value::Object(self.attributes.clone()),
            "parents": Value::Array(parents),
        })];
```

reached from both token handlers through the one shared helper — src/ops/mod.rs:1445-1461 (`add_token_identity_entities`, `supplied.extend(identity.entities())`), called at src/ops/batch_is_authorized_with_token.rs:324 and src/ops/is_authorized_with_token.rs:299.

Test coverage: no test in `tests/all/` asserts the principal's attribute set, so neither reading is pinned. `tests/all/oidc_identity_source_authorization.rs:402` builds an identity token carrying `"sub": "ignored-by-this-source"` for a source whose `principalIdClaim` is `USERNAME_CLAIM`, and the row assertions (`Expected::Decision { decision, entity_id, determining }`, lines 410-419) check only the decision, the principal's entity id and the determining policies — never the attributes.

## Steps to Reproduce

1. Read src/state/token.rs:105-123: the doc states the claims read to decide "whose principal it names" are "therefore not mapped to principal attributes", and the list that implements it omits `SUBJECT_CLAIM` and has no entry for an OIDC source's `principalIdClaim`.
2. Read src/state/token.rs:666-680: `principal_entity` reads `SUBJECT_CLAIM` (Cognito) / `principal_id_claim` (OIDC) to build the principal's entity id — the claim the rule above excludes.
3. Read src/state/token.rs:788-795: `principal_attributes` skips only `CONSUMED_CLAIMS` and the group-mapping claim, so the principal-naming claim falls through into the attribute map.
4. Create a policy store and a Cognito identity source, then call IsAuthorizedWithToken/BatchIsAuthorizedWithToken with an ID token whose claims include `sub`; the principal entity built at src/state/token.rs:219-229 carries `attrs: {"sub": ...}`, so a policy with `when { principal.sub == "<sub>" }` matches — the claim the module states it consumed.
5. Compare with the group claim, which the same function does exclude (token.rs:793) for the same reason (token.rs:780-781): two claims consumed the same way, only one excluded.
