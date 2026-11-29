Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 21c75484a58e512e19cadc7c1778a8846b9cd002

# ModifierPercentage rounding overflows to infinity for a large finite entry — the finiteness guard tests the input, not the result

_Filed: 2026-11-29T22:22:04Z_
_Operation: CreatePricingRule | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `21c75484a58e512e19cadc7c1778a8846b9cd002`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`crate::state::round_modifier_percentage` is the one place this crate implements the `ModifierPercentage` member's documented rule, "Your entry will be rounded to the nearest 2 decimal places." It guards non-finiteness of its ARGUMENT and then computes `(value * 100.0).round() / 100.0`, a product that overflows `f64` for any finite argument above `f64::MAX / 100.0` (≈ 1.7976931348623157e306).

`ModifierPercentage` is modelled `double` with `@range(min: 0)` and NO maximum, so `1e307` is a value the model admits and the framework's boundary walk accepts. `CreatePricingRule` then stores `Some(f64::INFINITY)` as the rule's modifier percentage, and `UpdatePricingRule` does the same on the update path. Both readers of the member (`UpdatePricingRule`'s own `render`, and `ListPricingRules`'s `element`) report that stored value straight back, so a rule's `ModifierPercentage` reads back as a non-finite double rather than as "the entry rounded to the nearest 2 decimal places" — which for `1e307` is `1e307`.

The defect is the placement of the guard: the author did decide what to do about a non-finite value (`if value.is_finite()` returns it unchanged), but asked the question of the input instead of the result, so the one arithmetic step that can MAKE a value non-finite is unguarded. The function's own doc sentence, quoted from the model, is what the stored value then contradicts.

## Evidence

The model sentence the helper quotes and then breaks — `smithy_query(query="doc",shape="CreatePricingRuleInput",member="ModifierPercentage")`:
```
"documentation": "<p>A percentage modifier that's applied on the public pricing rates. Your entry will be rounded to the nearest 2 decimal places.</p>"
```
and the member has no upper bound — `smithy_query(query="shape",shape="ModifierPercentage")`:
```
{"ModifierPercentage": {"shape_id": "com.amazonaws.billingconductor#ModifierPercentage", "type": "double", "range": {"min": 0}}}
```
so `1e307` is inside the modelled range and is accepted by the boundary walk before the handler runs.

The helper, services/service-com-amazonaws-billingconductor-awsbillingconductor/src/state.rs:4778-4788:
```
/// `ModifierPercentage` as the service stores it: "Your entry will be rounded to
/// the nearest 2 decimal places." (the member's own documentation), so the value
/// a later read reports is the rounded one rather than whatever precision the
/// request carried.
pub fn round_modifier_percentage(value: f64) -> f64 {
    if value.is_finite() {
        (value * 100.0).round() / 100.0
    } else {
        value
    }
}
```
`1e307.is_finite()` is true, so the guard does not fire; `1e307 * 100.0` is `inf`, `inf.round()` is `inf`, and `inf / 100.0` is `inf`. The returned value is `f64::INFINITY`, not `1e307` rounded to 2 places.

The create call site — src/ops/create_pricing_rule.rs:281-285:
```
        let (modifier_percentage, tiering) = crate::state::reconcile_pricing_rule_rate(
            &input.r#type,
            input
                .modifier_percentage
                .map(crate::state::round_modifier_percentage),
```
and the stored field, src/ops/create_pricing_rule.rs:330-331:
```
            // The rate members the rule holds, as the shared rule above decided them.
            modifier_percentage,
```

The update call site — src/ops/update_pricing_rule.rs:304-307:
```
    if let Some(modifier) = input.modifier_percentage {
        // "Your entry will be rounded to the nearest 2 decimal places."
        updated.modifier_percentage = Some(crate::state::round_modifier_percentage(modifier));
    }
```

The readers that report the stored value verbatim — src/ops/update_pricing_rule.rs:345 (`modifier_percentage: rule.modifier_percentage,`) and src/ops/list_pricing_rules.rs:134 (`modifier_percentage: version.modifier_percentage,`).

Test coverage: tests/all/pricing_rule_update.rs:462-536 (`modifier_percentage_is_stored_rounded_to_two_decimal_places`) pins exactly this rule, and its last case deliberately exercises a large value — tests/all/pricing_rule_update.rs:507-511:
```
        RoundingCase {
            label: "a percentage above one hundred, which the range does not cap",
            requested: 250.567,
            stored: 250.57,
        },
```
— so values past the published 100 are in scope for the rule, but no case drives the `* 100.0` out of the representable range, and nothing in the crate pins or justifies the infinite result.

## Steps to Reproduce

1. Call CreatePricingRule with `{"Name": "overflow-markup", "Scope": "GLOBAL", "Type": "MARKUP", "ModifierPercentage": 1e307}` — a value the modelled `@range(min: 0)` admits, so the boundary walk accepts it and the handler runs.
2. Note the returned `Arn`.
3. Call UpdatePricingRule with just that `Arn` (no other member) and read `ModifierPercentage` from the response, or call ListPricingRules with `Filters.Arns = [<Arn>]` and read `ModifierPercentage` off the element.
4. Expected, per the member's own documentation quoted in src/state.rs:4778-4781: the entry rounded to 2 decimal places, i.e. 1e307.
5. Actual: the stored and reported value is `f64::INFINITY` — `round_modifier_percentage(1e307)` evaluates `(1e307 * 100.0).round() / 100.0`, whose first step already overflows to `inf`, and the `is_finite()` guard above it only inspected the argument.
6. Repeat on the update path: create a MARKUP rule with `ModifierPercentage: 10.0`, then UpdatePricingRule with `{"ModifierPercentage": 1e307}` (src/ops/update_pricing_rule.rs:304-307) — the stored modifier becomes infinite the same way.
