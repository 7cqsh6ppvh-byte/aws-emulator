Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: 231a75e765a8cd6ef408eae25d63fea279080f44

# The service's enum value-set listing order is applied twice: at the violation construction site and again in as_stated

_Filed: 2026-12-02T14:50:26Z_
_Operation: ListRecommendedActions | Class: maintainability_

> _Note: this issue was identified against the code base at commit `231a75e765a8cd6ef408eae25d63fea279080f44`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

This crate states the rule "an enumerated value set is listed in the order THIS service states that set in" (`FilterName::VALUE_SET_ORDER` / `MatchOption::VALUE_SET_ORDER`) and implements it in two places in the same handler file.

The authoritative place is `as_stated`/`stated_value_set`: `field_validation_failed` runs `as_stated` over EVERY violation it renders, and `as_stated`'s own doc says the re-listing reaches violations "from either refusal path — the boundary's walk and this handler's own checks alike". So by the time any `ValidationException` is built, the order has already been normalised to the service's own.

The second place is `compile_filters`, which pre-orders the value set at the construction site by handing `member_strings(FilterName::VALUE_SET_ORDER)` / `member_strings(MatchOption::VALUE_SET_ORDER)` to `enum_violation`. That copy's ordering is never observable: the set it passes is re-listed by `stated_value_set` on the way out, and in practice the constraint boundary (`src/service.rs` `ModelledValidation`) refuses an unmodelled `key`/`matchOption` before `compile_filters` ever runs, so every recorded enum refusal in the test suite travels the boundary path and is ordered solely by `as_stated`.

Two copies of one ordering rule can drift: change `as_stated` to stop re-listing and the boundary-found violations would silently revert to the model's declaration order while the handler-built ones kept the service's order — exactly the split `as_stated` exists to prevent. Single-homing it (pass the model's declared set, `FilterName::ALL` / `MatchOption::ALL`, at the construction site, the way the boundary's schema-read violations arrive) leaves every response byte-identical, because `as_stated` re-lists any value set matching one of those two member sets.

## Evidence

The single place the order is meant to be applied, and its own claim to cover BOTH paths — services/service-com-amazonaws-bcmrecommendedactions-awsbillingandcostmanagementrecommendedactions/src/ops/list_recommended_actions.rs:318-354:
```
/// A violation as this service STATES it: the same violation, with an enumerated
/// value set re-listed in the order this service lists that set in
/// ([`FilterName::VALUE_SET_ORDER`]).
///
/// Needed because a violation found at the constraint boundary reads its value set
/// off the SCHEMA, so it arrives listed in the model's declaration order, while
/// the order a refusal states is the service's own. Violations are matched by the
/// value SET they name, so the re-listing reaches every enum member of every
/// request shape at any depth and from either refusal path — the boundary's walk
/// and this handler's own checks alike — and a value set this service publishes no
/// order for is stated exactly as it was found.
fn as_stated(violation: &Violation) -> Violation {
    let ViolationKind::EnumValue(allowed) = &violation.kind else {
        return violation.clone();
    };
    match stated_value_set(allowed) { ... }
}

/// The order this service lists `allowed` in, when `allowed` is a value set one of
/// its enums closes; `None` for any other set.
fn stated_value_set(allowed: &[String]) -> Option<Vec<String>> {
    let allowed: BTreeSet<&str> = allowed.iter().map(String::as_str).collect();
    [
        member_strings(FilterName::VALUE_SET_ORDER),
        member_strings(MatchOption::VALUE_SET_ORDER),
    ]
```

It is applied to every violation before rendering — src/ops/list_recommended_actions.rs:292-296:
```
    let stated: Vec<Violation> = violations
        .iter()
        .take(MAX_VIOLATIONS)
        .map(as_stated)
        .collect();
```

The SECOND copy of the same ordering rule — src/ops/list_recommended_actions.rs:667-682:
```
        let key = FilterName::from_wire(&action_filter.key);
        if key.is_none() {
            violations.push(enum_violation(
                filter_member_path(index, "key"),
                &action_filter.key,
                member_strings(FilterName::VALUE_SET_ORDER),
            ));
        }
        let match_option = MatchOption::from_wire(&action_filter.match_option);
        if match_option.is_none() {
            violations.push(enum_violation(
                filter_member_path(index, "matchOption"),
                &action_filter.match_option,
                member_strings(MatchOption::VALUE_SET_ORDER),
            ));
        }
```

The orders themselves, held once in the state module — src/state.rs:209 `pub const VALUE_SET_ORDER: &'static [Self] = &[Self::Feature, Self::Type, Self::Severity];` and src/state.rs:216 `pub const VALUE_SET_ORDER: &'static [Self] = &[Self::NotEquals, Self::Equals];`

Why the `compile_filters` copy is never the one observed: the boundary seam refuses these members ahead of the handler — src/service.rs:96-99: "the framework validates every modelled constraint — `ActionFilter$key` and `$matchOption` are enum shapes, `FilterValues` has a minimum length, `MaxResults` a range — BEFORE a handler runs", and `compile_filters`' own doc admits it, src/ops/list_recommended_actions.rs:643-647: "`ActionFilter$key` and `$matchOption` target enum shapes, so an unmodelled member of either is normally refused before this handler runs (by the constraint boundary ...); the checks here are the backstop".

Tests that cover the order and must stay green unchanged: tests/all/validation_message_wording.rs:54 `const FILTER_NAME_SET: &str = "[FEATURE, TYPE, SEVERITY]";` and :61 `const MATCH_OPTION_SET: &str = "[NOT_EQUALS, EQUALS]";`, asserted over every enum-refusal case (tests/all/validation_message_wording.rs:198-336 and :607-752, all of which reach the boundary path), plus tests/all/validation_message_wording.rs:888-939 `the_stated_value_set_is_a_re_ordering_of_the_published_members`, which pins that `VALUE_SET_ORDER` is a permutation of `ALL` and differs from it for both enums.

## Steps to Reproduce

1. Read src/ops/list_recommended_actions.rs:329-354: `as_stated` re-lists any `ViolationKind::EnumValue` whose member set equals `FilterName`'s or `MatchOption`'s into that enum's `VALUE_SET_ORDER`.
2. Read src/ops/list_recommended_actions.rs:292-296: `field_validation_failed` maps `as_stated` over every violation, from either refusal path, before building the message and the `fieldList`.
3. Read src/ops/list_recommended_actions.rs:667-682: `compile_filters` already hands `member_strings(FilterName::VALUE_SET_ORDER)` / `member_strings(MatchOption::VALUE_SET_ORDER)` to `enum_violation`, so the same ordering rule is written a second time.
4. Observe the second copy is unobservable: `stated_value_set` matches by SET equality (line 345-353), so an already-ordered set is returned unchanged, and src/service.rs:96-99 plus src/ops/list_recommended_actions.rs:643-647 state that the boundary refuses an unmodelled `key`/`matchOption` before `compile_filters` runs at all.
5. Replace the two `VALUE_SET_ORDER` arguments at lines 672 and 680 with `FilterName::ALL` / `MatchOption::ALL` (the model's declared set, as the boundary's schema-read violations carry it) and re-run `tests/all/validation_message_wording.rs`: every assertion on `FILTER_NAME_SET` / `MATCH_OPTION_SET` still passes, proving the ordering rule only needs to live in `as_stated`.
