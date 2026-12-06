Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: 51241aee334f3dd3c718e4ede8f219944064b29c

# A cedarJson `entities` payload that is valid JSON but no Cedar entity store is refused at `/entities` instead of the union arm the request sent, which this crate's own rule and its token siblings name

_Filed: 2026-12-06T02:51:20Z_
_Operation: IsAuthorized | Class: error-response_

> _Note: this issue was identified against the code base at commit `51241aee334f3dd3c718e4ede8f219944064b29c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`EntitiesDefinition` is a union (`entityList` | `cedarJson`), and this crate states — and pins in its own suite — that a refusal raised while evaluating must still name the ARM the client sent. `IsAuthorized` honours that for the sibling union `context` (it carries `context_path` into the evaluation so the refusal names `/context/cedarJson`) and for an `entities` cedarJson text that is not JSON at all (`/entities/cedarJson`), but NOT for a cedarJson payload that parses as JSON and is then rejected as an entity store.

On that path `IsAuthorized` (and `BatchIsAuthorized`, which runs the same two helpers) lets the payload fall through `check_request_entities` — which returns `Ok(())` for anything that is not a JSON array — into `cedar::build_entities`, whose refusal names `paths::ENTITIES` (`/entities`). So a request that sent `entities: {"cedarJson": "{}"}` or `entities: {"cedarJson": "[1, 2]"}` is answered with `fieldList[0].path == "/entities"`, a pointer that names the union rather than the member the request body actually carries.

The two token siblings refuse the identical payload at `/entities/cedarJson`, with a comment stating exactly why that is the right pointer ("Only the Cedar-JSON arm can carry something that is no entity LIST"). The result is that one and the same `entities` payload gets two different `fieldList` paths depending on which of the four authorization operations it was sent to.

## Evidence

The rule, stated in this crate's own suite — services/.../tests/all/policy_validation.rs:269-282:
```
        (
            // Valid JSON, but not a Cedar context: the refusal comes from the
            // evaluation and must still name the union ARM the client sent.
            "a context whose cedarJson is JSON but not a Cedar context",
            "IsAuthorized",
            ... "context": { "cedarJson": "[1, 2]" },
            "/context/cedarJson",
        ),
```
and the same file pins the entities arm for the not-JSON case — tests/all/policy_validation.rs:283-294: `"entities whose cedarJson is not JSON", "IsAuthorized", ... "entities": { "cedarJson": "{not json" }, "/entities/cedarJson"`.

The path that breaks it — services/.../src/ops/is_authorized.rs:213-224:
```
        let entities = crate::state::cedar::entities_to_cedar_json(
            input.entities.as_ref(),
            crate::state::cedar::MAX_ENTITIES_PER_REQUEST,
        )
        .map_err(invalid)?;
        ...
        crate::state::cedar::check_request_entities(&entities).map_err(invalid)?;

        let verdict = crate::state::cedar::authorize(
```
services/.../src/state/cedar.rs:1747-1752 — the skip, and the module's own statement of where such a payload is then refused:
```
/// A payload that is no entity LIST at all carries no entity to inspect; it is refused by
/// [`build_entities`], where what counts as a Cedar entity store is decided.
pub fn check_request_entities(entities: &serde_json::Value) -> Result<(), InvalidInput> {
    let Some(supplied) = entities.as_array() else {
        return Ok(());
    };
```
services/.../src/state/cedar.rs:1138-1143 — the pointer it ends up with:
```
    cedar_policy::Entities::from_json_value(entities, None).map_err(|e| {
        InvalidInput::new(
            paths::ENTITIES,
            format!("the entities are not a valid Cedar entity store: {e}"),
        )
    })
```
The sibling that applies the rule — services/.../src/ops/is_authorized_with_token.rs:285-293 (identical block at src/ops/batch_is_authorized_with_token.rs:310-318):
```
        let Some(supplied) = entities.as_array_mut() else {
            // Only the Cedar-JSON arm can carry something that is no entity LIST, and the
            // principal this call built belongs IN that list: refused here, where that is
            // assumed, rather than left to the evaluation to discover.
            return Err(invalid(crate::ops::InvalidInput::new(
                crate::ops::paths::ENTITIES_CEDAR_JSON,
                "it is not a Cedar entity store: an entity store is a list of entities",
            )));
        };
```
and the pointer constants it chooses between — services/.../src/ops/mod.rs:418-421:
```
    /// An authorization request's `entities`, whichever arm it carries.
    pub const ENTITIES: &str = "/entities";
    /// `entities`' Cedar-JSON arm.
    pub const ENTITIES_CEDAR_JSON: &str = "/entities/cedarJson";
```
Test coverage today: tests/all/policy_validation.rs pins `/entities/cedarJson` only for the not-JSON case and `/entities` for the capacity case; tests/all/is_authorized_with_token.rs:529 and tests/all/batch_is_authorized_with_token.rs:627 pin `/entities/cedarJson` for the token siblings' not-a-list case. No case pins the JSON-but-not-an-entity-store payload for IsAuthorized/BatchIsAuthorized.

## Steps to Reproduce

1. CreatePolicyStore with {"validationSettings": {"mode": "OFF"}} and note the returned policyStoreId.
2. Call IsAuthorized with that policyStoreId, a complete triple (principal/action/resource) and `"entities": {"cedarJson": "{}"}` (valid JSON, not a Cedar entity store; `"[1, 2]"` behaves the same).
3. Observe HTTP 400 ValidationException whose fieldList[0].path is "/entities" — the union, not the arm the request carried.
4. Send the same `entities` member to IsAuthorizedWithToken (or BatchIsAuthorizedWithToken) and observe fieldList[0].path == "/entities/cedarJson" for the identical payload.
5. Compare with the crate's own pinned rows in tests/all/policy_validation.rs: an `entities.cedarJson` that is not JSON answers "/entities/cedarJson", and a `context.cedarJson` that is JSON but not a Cedar context answers "/context/cedarJson" with the comment that an evaluation-raised refusal "must still name the union ARM the client sent".
