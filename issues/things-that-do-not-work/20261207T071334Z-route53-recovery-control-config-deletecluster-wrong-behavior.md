Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: e56a1a699b4ce562f7a6524b7be9669669f7b12d

# DeleteCluster removes the default control panel without the safety-rule dependent check, orphaning its safety rules

_Filed: 2026-12-07T07:13:34Z_
_Operation: DeleteCluster | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `e56a1a699b4ce562f7a6524b7be9669669f7b12d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`DeleteCluster` refuses while the cluster still owns non-default control panels or routing controls, then unconditionally removes the cluster's DEFAULT control panel. It never asks whether that default panel still holds safety rules, which is the dependent check its sibling `DeleteControlPanel` applies before removing a panel, and it never removes those rules either.

So a safety rule scoped to a cluster's default control panel survives the deletion of both the panel and the cluster. The stored `SafetyRuleRecord.control_panel_arn` then points at an ARN no control panel is stored under: `ListSafetyRules` on that panel answers 404 while `DescribeSafetyRule` on the rule still answers 200, and the rule occupies a slot of `MAX_SAFETY_RULES` forever unless the caller happens to still hold its ARN.

The path is reachable because `NewAssertionRule$AssertedControls` (and the gating rule's two lists) carry no list-length constraint, so a rule may name zero routing controls — and `CreateSafetyRule`'s referenced-control loop then iterates nothing, so no routing control has to exist in the cluster. With zero routing controls and zero non-default panels, `DeleteCluster` succeeds.

## Evidence

The sibling delete applies the check — `src/ops/delete_control_panel.rs:217-229`:
```
        // The safety rules scoped to the panel are dependents of it too, so the same rule
        // holds for them.
        if guard.safety_rule_count(&input.control_panel_arn) > 0 {
            return Err(DeleteControlPanelErrorModeled::ValidationException(
                ValidationException {
                    message: crate::state::cannot_delete_message(
                        crate::state::CONTROL_PANEL_RESOURCE,
                        crate::state::SAFETY_RULE_DEPENDENTS,
```

`DeleteCluster` skips it and removes the panel anyway — `src/ops/delete_cluster.rs:189-193`:
```
        // A parent is only removable once its children are gone. The default control
        // panel is part of the cluster, so it does not count as a child here. The
        // refusal is of the REQUEST — deleting this cluster is not something the service
        // will do while it owns children
```
and `src/ops/delete_cluster.rs:228-234`:
```
        guard.control_panels.remove(&default_panel_arn);
        guard.clusters.remove(&input.cluster_arn);
        // A resource policy does not outlive the cluster it was attached to.
        guard.detach_resource_policy(&input.cluster_arn);
        // Both resources are gone, so the tokens that created them are released too.
        guard.forget_tokens_for(&default_panel_arn);
        guard.forget_tokens_for(&input.cluster_arn);
```
Nothing touches `guard.safety_rules`, and `guard.safety_rule_count` is never called here.

The handler's own header claims otherwise — `src/ops/delete_cluster.rs:4-8`:
```
//! Implemented: removes the cluster, together with the default control panel created
//! with it, from [`crate::state`] once nothing else is left under it, so a following
//! `DescribeCluster` answers 404
```

Reachability: `smithy_query(query="shape",shape="NewAssertionRule")` gives `"AssertedControls": {"target": "__listOf__stringMin1Max256PatternAZaZ09", ... "required": true, "type": "list"}` with no length constraint, and `src/ops/create_safety_rule.rs:288-299` only validates the controls a rule DOES name:
```
        for referenced in controls.referenced() {
            if guard
                .routing_controls
                .get(referenced)
                .is_none_or(|control| control.control_panel_arn != panel_arn)
```

The orphan is observable: `src/ops/list_safety_rules.rs:183-193` answers `ResourceNotFoundException` once the panel is gone, while `src/ops/describe_safety_rule.rs:167` still resolves the rule out of `guard.safety_rules`.

Test coverage: `tests/all/recovery_control_lifecycle.rs:1030` (`a_parent_with_children_cannot_be_deleted`) exercises cluster/panel/routing-control teardown only — it creates no safety rule, and no test in `tests/all/safety_rules.rs` deletes a cluster.

## Steps to Reproduce

1. `POST /cluster` with `{"ClusterName":"orphan"}` -> note `ClusterArn`; the response's default control panel ARN is reachable via `GET /controlpanels?ClusterArn=<cluster>` (the entry with `DefaultControlPanel: true`).
2. `POST /safetyrule` with `{"AssertionRule":{"ControlPanelArn":"<default panel arn>","Name":"orphan-rule","AssertedControls":[],"RuleConfig":{"Inverted":false,"Threshold":1,"Type":"ATLEAST"},"WaitPeriodMs":5000}}` -> 200, note `SafetyRuleArn`.
3. `DELETE /cluster/<cluster arn>` -> observe 200 (expected: refused the way `DeleteControlPanel` refuses a panel that still holds safety rules, or the rules removed with the panel).
4. `GET /controlpanel/<default panel arn>` -> 404, and `GET /controlpanel/<default panel arn>/safetyrules` -> 404.
5. `GET /safetyrule/<safety rule arn>` -> still 200, reporting a rule whose `ControlPanelArn` names a control panel that no longer exists.
