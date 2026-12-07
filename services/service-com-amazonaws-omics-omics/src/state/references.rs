// SPDX-License-Identifier: CC0-1.0

//! The reference slice of this service's state: the genome references a reference store
//! holds, and the import jobs that put them there.
//!
//! `StartReferenceImportJob` imports a reference genome in FASTA format from Amazon S3
//! into a reference store. What this slice holds is therefore the job AND its product:
//!
//! * the job record every later `GetReferenceImportJob` reports, one per call, with one
//!   entry per source the request named;
//! * the reference each source that was imported became, with the BYTES the import read
//!   out of the object store and everything derived from them — the digest of the file as
//!   ingested and the index derived from its records — so every later read of that
//!   reference reports values computed from the content and nothing invented per call.
//!
//! The job is not finished when the start call answers: a job is created in a
//! non-terminal status and the clock owes it its terminal one ([`settle`]), which is where
//! each source becomes a reference. The CONTENT, though, is read where the request is
//! served (a handler can await; the clock cannot), so what the clock materialises is
//! already known by then and no status moves for work nothing did.

use super::*;

/// What a reference ARN carries between its reference store's id and its own: a reference
/// is named INSIDE the store that holds it — every reference operation names both ids —
/// so one ARN names the pair and no reference ARN can collide with a store's own.
pub const REFERENCE_ARN_INFIX: &str = "/reference/";

/// How far above [`FIRST_SEQUENCE_STORE_ID`] the reference counter starts.
///
/// The modelled `ReferenceId` is the same `^[0-9]+$` with length 10..36 as every other id
/// in this crate's storage half, so each id this mints is ten digits wide. Offsetting it
/// past [`REFERENCE_STORE_ID_OFFSET`] keeps a reference id in its own range, so a
/// cross-type mix-up (a reference store id handed to `GetReferenceMetadata`) resolves to
/// nothing and is answered "not found" instead of reaching an unrelated record.
pub const REFERENCE_ID_OFFSET: u64 = 4_000_000_000;

/// How far above [`FIRST_SEQUENCE_STORE_ID`] the reference-import-job counter starts, for
/// the same reason: an `ImportJobId` is the same ten-digit decimal, and a job id handed to
/// `GetReferenceMetadata` (or a reference id handed to `GetReferenceImportJob`) must
/// resolve to nothing rather than to another record.
pub const REFERENCE_IMPORT_JOB_ID_OFFSET: u64 = 5_000_000_000;

/// The most references this emulator will hold for ONE reference store.
///
/// Emulator resource guard, not an AWS quota: a reference is created by a caller's import
/// job and reclaimed only by an explicit delete, so the per-store collection carries a cap
/// like every other growth site in this crate. An import that would take the store past it
/// is refused with the modelled `ServiceQuotaExceededException`.
pub const MAX_REFERENCES: usize = 100;

/// The most reference import jobs this emulator will hold for ONE reference store.
///
/// Emulator resource guard, for the same reason: a job record is kept so its terminal
/// status and its per-source outcomes stay readable, so the collection is capped.
pub const MAX_REFERENCE_IMPORT_JOBS: usize = 100;

/// The most bytes this emulator will read for ONE imported reference file.
///
/// Emulator resource guard, for the same reason [`MAX_READ_SET_BYTES`] exists: an imported
/// reference is held as the bytes the object store served, and that content lives in this
/// process's memory. A source object larger than this is not read, and the source it
/// belongs to is reported as the failure it is rather than as an import of part of a file.
pub const MAX_REFERENCE_FILE_BYTES: usize = 64 * 1024 * 1024;

/// The most reference content bytes this emulator will hold for ONE reference store.
///
/// Emulator resource guard, for the same reason [`MAX_READ_SET_BYTES`] exists: a reference
/// is held as the bytes the object store served plus the index derived from them, and that
/// content lives in this process's memory, so the per-store total is capped as well as the
/// per-file size. A start that would take the store past it is refused with the modelled
/// `ServiceQuotaExceededException` instead of being held.
pub const MAX_REFERENCE_BYTES: usize = 256 * 1024 * 1024;

