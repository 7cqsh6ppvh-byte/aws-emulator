// SPDX-License-Identifier: CC0-1.0

//! The work an accepted ingestion OWES, carried out where the data really is.
//!
//! `CreateIngestionJob` and `CreateIngestionStream` answer with a record in a non-terminal
//! status while the ingestion itself is still owed, so the ingestion runs in a task of its
//! own ([`start_job`], [`start_stream`]) — the shape every other owed-work path in this
//! workspace takes. Nothing a reader of the record does performs the ingestion: a read
//! reports what the task has already accounted for.
//!
//! An ingestion source is Amazon S3's, and a stream's notifications are Amazon SQS's, so
//! neither is this service's to invent. Both are reached the way any emulated service reaches
//! another — the AWS SDK over the emulator's own in-process transport, through the operation
//! callback ([`smithy_server_runtime::OperationContext::callback`]), which opens no socket,
//! resolves no name and reaches nothing outside this process — so the objects a caller staged
//! with `PutObject` are the objects an ingestion lists and reads, and the notifications a
//! caller sent with `SendMessage` are the ones a stream takes in.
//!
//! Every number a record reports is a number this module counted: `objectsDiscovered` is the
//! keys the source LISTING answered, `objectsIngested` is the OBJECTS whose documents the
//! collection's index really TOOK ([`ServiceState::write_collection_index_documents`], the one
//! seam a document of a collection is written through), and `objectsFailed` is the rest. A
//! source read that
//! nothing ANSWERED establishes nothing, so it moves no counter and fails no ingestion — the
//! stance every cross-service resolution in this crate takes ([`super::ec2_network`]).

use std::sync::Arc;
use std::time::Duration;

use ::service_common::s3_object_read::{answered_refusal, read_object, ObjectRead};
use ::smithy_server_runtime::EmbeddedEmulator;

use super::ingestion::{
    failure_reason, IngestionCounters, INGESTION_FAILURE_DESTINATION_NOT_FOUND,
    INGESTION_FAILURE_SOURCE_ACCESS_DENIED, INGESTION_FAILURE_SOURCE_NOT_FOUND,
    INGESTION_JOB_ACTIVE, INGESTION_JOB_COMPLETED, INGESTION_JOB_CREATING, INGESTION_JOB_FAILED,
    INGESTION_STATE_COMPLETE, INGESTION_STATE_FAILED, INGESTION_STATE_IN_PROGRESS,
    INGESTION_STATE_SCANNING, INGESTION_STREAM_ACTIVE, INGESTION_STREAM_CREATING,
    INITIAL_SCAN_ENABLED,
};
use super::{ComAmazonawsOpensearchserverlessOpensearchserverlessState as ServiceState, COLLECTION_ACTIVE};

/// The most objects one ingestion round lists from one source.
///
/// EMULATOR RESOURCE GUARD, not an AWS limit: every object listed is read into memory and
/// indexed into a store this process holds, so the round is bounded rather than sized by
/// however many objects a bucket happens to hold. With [`MAX_OBJECT_BYTES`] it is also what
/// bounds the memory ONE round can hold at once (the two multiplied), which is why neither is
/// generous. Far past the handful a case stages.
const MAX_OBJECTS_PER_ROUND: i32 = 100;

/// The most bytes of ONE object an ingestion buffers. An object past it is accounted for as
/// failed rather than read, exactly as [`read_object`] reports it. Far past a document an
/// index maps.
const MAX_OBJECT_BYTES: usize = 256 * 1024;

/// How many objects one ingestion holds in memory at once.
///
/// EMULATOR RESOURCE GUARD: a round reads its keys in chunks of this size and writes each
/// chunk into the index before reading the next, so the memory one round holds is bounded by
/// this many objects of [`MAX_OBJECT_BYTES`] rather than by however many keys the round was
/// handed.
const INGEST_CHUNK: usize = 10;

/// The most notifications one drain of a stream's queue takes in: Amazon SQS's own
/// `ReceiveMessage` maximum, so one call takes a whole batch.
const MAX_NOTIFICATIONS_PER_ROUND: i32 = 10;

