Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: e14ca395aac5e1aad60bfe1ef7948ccc8cf51b72

# Metadata schema validation silently skips any dataset column named like one of the six event-reserved keywords

_Filed: 2026-12-06T05:24:52Z_
_Operation: PutItems | Class: validation_

> _Note: this issue was identified against the code base at commit `e14ca395aac5e1aad60bfe1ef7948ccc8cf51b72`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The three metadata puts (`PutItems`, `PutUsers`, `PutActions`) validate each record's `properties` against the columns of the dataset's schema through `crate::state::put_metadata_records` -> `schema::validate_properties`. That validator exempts two families of column from BOTH of its rules (required-value and type-match): the record identifiers (`RECORD_ID_MEMBERS`) and the six event-stream reserved keywords (`RESERVED_PROPERTY_KEYS` = userId, sessionId, eventType, timestamp, recommendationId, impression).

The second exemption is justified in `schema.rs` by two claims that are false on the ONLY path that reaches `validate_properties`: that such a column is "filled by the service from the record itself" and that "a `properties` map may not even name" it. A metadata record (`Item`/`User`/`Action`) carries nothing but its id and its `properties`, so no own member can fill a `TIMESTAMP`/`EVENT_TYPE`/`IMPRESSION` column; and this crate states the opposite of the second claim for metadata: `put_metadata_records` calls `parse_properties(member, raw, false)` (reserved rule OFF) and the handler docs say such a key "is accepted here".

Effect: for a dataset whose schema declares a column folding to one of those six names, a metadata record that omits it is accepted even when the column's declared type does not admit null, and a value of the wrong JSON type for it is accepted too — while the identical fault on any other column is refused with `InvalidInputException` (400) and stores nothing. The same record is therefore judged by two different rules depending only on what the column is called. `validate_properties` has no other caller (the event streams never call it), so the exemption can only ever weaken the metadata check it was not written for.

## Evidence

The exemption and its stated reason — `services/.../src/state/schema.rs:26-31`:
```
//! Two kinds of column are exempt from the first rule, because no `properties` map
//! carries them: the identifier a metadata record is addressed by ([`RECORD_ID_MEMBERS`])
//! and the interaction keywords Amazon Personalize fills from an event's own members
//! ([`super::RESERVED_PROPERTY_KEYS`], which a `properties` map may not even name). A
//! column of one of those names is filled by the service from the record itself, so
//! leaving it out of a properties map is not leaving it unset.
```
and the code, `schema.rs:185-187` + `schema.rs:224-228`:
```
    for column in columns {
        if filled_by_the_service(&column.name) {
            continue;
...
fn filled_by_the_service(name: &str) -> bool {
    RECORD_ID_MEMBERS
        .iter()
        .chain(RESERVED_PROPERTY_KEYS.iter())
        .any(|filled| names_same_field(filled, name))
```

The other side — the crate says a metadata `properties` map MAY carry those keys. `src/state.rs:102-103`:
```
/// Item, user and action metadata (`PutItems` / `PutUsers` / `PutActions`) document NO
/// reserved keys, so the rule is applied to the two event streams only.
```
`src/ops/put_items.rs:18-22`:
```
//! `properties` must be a JSON object
//! (`InvalidInputException`, 400). Item metadata documents no reserved property keys —
//! that rule belongs to the two event streams — so a key named like an event field is
//! accepted here. Each record's `properties` are then the COLUMNS of the dataset's own
//! schema in another spelling, so they are validated against it: a column the schema
//! requires and the record leaves unset, or a value whose JSON type the column's declared
//! type does not hold, is `InvalidInputException`, 400
```
and the only call site, `src/state.rs:641-646`, which turns the reserved rule OFF and then runs the validator that exempts those very names:
```
                    parse_properties(member, raw, false).map_err(MetadataPutError::InvalidInput)?,
...
            schema::validate_properties(&columns, properties.as_ref())
```

Test coverage: `tests/all/ingestion.rs:3315 a_metadata_record_is_validated_against_the_columns_of_its_datasets_schema` pins the required/type rules, but every row of `SCHEMA_CASES` (ingestion.rs:3218-3285) uses ordinary column names (`TIER`, `MEMBER_SINCE`, `GENRE`, `ACTION_VALUE`). The only metadata reserved-keyword test, `ingestion.rs:3377 a_metadata_put_accepts_the_field_spelling_of_a_reserved_keyword`, seeds the dataset with `emulator.seed_dataset(dataset)` (ingestion.rs:121-127), which registers NO schema — so no test pins the exemption.

## Steps to Reproduce

1. Register a Users dataset carrying a schema whose fields are `[{"name":"USER_ID","type":"string"},{"name":"TIER","type":"string"},{"name":"TIMESTAMP","type":"long"}]` (the pattern `tests/all/ingestion.rs:3300 seed_dataset_with_schema` uses).
2. Call `PutUsers` with `users: [{"userId":"user-1","properties":"{\"tier\":\"gold\"}"}]` — the record leaves the non-null `TIMESTAMP` column unset. Observed: HTTP 200 and the record is stored.
3. Compare with the same call omitting `tier` instead: HTTP 400 `InvalidInputException`, message `Schema validation failed with tier: missing required attribute` — the identical fault on a differently named column.
4. Call `PutUsers` with `properties: "{\"tier\":\"gold\",\"timestamp\":\"last spring\"}"` — a JSON string for a column declared `long`. Observed: HTTP 200; the equivalent `memberSince: "last spring"` row in `SCHEMA_CASES` is refused with `Schema validation failed with membersince: type mismatch`.
