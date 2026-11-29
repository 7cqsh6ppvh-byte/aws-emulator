// SPDX-License-Identifier: CC0-1.0

//! The LOG of changes a VERSIONED `AMAZON_DYNAMODB` data source keeps beside its table: the row
//! every accepted write appends to the delta sync table, which is what a client that syncs its
//! copy of the data reads the changes out of.
//!
//! A versioned data source names two tables rather than one: the BASE table every call is made
//! against, and "the Delta Sync table" (`DeltaSyncConfig$deltaSyncTableName`) that holds one
//! record per change made to it, each kept for "the number of minutes that a Delta Sync log
//! entry is stored in the Delta Sync table" (`DeltaSyncConfig$deltaSyncTableTTL`). The log is
//! what makes a removal observable at all once the base row is gone — a base table retaining its
//! tombstones for no minutes keeps nothing of a delete ([`super::versioned::removed`]) — and what
//! lets a client ask for the changes themselves instead of reading the whole table again.
//!
//! The records are keyed by two attributes of the delta table's own
//! ([`PARTITION_ATTRIBUTE`], [`SORT_ATTRIBUTE`]), and the write that appends one shapes them:
//!
//! * `customPartitionKey` — "when enabled, this string value modifies the format of the `ds_sk`
//!   and `ds_pk` records used by the delta sync table when versioning has been enabled", so the
//!   partition a change is logged under is the one the write names rather than the base table;
//! * `populateIndexFields` — "a boolean value that, when enabled along with the
//!   `customPartitionKey`, creates new entries for each record in the delta sync table,
//!   specifically in the `gsi_ds_pk` and `gsi_ds_sk` columns", which is what a secondary index
//!   over the log — the index a delta sync reads it through — is keyed by.
//!
//! The record carries the row the change LEFT beside those keys, because a sync answers the
//! changed items themselves: the attributes the write left, the version it made, when it
//! happened, and — for a removal — the deletion marker, which is how a client learns the item is
//! gone.
//!
//! Nothing is logged for a data source configuring no delta sync table, and nothing for one
//! naming the base table itself, which holds no log of its own.

use super::*;

/// The attributes the delta table's own records are keyed by, which every record carries:
/// "`ds_pk`" and "`ds_sk`", the two the delta sync table is created with.
const PARTITION_ATTRIBUTE: &str = "ds_pk";
const SORT_ATTRIBUTE: &str = "ds_sk";

/// The attributes a record carries for the secondary index over the log, which only a write
/// asking for them writes: "the `gsi_ds_pk` and `gsi_ds_sk` columns".
const INDEX_PARTITION_ATTRIBUTE: &str = "gsi_ds_pk";
const INDEX_SORT_ATTRIBUTE: &str = "gsi_ds_sk";

/// When a record may be reaped is the one marker DynamoDB's own expiry reads, written by the
/// same reading of a retention window as the tombstone a versioned delete leaves in the base
/// table carries: one implementation of the attribute and of the marker.
use versioned::{reaped_at, TTL_ATTRIBUTE};

/// The members of the request object that shape the record's keys, and the two a delta SYNC
/// states about the log it reads, are the parent module's own
/// ([`super::CUSTOM_PARTITION_KEY_MEMBER`] and its siblings), reached through this module's glob
/// import of it: one reading of each name for the module that builds such a request and the one
/// that reads it.
///
/// How the two parts of a record's key are written: the partition carries the day the change was
/// made in, and the sort key the time of day within it, so the records of one partition read in
/// the order the changes were made.
const DAY: &str = "%Y-%m-%d";
const TIME_OF_DAY: &str = "%H:%M:%S%.3f";

/// What separates the parts of one key.
const KEY_SEPARATOR: &str = ":";

/// The call that answers the base table's own key schema, and the members of its answer: which
/// attributes a record names the item it logs by comes from the table rather than from a request.
const DESCRIBE_TABLE_TARGET: &str = "DescribeTable";
const TABLE_OUTPUT: &str = "Table";
const KEY_SCHEMA_OUTPUT: &str = "KeySchema";
const ATTRIBUTE_NAME_OUTPUT: &str = "AttributeName";
const KEY_TYPE_OUTPUT: &str = "KeyType";
const PARTITION_KEY_TYPE: &str = "HASH";
const SORT_KEY_TYPE: &str = "RANGE";

