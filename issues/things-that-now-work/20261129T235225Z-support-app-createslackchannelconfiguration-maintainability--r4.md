Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: 3d115f36616b41d5df3541e649faaa56130280a9

# Replace the per-class hand-rolled ECMA-262 `@pattern` approximations with the ECMA regex engine already in Cargo.lock

_Filed: 2026-11-29T23:52:25Z_
_Operation: CreateSlackChannelConfiguration | Class: maintainability_

> _Note: this issue was identified against the code base at commit `3d115f36616b41d5df3541e649faaa56130280a9`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

Four of this service's members declare a `@pattern` whose ECMA-262 semantics the framework's centralized constraint walk cannot apply (`channelName`'s `^.+$`, the `^\S+$` that `teamId`, `channelId` and `paginationToken` share, `accountAlias`'s `^[\w\- ]+$`, and the `(.+)` tail of `channelRoleArn`'s ARN form). `src/state.rs` therefore re-implements, by hand and once per character class, the DIFFERENCE between the `regex`-based engine the walk compiles with and the ECMA-262 reading the model mandates: three character tables and three predicates, plus one per-member wrapper each (`carries_pattern_dot_excluded_char`/`is_role_name`/`channel_name_violation`, `carries_pattern_space_char`/`slack_id_violations`, `is_pattern_word_char`/`satisfies_account_alias_pattern`). Each table encodes, from prose, which code points one class does or does not contain, so a correction to any one of them (a further `\s` divergence, another line terminator, a `\w` reading) has to be made in that class's table alone and the three readings can drift apart from each other and from the declared expression strings that the refusal clauses are rendered from.

The workspace already builds an ECMAScript-syntax regex engine — `regress` 0.10.5 is in `Cargo.lock` — and this crate already holds each declared expression verbatim, anchors and all, in `CHANNEL_NAME_PATTERN`, `SLACK_ID_PATTERN` and `ACCOUNT_ALIAS_PATTERN` (the very strings a clause is reported from). Deciding the hand-applied half with that engine over those same constants removes the hand-maintained class tables and leaves one decider per declared expression instead of one per character class.

This is behaviour-preserving: the walk's reading of each of these classes is strictly WIDER than the modelled one (the crate's own comments say so), so a value that reaches a handler and is rejected by the full modelled expression is exactly a value the hand-rolled difference test rejects today; and every refusal message is composed by `declared_pattern_violation`/`declared_constraint_violation` from the declared pattern CONSTANT, not from the tables, so no response byte changes. The cross-account account-prefix rule in `channel_role_account_refusal`, the error classes, and the clause ordering in `channel_write_refusal` stay exactly as they are.

## Evidence

Hand-rolled span, `services/service-com-amazonaws-supportapp-supportapp/src/state.rs`:

- :638-650 — "/// The characters a modelled `@pattern`'s `.` does NOT match. ... /// Stated here because such an expression has to be applied by hand (see /// [`channel_role_account_refusal`] and [`channel_name_refusal`]), and because the engine /// the framework's centralized constraint walk compiles a `@pattern` with reads `.` as /// every character except a line FEED alone, so the other three would be admitted there /// whatever the modelled expression says." followed by `const PATTERN_DOT_EXCLUDED_CHARS: [char; 4] = ['\n', '\r', '\u{2028}', '\u{2029}'];`
- :809-822 — "/// The characters a modelled `@pattern`'s `\S` does NOT match that the engine the /// framework's centralized constraint walk compiles a `@pattern` with lets through. ... /// because the engine that walk compiles with reads `\s` as the Unicode `White_Space` /// property, which holds every one of those characters EXCEPT U+FEFF" followed by `const PATTERN_SPACE_CHARS_BEYOND_WHITE_SPACE: [char; 1] = ['\u{FEFF}'];`
- :904-917 — "/// Whether `character` is one a modelled `@pattern`'s `\w` matches. ... /// because the engine the framework's centralized constraint walk compiles a `@pattern` /// walk compiles a `@pattern` with reads `\w` as the UNICODE class, so every character /// outside the ASCII one would be admitted there whatever the modelled expression says." followed by `fn is_pattern_word_char(character: char) -> bool { character.is_ascii_alphanumeric() || character == '_' }`
- :923-928 — `pub fn satisfies_account_alias_pattern(...)` re-assembles `^[\w\- ]+$` by hand: `!account_alias.is_empty() && account_alias.chars().all(|character| is_pattern_word_char(character) || ACCOUNT_ALIAS_LITERAL_CHARS.contains(&character))`
- :668-670 — `fn is_role_name(role_name: &str) -> bool { !role_name.is_empty() && !carries_pattern_dot_excluded_char(role_name) }` — the member's `(.+)` tail re-assembled by hand

