// SPDX-License-Identifier: CC0-1.0

//! The CHANNEL a table streams rows through: what it buffers, when the buffer
//! commits to the table, and what blocks a commit.
//!
//! A channel is not a label this service reports back: it is the record of the
//! rows a caller streamed into a table. `PutRows` writes rows to it, and the
//! rows it holds "have not yet been committed to the table" — so the channel
//! carries two counts, the rows still buffered and the rows already committed,
//! and the instant the buffered ones are due to commit. Everything a read of the
//! channel answers with is then derived from that record and the clock
//! ([`Channel::settled`]), the way a maintenance job's status is
//! ([`super::maintenance_jobs`]): nothing is canned and no count is invented per
//! read.
//!
//! A commit is blocked while the table cannot be written: the channel's modelled
//! error codes are all about the table's AWS KMS key, so whether a channel is
//! failing is read out of the KMS store for the key the table is encrypted under
//! ([`channel_failure`]) rather than stored as a flag of its own. A channel whose commit
//! is blocked keeps buffering: the rows stay buffered until the error clears,
//! which is exactly what the buffered count then reports.

use std::time::{Duration, SystemTime};

use super::BucketEncryption;

/// The one channel every table of this service streams through.
///
/// PUBLISHED, not chosen: both `PutRows` and `GetChannel` model `channelId` with
/// `@default("default")` and document that "Only `default` is supported".
pub const DEFAULT_CHANNEL_ID: &str = "default";

/// The largest payload one `PutRows` request carries.
///
/// PUBLISHED: "The maximum payload size is 50 MiB (52,428,800 bytes). If the
/// payload is larger, the request fails with a `BadRequestException` error"
/// (`smithy_query(query="doc",shape="PutRows")`).
pub const MAX_PUT_ROWS_PAYLOAD_BYTES: usize = 52_428_800;

/// The most rows one `PutRows` request carries.
///
/// PUBLISHED: "The maximum number of rows in a payload is 500,000. If the
/// payload contains more rows, the request fails with a `BadRequestException`
/// error" (`smithy_query(query="doc",shape="PutRows")`).
pub const MAX_PUT_ROWS_ROWS: u64 = 500_000;

/// How long after a write the rows a channel buffered are committed to the
/// table.
///
/// CHOSEN, not an AWS-published figure: S3 Tables commits a channel's buffer on
/// a schedule of its own, which it publishes no interval for. What matters is
/// that the span is NOT zero — a caller that reads the channel straight after
/// writing still sees the rows it has buffered and not yet committed — and that
/// it is short enough for a caller to wait for the commit rather than poll for
/// hours.
pub const CHANNEL_COMMIT_DELAY: Duration = Duration::from_secs(3);

/// How this service states a request naming a channel it does not serve: the
/// `BadRequestException` (HTTP 400) class both channel operations model, worded
/// with the one channel they document. FIXED text — the channel the request
/// named is not echoed.
pub fn unsupported_channel_message() -> String {
    format!("Only the {DEFAULT_CHANNEL_ID} channel is supported.")
}

/// How this service states a read of a channel that does not exist yet: "The
/// default channel is created the first time that `PutRows` writes to the table.
/// Until then, `GetChannel` fails with a `NotFoundException` error"
/// (`smithy_query(query="doc",shape="GetChannel")`). FIXED text, as every other
/// not-found sentence of this service.
pub const CHANNEL_NOT_FOUND_MESSAGE: &str = "The specified channel does not exist.";

/// How this service states a payload larger than [`MAX_PUT_ROWS_PAYLOAD_BYTES`]:
/// the `BadRequestException` the write models for it, worded with the published
/// bound. FIXED text — the size the request carried is not echoed.
pub fn payload_too_large_message() -> String {
    format!("The payload exceeds the maximum size of {MAX_PUT_ROWS_PAYLOAD_BYTES} bytes.")
}

/// How this service states a payload carrying more than [`MAX_PUT_ROWS_ROWS`]
/// rows: the same class, worded with the published bound.
pub fn too_many_rows_message() -> String {
    format!("The payload exceeds the maximum of {MAX_PUT_ROWS_ROWS} rows.")
}

