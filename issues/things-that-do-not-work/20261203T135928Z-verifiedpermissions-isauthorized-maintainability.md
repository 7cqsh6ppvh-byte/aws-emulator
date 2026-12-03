Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: d424d637fbd509e550f754ec314b5a0f83d897ff

# The Cedar value grammar is converted twice — once for AttributeValue and once for CedarTagValue — although the two unions are member-for-member the same

_Filed: 2026-12-03T13:59:28Z_
_Operation: IsAuthorized | Class: maintainability_

> _Note: this issue was identified against the code base at commit `d424d637fbd509e550f754ec314b5a0f83d897ff`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`AttributeValue` and `CedarTagValue` are two generated unions with the same ten arms describing the same Cedar value grammar. The crate converts each to Cedar JSON in its own function, and the two bodies are the same logic written out twice: the same depth check, the same collection-length check on `set` and `record`, the same recursion one level deeper, the same `__entity` escape for an `entityIdentifier` and the same four `__extn` escapes for `ipaddr` / `decimal` / `datetime` / `duration`. Nothing distinguishes them but the union type being matched, so a rule added to one (a new arm, a different bound, a different escape) silently does not apply to the other — and an entity's `attributes` and its Cedar `tags` then grade the same submitted value differently.

The doc on the second function already states that it is the first one's rule, which is the admission that there is one rule here and two implementations of it.

This crate already owns the fix pattern for exactly this shape of duplication: `IdentityProviderDescription` + `DescribesIdentityProvider` in `ops/mod.rs` collapse `Configuration` and `UpdateConfiguration` — "two generated unions with the same members describing the same provider" — into one borrowed description so that "a rule added to one of them ... would not apply to the other" cannot happen. The same borrow-into-one-description seam applies here, so both unions reach one conversion.

The fix is behaviour-preserving: both functions already emit byte-identical JSON for identical input, so every response and every existing test stays unchanged.

## Evidence

The two copies, in services/service-com-amazonaws-verifiedpermissions-verifiedpermissions/src/state/cedar.rs:

  1356  pub fn attribute_value_to_cedar_json(
  1357      value: &AttributeValue,
  1358      depth: usize,
  1359      path: &str,
  1360  ) -> Result<serde_json::Value, InvalidInput> {
  1361      check_depth(depth, path)?;
  1362      Ok(match value {
  1363          AttributeValue::Boolean(b) => serde_json::Value::Bool(*b),
  ...
  1366          AttributeValue::Set(items) => {
  1367              check_len(items.len(), path)?;
  ...
  1370                  out.push(attribute_value_to_cedar_json(item, depth + 1, path)?);
  ...
  1385          AttributeValue::entityIdentifier(entity) => entity_ref_json(entity),
  1386          AttributeValue::Ipaddr(v) => extn_json("ip", v),
  1387          AttributeValue::Decimal(v) => extn_json("decimal", v),
  1388          AttributeValue::Datetime(v) => extn_json("datetime", v),
  1389          AttributeValue::Duration(v) => extn_json("duration", v),
  1390      })
  1391  }

  1393  /// One `CedarTagValue` as Cedar's JSON value form. Same value grammar, and the
  1394  /// same depth and length bounds, as [`attribute_value_to_cedar_json`].
  1395  pub fn tag_value_to_cedar_json(
  1396      value: &CedarTagValue,
  1397      depth: usize,
  1398      path: &str,
  1399  ) -> Result<serde_json::Value, InvalidInput> {
  1400      check_depth(depth, path)?;
  1401      Ok(match value {
  1402          CedarTagValue::Boolean(b) => serde_json::Value::Bool(*b),
  ...
  1405          CedarTagValue::Set(items) => {
  1406              check_len(items.len(), path)?;
  ...
  1409                  out.push(tag_value_to_cedar_json(item, depth + 1, path)?);
  ...
  1421          CedarTagValue::entityIdentifier(entity) => entity_ref_json(entity),
  1422          CedarTagValue::Ipaddr(v) => extn_json("ip", v),
  1423          CedarTagValue::Decimal(v) => extn_json("decimal", v),
  1424          CedarTagValue::Datetime(v) => extn_json("datetime", v),
  1425          CedarTagValue::Duration(v) => extn_json("duration", v),
  1426      })
  1427  }

The two unions are the same shape — `smithy_query(query="shape", shape="AttributeValue,CedarTagValue")` lists the identical arm set `boolean, entityIdentifier, long, string, set, record, ipaddr, decimal, datetime, duration` on both, with the same targets (`BooleanAttribute`, `EntityIdentifier`, `LongAttribute`, `StringAttribute`, `IpAddr`, `Decimal`, `DatetimeAttribute`, `Duration`) and the same constraints, differing only in the self-recursive `set`/`record` element shapes (`SetAttribute`/`RecordAttribute` vs `CedarTagSetAttribute`/`CedarTagRecordAttribute`).

Both copies are reached from one call site pair in the same function — cedar.rs:1627 (`attrs.insert(key.clone(), attribute_value_to_cedar_json(value, 1, path)?)`) and cedar.rs:1649 (`tags.insert(key.clone(), tag_value_to_cedar_json(value, 1, path)?)`) inside `entity_item_members_to_cedar_json`.

The crate's own stated pattern for collapsing twin generated unions — services/service-com-amazonaws-verifiedpermissions-verifiedpermissions/src/ops/mod.rs:449-458:

  "/// `CreateIdentitySource` carries a `Configuration` and `UpdateIdentitySource` an
   /// `UpdateConfiguration` — two generated unions with the same members describing
   /// the same provider — so without a common description each writer of
   /// [`crate::state::IdentitySourceConfiguration`] would carry its own translation
   /// and a rule added to one of them (a new member, a new refusal, a different
   /// default for an absent list) would not apply to the other. Both unions borrow
   /// into this one shape through [`DescribesIdentityProvider`]"

Tests that cover both copies and must stay unchanged: tests/all/validation_exception_contents.rs:283-293 ("The same rule on an entity's Cedar TAG map, whose values are a ...", sending `"tags": { "2024": entity_identifier_without_a_type() }`), tests/all/entities_exclude_action_entities.rs:336 (`json!({ "tags": { "class": { "string": "public" } } })`), tests/all/is_authorized_with_token.rs:1236 and :1278 (the same tag value through the token path), plus the `attributes` rows in tests/all/entity_list_refusal_pointers.rs and tests/all/repeated_entity_identifiers.rs.

## Steps to Reproduce

1. Read services/service-com-amazonaws-verifiedpermissions-verifiedpermissions/src/state/cedar.rs:1356-1391 and :1393-1427 side by side: the depth check, the `set`/`record` length check and recursion, the `entityIdentifier` escape and the four `extn_json` arms appear once in each.
2. Run `smithy_query(query="shape", shape="AttributeValue,CedarTagValue")` and confirm the two unions declare the identical arm set and constraints.
3. Confirm the admission in the second function's own doc at cedar.rs:1393-1394: "Same value grammar, and the same depth and length bounds, as [`attribute_value_to_cedar_json`]."
4. Compare with ops/mod.rs:446-699, where the crate already collapses `Configuration` and `UpdateConfiguration` into one `IdentityProviderDescription` for the same reason, and apply that seam here so both value unions borrow into one conversion.
5. Re-run tests/all/validation_exception_contents.rs, tests/all/entities_exclude_action_entities.rs and tests/all/is_authorized_with_token.rs: every response must be byte-identical.