/// Append the change `row` left to the delta sync table of `source`, where it configures one.
///
/// `row` is the row as the base table now holds it, in the attribute-value form the table holds
/// a row as, and `changed_at` and `version` are what the write stamped onto it. The record is
/// written with the one `PutItem` the log needs: a record is a new change rather than a revision
/// of an older one, so nothing already logged is read or replaced.
pub(super) async fn appended(
    context: &PlaneContext,
    source: &Configured<'_>,
    asked: &versioned::Asked<'_>,
    key: &Json,
    row: &Json,
    changed_at: i64,
    version: i64,
) -> Result<(), Refused> {
    let Some(table) = logged_to(source, asked.table) else {
        return Ok(());
    };
    let mut record = row.as_object().cloned().unwrap_or_default();
    let partition = partitioned(asked.requested, asked.table);
    let within = ordered(
        changed_at,
        key,
        version,
        &key_schema(context, asked.region, asked.table).await,
    );
    record.insert(
        PARTITION_ATTRIBUTE.to_string(),
        json!({STRING: logged_partition(&partition, changed_at)}),
    );
    record.insert(SORT_ATTRIBUTE.to_string(), json!({STRING: within.clone()}));
    if indexed(asked.requested) {
        record.insert(
            INDEX_PARTITION_ATTRIBUTE.to_string(),
            json!({STRING: logged_partition(asked.table, changed_at)}),
        );
        record.insert(INDEX_SORT_ATTRIBUTE.to_string(), json!({STRING: within}));
    }
    if let Some(minutes) = Some(source.delta_sync_table_ttl).filter(|minutes| *minutes > 0) {
        record.insert(
            TTL_ATTRIBUTE.to_string(),
            json!({NUMBER: reaped_at(changed_at, minutes).to_string()}),
        );
    }
    let input = json!({
        TABLE_NAME_INPUT: table,
        ITEM_INPUT: Json::Object(record),
    });
    called(context, asked.region, Call::PutItem.target(), &input).await?;
    Ok(())
}

/// The delta sync table the changes of `source` are logged to, or `None` where there is none to
/// log them to.
fn logged_to<'a>(source: &Configured<'a>, base: &str) -> Option<&'a str> {
    source
        .delta_sync_table
        .map(str::trim)
        .filter(|name| !name.is_empty() && *name != base.trim())
}

/// The partition a change is logged under: the one the write NAMES, and the base table for a
/// write naming none.
fn partitioned(requested: &Json, base: &str) -> String {
    requested
        .get(CUSTOM_PARTITION_KEY_MEMBER)
        .and_then(Json::as_str)
        .map(str::trim)
        .filter(|named| !named.is_empty())
        .unwrap_or(base)
        .to_string()
}

/// Whether this write asks for the index attributes to be written beside the record's own keys.
fn indexed(requested: &Json) -> bool {
    requested
        .get(POPULATE_INDEX_FIELDS_MEMBER)
        .and_then(Json::as_bool)
        .unwrap_or(false)
}

/// The partition one record is held under: the partition the change belongs to and the day it
/// was made in, so a sync reads a bounded set of partitions for the window it asks about.
fn logged_partition(partition: &str, changed_at: i64) -> String {
    format!(
        "{partition}{KEY_SEPARATOR}{}",
        written(changed_at, DAY)
    )
}

/// Where one record sits WITHIN its partition: the time of day the change was made at, the item
/// it changed and the version it made — so two changes of one item, and two changes made in the
/// same millisecond, are two records rather than one overwriting the other.
///
/// The item is named by its KEY, written out in the order the base table's own key schema states
/// it (`schema`) — the partition key first, then the sort key — so one item is named the same way
/// whichever order a request object wrote its key attributes in. An attribute the schema does not
/// name follows them, in its own name order.
fn ordered(changed_at: i64, key: &Json, version: i64, schema: &[String]) -> String {
    let attributes = key.as_object().cloned().unwrap_or_default();
    let mut named: Vec<&String> = schema
        .iter()
        .filter(|attribute| attributes.contains_key(attribute.as_str()))
        .collect();
    named.extend(
        attributes
            .keys()
            .filter(|attribute| !schema.contains(attribute)),
    );
    let addressed = named
        .into_iter()
        .filter_map(|attribute| attributes.get(attribute))
        .map(|value| match plain_value(value) {
            Json::String(text) => text,
            other => other.to_string(),
        })
        .collect::<Vec<String>>()
        .join(KEY_SEPARATOR);
    format!(
        "{}{KEY_SEPARATOR}{addressed}{KEY_SEPARATOR}{version}",
        written(changed_at, TIME_OF_DAY)
    )
}

