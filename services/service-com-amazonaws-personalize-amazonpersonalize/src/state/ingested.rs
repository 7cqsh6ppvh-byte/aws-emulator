// SPDX-License-Identifier: CC0-1.0

//! The records the Amazon Personalize Events data plane ingested, read as the ROWS of a
//! dataset.
//!
//! Amazon Personalize holds one dataset whichever way its records arrived: "you can
//! choose to export only BULK data that you imported using a dataset import job, only
//! PUT data that you imported incrementally (using the console, PutEvents, PutUsers and
//! PutItems operations), or ALL for both types"
//! (`smithy_query(query="doc", shape="DatasetExportJob", member="ingestionMode")`). The
//! BULK half of a dataset is already rows ([`crate::state::DatasetRecord::imported`]);
//! this module is the PUT half, turned into the same [`Row`] shape so everything that
//! reads a dataset's records — training, a dataset export job — reads one representation
//! of them instead of each walking the ingestion store its own way.
//!
//! Nothing is invented here: every value comes from a record the ingestion data plane
//! actually stored, under this crate's canonical name for the field it belongs to — the
//! name every reader of a dataset's rows matches a field by, case-insensitively. A dataset
//! export renames those columns to the spelling that dataset's own schema declares for the
//! records of a dataset holding ENTITIES, and keeps the record's own names for the stream a
//! dataset holding INTERACTIONS carries ([`crate::state::export::export_rows`]). A column
//! that is part of what every record of a stream IS — the ids it is keyed by, and the
//! instant and kind of the interaction — is an EMPTY cell when the caller sent no value for
//! it, so every record of one stream reads the same way for a client addressing the export
//! by column name. A member that is a value a record may simply not report
//! ([`EVENT_VALUE_COLUMN`], or a `properties` member) is no column of the records that do
//! not report it, so it is written only for the records that do.

use std::collections::BTreeMap;

use ::service_com_amazonaws_personalizeevents_amazonpersonalizeevents::state as ingestion;

use crate::state::import::{Row, ACTION_ID_COLUMN, ITEM_ID_COLUMN, USER_ID_COLUMN};
use crate::state::{is_dataset_type, DatasetRecord};

/// The column of an interaction row carrying the instant of the interaction, in the
/// Unix time the records themselves are kept in.
///
/// Source: the fields Amazon Personalize requires of an Interactions and an Action
/// interactions schema, which this crate states once in
/// [`crate::state::REQUIRED_SCHEMA_FIELDS`] — `timestamp` and `event_type` beside the
/// user, item and action ids the other three constants name.
pub const TIMESTAMP_COLUMN: &str = "timestamp";
/// The column naming the KIND of interaction (same source as [`TIMESTAMP_COLUMN`]).
pub const EVENT_TYPE_COLUMN: &str = "event_type";
/// The column carrying `Event$eventValue`, "the value of the event" an interaction
/// reports when the caller sent one.
pub const EVENT_VALUE_COLUMN: &str = "event_value";
/// The column naming the visit a real-time interaction belongs to.
///
/// Source: `PutEventsRequest$sessionId` / `PutActionInteractionsRequest$sessionId`, "the
/// session ID associated with the user's visit" — part of every record the two event
/// streams store, so part of every row they export.
pub const SESSION_ID_COLUMN: &str = "session_id";

/// The string-valued members of a streamed metadata record's `properties` object.
///
/// A property whose value is not a string is rendered as the JSON it was ingested as, so
/// a reader sees the value that was actually put rather than nothing at all.
pub fn properties_of(record: &ingestion::Record) -> Vec<(String, String)> {
    columns_of(record.properties.as_ref())
}

/// The same for the `properties` of an ingested EVENT, which is the same JSON object
/// member on a different record.
fn columns_of(properties: Option<&::serde_json::Value>) -> Vec<(String, String)> {
    let Some(::serde_json::Value::Object(properties)) = properties else {
        return Vec::new();
    };
    properties
        .iter()
        .map(|(name, value)| {
            let rendered = match value {
                ::serde_json::Value::String(text) => text.clone(),
                other => other.to_string(),
            };
            (name.clone(), rendered)
        })
        .collect()
}

/// Which STREAM of a dataset group's event trackers a dataset holding one carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamKind {
    /// The item interactions `PutEvents` streams in.
    Events,
    /// The action interactions `PutActionInteractions` streams in.
    ActionInteractions,
}

