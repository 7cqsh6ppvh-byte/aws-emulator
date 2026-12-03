// SPDX-License-Identifier: CC0-1.0

//! What one import task REPORTS about itself to CloudWatch Logs: the stream it writes, and
//! the record it leaves there for the import, for every row it could not apply and for the
//! outcome it settled on.
//!
//! "Please check CloudWatch error logs for more details"
//! ([`super::IMPORT_FAILURE_ITEM_VALIDATION_MESSAGE`]) is the service sending an operator to
//! this leg: the log group the import names ([`super::import_log_group`]) is the only place
//! which rows an import dropped is recorded, because the figures the import reports count
//! them without naming any. So an import that RAN publishes there — a stream of its own
//! named by the import's id ([`import_log_stream_name`]), carrying the record of the task
//! beginning, one record per row it could not apply, and the record of how it ended.
//!
//! Each record is the import's own facts as JSON, under the names
//! `ImportTableDescription` reports those facts by, with the kind of record it is named
//! beside them (`eventType`) because one stream carries all three kinds: an operator reading
//! the stream and a client reading `DescribeImport` are told the same thing about the same
//! import, and nothing here is invented beside what the task counted. A row's record carries
//! WHERE it came from — the source object and its ordinal inside it
//! ([`super::ImportRecordLocation`]) — and the sentence this service states for the defect
//! it was dropped for, which is what makes a dropped row findable in the source.
//!
//! The record FORM is this emulator's own: DynamoDB publishes no schema for what it writes
//! into this group, and the model shapes it in no member, so the layout here — the member
//! names, the kinds a record names itself by ([`IMPORT_STARTED_EVENT`] and its siblings) and
//! the fixed sentences beside them — is chosen to report the facts the import itself reports
//! rather than taken from anything the service documents. A later reader should not read
//! these strings as the service's own wording. The VALUES are the import's.
//!
//! The records go in through CloudWatch Logs' OWN ingest path
//! ([`::service_common::cloudwatch_logs::delivered_over`], the one vended-logs write of this
//! tree): the group and the stream are created there and each record is one log event
//! ingested at the instant it is published, so what was published is exactly what
//! `DescribeLogStreams`, `FilterLogEvents` and `GetLogEvents` report, and every consumer the
//! destination group is configured with sees it.
//!
//! WHEN each record is published is the instant the task reached what it reports. The task
//! beginning and the rows it could not apply are reported by the call that runs it; how it
//! ENDED is reported when the task's own span is up ([`report_import_ending`]), because
//! every reader of the import reports it `IN_PROGRESS` until then — so a consumer tailing
//! the group and a client polling `DescribeImport` learn that the import is over at the same
//! instant. The INSTANTS the import itself reports (`StartTime`, `EndTime`) are members of
//! the records rather than the events' own timestamps, which are when each record reached
//! the group.
//!
//! Publishing is BEST EFFORT, as every vended-logs delivery is: the caller has already been
//! answered with the import's description, so a destination that cannot be written to loses
//! the records and is traced rather than failing the call. Call it with NO store guard held
//! — it awaits.

use ::std::sync::atomic::{AtomicUsize, Ordering};

use super::*;

/// How many import tasks may be waiting out their own span to report ENDING at once.
///
/// This emulator's own ceiling on the work one process carries at a time, like the ceilings
/// on what one import reads: each wait is one short-lived task holding one import record, so
/// the ceiling bounds what the publications of concurrent imports can occupy. Reaching it
/// costs the imports started past it the record of how their task ended
/// ([`report_import_ending`]), which is traced.
const MAX_ENDING_REPORTS_IN_FLIGHT: usize = 256;

/// How many of those waits are in flight; see [`MAX_ENDING_REPORTS_IN_FLIGHT`].
static ENDING_REPORTS_IN_FLIGHT: AtomicUsize = AtomicUsize::new(0);

/// ONE of the [`MAX_ENDING_REPORTS_IN_FLIGHT`] slots, held for as long as the wait that took
/// it runs.
///
/// Given back when this is DROPPED, so a wait that ends early — or panics — cannot leak it.
struct ReportSlot;

impl ReportSlot {
    /// Take one slot, or `None` when they are all taken: the count is only ever raised from
    /// below the ceiling, so two callers cannot both take the last one.
    fn claim() -> Option<Self> {
        ENDING_REPORTS_IN_FLIGHT
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |held| {
                (held < MAX_ENDING_REPORTS_IN_FLIGHT).then(|| held.saturating_add(1))
            })
            .ok()
            .map(|_| Self)
    }
}

