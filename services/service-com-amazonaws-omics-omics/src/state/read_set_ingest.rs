// SPDX-License-Identifier: CC0-1.0

//! What this service derives from the BYTES of a read set it ingested, and where it
//! reports that read set's files.
//!
//! A read set formed by a direct multipart upload is reported with the metadata the
//! service read out of the content it ingested, not merely with the members the upload
//! request carried: the per-file digest, the ETag of the sequence data under the store's
//! algorithm family, the read and base counts of the records the file holds, the
//! alignment the source format implies, and the S3 location of the ingested file under
//! the store's access point. Every value below is computed from the stored content and
//! the ids the request and the store already carry — nothing here is read back from a
//! request or invented per call, so two reads of one read set report the same values.
//!
//! The derivation happens ONCE, where the read set is formed
//! (`CompleteMultipartReadSetUpload`), and the results are stored on the read set, which
//! is what every later read reports.

use super::*;

/// The part size a direct multipart read set upload is conducted with, in bytes (100
/// MiB).
///
/// It is the upload's OWN part size, not the length of any part a caller happened to
/// send: HealthOmics conducts a direct read set upload in 100 MiB parts (only the last
/// part of a source may be shorter), so every file of an uploaded read set reports this
/// as its `partSize`, whatever the parts weighed. The modelled `partSize` range
/// (1..5368709120) admits it.
pub const READ_SET_UPLOAD_PART_SIZE: i64 = 100 * 1024 * 1024;

/// Every value the modelled `ETagAlgorithm` enum admits.
/// Source: `smithy_query(query="shape",shape="ETagAlgorithm")`.
pub const E_TAG_ALGORITHMS: &[&str] = &[
    "FASTQ_MD5up",
    "BAM_MD5up",
    "CRAM_MD5up",
    "FASTQ_SHA256up",
    "BAM_SHA256up",
    "CRAM_SHA256up",
    "FASTQ_SHA512up",
    "BAM_SHA512up",
    "CRAM_SHA512up",
];

/// The modelled `FileType` of an unaligned FASTQ source.
/// Source: `smithy_query(query="shape",shape="FileType")` -> FASTQ | BAM | CRAM | UBAM.
pub const FILE_TYPE_FASTQ: &str = "FASTQ";

/// The alignment setting of a read set whose source format carries no alignment.
///
/// `CreateSequenceStore`'s own documentation names which formats those are: "For aligned
/// formats (BAM and CRAM), a sequence store can only use one reference genome. For
/// unaligned formats (FASTQ and uBAM), a reference genome is not required."
pub const ALIGNMENT_UNALIGNED: &str = "UNALIGNED";

/// The alignment setting of a read set whose source format IS an alignment of the reads
/// against a reference, from the same sentence.
pub const ALIGNMENT_ALIGNED: &str = "ALIGNED";

/// The suffix every S3 access point alias carries.
pub const S3_ACCESS_POINT_ALIAS_SUFFIX: &str = "s3alias";

/// The service segment of an S3 access point ARN, which the modelled `S3AccessPointArn`
/// pattern (`^arn:[^:]*:s3:[^:]*:[^:]*:accesspoint/.*$`) requires: the access point is a
/// resource of S3, not of this service, even though this service provisions it.
pub const S3_ARN_SERVICE: &str = "s3";

/// The width of the service-assigned segment of one store's access point NAME: 7 decimal
/// digits, which is what makes one store's access point name differ from another's.
const ALIAS_DIGIT_SEGMENT_WIDTH: usize = 7;

/// The width of the service-assigned string S3 appends to an access point's name to form
/// its alias: 34 lowercase alphanumerics.
const ALIAS_ALNUM_SEGMENT_WIDTH: usize = 34;

/// The characters the second segment is drawn from — the lowercase alphanumerics an S3
/// bucket name admits.
const ALIAS_ALNUM_ALPHABET: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";

/// The whole width of a sequence store's S3 access point alias: the access point's name
/// (the 12-digit owning account id and its 7-digit segment), the service-assigned
/// alphanumeric string, the suffix and the three separators between them. It is also the
/// longest bucket name the modelled `S3Uri` pattern (`[a-z0-9][a-z0-9-.]{1,61}[a-z0-9]`)
/// admits.
pub const S3_ACCESS_POINT_ALIAS_WIDTH: usize = 63;