/// The dataset types whose PUT records are an interaction STREAM rather than one record
/// per entity, each with the stream it carries — the ONE table both the stream dispatch
/// ([`put_rows`]) and the predicate ([`holds_event_stream`]) read, so a type cannot be
/// known to one and missed by the other.
///
/// Source: the dataset types `CreateDataset` accepts
/// ([`crate::state::DATASET_TYPE_VALUES`]) — `Interactions` holds the item interactions
/// `PutEvents` streams in, `Action_Interactions` the action interactions
/// `PutActionInteractions` streams in; `Items`, `Users` and `Actions` each hold one record
/// per entity, addressed by the dataset's own ARN ([`entity_collection`]).
const STREAM_DATASET_TYPES: &[(&str, StreamKind)] = &[
    ("Interactions", StreamKind::Events),
    ("Action_Interactions", StreamKind::ActionInteractions),
];

/// Which stream `dataset` carries, or `None` for a dataset holding one record per entity.
///
/// The type is matched the way `CreateDataset` accepts the member
/// ([`crate::state::is_dataset_type`]), so the answer does not depend on the casing the
/// request wrote.
pub fn stream_kind(dataset: &DatasetRecord) -> Option<StreamKind> {
    STREAM_DATASET_TYPES
        .iter()
        .find(|(dataset_type, _)| is_dataset_type(dataset, dataset_type))
        .map(|(_, kind)| *kind)
}

/// Whether `dataset` holds an interaction STREAM ([`STREAM_DATASET_TYPES`]) rather than one
/// record per entity.
pub fn holds_event_stream(dataset: &DatasetRecord) -> bool {
    stream_kind(dataset).is_some()
}

/// The rows the ingestion data plane holds for `dataset`: the records put into it
/// (`PutItems` / `PutUsers` / `PutActions`) for a dataset holding entities, and the
/// events its dataset group's own trackers ingested (`PutEvents` /
/// `PutActionInteractions`) for a dataset holding a stream.
///
/// `ingested` is the Amazon Personalize Events store when this engine carries it; an
/// engine without it holds no incrementally ingested records at all, so the answer is
/// empty rather than invented.
///
/// A pure read of that store, in its own stable key order, so two readers agree.
///
/// At most `limit` rows are built, so the caller's own ceiling bounds the work and the
/// allocation rather than the store's retention (which bounds one dataset and one
/// tracker, while a dataset group holds many trackers). A caller that has to know
/// whether MORE rows exist passes one more than its ceiling and reads the length.
pub fn put_rows(
    ingested: Option<&ingestion::ComAmazonawsPersonalizeeventsAmazonpersonalizeeventsState>,
    dataset: &DatasetRecord,
    limit: usize,
) -> Vec<Row> {
    let Some(ingested) = ingested else {
        return Vec::new();
    };

    // An Items, Users or Actions dataset holds one record per entity, which the metadata
    // puts address by the dataset's own ARN.
    if let Some((kind, id_column)) = entity_collection(dataset) {
        let Some(streamed) = ingested.datasets.get(&dataset.dataset_arn) else {
            return Vec::new();
        };
        return entity_rows(streamed.records(kind), id_column, limit);
    }

    // An interactions dataset holds the STREAM its dataset group's trackers ingested: a
    // tracking id names a tracker, never a dataset, so the group is what ties the two
    // together (the same join `crate::state::training` reads).
    let trackers = ingested.event_trackers.values().filter(|tracker| {
        tracker.dataset_group_arn.as_deref() == Some(dataset.dataset_group_arn.as_str())
    });
    let mut rows = Vec::new();
    match stream_kind(dataset) {
        Some(StreamKind::Events) => {
            for tracker in trackers {
                if rows.len() >= limit {
                    break;
                }
                rows.extend(
                    tracker
                        .events
                        .iter()
                        .take(limit - rows.len())
                        .map(event_row),
                );
            }
        }
        Some(StreamKind::ActionInteractions) => {
            for tracker in trackers {
                if rows.len() >= limit {
                    break;
                }
                rows.extend(
                    tracker
                        .action_interactions
                        .iter()
                        .take(limit - rows.len())
                        .map(action_interaction_row),
                );
            }
        }
        // A dataset type that names no stream at all: this is reached only for a type
        // that is neither a stream nor one of the entity types, which returned above.
        None => {}
    }
    rows
}

