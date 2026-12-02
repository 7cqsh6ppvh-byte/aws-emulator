Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: d17fcaa5f351d2dd60df6e53592e4bb8060d3162

# filter::parse stores an expression whose clause dataset belongs to the other entity than its subject — a filter no operation can ever apply, which parse and register_filter both say cannot be stored

_Filed: 2026-12-02T19:47:02Z_
_Operation: GetRecommendations | Class: validation_

> _Note: this issue was identified against the code base at commit `d17fcaa5f351d2dd60df6e53592e4bb8060d3162`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

This crate states one rule twice for filter-expression validation: an expression the runtime could not apply is refused where the FILTER IS CREATED, never at inference time. `filter::parse`'s doc says "the real service validates the expression when the filter is CREATED, so a stored filter is always one this evaluator can apply", and `register_filter`'s doc says "an expression the runtime could not apply is refused where the filter is created — never at inference time, and never by quietly filtering nothing". `parse` already enforces that rule for three independent sub-rules: the subject slot, the `$placeholder` name (held to what a `filterValues` key can carry), and the ordering-comparison literal (`orderable`, whose own doc is "Checked where the expression is parsed, so a filter whose own text carries such a comparison is refused when it is CREATED rather than stored as a clause nothing can satisfy").

The one pairing `parse` does not check is the expression's SUBJECT against its clauses' DATASETS. `Parser::clause` only requires the dataset to be one of the four `CLAUSE_DATASETS`; nothing ties it to the entity the subject names. So `INCLUDE ItemID WHERE Actions.CHANNEL IN ("App")` (and the mirror, `EXCLUDE ActionID WHERE Items.GENRE IN ("Comedy")`, plus the two interaction-dataset crossings `ItemID`×`Action_Interactions` and `ActionID`×`Interactions`) parses, and `register_filter` stores it.

No operation of this service can ever apply such a stored filter, because `bind` refuses both halves of the crossing:
* `GetRecommendations` / `GetPersonalizedRanking` call `bind_filter(..., Entity::Items, ...)`. For `INCLUDE ItemID WHERE Actions.CHANNEL ...` the subject test passes, then the dataset test fails (`Actions` is neither `Entity::Items.dataset()` = `Items` nor `.interaction_dataset()` = `Interactions`) -> 400 "the filter applies to the Actions dataset, which does not describe the Items this operation recommends".
* `GetActionRecommendations` calls `bind_filter(..., Entity::Actions, ...)`. The same filter fails the subject test -> 400 "the filter selects items, which is not the actions this operation recommends".

The result is a filter resource that is created successfully and is permanently dead: every inference request naming it is `InvalidInputException` 400, which is exactly the "refused at inference time" outcome `register_filter`'s doc rules out, and exactly the "stored expression nothing can apply" outcome `parse`'s doc rules out. The check the fix needs is the one `bind` already performs, through helpers the crate already owns on the subject's own `Entity` (`Entity::dataset`, `Entity::interaction_dataset`) — `parse` holds the subject entity in hand at the moment it parses each clause and simply does not ask.

This is the same defect shape as the FIXED issue "The filter parser accepts a $placeholder name no filterValues key can carry, so the expression is stored and fails at inference time instead of at create" (20261122T162139Z-personalize-runtime-getactionrecommendations-validation--r2): one more element of the grammar whose unsatisfiability is decidable from the expression alone but is deferred to inference.

## Evidence