/// How long a stream waits between two drains of its queue.
///
/// The loop it paces is the only unbounded-in-TIME work this module does — "the stream
/// continues to ingest data until you delete it" — so the pause is what bounds the rate at
/// which one stream drives work, and the loop yields here every round, so the task is
/// stopped by the very call that stops the stream: a `DeleteIngestionStream` takes the
/// stream out of `ACTIVE` and the next round exits ([`stream_is_running`]).
const STREAM_POLL_PAUSE: Duration = Duration::from_millis(200);

/// How many times the ingestion looks again for the collection it writes into to be ACTIVE,
/// and how long one look waits.
///
/// A collection is returned in `CREATING` and settles on its own ([`super::SETTLE_AFTER`]),
/// so an ingestion created beside one waits for the destination the same way a client would
/// — by looking again, never by assuming. Generous for that span while one look is short, so
/// a destination that is ready is seen to be ready at once.
const DESTINATION_ATTEMPTS: usize = 200;
const DESTINATION_PAUSE: Duration = Duration::from_millis(25);

/// How long a bulk ingestion job REPORTS `ACTIVE` — "provisioned and ingesting" — before it
/// settles at `COMPLETED`.
///
/// A span this emulator chooses, not a duration the service documents: the job is answered in
/// a non-terminal status while the ingestion is still owed, and `ACTIVE` is the status a
/// caller ACTS on — it is the one a cancellation is accepted in — so the job holds it long
/// enough that a client polling it second by second still observes it ingesting, however
/// quickly this process reads the handful of objects a source holds. Longer than
/// [`super::SETTLE_AFTER`], the span a resource of this service settles in, for that reason,
/// and short enough to poll through.
const INGESTING_FOR: Duration = Duration::from_secs(3);

/// The member of an Amazon S3 event notification holding one record per object event, and
/// the members a record names the bucket and the object key in — the shape Amazon S3
/// documents for the notification it delivers to a queue.
const NOTIFICATION_RECORDS: &str = "Records";

/// What one source listing answered: the keys it holds, or why no object can be read from it.
enum SourceListing {
    /// The object store answered the listing, and these are the keys under the source.
    Keys(Vec<String>),
    /// The object store ANSWERED that the source is not there, or that reading it is not
    /// permitted: the failure code a record reports for it.
    Refused(&'static str),
    /// Nothing answered the listing, so nothing is known about the source.
    Unanswered,
}

/// The destination of one ingestion and the source it reads: everything the task needs after
/// it has released the store guard.
struct Plan {
    collection_arn: String,
    index_name: String,
    failure_index_name: Option<String>,
}

/// One Amazon S3 source an ingestion reads: the bucket, the account that owns it and the key
/// prefix that narrows the listing.
struct Source {
    bucket: String,
    owner: Option<String>,
    key_prefix: Option<String>,
}

/// Run the bulk ingestion the `CreateIngestionJob` call that returns this accepted.
///
/// Returns at once: the ingestion runs in a task of its own, because the create answers with
/// the job in `CREATING` while the ingestion is still owed. The caller hands over its own
/// clone of the in-process callback, so the source is read exactly where the starting call
/// was made, and REGISTERS the handle this returns
/// ([`ServiceState::register_ingestion_task`]), so the task stays abortable for as long as
/// the record it works on is held.
pub fn start_job<Eng: Send + Sync + 'static>(
    engine: Arc<Eng>,
    callback: EmbeddedEmulator,
    region: String,
    job_id: String,
) -> ::tokio::task::JoinHandle<()> {
    ::tokio::spawn(async move {
        run_job(&engine, &callback, &region, &job_id).await;
    })
}

/// Run the continuous ingestion the `CreateIngestionStream` call that returns this accepted;
/// see [`start_job`] for the handle.
pub fn start_stream<Eng: Send + Sync + 'static>(
    engine: Arc<Eng>,
    callback: EmbeddedEmulator,
    region: String,
    stream_id: String,
) -> ::tokio::task::JoinHandle<()> {
    ::tokio::spawn(async move {
        run_stream(&engine, &callback, &region, &stream_id).await;
    })
}