/// How this service states a payload carrying no row at all: "the payload of
/// each request must be … with at least one row", so a payload with none names
/// nothing to write.
pub const EMPTY_PAYLOAD_MESSAGE: &str = "The payload must contain at least one row.";

/// How this service states a payload it cannot read as newline-delimited JSON:
/// the form the model documents for that `payloadFormat` ("each row is one JSON
/// object on its own line").
pub const MALFORMED_JSON_PAYLOAD_MESSAGE: &str =
    "The payload is not newline-delimited JSON: each row must be one JSON object on its own line.";

/// How this service states a payload it cannot read as Avro: the form the model
/// documents for that `payloadFormat` ("a single Apache Avro Object Container
/// File (OCF)"; "other Avro encodings, such as single-object encoding or Avro
/// data without the container, aren't accepted").
pub const MALFORMED_AVRO_PAYLOAD_MESSAGE: &str =
    "The payload is not a single Apache Avro Object Container File (OCF) of rows.";

/// How this service states an Avro payload whose DECODED size its own bytes do
/// not bound, which this service does not read: the model puts the 50 MiB bound
/// on the decoded data as well as on the payload ("the data decoded from the
/// payload is also limited to 50 MiB"), and a container whose blocks are
/// compressed or whose schema declares a collection expands without reference to
/// the bytes it was sent as
/// ([`::service_common::avro_container::bounded_read`]). The refusal names what
/// about the payload is unbounded, which is what the caller must change; a
/// container that is no container at all is the malformed payload above.
pub fn unbounded_avro_payload_message(
    unbounded: &::service_common::avro_container::UnboundedContainer,
) -> String {
    use ::service_common::avro_container::UnboundedContainer;

    match unbounded {
        UnboundedContainer::Unreadable(_) => MALFORMED_AVRO_PAYLOAD_MESSAGE.to_string(),
        UnboundedContainer::Codec(codec) => format!(
            "The payload's Avro blocks are compressed with the {codec} codec, which this \
             service does not decompress. Write the rows with the null codec."
        ),
        UnboundedContainer::Collection(named) => format!(
            "The payload's writer schema declares a value with the Avro {named} type, whose \
             values this service does not read."
        ),
        UnboundedContainer::DocumentsOwnType => {
            "The payload's writer schema declares a type it references itself, whose values \
             this service does not read."
                .to_string()
        }
        UnboundedContainer::TooInvolved => {
            "The payload's writer schema is more involved than this service reads.".to_string()
        }
    }
}

/// How this service states a row carrying a field the table has no column for:
/// "each field of the writer schema must match a column of the table". The
/// field's name is the request's own, which is what the caller must change.
pub fn unknown_column_message(field: &str) -> String {
    format!(
        "Each field of the payload must match a column of the table. The table has no column \
         named {field}."
    )
}

/// `PayloadFormat` — the encoding of the rows a write carries. Values from
/// `com.amazonaws.s3tables#PayloadFormat`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PayloadFormat {
    /// Newline-delimited JSON: each row is one JSON object on its own line.
    Json,
    /// Apache Avro data in the Object Container File (OCF) format.
    Avro,
}

impl PayloadFormat {
    /// Every modeled value, for exhaustiveness checks.
    pub const ALL: &'static [Self] = &[Self::Json, Self::Avro];

    /// The value as it goes on the wire.
    pub fn as_wire(self) -> &'static str {
        match self {
            Self::Json => "JSON",
            Self::Avro => "AVRO",
        }
    }

    /// Parse a wire value, or `None` when it names no modeled value.
    pub fn from_wire(value: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|candidate| candidate.as_wire() == value)
    }
}

/// `ChannelState` — the state a channel reports. Values from
/// `com.amazonaws.s3tables#ChannelState`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelState {
    /// The channel is operating normally.
    Active,
    /// The channel cannot commit rows to the table because of an error that
    /// requires the caller's action.
    Failing,
}

impl ChannelState {
    /// Every modeled value, for exhaustiveness checks.
    pub const ALL: &'static [Self] = &[Self::Active, Self::Failing];

    /// The value as it goes on the wire.
    pub fn as_wire(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Failing => "failing",
        }
    }
}

