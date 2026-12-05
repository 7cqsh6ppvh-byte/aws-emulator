// SPDX-License-Identifier: CC0-1.0

//! The DELIVERY a channel with a general purpose Amazon S3 destination performs: the records
//! its source streams hold, written into that bucket as objects.
//!
//! A channel "reads records from the specified stream and writes them to ... a general purpose
//! Amazon S3 bucket" (`CreateChannel`), so a channel that is `ACTIVE` is a RUNNING reader of
//! its source streams: nothing a client calls delivers a record, and the delivery is therefore
//! driven by a task of this process ([`drive_delivery_clock`]) rather than by a request. The
//! task is claimed ONCE per store, so exactly one reader of a channel's streams exists and no
//! record is delivered twice.
//!
//! What one delivery does:
//!
//! * it reads each source stream's shards from where this channel last got to — the delivery
//!   CURSOR, one sequence number per shard ([`Channel::delivered`]) — so each record is read
//!   once, and a record that arrived before the channel was created is not delivered at all:
//!   the channel was not reading the stream then;
//! * it writes what it read as ONE object per flush, holding those records' own bytes (the
//!   blob "is both opaque and immutable to Kinesis Data Streams, which does not inspect,
//!   interpret, or change the data in the blob in any way", `Record$Data`), one record per
//!   line, compressed as the destination's `CompressionType` asks;
//! * a record whose bytes the format its source states cannot READ — "the format of records
//!   on the source stream" (`RecordConfiguration$RecordFormatType`) — is a record that cannot
//!   be delivered, so it goes to the destination's DEAD-LETTER queue instead of to the
//!   destination: "the dead-letter queue configuration for records that cannot be delivered"
//!   (`S3DestinationConfiguration$DeadLetterQueueS3Configuration`), written into that
//!   configuration's own bucket under "the Amazon S3 key prefix for error records"
//!   (`DeadLetterQueueS3Configuration$ErrorOutputPrefix`), which is where a client recovers
//!   it from ([`DeliveryPath`]);
//! * the object is written into the destination bucket THROUGH Amazon S3's own data plane,
//!   over the emulator's in-process transport, so a delivered object is an object that
//!   service holds and `GetObject` / `ListObjectsV2` read it back like any other;
//! * the cursor advances only once Amazon S3 has TAKEN the object, so a destination that
//!   cannot take it (a bucket that does not exist, a bucket owned by another account) leaves
//!   the records undelivered for a later attempt instead of losing them.
//!
//! One flush carries the records of ONE path, and a shard contributes a CONTIGUOUS run of its
//! undelivered records to it: the cursor is one high-water mark per shard, so a record bound
//! for the other path ends that shard's contribution and is carried by the next flush. Both
//! paths therefore keep a delivery exactly-once, and no record of either path is dropped.
//!
//! `DataFreshnessInSeconds` is "the maximum age, in seconds, of undelivered data before the
//! channel delivers it to the destination" — an upper bound on how long a record may wait, not
//! a wait: this delivery flushes what it finds at each wake-up, which is inside that bound for
//! every value the member admits.
//!
//! Nothing here leaves the process, and nothing here is synthesised: the bytes written are the
//! producer's own, and the object is recorded by the service that owns objects.
//!
//! LOCK ORDER: the channel store is taken and RELEASED before Amazon S3 is called, and taken
//! again to advance the cursor — no guard is held across an await.

use ::std::io::Write;
use ::std::sync::Arc;
use ::std::time::{Duration, SystemTime};

use super::{
    sequence_number_le, Channel, ComAmazonawsKinesisKinesis20131202State, RegionalName,
    CHANNEL_ACTIVE,
};

/// How often an active channel's source streams are polled for records to deliver.
///
/// The span is this emulator's own: AWS states only the upper bound a record may wait
/// (`S3DestinationConfiguration$DataFreshnessInSeconds`), so the delivery is made promptly and
/// well inside it. It is never zero, so a wake-up costs a sleep rather than a spin.
pub const DELIVERY_POLL_SPAN: Duration = Duration::from_millis(250);

/// How long a channel whose destination did not take a delivery waits before trying again.
///
/// The emulator's own back-off, for the same reason the poll span is one: a destination that
/// cannot take an object (it does not exist yet, or it belongs to another account) must not be
/// written to at the poll rate, and the records stay undelivered either way.
pub const DELIVERY_RETRY_SPAN: Duration = Duration::from_secs(2);

/// How many records ONE delivery may carry. The emulator's own ceiling: it bounds the object
/// one flush builds in memory, and what is left over is delivered by the next wake-up.
const MAX_RECORDS_PER_DELIVERY: usize = 500;

/// How many bytes of record data ONE delivery may carry, bounding the same object.
const MAX_BYTES_PER_DELIVERY: usize = 4 * 1024 * 1024;

/// How many wake-ups one delivery task serves before handing over to a fresh one, so no task
/// runs unboundedly long.
const MAX_DELIVERY_WAKE_UPS: usize = 4_000;

/// The media type a delivered object is stored with: the channel writes the records' own
/// opaque bytes, so the object carries the type of an opaque byte stream, and what those bytes
/// were encoded with is stated by the object's content coding instead.
const DELIVERED_CONTENT_TYPE: &str = "application/octet-stream";

/// The media type an object on the dead-letter path is stored with: its bytes are the entry
/// describing the record that could not be delivered ([`dead_letter_entry`]), which is a JSON
/// document rather than the record's opaque bytes.
const DEAD_LETTER_CONTENT_TYPE: &str = "application/json";

/// The media type an object written on `path` carries.
fn content_type_of(path: DeliveryPath) -> &'static str {
    match path {
        DeliveryPath::Destination => DELIVERED_CONTENT_TYPE,
        DeliveryPath::DeadLetter => DEAD_LETTER_CONTENT_TYPE,
    }
}

/// What separates two records inside one delivered object, so an object holding a flush of
/// several records is readable as one record per line.
const RECORD_DELIMITER: &[u8] = b"\n";

/// The record formats whose bytes have to PARSE before a record can be delivered, as
/// `RecordConfiguration$RecordFormatType` spells them: "JSON - Supported for both general
/// purpose Amazon S3 and streaming table destinations", "GSR_JSON - Supported only for
/// streaming table (Amazon S3 Tables) destinations" — a record of either names a JSON
/// document, so bytes that are not one cannot be read in that format.
const RECORD_FORMAT_JSON: &str = "JSON";
const RECORD_FORMAT_GSR_JSON: &str = "GSR_JSON";

/// The format whose records are text: "STRING - Supported only for general purpose Amazon S3
/// destinations" (`RecordConfiguration$RecordFormatType`), so bytes that are not a valid
/// encoding of text cannot be read in it either. `BYTE_ARRAY` states no shape at all — every
/// byte sequence is one — so a record of that format always reads.
const RECORD_FORMAT_STRING: &str = "STRING";