/// The part size a reference's files are reported under.
///
/// This emulator's own chosen span, not a published one: HealthOmics serves a reference
/// file in parts (`GetReference` takes a `partNumber`), and this is the same 100 MiB span
/// the direct read set path is conducted in ([`READ_SET_UPLOAD_PART_SIZE`]), so one part
/// size serves every file this service reports. The modelled `partSize` range
/// (1..5368709120) admits it.
pub const REFERENCE_FILE_PART_SIZE: i64 = READ_SET_UPLOAD_PART_SIZE;

/// The modelled `ReferenceStatus` of a reference that is usable.
/// Source: `smithy_query(query="shape",shape="ReferenceStatus")` -> ACTIVE | DELETING |
/// DELETED.
pub const REFERENCE_STATUS_ACTIVE: &str = "ACTIVE";

/// The modelled `ReferenceCreationType` of a reference an import job produced, which is
/// the only value the enum admits.
/// Source: `smithy_query(query="shape",shape="ReferenceCreationType")` -> IMPORT.
pub const REFERENCE_CREATION_TYPE_IMPORT: &str = "IMPORT";

/// The modelled `ReferenceImportJobStatus` a job is created in: it has been accepted and
/// nothing of it has finished yet.
/// Source: `smithy_query(query="shape",shape="ReferenceImportJobStatus")` -> SUBMITTED |
/// IN_PROGRESS | CANCELLING | CANCELLED | FAILED | COMPLETED | COMPLETED_WITH_FAILURES.
pub const REFERENCE_IMPORT_JOB_STATUS_SUBMITTED: &str = "SUBMITTED";

/// The terminal `ReferenceImportJobStatus` of a job every source of which was imported.
pub const REFERENCE_IMPORT_JOB_STATUS_COMPLETED: &str = "COMPLETED";

/// The terminal status of a job SOME of whose sources were imported, from the same enum.
pub const REFERENCE_IMPORT_JOB_STATUS_COMPLETED_WITH_FAILURES: &str = "COMPLETED_WITH_FAILURES";

/// The terminal status of a job NONE of whose sources was imported.
pub const REFERENCE_IMPORT_JOB_STATUS_FAILED: &str = "FAILED";

/// The modelled `ReferenceImportJobItemStatus` a source carries while the job that names
/// it has not reached its terminal status.
/// Source: `smithy_query(query="shape",shape="ReferenceImportJobItemStatus")` ->
/// NOT_STARTED | IN_PROGRESS | FINISHED | FAILED.
pub const REFERENCE_IMPORT_SOURCE_STATUS_NOT_STARTED: &str = "NOT_STARTED";

/// The `ReferenceImportJobItemStatus` of a source that became a reference.
pub const REFERENCE_IMPORT_SOURCE_STATUS_FINISHED: &str = "FINISHED";

/// The `ReferenceImportJobItemStatus` of a source that did not.
pub const REFERENCE_IMPORT_SOURCE_STATUS_FAILED: &str = "FAILED";

/// What every operation that resolves a modelled `ReferenceId` answers when the store it
/// was asked in holds no reference under it.
///
/// The same wording class as [`REFERENCE_STORE_NOT_FOUND_MESSAGE`] and
/// [`READ_SET_NOT_FOUND_MESSAGE`]: fixed text naming the kind of resource that was
/// requested and nothing of the request.
pub const REFERENCE_NOT_FOUND_MESSAGE: &str = "The specified reference does not exist.";

/// What every operation that resolves a modelled `ImportJobId` of a reference import
/// answers when the store it was asked in holds no such job.
pub const REFERENCE_IMPORT_JOB_NOT_FOUND_MESSAGE: &str = "The specified import job does not exist.";

/// How this service states that the reference a DATA read reached is served in no such
/// part — a part number past the parts the file is served in — or holds no such file at
/// all, which is what a genome no index could be derived from holds for its index.
///
/// The storage data plane words this refusal as the error code itself, the same fixed text
/// its read set data read carries ([`READ_SET_PART_NOT_FOUND_MESSAGE`]): one wording for
/// every read of a part that plane does not hold, carrying nothing of the request.
pub const REFERENCE_PART_NOT_FOUND_MESSAGE: &str = READ_SET_PART_NOT_FOUND_MESSAGE;

