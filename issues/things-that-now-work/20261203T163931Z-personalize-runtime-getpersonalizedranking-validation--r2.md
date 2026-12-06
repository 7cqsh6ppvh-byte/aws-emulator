Issue-Severity: LOW
Issue-Gap-Class: validation
Issue-Commit: 1e2a8e246f3ffec62981ea2248822e271af21151

# The filter-expression parser admits the comparison operators `==` and `!=`, which the grammar it documents does not define

_Filed: 2026-12-03T16:39:31Z_
_Operation: GetPersonalizedRanking | Class: validation_

> _Note: this issue was identified against the code base at commit `1e2a8e246f3ffec62981ea2248822e271af21151`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`src/state/filter.rs` states the filter-expression grammar it parses at the top of the module, and its `predicate` production lists exactly six comparison operators: `=`, `<>`, `<`, `<=`, `>`, `>=`. The `Comparison` enum under it spells the same six and nothing else, and `Comparison::spelling` can render only those six.

`Parser::predicate` nevertheless maps two more spellings onto two of them: `"=" | "==" => Comparison::Equal` and `"<>" | "!=" => Comparison::NotEqual`. Every other run of operator characters is refused as `filter expression has an unknown comparison operator '<other>'`, so the operator slot is held to a set that is larger than the one the module documents — by exactly two spellings the grammar block, the enum and the suite's own enumeration all omit.

The consequence is a create-time validation hole, in the one place this crate says such a hole must not exist: `parse`'s own doc is "EVERY element of the grammar is checked here", and `register_filter`'s doc is "an expression the runtime could not apply is refused where the filter is created". A `filterExpression` written `INCLUDE ItemID WHERE Items.GENRE != "Comedy"` is therefore stored by the registration seam and silently applied at inference time as if the caller had written `<>` — while `=!`, one keystroke away, is refused. Nothing in the crate justifies the two aliases: no comment mentions them, and no test sends one.

## Evidence

The grammar this module says it parses — `services/service-com-amazonaws-personalizeruntime-amazonpersonalizeruntime/src/state/filter.rs:12-19`:
```
//! ```text
//! expression := ("INCLUDE" | "EXCLUDE") subject "WHERE" clause { ("AND" | "OR") clause }
//! subject    := identifier                       -- "ItemID" or "ActionID"
//! clause     := dataset "." column predicate
//! predicate  := ["NOT"] "IN" "(" value { "," value } ")"
//!             | ("=" | "<>" | "<" | "<=" | ">" | ">=") value
//! value      := "$" parameter | '"' literal '"' | bare-literal
//! ```
```
The same six operators, spelled once each, in the enum and its renderer — `src/state/filter.rs:183-198` and `src/state/filter.rs:212-221`:
```
/// A comparison a clause can carry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Comparison {
    /// `=`
    Equal,
    /// `<>`
    NotEqual,
    /// `<`
    Less,
...
    fn spelling(self) -> &'static str {
        match self {
            Self::Equal => "=",
            Self::NotEqual => "<>",
            Self::Less => "<",
            Self::LessOrEqual => "<=",
            Self::Greater => ">",
            Self::GreaterOrEqual => ">=",
        }
    }
```
The code under that grammar, which admits two spellings the grammar does not define — `src/state/filter.rs:578-593`:
```
        match self.peek().cloned() {
            Some(Token::Operator(operator)) => {
                self.at += 1;
                let op = match operator.as_str() {
                    "=" | "==" => Comparison::Equal,
                    "<>" | "!=" => Comparison::NotEqual,
                    "<" => Comparison::Less,
                    "<=" => Comparison::LessOrEqual,
                    ">" => Comparison::Greater,
                    ">=" => Comparison::GreaterOrEqual,
                    other => {
                        return Err(format!(
                            "filter expression has an unknown comparison operator '{other}'"
                        ))
                    }
                };
```
The rule the same file states about what `parse` is for — `src/state/filter.rs:735-741`:
```
/// Parse a `filterExpression`.
///
/// `Err` carries a message naming what was wrong, for the caller that registered the
/// filter: the real service validates the expression when the filter is CREATED, so a
/// stored filter is always one this evaluator can apply. EVERY element of the grammar
/// is checked here, the subject included: ...
```
No test pins the two aliases: the suite that owns the operators enumerates the same six — `tests/all/comparison_operands.rs:5-9`:
```
//! `IN`, `NOT IN`, `=` and `<>` test EQUALITY of the value(s) an entry stores for the
//! clause's column, whether that metadata is categorical or numerical: a clause naming
//! a string selects the entries that hold it, so an `INCLUDE` expression keeps them and
//! an `EXCLUDE` expression removes them, and two spellings of one number are one value.
//! The ORDERING operators (`<`, `<=`, `>`, `>=`) are defined over numerical metadata
```
and a repo-wide grep for `!=` / `==` inside a filter expression string finds matches only in `src/state/filter.rs:582-583` — no test constructs an expression with either.

## Steps to Reproduce

1. Read `src/state/filter.rs:12-19`: the `predicate` production of the grammar this module says it parses lists exactly `=`, `<>`, `<`, `<=`, `>`, `>=`.
2. Read `src/state/filter.rs:183-198` and `212-221`: the `Comparison` enum and `spelling()` spell the same six and nothing else.
3. Read `src/state/filter.rs:582-583`: `Parser::predicate` additionally accepts `==` for `=` and `!=` for `<>`; every other operator run falls to the `unknown comparison operator` refusal at `589-591`.
4. Call `registry::register_filter(engine, "arn:aws:personalize:us-east-1:000000000000:filter/alias", "INCLUDE ItemID WHERE Items.GENRE != \"Comedy\"")` — it answers `Ok(true)` and stores a clause whose operator the documented grammar does not define.
5. POST `/personalize-ranking` (or `/recommendations`, or `/action-recommendations`) naming that `filterArn`: `bind_filter` -> `filter::bind` binds the clause as `BoundPredicate::Equals { negated: true }` and the response is filtered as if `<>` had been written, so the create-time check the crate says covers EVERY element of the grammar never happens for this element.
6. Compare with `"INCLUDE ItemID WHERE Items.GENRE =! \"Comedy\""`, which the same `match` refuses — two spellings outside the documented grammar are treated as opposites.
