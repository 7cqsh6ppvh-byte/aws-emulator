Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: 0bc879de699afce18ca0a0b48d76aa47b4d6bcbc

# State the "a present AttributeValue must carry 1..N entries" rule once: UpdateUser's entries() and extensions() carry two copies of it

_Filed: 2026-12-06T00:53:04Z_
_Operation: UpdateUser | Class: maintainability_

> _Note: this issue was identified against the code base at commit `0bc879de699afce18ca0a0b48d76aa47b4d6bcbc`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`update_user.rs` decodes two kinds of container-valued attribute: the multi-valued list attributes (`emails`, `phoneNumbers`, `addresses`, `roles`, `photos`) through `entries()`, and the `Extensions` map through `extensions()`. Both apply the SAME rule — when the operation does carry an `AttributeValue`, the container must hold between 1 and the modelled maximum number of entries, because the model gives each of these members a minimum length of 1 and removal is the valueless operation — and both implement that rule themselves: the identical `!(1..=max).contains(&len)` branch and the identical refusal sentence, built from the same template with the same `path`, count and `max`.

Because the rule is written out twice, the two copies can drift: a change to the bound check, or to the sentence a caller is refused with, applied at one of the two sites silently leaves the other door of the same operation answering differently for the same class of request. One helper taking (`path`, observed length, `max`) would state the branch and the sentence once, with `entries()` passing the list member's modelled maximum and `extensions()` passing `crate::state::MAX_EXTENSIONS_PER_USER` exactly as they do today. Both responses — status, code and message — stay byte-identical, so every existing test row keeps passing unchanged.

No behavioural impact: this is purely the one-rule-one-place concern the crate's own state module states for itself ("so the operation files agree on one implementation of each instead of carrying a copy apiece that can drift", state.rs:8-10).

## Evidence

Copy 1 — the multi-valued list attributes, services/service-com-amazonaws-identitystore-awsidentitystore/src/ops/update_user.rs:798-804:
```rust
    if !(1..=max).contains(&items.len()) {
        return Err(format!(
            "the AttributeValue for {path} carries {} entries, outside the 1..{max} \
             the model allows: omit the AttributeValue to remove the attribute",
            items.len()
        ));
    }
```
whose own doc states the rule, update_user.rs:765-769:
```rust
/// An absent value or a `null` leaves the attribute with no entries, which is how it
/// is reported absent. `max` is the modelled maximum length of the member being set,
/// and the model gives each of them a MINIMUM of 1, so an array must carry between one
/// and `max` entries: an empty one is refused, and removal is what the valueless
/// operation is for.
```

Copy 2 — the `Extensions` map, services/service-com-amazonaws-identitystore-awsidentitystore/src/ops/update_user.rs:851-858:
```rust
    let max = crate::state::MAX_EXTENSIONS_PER_USER;
    if !(1..=max).contains(&entries.len()) {
        return Err(format!(
            "the AttributeValue for {path} carries {} entries, outside the 1..{max} \
             the model allows: omit the AttributeValue to remove the attribute",
            entries.len()
        ));
    }
```
whose own doc names the rule as the shared one it nevertheless re-implements, update_user.rs:830-834:
```rust
/// An absent value or a `null` leaves the user with no extensions, which is how the
/// member is reported absent. The model gives `Extensions` a length of 1..10, so a map
/// the request DOES carry holds between one and [`crate::state::MAX_EXTENSIONS_PER_USER`]
/// entries: an empty object is refused, and removal is what the valueless operation is
/// for — the same rule the multi-valued attributes above are held to.
```
("the same rule the multi-valued attributes above are held to" — and it is spelled out again rather than called.)

The crate's own stated preference for one implementation per rule, services/service-com-amazonaws-identitystore-awsidentitystore/src/state.rs:8-10:
```rust
//! record-to-modelled-shape conversions, the list cursor codec and the modelled
//! failures — so the operation files agree on one implementation of each instead of
//! carrying a copy apiece that can drift.
```

Test coverage that pins both copies' responses (so a consolidation is verifiable without changing any expectation):
- services/service-com-amazonaws-identitystore-awsidentitystore/tests/all/update_user_attributes.rs:815-835 — `an_invalid_operation_is_refused_and_changes_nothing`, rows "two phone numbers where the model allows one" and "four photos where the model allows three" (copy 1, upper bound);
- same file :863-866 — rows "an empty array where the model requires one entry" and "an empty array of photos" (copy 1, lower bound);
- same file :2857-2894 — `the_extensions_map_is_bounded_by_the_modelled_length`, "`User$Extensions` is `length 1..10`, so a request that would leave the user carrying an eleventh is refused" (copy 2, both bounds).

## Steps to Reproduce

1. Open services/service-com-amazonaws-identitystore-awsidentitystore/src/ops/update_user.rs and read `entries()` at lines 798-804: the bound check `!(1..=max).contains(&items.len())` and the refusal sentence "the AttributeValue for {path} carries {n} entries, outside the 1..{max} the model allows: omit the AttributeValue to remove the attribute".
2. Read `extensions()` in the same file at lines 851-858: the same `!(1..=max).contains(&entries.len())` check and the same sentence, with `max` taken from `crate::state::MAX_EXTENSIONS_PER_USER`.
3. Observe that the two sites share no helper — each formats the message itself — so editing either the bound check or the wording at one site leaves the other site of the same operation answering the old way.
4. Confirm the behaviour both sites produce is pinned by tests/all/update_user_attributes.rs:815-866 (list members, both bounds) and tests/all/update_user_attributes.rs:2857-2894 (the Extensions map, both bounds), so folding the rule into one helper must leave every response and every one of those rows unchanged.
