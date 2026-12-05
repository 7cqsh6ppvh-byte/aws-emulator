Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: f48e98f6758b21b5a004dd4f7e4c8c9ef09ec09c

# A quoted filterValues value can never match a stored attribute whose value carries leading or trailing whitespace, while the bare form can — inverting the crate's own quoting rule

_Filed: 2026-12-05T16:06:23Z_
_Operation: GetActionRecommendations | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `f48e98f6758b21b5a004dd4f7e4c8c9ef09ec09c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`crate::state::filter` states ONE rule for what a quoted `filterValues` value means: the quotes delimit the value, so the exact text BETWEEN them is what a clause compares against the stored attribute, whitespace included (that is why a bare value IS trimmed and a quoted one is not, and why an explicitly delimited empty value is kept).

The evaluator then compares that preserved text not against the stored attribute, but against a TRIMMED copy of it: `holds_for` maps `str::trim` over every `|`-separated part of the stored value, and its own doc gives no reason for doing so (it justifies only the `|` split).

The two halves therefore disagree, and the disagreement runs backwards from the stated rule. For a stored attribute whose value is `" Comedy"` (a leading space):

* `filterValues: {"GENRE": "Comedy"}` (the BARE form, which `split_values` trims) matches, because the stored side is trimmed too;
* `filterValues: {"GENRE": "\" Comedy\""}` (the QUOTED form, documented to stand for its exact text `" Comedy"` — exactly what the dataset stores) does NOT match, because the stored side was trimmed to `"Comedy"`.

So the form documented to mean "the exact stored text" is the one that cannot match it, and no quoted value at all can ever select an entry whose column value is whitespace-padded: an `INCLUDE` filter bound that way returns an empty list and the `EXCLUDE` form returns the whole catalog. All three operations go through this evaluator (`bind_filter` -> `BoundFilter::retains` -> `holds_for`); `GetActionRecommendations` is the first one on the checklist whose handler calls it, and `tests/all/action_filter_value_forms.rs` is the suite dedicated to that operation's `filterValues` forms.

## Evidence

The rule on the REQUEST side — `services/service-com-amazonaws-personalizeruntime-amazonpersonalizeruntime/src/state/filter.rs:1074-1082`:
```
/// The values one `filterValues` entry carries, with the delimiters removed.
///
/// "Provide the parameter name (in matching case) as a key and the filter value(s) as
/// the corresponding value. Separate multiple values for one parameter with a comma."
/// A string value is written enclosed in double quotes; a numeric or timestamp value is
/// written bare. The quotes DELIMIT the value and are not part of it, so what a clause
/// compares against a stored attribute is the text BETWEEN them — a separator between
/// them belongs to the value — while a bare value stands for itself, without the
/// whitespace that surrounds a separator.
```
and enforced there: only the BARE branch trims — `src/state/filter.rs:1108-1122`:
```
        } else {
            while let Some(&ch) = chars.get(at) {
                if ch == VALUE_SEPARATOR {
                    break;
                }
                value.push(ch);
                at += 1;
            }
            value = value.trim().to_string();
        }
        // A quoted value is kept even when it is empty — the caller wrote it — but an
        // entry that holds nothing between two separators names no value at all.
        if quoted || !value.is_empty() {
            values.push(value);
        }
```
The STORED side, trimmed with no stated reason — `src/state/filter.rs:1218-1231` (its doc at 1204-1217 justifies only the `|` split: "A column may hold SEVERAL values, so every predicate reads the ones the row holds the same way"):
```
fn holds_for(clause: &BoundClause, columns: &BTreeMap<String, String>) -> bool {
    let Some(stored) = columns.get(&clause.column) else {
        return false;
    };
    let held = || stored.split('|').map(str::trim);
    match &clause.predicate {
        BoundPredicate::In { values, negated } => {
            let matched = held().any(|held| values.iter().any(|value| equal_values(held, value)));
            matched != *negated
        }
        BoundPredicate::Equals { value, negated } => {
            let matched = held().any(|held| equal_values(held, value));
            matched != *negated
        }
```
The handler path that reaches it — `src/ops/get_action_recommendations.rs:278-308`:
```
        let request_filter = guard
            .bind_filter(
                registry::present(input.filter_arn.as_deref()),
                Entity::Actions,
                input.filter_values.as_ref(),
                INVALID_ARN_WORDING,
            )
            .map_err(deny)?;
...
        let mut ranked = scoring::ranked(
            catalog.iter(),
            &seed,
            request_filter.as_ref(),
            &recorded,
        );
```
Test coverage: the quoted/bare forms are driven row-by-row in `tests/all/action_filter_value_forms.rs:160-250` and `tests/all/filter_value_quoting.rs:197-262`, including a quoted value carrying the separator itself (`json!({ "CHANNEL": "\"Push, SMS\"" })`, `action_filter_value_forms.rs:189-193`) — but no row stores an attribute value with LEADING or TRAILING whitespace, so the asymmetry is untested and unpinned.

## Steps to Reproduce

1. Read `src/state/filter.rs:1074-1082`: a quoted `filterValues` value stands for "the text BETWEEN" the quotes, which is "what a clause compares against a stored attribute"; a bare value is trimmed (`src/state/filter.rs:1116`).
2. Read `src/state/filter.rs:1222`: the stored attribute is not what is compared — `stored.split('|').map(str::trim)` is.
3. Register an ACTIONS campaign holding one action whose `CHANNEL` column value is `" Email"` (a leading space), and a filter `INCLUDE ActionID WHERE Actions.CHANNEL IN ($CHANNEL)`.
4. POST `/action-recommendations` with `{"campaignArn": "<that campaign>", "userId": "user-1", "filterArn": "<that filter>", "filterValues": {"CHANNEL": "\" Email\""}}` — the quoted form naming exactly the stored text. The action is NOT returned: the bound value is `" Email"` and the stored side was trimmed to `"Email"`.
5. POST the same request with `{"CHANNEL": "Email"}` (the bare form, which the crate trims) — the action IS returned. The form documented to mean the exact stored text fails where the trimmed form succeeds.