/// The modelled `ReferenceFile` naming the FASTA a reference was imported from.
/// Source: `smithy_query(query="shape",shape="ReferenceFile")` -> SOURCE | INDEX.
pub const REFERENCE_FILE_SOURCE: &str = "SOURCE";

/// The modelled `ReferenceFile` naming the index this service derives from that FASTA's
/// records ([`fasta_index`]), from the same enum.
pub const REFERENCE_FILE_INDEX: &str = "INDEX";

/// The `ReferenceFile` a reference data read serves when the request names none: the
/// reference's own source file, which every reference this emulator holds was imported
/// from — the file the operation documents itself as returning "in the same format that it
/// was uploaded".
pub const DEFAULT_REFERENCE_FILE: &str = REFERENCE_FILE_SOURCE;

/// Why one source of an import job was not imported, as the job reports it per source.
///
/// Each value is a statement about what the OBJECT STORE answered for that source's file
/// (see [`::service_common::s3_object_read::ObjectRead`]) or about what the bytes it served
/// were, so a source's status message names the condition that stopped it and nothing of
/// any other source. Every one is inside the modelled `JobStatusMessage` length (1..127).
pub const SOURCE_FILE_ABSENT_MESSAGE: &str = "The source file does not exist.";

/// The message of a source whose file the object store refused to serve.
pub const SOURCE_FILE_DENIED_MESSAGE: &str =
    "The job's service role is not permitted to read the source file.";

/// The message of a source whose file could not be read: larger than this service reads,
/// or an answer no object can be read through.
pub const SOURCE_FILE_UNREADABLE_MESSAGE: &str = "The source file could not be read.";

/// The message of a source whose bytes hold no FASTA records, which is the format a
/// reference genome is imported from.
pub const SOURCE_FILE_NOT_FASTA_MESSAGE: &str = "The source file is not in FASTA format.";

/// One file of a reference: its bytes and the digest of them.
///
/// Both the source file the import read and the index derived from it are held this way,
/// so one rule reports either ([`reference_file_information`]).
#[derive(Debug, Clone, Default)]
pub struct ReferenceFile {
    /// The file's content: the bytes the import ingested, or the ones it derived.
    pub content: Vec<u8>,
    /// The MD5 digest of [`ReferenceFile::content`], from [`content_md5`].
    pub md5: String,
}

impl ReferenceFile {
    /// A file holding `content`, with the digest of those bytes.
    pub fn new(content: Vec<u8>) -> Self {
        Self {
            md5: content_md5(&content),
            content,
        }
    }

    /// The file's length, as the modelled `contentLength` (a `Long`) reports it.
    pub fn content_length(&self) -> i64 {
        self.content.len() as i64
    }

    /// How many parts of [`REFERENCE_FILE_PART_SIZE`] this file is served in, as the
    /// modelled `totalParts` reports it: a file shorter than one part is still one part.
    pub fn total_parts(&self) -> i32 {
        let part_size = REFERENCE_FILE_PART_SIZE.max(1);
        let parts = self.content_length().div_euclid(part_size)
            + i64::from(self.content_length().rem_euclid(part_size) > 0);
        parts.max(1) as i32
    }

    /// The content this file is served under the 1-based `part_number`, or `None` when it
    /// is served in no part with that number.
    ///
    /// A file is served in parts of [`REFERENCE_FILE_PART_SIZE`] — the very span
    /// [`reference_file_information`] reports as its `partSize` — so part *n* is the *n*-th
    /// such span of the stored bytes and the last part is whatever remains. The bytes are
    /// the stored ones sliced at those boundaries and nothing else: this service serves a
    /// reference file in the format it was ingested in. A number past the parts the file
    /// holds, and a file holding no bytes at all, address no span of it.
    pub fn part(&self, part_number: i32) -> Option<&[u8]> {
        let index = u64::try_from(part_number.checked_sub(1)?).ok()?;
        let part_size = u64::try_from(REFERENCE_FILE_PART_SIZE.max(1)).ok()?;
        let start = usize::try_from(index.checked_mul(part_size)?).ok()?;
        let end = start
            .saturating_add(usize::try_from(part_size).ok()?)
            .min(self.content.len());
        (start < end).then(|| &self.content[start..end])
    }
}