The declared expressions are already present verbatim as the text a clause is rendered from: `:675 pub const CHANNEL_NAME_PATTERN: &str = "^.+$";`, `:797 pub const SLACK_ID_PATTERN: &str = r"^\S+$";`, `:894 pub const ACCOUNT_ALIAS_PATTERN: &str = r"^[\w\- ]+$";`, and the messages are built from them, not from the tables: `:747-758 fn declared_pattern_violation(path, declared, value) -> Violation { declared_constraint_violation(path, ViolationKind::Pattern(::service_common::validation::unanchored(declared)), value) }`.

The replacement crate is already in the lockfile — `Cargo.lock:9047-9051`:
```
[[package]]
name = "regress"
version = "0.10.5"
```
(an ECMAScript-syntax regex engine, pulled in transitively via `jsonata-rs`, `Cargo.lock:6392`).

Test coverage that must stay unchanged (each suite carries its OWN independent character table, so it pins the behaviour rather than the implementation): `tests/all/channel_name_pattern.rs:64` "The characters a modelled `@pattern`'s `.` does NOT match, from ECMA-262", `tests/all/slack_id_pattern.rs:78` "Every character a modelled `@pattern`'s `\S` does NOT match, from the ECMA-262 WhiteSpace", `tests/all/account_alias_pattern.rs:58` "Word characters of the UNICODE class that the modelled expression's ASCII `\w` does NOT", `tests/all/channel_role_name_pattern.rs:50`, plus `tests/all/combined_declared_constraint_clauses.rs`, `tests/all/handler_clause_composition.rs` and `tests/all/shared_pattern_anchor_rendering.rs` for the envelope and clause rendering.

## Steps to Reproduce

1. Read services/service-com-amazonaws-supportapp-supportapp/src/state.rs:638-670, :809-831 and :904-928: three hand-maintained character tables/predicates (`PATTERN_DOT_EXCLUDED_CHARS`, `PATTERN_SPACE_CHARS_BEYOND_WHITE_SPACE`, `is_pattern_word_char`) plus their per-member wrappers re-implement the ECMA-262 reading of `.`, `\S` and `\w` for four declared `@pattern`s.
2. Note that the declared expressions themselves are already held verbatim at state.rs:675, :797 and :894, and that every refusal clause is rendered from those constants (state.rs:747-758), not from the tables — so the tables only DECIDE, they do not word anything.
3. Confirm `regress` 0.10.5 (an ECMAScript-syntax regex engine) is already in Cargo.lock:9047-9051, so no new dependency version is introduced.
4. Replace the three hand-rolled class tests with one ECMA-262 evaluation of each declared pattern constant, keeping `channel_role_account_refusal`'s account-prefix rule, the two refusal classes and `channel_write_refusal`'s clause ordering untouched.
5. Run the crate's test target: tests/all/channel_name_pattern.rs, slack_id_pattern.rs, account_alias_pattern.rs, channel_role_name_pattern.rs, combined_declared_constraint_clauses.rs, handler_clause_composition.rs and shared_pattern_anchor_rendering.rs must all pass unchanged, byte-for-byte identical messages included.