/// WHERE one record of a channel's source goes: the destination it configures, or the
/// dead-letter queue that destination configures "for records that cannot be delivered"
/// (`S3DestinationConfiguration$DeadLetterQueueS3Configuration`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DeliveryPath {
    /// The destination's own bucket, under the key its `OutputKeyTemplate` renders.
    Destination,
    /// The dead-letter queue's bucket, under its `ErrorOutputPrefix`.
    DeadLetter,
}

/// Both paths, in the order one wake-up flushes them.
const DELIVERY_PATHS: [DeliveryPath; 2] = [DeliveryPath::Destination, DeliveryPath::DeadLetter];

/// Whether `data` is a record the format `record_format` can READ ([`RECORD_FORMAT_JSON`],
/// [`RECORD_FORMAT_STRING`]). A format this service does not know the shape of states no
/// shape to fail, so its records read: the delivery never dead-letters a record on a rule it
/// cannot state.
fn reads_as(data: &[u8], record_format: &str) -> bool {
    match record_format {
        RECORD_FORMAT_JSON | RECORD_FORMAT_GSR_JSON => {
            ::serde_json::from_slice::<::serde_json::Value>(data).is_ok()
        }
        RECORD_FORMAT_STRING => ::std::str::from_utf8(data).is_ok(),
        _ => true,
    }
}

/// Where a record of `record_format` carrying `data` goes ([`reads_as`]).
fn path_of(data: &[u8], record_format: &str) -> DeliveryPath {
    if reads_as(data, record_format) {
        DeliveryPath::Destination
    } else {
        DeliveryPath::DeadLetter
    }
}

/// How many times a record a channel cannot deliver is attempted: reading it in the format
/// its source states is what fails, so every attempt fails the same way and the record is
/// dead-lettered on the FIRST one.
const DEAD_LETTER_ATTEMPTS_MADE: u32 = 1;

/// What the entry of a dead-lettered record states went wrong: the code names what the record
/// failed to BE, which is what the format its source states asked of it.
///
/// A format that names JSON documents refuses a record that is not one as invalid JSON, which
/// is the code the service answers; the code for the format that names TEXT is the same
/// family's — AWS publishes no code for it, so that one is this emulator's own, as is the
/// SENTENCE each of them carries.
const DEAD_LETTER_INVALID_JSON_CODE: &str = "Record.InvalidJson";
const DEAD_LETTER_INVALID_STRING_CODE: &str = "Record.InvalidString";

/// The code and the sentence the entry of a record `record_format` could not read states
/// ([`DEAD_LETTER_INVALID_JSON_CODE`]).
fn dead_letter_fault(record_format: &str) -> (&'static str, &'static str) {
    match record_format {
        RECORD_FORMAT_STRING => (
            DEAD_LETTER_INVALID_STRING_CODE,
            "The record could not be read as a string.",
        ),
        _ => (
            DEAD_LETTER_INVALID_JSON_CODE,
            "The record could not be parsed as JSON.",
        ),
    }
}

/// ONE dead-lettered record, as the object written for it holds it: a JSON document carrying
/// the record's own bytes — which is what a client recovers the record FROM — beside what
/// could not be done with them, the source stream and the record's own sequence number it came
/// from, when the record arrived and when the attempt ended.
fn dead_letter_entry(
    record: &super::DataRecord,
    stream_arn: &str,
    record_format: &str,
    at: SystemTime,
) -> Vec<u8> {
    let (error_code, error_message) = dead_letter_fault(record_format);
    let entry = ::serde_json::json!({
        "attemptsMade": DEAD_LETTER_ATTEMPTS_MADE,
        // The one reading of an instant as epoch milliseconds this tree has
        // ([`stated_millis`]), so an instant a document states and an instant a token carries
        // cannot disagree.
        "arrivalTimestamp": stated_millis(record.arrived_at),
        "attemptEndingTimestamp": stated_millis(at),
        "errorCode": error_code,
        "errorMessage": error_message,
        "rawData": ::aws_smithy_types::base64::encode(record.data.as_slice()),
        "sequenceNumber": record.sequence_number,
        "streamArn": stream_arn,
    });
    entry.to_string().into_bytes()
}

/// This tree's ONE reading of an instant as epoch milliseconds (`super::epoch_millis`),
/// narrowed to the number a JSON document states one as; `0` for an instant no number of
/// milliseconds reaches, which no record of this store carries.
fn stated_millis(at: SystemTime) -> u64 {
    u64::try_from(super::epoch_millis(at)).unwrap_or_default()
}

/// The bucket a flush on `path` is written into, its expected owner, and the key prefix every
/// key it writes carries. `None` for a path whose configured `BucketARN` names no bucket,
/// which delivers nothing rather than writing somewhere else.
///
/// The dead-letter prefix is the configured one — "the Amazon S3 key prefix for error records"
/// (`DeadLetterQueueS3Configuration$ErrorOutputPrefix`) — and, for a configuration that names
/// none, the prefix the dead-letter queue a destination gets BY DEFAULT carries
/// ([`super::DEFAULT_ERROR_OUTPUT_PREFIX`]): the dead-letter bucket may be the destination
/// bucket itself, so an error record always lands under a prefix of its own rather than among
/// the delivered objects.
fn target_of(
    destination: &crate::ops::types::S3DestinationDescription,
    path: DeliveryPath,
) -> Option<(&str, &str, &str)> {
    match path {
        DeliveryPath::Destination => {
            let storage = &destination.storage_configuration;
            Some((
                bucket_name(&storage.bucket_arn)?,
                storage.expected_bucket_owner.as_str(),
                "",
            ))
        }
        DeliveryPath::DeadLetter => {
            let queue = &destination.dead_letter_queue_s3_configuration;
            Some((
                bucket_name(&queue.bucket_arn)?,
                queue.expected_bucket_owner.as_str(),
                queue
                    .error_output_prefix
                    .as_deref()
                    .unwrap_or(super::DEFAULT_ERROR_OUTPUT_PREFIX),
            ))
        }
    }
}

/// The template a destination that names no `OutputKeyTemplate` delivers under: "If not
/// specified, a default template is used" (`S3StorageConfiguration$OutputKeyTemplate`), whose
/// text AWS does not state — so this is the emulator's own, built from the variables below: the
/// channel, the calendar fields of the delivery's instant, and the first record it carries,
/// which is what keeps two deliveries of one channel at two keys.
pub const DEFAULT_OUTPUT_KEY_TEMPLATE: &str =
    "!{channel-name}/!{yyyy}/!{MM}/!{dd}/!{HH}/!{mm}/!{ss}/!{sequence-number}!{extension}";

/// What opens a VARIABLE of a key template, and what closes one: a template states a variable
/// as `!{<variable>}`, which is the form the refusal of an invalid one spells it in
/// ([`invalid_output_key_template_variable_message`]). Text outside a variable is the key as
/// written.
const VARIABLE_OPEN: &str = "!{";
const VARIABLE_CLOSE: char = '}';