/// Which collection of the ingestion store holds `dataset`'s records, and the column its
/// records are keyed by — or `None` for a dataset holding a stream rather than entities.
fn entity_collection(dataset: &DatasetRecord) -> Option<(ingestion::MetadataKind, &'static str)> {
    if is_dataset_type(dataset, "Items") {
        Some((ingestion::MetadataKind::Items, ITEM_ID_COLUMN))
    } else if is_dataset_type(dataset, "Users") {
        Some((ingestion::MetadataKind::Users, USER_ID_COLUMN))
    } else if is_dataset_type(dataset, "Actions") {
        Some((ingestion::MetadataKind::Actions, ACTION_ID_COLUMN))
    } else {
        None
    }
}

/// Merge the `properties` a record carries into `row`, DROPPING any whose name is a column
/// the row ALREADY DERIVED from the stored record — the keys `row` holds when this is
/// called.
///
/// What identifies a record, and when its interaction happened, come from the record — the
/// fields a schema of its dataset type requires (`crate::state::REQUIRED_SCHEMA_FIELDS`)
/// plus the event's own value — so a property a caller happens to name the same as one of
/// them cannot reshape the row's identity or its instant. A column the row derived NOTHING
/// for, on the other hand, is not that row's identity to protect, and the property is kept
/// like any other rather than lost. The derived keys are snapshotted first, so one property
/// can never shadow another that differs from it only in case. Names are compared the way
/// every field name in this crate is: through the spelling correspondence Amazon
/// Personalize documents between a `properties` key and the field it names
/// ([`crate::state::names_same_field`]), so a property sent under the camel-case spelling
/// of a column the row already derived is dropped like any other naming of it.
fn merge_properties(row: &mut Row, properties: Option<&::serde_json::Value>) {
    let derived: Vec<String> = row.keys().cloned().collect();
    for (name, value) in columns_of(properties) {
        if derived
            .iter()
            .any(|column| crate::state::names_same_field(column, &name))
        {
            continue;
        }
        row.insert(name, value);
    }
}

/// One row per stored entity: the id it is keyed by, in the column that names it, and
/// one column per property that was put with it. At most `limit` of them.
fn entity_rows(
    records: &BTreeMap<String, ingestion::Record>,
    id_column: &str,
    limit: usize,
) -> Vec<Row> {
    records
        .iter()
        .take(limit)
        .map(|(id, record)| {
            let mut row = Row::new();
            row.insert(id_column.to_string(), id.clone());
            merge_properties(&mut row, record.properties.as_ref());
            row
        })
        .collect()
}

/// One row per ingested item-interaction event.
///
/// `timestamp` is `Event$sentAt`, "the timestamp (in Unix time) on the client side when
/// the event occurred" — the instant of the interaction itself, which is what an
/// Interactions record is keyed by in time, rather than when this emulator received it.
fn event_row(event: &ingestion::StoredEvent) -> Row {
    let mut row = Row::new();
    // The record's own columns, every one of them: a caller that sent no user or no item
    // leaves that cell EMPTY rather than dropping the column from the file.
    row.insert(
        USER_ID_COLUMN.to_string(),
        event.user_id.clone().unwrap_or_default(),
    );
    row.insert(
        ITEM_ID_COLUMN.to_string(),
        event.item_id.clone().unwrap_or_default(),
    );
    row.insert(SESSION_ID_COLUMN.to_string(), event.session_id.clone());
    row.insert(
        TIMESTAMP_COLUMN.to_string(),
        event.sent_at.secs().to_string(),
    );
    row.insert(EVENT_TYPE_COLUMN.to_string(), event.event_type.clone());
    if let Some(event_value) = event.event_value {
        row.insert(EVENT_VALUE_COLUMN.to_string(), event_value.to_string());
    }
    merge_properties(&mut row, event.properties.as_ref());
    row
}

/// One row per ingested action-interaction event, keyed in time by
/// `ActionInteraction$timestamp` for the same reason [`event_row`] uses `sentAt`.
fn action_interaction_row(interaction: &ingestion::StoredActionInteraction) -> Row {
    let mut row = Row::new();
    row.insert(
        USER_ID_COLUMN.to_string(),
        interaction.user_id.clone().unwrap_or_default(),
    );
    row.insert(ACTION_ID_COLUMN.to_string(), interaction.action_id.clone());
    row.insert(
        SESSION_ID_COLUMN.to_string(),
        interaction.session_id.clone(),
    );
    row.insert(
        TIMESTAMP_COLUMN.to_string(),
        interaction.timestamp.secs().to_string(),
    );
    row.insert(
        EVENT_TYPE_COLUMN.to_string(),
        interaction.event_type.clone(),
    );
    merge_properties(&mut row, interaction.properties.as_ref());
    row
}
