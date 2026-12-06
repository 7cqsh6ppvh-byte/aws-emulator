Issue-Severity: HIGH
Issue-Gap-Class: wrong-behavior
Issue-Commit: e9c4ebfb6d20a7521d69899146597eb46b91fb3c

# An ingested `properties` key becomes a catalog/interaction column under the caller's own spelling, so a filter clause or metadataColumns naming that dataset field can never read it

_Filed: 2026-12-06T23:06:00Z_
_Operation: GetRecommendations | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `e9c4ebfb6d20a7521d69899146597eb46b91fb3c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

This crate reads the ingestion plane's records and events and turns each record's `properties` map into the COLUMNS a filter clause and `metadataColumns` are evaluated against. It keys those columns by the caller's raw `properties` key, while every reader looks a column up by the DATASET FIELD name, by exact string equality. The crate itself says those are two spellings of ONE name — `merge_properties` compares a property's name to a derived column's name with `eq_ignore_ascii_case`, justified in its own doc as "the way Personalize compares a schema field name" — but that folding is applied ONLY on the drop side, and only to case, never to the word separators that distinguish a `properties` key from a schema field, and never at all on the read side.

Two symptoms of the one cause:

1. **An ingested attribute is unreadable.** `collect_records` stores an Items/Actions record's columns under the raw property keys, and `merge` overlays them onto the FITTED catalog's attributes — which are keyed by the dataset's own column names, as `Item::attributes`' doc states. One item's attribute map therefore holds two naming conventions at once, and `filter::holds_for` (`columns.get(&clause.column)`) plus `metadata_for` (`attributes.get(column)`) can read only the half spelled exactly as the clause/request spells it. So `INCLUDE ItemID WHERE Items.GENRE IN ("comedy")` keeps NOTHING for an item put with `properties = {"genre":"comedy"}`, and `metadataColumns: {"ITEMS":["GENRE"]}` for that same item is refused HTTP 400 `the column is not in the Items dataset`, because `catalog_columns` reports the column as `genre`. The ingestion plane accepted that key precisely BECAUSE it names the schema field (`property_value` finds the value "whichever of the column's two spellings the key is written in"), so the value is stored and then permanently invisible to inference — the exact loss `merge_properties`' own doc says must not happen ("dropping it would lose a value the ingestion plane stored and leave the column absent, which no filter predicate can match").

2. **A property that names a column the row DID derive is not dropped.** `eq_ignore_ascii_case` folds case but not underscores, so a property named `eventValue` / `itemId` / `actionId` is not recognised as naming the derived `EVENT_VALUE` / `ITEM_ID` / `ACTION_ID` column (`"EVENT_VALUE".eq_ignore_ascii_case("eventValue")` is false: `event_value` vs `eventvalue`). Such a property is kept, so the interaction row carries TWO columns for one dataset field with two different values — a caller-supplied one beside the one the record derived — which is the one thing `merge_properties` states it prevents ("what identifies a row and when it happened come from the record, so a property a caller happens to name the same cannot reshape it"). The same keys are not screened upstream either: `RESERVED_PROPERTY_KEYS` reserves `userId, sessionId, eventType, timestamp, recommendationId, impression` and NOT `itemId`/`actionId`/`eventValue`.

The correspondence this crate would have to apply is not something it must invent: the crate it already depends on for the ingestion store publishes the family's one answer to "are these two names the same dataset field?" (`names_same_field`), documented as "public for a reader of a dataset's records to match the two with rather than re-deriving the correspondence", and the Personalize control plane calls it.

## Evidence

The column names a clause reads are the SCHEMA FIELD spelling — `services/service-com-amazonaws-personalizeruntime-amazonpersonalizeruntime/src/state/ingested.rs:70-77`:
```
/// The interaction column naming the user whose interaction a row is.
///
/// Source: the fields an Amazon Personalize Interactions and Action interactions schema
/// declares — `USER_ID`, `ITEM_ID` / `ACTION_ID` and `TIMESTAMP` are required, and
/// `EVENT_TYPE`, `EVENT_VALUE`, `IMPRESSION` and `RECOMMENDATION_ID` are the reserved
/// ones — spelled the way a schema field and therefore a filter expression spells them
/// (`Interactions.EVENT_TYPE`).
pub const USER_ID_COLUMN: &str = "USER_ID";
```
and for an entity row — `src/state.rs:342-344`:
```
    /// The entry's Items-dataset columns, keyed by column name. Read by
    /// `metadataColumns` and by filter expressions over `Items.<COLUMN>`.
    pub attributes: BTreeMap<String, String>,