/// The variable standing for the name of the channel making the delivery.
const CHANNEL_NAME_VARIABLE: &str = "channel-name";

/// The variable standing for the id of that channel.
const CHANNEL_ID_VARIABLE: &str = "channel-id";

/// The variables standing for the calendar fields of the delivery's instant, in UTC, each
/// named by the pattern letters that field is written with and rendered zero-padded to that
/// many digits.
const YEAR_VARIABLE: &str = "yyyy";
const MONTH_VARIABLE: &str = "MM";
const DAY_VARIABLE: &str = "dd";
const HOUR_VARIABLE: &str = "HH";
const MINUTE_VARIABLE: &str = "mm";
const SECOND_VARIABLE: &str = "ss";

/// The variable standing for the sequence number of the first record the object holds. Every
/// delivery of one channel starts at a record no earlier delivery carried, so this is what
/// tells two deliveries made inside one second apart.
const SEQUENCE_NUMBER_VARIABLE: &str = "sequence-number";

/// The variable standing for the delivered object's file extension: the suffix the coding its
/// bytes carry is named by, and nothing at all for an object delivered uncompressed
/// ([`object_extension`]).
const EXTENSION_VARIABLE: &str = "extension";

/// The variables a key template may name.
///
/// The model states no set of them, so the set a template may name is the set this service
/// EXPANDS: a template naming one it does not expand would render the variable's own text into
/// the key instead of a value, which is not the key the caller asked for — so it is refused
/// rather than delivered under ([`invalid_output_key_template_variable_message`]).
const OUTPUT_KEY_TEMPLATE_VARIABLES: &[&str] = &[
    CHANNEL_NAME_VARIABLE,
    CHANNEL_ID_VARIABLE,
    YEAR_VARIABLE,
    MONTH_VARIABLE,
    DAY_VARIABLE,
    HOUR_VARIABLE,
    MINUTE_VARIABLE,
    SECOND_VARIABLE,
    SEQUENCE_NUMBER_VARIABLE,
    EXTENSION_VARIABLE,
];

/// The `CompressionType` values a destination's objects are encoded under, and the content
/// coding each one names: "NONE - No compression", "GZIP - gzip compression", "ZSTD -
/// Zstandard compression" (`S3StorageConfiguration$CompressionType`).
const COMPRESSION_NONE: &str = "NONE";
const COMPRESSION_GZIP: &str = "GZIP";
const COMPRESSION_ZSTD: &str = "ZSTD";

/// Where this channel last got to in one shard of one source stream, as a key of
/// [`Channel::delivered`]: the stream's ARN and the shard's id, which together name the shard
/// a sequence number belongs to.
pub fn cursor_key(stream_arn: &str, shard_id: &str) -> String {
    format!("{stream_arn}#{shard_id}")
}

/// The ARN vendor (service namespace) of a bucket, which a destination's `BucketARN` has to
/// name: `^arn:aws[-a-z0-9]*:s3:::[a-z0-9._-]{3,63}$` (`S3StorageConfiguration$BucketARN`).
const S3_ARN_VENDOR: &str = "s3";

/// The bucket a `BucketARN` names: a bucket ARN names the bucket as its whole resource field
/// (an account-less, Region-less resource), so it is what the tree's ONE reading of an ARN
/// reports as that field (`service_common::arn`). `None` for a value that is not a
/// well-formed Amazon S3 resource ARN.
pub fn bucket_name(bucket_arn: &str) -> Option<&str> {
    let arn = ::service_common::arn::parse_of(bucket_arn, S3_ARN_VENDOR)?;
    (!arn.resource.is_empty()).then_some(arn.resource)
}

/// How `CreateChannel` refuses an `OutputKeyTemplate` whose text does not name a key inside
/// the key space it states: FIXED text, which is also the statement of that rule.
pub const OUTPUT_KEY_TEMPLATE_INVALID_MESSAGE: &str =
    "OutputKeyTemplate must not contain consecutive periods, period-only path segments, or \
     start with /";

/// How it refuses one whose separators name no segment between them: FIXED text too.
pub const OUTPUT_KEY_TEMPLATE_CONSECUTIVE_SLASHES_MESSAGE: &str =
    "OutputKeyTemplate must not contain consecutive slashes (//)";

/// How it refuses one whose variable is opened and never closed: FIXED text too.
pub const OUTPUT_KEY_TEMPLATE_UNCLOSED_VARIABLE_MESSAGE: &str =
    "OutputKeyTemplate contains an unclosed variable placeholder";

/// How it refuses one naming a variable the service does not expand
/// ([`OUTPUT_KEY_TEMPLATE_VARIABLES`]): built FROM the template, so the variable at fault
/// names it, in the `!{<variable>}` form a template states one in.
pub fn invalid_output_key_template_variable_message(variable: &str) -> String {
    format!("OutputKeyTemplate contains invalid variable: {VARIABLE_OPEN}{variable}{VARIABLE_CLOSE}")
}

/// Why a caller's `OutputKeyTemplate` is not a template for an object key, if it is not.
///
/// The template "is used to construct the Amazon S3 object key for delivered objects"
/// (`S3StorageConfiguration$OutputKeyTemplate`), so every key it renders has to lie inside the
/// key space the template itself states, and every part of it has to render something. What is
/// refused, wherever in the template it appears:
///
/// * CONSECUTIVE PERIODS, which are how a key escapes the prefix the rest of the template
///   states — the condition a client relies on the destination staying inside — and a
///   PERIOD-ONLY path segment, which names the position it sits in rather than an object under
///   it, and a leading `/`, which names no first segment at all
///   ([`OUTPUT_KEY_TEMPLATE_INVALID_MESSAGE`]);
/// * CONSECUTIVE SLASHES, which name no segment between them
///   ([`OUTPUT_KEY_TEMPLATE_CONSECUTIVE_SLASHES_MESSAGE`]);
/// * a VARIABLE that is opened and never closed, which renders no value at all
///   ([`OUTPUT_KEY_TEMPLATE_UNCLOSED_VARIABLE_MESSAGE`]);
/// * a VARIABLE this service does not expand, which would put its own text in the key instead
///   of a value ([`invalid_output_key_template_variable_message`]).
///
/// The sentence alone is answered, so the caller's operation refuses it with the error ITS
/// model declares for an input the service validates before it provisions anything.
pub fn output_key_template_refusal(template: &str) -> Option<String> {
    let names_an_object_key = !template.contains("..")
        && !template.starts_with('/')
        && !template
            .split('/')
            .any(|segment| !segment.is_empty() && segment.chars().all(|period| period == '.'));
    if !names_an_object_key {
        return Some(OUTPUT_KEY_TEMPLATE_INVALID_MESSAGE.to_string());
    }
    if template.contains("//") {
        return Some(OUTPUT_KEY_TEMPLATE_CONSECUTIVE_SLASHES_MESSAGE.to_string());
    }
    for variable in template.split(VARIABLE_OPEN).skip(1) {
        let Some((name, _)) = variable.split_once(VARIABLE_CLOSE) else {
            return Some(OUTPUT_KEY_TEMPLATE_UNCLOSED_VARIABLE_MESSAGE.to_string());
        };
        if !OUTPUT_KEY_TEMPLATE_VARIABLES.contains(&name) {
            return Some(invalid_output_key_template_variable_message(name));
        }
    }
    None
}

