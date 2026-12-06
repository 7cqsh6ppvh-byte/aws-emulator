// SPDX-License-Identifier: CC0-1.0

//! What one import task REPORTS about itself to CloudWatch Logs: the stream it writes, and
//! the records it leaves there — the line it writes when it begins, and one record for every
//! row it could not apply.
//!
//! "Please check CloudWatch error logs for more details"
//! ([`super::IMPORT_FAILURE_ITEM_VALIDATION_MESSAGE`]) is the service sending an operator to
//! this leg: the log group the import names ([`super::import_log_group`]) is the only place
//! which rows an import dropped is recorded, because the figures the import reports count
//! them without naming any. So an import that RAN publishes there — a stream of its own
//! named by the import's id ([`import_log_stream_name`]), carrying the line of the task
//! beginning and one record per row it could not apply.
//!
//! Those are the ONLY records of an import's task. HOW THE TASK ENDED is not one of them:
//! the status it settled into, the instant it ended, the figures it counted and the reason it
//! failed are what the import's own readers answer (`DescribeImport`, `ListImports`), so
//! nothing of the outcome is written into the group. A consumer that alarms on any record
//! beyond the beginning is then told of a task that dropped rows and of nothing else — an
//! import that applied every row it read leaves one record, the line it began with.
//!
//! The line the task BEGINS with is a bare sentence rather than a structure: fixed text
//! ([`IMPORT_BEGAN_SENTENCE`]) and one variable part, the ARN of the import it is about, so
//! the whole record is that line and a consumer matching the service's own text finds it. A
//! dropped ROW's record carries what only a record can carry — WHERE the row came from (the
//! source object and its ordinal inside it, [`super::ImportRecordLocation`]) and the sentence
//! this service states for the defect it was dropped for — as JSON, under the names
//! `ImportTableDescription` reports an import's facts by, which is what makes a dropped row
//! findable in the source.
//!
//! The records go in through CloudWatch Logs' OWN ingest path
//! ([`::service_common::cloudwatch_logs::delivered_over`], the one vended-logs write of this
//! tree): the group and the stream are created there and each record is one log event
//! ingested at the instant it is published, so what was published is exactly what
//! `DescribeLogStreams`, `FilterLogEvents` and `GetLogEvents` report, and every consumer the
//! destination group is configured with sees it.
//!
//! Publishing is BEST EFFORT, as every vended-logs delivery is: the caller has already been
//! answered with the import's description, so a destination that cannot be written to loses
//! the records and is traced rather than failing the call. Call it with NO store guard held
//! — it awaits.

use super::*;

/// The log stream one import task reports itself in: the import's own id
/// ([`Import::import_id`]), which is what identifies the task inside the log group every
/// import of the Region shares ([`IMPORT_LOG_GROUP_NAME`]).
pub fn import_log_stream_name(import: &Import) -> String {
    import.import_id().to_string()
}

/// Publish what `import`'s task reports into the log group the import names: the line of it
/// beginning, and one record per row of `errors`.
///
/// `errors` are the rows the task read and could not apply, with the reason each was dropped
/// ([`ImportItemError`]) — empty for a task that applied every row it read, and for one that
/// never read a row, which still reports beginning.
///
/// How the task ENDED is published NOWHERE: it is what the import's own readers answer, so
/// the group holds the line above and the dropped rows and nothing else.
///
/// `true` once the records are in the group. `false` where they could not be published,
/// which includes an import that names no log group at all: this engine then holds no
/// CloudWatch Logs store for one ([`import_log_group`]), so there is nowhere to publish.
pub async fn publish_import_log(
    callback: &::smithy_server_runtime::EmbeddedEmulator,
    import: &Import,
    errors: &[ImportItemError],
) -> bool {
    let Some(group) = log_group_of(import) else {
        return false;
    };
    let stream = import_log_stream_name(import);
    let mut records: Vec<String> = Vec::with_capacity(errors.len().saturating_add(1));
    records.push(began_line(import));
    records.extend(
        errors
            .iter()
            .map(|dropped| dropped_row_record(import, dropped)),
    );
    ::service_common::cloudwatch_logs::delivered_over(
        callback,
        &import.region,
        group,
        &stream,
        &records,
    )
    .await
}

/// The log group `import` reports its task in, read off the ARN the import itself reports
/// (`ImportTableDescription$CloudWatchLogGroupArn`), and `None` for an import that names
/// none — this engine then holds no CloudWatch Logs store for one to be made in.
fn log_group_of(import: &Import) -> Option<&str> {
    import
        .cloud_watch_log_group_arn
        .as_deref()
        .and_then(::service_common::cloudwatch_logs::log_group_of_arn)
}

/// The FIXED text of the line one import task writes when it begins, which the ARN of the
/// import it is about follows ([`began_line`]).
const IMPORT_BEGAN_SENTENCE: &str = "Starting to import data for ";

/// What a record of ONE row the task could not apply names itself. The sentence such a
/// record reports is the reason the row was dropped, so it has no fixed text of its own.
const ITEM_IMPORT_ERROR_EVENT: &str = "ITEM_IMPORT_ERROR";

/// The line the task writes when it BEGINS: the fixed sentence and the one variable part,
/// the ARN of the import it is about — the whole record, so a consumer matching the text
/// reads the line the service states.
fn began_line(import: &Import) -> String {
    format!("{IMPORT_BEGAN_SENTENCE}{}", import.arn)
}

/// The record of ONE row the task read and could not apply: where the row came from, and
/// why it was dropped.
///
/// The reason is the record's own sentence, and it is named as the error message too, which
/// is the member a consumer reading an import's errors looks for.
fn dropped_row_record(import: &Import, dropped: &ImportItemError) -> String {
    let mut record = ::serde_json::Map::new();
    record.insert("eventType".to_string(), ITEM_IMPORT_ERROR_EVENT.into());
    record.insert("message".to_string(), dropped.reason.clone().into());
    record.insert("importArn".to_string(), import.arn.clone().into());
    record.insert("importId".to_string(), import.import_id().into());
    record.insert("tableName".to_string(), import.table_name.clone().into());
    record.insert(
        "tableArn".to_string(),
        table_arn(&import.region, &import.table_name).into(),
    );
    let mut pointer = ::serde_json::Map::new();
    pointer.insert(
        "s3Bucket".to_string(),
        import.s3_bucket_source.s3_bucket.clone().into(),
    );
    pointer.insert("s3Key".to_string(), dropped.location.s3_key.to_string().into());
    if let Some(index) = dropped.location.record_index {
        pointer.insert("recordIndex".to_string(), index.into());
    }
    record.insert(
        "itemS3Pointer".to_string(),
        ::serde_json::Value::Object(pointer),
    );
    record.insert("errorMessage".to_string(), dropped.reason.clone().into());
    rendered(record)
}

/// One record as the log event carries it: the JSON object on a single line, which is how a
/// consumer of the group reads one event as one record.
///
/// Rendered by the JSON writer, so a value the REQUEST supplied — a source object's key, an
/// attribute name inside a reason — is escaped: no such value can close the object it sits
/// in or break the record across two log events.
fn rendered(record: ::serde_json::Map<String, ::serde_json::Value>) -> String {
    ::serde_json::Value::Object(record).to_string()
}