/// `FileInformation` for one file of a reference, every member read off that stored file.
///
/// `s3Access` is left out: it reports the S3 URI of a SEQUENCE store's object, and a
/// reference store publishes no access point of its own — neither
/// `CreateReferenceStore`'s response nor `GetReferenceStore`'s models one — so there is no
/// location to name rather than one standing for an address nothing serves.
pub fn reference_file_information(file: &ReferenceFile) -> FileInformation {
    FileInformation {
        total_parts: Some(file.total_parts()),
        part_size: Some(REFERENCE_FILE_PART_SIZE),
        content_length: Some(file.content_length()),
        s3_access: None,
        md5: Some(file.md5.clone()),
    }
}

/// One stored genome reference: every member `GetReferenceMetadata` reports, plus the
/// content of each of its files.
#[derive(Debug, Clone, Default)]
pub struct Reference {
    /// The decimal numeric id: this record's store key, rendered.
    pub id: String,
    pub arn: String,
    /// The reference store that holds this reference, so one listing can be narrowed to
    /// the store the request names and a reference id cannot be reached through another
    /// store.
    pub reference_store_id: String,
    pub name: String,
    pub description: Option<String>,
    /// The digest of the source file as it was ingested, from [`content_md5`] — the same
    /// rule a read set file's `md5` follows.
    pub md5: String,
    /// The modelled `ReferenceStatus` this reference stands in.
    pub status: String,
    pub creation_time_ms: i64,
    pub update_time_ms: i64,
    /// How this reference came to exist, from the modelled `ReferenceCreationType` enum.
    pub creation_type: String,
    /// The import job that created it.
    pub creation_job_id: String,
    /// The FASTA file the import read out of the object store.
    pub source: ReferenceFile,
    /// The index derived from that file's records ([`fasta_index`]).
    pub index: ReferenceFile,
    /// The tags the import job's source carried, which
    /// `StartReferenceImportJobSourceItem$tags` documents as "The source's tags".
    pub tags: BTreeMap<String, String>,
}

impl Reference {
    /// The file of this reference the modelled `ReferenceFile` `file` names, or `None` when
    /// the value names no file of a reference.
    ///
    /// Both members of the enum are a file this service holds the bytes of: the FASTA the
    /// import read out of the object store, and the index derived from its records — which
    /// a genome whose lines no index can address is held without, so that file is held
    /// empty and is served in no part ([`ReferenceFile::part`]).
    pub fn file(&self, file: &str) -> Option<&ReferenceFile> {
        match file {
            REFERENCE_FILE_SOURCE => Some(&self.source),
            REFERENCE_FILE_INDEX => Some(&self.index),
            _ => None,
        }
    }

    /// `files` as the wire shapes want it: the source file this reference was imported
    /// from and the index this service derived from it, both read off the stored record.
    pub fn files_output(&self) -> Option<ReferenceFiles> {
        let files = ReferenceFiles {
            source: (!self.source.content.is_empty())
                .then(|| reference_file_information(&self.source)),
            index: (!self.index.content.is_empty())
                .then(|| reference_file_information(&self.index)),
        };
        (files.source.is_some() || files.index.is_some()).then_some(files)
    }
}

/// What an import read for ONE source, ready for the clock to turn into a reference.
#[derive(Debug, Clone, Default)]
pub struct IngestedReference {
    /// The FASTA file as the object store served it.
    pub source: ReferenceFile,
    /// The index derived from its records.
    pub index: ReferenceFile,
}

impl IngestedReference {
    /// The bytes this import would add to the store that holds it.
    pub fn held_bytes(&self) -> usize {
        self.source.content.len() + self.index.content.len()
    }
}

/// One source of a reference import job: what the request named for it, what became of
/// it, and — until the clock settles the job — what the import read for it.
#[derive(Debug, Clone, Default)]
pub struct ReferenceImportSource {
    /// The `S3Uri` the request named, reported back by `GetReferenceImportJob`.
    pub source_file: String,
    pub name: String,
    pub description: Option<String>,
    pub tags: BTreeMap<String, String>,
    /// The modelled `ReferenceImportJobItemStatus` this source stands in.
    pub status: String,
    /// Why it failed, for a source that did; `None` for every other.
    pub status_message: Option<String>,
    /// The reference this source became, once the clock has settled the job.
    pub reference_id: Option<String>,
    /// What the import read for this source, held until the clock turns it into a
    /// reference: `None` for a source whose file could not be imported, which is what
    /// makes it the failure the settle reports.
    pub ingested: Option<IngestedReference>,
}

