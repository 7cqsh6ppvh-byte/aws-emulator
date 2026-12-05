Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: b6f66b1356c35e4af12fd1dc60587351b17e3fd3

# State the declared `@length` maximum clause once: `channel_role_arn_length_violation` re-implements `DeclaredLength::violation` and bypasses `as_bound`

_Filed: 2026-12-01T17:54:55Z_
_Operation: CreateSlackChannelConfiguration | Class: maintainability_

> _Note: this issue was identified against the code base at commit `b6f66b1356c35e4af12fd1dc60587351b17e3fd3`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`src/state.rs` holds the by-hand declared-`@length` rule twice. `DeclaredLength::violation` is the crate's one implementation of "turn a declared `@length` bound into the framework's violation clause": it takes the CHARACTER count of the value, compares it against the declared maximum, converts the bound through the saturating helper `as_bound`, and wraps the result in `declared_constraint_violation`. `channel_role_arn_length_violation`, reached from the same `channel_write_violations` pass that applies `DeclaredLength` to `teamId`/`channelId` (`SLACK_ID_LENGTH`) and `channelName` (`CHANNEL_NAME_LENGTH`), re-spells all three steps for `channelRoleArn`: its own `chars().count()` comparison, its own `ViolationKind::MaxLength(...)` construction, and its own inline `i64::try_from(..).unwrap_or(i64::MAX)` instead of `as_bound`.

So the same rule has two copies that can drift: a change to how a length is counted (characters vs bytes vs graphemes), to how a bound is narrowed to the clause's `i64`, or to which `ViolationKind` a maximum draws, lands on `teamId`/`channelId`/`channelName` through `DeclaredLength` and silently leaves `channelRoleArn` on the old reading — in a module whose whole stated purpose is that "the operation files agree on one implementation of each instead of carrying copies that can drift apart" (src/state.rs:21-22). The second copy's own doc already claims the sharing it does not do.

The fix is confined to how that one clause is produced (state the `channelRoleArn` maximum through the same `DeclaredLength`/`as_bound` path the sibling members use). It must change no response: `channelRoleArn`'s declared `@length` MINIMUM is deliberately not applied by hand — src/state.rs:618-637 words the pass-role step as the rule that judges a value outside the member's form with `AccessDeniedException` (403) — so the maximum must stay the only bound this path draws a clause from, and the existing 400/403 split stays exactly as it is.

## Evidence

Copy 1 — the crate's one composition of a declared `@length` clause, `services/service-com-amazonaws-supportapp-supportapp/src/state.rs:799-813`:
```
    fn violation(
        self,
        path: &str,
        value: &str,
    ) -> Option<::aws_smithy_schema_server::constraints::Violation> {
        let length = value.chars().count();
        let kind = if length < self.min {
            ::aws_smithy_schema_server::constraints::ViolationKind::MinLength(as_bound(self.min))
        } else if length > self.max {
            ::aws_smithy_schema_server::constraints::ViolationKind::MaxLength(as_bound(self.max))
        } else {
            return None;
        };
        Some(declared_constraint_violation(path, kind, value))
    }
```
with the saturating bound helper beside it, `src/state.rs:819-821`:
```
fn as_bound(bound: usize) -> i64 {
    i64::try_from(bound).unwrap_or(i64::MAX)
}
```

Copy 2 — the same three steps again, `src/state.rs:1022-1035`:
```
fn channel_role_arn_length_violation(
    role_arn: &str,
) -> Option<::aws_smithy_schema_server::constraints::Violation> {
    if role_arn.chars().count() <= MAX_CHANNEL_ROLE_ARN_LEN {
        return None;
    }
    Some(declared_constraint_violation(
        CHANNEL_ROLE_ARN_PATH,
        ::aws_smithy_schema_server::constraints::ViolationKind::MaxLength(
            i64::try_from(MAX_CHANNEL_ROLE_ARN_LEN).unwrap_or(i64::MAX),
        ),
        role_arn,
    ))
}
```

