Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: ee9158183ef0aaaafe0220498723a8ffac3a6657

# A presented token is matched to the FIRST identity source of its issuer, so a store holding two sources for one issuer judges and types every token by one of them

_Filed: 2026-12-02T20:43:59Z_
_Operation: IsAuthorizedWithToken | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `ee9158183ef0aaaafe0220498723a8ffac3a6657`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

Both token-based authorization operations resolve a presented token to exactly ONE identity source with `store.identity_sources.values().find(..)` — the first entry of the `BTreeMap` whose issuer matches. Everything else about the token is then decided from that one source: whether the client it was issued to is accepted (`audience_accepted`), the entity type its principal carries, the type its groups map to, and the entity types the request's `entities` slice may not supply (`owned_entity_types`).

A policy store may legitimately hold SEVERAL identity sources for the same issuer: `CreateIdentitySource` performs no duplicate-issuer/duplicate-pool check at all, and the crate's own test suite builds exactly that state — `identity_source_group_entity_type.rs` creates two identity sources in ONE store, both pointing at the SAME Cognito user pool, and reads both back. In that state the second source governs nothing:

* a token issued to a client listed only in the second source's `clientIds` (or `audiences`) is refused with the audience refusal, because `audience_accepted` is evaluated against the first source alone — even though the store does hold a source that accepts that client;
* the principal built for the token always carries the FIRST source's `principalEntityType` and the first source's mapped group entity type, so the second source's `principalEntityType` can never produce a principal;
* the `entities` refusal list (`owned_entity_types`) is the first source's, so the second source's own principal/group types are not protected.

The selection is inconsistent with itself: `matching_source` already narrows the candidates by ONE dimension of "can this source process this token" — the OIDC `tokenSelection` kind — but ignores the other dimension the same module owns a predicate for (`audience_accepted`), leaving that one to refuse the whole call instead of to skip a non-matching source. So whether a store with two sources for one issuer works depends on which dimension the two sources differ in.

## Evidence

The selection takes the FIRST match and narrows only by token KIND — `src/state/token.rs:527-549`:

    fn matching_source<'s>(
        store: &'s PolicyStore,
        issuer: &str,
        kind: TokenKind,
    ) -> Option<&'s IdentitySource> {
        store.identity_sources.values().find(|source| {
            match &source.configuration {
                IdentitySourceConfiguration::CognitoUserPool(cognito) => {
                    ::service_com_amazonaws_cognitoidentityprovider_awscognitoidentityproviderservice
                        ::state::is_pool_issuer(&cognito.region, &cognito.user_pool_id, issuer)
                }
                IdentitySourceConfiguration::OpenIdConnect(oidc) => {
                    oidc.issuer == issuer
                        && match (&oidc.token_selection, kind) {
                            (OpenIdConnectTokens::AccessToken { .. }, TokenKind::Access)
                            | (OpenIdConnectTokens::IdentityToken { .. }, TokenKind::Identity) => true,
                            ...

its own doc assumes there is exactly one — `src/state/token.rs:512-516`:

    /// The identity source of `store` that issued a token claiming `issuer`, when the source
    /// also accepts a token presented in `kind`'s member.
    ///
    /// An identity source IS an issuer this store trusts, so matching one is what makes a
    /// token's claims usable here and what decides which entity types its principal carries.

and everything after it is decided from that single `source` — `src/state/token.rs:487-503`:

        if !audience_accepted(source, &read) {
            return Err(TokenRefusal::AudienceNotAccepted { kind });
        }
        check_window(&read, now).map_err(refuse)?;

        let principal = principal_entity(source, &read, kind).map_err(refuse)?;
        let mapping = group_mapping(source);
        ...
        let mut owned_entity_types = vec![source.principal_entity_type.clone()];

The predicate the selection does NOT use exists in the same module and is documented as the SOURCE's acceptance rule — `src/state/token.rs:566-576`:

    /// Whether the client a token was issued to is one the identity source accepts.
    ///
    /// A source names the clients whose tokens the policy store accepts — `clientIds` for an
    /// Amazon Cognito user pool, and for the two arms of an OpenID Connect token selection the
    /// `audiences` / `clientIds` ...
    fn audience_accepted(source: &IdentitySource, read: &::service_common::jwt::CompactJws) -> bool {

Nothing refuses a second source for the same issuer: `CreateIdentitySource` resolves the provider, resolves `principalEntityType`, checks only the per-store count quota and inserts — `src/ops/create_identity_source.rs:291-357` (no issuer/pool uniqueness check anywhere in the handler).

The crate's own suite builds two sources on ONE store pointing at the SAME pool — `tests/all/identity_source_group_entity_type.rs:164-176`:

    let pool = harness::user_pool(&router, "group-type-pool").await;
    ...
        let store_id = store_with_validation_off(&router).await;
        let written = provider(&pool, requested);
        let created = created_with(&router, &store_id, &written).await;
        let updated = updated_to(&router, &store_id, &seed, &written).await;

where `updated_to` creates a further source in the same store and updates it (`tests/all/identity_source_group_entity_type.rs:66-84`). Both rows of that test configure the two sources identically, so no existing test exercises two sources of one issuer that DIFFER — nothing pins the current first-match behaviour.

## Steps to Reproduce

1. Create a Cognito user pool P (cognito-idp CreateUserPool) with two app clients, C1 and C2.
2. CreatePolicyStore(validationSettings={mode: OFF}); note policyStoreId.
3. CreateIdentitySource(policyStoreId, configuration={cognitoUserPoolConfiguration:{userPoolArn: <P>, clientIds:["C1"]}}, principalEntityType="My::User") — this is the first source (lowest identitySourceId).
4. CreateIdentitySource(policyStoreId, configuration={cognitoUserPoolConfiguration:{userPoolArn: <P>, clientIds:["C2"]}}, principalEntityType="My::Admin") — a second source for the SAME issuer, accepted with no conflict.
5. Obtain an ID token from pool P issued to client C2 (cognito-idp AdminInitiateAuth with C2).
6. Call IsAuthorizedWithToken(policyStoreId, identityToken=<that token>, action, resource). Observe 400 ValidationException with the audience-not-accepted sentence: `audience_accepted` was evaluated against the FIRST source (clientIds=["C1"]) only, although the store holds a source that accepts C2.
7. Repeat with a token issued to C1: the call succeeds and the reported `principal.entityType` is always "My::User" (the first source's), so the second source's principalEntityType can never produce a principal for this pool.
8. Repeat both steps with BatchIsAuthorizedWithToken for the same results — both operations go through crate::ops::token_identity -> state::token::verify -> matching_source.