/// Provision the job, read its source and record what the ingestion accounted for.
async fn run_job<Eng: Send + Sync + 'static>(
    engine: &Arc<Eng>,
    callback: &EmbeddedEmulator,
    region: &str,
    job_id: &str,
) {
    ::tokio::time::sleep(super::SETTLE_AFTER).await;
    let Some(state) = super::service_state(&**engine) else {
        return;
    };

    // The job is provisioned first: `ACTIVE` is "provisioned and ingesting", and `SCANNING`
    // is "Bulk source scan in progress", which is what the listing below is. Taking the
    // status out of `CREATING` under the guard is also what keeps a second run of this task
    // from ingesting the same source twice.
    let (plan, source) = {
        let mut store = state.lock();
        store.settle_due_transitions();
        let now = super::now_epoch_millis();
        let Some(job) = store.ingestion_jobs.get_mut(job_id) else {
            return;
        };
        if job.status != INGESTION_JOB_CREATING {
            return;
        }
        job.status = INGESTION_JOB_ACTIVE.to_string();
        job.state = INGESTION_STATE_SCANNING.to_string();
        job.revision += 1;
        job.updated_at = now;
        let source = Source {
            bucket: job.source.s3.bucket.clone().unwrap_or_default(),
            owner: job.source.s3.bucket_owner_account_id.clone(),
            key_prefix: job.source.s3.key_prefix.clone(),
        };
        (
            Plan {
                collection_arn: job.collection_arn.clone(),
                index_name: job.index_name.clone(),
                failure_index_name: job.failure_index_name.clone(),
            },
            source,
        )
    };

    if !destination_is_ready(&state, &plan.collection_arn).await {
        let message = format!(
            "The collection {} this ingestion writes into is not available",
            plan.collection_arn
        );
        let mut store = state.lock();
        let now = super::now_epoch_millis();
        if let Some(job) = store.ingestion_jobs.get_mut(job_id) {
            if !job.is_stopped() {
                job.status = INGESTION_JOB_FAILED.to_string();
                job.state = INGESTION_STATE_FAILED.to_string();
                job.failure_reasons =
                    vec![failure_reason(INGESTION_FAILURE_DESTINATION_NOT_FOUND, message)];
                job.revision += 1;
                job.updated_at = now;
            }
        }
        return;
    }

    let listed = source_listing(callback, region, &source).await;
    let keys = match listed {
        SourceListing::Keys(keys) => keys,
        SourceListing::Refused(code) => {
            let message = format!(
                "The Amazon S3 source {} this ingestion reads cannot be read",
                source.bucket
            );
            let mut store = state.lock();
            let now = super::now_epoch_millis();
            if let Some(job) = store.ingestion_jobs.get_mut(job_id) {
                if !job.is_stopped() {
                    job.status = INGESTION_JOB_FAILED.to_string();
                    job.state = INGESTION_STATE_FAILED.to_string();
                    job.failure_reasons = vec![failure_reason(code, message)];
                    job.revision += 1;
                    job.updated_at = now;
                }
            }
            return;
        }
        // Nothing answered the listing, so nothing is known about the source: the job is
        // neither completed nor failed on it, and it keeps the provisioned status it reached.
        SourceListing::Unanswered => return,
    };

    {
        let mut store = state.lock();
        let now = super::now_epoch_millis();
        if let Some(job) = store.ingestion_jobs.get_mut(job_id) {
            if job.is_stopped() {
                return;
            }
            job.state = INGESTION_STATE_IN_PROGRESS.to_string();
            job.updated_at = now;
        } else {
            return;
        }
    }

    let counted = ingest_objects(callback, region, &state, &plan, &source.bucket, &keys).await;

    // What the ingestion accounted for is recorded as soon as the objects are handled, so a
    // job stopped from here on still reports the work it really did.
    {
        let mut store = state.lock();
        let now = super::now_epoch_millis();
        if let Some(job) = store.ingestion_jobs.get_mut(job_id) {
            if job.is_stopped() {
                return;
            }
            job.statistics.add(
                counted.objects_discovered,
                counted.objects_ingested,
                counted.objects_failed,
            );
            job.updated_at = now;
        } else {
            return;
        }
    }

    // `ACTIVE` -> `COMPLETED` is a transition the CLOCK owes, exactly as `CREATING` ->
    // `ACTIVE` above is: the job is answered in a non-terminal status and reports
    // "provisioned and ingesting" for a span before it settles, so a caller that polls it —
    // or cancels it, the one write that status admits — right after the create still sees the
    // job ingesting. The span is not skipped because this process read a handful of objects
    // quickly.
    ::tokio::time::sleep(INGESTING_FOR).await;

    let mut store = state.lock();
    let now = super::now_epoch_millis();
    if let Some(job) = store.ingestion_jobs.get_mut(job_id) {
        if job.is_stopped() {
            return;
        }
        job.status = INGESTION_JOB_COMPLETED.to_string();
        job.state = INGESTION_STATE_COMPLETE.to_string();
        job.revision += 1;
        job.updated_at = now;
    }
}