/// Read the page a delta SYNC answers off the LOG rather than off the base table, where the
/// caller already holds a copy of the data and the data source keeps a log of its changes.
///
/// A sync that states the moment the caller last synced at asks for the CHANGES made since then,
/// and those are exactly the records of the log: reading them there answers one record per
/// change — the removals among them — instead of re-reading every row the base table still
/// holds. A sync stating no such moment is the first sync of a client that holds nothing, which
/// is answered the base table itself, and so is one of a data source keeping no log.
///
/// Two members of the request say HOW the log is read: "the index used for the Sync operation"
/// (`deltaIndexName`), which is read instead of the table's own keys, and "the partition key of
/// the Base table" (`basePartitionKey`), which narrows the records to the partition the caller
/// names — the one a write of that partition logged its changes under.
///
/// `body` is the `Scan` the call was built as, so the selection the caller asked for — its
/// limit, its filter and where the previous page left off — travels unchanged.
pub(super) fn synced(
    source: &Configured<'_>,
    base: &str,
    requested: &Json,
    body: &mut Json,
) {
    let Some(table) = logged_to(source, base) else {
        return;
    };
    if changed_since(requested).ok().flatten().is_none() {
        return;
    }
    let Some(input) = body.as_object_mut() else {
        return;
    };
    input.insert(
        TABLE_NAME_INPUT.to_string(),
        Json::String(table.to_string()),
    );
    if let Some(index) = requested
        .get(DELTA_INDEX_NAME_MEMBER)
        .and_then(Json::as_str)
        .map(str::trim)
        .filter(|index| !index.is_empty())
    {
        input.insert(
            INDEX_NAME_INPUT.to_string(),
            Json::String(index.to_string()),
        );
    }
    if let Some(partition) = requested
        .get(BASE_PARTITION_KEY_MEMBER)
        .and_then(Json::as_str)
        .map(str::trim)
        .filter(|partition| !partition.is_empty())
    {
        narrowed(input, partition);
    }
}

/// Narrow the records read to the ones logged under `partition`: a record's own partition is the
/// partition the change belongs to and the day it was made in ([`logged_partition`]), so the
/// records of that partition are the ones whose partition BEGINS with it.
///
/// Conjoined with the selection the caller asked for, whose own expression is bracketed so one
/// reading `a OR b` does not widen the page.
fn narrowed(input: &mut JsonMap<String, Json>, partition: &str) {
    let name = format!("#{}Partition", versioned::PLACEHOLDER_PREFIX);
    let placeholder = format!(":{}Partition", versioned::PLACEHOLDER_PREFIX);
    let term = format!("begins_with({name}, {placeholder})");
    let selection = match input.get(FILTER_EXPRESSION_INPUT).and_then(Json::as_str) {
        Some(stated) => format!("({stated}) AND {term}"),
        None => term,
    };
    input.insert(
        FILTER_EXPRESSION_INPUT.to_string(),
        Json::String(selection),
    );
    merged(
        input,
        EXPRESSION_NAMES_INPUT,
        [(name, Json::String(PARTITION_ATTRIBUTE.to_string()))]
            .into_iter()
            .collect(),
    );
    merged(
        input,
        EXPRESSION_VALUES_INPUT,
        [(
            placeholder,
            json!({STRING: format!("{partition}{KEY_SEPARATOR}")}),
        )]
        .into_iter()
        .collect(),
    );
}

/// The attributes the base table is KEYED by, in the order its own key schema states them, or an
/// empty list for a table whose schema could not be read — a record is still logged, with the
/// item's key attributes written out in their own name order.
///
/// Asked of the table itself rather than guessed from the request: which attribute of a key is
/// the partition and which the sort key is that table's own fact.
async fn key_schema(context: &PlaneContext, region: &str, table: &str) -> Vec<String> {
    let described = called(
        context,
        region,
        DESCRIBE_TABLE_TARGET,
        &json!({TABLE_NAME_INPUT: table}),
    )
    .await;
    let Ok(described) = described else {
        return Vec::new();
    };
    let Some(schema) = described
        .get(TABLE_OUTPUT)
        .and_then(|described| described.get(KEY_SCHEMA_OUTPUT))
        .and_then(Json::as_array)
    else {
        return Vec::new();
    };
    let named = |kind: &str| -> Vec<String> {
        schema
            .iter()
            .filter(|element| {
                element.get(KEY_TYPE_OUTPUT).and_then(Json::as_str) == Some(kind)
            })
            .filter_map(|element| element.get(ATTRIBUTE_NAME_OUTPUT))
            .filter_map(Json::as_str)
            .map(str::to_string)
            .collect()
    };
    let mut keyed = named(PARTITION_KEY_TYPE);
    keyed.extend(named(SORT_KEY_TYPE));
    keyed
}