/// The MD5 digest of one ingested file's content, as the recorded `md5` of a read set
/// file reports it: the 32 lowercase hexadecimal characters a client gets by digesting
/// the bytes it uploaded.
pub fn content_md5(content: &[u8]) -> String {
    use md5::Digest;
    hex::encode(md5::Md5::digest(content))
}

/// The ETag of one ingested file's SEQUENCE DATA under the store's algorithm family, or
/// `None` when the family is not one this service computes.
///
/// The published families (`MD5up`, `SHA256up`, `SHA512up`) are computed over the
/// uncompressed sequence data rather than over the stored object, so the digest here is
/// taken from [`uncompressed_content`] and a client that hashes the records it uploaded
/// gets the same value back whether or not it compressed them. Rendered as lowercase
/// hexadecimal, the form an ETag travels in.
pub fn e_tag_digest(family: &str, sequence_data: &[u8]) -> Option<String> {
    use sha2::Digest as _;
    match family {
        "MD5up" => Some(content_md5(sequence_data)),
        "SHA256up" => Some(hex::encode(sha2::Sha256::digest(sequence_data))),
        "SHA512up" => Some(hex::encode(sha2::Sha512::digest(sequence_data))),
        _ => None,
    }
}

/// The modelled `ETagAlgorithm` a read set of this file type ingested into a store of
/// this algorithm family is reported under, or `None` when the pair names no modelled
/// value.
///
/// The algorithm is `<format>_<family>`: the format of the ingested data joined to the
/// family the store ingests under. A uBAM read set's data IS a BAM file (an unaligned
/// one), and the modelled enum names only the FASTQ, BAM and CRAM formats, so the BAM
/// token is the one that names a uBAM read set's bytes.
pub fn e_tag_algorithm(file_type: &str, family: &str) -> Option<String> {
    let algorithm = format!("{}_{family}", e_tag_format(file_type)?);
    E_TAG_ALGORITHMS
        .contains(&algorithm.as_str())
        .then_some(algorithm)
}

/// The format token of one modelled `FileType`, which is both the `ETagAlgorithm` prefix
/// above and (lowercased) the extension of the ingested file.
fn e_tag_format(file_type: &str) -> Option<&'static str> {
    match file_type {
        "FASTQ" => Some("FASTQ"),
        "BAM" | "UBAM" => Some("BAM"),
        "CRAM" => Some("CRAM"),
        _ => None,
    }
}

/// The alignment setting a read set of this file type carries, or `None` for a file type
/// this service knows no format for.
pub fn alignment(file_type: &str) -> Option<&'static str> {
    match file_type {
        "FASTQ" | "UBAM" => Some(ALIGNMENT_UNALIGNED),
        "BAM" | "CRAM" => Some(ALIGNMENT_ALIGNED),
        _ => None,
    }
}

/// Whether `content` is a gzip stream, from the two bytes every gzip member starts with
/// (RFC 1952's ID1/ID2).
pub fn is_gzip(content: &[u8]) -> bool {
    content.starts_with(&[0x1f, 0x8b])
}

/// The uncompressed sequence data of one ingested file: the content itself, or the gzip
/// stream it holds unframed.
///
/// The decoder reads at most [`MAX_READ_SET_BYTES`], the same ceiling that bounds the
/// content a store holds, so a small stream that expands without bound cannot be made to
/// fill this process. A stream that fails to decode, or whose expansion is larger than
/// that ceiling, yields the stored bytes, which is what a digest of "the data as ingested"
/// means when nothing could be unframed from it.
pub fn uncompressed_content(content: &[u8]) -> std::borrow::Cow<'_, [u8]> {
    uncompressed_content_within(content, MAX_READ_SET_BYTES)
        .unwrap_or(std::borrow::Cow::Borrowed(content))
}