/// Provision the stream, run the initial scan each of its buckets asked for, and keep taking
/// in the notifications its queue delivers until the stream is gone.
async fn run_stream<Eng: Send + Sync + 'static>(
    engine: &Arc<Eng>,
    callback: &EmbeddedEmulator,
    region: &str,
    stream_id: &str,
) {
    ::tokio::time::sleep(super::SETTLE_AFTER).await;
    let Some(state) = super::service_state(&**engine) else {
        return;
    };

    // (plan, the queue the notifications arrive on, the buckets whose existing objects are
    // scanned once before the stream starts processing notifications).
    let (plan, queue_arn, initial) = {
        let mut store = state.lock();
        store.settle_due_transitions();
        let now = super::now_epoch_millis();
        let Some(stream) = store.ingestion_streams.get_mut(stream_id) else {
            return;
        };
        if stream.status != INGESTION_STREAM_CREATING {
            return;
        }
        stream.status = INGESTION_STREAM_ACTIVE.to_string();
        stream.state = INGESTION_STATE_IN_PROGRESS.to_string();
        stream.revision += 1;
        stream.updated_at = now;
        let initial: Vec<Source> = stream
            .source
            .s3
            .buckets
            .iter()
            .flatten()
            .filter(|bucket| bucket.initial_scan.as_deref() == Some(INITIAL_SCAN_ENABLED))
            .map(|bucket| Source {
                bucket: bucket.bucket.clone(),
                owner: bucket.bucket_owner_account_id.clone(),
                key_prefix: None,
            })
            .collect();
        (
            Plan {
                collection_arn: stream.collection_arn.clone(),
                index_name: stream.index_name.clone(),
                failure_index_name: stream.failure_index_name.clone(),
            },
            stream.source.s3.sqs_arn.clone(),
            initial,
        )
    };

    if !destination_is_ready(&state, &plan.collection_arn).await {
        return;
    }

    // The one-time delta scan of the objects each bucket ALREADY holds, which
    // `StreamBucketConfig$initialScan` turns on for that bucket.
    for source in &initial {
        let keys = match source_listing(callback, region, source).await {
            SourceListing::Keys(keys) => keys,
            SourceListing::Refused(_) | SourceListing::Unanswered => continue,
        };
        let counted =
            ingest_objects(callback, region, &state, &plan, &source.bucket, &keys).await;
        if !record_stream_round(&state, stream_id, &counted) {
            return;
        }
    }

    // ... and then the notifications, for as long as the stream is there to take them: "The
    // stream continues to ingest data until you delete it."
    loop {
        if !stream_is_running(&state, stream_id) {
            return;
        }
        match drain_notifications(callback, region, &queue_arn, &state, &plan, stream_id).await {
            Some(counted) => {
                if !record_stream_round(&state, stream_id, &counted) {
                    return;
                }
            }
            // Nothing answered the queue read, so there is no queue of this emulator to take
            // notifications from: the stream keeps the status it reached and this task stops
            // rather than spinning on a read nothing serves.
            None => return,
        }
        ::tokio::time::sleep(STREAM_POLL_PAUSE).await;
    }
}

/// Whether the stream `stream_id` is still one this task ingests for: it is there, and it is
/// `ACTIVE`.
fn stream_is_running(state: &::engine::ServiceState<ServiceState>, stream_id: &str) -> bool {
    let mut store = state.lock();
    store.settle_due_transitions();
    store
        .ingestion_streams
        .get(stream_id)
        .is_some_and(|stream| stream.status == INGESTION_STREAM_ACTIVE)
}

