Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: d091b0f5969cccf67826f6db1a5b03f280677aa8

# An update that names an absent rule AND an organization scope is refused 403 AccessDenied instead of the 404 naming the ARN that every other rule mutation answers

_Filed: 2026-11-29T20:21:56Z_
_Operation: UpdateAutomationRule | Class: error-response_

> _Note: this issue was identified against the code base at commit `d091b0f5969cccf67826f6db1a5b03f280677aa8`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`UpdateAutomationRule` runs its merged-scope authorization gate BEFORE it resolves the rule the `ruleArn` names, and the gate reads the store itself (`guard.rules.get(&input.rule_arn)`) while tolerating the lookup returning nothing. So for an ARN no rule has, the handler judges a "merged rule" that does not exist and can answer 403 `AccessDeniedException` for a rule that is simply not there.

Two consequences, both inside this crate:

1. The same operation answers the same absent ARN two different ways depending on which members the body carries. A body carrying `description` reaches the lookup and is refused 404 `ResourceNotFoundException` with "Rule with ARN <arn> does not exist" — which this crate's own suite asserts as the rule for EVERY mutation of a rule and every form the ARN can take. A body carrying `ruleType: OrganizationRule` plus an `organizationConfiguration` whose `accountIds` name an account the caller may not automate in never reaches that lookup: it is refused 403 with the fixed access-denied sentence, so a caller updating a rule that was deleted under it is told it lacks permissions rather than that the rule is gone.

2. Which of the two it gets turns on a member that cannot apply to a rule that is not there. When the body carries only `organizationConfiguration` (no `ruleType`), `stored` is `None` and `scoped_rule_type` falls to `unwrap_or_default()` — the empty string — which `may_scope_rule_to` short-circuits as "not an organization rule, always allowed", so that request falls through to the 404. Adding `ruleType: OrganizationRule` to the very same request flips the answer to 403.

The gate's own comment states the premise the code does not hold: it says the values judged are "the ones this request writes, or the stored ones when it writes none" — there is no stored rule to merge with here, and no merge the refusal could be about. Resolving the rule before the merged-scope gate keeps every other property the surrounding comments claim (a 404 records no client token either, and applies no member and bumps no revision).

## Evidence

The gate, which reads the store and keeps going when the rule is absent — `src/ops/update_automation_rule.rs:292-315`:
```
        if input.organization_configuration.is_some()
            || input.rule_type.as_deref() == Some("OrganizationRule")
        {
            // The rule type and the configuration the merged rule would carry:
            // the ones this request writes, or the stored ones when it writes
            // none.
            let stored = guard.rules.get(&input.rule_arn);
            let scoped_rule_type = input
                .rule_type
                .clone()
                .or_else(|| stored.map(|rule| rule.rule_type.clone()))
                .unwrap_or_default();
            let scoped_configuration = input
                .organization_configuration
                .clone()
                .or_else(|| stored.and_then(|rule| rule.organization_configuration.clone()));
            if !guard.may_scope_rule_to(
                &hierarchy,
                &scoped_rule_type,
                scoped_configuration.as_ref(),
            ) {
                return Err(access_denied());
            }
        }
```

The rule lookup and its 404, reached only AFTER that gate (and after the token ledger) — `src/ops/update_automation_rule.rs:350-352`:
```
        let Some(rule) = guard.rules.get(&input.rule_arn) else {
            return Err(not_found(&input.rule_arn));
        };
```
…whose wording is the ARN-naming one this crate reserves for a MUTATION — `src/ops/update_automation_rule.rs:454-457`:
```
/// The 404 for an ARN no rule has. An update is a MUTATION of the rule the
/// request names, so the message NAMES that ARN
/// ([`crate::state::rule_not_found_message`]); the fixed sentence that names no
/// resource is the wording a read answers with.
```

The crate's own suite states that rule for every rule mutation, over a table rather than one request — `tests/all/not_found_wording.rs:5-14`:
```
//! One rule, asserted over a TABLE rather than one recorded request: an
//! operation that MUTATES an automation rule through the ARN it was sent reports
//! the absence by naming that ARN, while an operation that only REPORTS on the
//! same rule answers the service's fixed, resource-independent sentence.
//!
//! The mutations are the four operations whose ARN member targets the model's
//! `RuleArn` and which are not `@readonly`
//! (`smithy_query(query="operation",operation="UpdateAutomationRule,DeleteAutomationRule,TagResource,UntagResource")`);
```
`tests/all/not_found_wording.rs:119-123` — "A mutation of an absent rule names THAT ARN, for every mutation of the resource and every form the ARN can take — including the ARN of a rule that existed and was deleted." The suite only ever sends the `description` body for this operation (`tests/all/not_found_wording.rs:56-60`), so the gate path above is not covered by it and no test pins the 403.

Why the empty rule type makes the gate a no-op, so the same absent rule is refused two ways — `src/state.rs:3845-3853`:
```
    pub fn may_scope_rule_to(
        &self,
        hierarchy: &OrganizationHierarchy,
        rule_type: &str,
        configuration: Option<&OrganizationConfiguration>,
    ) -> bool {
        if rule_type != "OrganizationRule" {
            return true;
        }
```

The sibling rule mutations all resolve the rule and answer the ARN-naming 404 before anything about the request's content is weighed against the store — `src/ops/delete_automation_rule.rs:220-227`, `src/ops/tag_resource.rs:263-265`, `src/ops/untag_resource.rs:260-262`:
```
        let Some(rule) = guard.rules.get(&input.rule_arn) else {
            return Err(DeleteAutomationRuleErrorModeled::ResourceNotFoundException(
                ResourceNotFoundException {
                    message: Some(crate::state::rule_not_found_message(&input.rule_arn)),
                },
            )
            .into());
        };
```

## Steps to Reproduce

1. UpdateEnrollmentConfiguration {"status":"Active"} so the service-wide enrollment gate is open.
2. UpdateAutomationRule {"ruleArn":"arn:aws:compute-optimizer::<emulator-account>:automation-rule/0123456789abcdef","ruleRevision":1,"description":"x"} — 404 ResourceNotFoundException, message "Rule with ARN arn:aws:compute-optimizer::<emulator-account>:automation-rule/0123456789abcdef does not exist" (the behaviour tests/all/not_found_wording.rs pins).
3. UpdateAutomationRule on the SAME absent ARN with {"ruleRevision":1,"ruleType":"OrganizationRule","organizationConfiguration":{"accountIds":["111111111111"]}} where 111111111111 was never associated — expected the same 404 naming the ARN; actual HTTP 403 AccessDeniedException with the fixed access-denied sentence, because the merged-scope gate ran on a rule that does not exist.
4. UpdateAutomationRule on the SAME absent ARN with {"ruleRevision":1,"organizationConfiguration":{"accountIds":["111111111111"]}} (no ruleType) — 404 again: `scoped_rule_type` falls to the empty string and may_scope_rule_to returns true, so one and the same absent rule is refused two different ways depending on a member that cannot apply to it.
5. Create a rule, delete it, then re-send an organization-rule update for its ARN (the retry a client makes after losing a race) — it reports a permissions failure instead of the rule's absence.
