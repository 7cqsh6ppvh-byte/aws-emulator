Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: d90776c99d14cee8ee9acc688dbbca2a74e2d192

# PutAccountAlias reports only one clause when accountAlias breaks both its @length and its @pattern

_Filed: 2026-11-30T23:52:24Z_
_Operation: PutAccountAlias | Class: error-response_

> _Note: this issue was identified against the code base at commit `d90776c99d14cee8ee9acc688dbbca2a74e2d192`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`accountAlias` is the one member of this service whose declared `@pattern` is split across two layers: the request boundary's constraint walk applies the `@length 1..30` and the lax (Unicode `\w`) reading of `^[\w\- ]+$`, and the handler applies the remaining, ECMA-262 (ASCII `\w`) half through `crate::state::account_alias_refusal`.

Because the boundary refuses the request before `handle` runs, a value that is outside BOTH declared constraints at once — longer than 30 characters AND carrying a non-ASCII word character — is answered with the length clause ALONE. The pattern clause the model's own reading of the expression draws is never produced, because the handler that owns that reading never runs.

This contradicts the rule this crate states and implements for every OTHER member whose declared constraints it applies by hand. `declared_string_violations` exists precisely to put the `@length` clause and the `@pattern` clause of one member into one counted envelope, and `channel_name_violations` is documented as taking the member off the boundary WHOLE for exactly this reason. `account_alias_refusal` does not go through `declared_string_violations` at all: it calls `declared_pattern_refusal`, which renders a single-violation envelope, and leaves the length bound on a boundary that cannot see the pattern half.

The crate's own test also pins the two-clause shape as the correct answer for a combined violation of these very two constraints (the empty-alias row), so the single-clause answer for the long-and-non-ASCII row is the odd one out rather than the intended shape.

## Evidence

The composition rule the crate states for a member it judges by hand, services/service-com-amazonaws-supportapp-supportapp/src/state.rs:861-866 (`declared_string_violations`):

    /// This is the one composition every declared string constraint this module applies by hand
    /// goes through, so a member taken off the request boundary is answered exactly as the walk
    /// answers a member it still judges: the `@length` clause comes first and the `@pattern`
    /// clause after it, which is how a value that is both outside the bounds and outside the
    /// expression — an empty value, say, which is too short AND matches no `+` — names both
    /// clauses, in that order, in the one envelope its request is refused with.

and why the member is taken off the boundary WHOLE, src/state.rs:710-713 (`channel_name_violations`):

    /// Taking the member off the boundary WHOLE is what keeps the clauses of one
    /// request together: a member the boundary still judged would be refused there, before any
    /// handler ran, so a request also carrying a member only this module judges would be
    /// answered with one of its two clauses instead of both.

The other side — `accountAlias` is NOT taken off the boundary and its refusal is a single-clause envelope, src/state.rs:1080-1088:

    /// The rest of the expression (its `+`,
    /// and the member's declared `@length` 1..30) is the walk's, which applies it to every
    /// request that carries the member.
    pub fn account_alias_refusal(account_alias: &str) -> Option<String> {
        if satisfies_account_alias_pattern(account_alias) {
            return None;
        }
        declared_pattern_refusal(ACCOUNT_ALIAS_PATH, ACCOUNT_ALIAS_PATTERN, account_alias)
    }

and `declared_pattern_refusal` renders exactly one clause, src/state.rs:749-752:

    fn declared_pattern_refusal(path: &str, declared: &str, value: &str) -> Option<String> {
        let violation = declared_pattern_violation(path, declared, value);
        ::aws_smithy_schema_server::constraints::envelope(::std::slice::from_ref(&violation))
    }

The boundary cannot supply the missing clause, by the crate's own statement, src/state.rs:1050-1052:

    /// [`account_alias_refusal`]), and because the engine the framework's centralized constraint
    /// walk compiles a `@pattern` with reads `\w` as the UNICODE class, so every character
    /// outside the ASCII one would be admitted there whatever the modelled expression says.

The input is not taken off the boundary: `put_account_alias_types.rs` carries no `skip_validation` (grep for `skip_validation` across `src/ops/types/` lists only the channel-write inputs and the two `nextToken`s).

Test coverage showing the two-clause shape IS the expected answer for a combined violation of these two constraints, tests/all/error_message_templates.rs:612-621:

    // The published minimum, from the other side: an empty alias is short AND outside
    // the charset, so both clauses are reported, in one counted envelope.
    let reply = emulator.put_alias("").await;
    ...
        "2 validation errors detected: Value '' at 'accountAlias' failed to satisfy constraint: \
         Member must have length greater than or equal to 1; Value '' at 'accountAlias' failed to \
         satisfy constraint: Member must satisfy regular expression pattern: \
         {ACCOUNT_ALIAS_PATTERN}"

No test pins the long-AND-non-ASCII combination: tests/all/account_alias_pattern.rs:99-117 builds its non-ASCII rows only at or below the maximum ("inside an alias at the published maximum", `ACCOUNT_ALIAS_MAX_LEN - 1` padding), and tests/all/account_alias_pattern.rs:344 drives the over-length row with ASCII only (`"z".repeat(ACCOUNT_ALIAS_MAX_LEN + 1)`), so the crate never exercises the case where both clauses are owed.

## Steps to Reproduce

1. POST /control/put-account-alias with body {"accountAlias": "жжжжжжжжжжжжжжжжжжжжжжжжжжжжжжж"} (31 Cyrillic characters — one past the declared `@length` maximum of 30, and every character outside the modelled ECMA-262 `\w` = [A-Za-z0-9_])
2. Observe HTTP 400 ValidationException whose message is `1 validation error detected: Value '...' at 'accountAlias' failed to satisfy constraint: Member must have length less than or equal to 30` — the length clause only
3. Compare with POST /control/put-account-alias body {"accountAlias": ""}, which the crate answers with `2 validation errors detected: ... length greater than or equal to 1; ... Member must satisfy regular expression pattern: [\w\- ]+` (tests/all/error_message_templates.rs:616-620): both clauses of the same member, in one envelope
4. Compare with the sibling member `channelName`, which is taken off the boundary whole: POST /control/update-slack-channel-configuration with a `channelName` that is both past 256 characters and carries U+2028 draws BOTH its length clause and its pattern clause from `declared_string_violations` (src/state.rs:871-884)
