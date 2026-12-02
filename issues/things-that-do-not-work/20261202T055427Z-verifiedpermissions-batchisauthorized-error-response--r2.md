Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: 670aca3827a9afdedcbe74ad4cb7e62cc3df292b

# The batch authorization handlers check the Cedar triple's members in a different order from their single-request siblings, so a request missing both action and resource names a different member

_Filed: 2026-12-02T05:54:27Z_
_Operation: BatchIsAuthorized | Class: error-response_

> _Note: this issue was identified against the code base at commit `670aca3827a9afdedcbe74ad4cb7e62cc3df292b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

All four authorization operations apply ONE rule — a decision is made for a COMPLETE Cedar triple, so a request member the call does not supply is refused as a bad request with `fieldList` naming the absent member. The crate declares that rule as a property of the Cedar request rather than of the operation reading it, and shares its reason sentence as a single constant for exactly that reason.

But the two forms apply the rule in INCOMPATIBLE orders:

* `IsAuthorized` and `IsAuthorizedWithToken` read `resource` BEFORE `action`;
* `BatchIsAuthorized` and `BatchIsAuthorizedWithToken` read `action` BEFORE `resource`.

Each check short-circuits with `?`, so for a call that supplies neither of the two the member reported in the modelled `ValidationException`'s `fieldList` depends on which form of the operation was called: `/resource` from the single-request pair and `/requests/<n>/action` from the batch pair. A client that pairs the two calls (the batch form of the same request it just made singly) is pointed at a different member for the identical defect, for a rule the crate states belongs to the request and not to the operation.

Corroborating the same drift: `batch_is_authorized.rs` is the only one of the four that does not use the shared `crate::ops::REQUIRED_FOR_EVALUATION` constant at all — it re-types the identical sentence as a literal, although that constant's own documentation says it is "Shared by every authorization operation". So neither the wording nor the order is actually held in one place for this operation.

## Evidence

The rule the crate states is the REQUEST's and not the operation's — `src/ops/mod.rs:1110-1114`:

    /// Shared by every authorization operation, because the rule belongs to the Cedar
    /// request and not to the operation reading it: a decision is made for a COMPLETE
    /// triple, and the member a token-based call takes from the token is the only one
    /// the request does not supply.
    pub const REQUIRED_FOR_EVALUATION: &str = "it is required to evaluate an authorization request";

Single-request order (principal, RESOURCE, action) — `src/ops/is_authorized.rs:197-208`:

        let required = |path: &str| {
            invalid(crate::ops::InvalidInput::new(
                path,
                crate::ops::REQUIRED_FOR_EVALUATION,
            ))
        };
        let principal = crate::state::cedar::request_entity(input.principal.as_ref())
            .ok_or_else(|| required(crate::ops::paths::PRINCIPAL))?;
        let resource = crate::state::cedar::request_entity(input.resource.as_ref())
            .ok_or_else(|| required(crate::ops::paths::RESOURCE))?;
        let action = crate::state::cedar::request_action(input.action.as_ref())
            .ok_or_else(|| required(crate::ops::paths::ACTION))?;

and the same order in `src/ops/is_authorized_with_token.rs:254-257`:

        let resource = crate::state::cedar::request_entity(input.resource.as_ref())
            .ok_or_else(|| required(crate::ops::paths::RESOURCE))?;
        let action = crate::state::cedar::request_action(input.action.as_ref())
            .ok_or_else(|| required(crate::ops::paths::ACTION))?;

Batch order (principal, ACTION, resource) — `src/ops/batch_is_authorized.rs:214-233`:

        let required = |index: usize, member: &str| {
            invalid(
                crate::ops::InvalidInput::new(
                    member,
                    "it is required to evaluate an authorization request",
                )
                .within_batch_request(index),
            )
        };
        ...
            triples.push(Triple {
                principal: crate::state::cedar::request_entity(item.principal.as_ref())
                    .ok_or_else(|| required(index, crate::ops::paths::PRINCIPAL))?,
                action: crate::state::cedar::request_action(item.action.as_ref())
                    .ok_or_else(|| required(index, crate::ops::paths::ACTION))?,
                resource: crate::state::cedar::request_entity(item.resource.as_ref())
                    .ok_or_else(|| required(index, crate::ops::paths::RESOURCE))?,
            });

and the same inverted order in `src/ops/batch_is_authorized_with_token.rs:274-279`:

            pairs.push(Pair {
                action: crate::state::cedar::request_action(item.action.as_ref())
                    .ok_or_else(|| required(index, crate::ops::paths::ACTION))?,
                resource: crate::state::cedar::request_entity(item.resource.as_ref())
                    .ok_or_else(|| required(index, crate::ops::paths::RESOURCE))?,
            });

Note that `batch_is_authorized.rs:218` spells the sentence as a literal instead of naming `crate::ops::REQUIRED_FOR_EVALUATION`, which the three other authorization handlers use (`is_authorized.rs:200`, `is_authorized_with_token.rs:251`, `batch_is_authorized_with_token.rs:267`) — so the constant's "Shared by every authorization operation" claim does not hold for this operation.

Test coverage: the existing suite pins only one-member-missing rows, never a request missing both, so nothing pins either order. `tests/all/batch_is_authorized_with_token.rs:551-573`:

        (
            "the only request carries no action",
            ...
            Expected::InvalidInput(vec!["/requests/0/action"]),
        ),
        (
            "the second request carries no resource",
            ...
            Expected::InvalidInput(vec!["/requests/1/resource"]),
        ),

## Steps to Reproduce

1. CreatePolicyStore(validationSettings={mode: OFF}) and note the policyStoreId.
2. Call IsAuthorized with {policyStoreId, principal: {entityType: "PhotoApp::User", entityId: "alice"}} and NO action and NO resource. Observe 400 ValidationException whose fieldList names `/resource` (is_authorized.rs checks resource before action).
3. Call BatchIsAuthorized with {policyStoreId, requests: [{principal: {entityType: "PhotoApp::User", entityId: "alice"}}]} — the same request, batched, still missing both action and resource. Observe 400 ValidationException whose fieldList names `/requests/0/action` instead (batch_is_authorized.rs checks action before resource).
4. Repeat the pair with IsAuthorizedWithToken (names `/resource`) and BatchIsAuthorizedWithToken (names `/requests/0/action`), each presenting a valid token and omitting both action and resource, to see the same divergence on the token side.
