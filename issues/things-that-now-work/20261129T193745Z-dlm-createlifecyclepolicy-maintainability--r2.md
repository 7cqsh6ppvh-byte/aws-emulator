Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: 8352cb6fb16c3b3336a743cbd3e6dd56632eb4a2

# The `[Default policies only]` configuration-to-record mapping is implemented twice: inline in the create and as `replace_default_policy_configuration`

_Filed: 2026-11-29T19:37:44Z_
_Operation: CreateLifecyclePolicy | Class: maintainability_

> _Note: this issue was identified against the code base at commit `8352cb6fb16c3b3336a743cbd3e6dd56632eb4a2`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`DefaultPolicyConfiguration` is documented as the ONE form in which a record keeps a default policy's `[Default policies only]` configuration, and `LifecyclePolicyRecord::replace_default_policy_configuration` is the method that applies such a configuration onto a record. `UpdateLifecyclePolicy` calls that method. `CreateLifecyclePolicy` does NOT: it re-implements the same member-for-member application inline in its record literal, down to the identical `cross_region_copy_targets.unwrap_or_default()` normalisation.

So the rule "which members of a `DefaultPolicyConfiguration` land on which fields of the record, and how the destination list is normalised" exists in two copies that can drift: a member added to (or removed from) `DefaultPolicyConfiguration` — every one of these members is declared on BOTH request shapes and on `PolicyDetails`, so the set grows whenever the model does — has to be wired into both places, and wiring only one leaves the create or the update silently dropping it (the create path would store `None` for it, the update path would never reset it). The crate has already had the sibling of exactly this defect fixed once ("The request-body half of the [Default policies only] parameter list is implemented twice", 20261025T162943Z-dlm-updatelifecyclepolicy-maintainability).

The collapse is mechanical — build the record with those six fields at their defaults, then call `record.replace_default_policy_configuration(configuration)` and assign `default_policy_type` (the one member the update deliberately does not reset) separately — and leaves every response byte-identical and every existing assertion unchanged.

## Evidence

Copy 1 — the create applies the configuration inline, `services/service-com-amazonaws-dlm-dlm-20180112/src/ops/create_lifecycle_policy.rs:505-511`:
```
            default_policy_type: configuration.resource_type,
            create_interval: configuration.create_interval,
            retain_interval: configuration.retain_interval,
            copy_tags: configuration.copy_tags,
            extend_deletion: configuration.extend_deletion,
            cross_region_copy_targets: configuration.cross_region_copy_targets.unwrap_or_default(),
            exclusions: configuration.exclusions,
```

Copy 2 — the same mapping as a method, `services/service-com-amazonaws-dlm-dlm-20180112/src/state.rs:842-852`:
```
    pub fn replace_default_policy_configuration(
        &mut self,
        configuration: DefaultPolicyConfiguration,
    ) {
        self.create_interval = configuration.create_interval;
        self.retain_interval = configuration.retain_interval;
        self.copy_tags = configuration.copy_tags;
        self.extend_deletion = configuration.extend_deletion;
        self.cross_region_copy_targets = configuration.cross_region_copy_targets.unwrap_or_default();
        self.exclusions = configuration.exclusions;
    }
```

The other caller, which uses the method rather than a second copy — `services/service-com-amazonaws-dlm-dlm-20180112/src/ops/update_lifecycle_policy.rs:432-435`: "let configuration = crate::state::DefaultPolicyConfiguration::taken_from_policy_details(&mut details); policy.replace_default_policy_configuration(configuration);"

The single-place intent the crate states for this very structure — `services/service-com-amazonaws-dlm-dlm-20180112/src/state.rs:622-631`: "A DEFAULT policy's `[Default policies only]` configuration, in the ONE form [`LifecyclePolicyRecord`] keeps it in. ... Two stored copies of one member would need a precedence between them, and any fixed precedence makes a write to the losing place unobservable, so the write paths resolve the two into this ONE value and the read reports it."

Test coverage that must stay unchanged: `tests/all/default_policy_configuration_one_place_each.rs` (the create path, all six parameters split across the body and `PolicyDetails`, read back), `tests/all/default_policy_configuration_precedence.rs`, `tests/all/default_policy_only_body_parameter_set.rs`, `tests/all/update_replacement_policy_kind.rs` and `tests/all/lifecycle_policy_crud.rs` (the update path through `replace_default_policy_configuration`).

## Steps to Reproduce

1. Read services/service-com-amazonaws-dlm-dlm-20180112/src/ops/create_lifecycle_policy.rs:474-513 — the handler builds a `DefaultPolicyConfiguration` and then applies it onto the new `LifecyclePolicyRecord` field by field inside the struct literal
2. Read services/service-com-amazonaws-dlm-dlm-20180112/src/state.rs:842-852 — `replace_default_policy_configuration` applies the same structure onto a record with the same assignments and the same `unwrap_or_default()` on `cross_region_copy_targets`
3. Read services/service-com-amazonaws-dlm-dlm-20180112/src/ops/update_lifecycle_policy.rs:432-435 — the update uses the method, so only the create keeps a second copy of the mapping
4. Add a field to `DefaultPolicyConfiguration` (as the model's `[Default policies only]` set has grown before) and observe that wiring only `replace_default_policy_configuration` leaves `CreateLifecyclePolicy` storing nothing for it, while wiring only the create leaves `UpdateLifecyclePolicy` never resetting it
5. Collapse the create onto the method and run tests/all/default_policy_configuration_one_place_each.rs, tests/all/default_policy_configuration_precedence.rs, tests/all/default_policy_only_body_parameter_set.rs, tests/all/update_replacement_policy_kind.rs and tests/all/lifecycle_policy_crud.rs: all must pass unchanged