/// `ChannelErrorCode` — what blocks a channel from committing its buffered rows.
/// Values from `com.amazonaws.s3tables#ChannelErrorCode`, every one of which is
/// about the table's AWS KMS key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelErrorCode {
    /// S3 Tables may not use the key.
    KmsAccessDenied,
    /// The key exists but cannot be used: it is disabled, pending deletion, or
    /// pending import.
    KmsKeyDisabled,
    /// The key does not exist.
    KmsKeyNotFound,
}

impl ChannelErrorCode {
    /// Every modeled value, for exhaustiveness checks.
    pub const ALL: &'static [Self] = &[
        Self::KmsAccessDenied,
        Self::KmsKeyDisabled,
        Self::KmsKeyNotFound,
    ];

    /// The value as it goes on the wire.
    pub fn as_wire(self) -> &'static str {
        match self {
            Self::KmsAccessDenied => "kms_access_denied",
            Self::KmsKeyDisabled => "kms_key_disabled",
            Self::KmsKeyNotFound => "kms_key_not_found",
        }
    }

    /// The `errorMessage` that travels with this code: the sentences the model
    /// documents for the value, which say what the error is and what resolves it
    /// (`smithy_query(query="doc",shape="ChannelErrorCode")`). FIXED text — it
    /// describes the class and takes nothing from the request.
    pub fn message(self) -> &'static str {
        match self {
            Self::KmsAccessDenied => {
                "Amazon S3 Tables doesn't have permission to use the table's AWS Key Management \
                 Service (AWS KMS) key. To resolve this error, update the key policy so that \
                 Amazon S3 Tables can use the key."
            }
            Self::KmsKeyDisabled => {
                "The table's AWS KMS key is disabled, pending deletion, or pending import. To \
                 resolve this error, enable the key, cancel its scheduled deletion, or import its \
                 key material."
            }
            Self::KmsKeyNotFound => {
                "The table's AWS KMS key doesn't exist, for example because the key was deleted. \
                 You can't recover a deleted key or change the encryption key of an existing \
                 table. To continue writing rows, create a table that uses a KMS key that exists, \
                 and write rows to that table."
            }
        }
    }
}

/// A table's channel, as this emulator stores it.
///
/// `buffered_rows` and `commits_at` are the buffer: the rows a write left in the
/// channel and the instant they are due in the table. `committed_rows` counts
/// what has reached the table, so the two counts together are the whole of what
/// a caller streamed through the channel.
#[derive(Debug, Clone)]
pub struct Channel {
    /// The channel's id — the one this service serves
    /// ([`DEFAULT_CHANNEL_ID`]), held on the record because the id is what a
    /// request names the channel by.
    pub channel_id: String,
    /// When the channel was opened: the first `PutRows` write to the table.
    pub created_at: SystemTime,
    /// The rows written to the channel and not yet committed to the table.
    pub buffered_rows: u64,
    /// When the buffered rows are due in the table, and `None` when the channel
    /// buffers none.
    pub commits_at: Option<SystemTime>,
    /// The rows the channel has committed to the table.
    ///
    /// No operation of this model reports this count: it is the record of what
    /// the channel DID with the rows it buffered, so a commit moves them rather
    /// than dropping them, and it is what the unit tests of [`Channel::settled`]
    /// read to tell a commit from a buffer that was merely cleared.
    pub committed_rows: u64,
}

impl Channel {
    /// The channel a first write to `channel_id` opens at `at`, buffering
    /// nothing yet.
    pub fn opened(channel_id: String, at: SystemTime) -> Self {
        Self {
            channel_id,
            created_at: at,
            buffered_rows: 0,
            commits_at: None,
            committed_rows: 0,
        }
    }

    /// The channel with the commit the clock has already made due applied: a
    /// buffer whose instant has passed is in the table, so it counts as
    /// committed from that instant whether or not anybody asked.
    ///
    /// `failing` is whether the table can be written at all ([`channel_failure`]): while
    /// it cannot, no commit falls due, so the rows stay buffered — and they
    /// commit once the error clears, which is what their already-passed instant
    /// then means.
    ///
    /// Idempotent, so applying it on a read leaves the same record a write
    /// would: the instant a commit was owed at does not move because somebody
    /// asked again.
    pub fn settled(&mut self, at: SystemTime, failing: bool) {
        if failing {
            return;
        }
        if self.commits_at.is_some_and(|due| at >= due) {
            self.committed_rows = self.committed_rows.saturating_add(self.buffered_rows);
            self.buffered_rows = 0;
            self.commits_at = None;
        }
    }

