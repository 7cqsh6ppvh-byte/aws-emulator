Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 42b20ee1f3c5b8a4fbf57eecae84e1e37deffd47

# An entityList element that a later element with the same identifier supersedes is still converted, so its attributes/parents/tags can refuse the whole call

_Filed: 2026-12-05T09:02:05Z_
_Operation: IsAuthorized | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `42b20ee1f3c5b8a4fbf57eecae84e1e37deffd47`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`EntitiesDefinition$entityList` makes a repeated `identifier` a SUCCESS path on which only the LAST element given for that identifier takes part. The crate implements that for the entity STORE it builds and for the capacity the member is weighed against, but not for the per-element conversion: `entities_to_cedar_json` walks EVERY element of the list and propagates the first conversion failure, including one raised by an element whose identifier a later element supersedes.

So a list whose collapsed store is perfectly within bounds — and whose surviving entity is well formed — is answered 400 `ValidationException` because of a member of an element that, by the quoted rule, is not processed at all. The refusal even names the superseded element's own position (`/entities/entityList/0/attributes`), i.e. a part of the request the service has just said it ignores.

The same function already draws the distinction correctly one branch earlier: the capacity is weighed against `at.len()` (the distinct identifiers) precisely so that "the elements a repeated identifier supersedes … are not charged against it". The collection-length and nesting-depth checks inside `entity_item_members_to_cedar_json` are not given the same treatment, so the two halves of one rule disagree inside one function.

This reaches every operation that takes an `entities` member — `IsAuthorized`, `BatchIsAuthorized`, `IsAuthorizedWithToken`, `BatchIsAuthorizedWithToken` — because all four call the same conversion; `IsAuthorized` is named here as the first caller.

## Evidence

The modelled rule, `smithy_query(query="doc", shape="EntitiesDefinition", member="entityList")`:

  "If you include multiple entities with the same `identifier`, only the last one is processed in the request."

The crate quotes that same sentence at `src/state/cedar.rs:1571-1573`:

    // The list is keyed by `identifier`: repeating one identifier is a
    // SUCCESS path on which only the LAST entity given for it is processed
    // (`smithy_query(query="shape", shape="EntitiesDefinition")`, member

and states the consequence it drew from it at `src/state/cedar.rs:1549-1554`:

    /// What that capacity weighs is the entity STORE the request builds, never the
    /// number of elements the caller wrote: for the `entityList` arm the store is the
    /// set of DISTINCT identifiers the list names, so the elements a repeated
    /// identifier supersedes — a documented success path — are not charged against
    /// it, and the count a refusal reports is the number of entities the store would
    /// hold.

The capacity half honours it, `src/state/cedar.rs:1595-1597`:

            if at.len() > capacity {
                return Err(too_many(at.len()));
            }

The conversion half does not — EVERY element is converted and the first failure aborts the request, `src/state/cedar.rs:1598-1612`:

            // One slot per identifier, in the order the list first names it, each
            // filled by every element carrying that identifier in turn — so the
            // element the request gave LAST is the one left standing.
            let mut out: Vec<serde_json::Value> = vec![serde_json::Value::Null; at.len()];
            for (index, item) in items.iter().enumerate() {
                let identifier = (
                    item.identifier.entity_type.as_str(),
                    item.identifier.entity_id.as_str(),
                );
                let entity = entity_item_to_cedar_json(item, index)?;
                if let Some(slot) = at.get(&identifier).and_then(|&slot| out.get_mut(slot)) {
                    *slot = entity;
                }
            }

The checks that can fail for a superseded element, `src/state/cedar.rs:1659-1689`:

        if let Some(given) = item.attributes.as_ref() {
            let path = paths::ENTITY_ITEM_ATTRIBUTES;
            check_len(given.len(), path)?;
    …
            check_len(given.len(), paths::ENTITY_ITEM_PARENTS)?;
    …
            check_len(given.len(), path)?;

and `src/state/cedar.rs:1349-1357`, which turns that into the 400:

    fn check_len(len: usize, path: &str) -> Result<(), InvalidInput> {
        if len > MAX_COLLECTION_LEN {
            return Err(InvalidInput::new(
                path,
                format!("it carries {len} elements, more than the {MAX_COLLECTION_LEN} allowed"),

The refusal is re-rooted at the superseded element's own position, `src/state/cedar.rs:1635-1641`:

    fn entity_item_to_cedar_json(
        item: &EntityItem,
        index: usize,
    ) -> Result<serde_json::Value, InvalidInput> {
        entity_item_members_to_cedar_json(item)
            .map_err(|invalid| invalid.within_list_element(paths::ENTITY_LIST, index))

The caller, `src/ops/is_authorized.rs:217-221`:

        let entities = crate::state::cedar::entities_to_cedar_json(
            input.entities.as_ref(),
            crate::state::cedar::MAX_ENTITIES_PER_REQUEST,
        )
        .map_err(invalid)?;

The model puts no `@length` on the map that is checked, so an over-long one reaches the handler rather than the boundary validator — `smithy_query(query="shape", shape="EntityAttributes")` reports `{"type": "map", "key": "String", "value": "AttributeValue"}` with no length constraint.

Test coverage: `tests/all/repeated_entity_identifiers.rs:16-22` pins only the capacity half of the rule —

    //! The same rule decides what an operation's `entities` CAPACITY is weighed
    //! against: the bound is stated over the entity store the member builds, so a list
    //! is measured by the distinct identifiers it names and the elements its repeats
    //! supersede are not charged against it —
    //! [`the_entities_capacity_weighs_the_collapsed_store_and_not_the_elements_sent`]

No row of that suite sends a superseded element whose own attributes, parents or tags break a bound, so nothing pins the behaviour described here and no comment in the crate states a reason for treating the two halves differently.

## Steps to Reproduce

1. CreatePolicyStore(validationSettings={mode: "OFF"}).
2. CreatePolicy(definition={static: {statement: 'permit(principal, action, resource) when { principal has level && principal.level == "admin" };'}}).
3. Call IsAuthorized with policyStoreId, principal={entityType:"User", entityId:"alice"}, action={actionType:"Action", actionId:"view"}, resource={entityType:"Photo", entityId:"p"}, and entities={entityList: [ {identifier:{entityType:"User", entityId:"alice"}, attributes: <a map of 1001 distinct keys, each {"string": "x"}>}, {identifier:{entityType:"User", entityId:"alice"}, attributes: {"level": {"string": "admin"}}} ]}.
4. The collapsed entity store holds ONE entity (`User::"alice"` with `level=admin`), well inside the capacity, and the surviving element is well formed — so by `entityList`'s documented rule only that last element is processed and the call should evaluate to ALLOW.
5. Observe instead HTTP 400 ValidationException whose fieldList names `/entities/entityList/0/attributes` — a member of the element the service has already said it does not process.
6. Repeat with the 1001-element map replaced by a 1001-entry `parents` list, by a 1001-key `tags` map, or by a value nesting more than MAX_VALUE_DEPTH levels, on the superseded element only: each refuses the whole call the same way.
7. Repeat the same body against BatchIsAuthorized, IsAuthorizedWithToken and BatchIsAuthorizedWithToken: all four route through entities_to_cedar_json and answer the same refusal.