/// The same data, when it fits inside `ceiling` bytes, and `None` when it does not.
///
/// What a caller with a BUDGET reads — an ingest that may hold only what is left of a
/// store's own ceiling ([`crate::state::MAX_REFERENCE_BYTES`]) — so the bound is the
/// caller's rather than this module's: the decoder is given one byte past `ceiling` and
/// nothing larger is ever held, which is what keeps the memory one caller-supplied object
/// can take inside the memory its store is allowed to end up with. A stream that fails to
/// decode answers `None` too: nothing could be unframed from it.
pub fn uncompressed_content_within(
    content: &[u8],
    ceiling: usize,
) -> Option<std::borrow::Cow<'_, [u8]>> {
    if !is_gzip(content) {
        return (content.len() <= ceiling).then_some(std::borrow::Cow::Borrowed(content));
    }
    use std::io::Read;
    let mut data = Vec::new();
    flate2::read::MultiGzDecoder::new(content)
        .take(ceiling as u64 + 1)
        .read_to_end(&mut data)
        .ok()?;
    (data.len() <= ceiling).then_some(std::borrow::Cow::Owned(data))
}

/// The read and base counts of the FASTQ records `sequence_data` holds — how many reads
/// it contains and how many bases those reads contain together — or `None` when the
/// bytes are not a FASTQ file.
///
/// The records are read with the `noodles-fastq` reader, so the format's own framing
/// decides what a record is rather than anything hand-written here. Nothing is counted
/// from a file that fails to parse: the counts are the ones the ingested records hold, so
/// a partial count would be a number nothing counted.
pub fn fastq_counts(sequence_data: &[u8]) -> Option<(i64, i64)> {
    let mut reader = noodles_fastq::io::Reader::new(sequence_data);
    let mut reads: i64 = 0;
    let mut bases: i64 = 0;
    for record in reader.records() {
        let record = record.ok()?;
        reads += 1;
        bases += record.sequence().len() as i64;
    }
    (reads > 0).then_some((reads, bases))
}

/// The name of the S3 access point a sequence store's objects are reached through.
///
/// S3 forms an access point's alias out of that access point's NAME, a service-assigned
/// string and the [`S3_ACCESS_POINT_ALIAS_SUFFIX`], so the name is the part of a store's
/// alias before that string: the 12-digit account that owns the store — the same id that
/// leads the object key of every file in it — and a [`ALIAS_DIGIT_SEGMENT_WIDTH`]-digit
/// segment, which is what makes the name unique among that account's access points.
///
/// Both segments are service-assigned, so a client reads the access point off the store
/// rather than constructing it; the digits are taken from a digest of the store id and the
/// account that holds it, so one store always names the same access point, no two stores
/// name one, and the name stays inside the 50 characters S3 allows one.
pub fn sequence_store_access_point_name(sequence_store_id: &str) -> String {
    let account_id = ::engine::emulator_account_id();
    let digits: String = alias_digest(sequence_store_id)
        .iter()
        .take(ALIAS_DIGIT_SEGMENT_WIDTH)
        .map(|byte| char::from(b'0' + byte % 10))
        .collect();
    format!("{account_id}-{digits}")
}

/// The alias of the S3 bucket a sequence store's read set files are reachable at.
///
/// HealthOmics exposes a store's files through an S3 access point, whose alias is what a
/// client addresses as a bucket. S3 forms that alias as `<access point name>-<34 lowercase
/// alphanumerics>-s3alias`, so it is this store's own
/// [`sequence_store_access_point_name`] followed by that service-assigned string and the
/// suffix — leading with the same 12-digit account id that leads the object key of every
/// file in it, and [`S3_ACCESS_POINT_ALIAS_WIDTH`] characters wide.
///
/// The service-assigned segments are environment-specific — a client reads the alias off
/// the store rather than constructing it — so they are taken from a digest of the store id
/// and the account that holds it: one store always reports the same alias and no two stores
/// share one. The caller stores the result on the store record, so the alias is assigned
/// once per store and every response that names it reports that one value.
pub fn sequence_store_bucket_alias(sequence_store_id: &str) -> String {
    let alphanumerics: String = alias_digest(sequence_store_id)
        .iter()
        .skip(ALIAS_DIGIT_SEGMENT_WIDTH)
        .take(ALIAS_ALNUM_SEGMENT_WIDTH)
        .map(|byte| {
            let index = usize::from(*byte) % ALIAS_ALNUM_ALPHABET.len();
            char::from(ALIAS_ALNUM_ALPHABET[index])
        })
        .collect();
    format!(
        "{}-{alphanumerics}-{S3_ACCESS_POINT_ALIAS_SUFFIX}",
        sequence_store_access_point_name(sequence_store_id)
    )
}

