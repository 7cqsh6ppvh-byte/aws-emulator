// SPDX-License-Identifier: CC0-1.0

//! The USER RECORDS one record of a Kinesis data stream carries, where its producer packed
//! several of them into that one record.
//!
//! A producer writing to a Kinesis data stream may pack many events into ONE stream record, so
//! that a shard's per-record rate stops bounding the events it carries. The packing is a
//! framing of the record's `Data`, and Kinesis Data Streams itself knows nothing of it ("the
//! data in the blob is both opaque and immutable to Kinesis Data Streams, which does not
//! inspect, interpret, or change the data in the blob in any way" — `Record$Data`). A Firehose
//! stream reading such a stream as its source is a CONSUMER of it, so the records it retrieves
//! are framed that way too, and what it buffers and delivers has to be the events the producer
//! packed rather than the frame carrying them: a reader of the destination gets the payloads
//! that were published, one Firehose record each.
//!
//! The framing, as the producer library writes it and every consumer of such a stream reads it:
//!
//! ```text
//! <4-byte magic> <protobuf AggregatedRecord> <16-byte MD5 of those protobuf bytes>
//! ```
//!
//! [`MAGIC`] is the prefix that marks the frame, the message in the middle carries the user
//! records with the keys they were published under held in tables beside them
//! ([`AggregatedRecord`]), and the trailing digest is over the message's own bytes — which is
//! how a consumer tells a frame from a record that merely happens to start with those four
//! bytes.
//!
//! The digest is the framing's own marker of a complete frame — it is what the format puts
//! there and what every reader of the format compares — and nothing is decided by it beyond
//! whether these bytes are a frame at all: a record it does not match is passed through as the
//! producer's own bytes rather than rejected.
//!
//! What a producer's bytes can cost here is bounded before anything is kept: the record they
//! came out of is bounded by what one record of a Kinesis data stream carries, the message is
//! decoded from that one slice (the three message shapes below nest to a fixed depth, so no
//! depth comes from the bytes), the payloads one record is split into are bounded by
//! [`MAX_USER_RECORDS_PER_RECORD`], and what the stream then holds is bounded by the buffer
//! budget the caller asks about before it stores any of them
//! (`crate::state::room_for`). Nothing here indexes, unwraps or does arithmetic on a value
//! read out of those bytes.
//!
//! [`user_records`] is the whole of it: the payloads of a record that carries this framing, and
//! `None` for every record that does not — no magic prefix, a frame too short to hold the
//! digest, protobuf bytes that do not decode, a digest that is not the one over those bytes, a
//! message carrying no user record at all, one naming a key its own table does not hold, one
//! whose user record carries no payload, and one carrying more user records than
//! [`MAX_USER_RECORDS_PER_RECORD`]. Such a record is buffered WHOLE, exactly as it was
//! retrieved: a record that is not this framing is a producer's own bytes, and nothing a source
//! held is dropped or cut up on a guess.

use ::md5::Digest as _;
use ::prost::Message as _;

/// The four bytes a record carrying packed user records begins with.
///
/// The fixed prefix of the producer library's aggregated-record framing, which is how every
/// consumer of such a stream tells one of those records from a plain one.
const MAGIC: [u8; 4] = [0xF3, 0x89, 0x9A, 0xC2];

/// The length of the digest the framing ends with: an MD5 digest, which is 16 bytes.
const DIGEST_LEN: usize = 16;

/// The most user records ONE retrieved record is split into.
///
/// An EMULATOR ceiling, not a limit of the framing: every user record of a frame becomes a
/// buffered record of its own beside the others, and a stream record is bounded in BYTES rather
/// than in how many payloads those bytes carry, so a frame of minimal payloads would otherwise
/// cost one buffered record each. It is what ONE stream may hold buffered at all
/// ([`crate::state::MAX_BUFFERED_RECORDS_PER_STREAM`]) — the point past which splitting a frame
/// could not produce records the buffer is able to take however long the retrieval waited for
/// room, so there is nothing to gain by declining to split below it and nothing to be had by
/// trying above it. A record carrying more is buffered whole, like any other this cannot read as
/// the framing.
const MAX_USER_RECORDS_PER_RECORD: usize = crate::state::MAX_BUFFERED_RECORDS_PER_STREAM;