impl Drop for ReportSlot {
    fn drop(&mut self) {
        ENDING_REPORTS_IN_FLIGHT.fetch_sub(1, Ordering::SeqCst);
    }
}

/// The log stream one import task reports itself in: the import's own id
/// ([`Import::import_id`]), which is what identifies the task inside the log group every
/// import of the Region shares ([`IMPORT_LOG_GROUP_NAME`]).
pub fn import_log_stream_name(import: &Import) -> String {
    import.import_id().to_string()
}

/// Publish what `import`'s task reports WHILE IT RUNS into the log group the import names:
/// the record of it beginning, and one record per row of `errors`.
///
/// `errors` are the rows the task read and could not apply, with the reason each was dropped
/// ([`ImportItemError`]) — empty for a task that applied every row it read, and for one that
/// never read a row, which still reports beginning.
///
/// How the task ENDED is reported by the wait this starts ([`report_import_ending`]), at the
/// instant the task's own span is up: an import reports `IN_PROGRESS` until then, so a record
/// of it ending published here would report an end no reader of the import can see yet.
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
    records.push(began_record(import));
    records.extend(
        errors
            .iter()
            .map(|dropped| dropped_row_record(import, dropped)),
    );
    let published = ::service_common::cloudwatch_logs::delivered_over(
        callback,
        &import.region,
        group,
        &stream,
        &records,
    )
    .await;
    report_import_ending(callback, import);
    published
}

/// Report how `import`'s task ENDED, at the instant its own span is up.
///
/// An import task does not end when the call that started it is answered: every reader
/// reports it `IN_PROGRESS` for the one span a clock-owed transition of this project takes
/// ([`STATUS_TRANSITION`]), and only then the status it settled into. So the record of it
/// ending is published at that instant, which is when a consumer tailing the group learns of
/// it — the figures it carries are the ones the task already counted, so nothing about the
/// outcome is decided by the wait.
///
/// The wait is DETACHED on purpose: the task it reports outlives the call that started it,
/// exactly as the import does. Nothing of it is unbounded — it waits one span, publishes
/// once, and only [`MAX_ENDING_REPORTS_IN_FLIGHT`] of them run at a time. Where no slot is
/// free the record is NOT published: a record of an end no reader of the import can see yet
/// would tell a consumer of the group that the import is over while `DescribeImport` still
/// answers `IN_PROGRESS`, which is worse than the record arriving for every import but the
/// ones started while this emulator already had that many spans in flight. The loss is
/// traced.
fn report_import_ending(callback: &::smithy_server_runtime::EmbeddedEmulator, import: &Import) {
    // A task that never ends reports no ending.
    let Some(ends_at) = import.ended_at else {
        return;
    };
    let Some(slot) = ReportSlot::claim() else {
        ::tracing::warn!(
            import_arn = %import.arn,
            "this emulator's import-ending reports are all in flight, so how this import's \
             task ended is not reported to its log group"
        );
        return;
    };
    let callback = callback.clone();
    let import = import.clone();
    let waiting = ends_at.duration_since(SystemTime::now()).unwrap_or_default();
    ::tokio::spawn(async move {
        let _slot = slot;
        ::tokio::time::sleep(waiting).await;
        published_ending(&callback, &import).await;
    });
}

