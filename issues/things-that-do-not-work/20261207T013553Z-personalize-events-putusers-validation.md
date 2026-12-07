Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: 16d01b303b70106aa8b64adf55a85b81d4ab68be

# Schema validation judges a column by the FIRST properties key that names it, so a second spelling of the same field escapes both schema rules

_Filed: 2026-12-07T01:35:53Z_
_Operation: PutUsers | Class: validation_

> _Note: this issue was identified against the code base at commit `16d01b303b70106aa8b64adf55a85b81d4ab68be`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The three metadata puts (`PutItems`, `PutUsers`, `PutActions`) validate each record's `properties` against the dataset's schema columns through `crate::state::put_metadata_records` -> `schema::validate_properties`. For each column the validator asks `property_value` for the value the record carries, and `property_value` takes the FIRST key of the map whose folded form names that column (`names_same_field`) and ignores every other key naming the same column.

The crate states that a properties key and a schema field are "TWO SPELLINGS of one name" (state.rs:116-122), i.e. a column is one field however the request spells it. A `properties` map is free-form JSON, so a record may legitimately carry two keys that fold to one field (`"MEMBER_SINCE"` and `"memberSince"`, `"TIER"` and `"tier"`). On such a record exactly one of them is judged and the other is accepted unjudged, then stored: a value whose JSON type the column does not hold, which the crate refuses with `InvalidInputException` (400) and stores nothing when sent alone, answers HTTP 200 and is persisted when a second spelling of the same column also carries an admissible value. The sibling rule in the same code path does the opposite with the same correspondence: `parse_properties` screens EVERY key of the map against the reserved catalog in a loop (state.rs:187-193), so no key naming a reserved field can hide behind another key naming the same field.

Because `serde_json::Map` is a `BTreeMap` here (no `preserve_order` anywhere in `Cargo.lock`), which of the two spellings is judged is decided by byte order of the keys, not by anything the caller stated — and the record is stored with BOTH keys, so the reader that `state.rs:135-136` says matches a stored record's column names with `names_same_field` can read back the value that was never validated.

`PutUsers` is the operation the repro below calls; `put_metadata_records` is shared, so `PutItems` and `PutActions` behave identically.

## Evidence

Only the first key naming the column is ever judged — `services/service-com-amazonaws-personalizeevents-amazonpersonalizeevents/src/state/schema.rs:207-215`:
```
/// The value `properties` carries for the schema column `column`, whichever of the
/// column's two spellings the key is written in ([`names_same_field`]).
fn property_value<'a>(properties: &'a Value, column: &str) -> Option<&'a Value> {
    properties
        .as_object()?
        .iter()
        .find(|(key, _)| names_same_field(key, column))
        .map(|(_, value)| value)
}
```
and it is the only thing `validate_properties` asks about a column — `src/state/schema.rs:189-201`:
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

The rule the crate states about spellings — `src/state.rs:116-122`:
```
/// A key and the field it names are TWO SPELLINGS of one name. `Event$properties` /
/// `ActionInteraction$properties` and the three metadata `properties` members state the
/// correspondence — "The keys use camel case names that match the fields in the Item
/// interactions dataset's schema. In the above example, the `numberOfRatings` would match
/// the 'NUMBER_OF_RATINGS' field defined in the Item interactions dataset's schema" — so
/// the two differ only in case and in the underscores that separate the words, and folding
/// both away leaves one form per field.
```

The sibling rule in the same path screens EVERY key for the same correspondence — `src/state.rs:187-193`:
```
    if reserved_keys_apply {
        for key in object.keys() {
            if let Some(reserved) = reserved_property_key(key) {
                return Err(reserved_property_key_message(reserved));
            }
        }
    }
```

The shared call site, reached from all three metadata handlers — `src/state.rs:645-646` (`schema::validate_properties(&columns, properties.as_ref()).map_err(MetadataPutError::InvalidInput)?`), called from `src/ops/put_users.rs:189`, `src/ops/put_items.rs:190`, `src/ops/put_actions.rs:192`.

Test coverage: `tests/all/ingestion.rs:3243-3248` pins the single-spelling refusal this finding bypasses —
```
    SchemaCase {
        route: "/users",
        schema: USERS_SCHEMA,
        properties: r#"{"tier":"gold","memberSince":"last spring"}"#,
        outcome: SchemaOutcome::TypeMismatch("membersince"),
    },
```
with `USERS_SCHEMA` declaring `{"name":"MEMBER_SINCE","type":"long"}` (`tests/all/ingestion.rs:3157-3162`). No row of `SCHEMA_CASES` (ingestion.rs:3218-3285) carries two keys folding to one column, so `tests/all/ingestion.rs:3315 a_metadata_record_is_validated_against_the_columns_of_its_datasets_schema` never exercises it.

## Steps to Reproduce

1. Seed a Users dataset with a schema the way `tests/all/ingestion.rs:3300 seed_dataset_with_schema` does, using `USERS_SCHEMA` (`USER_ID` string, `TIER` string, `MEMBER_SINCE` long, `HOME_REGION` ["null","string"]).
2. POST /users with `{"datasetArn": "<that ARN>", "users": [{"userId": "user-1", "properties": "{\"tier\":\"gold\",\"MEMBER_SINCE\":1700000000,\"memberSince\":\"last spring\"}"}]}`.
3. Observe HTTP 200 and the record stored with both keys, including `"memberSince": "last spring"` — a JSON string for a column declared `long`, which `property_value` never judged because `"MEMBER_SINCE"` sorts first in the `BTreeMap` the map is.
4. Compare with the pinned row `tests/all/ingestion.rs:3246`: the same bad value sent alone (`{"tier":"gold","memberSince":"last spring"}`) is refused `InvalidInputException` 400 `Schema validation failed with membersince: type mismatch` and stores nothing.
5. Same effect on the required-value rule: POST /users with `properties` = `{"TIER":"gold","tier":null}` is accepted and stored, while `{"tier":null}` alone is refused `Schema validation failed with tier: missing required attribute`.
6. Repeat either call on /items or /actions with the matching dataset and schema: `put_metadata_records` is shared, so the same record is accepted there too.
