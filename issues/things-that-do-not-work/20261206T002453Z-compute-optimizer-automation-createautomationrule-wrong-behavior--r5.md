Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 658395eecde1182c35aa1cc5f2a6ee7e05ae474c

# CreateAutomationRule judges the rule-scope standing AHEAD of the client-token ledger, so the idempotent retry of a served create is answered 403 instead of replaying the rule it minted

_Filed: 2026-12-06T00:24:53Z_
_Operation: CreateAutomationRule | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `658395eecde1182c35aa1cc5f2a6ee7e05ae474c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

CreateAutomationRule runs the `may_scope_rule_to` standing gate BEFORE `classify_token`, while every other tokened write/initiation path in this crate (UpdateAutomationRule, StartAutomationEvent, RollbackAutomationEvent) runs its standing gate AFTER `classify_token`, precisely so an idempotent retry is served from the store rather than re-judged.

The consequence is that CreateAutomationRule's own `TokenOutcome::Replay` arm — whose stated purpose is to "answer with the rule the first call minted, recomputed from the store, instead of minting a second" — is unreachable once the scope the first call was served for stops being reachable. A retry carrying the SAME clientToken and the SAME body as a create that already succeeded is answered 403 AccessDeniedException, although the rule exists and the caller is only retrying a request the service already served. The sibling UpdateAutomationRule answers the analogous retry with the rule as it stands.

The only reason the handler states for the earlier placement is that "a refused create neither consumes its client token" — but the crate itself states that this holds for a check placed AFTER the ledger too, because only `record_token` writes the ledger: UpdateAutomationRule's standing gate comments "a refused update neither consumes its client token (only a served one records it)", and the crate has a test that pins exactly that property for a refusal raised after `classify_token`.

So the create's placement buys nothing its siblings do not already get, and costs the replay.

## Evidence

Standing gate placed ahead of the ledger, with its stated reason — services/service-com-amazonaws-computeoptimizerautomation-computeoptimizerautomationservice/src/ops/create_automation_rule.rs:299-309:
```
299        // Judged AHEAD of the token ledger and of the store, so a refused
300        // create neither consumes its client token nor mints a rule.
301        if !guard.may_scope_rule_to(
302            &hierarchy,
303            &input.rule_type,
304            input.organization_configuration.as_ref(),
305        ) {
306            return Err(access_denied());
307        }
308
309        match guard.classify_token(client_token, Self::NAME, &request_fingerprint) {
```
The replay arm the ordering makes unreachable — create_automation_rule.rs:311-320:
```
311            // A retry of the same create: answer with the rule the first call
312            // minted, recomputed from the store, instead of minting a second.
313            crate::state::TokenOutcome::Replay(record) => {
...
320                    return Ok(output_for(rule));
```
The sibling write path, ledger FIRST (replay served), standing gate after — src/ops/update_automation_rule.rs:271-281:
```
271        match guard.classify_token(client_token, Self::NAME, &request_fingerprint) {
...
276            crate::state::TokenOutcome::Replay(_) => {
277                return match guard.rules.get(&input.rule_arn) {
278                    Some(rule) => Ok(output_for(rule)),
```
and update_automation_rule.rs:341-358, which states that a post-ledger refusal consumes no token anyway:
```
341        // Judged on the rule resolved above and BEFORE anything is written, so a
342        // refused update neither consumes its client token (only a served one
343        // records it), applies a member nor bumps the revision.
...
358            if !guard.may_scope_rule_to(&hierarchy, scoped_rule_type, scoped_configuration) {
```
The other two initiation paths order it the same way as the update: src/ops/start_automation_event.rs:215 `match guard.classify_token(client_token, Self::NAME, &request_fingerprint) {` then :284 `if !guard.may_initiate_in(&hierarchy, &account_id) {`; src/ops/rollback_automation_event.rs:222 `match guard.classify_token(client_token, Self::NAME, &request_fingerprint) {` then :294 `if !guard.may_initiate_in(&hierarchy, &account_id) {`.

`classify_token` is a pure read, so a refusal after it consumes nothing — src/state.rs:4138-4143:
```
4138    pub fn classify_token(
4139        &self,
4140        token: Option<&str>,
```
Test coverage that pins the post-ledger-refusal-consumes-no-token property for the update path, confirming the create's justification is not what the placement buys — tests/all/absent_rule_before_the_scope_gate.rs:408-413:
```
408 /// A refusal for an absent rule records no client token: the token the refused
409 /// request carried is still fresh, so a later, different update of a rule that
410 /// does exist is served under it rather than refused as a mismatch or answered
411 /// as a replay.
413 async fn an_absent_rule_refusal_records_no_client_token() {
```
No existing test pins the create's replay-after-a-lost-scope outcome: tests/all/organization_rule_scope_gate.rs:343 `a_refused_create_consumes_neither_the_client_token_nor_a_rule_id` only drives refusal -> associate -> serve, and tests/all/automation_rule_lifecycle.rs:1372 replays a create whose scope never changed. The sibling start path's token test, tests/all/disassociated_member_initiation.rs:118 `a_refused_start_consumes_no_client_token`, likewise only drives refusal -> re-associate -> serve -> replay.

## Steps to Reproduce

1. Opt the caller in with UpdateEnrollmentConfiguration {"status":"Active"}.
2. AssociateAccounts {"accountIds":["111122223333"]} so the member account may be scoped.
3. CreateAutomationRule with clientToken "t1", ruleType "OrganizationRule" and organizationConfiguration.accountIds ["111122223333"] — 200, a rule is minted; note its ruleArn.
4. DisassociateAccounts {"accountIds":["111122223333"]}.
5. Retry the IDENTICAL CreateAutomationRule request, same clientToken "t1": the handler answers 403 AccessDeniedException from create_automation_rule.rs:306 instead of entering the Replay arm at create_automation_rule.rs:313 and returning the already-minted rule.
6. GetAutomationRule on the ruleArn from step 3 still returns the rule, so the retry was refused for a create that had already succeeded.
7. For contrast, repeat with UpdateAutomationRule: serve an update that scopes the rule to "111122223333" under clientToken "t2", disassociate, then retry with "t2" — the replay arm at update_automation_rule.rs:276-281 answers 200 with the rule as it stands.