/// Add one ingestion round's outcome to the stream `stream_id`, answering whether the stream
/// is still there to add it to.
fn record_stream_round(
    state: &::engine::ServiceState<ServiceState>,
    stream_id: &str,
    counted: &IngestionCounters,
) -> bool {
    if counted.objects_discovered == 0
        && counted.objects_ingested == 0
        && counted.objects_failed == 0
    {
        return true;
    }
    let mut store = state.lock();
    let now = super::now_epoch_millis();
    match store.ingestion_streams.get_mut(stream_id) {
        Some(stream) => {
            stream.statistics.add(
                counted.objects_discovered,
                counted.objects_ingested,
                counted.objects_failed,
            );
            stream.revision += 1;
            stream.updated_at = now;
            true
        }
        None => false,
    }
}

/// Look again until the collection an ingestion writes into is `ACTIVE`, answering whether it
/// ever was.
///
/// A collection that is not `ACTIVE` has no cluster behind its endpoint, so it takes no
/// document ([`ServiceState::write_collection_index_documents`]); a collection the store no
/// longer holds never will.
async fn destination_is_ready(
    state: &::engine::ServiceState<ServiceState>,
    collection_arn: &str,
) -> bool {
    for _ in 0..DESTINATION_ATTEMPTS {
        {
            let mut store = state.lock();
            store.settle_due_transitions();
            match store.collection_by_arn(collection_arn) {
                Some(collection) if collection.status == COLLECTION_ACTIVE => return true,
                Some(_) => {}
                None => return false,
            }
        }
        ::tokio::time::sleep(DESTINATION_PAUSE).await;
    }
    false
}

/// The keys the source `source` holds, as the object store answers them.
async fn source_listing(
    callback: &EmbeddedEmulator,
    region: &str,
    source: &Source,
) -> SourceListing {
    if source.bucket.trim().is_empty() {
        return SourceListing::Refused(INGESTION_FAILURE_SOURCE_NOT_FOUND);
    }
    // Built by the shared constructor, so this hop is configured exactly as every other
    // emulated service's hop into the object store is.
    let client = ::service_common::s3_client::s3_client(callback, region);
    let mut listing = client
        .list_objects_v2()
        .bucket(bucket_name(&source.bucket))
        .max_keys(MAX_OBJECTS_PER_ROUND);
    if let Some(prefix) = source.key_prefix.as_deref().filter(|p| !p.is_empty()) {
        listing = listing.prefix(prefix);
    }
    if let Some(owner) = source.owner.as_deref().filter(|owner| !owner.is_empty()) {
        listing = listing.expected_bucket_owner(owner);
    }
    match listing.send().await {
        Ok(answered) => SourceListing::Keys(
            answered
                .contents()
                .iter()
                .filter_map(|object| object.key())
                // A key ending in `/` is the folder marker a console creates, which holds no
                // document to ingest.
                .filter(|key| !key.is_empty() && !key.ends_with('/'))
                .map(str::to_string)
                .collect(),
        ),
        Err(error) => match answered_refusal(&error) {
            ObjectRead::Absent => SourceListing::Refused(INGESTION_FAILURE_SOURCE_NOT_FOUND),
            ObjectRead::Denied => {
                SourceListing::Refused(INGESTION_FAILURE_SOURCE_ACCESS_DENIED)
            }
            ObjectRead::Served(_) | ObjectRead::Unreadable | ObjectRead::Unanswered => {
                SourceListing::Unanswered
            }
        },
    }
}

/// The bucket NAME `value` addresses: `IngestionJobS3Source$bucket` and
/// `StreamBucketConfig$bucket` are both "the name or Amazon Resource Name (ARN) of the Amazon
/// S3 bucket", and Amazon S3's own operations take the name, so an ARN is read down to the
/// bucket it names (`arn:<partition>:s3:::<bucket>`).
fn bucket_name(value: &str) -> String {
    match value.rsplit_once(':') {
        Some((prefix, bucket)) if prefix.starts_with("arn:") => bucket.to_string(),
        _ => value.to_string(),
    }
}

