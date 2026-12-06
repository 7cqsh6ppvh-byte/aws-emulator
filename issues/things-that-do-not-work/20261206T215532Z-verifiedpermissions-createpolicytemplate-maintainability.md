Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: 14e70552918174c6224c378c118e2339feb853bb

# The unique-name conflict rule is written out four times, once per named-resource writer

_Filed: 2026-12-06T21:55:31Z_
_Operation: CreatePolicyTemplate | Class: maintainability_

> _Note: this issue was identified against the code base at commit `14e70552918174c6224c378c118e2339feb853bb`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The rule "a policy/policy-template name is unique within its store among the resources that were ASSIGNED a name; a collision answers ConflictException naming the clashing resource, and it is decided BEFORE the store's capacity check" is branched independently in all four write handlers that take a `name` member: `CreatePolicy`, `UpdatePolicy`, `CreatePolicyTemplate` and `UpdatePolicyTemplate`.

Each of the four copies re-reads the member through `crate::state::assigned_name`, re-walks the store's own map with its own `find` closure comparing `name.as_deref() == Some(name)`, re-spells the "not me" exclusion on the two update copies (`p.policy_id != policy_id` / `other.policy_template_id != template_id`), and re-builds the same `crate::ops::conflict([crate::ops::resource_conflict(..)])` payload. The four copies also carry the SAME justifying comment about the ordering relative to the capacity check, which is what shows it is one rule and not four.

Because the rule lives four times, the copies can drift: whether an empty `name` collides, whether a resource is excluded from its own comparison, and whether the conflict is decided before or after the quota are each decided four times. This crate has already centralised three sibling rules of exactly this shape (the STRICT-store-no-schema branch, the `@idempotencyToken` replay branch and the pagination rule), so the precedent for one helper exists.

A fix is one helper parameterised by the map being searched, the id of the clashing record and the `ResourceType` constant — the only parts that vary — leaving every response byte-identical: all four already go through the single `crate::ops::conflict` / `crate::ops::resource_conflict` builders, so the message, the status and the `resources` list are already shared.

## Evidence

The same rule, four times.

Copy 1 — services/service-com-amazonaws-verifiedpermissions-verifiedpermissions/src/ops/create_policy.rs:415-429:
```
        if let Some(name) = crate::state::assigned_name(input.name.as_deref()) {
            if let Some(clash) = store
                .policies
                .values()
                .find(|p| p.name.as_deref() == Some(name))
            {
                return Err(CreatePolicyErrorModeled::ConflictException(
                    crate::ops::conflict([crate::ops::resource_conflict(
                        &clash.policy_id,
                        crate::state::RESOURCE_TYPE_POLICY,
                    )]),
                )
                .into());
            }
        }
```

Copy 2 — services/service-com-amazonaws-verifiedpermissions-verifiedpermissions/src/ops/update_policy.rs:358-372:
```
        if let Some(name) = crate::state::assigned_name(input.name.as_deref()) {
            if let Some(clash) = store
                .policies
                .values()
                .find(|p| p.name.as_deref() == Some(name) && p.policy_id != policy_id)
            {
                return Err(UpdatePolicyErrorModeled::ConflictException(crate::ops::conflict(
                    [crate::ops::resource_conflict(
                        &clash.policy_id,
                        crate::state::RESOURCE_TYPE_POLICY,
                    )],
                ))
                .into());
            }
        }
```

Copy 3 — services/service-com-amazonaws-verifiedpermissions-verifiedpermissions/src/ops/create_policy_template.rs:287-301:
```
        if let Some(name) = crate::state::assigned_name(input.name.as_deref()) {
            if let Some(clash) = store
                .policy_templates
                .values()
                .find(|template| template.name.as_deref() == Some(name))
            {
                return Err(CreatePolicyTemplateErrorModeled::ConflictException(
                    crate::ops::conflict([crate::ops::resource_conflict(
                        &clash.policy_template_id,
                        crate::state::RESOURCE_TYPE_POLICY_TEMPLATE,
                    )]),
                )
                .into());
            }
        }
```

Copy 4 — services/service-com-amazonaws-verifiedpermissions-verifiedpermissions/src/ops/update_policy_template.rs:286-298:
```
        if let Some(name) = crate::state::assigned_name(input.name.as_deref()) {
            if let Some(clash) = store.policy_templates.values().find(|other| {
                other.name.as_deref() == Some(name) && other.policy_template_id != template_id
            }) {
                return Err(UpdatePolicyTemplateErrorModeled::ConflictException(
                    crate::ops::conflict([crate::ops::resource_conflict(
                        &clash.policy_template_id,
                        crate::state::RESOURCE_TYPE_POLICY_TEMPLATE,
                    )]),
                )
                .into());
            }
        }
```

That the four are ONE rule is stated by the crate itself — the same sentence appears above three of the copies:

- create_policy.rs:410-414: "Decided BEFORE the store's capacity below, as it is in every writer of this service that takes a unique name: the name a request asks for is already taken whatever room the store has left, so the caller is told the name is taken rather than being told the store is full and left to discover the collision after making room."
- update_policy.rs:379-383: same sentence, verbatim.
- update_policy_template.rs:281-285: same sentence, verbatim.

The sibling rules of exactly this shape were already centralised in this crate, so the pattern is accepted: src/ops/mod.rs:1069 `pub fn token_replay(...)` ("The `@idempotencyToken` replay DECISION every create in this crate reaches ... It is decided HERE once, and each create lifts the outcome into its own modelled error enum") and src/ops/mod.rs:320 `pub fn page_entries(...)` ("both go through ONE implementation and no two list operations can page differently").

Existing tests that pin all four responses (they must stay unchanged):
- tests/all/name_conflict_precedes_capacity.rs:429 `a_create_reports_the_taken_name_before_the_store_runs_out_of_room`
- tests/all/name_conflict_precedes_capacity.rs:526 `an_update_reports_the_taken_name_before_the_store_runs_out_of_room`
- tests/all/policy_templates.rs:294 `a_duplicate_template_name_conflicts`
- tests/all/error_messages.rs:777 `every_conflict_path_answers_the_same_constant_message`
- tests/all/resource_names.rs:174/246 (`creating_a_policy_assigns_a_name_only_when_the_member_carries_one`, `creating_a_policy_template_assigns_a_name_only_when_the_member_carries_one`) and tests/all/policy_update.rs:263 `an_update_follows_the_documented_rules_for_name_and_description`, which pin that an empty `name` assigns none and so collides with nothing.

## Steps to Reproduce

1. Open services/service-com-amazonaws-verifiedpermissions-verifiedpermissions/src/ops/create_policy.rs:415, src/ops/update_policy.rs:358, src/ops/create_policy_template.rs:287 and src/ops/update_policy_template.rs:286.
2. Observe the same `assigned_name` reading, the same `values().find(|..| name.as_deref() == Some(name))` walk and the same `conflict([resource_conflict(..)])` payload spelled out four times, with the ordering-vs-capacity justification repeated verbatim in three of them.
3. Change the rule in one copy — for example drop the self-exclusion in update_policy.rs:362, or move the check after the quota — and note the other three keep the old behaviour, so the service answers two different rules for the same documented ConflictException.
4. Contrast with src/ops/mod.rs:1069 (`token_replay`) and src/ops/mod.rs:320 (`page_entries`), where the same kind of per-handler rule is already stated once and lifted into each operation's own error enum.