/// What one delivery's key is rendered FROM: the channel making it, the instant it is made at,
/// and the first record the object holds. One value per variable of
/// [`OUTPUT_KEY_TEMPLATE_VARIABLES`], so the catalog and the rendering cannot disagree about
/// which variables exist.
#[derive(Debug, Clone, Copy)]
struct KeyParts<'delivery> {
    /// `ChannelName`, which "is unique within your Amazon Web Services account and Amazon Web
    /// Services Region" (`CreateChannelInput$ChannelName`).
    channel_name: &'delivery str,
    /// `ChannelId`, the id the create minted for the channel.
    channel_id: &'delivery str,
    /// The sequence number of the first record the delivered object holds.
    sequence_number: &'delivery str,
    /// The file extension the delivered object's own bytes earn ([`object_extension`]).
    extension: &'delivery str,
    /// The instant the delivery is made at.
    at: SystemTime,
}

impl KeyParts<'_> {
    /// What `variable` stands for in this delivery, or `None` for one this service does not
    /// expand — which a template cannot carry, because the create naming it was refused.
    fn value_of(self, variable: &str) -> Option<String> {
        match variable {
            CHANNEL_NAME_VARIABLE => Some(self.channel_name.to_string()),
            CHANNEL_ID_VARIABLE => Some(self.channel_id.to_string()),
            SEQUENCE_NUMBER_VARIABLE => Some(self.sequence_number.to_string()),
            EXTENSION_VARIABLE => Some(self.extension.to_string()),
            _ => calendar_field(self.at, variable),
        }
    }
}

/// The key one delivery is written under: [`rendered_key`], made UNIQUE to this delivery.
///
/// Two deliveries of one channel must never write one key: the second would replace the
/// records of the first, which were already counted as delivered and would then be readable
/// nowhere. The sequence number of the first record an object holds is unique inside the
/// channel — every delivery starts past the cursor the last one advanced — so a template that
/// names `!{sequence-number}` already renders a key of its own, and one that does not has that
/// sequence number appended to what it rendered.
fn delivery_key(template: &str, parts: KeyParts<'_>) -> String {
    let rendered = rendered_key(template, parts);
    if template.contains(&format!(
        "{VARIABLE_OPEN}{SEQUENCE_NUMBER_VARIABLE}{VARIABLE_CLOSE}"
    )) {
        return rendered;
    }
    format!("{rendered}-{}", parts.sequence_number)
}

/// The key `template` renders for this delivery: each VARIABLE this service expands replaced
/// by what it stands for ([`KeyParts`]). Text outside a variable is the key as written, and a
/// template naming a variable this service does not expand never reaches here: the create that
/// named it was refused ([`output_key_template_refusal`]).
fn rendered_key(template: &str, parts: KeyParts<'_>) -> String {
    let mut key = template.to_string();
    for variable in OUTPUT_KEY_TEMPLATE_VARIABLES {
        let Some(value) = parts.value_of(variable) else {
            continue;
        };
        key = key.replace(&format!("{VARIABLE_OPEN}{variable}{VARIABLE_CLOSE}"), &value);
    }
    key
}

/// The file extension an object delivered under `compression` carries: the suffix that
/// coding's own format is named by, and NOTHING for an object delivered uncompressed, whose
/// bytes are the records' own and carry no container of their own.
fn object_extension(compression: &str) -> &'static str {
    match compression {
        COMPRESSION_GZIP => ".gz",
        COMPRESSION_ZSTD => ".zst",
        _ => "",
    }
}

/// The calendar field `variable` names, read off `at` in UTC and zero-padded to the width the
/// variable's own pattern letters state; `None` when `variable` names no calendar field, and
/// for an instant the calendar cannot place (`SystemTime` reaches further than the date library
/// does, so such an instant is answered with no field instead of panicking inside the
/// conversion).
fn calendar_field(at: SystemTime, variable: &str) -> Option<String> {
    use ::chrono::{Datelike, Timelike};

    let since_epoch = at.duration_since(SystemTime::UNIX_EPOCH).ok()?;
    let seconds = i64::try_from(since_epoch.as_secs()).ok()?;
    let placed = ::chrono::DateTime::from_timestamp(seconds, 0)?;
    Some(match variable {
        YEAR_VARIABLE => format!("{:04}", placed.year()),
        MONTH_VARIABLE => format!("{:02}", placed.month()),
        DAY_VARIABLE => format!("{:02}", placed.day()),
        HOUR_VARIABLE => format!("{:02}", placed.hour()),
        MINUTE_VARIABLE => format!("{:02}", placed.minute()),
        SECOND_VARIABLE => format!("{:02}", placed.second()),
        _ => return None,
    })
}

/// `body` encoded as `compression` asks, beside the content coding the encoded object carries.
/// `None` for a value no coding is known for, which delivers nothing rather than an object
/// whose bytes do not match what the destination says they are.
fn compressed(body: Vec<u8>, compression: &str) -> Option<(Vec<u8>, Option<String>)> {
    match compression {
        COMPRESSION_NONE => Some((body, None)),
        COMPRESSION_GZIP => {
            let mut encoder =
                ::flate2::write::GzEncoder::new(Vec::new(), ::flate2::Compression::default());
            encoder.write_all(&body).ok()?;
            Some((
                encoder.finish().ok()?,
                Some(COMPRESSION_GZIP.to_ascii_lowercase()),
            ))
        }
        COMPRESSION_ZSTD => Some((
            ::ruzstd::encoding::compress_to_vec(
                body.as_slice(),
                ::ruzstd::encoding::CompressionLevel::Fastest,
            ),
            Some(COMPRESSION_ZSTD.to_ascii_lowercase()),
        )),
        _ => None,
    }
}

/// ONE object a channel owes its destination, with everything the write needs and the cursor
/// it advances once the write is taken.
#[derive(Debug)]
struct PendingDelivery {
    /// The channel the delivery belongs to, as its record is keyed.
    channel: RegionalName,
    /// The destination bucket, its expected owner, and the key the object is written under.
    bucket: String,
    expected_bucket_owner: String,
    key: String,
    /// The object's bytes, already encoded, and the coding they carry.
    body: Vec<u8>,
    content_encoding: Option<String>,
    /// The media type the object's bytes carry, before the coding above is applied.
    content_type: &'static str,
    /// "The Amazon S3 storage class for delivered objects"
    /// (`S3StorageConfiguration$StorageClass`), when the destination names one.
    storage_class: Option<String>,
    /// Where each shard's cursor stands once this object is taken.
    cursors: Vec<(String, String)>,
}