/// The message the framing carries: the user records of one aggregated record, with the
/// partition keys and explicit hash keys they name held in tables beside them.
///
/// The field numbers are the framing's own, which is what makes these bytes readable by every
/// consumer of such a stream. The members are optional because this decodes a PRODUCER's bytes
/// rather than this emulator's own: a message short of a member it should carry is a frame
/// [`user_records`] declines, never a panic.
#[derive(Clone, PartialEq, ::prost::Message)]
struct AggregatedRecord {
    /// The partition keys the user records below name by index.
    #[prost(string, repeated, tag = "1")]
    partition_key_table: Vec<String>,
    /// The explicit hash keys the user records below name by index.
    #[prost(string, repeated, tag = "2")]
    explicit_hash_key_table: Vec<String>,
    /// The user records the producer packed into this one record, in the order it packed them.
    #[prost(message, repeated, tag = "3")]
    records: Vec<UserRecord>,
}

/// One user record of an [`AggregatedRecord`]: its payload, and the keys it was published
/// under, named by their index into the tables of the message holding it.
#[derive(Clone, PartialEq, ::prost::Message)]
struct UserRecord {
    /// The index into `partition_key_table` of the key this record was published under.
    #[prost(uint64, optional, tag = "1")]
    partition_key_index: Option<u64>,
    /// The index into `explicit_hash_key_table` of the hash key this record was published
    /// under, where it named one.
    #[prost(uint64, optional, tag = "2")]
    explicit_hash_key_index: Option<u64>,
    /// The payload the producer published — the bytes a consumer of the stream reads.
    #[prost(bytes = "vec", optional, tag = "3")]
    data: Option<Vec<u8>>,
    /// The tags the producer attached to this user record, which carry no payload of their own.
    #[prost(message, repeated, tag = "4")]
    tags: Vec<Tag>,
}

/// One tag of a [`UserRecord`].
#[derive(Clone, PartialEq, ::prost::Message)]
struct Tag {
    /// The tag's name.
    #[prost(string, optional, tag = "1")]
    key: Option<String>,
    /// The tag's value, where it carries one.
    #[prost(string, optional, tag = "2")]
    value: Option<String>,
}

/// The payloads `data` carries where it is an aggregated record, and `None` where it is a
/// record of a producer's own bytes.
///
/// The steps of reading the framing, in order, so nothing is split on a guess: the magic prefix
/// marks the frame, the trailing digest has to be the one over the protobuf bytes between them,
/// and those bytes have to decode to a message whose user records each carry a payload and name
/// keys their own tables hold. A record failing any of them is one this does not read as the
/// framing, and the caller buffers it as it stands.
#[must_use]
pub(super) fn user_records(data: &[u8]) -> Option<Vec<Vec<u8>>> {
    let framed = data.strip_prefix(&MAGIC)?;
    // The digest is the frame's last bytes, so anything too short to hold one carries no frame.
    let message = framed.get(..framed.len().checked_sub(DIGEST_LEN)?)?;
    let digest = &framed[message.len()..];
    if ::md5::Md5::digest(message).as_slice() != digest {
        return None;
    }
    let aggregated = AggregatedRecord::decode(message).ok()?;
    if aggregated.records.is_empty() || aggregated.records.len() > MAX_USER_RECORDS_PER_RECORD {
        return None;
    }
    let keys = aggregated.partition_key_table.len();
    let hash_keys = aggregated.explicit_hash_key_table.len();
    let mut payloads = Vec::with_capacity(aggregated.records.len());
    for record in aggregated.records {
        // A user record names its keys by INDEX into the tables of the message holding it, so
        // an index past either table is a message this cannot read: the frame is left whole
        // rather than split into payloads whose keys say nothing.
        if index_past(record.partition_key_index, keys)
            || index_past(record.explicit_hash_key_index, hash_keys)
        {
            return None;
        }
        payloads.push(record.data?);
    }
    Some(payloads)
}

/// Whether `index`, where the record names one, falls outside a table of `len` entries.
///
/// Compared in the width the framing carries the index in, so a table longer than that width
/// could hold (which no table of a record this size can be) puts nothing outside itself.
fn index_past(index: Option<u64>, len: usize) -> bool {
    let len = u64::try_from(len).unwrap_or(u64::MAX);
    index.is_some_and(|index| index >= len)
}

#[cfg(test)]
mod tests {
    // The digest and message traits the frame is written with are the module's own imports,
    // which this glob brings in beside everything else it declares.
    use super::*;

    /// Build the framing around `payloads`, each published under its own partition key — what a
    /// producer packing events into one record of a Kinesis data stream writes.
    fn aggregated(payloads: &[&[u8]]) -> Vec<u8> {
        let message = AggregatedRecord {
            partition_key_table: (0..payloads.len()).map(|at| format!("pk-{at}")).collect(),
            explicit_hash_key_table: Vec::new(),
            records: payloads
                .iter()
                .enumerate()
                .map(|(at, payload)| UserRecord {
                    partition_key_index: u64::try_from(at).ok(),
                    explicit_hash_key_index: None,
                    data: Some(payload.to_vec()),
                    tags: Vec::new(),
                })
                .collect(),
        };
        framed(&message.encode_to_vec())
    }