/// Read each of `keys` out of `bucket` and index what it holds into the ingestion's
/// destination, answering what that round accounted for.
///
/// BOUNDED on both axes, whoever named the keys: at most [`MAX_OBJECTS_PER_ROUND`] of them
/// are read at all — the listing is clamped to that many by the object store itself, and a
/// caller-written notification body is clamped to it here — and they are read in chunks of
/// [`INGEST_CHUNK`], each chunk written into the index before the next is read, so the
/// memory one call holds is bounded by the chunk and not by the key count.
async fn ingest_objects(
    callback: &EmbeddedEmulator,
    region: &str,
    state: &::engine::ServiceState<ServiceState>,
    plan: &Plan,
    bucket: &str,
    keys: &[String],
) -> IngestionCounters {
    let name = bucket_name(bucket);
    let bound = usize::try_from(MAX_OBJECTS_PER_ROUND).unwrap_or_default();
    let keys = keys.get(..keys.len().min(bound)).unwrap_or_default();
    let mut counted = IngestionCounters::default();
    for chunk in keys.chunks(INGEST_CHUNK) {
        let round = ingest_chunk(callback, region, state, plan, &name, chunk).await;
        counted.add(
            round.objects_discovered,
            round.objects_ingested,
            round.objects_failed,
        );
    }
    counted
}

/// [`ingest_objects`] for ONE chunk of keys: the read, the index write and the accounting
/// for at most [`INGEST_CHUNK`] objects.
async fn ingest_chunk(
    callback: &EmbeddedEmulator,
    region: &str,
    state: &::engine::ServiceState<ServiceState>,
    plan: &Plan,
    name: &str,
    keys: &[String],
) -> IngestionCounters {
    // One entry per object read: its key and the documents it holds, under the ids they are
    // indexed by.
    let mut offered: Vec<(String, Vec<(String, ::aws_smithy_types::Document)>)> = Vec::new();
    let mut failures: Vec<(String, &'static str)> = Vec::new();
    let mut unanswered = 0i64;
    for key in keys {
        match read_object(callback, region, name, key, None, MAX_OBJECT_BYTES).await {
            ObjectRead::Served(bytes) => match ingested_documents(key, &bytes) {
                Some(documents) => offered.push((key.clone(), documents)),
                None => failures.push((key.clone(), "the object does not hold a JSON document")),
            },
            ObjectRead::Absent => failures.push((key.clone(), "the object is not there")),
            ObjectRead::Denied => {
                failures.push((key.clone(), "reading the object is not permitted"));
            }
            ObjectRead::Unreadable => {
                failures.push((key.clone(), "the object cannot be read"));
            }
            // Nothing answered this read, so nothing is known about the object: it is counted
            // neither as ingested nor as failed.
            ObjectRead::Unanswered => unanswered += 1,
        }
    }

    let documents: Vec<(String, ::aws_smithy_types::Document)> = offered
        .iter()
        .flat_map(|(_, held)| held.iter().cloned())
        .collect();
    let mut store = state.lock();
    // An ingestion writes into the index its create NAMED, which nobody has to have declared
    // first: a write to an index the collection does not hold creates it, the one rule the
    // collection's own endpoint follows for such a write
    // ([`ServiceState::ensure_collection_index`]).
    store.ensure_collection_index(&plan.collection_arn, &plan.index_name);
    let taken = store.write_collection_index_documents(
        &plan.collection_arn,
        &plan.index_name,
        documents,
    );
    // An OBJECT is the unit the statistics count, so one is ingested once the index has taken
    // every document it holds, and not ingested when it has not — whatever reason the index
    // had for not taking one.
    let mut ingested = 0i64;
    let mut not_taken = 0i64;
    for (_, held) in &offered {
        if held.iter().all(|(id, _)| taken.contains(id)) {
            ingested = ingested.saturating_add(1);
        } else {
            not_taken = not_taken.saturating_add(1);
        }
    }
    if let Some(failure_index) = plan.failure_index_name.as_deref() {
        // "The name of the index where documents that fail to be ingested are recorded": one
        // record per object this round could not ingest, under the object's own key, so a
        // reader of that index sees which object failed and why.
        let recorded: Vec<(String, ::aws_smithy_types::Document)> = failures
            .iter()
            .map(|(key, reason)| (key.clone(), failure_document(name, key, reason)))
            .collect();
        if !recorded.is_empty() {
            store.ensure_collection_index(&plan.collection_arn, failure_index);
            store.write_collection_index_documents(
                &plan.collection_arn,
                failure_index,
                recorded,
            );
        }
    }
    let discovered = i64::try_from(keys.len())
        .unwrap_or(i64::MAX)
        .saturating_sub(unanswered);
    IngestionCounters {
        objects_discovered: discovered,
        objects_ingested: ingested,
        objects_failed: i64::try_from(failures.len())
            .unwrap_or(i64::MAX)
            .saturating_add(not_taken),
    }
}

/// The documents one ingested object holds, under the ids the index takes them by, or `None`
/// when its bytes hold no JSON document an index takes.
///
/// A bulk source object holds either ONE JSON document or a SEQUENCE of them, one per line —
/// the newline-delimited JSON a bulk source is written in — so both are read here, by the
/// maintained JSON parser this crate already reads documents with and through the one
/// conversion this crate makes of a parsed value ([`super::document_from_json`]).
///
/// The ids: an object holding one document is indexed under the object's OWN key, so a reader
/// addresses the document by the key it came from; one holding several indexes its n-th
/// document under `<key>:<n>`, counted from 1, so the documents of one object neither collide
/// with each other nor with another object's and each id still names where it came from.
///
/// BOUNDED by [`MAX_OBJECT_BYTES`], the most bytes of one object an ingestion buffers at all:
/// how many documents one object yields is bounded by how many lines fit in that, and the
/// index the documents are written into holds no more than
/// [`super::MAX_DOCUMENTS_PER_INDEX`] of them.
fn ingested_documents(
    key: &str,
    bytes: &[u8],
) -> Option<Vec<(String, ::aws_smithy_types::Document)>> {
    // One document is read whole rather than by lines, so a source written across several
    // lines is the one document it is.
    if let Ok(value) = ::serde_json::from_slice::<::serde_json::Value>(bytes) {
        // A document is an OBJECT of fields: a bare scalar or array is not one an index maps.
        if !value.is_object() {
            return None;
        }
        return Some(vec![(key.to_string(), super::document_from_json(&value)?)]);
    }

    let text = ::std::str::from_utf8(bytes).ok()?;
    let mut documents: Vec<(String, ::aws_smithy_types::Document)> = Vec::new();
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
        let value: ::serde_json::Value = ::serde_json::from_str(line).ok()?;
        if !value.is_object() {
            return None;
        }
        let position = documents.len().saturating_add(1);
        documents.push((
            format!("{key}:{position}"),
            super::document_from_json(&value)?,
        ));
    }
    (!documents.is_empty()).then_some(documents)
}

