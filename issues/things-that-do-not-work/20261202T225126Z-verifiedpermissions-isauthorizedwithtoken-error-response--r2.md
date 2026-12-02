Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: d681c8b6762b8d378323c651c3badf5643880279

# A stored principalEntityType Cedar cannot read is reported as the caller's `entities` being invalid, a 400 no request member can fix

_Filed: 2026-12-02T22:51:26Z_
_Operation: IsAuthorizedWithToken | Class: error-response_

> _Note: this issue was identified against the code base at commit `d681c8b6762b8d378323c651c3badf5643880279`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`principalEntityType` is modelled as any string (`pattern: ^.*$`, length 1..200) and this crate stores it verbatim — nothing in either writer checks it against Cedar's entity-type grammar (`EntityTypeName` is parsed in exactly one place, `src/state/cedar.rs:1311`). The token authorization path then BUILDS the principal entity out of that stored value and appends it to the caller's `entities` slice before handing the slice to Cedar. If the stored value is not a Cedar entity type name (e.g. it contains a space), `build_entities` fails on the entity the SERVICE injected, and the failure is reported as `Refusal::InvalidInput` naming `/entities` — so the call answers 400 `ValidationException` whose `fieldList` blames the caller's `entities` member (a member the request need not even have sent) for stored state the caller cannot change from this request. Both token operations share the defect through `crate::ops::add_token_identity_entities`, and every `IsAuthorizedWithToken` / `BatchIsAuthorizedWithToken` call against such a store is answered this way, whatever it asks.

This contradicts the split the crate states for exactly this situation: a member the caller can fix is the `ValidationException`, and service-side state it cannot is a server fault. The two arms exist to stop precisely this misattribution.

## Evidence

The model admits any string, so the input is reachable — `smithy_query(query="shape", shape="PrincipalEntityType")`:

    "PrincipalEntityType": {"type": "string", "length": {"min": 1, "max": 200}, "pattern": "^.*$", "sensitive": true}

and the write stores it as given — `src/ops/mod.rs:856-861`:

        if let Some(entity_type) = requested {
            return Ok(PersistedPrincipalEntityType {
                value: entity_type.to_string(),
                service_default: false,
            });
        }

The authorization path builds the principal from that stored value — `src/state/token.rs:689-692`:

        Ok(ScopeEntity {
            entity_type: source.principal_entity_type.clone(),
            entity_id: prefixed_id(prefix.as_deref(), value),
        })

and the SERVICE adds it to the caller's slice — `src/ops/mod.rs:1377-1380`:

        crate::state::cedar::check_token_request_entities(supplied, &principal_entity_types)
            .map_err(crate::state::cedar::Refusal::InvalidInput)?;
        supplied.extend(identity.entities());

Cedar then refuses the whole slice, blamed on the request member — `src/state/cedar.rs:1138-1143`:

    cedar_policy::Entities::from_json_value(entities, None).map_err(|e| {
        InvalidInput::new(
            paths::ENTITIES,
            format!("the entities are not a valid Cedar entity store: {e}"),
        )
    })

and the handler lifts `InvalidInput` straight onto the caller-error channel — `src/ops/is_authorized_with_token.rs:302-310` and `:360-362`:

        let verdict = crate::state::cedar::authorize(
            store,
            &identity.principal,
            ...
        )
        .map_err(refused_by_cedar)?;

    fn refused_by_cedar(refusal: crate::state::cedar::Refusal) -> IsAuthorizedWithTokenError {
        match refusal {
            crate::state::cedar::Refusal::InvalidInput(field) => invalid(field),

The rule this breaks, stated on the type whose arms carry the split — `src/state/cedar.rs:53-58`:

    /// The arms are different HTTP answers, and keeping them apart is what stops a
    /// fault in SERVICE-side state being reported as the caller's mistake: a store
    /// whose stored schema will not parse, or one holding more Cedar than a request
    /// evaluates, is nothing the caller can fix from the request it sent.

and the same split restated on this handler — `src/ops/is_authorized_with_token.rs:355-357`:

    /// The same split `IsAuthorized` makes: a member the caller can fix is the modelled
    /// `ValidationException`, and service-side state it cannot — a stored schema that will
    /// not parse, a store holding more Cedar than one request evaluates — is a server fault.

Test coverage: `tests/all/identity_source_principal_entity_type.rs` drives the stored member through both writers but every value it uses is a well-formed Cedar type (`"MyCorp::User"`, `"MyCorp::Staff"`, `"MyCorp::Person"`, `AWS::Cognito`), and `tests/all/oidc_identity_source_authorization.rs` authorizes only against such sources, so nothing pins this path.

## Steps to Reproduce

1. CreatePolicyStore with {"validationSettings": {"mode": "OFF"}} and note the policyStoreId (the store holds no schema, so schema_principal_entity_types contributes nothing).
2. CreateIdentitySource with {policyStoreId, "principalEntityType": "My Principal" (model-legal: pattern ^.*$), "configuration": {"openIdConnectConfiguration": {"issuer": "https://idp.example.com", "tokenSelection": {"identityTokenOnly": {"principalIdClaim": "sub"}}}}} — accepted, because no writer checks the value against Cedar's entity-type grammar.
3. Build a well-formed compact JWS (3 segments, alg RS256, non-empty signature; the issuer is outside the emulator so no signature check is made) whose claims are {"iss": "https://idp.example.com", "sub": "alice", "exp": <now + 1h>}.
4. Call IsAuthorizedWithToken with {policyStoreId, "identityToken": <that token>, "action": {"actionType": "Action", "actionId": "view"}, "resource": {"entityType": "Photo", "entityId": "p1"}} and NO entities member.
5. Observe HTTP 400 ValidationException whose fieldList entry has path "/entities" and message "the entities are not a valid Cedar entity store: ..." — blaming a member the request did not send for the principal entity the service built from the stored identity source; no change to any request member makes the call succeed.
6. Repeat with BatchIsAuthorizedWithToken (same shared helper) for the same answer.