/// One stored reference import job: every member `GetReferenceImportJob` reports.
#[derive(Debug, Clone, Default)]
pub struct ReferenceImportJob {
    /// The decimal numeric id: this record's store key, rendered.
    pub id: String,
    /// The reference store this job imports into, so one store's jobs are the records
    /// that name it and a job id cannot be reached through another store.
    pub reference_store_id: String,
    pub role_arn: String,
    /// The modelled `ReferenceImportJobStatus` this job stands in.
    pub status: String,
    pub status_message: Option<String>,
    pub creation_time_ms: i64,
    /// When the job reached its terminal status; `None` while it has not.
    pub completion_time_ms: Option<i64>,
    /// When the terminal status this job owes the clock becomes due, in epoch millis;
    /// `None` once it has settled, and while the content it imports is still being read.
    pub status_due_at_ms: Option<i64>,
    /// The Region the start request was signed for, so the references this job's sources
    /// become carry the ARN of the Region the job ran in.
    pub region: String,
    /// The job's sources, in the order the request named them, which is the order
    /// `GetReferenceImportJob` reports them in.
    pub sources: Vec<ReferenceImportSource>,
}

impl ReferenceImportJob {
    /// `sources` as the wire shapes want it: one `ImportReferenceSourceItem` per source,
    /// every member read off the stored record.
    pub fn sources_output(&self) -> Vec<ImportReferenceSourceItem> {
        self.sources
            .iter()
            .map(|source| ImportReferenceSourceItem {
                source_file: Some(source.source_file.clone()),
                status: source.status.clone(),
                status_message: source.status_message.clone(),
                name: Some(source.name.clone()),
                description: source.description.clone(),
                tags: tags_output(&source.tags),
                reference_id: source.reference_id.clone(),
            })
            .collect()
    }
}

/// The ARN of the reference `id` held by the reference store `reference_store_id`, in
/// `region`.
///
/// Well inside the modelled `ReferenceArn` length (1..127): the account and region are
/// fixed and both ids are at most 36 characters.
pub fn reference_arn(region: &str, reference_store_id: &str, id: &str) -> String {
    ::engine::emulator_arn(
        ARN_SERVICE,
        region,
        &format!(
            "{REFERENCE_STORE_ARN_RESOURCE_PREFIX}{reference_store_id}{REFERENCE_ARN_INFIX}{id}"
        ),
    )
}

/// Whether `content` holds FASTA records at all, which is the format a reference genome
/// is imported from.
///
/// Read with the `noodles-fasta` record reader, so the format's own framing decides what a
/// record is rather than anything hand-written here. Nothing about how the file is WRAPPED
/// is required of it: a FASTA whose lines are of uneven length is still a FASTA, and is
/// still imported — only its index cannot be written ([`fasta_index`]).
pub fn holds_fasta_records(content: &[u8]) -> bool {
    let mut reader = ::noodles_fasta::io::Reader::new(content);
    let mut records = 0usize;
    for record in reader.records() {
        if record.is_err() {
            return false;
        }
        records += 1;
    }
    records > 0
}

/// The index of the FASTA file `content`, in the `.fai` form a FASTA index travels in,
/// when one of at most `ceiling` bytes can address those bytes, and `None` when none can.
///
/// Derived with the `noodles-fasta` indexer and written by that crate's own index writer,
/// so the format's definition decides every field (each record's name, length, offset,
/// line bases and line width) rather than anything hand-written here: the index a client
/// reads back is the index of the file this service ingested.
///
/// An index addresses a sequence by arithmetic over its line width, so a record whose
/// lines are of uneven length cannot be indexed at all — the indexer says so, and the
/// reference is then held with its source file and no index rather than with an index that
/// addresses the wrong bytes.
///
/// `ceiling` is what bounds the DERIVATION, not just its result: an index carries one line
/// per record, and a FASTA of minimal records holds many more records than its own byte
/// count would suggest, so each record is written into the one bounded buffer as it is read
/// and the derivation stops the moment that buffer passes `ceiling`. Nothing per-record is
/// accumulated beside it, so the memory this takes is the buffer's, which is the caller's
/// ceiling; a file whose index would be larger than the caller may hold is one this holds
/// no index for, the same answer as a file no index can address.
pub fn fasta_index(content: &[u8], ceiling: usize) -> Option<Vec<u8>> {
    let mut indexer = ::noodles_fasta::io::Indexer::new(content);
    let mut written = Vec::new();
    let mut records = 0usize;
    while let Some(record) = indexer.index_record().ok()? {
        // One record at a time into the one buffer: a `.fai` is a line per record with no
        // preamble, so appending each record's line is the whole index by the end of the
        // file, and no vector of records is built beside it.
        ::noodles_fasta::fai::io::Writer::new(&mut written)
            .write_index(&::noodles_fasta::fai::Index::from(vec![record]))
            .ok()?;
        if written.len() > ceiling {
            return None;
        }
        records += 1;
    }
    (records > 0).then_some(written)
}