    /// Record that a write of `rows` rows reached the channel at `at`: they are
    /// buffered, and the buffer is due in the table [`CHANNEL_COMMIT_DELAY`]
    /// later.
    ///
    /// The whole buffer commits as one batch, so a write that arrives while rows
    /// are still buffered joins them and the batch is due a span after the most
    /// recent write. Two counts and one instant is the whole record, so a
    /// channel written to over and over does not grow the process's memory.
    pub fn record_write(&mut self, rows: u64, at: SystemTime) {
        self.buffered_rows = self.buffered_rows.saturating_add(rows);
        // `checked_add`, so a clock far enough in the future that the span does
        // not fit cannot panic a write: such a batch is due at once.
        self.commits_at = Some(at.checked_add(CHANNEL_COMMIT_DELAY).unwrap_or(at));
    }
}

/// What blocks `encryption`'s key from being used to write the table at
/// `region`, and `None` when nothing does — which is every table encrypted with
/// an S3-managed key, since such a table names no KMS key at all.
///
/// The key is resolved in the KMS service's OWN store on the shared engine, the
/// resolution its own handlers take, so this reads exactly what that service's
/// `CreateKey`, `DisableKey` and `ScheduleKeyDeletion` wrote and the two
/// services cannot disagree about a key. The three modelled codes are the three
/// answers KMS gives: a key it resolves but whose state is not enabled is
/// `kms_key_disabled` ("disabled, pending deletion, or pending import"), a key
/// it resolves nothing for is `kms_key_not_found`, and an identifier it refuses
/// to answer about at all is `kms_access_denied`.
///
/// An engine carrying no KMS store beside this service answers nothing about any
/// key, so no channel is reported failing on evidence that is not there.
///
/// LOCKING: this takes the KMS store's guard, and must be asked with NO guard of
/// this service's own store held. The work under it is one map lookup, and no
/// KMS operation reads this service's store.
#[must_use]
pub fn channel_failure<Eng: Send + Sync + 'static>(
    engine: &Eng,
    region: &str,
    encryption: &BucketEncryption,
) -> Option<ChannelErrorCode> {
    use ::service_com_amazonaws_kms_trentservice::state as kms_store;

    // Only the algorithm that takes a key carries one, which is the invariant
    // the stored form already holds to: a table encrypted with an S3-managed key
    // names no key for KMS to answer about and nothing blocks its channel.
    let identifier = encryption.kms_key_arn.as_deref()?;
    let kms = kms_store::service_state(engine)?;
    let store = kms.lock();
    match store.resolve(region, identifier) {
        kms_store::KeyRef::Found(key) => {
            (key.reported_key_state() != kms_store::KEY_STATE_ENABLED)
                .then_some(ChannelErrorCode::KmsKeyDisabled)
        }
        kms_store::KeyRef::NotFound | kms_store::KeyRef::MalformedArn => {
            Some(ChannelErrorCode::KmsKeyNotFound)
        }
        kms_store::KeyRef::UnauthorizedAccount => Some(ChannelErrorCode::KmsAccessDenied),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: a buffer commits when its instant has passed and the channel can
    /// commit at all; while the channel cannot, the rows stay buffered however
    /// long ago the instant passed, and they commit once it can.
    #[test]
    fn a_buffer_commits_when_its_instant_has_passed_and_nothing_blocks_it() {
        let opened = SystemTime::UNIX_EPOCH;
        let mut channel = Channel::opened(DEFAULT_CHANNEL_ID.to_string(), opened);
        channel.record_write(7, opened);
        let due = opened + CHANNEL_COMMIT_DELAY;

        // (case, the instant the channel is read at, whether a commit is
        // blocked, the rows still buffered, the rows committed)
        let rows: Vec<(&str, SystemTime, bool, u64, u64)> = vec![
            ("before the instant", opened, false, 7, 0),
            (
                "a moment before the instant",
                due - Duration::from_millis(1),
                false,
                7,
                0,
            ),
            ("blocked, long after the instant", due + CHANNEL_COMMIT_DELAY, true, 7, 0),
            ("at the instant", due, false, 0, 7),
            ("after the instant, again", due + CHANNEL_COMMIT_DELAY, false, 0, 7),
        ];
        for (case, at, failing, buffered, committed) in rows {
            let mut settled = channel.clone();
            settled.settled(at, failing);
            assert_eq!(
                (settled.buffered_rows, settled.committed_rows),
                (buffered, committed),
                "case {case:?}: expected ({buffered}, {committed}) buffered and committed rows, \
                 got {actual:?}",
                actual = (settled.buffered_rows, settled.committed_rows)
            );
        }
    }

    /// RULE: the rows of a write that arrives while rows are still buffered join
    /// the buffer, and the whole buffer is due a span after the newest write.
    #[test]
    fn writes_join_the_buffer_and_the_newest_one_sets_its_instant() {
        let opened = SystemTime::UNIX_EPOCH;
        let mut channel = Channel::opened(DEFAULT_CHANNEL_ID.to_string(), opened);
        channel.record_write(2, opened);
        let second = opened + Duration::from_secs(1);
        channel.record_write(3, second);
        assert_eq!(
            channel.buffered_rows, 5,
            "case \"two writes\": expected both writes' rows buffered, got {actual}",
            actual = channel.buffered_rows
        );
        assert_eq!(
            channel.commits_at,
            Some(second + CHANNEL_COMMIT_DELAY),
            "case \"two writes\": expected the batch due a span after the newest write, got \
             {actual:?}",
            actual = channel.commits_at
        );
        // The older write's own instant has passed by now, and nothing commits
        // until the buffer's does.
        channel.settled(opened + CHANNEL_COMMIT_DELAY, false);
        assert_eq!(
            (channel.buffered_rows, channel.committed_rows),
            (5, 0),
            "case \"the older write's instant\": expected nothing committed yet, got {actual:?}",
            actual = (channel.buffered_rows, channel.committed_rows)
        );
    }

    /// RULE: a table that names no KMS key names nothing for KMS to answer
    /// about, so nothing blocks its channel, whatever algorithm it carries.
    #[test]
    fn a_table_carrying_no_key_has_nothing_blocking_its_channel() {
        let engine = ::engine::InMemoryEngine::new();
        for algorithm in super::super::SseAlgorithm::ALL {
            let encryption = BucketEncryption {
                sse_algorithm: *algorithm,
                kms_key_arn: None,
            };
            let blocked = channel_failure(&engine, "us-east-1", &encryption);
            assert!(
                blocked.is_none(),
                "case {wire:?}: expected nothing to block the channel, got {blocked:?}",
                wire = algorithm.as_wire()
            );
        }
    }

    /// RULE: a key KMS resolves nothing for blocks the channel as
    /// `kms_key_not_found` — the code the model documents for a key that does not
    /// exist.
    #[test]
    fn a_key_kms_resolves_nothing_for_blocks_the_channel_as_not_found() {
        let engine = ::engine::InMemoryEngine::new();
        // Nothing has created a KMS key, so every well-formed key ARN resolves
        // to nothing: the forms below are a key of this Region and one of
        // another, which is the same answer from this Region's endpoint.
        for key in [
            "arn:aws:kms:us-east-1:000000000000:key/00000000-0000-0000-0000-000000000000",
            "arn:aws:kms:eu-west-1:000000000000:key/11111111-1111-1111-1111-111111111111",
        ] {
            let encryption = BucketEncryption {
                sse_algorithm: super::super::SseAlgorithm::AwsKms,
                kms_key_arn: Some(key.to_string()),
            };
            let blocked = channel_failure(&engine, "us-east-1", &encryption);
            assert_eq!(
                blocked,
                Some(ChannelErrorCode::KmsKeyNotFound),
                "case {key:?}: expected the key-not-found code, got {blocked:?}"
            );
        }
    }
}
