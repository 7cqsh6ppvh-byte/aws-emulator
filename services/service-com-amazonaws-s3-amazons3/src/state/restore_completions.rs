// SPDX-License-Identifier: CC0-1.0

//! The COMPLETION of a restore: the event a bucket's notification configuration owes once the
//! temporary copy a `RestoreObject` asked for is there.
//!
//! A restore is TWO events, not one. "Initiate a restore request, and then wait until a
//! temporary copy of the object is available" (`RestoreObject`'s own documentation): the call
//! that asks for the copy owes `s3:ObjectRestore:Post` at once, and the copy BECOMING
//! AVAILABLE owes `s3:ObjectRestore:Completed` — the event a restore pipeline waits on to pick
//! the restored object up. The second one is owed by the CLOCK rather than by any call: it
//! falls due at the instant the copy does ([`super::ObjectRestore::available_at`], the same
//! instant every reader reports the restore as finished from through `x-amz-restore`), so the
//! store records the completion as OWED when the restore is recorded and hands it over once
//! that instant has passed ([`ComAmazonawsS3Amazons3State::due_restore_completions`]).
//!
//! Nothing sleeps for it and nothing is invented: the completion is published by the first
//! request that reaches this service at or after the instant it fell due
//! ([`publish_due_restore_completions`]), which is the same materialisation of a change the
//! clock already made due that every other due transition of this emulator performs. A
//! completion is handed over ONCE — it is taken off the owed list as it is reported — so a
//! destination receives one `s3:ObjectRestore:Completed` per restore however many requests
//! follow it, and a restore whose version or copy is gone by then owes nothing at all.

use super::*;

/// One restore whose completion this store still owes: the version it was asked for and the
/// instant its temporary copy falls due.
///
/// The ADDRESS is recorded rather than a borrow of the version, because the completion is
/// reported by a later request: the version id is the one the restored version carries
/// (`None` for a version with no id at all), which is the same address
/// [`super::Bucket::addressed_object`] resolves it by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwedRestoreCompletion {
    /// The bucket the restored version lives in — the bucket whose notification
    /// configuration owes the completion.
    pub bucket: String,
    /// The restored version's key.
    pub key: String,
    /// The restored version's own id, or `None` for a version with no id.
    pub version_id: Option<String>,
    /// When the temporary copy falls due, which is when the completion falls due with it.
    pub available_at: SystemTime,
}

/// How many restore completions one store remembers as owed at a time.
///
/// An EMULATOR ceiling, not an AWS quota: each entry is remembered until a request at or after
/// its instant reports it, so a caller restoring ever more versions without ever reading one
/// back would otherwise grow this list without end. Past it the oldest entry is dropped and
/// logged, exactly as a fan-out past its own ceiling is — the restore itself is unaffected,
/// because what a reader reports about it is computed off the version's own record.
pub const MAX_OWED_RESTORE_COMPLETIONS: usize = 1_000;

impl ComAmazonawsS3Amazons3State {
    /// Record that the restore just recorded on this address owes a completion once
    /// `available_at` has passed.
    ///
    /// A REPLACEMENT for that address, the way the restore record itself is
    /// ([`Self::restore_object_version`]): a second `RestoreObject` on one version states the
    /// copy afresh, so what is owed is the completion of the restore in force and not one per
    /// call.
    pub(super) fn owe_restore_completion(
        &mut self,
        bucket: &str,
        key: &str,
        version_id: Option<String>,
        available_at: SystemTime,
    ) {
        self.owed_restore_completions.retain(|owed| {
            owed.bucket != bucket || owed.key != key || owed.version_id != version_id
        });
        if self.owed_restore_completions.len() >= MAX_OWED_RESTORE_COMPLETIONS {
            let dropped = self.owed_restore_completions.remove(0);
            ::tracing::warn!(
                bucket = %dropped.bucket,
                key = %dropped.key,
                owed = MAX_OWED_RESTORE_COMPLETIONS,
                "this store already owes as many restore completions as it remembers; the \
                 oldest is dropped"
            );
        }
        self.owed_restore_completions.push(OwedRestoreCompletion {
            bucket: bucket.to_string(),
            key: key.to_string(),
            version_id,
            available_at,
        });
    }

