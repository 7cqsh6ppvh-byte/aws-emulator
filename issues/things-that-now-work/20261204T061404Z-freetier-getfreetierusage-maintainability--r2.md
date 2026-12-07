Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: 0279bf449957e7c5056cc0a2ad19282b9f144f5a

# The "resolve a member's declared facts by the name its dotted path ends in, across request_shapes()" rule is implemented three times in service/validation.rs

_Filed: 2026-12-04T06:14:04Z_
_Operation: GetFreeTierUsage | Class: maintainability_

> _Note: this issue was identified against the code base at commit `0279bf449957e7c5056cc0a2ad19282b9f144f5a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`src/service/validation.rs` needs, in three places, the same resolution rule: take the LAST segment of the dotted member path a `Violation`/handler re-check carries, scan every shape a request of this service can carry (`request_shapes()`), match a member whose `path::member(<smithy name>)` equals that segment, unwrap the `ElementConstraintsTrait` wrapper where the facts live for a collection member, and refuse to guess when the name resolves ambiguously. That rule is written out three times — `declares_a_collection` (the shape KIND reader, rule 5), `element_constraints` (the element-requirements reader, rule 4) and `declared_enum_values` (the value-set reader, rule 8) — and the module's own docs state outright that the three do the same thing "the same way". The copies have already diverged in how they walk and in how they answer the one ambiguity question, and only two of the three carry a model-derived guard test, so a fourth reader (or a model change) can silently make one copy answer a member differently from its siblings. Folding the walk into ONE resolver that answers "the member schemas this path's last segment names", with each reader's own fact extraction and its own ambiguity answer layered on top, leaves every response and every existing test unchanged.

## Evidence

Three copies of the one walk, in `services/service-com-amazonaws-freetier-awsfreetierservice/src/service/validation.rs`:

(1) 443-451:
```
fn declares_a_collection(member_path: &str) -> bool {
    let name = member_path.rsplit('.').next().unwrap_or(member_path);
    let mut declared = false;
    for shape in request_shapes() {
        for member in shape.members() {
            if !member
                .member_name()
                .is_some_and(|spelled| path::member(spelled) == name)
```
(2) 652-666:
```
fn element_constraints(list_path: &str) -> Option<Vec<String>> {
    let name = list_path.rsplit('.').next()?;
    let mut resolved: Option<Vec<String>> = None;
    for shape in request_shapes() {
        let Some(traits) = shape
            .members()
            .iter()
            .find(|member| {
                matches!(member.shape_type(), ShapeType::List)
                    && member
                        .member_name()
                        .is_some_and(|declared| path::member(declared) == name)
            })
```
(3) 695-704:
```
pub(crate) fn declared_enum_values(member_path: &str) -> Option<&'static [&'static str]> {
    let name = member_path.rsplit('.').next()?;
    let mut resolved: Option<&'static [&'static str]> = None;
    for shape in request_shapes() {
        for member in shape.members() {
            if !member
                .member_name()
                .is_some_and(|declared| path::member(declared) == name)
```

The crate itself states that this is ONE rule written three times — validation.rs:434-438: "Read where the boundary walk reads a member's facts, exactly as [`element_constraints`] and [`declared_enum_values`] read theirs, and resolved the same way: by the member NAME the path ends in, across every shape a request of this service carries ([`request_shapes`])"; and validation.rs:689-694: "The counterpart of [`element_constraints`] for a value set, resolved the same way and for the same reason ... A member name two request shapes declare with DIFFERENT value sets is refused here rather than guessed at, exactly as [`element_constraints`] refuses one."

The copies have already drifted: (2) only looks at members whose `shape_type()` is `ShapeType::List` and stops at the first match per shape (`.find`), while (1) and (3) scan every member of every shape; and the "two shapes declare this name" answer differs — (1) "return false" on the FIRST non-collection match (validation.rs:454-456) versus (2)/(3) `Some(first) if *first != declared => return None` only on a CONFLICTING value (validation.rs:676-680, 722-726).

Test coverage that must stay green and unchanged: `src/service/validation.rs` tests `every_request_member_resolves_the_kind_the_model_declares` (validation.rs:1229, drives `declares_a_collection` from the model) and `every_constrained_list_member_of_the_model_resolves_its_element_constraints` (validation.rs:1287, drives `element_constraints` from the model); on the wire, `tests/all/enum_value_set_wording.rs:452` `a_filter_dimension_outside_its_enumerated_type_is_refused_in_one_wording` and `tests/all/enum_value_set_wording.rs:522` `a_filter_match_option_outside_its_enumerated_type_is_refused_in_one_wording` (the only coverage of `declared_enum_values`, which — unlike its two siblings — has no model-derived guard test of its own), plus `tests/all/validation_message_rules.rs:486` `a_list_of_enumerated_elements_is_stated_at_the_list_member_too`.

## Steps to Reproduce

1. Open services/service-com-amazonaws-freetier-awsfreetierservice/src/service/validation.rs and read `declares_a_collection` (line 443), `element_constraints` (line 652) and `declared_enum_values` (line 695) side by side: each re-derives `name` from the last dotted path segment, re-iterates `request_shapes()`, and re-writes the same `member.member_name().is_some_and(|d| path::member(d) == name)` comparison.
2. Read the doc comments at validation.rs:434-438 and validation.rs:689-694, which state that all three resolve a member "the same way", confirming the three are copies of one rule rather than three different rules.
3. Compare the three ambiguity answers (validation.rs:454-456 against validation.rs:676-680 and validation.rs:722-726) and the member filter (only (2) restricts to `ShapeType::List`) to see the drift already present between the copies.
4. Note that `GetFreeTierUsage`'s handler reaches the third copy directly — src/ops/get_free_tier_usage.rs:555-558 and 576-580 call `crate::service::validation::declared_enum_values(..)` for `filter.dimensions.key` and `filter.dimensions.matchOptions` — while `GetAccountActivity`'s re-check (src/ops/get_account_activity.rs:186-190) reaches the other two through `outside_declared_constraints` -> `message` -> `stated_clauses`.
5. Confirm the named tests above cover all three readers, so folding the shared walk into one resolver can be done with every response byte and every test assertion unchanged.