Both are reached from the one pass, `src/state.rs:1107-1127` — `DeclaredLength` for the sibling members via `slack_id_violations`/`channel_name_violations`, the second copy for this one:
```
    let mut violations = slack_id_violations(&patterned_ids);
    if let Some(channel_name) = members.channel_name {
        violations.extend(channel_name_violations(channel_name));
    }
    violations.extend(
        members
            .channel_role_arn
            .and_then(channel_role_arn_length_violation),
    );
```

The second copy's own doc claims the sharing it skips, `src/state.rs:1015-1018`:
```
/// Only the bound is this rule's: the clause itself is composed by
/// [`declared_constraint_violation`], the one composition every declared constraint this
/// module applies by hand is worded by, so the value is quoted under the shared echo ceiling
/// and no message is sized by the request.
```
and the module's stated reason for holding a rule once, `src/state.rs:21-22`:
```
//! several operations can answer with — so the operation files
//! agree on one implementation of each instead of carrying copies that can drift apart.
```

The bound this path must keep not applying (so the fix changes no response), `src/state.rs:618-627`:
```
/// The member documents the role as one "that you want to use to perform operations on
/// Amazon Web Services" ... so the value is not request INPUT the service merely stores: it
/// names a role the service is asked to assume, which is a pass-role attempt. That
/// attempt is what judges the value — its FORM included — ... AWS answers the modelled `AccessDeniedException`
/// (HTTP 403) for it, not a request-validation `ValidationException`.
```

Test coverage that pins the responses this refactor must leave untouched:
* `tests/all/channel_role_refusal_order.rs:80-85` builds the expected clause from the same constant — "1 validation error detected: Value '{submitted}' at 'channelRoleArn' failed to satisfy constraint: Member must have length less than or equal to {MAX_CHANNEL_ROLE_ARN_LEN}" — and `:91-161` drives both writes over values at the maximum, one past it, of the caller's and of a foreign account, asserting which of the two classes each draws (`:212 both_writes_answer_one_channel_role_arn_the_same_way`, `:330 the_shared_rule_names_the_class_each_refusal_travels_in`).
* `tests/all/combined_declared_constraint_clauses.rs:130 role_arn_one_past_the_maximum()` with `:340 a_create_names_every_member_outside_its_declared_constraint` and `:373 an_update_answers_a_create_identically_and_rewrites_nothing` pin the role-arn max clause travelling in ONE envelope beside the `DeclaredLength`-produced clauses of the other members.
* `tests/all/channel_role_pass_role_form.rs:341` restates the same bound in its expected message.

## Steps to Reproduce

1. Open `services/service-com-amazonaws-supportapp-supportapp/src/state.rs` and read `DeclaredLength::violation` (lines 799-813) together with `as_bound` (819-821): the character count, the maximum comparison, the `ViolationKind::MaxLength` construction and the saturating bound conversion are stated there once.
2. Read `channel_role_arn_length_violation` (lines 1022-1035): the same character count, the same maximum comparison, the same `ViolationKind::MaxLength` and an inline `i64::try_from(MAX_CHANNEL_ROLE_ARN_LEN).unwrap_or(i64::MAX)` rather than a call to `as_bound`.
3. Note both are collected by the single pass `channel_write_violations` (1107-1127), where `teamId`/`channelId`/`channelName` go through `DeclaredLength` (`SLACK_ID_LENGTH` at 861, `CHANNEL_NAME_LENGTH` at 661) and only `channelRoleArn` goes through the second copy.
4. Confirm the drift risk: change `as_bound` (or `DeclaredLength`'s `chars().count()`) and observe that `channelRoleArn`'s clause keeps the old reading while every sibling member's clause changes.
5. Confirm the fix must be response-neutral: run `tests/all/channel_role_refusal_order.rs`, `tests/all/combined_declared_constraint_clauses.rs` and `tests/all/channel_role_pass_role_form.rs`, which pin the 400 length clause and the 403 pass-role refusal for values at, past and below the member's declared bounds — including that a short non-matching value stays the 403, i.e. the declared minimum must remain unapplied on this path.