/// The moment `changed_at` written as `layout` reads it, in UTC — the zone every stamp of a
/// versioned write is in.
fn written(changed_at: i64, layout: &str) -> String {
    ::chrono::DateTime::<::chrono::Utc>::from_timestamp_millis(changed_at)
        .unwrap_or_default()
        .format(layout)
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: a change is logged to the delta sync table the data source configures, and to
    /// nothing else — not for a data source configuring none, and not to the base table itself.
    #[test]
    fn only_a_delta_table_of_its_own_holds_the_log() {
        let source = |delta: Option<&'static str>| Configured {
            name: "Posts",
            table_name: Some("posts"),
            table_region: None,
            use_caller_credentials: false,
            service_role_arn: None,
            versioned: true,
            base_table_ttl: 0,
            delta_sync_table: delta,
            delta_sync_table_ttl: 0,
        };
        let rows: &[(&str, Option<&'static str>, Option<&'static str>)] = &[
            ("a delta table of its own", Some("posts-delta"), Some("posts-delta")),
            ("no delta sync configured", None, None),
            ("the base table itself", Some("posts"), None),
            ("the base table, spelt with spaces", Some(" posts "), None),
            ("an empty name", Some("  "), None),
        ];
        for (case, configured, want) in rows {
            let logged = logged_to(&source(*configured), "posts");
            assert_eq!(
                logged, *want,
                "case {case:?}: expected the log to go to {want:?}, got {logged:?}"
            );
        }
    }

    /// RULE: the keys of one record carry the partition the write named — the base table where
    /// it names none — the day and time of the change, the item it changed and the version it
    /// made, so the records of two changes are two records.
    #[test]
    fn a_records_keys_carry_the_partition_the_write_named() {
        let key = json!({"id": {"S": "memo-a"}});
        let rows: &[(&str, Json, &str)] = &[
            ("no custom partition key", json!({}), "posts"),
            (
                "a custom partition key",
                json!({CUSTOM_PARTITION_KEY_MEMBER: "ledger"}),
                "ledger",
            ),
            (
                "a blank custom partition key",
                json!({CUSTOM_PARTITION_KEY_MEMBER: "   "}),
                "posts",
            ),
        ];
        for (case, requested, want) in rows {
            let partition = partitioned(requested, "posts");
            assert_eq!(
                partition, *want,
                "case {case:?}: expected the partition {want:?}, got {partition:?}"
            );
            let held = logged_partition(&partition, 1_700_000_000_000);
            assert!(
                held.starts_with(&format!("{want}{KEY_SEPARATOR}")),
                "case {case:?}: expected the record's partition to name {want:?}, got {held:?}"
            );
        }
        let schema = ["id".to_string()];
        let one = ordered(1_700_000_000_000, &key, 1, &schema);
        let next = ordered(1_700_000_000_000, &key, 2, &schema);
        assert_ne!(
            one, next,
            "two versions of one item must be two records: got {one:?} twice"
        );
        assert!(
            one.contains("memo-a"),
            "a record names the item it changed: got {one:?}"
        );
        // A composite key is written out in the table's OWN key schema order — the partition key
        // and then the sort key — whatever order the request's key object named its attributes
        // in, and whatever their names sort to.
        let composite = json!({"org": {"S": "ops"}, "ticketId": {"S": "t-100"}});
        let schema = ["ticketId".to_string(), "org".to_string()];
        let keyed = ordered(1_700_000_000_000, &composite, 1, &schema);
        assert!(
            keyed.ends_with(":t-100:ops:1"),
            "case a composite key: expected the key in schema order, got {keyed:?}"
        );
        let unknown = ordered(1_700_000_000_000, &composite, 1, &[]);
        assert!(
            unknown.ends_with(":ops:t-100:1"),
            "case a schema that could not be read: expected the key in name order, got \
             {unknown:?}"
        );
    }

    /// RULE: the index attributes are written only for a write that asks for them.
    #[test]
    fn the_index_attributes_are_written_only_when_asked_for() {
        let rows: &[(&str, Json, bool)] = &[
            ("asked for", json!({POPULATE_INDEX_FIELDS_MEMBER: true}), true),
            ("declined", json!({POPULATE_INDEX_FIELDS_MEMBER: false}), false),
            ("not stated", json!({}), false),
        ];
        for (case, requested, want) in rows {
            let asked = indexed(requested);
            assert_eq!(
                asked, *want,
                "case {case:?}: expected the index attributes {want:?}, got {asked:?}"
            );
        }
    }
}