The rule, stated at the parser — services/service-com-amazonaws-personalizeruntime-amazonpersonalizeruntime/src/state/filter.rs:735-744:
```
/// Parse a `filterExpression`.
///
/// `Err` carries a message naming what was wrong, for the caller that registered the
/// filter: the real service validates the expression when the filter is CREATED, so a
/// stored filter is always one this evaluator can apply. EVERY element of the grammar
/// is checked here, the subject included: the slot admits the two identifiers the
/// language defines and nothing else, so a stored expression always names the entity it
/// selects — and so is the `$placeholder` slot, which admits the parameter names a
/// request's `filterValues` can bind and nothing else ([`bindable_parameter`]), so a
/// stored expression is one some request can satisfy.
```
and at the seam that stores it — src/state.rs:1246-1250:
```
/// Register a filter, validating its expression the way `CreateFilter` does.
///
/// `Err` carries the parse error, so an expression the runtime could not apply is
/// refused where the filter is created — never at inference time, and never by
/// quietly filtering nothing.
```
The precedent `parse` already applies for the same reason — src/state/filter.rs:717-733:
```
/// `Err` when a clause orders `dataset`.`column` against a literal that names no
/// number.
///
/// Checked where the expression is parsed, so a filter whose own text carries such a
/// comparison is refused when it is CREATED rather than stored as a clause nothing can
/// satisfy. A `$placeholder` operand is checked where a request binds it ([`bind`]).
fn orderable(dataset: &str, column: &str, predicate: &Predicate) -> Result<(), String> {
```
What `parse` actually checks about a clause's dataset — src/state/filter.rs:550-561 (the subject entity is never consulted):
```
    fn clause(&mut self) -> Result<Clause, String> {
        let qualified = self.word("a <Dataset>.<COLUMN> reference")?;
        let (dataset, column) = qualified.split_once('.').ok_or_else(|| {
            format!("filter expression expected a <Dataset>.<COLUMN> reference, found '{qualified}'")
        })?;
        if !CLAUSE_DATASETS.contains(&dataset) {
            return Err(format!(
                "filter expression references the {dataset} dataset; a filter expression reads \
                 the {} datasets",
                CLAUSE_DATASETS.join(", ")
            ));
        }
```
The pairing `bind` performs instead, at INFERENCE time, with both refusals — src/state/filter.rs:907-935:
```
pub fn bind(
    expression: &FilterExpression,
    entity: Entity,
    filter_values: Option<&HashMap<String, String>>,
) -> Result<BoundFilter, String> {
    if expression.subject != entity {
        return Err(format!(
            "the filter selects {}, which is not the {} this operation recommends",
            expression.subject.subject(),
            entity.subject()
        ));
    }
    let mut clauses: Vec<(Combinator, BoundClause)> = Vec::new();
    for (combinator, clause) in &expression.clauses {
        let source = if clause.dataset == entity.dataset() {
            ClauseSource::Entity
        } else if clause.dataset == entity.interaction_dataset() {
            ClauseSource::Interactions
        } else {
            return Err(format!(
                "the filter applies to the {} dataset, which does not describe the {} this \
                 operation recommends",
                clause.dataset,
                entity.dataset()
            ));
        };
```
The helpers that decide it are the subject's own, so the check is decidable from the expression alone — src/state/filter.rs:112-127:
```
    pub fn dataset(self) -> &'static str {
        match self {
            Self::Items => DATASET_ITEMS,
            Self::Actions => DATASET_ACTIONS,
        }
    }

    pub fn interaction_dataset(self) -> &'static str {
        match self {
            Self::Items => DATASET_INTERACTIONS,
            Self::Actions => DATASET_ACTION_INTERACTIONS,
        }
    }
```
The inference path that reaches `bind` for `GetRecommendations` — src/ops/get_recommendations.rs:337-344:
```
        let request_filter = guard
            .bind_filter(
                registry::present(input.filter_arn.as_deref()),
                Entity::Items,
                input.filter_values.as_ref(),
                INVALID_ARN_WORDING,
            )
            .map_err(deny)?;
```
Test coverage: the crossed expressions are stored and then refused at inference time, pinned in `tests/all/filter_subject.rs`. The suite builds every (subject, clause dataset) combination including the two crossings and asserts storage succeeds — filter_subject.rs:296-300:
```
                assert_eq!(
                    registry::register_filter(engine, &arn, expression.clone()),
                    Ok(true),
                    "case {expression:?}: the expression is well formed and must be stored"
                );
```
and then asserts the 400 at request time — filter_subject.rs:338-352:
```
            if *clause_entity != operation.entity {
                // The subject agrees, so the refusal is the one the clause's dataset
                // earns: it cannot be evaluated against this entity's attributes.
                let refusal = emulator.refusal(operation.route, body).await;
                assert_eq!(
                    (refusal.status, refusal.code.as_str()),
                    (400, "InvalidInputException"),
```
The test's stated reason is only that the expression is "well formed" (grammatically), which is true and says nothing about applicability — the property `parse`:739 and `register_filter`:1248-1250 claim. No test registers a crossed expression and then applies it successfully, because none can.

## Steps to Reproduce

1. Read src/state/filter.rs:735-744 and src/state.rs:1246-1250: the crate states that a stored filter is always one the evaluator can apply, and that an expression the runtime could not apply is refused at create time, never at inference time.
2. Read src/state/filter.rs:550-561: `Parser::clause` validates only that the dataset is one of the four `CLAUSE_DATASETS`; it never compares it against the entity the expression's own subject names.
3. Call `registry::register_filter(engine, "arn:aws:personalize:us-east-1:000000000000:filter/crossed", "INCLUDE ItemID WHERE Actions.CHANNEL IN (\"App\")")` — it answers `Ok(true)` and the filter is stored (pinned by tests/all/filter_subject.rs:296-300).
4. POST /recommendations against an ACTIVE USER_PERSONALIZATION campaign with that `filterArn`: src/ops/get_recommendations.rs:337-344 -> `bind_filter(..., Entity::Items, ...)` -> src/state/filter.rs:924-935 answers 400 InvalidInputException "the filter applies to the Actions dataset, which does not describe the Items this operation recommends".
5. POST /personalize-ranking with the same `filterArn`: same 400 (the handler also binds with `Entity::Items`).
6. POST /action-recommendations against a PERSONALIZED_ACTIONS campaign with the same `filterArn`: src/state/filter.rs:912-918 answers 400 InvalidInputException "the filter selects items, which is not the actions this operation recommends".
7. Conclude: the stored filter can be applied by NO operation of this service, so it is an expression "the runtime could not apply" that was stored anyway and is refused only at inference time — both outcomes the quoted docs at filter.rs:739 and state.rs:1248-1250 rule out, and the same deferral the crate already closed for `$placeholder` names and for ordering literals (filter.rs:717-733).