    /// The restore completions the clock has made due at `instant`, TAKEN off the owed list so
    /// each is reported exactly once.
    ///
    /// An entry whose instant has not passed is left where it is, and one whose version this
    /// store no longer holds — or whose restore has since been replaced by one falling due at
    /// another instant — is dropped: the completion of a copy that is not there is an event
    /// nothing happened for.
    pub fn due_restore_completions(&mut self, instant: SystemTime) -> Vec<OwedRestoreCompletion> {
        let (due, owed): (Vec<_>, Vec<_>) = self
            .owed_restore_completions
            .drain(..)
            .partition(|owed| owed.available_at <= instant);
        self.owed_restore_completions = owed;
        due.into_iter()
            .filter(|owed| {
                self.buckets
                    .get(&owed.bucket)
                    .and_then(|held| held.addressed_object(&owed.key, owed.version_id.as_deref()))
                    .and_then(|object| object.restore.as_ref())
                    .is_some_and(|restore| restore.available_at == owed.available_at)
            })
            .collect()
    }
}

/// Publish the `s3:ObjectRestore:Completed` notifications the clock has made due, each to
/// whatever destinations the bucket's own configuration names for it.
///
/// The seam every operation that REPORTS a restore calls before it answers: the copy becoming
/// available is a change the clock made due, so the request that can observe the restore as
/// finished is the one that materialises it — a reader therefore never reports
/// `ongoing-request="false"` for a copy whose completion has not been published.
///
/// Nothing else about the store moves: the only write is taking the completion off the owed
/// list ([`ComAmazonawsS3Amazons3State::due_restore_completions`]), so a later caller sees
/// exactly what this one saw. The guard is taken here and released before the deliveries are
/// handed to the publisher, which makes them on a task of its own
/// ([`notifications::publish`]).
pub fn publish_due_restore_completions<Eng: ::std::marker::Send + ::std::marker::Sync + 'static>(
    engine: &Eng,
    ctx: &::smithy_server_runtime::OperationContext<'_>,
) {
    let Some(state) = service_state(engine) else {
        return;
    };
    let source_address = notifications::request_source_address(ctx.parts());
    let owed = {
        let mut store = state.lock();
        let due = store.due_restore_completions(SystemTime::now());
        if due.is_empty() {
            return;
        }
        // Rendered while the guard is held, the way every other fan-out of this service is:
        // what a record reports comes off the stored version.
        let mut pending = Vec::new();
        for bucket in buckets_of(&due) {
            let events: Vec<notifications::ObjectEvent> = due
                .iter()
                .filter(|owed| owed.bucket == bucket)
                .map(|owed| completion_event(&store, owed))
                .collect();
            // Each completion names the call Amazon S3 is making for it rather than the
            // request that happened to observe it: no response of this emulator carries this
            // pair, exactly as none carries the pair of a write another service recorded
            // ([`notifications::recorded_write_notifications`]).
            pending.push(notifications::pending(
                &store,
                &bucket,
                &events,
                &request_ids::RequestCorrelation::mint(),
                &source_address,
            ));
        }
        pending
    };
    for pending in owed {
        notifications::publish(ctx, pending);
    }
}

/// The object event one owed completion publishes, reporting the version the restored copy
/// belongs to as the store holds it right now.
///
/// Stamped at the instant the copy FELL DUE rather than at the instant some later request
/// observed it: the completion happened when the clock made it due, and `eventTime` is "the
/// time when Amazon S3 finished processing the request" of the change the record is of.
fn completion_event(
    store: &ComAmazonawsS3Amazons3State,
    owed: &OwedRestoreCompletion,
) -> notifications::ObjectEvent {
    let event = notifications::ObjectEvent {
        at: owed.available_at,
        ..notifications::ObjectEvent::new(
            notifications::ObjectEventKind::RestoreCompleted,
            &owed.key,
        )
    };
    match store
        .bucket(&owed.bucket)
        .and_then(|held| held.addressed_object(&owed.key, owed.version_id.as_deref()))
    {
        Some(object) => event.of_object(object),
        None => event,
    }
}

/// The buckets `owed` names, each once, in the order they are first owed.
fn buckets_of(owed: &[OwedRestoreCompletion]) -> Vec<String> {
    let mut buckets: Vec<String> = Vec::new();
    for entry in owed {
        if !buckets.iter().any(|held| held == &entry.bucket) {
            buckets.push(entry.bucket.clone());
        }
    }
    buckets
}