/// The bytes the service-assigned segments of one store's access point are drawn from: one
/// digest of the account that holds the store and the store's own id, so the access point's
/// name and its alias cannot drift apart and neither moves between reads.
fn alias_digest(sequence_store_id: &str) -> Vec<u8> {
    use sha2::Digest as _;
    let account_id = ::engine::emulator_account_id();
    sha2::Sha512::digest(format!("{account_id}/{sequence_store_id}")).to_vec()
}

/// The `s3Uri` of a sequence store itself: the prefix every object of that store lives
/// under, addressed through the alias of the access point the store is fronted by.
///
/// It is built from the same two leading segments as the key of every read set file of the
/// store — the account that owns the objects and the store's own resource path — so the
/// store's URI is the prefix of its files' URIs, and the key part is non-empty, as the
/// modelled `S3Uri` pattern requires.
pub fn sequence_store_s3_uri(bucket_alias: &str, sequence_store_id: &str) -> String {
    let account_id = ::engine::emulator_account_id();
    format!(
        "s3://{bucket_alias}/{account_id}/\
         {SEQUENCE_STORE_ARN_RESOURCE_PREFIX}{sequence_store_id}/"
    )
}

/// The ARN of the S3 access point a sequence store's objects are reached through, in
/// `region`.
///
/// It names the access point whose alias the store reports as its bucket, by that access
/// point's own [`sequence_store_access_point_name`], so the two halves of a store's S3
/// access metadata address one access point. `s3` is the service segment, which the
/// modelled `S3AccessPointArn` pattern (`^arn:[^:]*:s3:[^:]*:[^:]*:accesspoint/.*$`)
/// requires, and `accesspoint/<name>` its resource.
pub fn sequence_store_access_point_arn(region: &str, sequence_store_id: &str) -> String {
    ::engine::emulator_arn(
        S3_ARN_SERVICE,
        region,
        &format!(
            "accesspoint/{}",
            sequence_store_access_point_name(sequence_store_id)
        ),
    )
}

/// The `s3Uri` of one ingested read set file: the object it was ingested into, under the
/// bucket alias of the store that holds it.
///
/// Every segment comes from the request and the state the read set was formed from — the
/// alias assigned to the store, the account that holds the store, the store's id, the read
/// set's id, the name the upload carried, which source file it is and the format's
/// extension — so the address is the one place that read set's file lives and does not move
/// between reads.
pub fn read_set_file_s3_uri(
    bucket_alias: &str,
    sequence_store_id: &str,
    read_set_id: &str,
    read_set_name: &str,
    part_source: &str,
    file_type: &str,
    content: &[u8],
) -> String {
    let account_id = ::engine::emulator_account_id();
    let source = part_source.to_lowercase();
    let extension = source_file_extension(file_type, content);
    format!(
        "s3://{bucket_alias}/{account_id}/{SEQUENCE_STORE_ARN_RESOURCE_PREFIX}{sequence_store_id}\
         {READ_SET_ARN_INFIX}{read_set_id}/{read_set_name}_{source}.{extension}"
    )
}

/// The extension of the object one ingested source file was stored as: the lowercased
/// format of its data, with the gzip suffix when a FASTQ was ingested gzip-compressed.
///
/// BAM and CRAM are themselves compressed container formats, so only a FASTQ carries the
/// suffix, and it carries it only when the bytes ingested really are a gzip stream.
pub fn source_file_extension(file_type: &str, content: &[u8]) -> String {
    let format = e_tag_format(file_type)
        .map(str::to_lowercase)
        .unwrap_or_else(|| file_type.to_lowercase());
    if file_type == FILE_TYPE_FASTQ && is_gzip(content) {
        return format!("{format}.gz");
    }
    format
}