/// ONE object's worth of records, before the destination's compression is applied to it: the
/// bytes it holds, where each shard's cursor stands once it has been taken, and the sequence
/// number of the first record it carries, which is what its key is rendered from.
#[derive(Debug)]
struct Flush {
    body: Vec<u8>,
    cursors: Vec<(String, String)>,
    first: String,
}

/// One record a channel has not delivered yet, beside the cursor of the shard it sits in.
struct Candidate<'store> {
    cursor: String,
    record: &'store super::DataRecord,
    /// The ARN of the source stream the record was read from
    /// (`ChannelStreamConfiguration$StreamARN`).
    stream_arn: &'store str,
    /// "The format of records on the source stream"
    /// (`RecordConfiguration$RecordFormatType`) the record was read in.
    record_format: &'store str,
}

/// Every object the store owes at `now`, read from the channels and the streams as they
/// stand: the one its destination is owed, and one per record it cannot deliver, which its
/// dead-letter queue is owed. Writes nothing: the cursor advances only once the write has
/// been taken ([`deliver_due`]).
fn take_due(
    store: &ComAmazonawsKinesisKinesis20131202State,
    now: SystemTime,
) -> Vec<PendingDelivery> {
    let mut pending = Vec::new();
    for (key, channel) in &store.channels {
        // "After provisioning is complete, Amazon Kinesis Data Streams sets the state to
        // ACTIVE" (`CreateChannel`): a channel that is not active yet is not reading its
        // streams, and one whose last delivery was refused waits out its back-off.
        if channel.status(now) != CHANNEL_ACTIVE
            || channel.delivery_retry_at.is_some_and(|at| now < at)
        {
            continue;
        }
        let Some(destination) = channel.s3_destination.as_ref() else {
            continue;
        };
        let storage = &destination.storage_configuration;
        for path in DELIVERY_PATHS {
            let Some((bucket, expected_bucket_owner, prefix)) = target_of(destination, path) else {
                continue;
            };
            for flush in flushes(store, channel, now, path) {
                let Some((body, content_encoding)) =
                    compressed(flush.body, &storage.compression_type)
                else {
                    ::tracing::warn!(
                        channel = %channel.name,
                        compression_type = ?storage.compression_type,
                        "no content coding is known for this destination's compression type, so \
                         nothing was delivered for it"
                    );
                    continue;
                };
                // The key the destination's own template renders, under the path's prefix: the
                // dead-letter configuration states a prefix rather than a template, so an
                // error record's key is that prefix followed by the key this flush would have
                // been delivered under — which is what keeps two flushes of one channel at two
                // keys on either path.
                let rendered = delivery_key(
                    storage
                        .output_key_template
                        .as_deref()
                        .unwrap_or(DEFAULT_OUTPUT_KEY_TEMPLATE),
                    KeyParts {
                        channel_name: &channel.name,
                        channel_id: &channel.id,
                        sequence_number: &flush.first,
                        extension: object_extension(&storage.compression_type),
                        at: now,
                    },
                );
                pending.push(PendingDelivery {
                    channel: key.clone(),
                    bucket: bucket.to_string(),
                    expected_bucket_owner: expected_bucket_owner.to_string(),
                    key: format!("{prefix}{rendered}"),
                    body,
                    content_encoding,
                    content_type: content_type_of(path),
                    // The storage class the configuration states is the destination's, and it
                    // is stated for "delivered objects"
                    // (`S3StorageConfiguration$StorageClass`) — so the object carrying records
                    // that could not be delivered is written under it too, there being no
                    // other class configured.
                    storage_class: storage.storage_class.clone(),
                    cursors: flush.cursors,
                });
            }
        }
    }
    pending
}

/// Every object `channel` owes on `path` at `now`, in the order its records sit in the shard:
/// ONE object for everything the destination is owed, and one object PER record the
/// dead-letter queue is owed, because an error record is written as a document of its own
/// ([`dead_letter_entry`]).
fn flushes(
    store: &ComAmazonawsKinesisKinesis20131202State,
    channel: &Channel,
    now: SystemTime,
    path: DeliveryPath,
) -> Vec<Flush> {
    let taken = undelivered(store, channel, now, path);
    match path {
        DeliveryPath::Destination => {
            let Some(first) = taken.first() else {
                return Vec::new();
            };
            let mut body = Vec::new();
            // One cursor per shard, standing at the LAST record of that shard this object
            // carries; the walk visits a shard's records in order, so the last one wins.
            let mut cursors: ::std::collections::BTreeMap<String, String> =
                ::std::collections::BTreeMap::new();
            let first = first.record.sequence_number.clone();
            for candidate in &taken {
                body.extend_from_slice(&candidate.record.data);
                body.extend_from_slice(RECORD_DELIMITER);
                cursors.insert(
                    candidate.cursor.clone(),
                    candidate.record.sequence_number.clone(),
                );
            }
            vec![Flush {
                body,
                cursors: cursors.into_iter().collect(),
                first,
            }]
        }
        DeliveryPath::DeadLetter => taken
            .into_iter()
            .map(|candidate| Flush {
                body: dead_letter_entry(
                    candidate.record,
                    candidate.stream_arn,
                    candidate.record_format,
                    now,
                ),
                cursors: vec![(
                    candidate.cursor,
                    candidate.record.sequence_number.clone(),
                )],
                first: candidate.record.sequence_number.clone(),
            })
            .collect(),
    }
}

/// What `channel` has not delivered yet ON `path`, in shard order and bounded by what one
/// wake-up carries ([`MAX_RECORDS_PER_DELIVERY`], [`MAX_BYTES_PER_DELIVERY`]).
///
/// A shard contributes a CONTIGUOUS run of its undelivered records, because the cursor is one
/// high-water mark per shard: the first record bound for the other path ends this shard's
/// contribution, and the flush of that path carries it. So the two paths never claim one
/// record and never leave one behind.
fn undelivered<'store>(
    store: &'store ComAmazonawsKinesisKinesis20131202State,
    channel: &'store Channel,
    now: SystemTime,
    path: DeliveryPath,
) -> Vec<Candidate<'store>> {
    let mut taken: Vec<Candidate<'store>> = Vec::new();
    let mut bytes = 0usize;
    for source in &channel.streams {
        // A source stream this account and region no longer hold has nothing to read: a
        // stream that was deleted takes its records with it.
        let Some(stream) = store.stream_by_arn(now, &channel.region, &source.stream_arn) else {
            continue;
        };
        let trim_horizon = stream.trim_horizon(now);
        // "The format of records on the source stream"
        // (`RecordConfiguration$RecordFormatType`), which is what decides whether a record of
        // this source reads at all.
        let record_format = source.record_configuration.record_format_type.as_str();
        for shard in &stream.shards {
            let cursor = cursor_key(&source.stream_arn, &shard.shard_id);
            let delivered = channel.delivered.get(&cursor);
            for record in shard.retained(trim_horizon) {
                if taken.len() >= MAX_RECORDS_PER_DELIVERY || bytes >= MAX_BYTES_PER_DELIVERY {
                    break;
                }
                // The channel reads its streams from the instant it was created: a record
                // that arrived before that was not written into a channel's source.
                if record.arrived_at < channel.created_at {
                    continue;
                }
                if delivered
                    .is_some_and(|seen| sequence_number_le(&record.sequence_number, seen))
                {
                    continue;
                }
                if path_of(&record.data, record_format) != path {
                    break;
                }
                bytes += record.data.len();
                taken.push(Candidate {
                    cursor: cursor.clone(),
                    record,
                    stream_arn: &source.stream_arn,
                    record_format,
                });
            }
        }
    }
    taken
}