```

This crate's OWN premise that a `properties` key and a column name are two spellings of one field, and the comparison it folds them with — `src/state/ingested.rs:480-505`:
```
/// Merge a record's `properties` into `columns`, DROPPING any whose name is a column the
/// row ALREADY DERIVED from the stored record — the keys `columns` holds when this is
/// called: what identifies a row and when it happened come from the record, so a property
/// a caller happens to name the same cannot reshape it.
///
/// A column the row derived NOTHING for — a name its own record carries no value under, so
/// `columns` holds no key for it — is not that row's identity to protect, and the property
/// is kept like any other: dropping it would lose a value the ingestion plane stored and
/// leave the column absent, which no filter predicate can match. The derived keys are
/// snapshotted first, so one property can never shadow another that differs from it only
/// in case. Names are compared case-insensitively, the way Personalize compares a schema
/// field name.
fn merge_properties(
...
    let derived: Vec<String> = columns.keys().cloned().collect();
    for (name, value) in properties(raw) {
        if derived
            .iter()
            .any(|column| column.eq_ignore_ascii_case(&name))
        {
            continue;
        }
        columns.insert(name, value);
```

The other side — the column is keyed by the CALLER's key, and the readers match exactly. `src/state/ingested.rs:512-526` (`properties`, used by both `merge_properties` and `collect_records`):
```
fn properties(raw: Option<&::serde_json::Value>) -> Vec<(String, String)> {
    ...
        .map(|(name, value)| {
            ...
            (name.clone(), rendered)
        })
```
`src/state/ingested.rs:360-371` (`collect_records`, the Items/Actions records):
```
fn collect_records(
    into: &mut BTreeMap<String, BTreeMap<String, String>>,
    dataset: &ingestion::Dataset,
    kind: ingestion::MetadataKind,
) {
    for (id, record) in dataset.records(kind) {
        let columns = into.entry(id.clone()).or_default();
        for (name, value) in properties(record.properties.as_ref()) {
            columns.insert(name, value);
        }
    }
}
```
`src/state/ingested.rs:604-609` (the overlay that mixes the two conventions in ONE map):
```
    for (id, base_score, mut attributes) in stored {
        if let Some(columns) = records.get(&id) {
            for (name, value) in columns {
                attributes.insert(name.clone(), value.clone());
            }
        }
```
`src/state/filter.rs:1272-1275`:
```
fn holds_for(clause: &BoundClause, columns: &BTreeMap<String, String>) -> bool {
    let Some(stored) = columns.get(&clause.column) else {
        return false;
    };
```
(and `src/state/filter.rs:147-148`: "The identifier is spelled exactly, the way a clause's dataset and column are: only the expression language's KEYWORDS are matched case-insensitively.")
`src/state.rs:1068-1073` (`catalog_columns`) collects those raw keys, and `src/state.rs:1212-1218` refuses a requested metadata column that is not among them:
```
    for column in requested {
        if !columns_in_catalog.contains(column) {
            return Err(Denied::constraint(
                METADATA_COLUMNS_PATH,
                "the column is not in the Items dataset",
            ));
```
and `src/state.rs:1244-1247` (`metadata_for`) reads `attributes.get(column)` exactly.

The ingestion plane accepts the key BECAUSE it names the field — `services/service-com-amazonaws-personalizeevents-amazonpersonalizeevents/src/state/schema.rs:207-215`:
```
/// The value `properties` carries for the schema column `column`, whichever of the
/// column's two spellings the key is written in ([`names_same_field`]).
fn property_value<'a>(properties: &'a Value, column: &str) -> Option<&'a Value> {
    properties
        .as_object()?
        .iter()
        .find(|(key, _)| names_same_field(key, column))
```
and the family's ONE answer to the question this crate re-derives — `.../personalizeevents/src/state.rs:113-139`:
```
/// The characters of the dataset FIELD a `properties` key names: the key without its
/// word separators and with its case folded.
///
/// A key and the field it names are TWO SPELLINGS of one name. ... "The keys use camel case names that match the fields in the Item
/// interactions dataset's schema. In the above example, the `numberOfRatings` would match
/// the 'NUMBER_OF_RATINGS' field defined in the Item interactions dataset's schema" — so
/// the two differ only in case and in the underscores that separate the words ...
pub fn names_same_field(key: &str, other: &str) -> bool {
    field_characters(key).eq(field_characters(other))
}
```
whose doc adds: "It is the same question anything else asks of a record's column name and a schema field's name — whether the two name one field — so it is public for a reader of a dataset's records to match the two with rather than re-deriving the correspondence." This crate already depends on that crate (`Cargo.toml:41`) and the control plane calls the helper (`services/service-com-amazonaws-personalize-amazonpersonalize/src/state.rs:784`). The keys in symptom 2 are not screened upstream either — `.../personalizeevents/src/state.rs:104-111` reserves only `userId, sessionId, eventType, timestamp, recommendationId, impression`.

The handler that reaches all of it — `src/ops/get_recommendations.rs:309-314` and `:328-333`:
```
        let ingested = registry::ingested::live_view(
            &*self.engine,
            resolved.dataset_group_arn.as_deref(),
            resolved.fitted_at,
        );
        let catalog = ingested.items(&resolved.items);
...
        let metadata_columns = registry::metadata_columns_in_catalog(
            requested_metadata,
            resolved.metadata_enabled,
            &registry::catalog_columns(&catalog),
        )
```
(`get_personalized_ranking.rs:300-312` and `get_action_recommendations.rs:271-277` read the same helpers.)

Test coverage: every row that exercises this spells the `properties` key and the clause column IDENTICALLY, so none discriminates the correspondence — `tests/all/event_propagation.rs:1600-1657` uses `{"ACTION_ID":...}` with `Interactions.ACTION_ID`, `{"event_value":"42"}` with `Interactions.event_value`, `{"ITEM_ID":...}` with `Interactions.ITEM_ID`, `{"DEVICE":"mobile"}` with `Interactions.DEVICE`; and `tests/all/event_propagation.rs:719` / `:800` / `:941` put `properties = {"GENRE":"..."}` (the UPPER_SNAKE form) before reading `Items.GENRE` and `metadataColumns: {"ITEMS":[COLUMN_GENRE, ...]}` at `:732`. No row uses the camel-case spelling the model documents for a `properties` key, which is why the gap is unpinned.

## Steps to Reproduce

1. Mount personalize-events beside personalize-runtime on one engine and register an Items dataset of a dataset group whose schema declares the field `GENRE`.
2. `PutItems` one item into that dataset with `properties = {"genre":"comedy"}`. It is accepted: `.../personalizeevents/src/state/schema.rs:207-215` matches the key to the `GENRE` column through `names_same_field`.
3. Register an ACTIVE `USER_PERSONALIZATION` campaign fitted to that dataset group (`registry::register_campaign` with `Campaign::fitted_to`, or the control plane's CreateCampaign), and a filter whose expression is `INCLUDE ItemID WHERE Items.GENRE IN ("comedy")`.
4. POST `/recommendations` with that `campaignArn`, `userId: "user-1"`, `numResults: 10` and that `filterArn`. Observe `itemList` does NOT contain the item: `collect_records` (src/state/ingested.rs:360-371) stored the column as `genre`, and `filter::holds_for` (src/state/filter.rs:1273) looks up `GENRE`.
5. Repeat the POST without `filterArn` but with `metadataColumns: {"ITEMS":["GENRE"]}`. Observe HTTP 400 `InvalidInputException` / `Value at 'metadataColumns' failed to satisfy constraint: the column is not in the Items dataset` (src/state.rs:1212-1218), because `catalog_columns` (src/state.rs:1068-1073) reports the column as `genre`.
6. Re-put the same item with `properties = {"GENRE":"comedy"}` and repeat both requests: the filter now keeps the item and the metadata request succeeds — the only thing that changed is the spelling of the key the ingestion plane had already matched to the same field.
7. For symptom 2: `PutEvents` an event with `eventValue: 5` and `properties = {"eventValue":"42"}` (accepted — `eventValue` is not in `RESERVED_PROPERTY_KEYS`). The row derives `EVENT_VALUE=5` from the record, and `merge_properties` (src/state/ingested.rs:496-505) keeps the property as a SECOND column `eventValue=42` for the same dataset field, because `"EVENT_VALUE".eq_ignore_ascii_case("eventValue")` is false — the caller-named property the same function says "cannot reshape" the row now sits beside it, and no clause spelled `Interactions.EVENT_VALUE` can see it.