/// The one write of the record of a task ENDING.
async fn published_ending(
    callback: &::smithy_server_runtime::EmbeddedEmulator,
    import: &Import,
) -> bool {
    let Some(group) = log_group_of(import) else {
        return false;
    };
    ::service_common::cloudwatch_logs::delivered_over(
        callback,
        &import.region,
        group,
        &import_log_stream_name(import),
        ::std::slice::from_ref(&ended_record(import)),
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

/// One instant as a log event carries it: epoch milliseconds, the unit `InputLogEvent`
/// states a timestamp in.
fn log_instant(instant: SystemTime) -> i64 {
    i64::try_from(epoch_millis(instant)).unwrap_or(i64::MAX)
}

/// What a record of the task BEGINNING names itself ([`identified`]), spelled the way this
/// service spells the values of its own status vocabulary ([`IMPORT_STATUS_IN_PROGRESS`]),
/// and the sentence it reports it in.
const IMPORT_STARTED_EVENT: &str = "IMPORT_STARTED";
/// See [`IMPORT_STARTED_EVENT`].
const IMPORT_STARTED_MESSAGE: &str = "Import started";

/// What a record of ONE row the task could not apply names itself. The sentence such a
/// record reports is the reason the row was dropped, so it has no fixed text of its own.
const ITEM_IMPORT_ERROR_EVENT: &str = "ITEM_IMPORT_ERROR";

/// What a record of the task ENDING names itself, and the sentence it reports it in: the
/// one of these pairs the status it settled into states, so the kind of record and the
/// status it reports cannot disagree.
const IMPORT_COMPLETED_EVENT: &str = "IMPORT_COMPLETED";
/// See [`IMPORT_COMPLETED_EVENT`].
const IMPORT_COMPLETED_MESSAGE: &str = "Import completed";
/// See [`IMPORT_COMPLETED_EVENT`].
const IMPORT_FAILED_EVENT: &str = "IMPORT_FAILED";
/// See [`IMPORT_COMPLETED_EVENT`].
const IMPORT_FAILED_MESSAGE: &str = "Import failed";

/// The record of the task BEGINNING: what the import was asked to do, when it began, and
/// the status it holds while it runs.
fn began_record(import: &Import) -> String {
    let mut record = ::serde_json::Map::new();
    identified(
        &mut record,
        import,
        IMPORT_STARTED_EVENT,
        IMPORT_STARTED_MESSAGE.to_string(),
    );
    record.insert("importStatus".to_string(), IMPORT_STATUS_IN_PROGRESS.into());
    record.insert(
        "startTime".to_string(),
        log_instant(import.started_at).into(),
    );
    record.insert("inputFormat".to_string(), import.input_format.clone().into());
    if let Some(compression) = import.details.input_compression_type.clone() {
        record.insert("inputCompressionType".to_string(), compression.into());
    }
    record.insert(
        "s3Bucket".to_string(),
        import.s3_bucket_source.s3_bucket.clone().into(),
    );
    if let Some(prefix) = import.s3_bucket_source.s3_key_prefix.clone() {
        record.insert("s3KeyPrefix".to_string(), prefix.into());
    }
    rendered(record)
}

/// The record of ONE row the task read and could not apply: where the row came from, and
/// why it was dropped.
///
/// The reason is the record's own sentence, and it is named as the error message too, which
/// is the member a consumer reading an import's errors looks for.
fn dropped_row_record(import: &Import, dropped: &ImportItemError) -> String {
    let mut record = ::serde_json::Map::new();
    identified(
        &mut record,
        import,
        ITEM_IMPORT_ERROR_EVENT,
        dropped.reason.clone(),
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

/// The record of how the task ENDED: the status it settled into, every figure it counted,
/// and the reason it did not finish where it did not.
fn ended_record(import: &Import) -> String {
    let mut record = ::serde_json::Map::new();
    let (ended, sentence) = if import.status == IMPORT_STATUS_FAILED {
        (IMPORT_FAILED_EVENT, IMPORT_FAILED_MESSAGE)
    } else {
        (IMPORT_COMPLETED_EVENT, IMPORT_COMPLETED_MESSAGE)
    };
    identified(&mut record, import, ended, sentence.to_string());
    record.insert("importStatus".to_string(), import.status.clone().into());
    if let Some(ended_at) = import.ended_at {
        record.insert("endTime".to_string(), log_instant(ended_at).into());
    }
    record.insert(
        "processedItemCount".to_string(),
        import.details.processed_item_count.into(),
    );
    record.insert(
        "importedItemCount".to_string(),
        import.details.imported_item_count.into(),
    );
    record.insert("errorCount".to_string(), import.details.error_count.into());
    record.insert(
        "processedSizeBytes".to_string(),
        import.details.processed_size_bytes.into(),
    );
    if let Some(failure) = import.details.failure.as_ref() {
        record.insert("failureCode".to_string(), failure.code.clone().into());
        record.insert("failureMessage".to_string(), failure.message.clone().into());
    }
    rendered(record)
}

/// WHAT a record reports and WHICH import, table and import task it is about, which every
/// record of the stream carries: the kind of record it is and the sentence it reports —
/// since one stream carries all three kinds — the import's own ARN and id, and the name and
/// ARN of the table it wrote into, as the import reports each of them.
fn identified(
    record: &mut ::serde_json::Map<String, ::serde_json::Value>,
    import: &Import,
    event_type: &str,
    message: String,
) {
    record.insert("eventType".to_string(), event_type.into());
    record.insert("message".to_string(), message.into());
    record.insert("importArn".to_string(), import.arn.clone().into());
    record.insert("importId".to_string(), import.import_id().into());
    record.insert("tableName".to_string(), import.table_name.clone().into());
    record.insert(
        "tableArn".to_string(),
        table_arn(&import.region, &import.table_name).into(),
    );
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