/// Write every object the store owes at `now` into the bucket of its path, and advance the
/// cursor of each channel whose object Amazon S3 took.
///
/// A channel's objects are written in the order its records sit in the shard, and the FIRST
/// one a destination does not take ends that channel's wake-up: the cursor is one high-water
/// mark per shard, so writing a later record while an earlier one is still undelivered would
/// move the cursor past the undelivered one and lose it.
pub async fn deliver_due<Eng: Send + Sync + 'static>(
    engine: &Eng,
    callback: &::smithy_server_runtime::EmbeddedEmulator,
    now: SystemTime,
) {
    let Some(state) = super::service_state(engine) else {
        return;
    };
    // The guard is taken to read what is owed and RELEASED before Amazon S3 is called.
    let pending = take_due(&state.lock(), now);
    let mut stalled: ::std::collections::HashSet<RegionalName> = ::std::collections::HashSet::new();
    for mut delivery in pending {
        if stalled.contains(&delivery.channel) {
            continue;
        }
        let region = delivery.channel.region.clone();
        // The body is MOVED into the request, so the object's bytes are held once.
        let body = ::std::mem::take(&mut delivery.body);
        // The ONE in-process Amazon S3 client an emulated service writes an object through
        // (`service_common::s3_client`): the bucket a channel delivers to is this emulator's
        // own, so the delivery travels over the emulator's own transport and never leaves the
        // process.
        let written = ::service_common::s3_client::s3_client(callback, &region)
            .put_object()
            .bucket(&delivery.bucket)
            .key(&delivery.key)
            .body(::aws_sdk_s3::primitives::ByteStream::from(body))
            .content_type(delivery.content_type)
            .set_content_encoding(delivery.content_encoding.take())
            .set_storage_class(
                delivery
                    .storage_class
                    .as_deref()
                    .map(::aws_sdk_s3::types::StorageClass::from),
            )
            // "This value helps prevent delivery to an unintended bucket if ownership
            // changes" (`S3StorageConfiguration$ExpectedBucketOwner`), so the write states
            // it and Amazon S3 is what checks it.
            .expected_bucket_owner(&delivery.expected_bucket_owner)
            .send()
            .await;
        let mut store = state.lock();
        let Some(channel) = store.channels.get_mut(&delivery.channel) else {
            // The channel was deleted while its object was being written; there is no cursor
            // left to advance.
            continue;
        };
        match written {
            Ok(_) => {
                // The destination has the object, so these records are delivered and no
                // later delivery reads them again.
                for (cursor, sequence_number) in delivery.cursors {
                    channel.delivered.insert(cursor, sequence_number);
                }
                channel.delivery_retry_at = None;
            }
            Err(error) => {
                channel.delivery_retry_at = Some(now + DELIVERY_RETRY_SPAN);
                stalled.insert(delivery.channel.clone());
                ::tracing::warn!(
                    channel = %channel.name,
                    bucket = %delivery.bucket,
                    key = %delivery.key,
                    error = %::aws_smithy_types::error::display::DisplayErrorContext(&error),
                    "the destination bucket did not take this channel's delivery, so its \
                     records stay undelivered"
                );
            }
        }
    }
}

/// Start the ONE task that delivers this store's channels, if none runs already.
///
/// A channel delivers for as long as it exists, because its data arrives at its source streams
/// and not through a call of this service — so the task runs while the store holds a channel
/// with a general purpose bucket destination, and stands down as soon as it holds none. Called
/// by the operations that can make a delivery owed; a call that finds a task running starts
/// nothing.
pub fn drive_delivery_clock<Eng: Send + Sync + 'static>(
    engine: &Arc<Eng>,
    callback: &::smithy_server_runtime::EmbeddedEmulator,
) {
    let Some(state) = super::service_state(&**engine) else {
        return;
    };
    let Ok(runtime) = ::tokio::runtime::Handle::try_current() else {
        ::tracing::warn!("no async runtime is available to deliver this channel's records on");
        return;
    };
    let Some(generation) = start_pump(&mut state.lock()) else {
        return;
    };
    let engine = Arc::clone(engine);
    // The callback is an owned handle into this same emulator, so the task outlives the
    // request that started it.
    let callback = callback.clone();
    let driven = ::engine::ServiceState::clone(&state);
    let handle = runtime.spawn(async move {
        // `true` only if the wake-up cap is what ended the loop; a task that ran out of work
        // has already released its claim inside the one critical section that observed it.
        let mut capped = true;
        for _ in 0..MAX_DELIVERY_WAKE_UPS {
            if !delivers_anything_or_release_pump(&mut state.lock(), generation) {
                capped = false;
                break;
            }
            // Every wake-up waits, which is what keeps the delivery off a CPU-bound spin and
            // hands the runtime back between wake-ups.
            ::tokio::time::sleep(DELIVERY_POLL_SPAN).await;
            deliver_due(&*engine, &callback, SystemTime::now()).await;
        }
        if capped {
            let still_owed = {
                let mut store = state.lock();
                forget_pump(&mut store, generation);
                delivers_anything(&store)
            };
            // A channel is delivered for as long as it exists and no further call of this
            // service is coming, so the cap HANDS OVER rather than standing down on work that
            // is still owed: a fresh task takes the claim this one released.
            if still_owed {
                drive_delivery_clock(&engine, &callback);
            }
        }
    });
    // The handle is kept so the task it replaces is aborted rather than merely forgotten.
    set_pump(&mut driven.lock(), generation, handle);
}

/// Whether the store holds a channel that delivers to a general purpose bucket at all.
fn delivers_anything(store: &ComAmazonawsKinesisKinesis20131202State) -> bool {
    store
        .channels
        .values()
        .any(|channel| channel.s3_destination.is_some())
}

