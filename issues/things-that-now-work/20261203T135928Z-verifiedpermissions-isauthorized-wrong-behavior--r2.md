Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: d424d637fbd509e550f754ec314b5a0f83d897ff

# The entities capacity is weighed against the RAW entityList length, not the entity set it collapses to, so a list whose repeats bring it inside the bound is still refused

_Filed: 2026-12-03T13:59:28Z_
_Operation: IsAuthorized | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `d424d637fbd509e550f754ec314b5a0f83d897ff`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`entities_to_cedar_json` is the one conversion every authorization operation's `entities` member goes through (`IsAuthorized`, `BatchIsAuthorized`, `IsAuthorizedWithToken`, `BatchIsAuthorizedWithToken`). For the modelled `entityList` arm it does two things: it COLLAPSES repeated identifiers onto the entity given last — the documented success path — and it refuses a set past `capacity`.

The two steps disagree about WHAT is counted. The arm-specific check at `cedar.rs:1575` weighs `items.len()`, the raw number of list elements the caller sent, while the generic check seven lines later at `cedar.rs:1585` weighs `count`, the number of entities the collapsed store actually holds. The function's own doc sentence states the second reading, not the first.

So a request whose `entityList` carries `capacity + 1` elements of which two share one `identifier` builds an entity store of exactly `capacity` entities — inside the bound by the rule the function documents, and accepted by the generic check — yet is refused 400 by the raw-length check, with a message that reports a count of entities the request does not carry. Collapsing is specified as a success path, so the elements the collapse discards must not be charged against a capacity that is stated over the entity store.

The raw-length check is also the only thing the generic check can never add: after the collapse, `count <= items.len()` always, so `cedar.rs:1585` is reachable only for the `cedarJson` arm. The two checks are therefore two different rules wearing one constant.

## Evidence

The model makes the repeat a SUCCESS path, keyed by the identifier — `smithy_query(query="doc", shape="EntitiesDefinition", member="entityList")`:

  "If you include multiple entities with the same `identifier`, only the last one is processed in the request."

The crate states the bound over the resulting entity store, not over the elements sent — services/service-com-amazonaws-verifiedpermissions-verifiedpermissions/src/state/cedar.rs:1529-1534:

  "/// Refuses a set past `capacity`: an authorization call is evaluated in-process,
   /// so the entity store it carries is capped — at the capacity the CALLING
   /// operation's own documentation states for its `entities` member"

and it says the repeats take no part in the decision — cedar.rs:1523-1525:

  "/// The modelled `entityList` arm is keyed by `identifier`, so a list that names
   /// one identifier more than once is accepted and collapsed onto the entity given
   /// for that identifier LAST; the earlier ones take no part in the decision."

But the code charges the discarded elements anyway — cedar.rs:1561-1587 (both sides of the inconsistency, in one function):

  1561  for (index, item) in items.iter().take(capacity + 1).enumerate() {
  1562      let entity = entity_item_to_cedar_json(item, index)?;
  ...
  1567      match at.get(&identifier) {
  1568          Some(&seen) => out[seen] = entity,
  ...
  1575  if items.len() > capacity {
  1576      return Err(too_many(items.len()));
  1577  }
  1578  serde_json::Value::Array(out)
  ...
  1584  let count = value.as_array().map_or(0, Vec::len);
  1585  if count > capacity {
  1586      return Err(too_many(count));
  1587  }

The refusal text itself names entities, not list elements — cedar.rs:1539-1547:

  "it carries {count} entities, more than the {capacity} an authorization request may carry"

The capacities are `MAX_ENTITIES_PER_REQUEST` (cedar.rs:93) for the single-request operations and `MAX_ENTITIES_PER_BATCH` (cedar.rs:111) / `MAX_ENTITIES_PER_TOKEN_BATCH` (cedar.rs:125) for the batch ones; all three are passed in by the handler (`is_authorized.rs:217-221`, `batch_is_authorized.rs:259-263`, `is_authorized_with_token.rs:266-270`, `batch_is_authorized_with_token.rs:291-295`), so every one of the four operations inherits the raw-length reading.

Test coverage: tests/all/repeated_entity_identifiers.rs is the suite for the collapse (its header quotes the same model sentence at lines 5-9) and contains no row at or past the capacity — `grep -n 'MAX_ENTITIES|capacity' tests/all/repeated_entity_identifiers.rs` returns no match — so nothing in the suite pins the raw-length reading, and the capacity rows in tests/all/policy_validation.rs (which imports `MAX_ENTITIES_PER_REQUEST`, line 27) use lists with no repeated identifier.

## Steps to Reproduce

1. Create a policy store with validation OFF and one policy, e.g. `permit(principal, action, resource) when { principal has level && principal.level == "admin" };`.
2. Build an `IsAuthorized` request whose `entities.entityList` carries MAX_ENTITIES_PER_REQUEST + 1 = 101 elements, where the last element repeats the `identifier` (`entityType` + `entityId`) of the first and only the attribute value differs.
3. Observe: the call answers 400 ValidationException whose fieldList entry on `/entities` reads "it carries 101 entities, more than the 100 an authorization request may carry".
4. Note the contradiction: by the collapse the handler itself performs (cedar.rs:1567-1573), the entity store built from that list holds 100 distinct entities — the generic check at cedar.rs:1585 passes it — and the bound the function documents (cedar.rs:1529-1534) is on that store.
5. Send the same 101-element list to BatchIsAuthorized with `entities` capacity 200, using 201 elements with one repeat, for the same refusal on the batch path.
