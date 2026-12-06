Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: f00d16e8e471e07ac6d35ff544ac03f5d21434a7

# The preview resolves an organizationScope WITHOUT the included-OU rule-mode requirement its sibling write path enforces, so one and the same scope previews as valid (200) and is then refused 403 on create

_Filed: 2026-11-28T21:46:07Z_
_Operation: ListAutomationRulePreview | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `f00d16e8e471e07ac6d35ff544ac03f5d21434a7`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

This crate holds an `organizationConfiguration` / `organizationScope` to four members under one set of rules, and says so in two places: `previewed_actions` documents that "a preview is what the rule would act on, and a rule is only ever stored for accounts the caller may automate in ([`may_scope_rule_to`])", and the cross-service suite that drives both paths states the rule as applying to both — "An organization rule's `organizationConfiguration`, and the `organizationScope` of its preview, are resolved through the same four members: an included OU or organization root must have an effective organization rule mode of `AnyAllowed` …".

But only the WRITE path implements the OU clause. `may_scope_rule_to` requires every id in `organizationalUnitIds` to have an effective organization rule mode of `AnyAllowed` (`effective_rule_mode_for_node`), which for an OU or root that carries no configuration, and has no configured ancestor, resolves to `NoneAllowed`/`Default` — so `CreateAutomationRule` (and `UpdateAutomationRule`) answer 403 `AccessDeniedException` for such a scope. The two preview handlers run `preview_selection_violation` (which judges only `recommendedActionTypes`, the rule-type/`organizationScope` pairing and `criteria`) and then `previewed_actions` (which narrows only by `retrievable_actions`' per-ACCOUNT `may_initiate_in` and by `AccountScope::covers`). Neither asks what mode the INCLUDED OU is in, because an OU has no association and so is invisible to the per-account standing check — exactly the gap `may_scope_rule_to`'s own doc says the OU clause exists to fill.

The consequence at the API surface: `ListAutomationRulePreview` / `ListAutomationRulePreviewSummaries` answer 200 for a scope naming an OU that is not `AnyAllowed` — an authoritative-looking page that says the configuration resolved — and the `CreateAutomationRule` carrying that identical configuration is then refused 403. That inverts the preview-then-create workflow the operation exists for. The divergence also means the per-account half of the stated invariant only holds vacuously today: were a member account ever placed under such an OU, the preview would report its inventory for a scope no rule may carry, because `AccountScope::covers` admits an account under an included OU and `may_initiate_in` answers from the ACCOUNT's own effective mode, never the OU's.

The predicate the preview path is missing already exists and is already called from the write path: `effective_rule_mode_for_node`.

## Evidence

The modelled rule the write path cites verbatim — `smithy_query(query="shape",shape="OrganizationConfiguration")`:

> "Each included OU or organization root must have an effective organization rule mode of `AnyAllowed`. Exclusions take precedence over inclusions. … The rule doesn't apply to the management account when the account is reached through an OU or the organization root."

The WRITE path implements it — `services/service-com-amazonaws-computeoptimizerautomation-computeoptimizerautomationservice/src/state.rs:3759-3766` (doc) and `:3787-3800` (code):
```
/// An INCLUDED OU or organization root carries its own documented
/// requirement, which the same standing cannot express because an OU has no
/// association: "Each included OU or organization root must have an
/// effective organization rule mode of `AnyAllowed`"
```
```
        let scope = rule_account_scope(configuration);
        scope
            .account_ids
            .iter()
            .flatten()
            .all(|account_id| self.may_initiate_in(hierarchy, account_id))
            && scope
                .organizational_unit_ids
                .iter()
                .flatten()
                .all(|node_id| {
                    self.effective_rule_mode_for_node(hierarchy, node_id).mode
                        == ORGANIZATION_RULE_MODE_ANY_ALLOWED
                })
```

The PREVIEW path has no counterpart. `src/state.rs:1788-1803` — the whole preview validation, three clauses, none about an included OU:
```
pub fn preview_selection_violation(
    rule_type: &str,
    organization_scope: Option<&OrganizationScope>,
    recommended_action_types: &[String],
    criteria: Option<&Criteria>,
) -> Option<String> {
    if let Some(report) = recommended_action_types_violation(recommended_action_types) {
        return Some(report);
    }
    if rule_type != "OrganizationRule" && organization_scope.is_some() {
        return Some(constraint_report(
            "organizationScope",
            "Member is valid only for the OrganizationRule rule type",
        ));
    }
    criteria.and_then(criteria_violation)
}
```
`src/state.rs:1752-1766` — the whole preview selection, narrowed per ACCOUNT only:
```
    state
        .retrievable_actions(hierarchy)
        .filter(move |action| {
            action
                .account_id
                .as_deref()
                .is_some_and(|account_id| scope.covers(hierarchy, account_id))
        })
        .filter(move |action| { … recommended_action_types.contains(action_type) })
        .filter(move |action| action_matches_criteria(action, criteria))
```

…yet the SAME function's doc claims the two agree — `src/state.rs:1739-1744`:
```
/// The scope a request NAMES is narrowed by the accounts the caller actually
/// reaches: a preview is what the rule would act on, and a rule is only ever
/// stored for accounts the caller may automate in
/// ([`…State::may_scope_rule_to`]),
/// so a scope naming an account whose association has gone previews nothing of
/// that account.
```

Why an OU with no configuration is `NoneAllowed`, i.e. why the create is refused — `src/state/organization_enrollment.rs:570-586`:
```
        if let Some(stored) = self.organization_enrollment_configuration(node_id) { … Applied … }
        self.inherited_rule_mode(hierarchy, node_id)
            .unwrap_or_else(default_rule_mode)
```
and `:751-759`: `default_rule_mode()` = `ORGANIZATION_RULE_MODE_NONE_ALLOWED` / `RULE_MODE_SOURCE_DEFAULT`.

Test coverage — the crate's own cross-service suite states the rule for BOTH paths but exercises the OU clause only on the create. `core/router/tests/all/compute_optimizer_organization_enrollment_hierarchy.rs:829-832`:
```
/// An organization rule's `organizationConfiguration`, and the `organizationScope` of its
/// preview, are resolved through the same four members: an included OU or organization root
/// must have an effective organization rule mode of `AnyAllowed`, exclusions take precedence
/// over inclusions, and the management account is not reached through an OU or the root.
```
`:860-869` asserts the create's 403 for `organizationalUnitIds: [unit]` BEFORE any configuration is put on `unit`; `:882` then says "The preview reads the same four members." — but every preview row at `:896-921` names either no scope, `accountIds`, or the ROOT/exclusions, and `unit` has already been given an `AnyAllowed` configuration at `:873`. No row previews an OU that is not `AnyAllowed`. A repo-wide grep shows `organizationalUnitIds` appears in this service's own `tests/` tree only inside comments (`tests/all/cross_operation_page_tokens.rs:172`, `tests/all/recommended_action_summaries.rs:932`), so nothing pins the preview's current answer for an OU-scoped selection.

## Steps to Reproduce

1. Mount this service beside the Organizations control plane (as core/router/tests/all/compute_optimizer_organization_enrollment_hierarchy.rs does) and call organizations:CreateOrganization, then organizations:ListRoots to read the root id.
2. organizations:CreateOrganizationalUnit {"ParentId":"<root>","Name":"Workloads"} and keep the returned OU id (ou-xxxx-xxxxxxxx). Put NO organization enrollment configuration on it, so its effective organization rule mode is NoneAllowed from Default.
3. UpdateEnrollmentConfiguration {"status":"Active"} so the caller's enrollment gate is open and its resources have been analysed.
4. CreateAutomationRule {"name":"ou-rule","ruleType":"OrganizationRule","recommendedActionTypes":["UpgradeEbsVolumeType"],"schedule":{"scheduleExpression":"30 12 * * ? *","executionWindowInMinutes":60},"status":"Active","organizationConfiguration":{"organizationalUnitIds":["<ou>"]}} — answered 403 AccessDeniedException, because may_scope_rule_to requires the included OU to be AnyAllowed.
5. ListAutomationRulePreview {"ruleType":"OrganizationRule","recommendedActionTypes":["UpgradeEbsVolumeType"],"organizationScope":{"organizationalUnitIds":["<ou>"]}} — answered HTTP 200 with previewResults and no nextToken, i.e. the scope the previous step refused outright is reported as a resolved selection. Same for ListAutomationRulePreviewSummaries, which answers 200 with its aggregate row.
6. Compare with the account-scoped case, where the two paths DO agree: ListAutomationRulePreview with organizationScope {"accountIds":["<an unassociated member>"]} previews nothing and CreateAutomationRule with the same accountIds is refused 403 (tests/all/disassociated_member_retrieval.rs:336-388 pins exactly that agreement for accountIds).