/// What the failure index records for one object that could not be ingested.
fn failure_document(bucket: &str, key: &str, reason: &str) -> ::aws_smithy_types::Document {
    ::aws_smithy_types::Document::Object(
        [
            (
                "bucket".to_string(),
                ::aws_smithy_types::Document::String(bucket.to_string()),
            ),
            (
                "objectKey".to_string(),
                ::aws_smithy_types::Document::String(key.to_string()),
            ),
            (
                "reason".to_string(),
                ::aws_smithy_types::Document::String(reason.to_string()),
            ),
        ]
        .into_iter()
        .collect(),
    )
}

/// Take in one batch of the notifications the queue `queue_arn` holds, ingesting the objects
/// they name; `None` when nothing answered the queue read.
async fn drain_notifications(
    callback: &EmbeddedEmulator,
    region: &str,
    queue_arn: &str,
    state: &::engine::ServiceState<ServiceState>,
    plan: &Plan,
    stream_id: &str,
) -> Option<IngestionCounters> {
    let queue_url = ::service_common::sqs_client::queue_url_of_arn(queue_arn)?;
    // The ONE construction of this emulator's in-process Amazon SQS client, in the shared
    // module that owns it: this task holds the transport itself rather than a request's
    // context, which is the callback-taking form.
    let client = ::service_common::sqs_client::sqs_client_over_callback(callback, region);
    let answered = match client
        .receive_message()
        .queue_url(&queue_url)
        .max_number_of_messages(MAX_NOTIFICATIONS_PER_ROUND)
        .send()
        .await
    {
        Ok(answered) => answered,
        Err(error) => {
            ::tracing::debug!(
                error = ?error,
                "an ingestion stream's queue did not answer the notification read"
            );
            return None;
        }
    };

    let mut counted = IngestionCounters::default();
    // The keys ONE drain reads, across every message in the batch: a message body is written
    // by whoever sent it, so the round's own budget — not the record count of any one body —
    // is what bounds the work.
    let mut budget = usize::try_from(MAX_OBJECTS_PER_ROUND).unwrap_or_default();
    for message in answered.messages() {
        // Checked per message rather than per round, so a `DeleteIngestionStream` stops this
        // task in the middle of a batch rather than only between batches.
        if !stream_is_running(state, stream_id) {
            return Some(counted);
        }
        for notified in notified_objects(message.body().unwrap_or_default()) {
            let taking = notified.keys.len().min(budget);
            let keys = notified.keys.get(..taking).unwrap_or_default();
            budget -= taking;
            let round =
                ingest_objects(callback, region, state, plan, &notified.bucket, keys).await;
            counted.add(
                round.objects_discovered,
                round.objects_ingested,
                round.objects_failed,
            );
            if budget == 0 {
                break;
            }
        }
        // The notification has been taken in, so it is taken OFF the queue — what a consumer
        // of a queue does with a message it has processed.
        if let Some(receipt) = message.receipt_handle() {
            if let Err(error) = client
                .delete_message()
                .queue_url(&queue_url)
                .receipt_handle(receipt)
                .send()
                .await
            {
                ::tracing::debug!(
                    error = ?error,
                    "an ingestion stream could not take a processed notification off its queue"
                );
            }
        }
    }
    Some(counted)
}

