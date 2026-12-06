Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 80aeeba263a625959afe87f5d1562655beeeaed6

# A schema column whose declared type the validator cannot read refuses every metadata record, instead of being left unjudged

_Filed: 2026-12-06T16:31:20Z_
_Operation: PutItems | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `80aeeba263a625959afe87f5d1562655beeeaed6`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`state/schema.rs` states twice that a column whose declared Avro type this module cannot judge is NOT judged, so that no record is refused for a rule the schema document does not state. `type_admits` honours that for an unrecognised type NAME (`_ => true`), but the rule is defeated one level up for a column whose declared type list comes out EMPTY: `declared_types` answers `Vec::new()` for every `type` member it cannot read (absent, a number/null, an empty array, or a nested object that itself has no `type`), and for such a column both decisions in `validate_properties` then answer "no":

* `SchemaColumn::admits_null()` is `self.types.iter().any(..)` over an empty list -> `false`, so a record that does not carry the column is refused `Schema validation failed with <column>: missing required attribute`;
* `SchemaColumn::admits(value)` is `self.types.iter().any(..)` over an empty list -> `false`, so a record that DOES carry a value for it is refused `Schema validation failed with <column>: type mismatch`.

So one unreadable field in a dataset's schema document makes the dataset refuse every metadata put with HTTP 400 and store nothing — the exact opposite of the stated "left unchecked rather than refused" rule, and a constraint the document never stated. The same code path serves all three metadata puts (`put_metadata_records` -> `schema::validate_properties`), so `PutUsers` and `PutActions` fail the same way; `PutItems` is the first handler that reaches it. No test covers an unreadable column type: every schema in `SCHEMA_CASES` declares `string`/`long`/`double`/union types only.

## Evidence

The stated rule, `services/service-com-amazonaws-personalizeevents-amazonpersonalizeevents/src/state/schema.rs:33-35`:
```
//! A column whose declared type this module cannot judge is not judged: the point is to
//! refuse what certainly does not fit, never to invent a constraint the document does not
//! state.
```
and again on `type_admits`, `src/state/schema.rs:114-116`:
```
/// Any other declared type — a nested record, an Avro type this emulator cannot judge — is
/// left unchecked rather than refused, so no record is rejected for a rule the document
/// does not state.
```
which that function implements for an unknown type name, `src/state/schema.rs:127`:
```
        _ => true,
```
But an unreadable `type` member yields NO type names at all, `src/state/schema.rs:158-167`:
```
fn declared_types(declared: Option<&Value>) -> Vec<String> {
    match declared {
        Some(Value::String(name)) => vec![name.clone()],
        Some(Value::Array(members)) => members ... .collect(),
        Some(Value::Object(object)) => declared_types(object.get("type")),
        _ => Vec::new(),
    }
}
```
and an empty list makes both predicates `false`, `src/state/schema.rs:95-104`:
```
    pub fn admits_null(&self) -> bool {
        self.types.iter().any(|declared| declared == "null")
    }
...
    pub fn admits(&self, value: &Value) -> bool {
        self.types
            .iter()
            .any(|declared| type_admits(declared, value))
    }
```
so the record is refused either way, `src/state/schema.rs:189-201`:
```
        match properties.and_then(|properties| property_value(properties, &column.name)) {
            None | Some(Value::Null) => {
                if !column.admits_null() {
                    return Err(missing_required_attribute_message(&column.name));
                }
            }
            Some(value) => {
                if !column.admits(value) {
                    return Err(property_type_mismatch_message(&column.name));
                }
            }
```
Reached from every metadata put: `src/state.rs:645-646` (`schema::validate_properties(&columns, properties.as_ref()).map_err(MetadataPutError::InvalidInput)?`), called from `src/ops/put_items.rs:190`, `src/ops/put_users.rs:189` and `src/ops/put_actions.rs:192`.

Test coverage: `tests/all/ingestion.rs:3218-3285 SCHEMA_CASES` only declares readable types (`{"name":"TIER","type":"string"}`, `{"name":"MEMBER_SINCE","type":"long"}`, `{"name":"PRICE","type":["null","double"]}`), so `tests/all/ingestion.rs:3315 a_metadata_record_is_validated_against_the_columns_of_its_datasets_schema` never exercises a column with no readable declared type.

## Steps to Reproduce

1. Seed an Items dataset the way `tests/all/ingestion.rs:3300 seed_dataset_with_schema` does, with the schema document `{"type":"record","name":"Items","fields":[{"name":"ITEM_ID","type":"string"},{"name":"TAGS","type":{"items":"string"}}]}` — the `TAGS` field's nested type object carries no `type` member, so `declared_types` answers an empty list for it.
2. POST /items with `{"datasetArn": "<that ARN>", "items": [{"itemId": "item-1", "properties": "{\"tags\":\"a|b\"}"}]}`.
3. Observe HTTP 400 `InvalidInputException` with `Schema validation failed with tags: type mismatch`, and nothing stored — although `schema.rs:33-35`/`114-116` say a column whose declared type the module cannot judge is left unchecked, so the record should have been accepted.
4. Repeat without the `tags` key (`properties` = `{"genre":"drama"}` or omitted): the same dataset now answers `Schema validation failed with tags: missing required attribute`, i.e. the unjudgeable column is treated as a REQUIRED column too, so no record can ever be put into that dataset.
5. Compare with a field declared with an unrecognised type NAME (`{"name":"TAGS","type":"bytes"}`): `type_admits`'s `_ => true` accepts the same records, which is the behaviour the module documents for both cases.
