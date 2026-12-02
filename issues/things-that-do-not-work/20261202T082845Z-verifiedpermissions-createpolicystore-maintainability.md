Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: 72fc328ae990affa33e348b2a63860b8dc00dcbf

# The @idempotencyToken replay branch (compare parameters, conflict naming the recorded resource, else answer with it) is written out four times, once per create handler

_Filed: 2026-12-02T08:28:44Z_
_Operation: CreatePolicyStore | Class: maintainability_

> _Note: this issue was identified against the code base at commit `72fc328ae990affa33e348b2a63860b8dc00dcbf`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

This crate single-homes the two halves of idempotency that are not a branch — the canonical parameter rendering (`crate::state::idempotency_parameters`) and the ledger (`idempotency_replay` / `record_idempotency`, which also materialises the documented eight-hour expiry in one place). The DECISION built on top of them is not single-homed: the identical four-step branch — read the ledger under this operation's name, compare the rendered parameters, answer `ConflictException` built from `crate::ops::conflict([crate::ops::resource_conflict(&record.resource_id, <this resource type>)])` when they differ, otherwise look the recorded resource up in state and answer with it (falling through to a fresh create when the record is stale) — is typed out once in each of the four `@idempotencyToken` creates: `CreatePolicyStore`, `CreatePolicy`, `CreatePolicyTemplate` and `CreateIdentitySource`.

Four copies of one rule is how this very rule has already drifted here once: `CreateIdentitySource` was found rendering its fingerprint without the escaping its siblings used, and the same operation was found judging the request's payload before the replay while the other three settled the replay first. Both were per-copy divergences of a rule the crate means to hold once, and both are repairable only by editing every copy. The crate has already single-homed four rules of exactly this shape for exactly this reason (the pagination rule across the four list handlers, the STRICT-store-has-no-schema refusal across the four Cedar writers, the identity-source configuration translation across its two writers, and the token-authorization rule across its two operations).

The fix is a shared decision site the four handlers lift into their own modelled error enums — the same split the crate already uses for `crate::ops::RefusedToken`, `crate::ops::InvalidInput` and `crate::state::cedar::Refusal`, each of which describes an outcome once and lets each operation name its own error variant. Every response stays byte-identical and no existing test changes.

## Evidence

Copy 1 — `src/ops/create_policy_store.rs:182-207`:

        let parameters = canonical_parameters(&input);
        if let Some(token) = input.client_token.as_deref() {
            if let Some(record) = state.idempotency_replay("CreatePolicyStore", token) {
                if record.parameters != parameters {
                    return Err(CreatePolicyStoreErrorModeled::ConflictException(
                        crate::ops::conflict([crate::ops::resource_conflict(
                            &record.resource_id,
                            crate::state::RESOURCE_TYPE_POLICY_STORE,
                        )]),
                    )
                    .into());
                }
                if let Some(store) = state.policy_stores.get(&record.resource_id) {
                    return Ok(CreatePolicyStoreOutput { ... });
                }
            }
        }

Copy 2 — `src/ops/create_policy.rs:285-306`:

        if let Some(token) = input.client_token.as_deref() {
            if let Some(record) = state.idempotency_replay("CreatePolicy", token) {
                if record.parameters != parameters {
                    return Err(CreatePolicyErrorModeled::ConflictException(
                        crate::ops::conflict([crate::ops::resource_conflict(
                            &record.resource_id,
                            crate::state::RESOURCE_TYPE_POLICY,
                        )]),
                    )
                    .into());
                }
                if let Some(policy) = state
                    .policy_stores
                    .get(&store_id)
                    .and_then(|store| store.policies.get(&record.resource_id))
                {
                    return Ok(output_for(policy));
                }
            }
        }

Copy 3 — `src/ops/create_policy_template.rs:226-247`, the same branch with `"CreatePolicyTemplate"` and `RESOURCE_TYPE_POLICY_TEMPLATE`:

        if let Some(token) = input.client_token.as_deref() {
            if let Some(record) = state.idempotency_replay("CreatePolicyTemplate", token) {
                if record.parameters != parameters {
                    return Err(CreatePolicyTemplateErrorModeled::ConflictException(
                        crate::ops::conflict([crate::ops::resource_conflict(
                            &record.resource_id,
                            crate::state::RESOURCE_TYPE_POLICY_TEMPLATE,
                        )]),
                    )
                    .into());
                }

Copy 4 — `src/ops/create_identity_source.rs:261-289`, the same branch with `"CreateIdentitySource"` and `RESOURCE_TYPE_IDENTITY_SOURCE`:

        if let Some(token) = input.client_token.as_deref() {
            if let Some(record) = state.idempotency_replay("CreateIdentitySource", token) {
                if record.parameters != parameters {
                    return Err(CreateIdentitySourceErrorModeled::ConflictException(
                        crate::ops::conflict([crate::ops::resource_conflict(
                            &record.resource_id,
                            crate::state::RESOURCE_TYPE_IDENTITY_SOURCE,
                        )]),
                    )
                    .into());
                }

That the crate means this rule to be held once is stated where its ledger lives — `src/state.rs:1171-1180`:

    /// The resource an unexpired `clientToken` already created for `operation`,
    /// plus the parameters it was created with.
    pub fn idempotency_replay(
    ...
        // Materialise the expiry the clock already made due before answering, so
        // a token past its documented eight hours is not reported as a replay.

and where its rendering lives — `src/ops/create_policy_store.rs:93-98`:

    /// A canonical rendering of the parameters one `clientToken` was first used with.
    /// A replay carrying the same token must carry the same parameters, or the model
    /// documents a `ConflictException`. Built with
    /// [`crate::state::idempotency_parameters`], the one canonical rendering every
    /// create in this crate uses, ...

Test coverage that must stay unchanged: `tests/all/idempotency_parameter_escaping.rs:422 two_different_requests_under_one_client_token_conflict_in_every_create`, `:739 a_client_token_replay_outranks_a_refusal_of_the_requests_own_payload`, `:885 an_identity_source_replay_answers_with_the_first_call_even_once_its_pool_is_gone`, `tests/all/policy_store_authorization.rs:587 a_client_token_replay_returns_the_first_store_and_conflicts_on_new_parameters`, `tests/all/policy_templates.rs:384 a_client_token_replay_does_not_create_a_second_template`, `tests/all/identity_sources.rs:617 a_replayed_client_token_answers_with_the_identity_source_it_created`, `tests/all/template_linked_policies.rs:835 a_client_token_replay_does_not_create_a_second_linked_policy`, `tests/all/resource_names.rs:410` and `tests/all/policy_template_name_assignment.rs:196`.

## Steps to Reproduce

1. Read src/ops/create_policy_store.rs:182-207, src/ops/create_policy.rs:285-306, src/ops/create_policy_template.rs:226-247 and src/ops/create_identity_source.rs:261-289 side by side: the same four-step replay decision, differing only in the ledger key, the resource-type constant, the error enum and how the recorded resource is looked up.
2. Confirm the rule's other two halves already live in one place: crate::state::idempotency_parameters (rendering) and ComAmazonawsVerifiedpermissionsVerifiedpermissionsState::idempotency_replay / record_idempotency (ledger plus the eight-hour expiry) in src/state.rs:1171-1206.
3. Confirm the crate already uses the describe-once/lift-per-operation pattern for the same kind of shared outcome: crate::ops::RefusedToken (src/ops/mod.rs:1170-1182) and crate::state::cedar::Refusal, each lifted into every operation's own error enum.
4. Run the suites listed above before and after a refactor: every response and every assertion must be unchanged.