/// What one source of an import job read: the FASTA file the object store served and the
/// index derived from it, or the message naming why the source could not be imported.
///
/// The read is the tree's one read of an Amazon S3 object
/// ([`::service_common::s3_object_read::read_object`]) over the emulator's own in-process
/// hop, so an object a caller staged with `PutObject` is the object this import ingests,
/// and the answer the store gave is what decides the outcome: a source is reported as
/// failed only where the store itself said the object is not there, is not permitted or
/// could not be read through, or where the bytes it served hold no FASTA records.
///
/// `ceiling` is the MOST this one source may hold, which the caller sets from what is left
/// of its store's own ceiling ([`MAX_REFERENCE_BYTES`]), never more than
/// [`MAX_REFERENCE_FILE_BYTES`]. It bounds the memory BEFORE it is taken, at every step
/// that takes any: the read itself is ranged to it, the gzip unframing is given one byte
/// past it ([`uncompressed_content_within`]), and the index derivation gets what is LEFT of
/// it once the content is held ([`fasta_index`]). So neither a large object, nor a small one
/// that expands, nor one whose records are small enough to index many times over can make
/// one source hold more than the store it is being imported into may end up holding. A file
/// larger than that is one this service could not read, which is what the source reports.
///
/// A source staged as a gzip stream is unframed first, the way the read set ingest reads a
/// compressed source: the compression is how the file travelled, the FASTA is what was
/// imported, so the reference holds the FASTA itself and the index it derives addresses
/// exactly those bytes.
///
/// Call it with NO state guard held — it awaits.
pub async fn ingest_reference_source(
    callback: &::smithy_server_runtime::EmbeddedEmulator,
    region: &str,
    source_file: &str,
    ceiling: usize,
) -> Result<IngestedReference, &'static str> {
    use ::service_common::s3_object_read::ObjectRead;
    let Some((bucket, key)) = ::service_common::s3_uri::object_address(source_file) else {
        return Err(SOURCE_FILE_ABSENT_MESSAGE);
    };
    let served = match ::service_common::s3_object_read::read_object(
        callback,
        region,
        &bucket,
        &key,
        None,
        ceiling.min(MAX_REFERENCE_FILE_BYTES),
    )
    .await
    {
        ObjectRead::Served(content) => content,
        ObjectRead::Absent => return Err(SOURCE_FILE_ABSENT_MESSAGE),
        ObjectRead::Denied => return Err(SOURCE_FILE_DENIED_MESSAGE),
        ObjectRead::Unreadable | ObjectRead::Unanswered => {
            return Err(SOURCE_FILE_UNREADABLE_MESSAGE)
        }
    };
    let Some(content) = uncompressed_content_within(&served, ceiling.min(MAX_REFERENCE_FILE_BYTES))
    else {
        return Err(SOURCE_FILE_UNREADABLE_MESSAGE);
    };
    let content = content.into_owned();
    if !holds_fasta_records(&content) {
        return Err(SOURCE_FILE_NOT_FASTA_MESSAGE);
    }
    // The index is the service's own product, and the budget that bounded the content
    // bounds its derivation too: what is left of the ceiling once the content is held is
    // all the index may take, so the source and its index TOGETHER never exceed what the
    // caller may hold, whatever the file's records are shaped like. An index can only
    // address a FASTA whose lines are of even length, so a genome that cannot be indexed —
    // or whose index would be larger than that remainder — is still imported, and is then
    // held with its source file alone.
    let room = ceiling
        .min(MAX_REFERENCE_FILE_BYTES)
        .saturating_sub(content.len());
    let index = fasta_index(&content, room).unwrap_or_default();
    Ok(IngestedReference {
        source: ReferenceFile::new(content),
        index: ReferenceFile::new(index),
    })
}