/// [`delivers_anything`], RELEASING the claim `generation` holds when the answer is no.
///
/// Observing "nothing is owed" and standing down happen in ONE critical section, which is what
/// makes the hand-over race-free: a create holds this same lock to insert its channel BEFORE
/// it tries to claim the task, so either this call sees that channel and the running task keeps
/// it, or the create's claim finds the flag cleared and starts a task of its own.
fn delivers_anything_or_release_pump(
    store: &mut ComAmazonawsKinesisKinesis20131202State,
    generation: u64,
) -> bool {
    if delivers_anything(store) {
        return true;
    }
    release_pump(store, generation);
    false
}

/// Claim the single delivery task for this store: the claim's GENERATION when the caller may
/// start one, `None` when one already runs.
fn start_pump(store: &mut ComAmazonawsKinesisKinesis20131202State) -> Option<u64> {
    if store.delivery_task_running {
        return None;
    }
    store.delivery_task_running = true;
    store.delivery_task_generation = store.delivery_task_generation.wrapping_add(1);
    Some(store.delivery_task_generation)
}

/// Release the claim `generation` took — and ONLY that one, so a task that ended on the
/// wake-up cap cannot clear a claim a task started since is holding.
fn release_pump(store: &mut ComAmazonawsKinesisKinesis20131202State, generation: u64) {
    if store.delivery_task_generation == generation {
        store.delivery_task_running = false;
    }
}

/// Release the claim `generation` took AND drop the handle stored for it: what a task handing
/// over to a fresh one calls, since the task it starts would otherwise abort it as the handle
/// it replaces ([`set_pump`]). Dropping a handle detaches the task rather than cancelling it.
fn forget_pump(store: &mut ComAmazonawsKinesisKinesis20131202State, generation: u64) {
    if store.delivery_task_generation != generation {
        return;
    }
    release_pump(store, generation);
    store.delivery_task = None;
}

/// Keep the running task's handle, aborting the one it replaces — and only while `generation`
/// is still the CURRENT claim, so a starter whose own task has already stood down installs
/// nothing and aborts nothing.
fn set_pump(
    store: &mut ComAmazonawsKinesisKinesis20131202State,
    generation: u64,
    handle: ::tokio::task::JoinHandle<()>,
) {
    if store.delivery_task_generation != generation {
        return;
    }
    if let Some(previous) = store.delivery_task.replace(handle) {
        previous.abort();
    }
}

#[cfg(test)]
mod tests {
    //! The two rules this module owns that need no destination to state: which key templates
    //! name an object key, and what one renders to. The delivery itself is driven end to end,
    //! over the wire, in `core/router/tests/all/kinesis_channel_s3_delivery.rs`.

    use super::*;