/// The objects one Amazon S3 event notification names, grouped by the bucket they are in.
struct NotifiedBucket {
    bucket: String,
    /// The keys the notification named in that bucket, each ONCE: a body naming one key
    /// twice names one object, so it is read once.
    keys: Vec<String>,
}

/// The objects one Amazon S3 event notification names, by bucket.
///
/// Amazon S3 delivers a notification as a JSON document whose `Records` each carry
/// `s3.bucket.name` and `s3.object.key`, with the key URL-encoded — so the key is decoded
/// through the framework's own decoder rather than read as given.
///
/// The body is written by whoever SENT the message, so what is read out of it is bounded
/// here as well as at the call site: a key is kept only once per bucket, and at most
/// [`MAX_OBJECTS_PER_ROUND`] keys are taken from one body, whatever its `Records` holds.
fn notified_objects(body: &str) -> Vec<NotifiedBucket> {
    let Ok(::serde_json::Value::Object(document)) = ::serde_json::from_str(body) else {
        return Vec::new();
    };
    let bound = usize::try_from(MAX_OBJECTS_PER_ROUND).unwrap_or_default();
    let mut named: Vec<NotifiedBucket> = Vec::new();
    let mut taken = 0usize;
    for record in document
        .get(NOTIFICATION_RECORDS)
        .and_then(::serde_json::Value::as_array)
        .into_iter()
        .flatten()
    {
        if taken >= bound {
            break;
        }
        let bucket = record
            .pointer("/s3/bucket/name")
            .and_then(::serde_json::Value::as_str)
            .unwrap_or_default();
        let key = record
            .pointer("/s3/object/key")
            .and_then(::serde_json::Value::as_str)
            .unwrap_or_default();
        if bucket.is_empty() || key.is_empty() {
            continue;
        }
        let key = notified_key(key);
        match named.iter_mut().find(|held| held.bucket == bucket) {
            Some(held) => {
                if held.keys.contains(&key) {
                    continue;
                }
                held.keys.push(key);
            }
            None => named.push(NotifiedBucket {
                bucket: bucket.to_string(),
                keys: vec![key],
            }),
        }
        taken += 1;
    }
    named
}

/// The object key a notification names, decoded: Amazon S3 URL-encodes the key in the
/// notification it delivers, writing a space as `+`.
fn notified_key(key: &str) -> String {
    ::smithy_server_runtime::percent_decode(&key.replace('+', " "))
}