impl ComAmazonawsOmicsOmicsState {
    /// Apply the terminal status every reference import job the clock already owed one by
    /// `now_ms` reaches, which is where each of that job's sources becomes the reference
    /// the import read for it.
    ///
    /// Called from [`ComAmazonawsOmicsOmicsState::settle`], so no operation can observe a
    /// job the clock has already finished, nor a reference whose job has not finished yet.
    /// Nothing here reads an object or computes a digest: the content was read where the
    /// start request was served, so this settles state the import already established.
    pub(super) fn settle_reference_imports(&mut self, now_ms: i64) {
        let due: Vec<u64> = self
            .reference_import_jobs
            .iter()
            .filter(|(_, job)| job.status_due_at_ms.is_some_and(|due| due <= now_ms))
            .map(|(key, _)| *key)
            .collect();
        for key in due {
            // Taken out of the map for the duration: minting each source's reference id is
            // a write to this same state, and the job goes back under its own key with the
            // outcome of every one of its sources.
            let Some(mut job) = self.reference_import_jobs.remove(&key) else {
                continue;
            };
            let completed_at_ms = job.status_due_at_ms.take().unwrap_or(now_ms);
            let (mut imported, mut failed) = (0usize, 0usize);
            for index in 0..job.sources.len() {
                match job.sources[index].ingested.take() {
                    Some(ingested) => {
                        let (reference_key, reference_id) = self.next_reference_id();
                        let source = &job.sources[index];
                        let reference = Reference {
                            arn: reference_arn(
                                &job.region,
                                &job.reference_store_id,
                                &reference_id,
                            ),
                            id: reference_id.clone(),
                            reference_store_id: job.reference_store_id.clone(),
                            name: source.name.clone(),
                            description: source.description.clone(),
                            md5: ingested.source.md5.clone(),
                            // The reference the import produced is usable the moment it
                            // exists: no value of the modelled `ReferenceStatus` is a
                            // transient "being created" state, so it owes the clock
                            // nothing of its own.
                            status: REFERENCE_STATUS_ACTIVE.to_string(),
                            creation_time_ms: completed_at_ms,
                            update_time_ms: completed_at_ms,
                            creation_type: REFERENCE_CREATION_TYPE_IMPORT.to_string(),
                            creation_job_id: job.id.clone(),
                            source: ingested.source,
                            index: ingested.index,
                            tags: source.tags.clone(),
                        };
                        self.references.insert(reference_key, reference);
                        let source = &mut job.sources[index];
                        source.status = REFERENCE_IMPORT_SOURCE_STATUS_FINISHED.to_string();
                        source.reference_id = Some(reference_id);
                        imported += 1;
                    }
                    None => {
                        job.sources[index].status =
                            REFERENCE_IMPORT_SOURCE_STATUS_FAILED.to_string();
                        failed += 1;
                    }
                }
            }
            // The job's own status is what became of its sources: every one imported, none
            // imported (which is what a job that imported nothing is, however many sources
            // it named), or some of each.
            job.status = match (imported, failed) {
                (0, _) => REFERENCE_IMPORT_JOB_STATUS_FAILED,
                (_, 0) => REFERENCE_IMPORT_JOB_STATUS_COMPLETED,
                _ => REFERENCE_IMPORT_JOB_STATUS_COMPLETED_WITH_FAILURES,
            }
            .to_string();
            job.completion_time_ms = Some(completed_at_ms);
            self.reference_import_jobs.insert(key, job);
        }
    }

    /// The reference the modelled `ReferenceId` `id` names INSIDE the reference store
    /// `reference_store_id`, or `None`.
    ///
    /// A reference belongs to the store that holds it — every reference operation names
    /// both ids — so a reference id presented under another store resolves to nothing here
    /// rather than reaching that record.
    pub fn reference(&self, reference_store_id: &str, id: &str) -> Option<&Reference> {
        self.references
            .get(&numeric_id(id)?)
            .filter(|reference| reference.reference_store_id == reference_store_id)
    }