    /// The parts every rendering case below renders from: one channel, one instant, one
    /// sequence number.
    fn parts() -> KeyParts<'static> {
        KeyParts {
            channel_name: "a-channel",
            channel_id: "ch4nn3lid",
            sequence_number: "49610000000000001",
            extension: ".gz",
            at: SystemTime::UNIX_EPOCH + Duration::from_millis(1_767_225_600_123),
        }
    }

    /// A template that renders a key inside the key space it states is accepted, and one that
    /// does not is refused with the sentence its own fault earns — over a SET of forms, not
    /// only the recorded one.
    #[test]
    fn a_key_template_that_cannot_render_a_key_is_refused() {
        // (the template, the refusal it earns, or `None` when it names an object key). Every
        // accepted row is inside the modelled `@pattern` `^[0-9A-Za-z!\-_'.*()\/=:{}]+$`
        // (`smithy_query(query="shape", shape="com.amazonaws.kinesis#S3StorageConfiguration")`).
        let invalid = OUTPUT_KEY_TEMPLATE_INVALID_MESSAGE.to_string();
        let slashes = OUTPUT_KEY_TEMPLATE_CONSECUTIVE_SLASHES_MESSAGE.to_string();
        let unclosed = OUTPUT_KEY_TEMPLATE_UNCLOSED_VARIABLE_MESSAGE.to_string();
        let rows: [(&str, Option<String>); 19] = [
            ("records", None),
            ("records/!{yyyy}/!{MM}/!{dd}", None),
            (
                "a/b/c/!{channel-name}/!{HH}!{mm}!{ss}/!{sequence-number}",
                None,
            ),
            ("a.b-c_d'e!f(g)h=i:j", None),
            // A brace that opens no variable is text, not a variable: a variable opens with
            // `!{`.
            ("records/{yyyy}", None),
            ("a/", None),
            ("a/../b", Some(invalid.clone())),
            ("../b", Some(invalid.clone())),
            ("a/..", Some(invalid.clone())),
            ("a..b", Some(invalid.clone())),
            ("a/./b", Some(invalid.clone())),
            (".", Some(invalid.clone())),
            ("a/.", Some(invalid.clone())),
            ("/a", Some(invalid)),
            ("a//b", Some(slashes.clone())),
            ("a/!{yyyy}//b", Some(slashes)),
            ("a/!{yyyy", Some(unclosed.clone())),
            ("!{", Some(unclosed)),
            (
                "records/!{partition-id}",
                Some(invalid_output_key_template_variable_message("partition-id")),
            ),
        ];
        for (template, refusal) in rows {
            let answered = output_key_template_refusal(template);
            assert_eq!(
                answered, refusal,
                "case {template:?}: expected {refusal:?}, got {answered:?}"
            );
        }
    }

    /// Every variable this service expands is one a template may name, and the other way
    /// round: the catalog the renderer reads and the one validation checks are ONE.
    #[test]
    fn every_variable_a_template_may_name_is_one_the_renderer_expands() {
        for variable in OUTPUT_KEY_TEMPLATE_VARIABLES {
            let template = format!("r/{VARIABLE_OPEN}{variable}{VARIABLE_CLOSE}");
            assert_eq!(
                output_key_template_refusal(&template),
                None,
                "case {variable:?}: a variable the renderer expands is admitted"
            );
            let rendered = rendered_key(&template, parts());
            assert!(
                !rendered.contains(VARIABLE_OPEN),
                "case {variable:?}: a variable a template may name is expanded, got \
                 {rendered:?}"
            );
        }
        assert_eq!(
            output_key_template_refusal(DEFAULT_OUTPUT_KEY_TEMPLATE),
            None,
            "the default template is one a caller could have named"
        );
    }

    /// The rendered key replaces the variables this service expands and keeps everything else
    /// as written.
    #[test]
    fn a_rendered_key_replaces_the_variables_this_service_expands() {
        // (the template, the key it renders from the parts above). The instant is
        // 2026-01-01T00:00:00.123Z.
        let rows = [
            (
                "records/!{yyyy}/!{MM}/!{dd}/!{HH}/!{mm}/!{ss}",
                "records/2026/01/01/00/00/00".to_string(),
            ),
            ("!{sequence-number}", "49610000000000001".to_string()),
            (
                "!{channel-name}/!{channel-id}",
                "a-channel/ch4nn3lid".to_string(),
            ),
            (
                "r/!{yyyy}!{MM}!{dd}/!{sequence-number}!{extension}",
                "r/20260101/49610000000000001.gz".to_string(),
            ),
            ("r/{yyyy}", "r/{yyyy}".to_string()),
            ("records", "records".to_string()),
        ];
        for (template, expected) in rows {
            let rendered = rendered_key(template, parts());
            assert_eq!(
                rendered, expected,
                "case {template:?}: expected {expected:?}, got {rendered:?}"
            );
        }
    }

    /// No two deliveries of one channel write one key, whatever the template names: a
    /// template that states no varying variable has the first record's sequence number
    /// appended, so the records of an earlier delivery are never replaced.
    #[test]
    fn two_deliveries_of_one_channel_never_write_one_key() {
        // (case, the template, the key each of two deliveries writes). The two deliveries
        // differ only in the record they start at, which is what makes them two deliveries.
        let first = parts();
        let second = KeyParts {
            sequence_number: "49610000000000002",
            ..first
        };
        let rows = [
            ("a constant template", "records"),
            ("a template of calendar fields alone", "r/!{yyyy}/!{MM}"),
            ("a template naming the channel", "!{channel-name}/!{channel-id}"),
            ("a template naming the record", "r/!{sequence-number}"),
            ("the default template", DEFAULT_OUTPUT_KEY_TEMPLATE),
        ];
        for (case, template) in rows {
            let one = delivery_key(template, first);
            let two = delivery_key(template, second);
            assert_ne!(
                one, two,
                "case {case:?}: expected two deliveries at two keys, both wrote {one:?}"
            );
            assert!(
                one.contains(first.sequence_number) && two.contains(second.sequence_number),
                "case {case:?}: each key names the record its object starts at, got {one:?} \
                 and {two:?}"
            );
        }
    }

    /// A delivered object's bytes are encoded as the destination's `CompressionType` asks, and
    /// carry the content coding that names.
    #[test]
    fn a_body_is_encoded_as_the_compression_type_asks() {
        let body = b"one\ntwo\n".to_vec();
        let (plain, coding) =
            compressed(body.clone(), COMPRESSION_NONE).expect("NONE names a coding");
        assert_eq!(plain, body, "case NONE: the bytes are delivered as they are");
        assert_eq!(coding, None, "case NONE: no content coding is stated");

        let (gzipped, coding) =
            compressed(body.clone(), COMPRESSION_GZIP).expect("GZIP names a coding");
        assert_eq!(
            gzipped.get(..2),
            Some([0x1f, 0x8b].as_slice()),
            "case GZIP: expected a gzip stream, got {:?}",
            gzipped.get(..2)
        );
        assert_eq!(coding.as_deref(), Some("gzip"), "case GZIP: the coding");

        let (zstd, coding) = compressed(body, COMPRESSION_ZSTD).expect("ZSTD names a coding");
        assert_eq!(
            zstd.get(..4),
            Some([0x28, 0xb5, 0x2f, 0xfd].as_slice()),
            "case ZSTD: expected a Zstandard frame, got {:?}",
            zstd.get(..4)
        );
        assert_eq!(coding.as_deref(), Some("zstd"), "case ZSTD: the coding");

        assert!(
            compressed(Vec::new(), "BROTLI").is_none(),
            "case a compression type with no known coding: nothing is delivered"
        );
    }

    /// The extension a delivered object's key carries is the one its coding is named by.
    #[test]
    fn a_delivered_objects_extension_names_its_coding() {
        for (compression, extension) in [
            (COMPRESSION_NONE, ""),
            (COMPRESSION_GZIP, ".gz"),
            (COMPRESSION_ZSTD, ".zst"),
        ] {
            let named = object_extension(compression);
            assert_eq!(
                named, extension,
                "case {compression:?}: expected the extension {extension:?}, got {named:?}"
            );
        }
    }

    /// The bucket a destination's `BucketARN` names.
    #[test]
    fn a_bucket_arn_names_its_bucket() {
        for (arn, bucket) in [
            ("arn:aws:s3:::channel-bucket", Some("channel-bucket")),
            ("arn:aws-cn:s3:::a.b-c", Some("a.b-c")),
            ("arn:aws:s3:::", None),
            ("channel-bucket", None),
        ] {
            assert_eq!(
                bucket_name(arn),
                bucket,
                "case {arn:?}: expected the bucket {bucket:?}"
            );
        }
    }

    /// Which path a record takes follows the format its source states and nothing else: a
    /// record the format can read goes to the destination, one it cannot goes to the
    /// dead-letter queue. Every format the model declares is a row
    /// (`RecordConfiguration$RecordFormatType`), against payloads of each shape.
    #[test]
    fn a_record_the_source_format_cannot_read_takes_the_dead_letter_path() {
        // (case, the record's bytes, the path each format sends it down, in the order of
        // `crate::ops::types::RECORD_FORMAT_TYPE_VALUES`: BYTE_ARRAY, GSR_JSON, JSON, STRING).
        let destination = DeliveryPath::Destination;
        let dead_letter = DeliveryPath::DeadLetter;
        let rows: [(&str, &[u8], [DeliveryPath; 4]); 7] = [
            (
                "a JSON object",
                br#"{"a":1}"#,
                [destination, destination, destination, destination],
            ),
            (
                "a JSON array",
                b"[1,2,3]",
                [destination, destination, destination, destination],
            ),
            (
                "a bare JSON number, which is a JSON document too",
                b"42",
                [destination, destination, destination, destination],
            ),
            (
                "text that is no JSON document",
                b"a-record",
                [destination, dead_letter, dead_letter, destination],
            ),
            (
                "an unterminated JSON object",
                br#"{"a":1"#,
                [destination, dead_letter, dead_letter, destination],
            ),
            (
                "no bytes at all",
                b"",
                [destination, dead_letter, dead_letter, destination],
            ),
            (
                "bytes that are not an encoding of text",
                &[0xff, 0xfe, 0x80],
                [destination, dead_letter, dead_letter, dead_letter],
            ),
        ];
        for (case, data, paths) in rows {
            for (format, expected) in crate::ops::types::RECORD_FORMAT_TYPE_VALUES
                .iter()
                .zip(paths)
            {
                let taken = path_of(data, format);
                assert_eq!(
                    taken, expected,
                    "case {case:?} read as {format}: expected {expected:?}, got {taken:?}"
                );
            }
        }
    }

    /// A format this service does not know the shape of states no shape to fail, so its
    /// records are delivered rather than dead-lettered on a rule nothing states.
    #[test]
    fn a_format_this_service_does_not_know_dead_letters_nothing() {
        for data in [b"anything".as_slice(), &[0xff, 0x00]] {
            let taken = path_of(data, "PARQUET");
            assert_eq!(
                taken,
                DeliveryPath::Destination,
                "case {data:?}: expected the destination path, got {taken:?}"
            );
        }
    }
}