    /// The framing around `message`: the magic prefix, those bytes, and the digest over them.
    fn framed(message: &[u8]) -> Vec<u8> {
        let mut record = MAGIC.to_vec();
        record.extend_from_slice(message);
        record.extend_from_slice(::md5::Md5::digest(message).as_slice());
        record
    }

    /// One user record carrying `payload` under the first entry of a one-entry key table.
    fn one_key_message(records: Vec<UserRecord>) -> Vec<u8> {
        framed(
            &AggregatedRecord {
                partition_key_table: vec!["pk-0".to_string()],
                explicit_hash_key_table: Vec::new(),
                records,
            }
            .encode_to_vec(),
        )
    }

    /// RULE: a record carrying the framing reads as the payloads the producer packed, in the
    /// order it packed them, whatever those payloads are.
    #[test]
    fn a_framed_record_reads_as_the_payloads_it_carries() {
        // (case, the payloads packed into one record)
        let rows: &[(&str, &[&[u8]])] = &[
            ("one payload", &[b"only"]),
            ("three text payloads", &[b"first", b"second", b"third"]),
            ("a payload carrying no bytes", &[b"", b"after the empty one"]),
            (
                "payloads that are not text",
                &[&[0x00, 0xF3, 0x89, 0x9A, 0xC2], &[0xFF; 64]],
            ),
        ];
        for (case, payloads) in rows {
            let read = user_records(&aggregated(payloads));
            let expected: Vec<Vec<u8>> = payloads.iter().map(|payload| payload.to_vec()).collect();
            assert_eq!(
                read.as_deref(),
                Some(expected.as_slice()),
                "case {case:?}: expected the packed payloads, got {read:?}"
            );
        }
    }

    /// RULE: a record that is not the framing is not read as one, so the caller keeps it whole.
    #[test]
    fn a_record_that_is_not_the_framing_reads_as_nothing() {
        let mut short_of_a_digest = MAGIC.to_vec();
        short_of_a_digest.extend_from_slice(&[0u8; DIGEST_LEN - 1]);
        let mut wrong_digest = aggregated(&[b"payload"]);
        let last = wrong_digest.len() - 1;
        wrong_digest[last] ^= 0xFF;
        // (case, the record's bytes)
        let rows: Vec<(&str, Vec<u8>)> = vec![
            ("empty bytes", Vec::new()),
            ("plain text", b"a record a producer published".to_vec()),
            ("the magic prefix alone", MAGIC.to_vec()),
            ("three of the four magic bytes", MAGIC[..3].to_vec()),
            ("short of a digest", short_of_a_digest),
            ("a digest over other bytes", wrong_digest),
            // Field 1 carried with a wire type the framing never uses, so it does not decode.
            ("protobuf bytes that do not decode", framed(&[0x0B, 0x7F])),
            ("a message carrying no user record", one_key_message(Vec::new())),
            (
                "a key past its own table",
                one_key_message(vec![UserRecord {
                    partition_key_index: Some(7),
                    explicit_hash_key_index: None,
                    data: Some(b"payload".to_vec()),
                    tags: Vec::new(),
                }]),
            ),
            (
                "a user record carrying no payload",
                one_key_message(vec![UserRecord {
                    partition_key_index: Some(0),
                    explicit_hash_key_index: None,
                    data: None,
                    tags: Vec::new(),
                }]),
            ),
        ];
        for (case, record) in rows {
            let read = user_records(&record);
            assert!(
                read.is_none(),
                "case {case:?}: expected the record to be left whole, got {read:?}"
            );
        }
    }

    /// RULE: a frame carrying more user records than the emulator's ceiling is left whole, and
    /// one carrying the ceiling itself is read.
    #[test]
    fn the_user_record_ceiling_bounds_what_one_record_is_split_into() {
        // (case, how many user records the frame carries, whether it reads as the framing)
        let rows = [
            ("the ceiling itself", MAX_USER_RECORDS_PER_RECORD, true),
            ("one past the ceiling", MAX_USER_RECORDS_PER_RECORD + 1, false),
        ];
        for (case, count, read_as_framing) in rows {
            let records = (0..count)
                .map(|at| UserRecord {
                    partition_key_index: Some(0),
                    explicit_hash_key_index: None,
                    data: Some(format!("payload-{at}").into_bytes()),
                    tags: Vec::new(),
                })
                .collect();
            let read = user_records(&one_key_message(records));
            assert_eq!(
                read.is_some(),
                read_as_framing,
                "case {case:?}: a frame of {count} user records reads as the framing: \
                 expected {read_as_framing}, got {}",
                read.is_some()
            );
        }
    }
}