    /// Every reference held by `reference_store_id`, in creation order: the map's own key
    /// order.
    pub fn references_for<'a>(
        &'a self,
        reference_store_id: &'a str,
    ) -> impl Iterator<Item = (&'a u64, &'a Reference)> + 'a {
        self.references
            .iter()
            .filter(move |(_, reference)| reference.reference_store_id == reference_store_id)
    }

    /// Whether `reference_store_id` still holds a reference, which is what stands in the
    /// way of deleting the store itself.
    pub fn holds_references(&self, reference_store_id: &str) -> bool {
        self.references_for(reference_store_id).next().is_some()
    }

    /// The content bytes every reference of `reference_store_id` holds together: each
    /// reference's source file and the index derived from it.
    pub fn reference_bytes_held(&self, reference_store_id: &str) -> usize {
        self.references_for(reference_store_id)
            .map(|(_, reference)| reference.source.content.len() + reference.index.content.len())
            .sum()
    }

    /// The reference import job the modelled `ImportJobId` `id` names INSIDE the reference
    /// store `reference_store_id`, resolved by the same rule as a reference.
    pub fn reference_import_job(
        &self,
        reference_store_id: &str,
        id: &str,
    ) -> Option<&ReferenceImportJob> {
        self.reference_import_jobs
            .get(&numeric_id(id)?)
            .filter(|job| job.reference_store_id == reference_store_id)
    }

    /// The same record, for an operation that CHANGES the job, resolved by the same rule,
    /// so a read and a write cannot disagree about which job a pair of ids names.
    pub fn reference_import_job_mut(
        &mut self,
        reference_store_id: &str,
        id: &str,
    ) -> Option<&mut ReferenceImportJob> {
        self.reference_import_jobs
            .get_mut(&numeric_id(id)?)
            .filter(|job| job.reference_store_id == reference_store_id)
    }

    /// Every reference import job started against `reference_store_id`, in creation order.
    pub fn reference_import_jobs_for<'a>(
        &'a self,
        reference_store_id: &'a str,
    ) -> impl Iterator<Item = (&'a u64, &'a ReferenceImportJob)> + 'a {
        self.reference_import_jobs
            .iter()
            .filter(move |(_, job)| job.reference_store_id == reference_store_id)
    }

    /// Remove every reference and every import job held by the reference store
    /// `reference_store_id`, matched on the store's NUMERIC key the way every other lookup
    /// in this crate resolves one.
    ///
    /// Reached from [`ComAmazonawsOmicsOmicsState::remove_reference_store`]: a reference
    /// and a job live INSIDE the store they name, so a record left behind would be one
    /// nothing could ever read.
    pub(super) fn remove_reference_store_contents(&mut self, key: u64) {
        self.references
            .retain(|_, reference| numeric_id(&reference.reference_store_id) != Some(key));
        self.reference_import_jobs
            .retain(|_, job| numeric_id(&job.reference_store_id) != Some(key));
    }

    /// Mint the next reference id, from [`FIRST_SEQUENCE_STORE_ID`] plus
    /// [`REFERENCE_ID_OFFSET`] so every one is the ten-digit decimal the modelled
    /// `ReferenceId` length admits and no reference shares an id with a store, an upload,
    /// a read set or an import job.
    pub fn next_reference_id(&mut self) -> (u64, String) {
        let key = FIRST_SEQUENCE_STORE_ID + REFERENCE_ID_OFFSET + self.next_reference_id;
        self.next_reference_id += 1;
        (key, key.to_string())
    }

    /// Mint the next reference import job id, the same way, from
    /// [`REFERENCE_IMPORT_JOB_ID_OFFSET`], so no job shares an id with a reference.
    pub fn next_reference_import_job_id(&mut self) -> (u64, String) {
        let key = FIRST_SEQUENCE_STORE_ID
            + REFERENCE_IMPORT_JOB_ID_OFFSET
            + self.next_reference_import_job_id;
        self.next_reference_import_job_id += 1;
        (key, key.to_string())
    }
}
