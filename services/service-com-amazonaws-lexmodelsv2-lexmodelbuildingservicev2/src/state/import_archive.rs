// SPDX-License-Identifier: CC0-1.0

//! The archive an import reads: the address it is uploaded to, and the definition files
//! read back out of it.
//!
//! `CreateUploadUrl` hands out "a pre-signed S3 write URL. Upload the zip archive file that
//! contains the definition of your bot or bot locale", and a pre-signed S3 write URL is an
//! address of the OBJECT STORE: a caller follows it with a plain `PUT` carrying the archive
//! and no signing of its own, and the store answers 200 and holds the object. So the address
//! this service signs is the object's own path in the Amazon S3 this emulator serves
//! ([`import_archive_bucket`] / [`import_archive_key`]), signed for that store's signing
//! name, and the archive an import reads is the object a caller wrote there
//! ([`uploaded_import_archive`]). ONE place states the address, so the URL this service
//! mints and the object an import reads cannot disagree about which upload is named.
//!
//! What the archive CARRIES is read here. It is the tree `CreateExport` writes — a manifest
//! beside one directory per bot, each holding the bot's definition, its locales, each
//! locale's intents and slot types, and each intent's slots (see [`super::export_archive`])
//! — so an archive this emulator exported is an archive it imports, which is the round trip
//! AWS documents importing and exporting bots as. Reading it yields the DEFINITION
//! DOCUMENTS; what those documents become in the store is
//! [`super::imported_resources`]. The CUSTOM VOCABULARY of a locale travels in that tree as a
//! delimited file instead ([`CUSTOM_VOCABULARY_FILE`]), read as the phrases it states (see
//! [`super::custom_vocabularies`]): an archive of a vocabulary alone carries just that file,
//! and an archive of a bot or a bot locale carries it inside the directory of the locale it
//! belongs to, so an import of either creates the vocabulary beside the locale.
//!
//! Reading is BOUNDED, because the bytes come from a caller: at most
//! [`IMPORT_ARCHIVE_MAX_FILES`] entries are visited and at most
//! [`IMPORT_ARCHIVE_MAX_BYTES`] of definitions are inflated across the whole archive, so a
//! large or hostile archive costs those bounds and nothing more. It is synchronous CPU work
//! over caller bytes, so a caller runs it on the blocking pool (see
//! `crate::ops::start_import`) rather than on the worker serving the request.

use std::collections::BTreeMap;
use std::io::Read;

use ::serde_json::Value;

use super::*;

/// How long the write URL `CreateUploadUrl` hands out stays valid.
///
/// AWS documents neither an expiry for it nor a default for the pre-signed URLs it mints
/// for this API, so the span is CHOSEN, and it is the same one the archive of an export is
/// announced for ([`EXPORT_ARCHIVE_URL_EXPIRY`]): long enough for a client to upload the
/// archive it has just built, short enough that an address this emulator handed out does
/// not stay writable for the life of the process. It is also how long the `importId` issued
/// with it resolves ([`IMPORT_UPLOAD_RETENTION`]).
pub const IMPORT_UPLOAD_URL_EXPIRY: Duration = EXPORT_ARCHIVE_URL_EXPIRY;

/// How many entries of one uploaded archive are visited.
///
/// The same CHOSEN bound an export's archive is assembled under
/// ([`EXPORT_ARCHIVE_MAX_FILES`]), applied to the read: an archive this emulator wrote
/// passes it, and one that carries more is refused rather than walked.
pub const IMPORT_ARCHIVE_MAX_FILES: usize = EXPORT_ARCHIVE_MAX_FILES;

/// How many bytes of definition files one uploaded archive may inflate to, across every
/// entry read.
///
/// The same CHOSEN bound an export's archive is assembled under
/// ([`EXPORT_ARCHIVE_MAX_BYTES`]), applied to the read, and the one that keeps a zip whose
/// entries claim to inflate to far more than they occupy from costing this process more
/// than that: the cap is charged as each entry is inflated, so the bound precedes the
/// growth.
pub const IMPORT_ARCHIVE_MAX_BYTES: usize = EXPORT_ARCHIVE_MAX_BYTES;

/// The signing name of the object store an upload address names, which is the service a
/// caller following that address reaches: the archive is written there, so the signed
/// address names the very service that holds it.
///
/// It is also what makes the published URL FOLLOWABLE as AWS's own is: a pre-signed S3 URL
/// is honoured on a plain request carrying nothing but the query the URL already has, which
/// is how the store's own pre-signed requests are authenticated.
pub const OBJECT_STORE_SIGNING_NAME: &str = "s3";

/// The suffix an uploaded archive's object key ends in — the zip archive it addresses.
const IMPORT_ARCHIVE_KEY_SUFFIX: &str = ".zip";

/// The bucket this service keeps one Region's uploaded import archives in.
///
/// Per-account and per-region, because an import is a regional job of one account: an
/// archive uploaded for an `importId` issued in one Region is not an object of another's.
/// The name satisfies the modelled `S3BucketName` shape (len 3..63, pattern
/// `^[a-z0-9][\.\-a-z0-9]{1,61}[a-z0-9]$`,
/// `smithy_query(query="shape",shape="S3BucketName")`).
#[must_use]
pub fn import_archive_bucket(region: &str) -> String {
    format!(
        "lex-import-archives-{account}-{region}",
        account = ::engine::emulator_account_id(),
    )
}

/// The key the archive of the issued `import_id` is held under.
///
/// ONE place states the form, so the address [`import_upload_url`] signs and the object
/// [`uploaded_import_archive`] reads cannot disagree about it.
#[must_use]
pub fn import_archive_key(import_id: &str) -> String {
    format!("{import_id}{IMPORT_ARCHIVE_KEY_SUFFIX}")
}

/// The address `CreateUploadUrl` hands out for one issued `importId`, pre-signed against
/// the base URL this emulator is reached on, or `None` for a request that cannot be signed.
///
/// Signed through the framework's own URL signer, exactly as the archive of an export is
/// announced ([`export_archive_url`]): the signature names the `PUT` and the path it was
/// minted for and the instant it stops verifying, and the host is the host the caller
/// reached this service on rather than one only AWS serves. It is signed for the OBJECT
/// STORE ([`OBJECT_STORE_SIGNING_NAME`]), which is the service that then serves the write:
/// the published value is "a pre-signed S3 write URL", so a caller follows it with a plain
/// `PUT` of the archive and nothing else, and the emulator authenticates that request the
/// way the store's own pre-signed writes are authenticated.
#[must_use]
pub fn import_upload_url(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    import_id: &str,
) -> Option<String> {
    let path = format!(
        "/{bucket}/{key}",
        bucket = import_archive_bucket(region),
        key = import_archive_key(import_id),
    );
    let request = smithy_server_runtime::SignedUrlRequest::new(
        smithy_server_runtime::http::Method::PUT,
        OBJECT_STORE_SIGNING_NAME,
        &path,
    )
    .region(region);
    match ctx.url_signer().sign(request, IMPORT_UPLOAD_URL_EXPIRY) {
        Ok(signed) => Some(signed.as_str().to_string()),
        Err(error) => {
            ::tracing::warn!(%error, "an import upload URL could not be signed");
            None
        }
    }
}

/// Stand up the bucket an upload address names, so the write that address admits has a
/// bucket to land in.
///
/// Called by `CreateUploadUrl`, the one operation that publishes such an address — a bucket
/// is stood up for an address that was handed out, never by a read. Idempotent in effect: a
/// name the one bucket namespace already holds answers [`BUCKET_EXISTS_STATUS`], which is
/// this bucket already being there. The object store answering nothing says nothing about
/// this service's own record, so a failure is logged and the call still answers; what a
/// caller then finds at the address is the store's own answer.
///
/// Call it with NO state guard held — it awaits.
pub async fn create_import_archive_bucket(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
) {
    let bucket = import_archive_bucket(region);
    let client = ::service_common::s3_client::s3_client(ctx.callback(), region);
    let configuration = (region != UNCONSTRAINED_BUCKET_REGION).then(|| {
        ::aws_sdk_s3::types::CreateBucketConfiguration::builder()
            .location_constraint(::aws_sdk_s3::types::BucketLocationConstraint::from(region))
            .build()
    });
    if let Err(error) = client
        .create_bucket()
        .bucket(&bucket)
        .set_create_bucket_configuration(configuration)
        .send()
        .await
    {
        let status = error
            .raw_response()
            .map(|response| response.status().as_u16());
        if status != Some(BUCKET_EXISTS_STATUS) {
            ::tracing::warn!(
                bucket = %bucket,
                detail = %::aws_smithy_types::error::display::DisplayErrorContext(&error),
                "the bucket this service keeps uploaded import archives in was not created"
            );
        }
    }
}

/// The archive uploaded to the address the issued `import_id` was handed out with, or why
/// there is none to import.
///
/// The bytes are the OBJECT's: the address is the object store's own, so what an import
/// reads is what a caller wrote there, read back through this emulator's Amazon S3 over the
/// in-process callback ([`::service_common::s3_object_read`], which opens no socket and
/// reaches nothing outside this process). An address nothing was written to, and one whose
/// bucket the store does not hold, are both the upload that was never made.
///
/// Bounded by [`IMPORT_ARCHIVE_MAX_BYTES`], the same cap the READ of an archive is charged
/// against: a larger object is refused rather than buffered whole.
///
/// Call it with NO state guard held — it awaits.
pub async fn uploaded_import_archive(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    import_id: &str,
) -> Result<::bytes::Bytes, ImportArchiveRefused> {
    let read = ::service_common::s3_object_read::read_object(
        ctx.callback(),
        region,
        &import_archive_bucket(region),
        &import_archive_key(import_id),
        None,
        IMPORT_ARCHIVE_MAX_BYTES,
    )
    .await;
    match read {
        ::service_common::s3_object_read::ObjectRead::Served(bytes) => {
            Ok(::bytes::Bytes::from(bytes))
        }
        // The store answered that it holds nothing at that address: nothing was ever
        // uploaded to the URL the id was issued with.
        ::service_common::s3_object_read::ObjectRead::Absent => Err(ImportArchiveRefused::Absent),
        // There is an object and it cannot be read through as an archive: larger than one
        // import reads, or an answer no archive arrives in.
        ::service_common::s3_object_read::ObjectRead::Unreadable => {
            Err(ImportArchiveRefused::TooLarge)
        }
        // Nothing established that the archive is there, so there is none to import.
        ::service_common::s3_object_read::ObjectRead::Denied
        | ::service_common::s3_object_read::ObjectRead::Unanswered => {
            Err(ImportArchiveRefused::Absent)
        }
    }
}

/// The Region whose buckets are created with no location constraint, which is the one
/// Amazon S3 takes as the absence of one.
const UNCONSTRAINED_BUCKET_REGION: &str = "us-east-1";

/// What Amazon S3 answers a `CreateBucket` for a name the one bucket namespace already
/// holds, which is this service's own bucket already being there.
const BUCKET_EXISTS_STATUS: u16 = 409;

/// Why an uploaded archive could not be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportArchiveRefused {
    /// Nothing was uploaded to the address the issued `importId` was handed out with, so
    /// there is no archive to import at all.
    Absent,
    /// The bytes uploaded are not a zip container.
    NotAnArchive,
    /// The archive carries more entries than one import visits
    /// ([`IMPORT_ARCHIVE_MAX_FILES`]).
    TooManyFiles,
    /// The archive's definitions inflate past what one import reads
    /// ([`IMPORT_ARCHIVE_MAX_BYTES`]).
    TooLarge,
    /// The archive is a zip container but carries no definition file this service reads.
    NoDefinition,
}

impl ImportArchiveRefused {
    /// The reason an import job reports for a read that was refused.
    ///
    /// `DescribeImport` documents `failureReasons` as "one or more reasons why the import
    /// could not be completed", and this is the sentence for each way the archive itself
    /// was unreadable: it names what was wrong with the upload and the bound it was past,
    /// and carries nothing else from the request.
    #[must_use]
    pub fn reason(self) -> String {
        match self {
            Self::Absent => {
                "No archive was uploaded to the URL issued for this import id. Upload the \
                 zip archive to that URL and start the import again."
                    .to_string()
            }
            Self::NotAnArchive => {
                "The uploaded file is not a zip archive. Upload the zip archive that \
                 contains the definition of your bot or bot locale and start the import \
                 again."
                    .to_string()
            }
            Self::TooManyFiles => format!(
                "The uploaded archive holds more than {IMPORT_ARCHIVE_MAX_FILES} files. \
                 Import one bot locale at a time."
            ),
            Self::TooLarge => format!(
                "The uploaded archive holds more than {IMPORT_ARCHIVE_MAX_BYTES} bytes of \
                 definition files. Import one bot locale at a time."
            ),
            Self::NoDefinition => {
                "The uploaded archive holds no bot or bot locale definition. Upload an \
                 archive exported from Amazon Lex and start the import again."
                    .to_string()
            }
        }
    }
}

/// The definition files one uploaded archive carries, each parsed as the JSON document it
/// is, keyed by its path in the archive's tree — and the custom-vocabulary file, which is a
/// delimited document rather than a JSON one.
///
/// Only the files this service READS are kept — the bot, locale, intent, slot and slot type
/// definitions the tree lays out, and the custom vocabulary of a locale — so an archive
/// carrying anything else costs the bounds above and nothing more.
#[derive(Debug, Clone, Default)]
pub struct ImportArchive {
    files: BTreeMap<String, Value>,
    /// The text of every custom-vocabulary file the archive carries
    /// ([`CUSTOM_VOCABULARY_FILE`]), keyed by its path in the tree — the path is what tells
    /// WHICH locale's subtree a vocabulary sits in, so an archive of a bot with a
    /// vocabulary per locale imports each into the locale that carries it.
    vocabularies: BTreeMap<String, String>,
}

/// One definition the archive carries: where it sits in the tree, and the document itself.
///
/// The ROOT is the directory the definition lives in, which is what the definitions nested
/// under it are found by: a locale's intents live under its own root, an intent's slots
/// under the intent's.
#[derive(Debug, Clone, Copy)]
pub struct ArchivedDefinition<'a> {
    pub root: &'a str,
    pub document: &'a Value,
}

impl<'a> ArchivedDefinition<'a> {
    /// A string member of the definition, or `None` where the document carries none.
    #[must_use]
    pub fn text(&self, member: &str) -> Option<String> {
        self.document
            .get(member)
            .and_then(Value::as_str)
            .map(str::to_string)
    }

    /// A number member of the definition.
    #[must_use]
    pub fn number(&self, member: &str) -> Option<f64> {
        self.document.get(member).and_then(Value::as_f64)
    }

    /// A whole-number member of the definition, as the modelled integer members carry it.
    #[must_use]
    pub fn integer(&self, member: &str) -> Option<i32> {
        let value = self.document.get(member)?.as_i64()?;
        i32::try_from(value).ok()
    }

    /// A modelled shape member of the definition, deserialized through the SHAPE's own
    /// schema, so every member a definition file states is read exactly as this service's
    /// model declares it. `None` where the document carries no such member, or carries one
    /// the shape cannot hold.
    #[must_use]
    pub fn shape<T: ::aws_smithy_schema_server::DeserializableStruct>(
        &self,
        member: &str,
    ) -> Option<T> {
        shape_of(self.document.get(member)?)
    }

    /// Every element of a modelled LIST member, under the same contract as
    /// [`Self::shape`]; an element the shape cannot hold is left out rather than failing
    /// the whole list. `None` where the document carries no such member.
    #[must_use]
    pub fn shape_list<T: ::aws_smithy_schema_server::DeserializableStruct>(
        &self,
        member: &str,
    ) -> Option<Vec<T>> {
        let entries = self.document.get(member)?.as_array()?;
        Some(entries.iter().filter_map(shape_of).collect())
    }
}

/// One modelled shape read out of the JSON a definition file carries it as, through the
/// shape's own schema.
fn shape_of<T: ::aws_smithy_schema_server::DeserializableStruct>(value: &Value) -> Option<T> {
    let document = ::serde_json::to_vec(value).ok()?;
    let codec = ::aws_smithy_schema_server::json::JsonCodec::rest_json();
    let mut deserializer =
        ::aws_smithy_schema::codec::Codec::create_deserializer(&codec, &document);
    T::deserialize(&mut deserializer).ok()
}

impl ImportArchive {
    /// Read `bytes` as the archive an import was uploaded, or why it could not be read.
    ///
    /// Synchronous CPU work over caller bytes, bounded by [`IMPORT_ARCHIVE_MAX_FILES`] and
    /// [`IMPORT_ARCHIVE_MAX_BYTES`]: the byte cap is charged as each entry is inflated and
    /// each entry is read through a reader TAKING only what is left of it, so what this
    /// holds is never more than one definition past the cap however much an entry claims to
    /// inflate to.
    pub fn read(bytes: &[u8]) -> Result<Self, ImportArchiveRefused> {
        let mut archive = ::zip::ZipArchive::new(::std::io::Cursor::new(bytes))
            .map_err(|_| ImportArchiveRefused::NotAnArchive)?;
        if archive.len() > IMPORT_ARCHIVE_MAX_FILES {
            return Err(ImportArchiveRefused::TooManyFiles);
        }
        let mut files = BTreeMap::new();
        let mut vocabularies = BTreeMap::new();
        let mut bytes_left = IMPORT_ARCHIVE_MAX_BYTES;
        for index in 0..archive.len() {
            let Ok(entry) = archive.by_index(index) else {
                continue;
            };
            // zip reports an entry's name as a `Result`, because a name that is not valid
            // UTF-8 cannot be reported as a file path at all.
            let Ok(name) = entry.name().map(|name| name.to_string()) else {
                continue;
            };
            let vocabulary_file = is_custom_vocabulary_file(&name);
            if !vocabulary_file && !is_definition_file(&name) {
                continue;
            }
            let mut document = String::new();
            let taken = u64::try_from(bytes_left).unwrap_or(u64::MAX);
            if entry.take(taken + 1).read_to_string(&mut document).is_err() {
                // An entry whose bytes cannot be inflated, or that does not hold text, is
                // not a definition file: the archive is refused rather than imported half.
                return Err(ImportArchiveRefused::NotAnArchive);
            }
            bytes_left = bytes_left
                .checked_sub(document.len())
                .ok_or(ImportArchiveRefused::TooLarge)?;
            // The custom vocabulary is a DELIMITED document, so it is kept as the text it
            // is rather than parsed as JSON, under the path it sits at.
            if vocabulary_file {
                vocabularies.insert(name, document);
                continue;
            }
            let Ok(parsed) = ::serde_json::from_str::<Value>(&document) else {
                continue;
            };
            if parsed.is_object() {
                files.insert(name, parsed);
            }
        }
        if files.is_empty() && vocabularies.is_empty() {
            return Err(ImportArchiveRefused::NoDefinition);
        }
        Ok(Self {
            files,
            vocabularies,
        })
    }

    /// The phrases the custom-vocabulary file the archive carries states, or why they could
    /// not be read — which, for an archive of a bot or a bot locale that carries no such
    /// file, is that it carries none at all.
    ///
    /// It is the file an import of a CUSTOM VOCABULARY reads, which is an import of the one
    /// vocabulary the archive carries, wherever in the tree it sits.
    ///
    /// Bounded where it is read (`super::custom_vocabularies::custom_vocabulary_rows`).
    pub fn custom_vocabulary(&self) -> Result<Vec<CustomVocabularyRow>, CustomVocabularyRefused> {
        let text = self
            .vocabularies
            .values()
            .next()
            .ok_or(CustomVocabularyRefused::Absent)?;
        super::custom_vocabularies::custom_vocabulary_rows(text)
    }

    /// The phrases the custom vocabulary of ONE locale of the archive states, or `None`
    /// where the archive carries no vocabulary for that locale — the inner `Result` being
    /// why the file it does carry could not be read.
    ///
    /// The vocabulary of a locale sits INSIDE that locale's own subtree, wherever in it and
    /// under whatever name ([`is_custom_vocabulary_file`]), which is where an export of a bot
    /// or of a locale writes it. An archive that carries exactly one locale and one such
    /// file carries that locale's vocabulary wherever the file sits, which is the same
    /// reading an import of a single locale gives the locale definition itself.
    #[must_use]
    pub fn locale_custom_vocabulary(
        &self,
        locale: &ArchivedDefinition<'_>,
    ) -> Option<Result<Vec<CustomVocabularyRow>, CustomVocabularyRefused>> {
        let subtree = format!("{}/", locale.root);
        let text = self
            .vocabularies
            .iter()
            .find(|(path, _)| path.starts_with(&subtree))
            .map(|(_, text)| text)
            .or_else(|| {
                let single_locale = self.rooted(BOT_LOCALE_DEFINITION_FILE).len() == 1;
                (single_locale && self.vocabularies.len() == 1)
                    .then(|| self.vocabularies.values().next())
                    .flatten()
            })?;
        Some(super::custom_vocabularies::custom_vocabulary_rows(text))
    }

    /// The bot definition the archive carries, and the root directory it sits in — `None`
    /// for an archive of a single locale, which "contains only the definition of a single
    /// bot locale" and so carries no bot definition.
    #[must_use]
    pub fn bot(&self) -> Option<ArchivedDefinition<'_>> {
        self.rooted(BOT_DEFINITION_FILE).into_iter().next()
    }

    /// Every locale definition the archive carries, in the order their paths sort, each
    /// with its own root.
    #[must_use]
    pub fn locales(&self) -> Vec<ArchivedDefinition<'_>> {
        self.rooted(BOT_LOCALE_DEFINITION_FILE)
    }

    /// Every intent definition of one locale, each with its own root — the directory its
    /// slots live under.
    #[must_use]
    pub fn intents(&self, locale: &ArchivedDefinition<'_>) -> Vec<ArchivedDefinition<'_>> {
        self.under(locale.root, INTENTS_DIRECTORY, INTENT_DEFINITION_FILE)
    }

    /// Every slot definition of one intent.
    #[must_use]
    pub fn slots(&self, intent: &ArchivedDefinition<'_>) -> Vec<ArchivedDefinition<'_>> {
        self.under(intent.root, SLOTS_DIRECTORY, SLOT_DEFINITION_FILE)
    }

    /// Every custom slot type definition of one locale.
    #[must_use]
    pub fn slot_types(&self, locale: &ArchivedDefinition<'_>) -> Vec<ArchivedDefinition<'_>> {
        self.under(locale.root, SLOT_TYPES_DIRECTORY, SLOT_TYPE_DEFINITION_FILE)
    }

    /// Every definition held in a file called `file_name`, with the directory each sits in.
    fn rooted(&self, file_name: &str) -> Vec<ArchivedDefinition<'_>> {
        self.files
            .iter()
            .filter_map(|(path, document)| {
                let root = path.strip_suffix(file_name)?.strip_suffix('/')?;
                Some(ArchivedDefinition { root, document })
            })
            .collect()
    }

    /// Every definition held at `<root>/<directory>/<name>/<file_name>` — one level of
    /// named directories under one of the tree's own directories, which is how the archive
    /// lays out the children of a resource.
    fn under(
        &self,
        root: &str,
        directory: &str,
        file_name: &str,
    ) -> Vec<ArchivedDefinition<'_>> {
        let prefix = format!("{root}/{directory}/");
        self.rooted(file_name)
            .into_iter()
            .filter(|definition| {
                definition
                    .root
                    .strip_prefix(&prefix)
                    .is_some_and(|name| !name.contains('/'))
            })
            .collect()
    }
}

/// Whether an archive entry is a definition file this service reads — one of the five the
/// archive's tree lays out ([`super::export_archive`] writes them).
fn is_definition_file(name: &str) -> bool {
    const DEFINITION_FILES: [&str; 5] = [
        BOT_DEFINITION_FILE,
        BOT_LOCALE_DEFINITION_FILE,
        INTENT_DEFINITION_FILE,
        SLOT_DEFINITION_FILE,
        SLOT_TYPE_DEFINITION_FILE,
    ];
    DEFINITION_FILES
        .iter()
        .any(|file| name.rsplit('/').next() == Some(*file))
}

/// Whether an archive entry is the custom-vocabulary document of a locale.
///
/// This service WRITES one canonical name ([`CUSTOM_VOCABULARY_FILE`]) and READS the entry
/// by what it IS rather than by that spelling: a document whose own name states the custom
/// vocabulary, whatever case or punctuation separates the words and whatever extension such a
/// delimited or JSON file is prepared under, wherever in the tree it sits — or one held in a
/// directory of that name, which is where an archive that gives the vocabulary a directory of
/// its own puts it. Reading it liberally is what lets an archive prepared elsewhere import
/// here, while one written here is written one way. The DELIMITER is read off the file as well
/// (`super::custom_vocabularies::custom_vocabulary_rows`), never off its name.
///
/// A DEFINITION document is never one of these, whatever directory holds it: an archive names
/// a bot's directory after the bot ([`super::export_archive`]), and a bot, a locale or an
/// intent may legitimately be called after the custom vocabulary, so the directory's name
/// decides only for an entry that is not one of the definition documents of the tree.
fn is_custom_vocabulary_file(name: &str) -> bool {
    let mut segments = name.rsplit('/');
    let file = segments.next().unwrap_or_default();
    let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
    if names_a_custom_vocabulary(stem) {
        return true;
    }
    !is_definition_file(name) && segments.next().is_some_and(names_a_custom_vocabulary)
}

/// Whether a path segment names the custom vocabulary, read without case and without
/// anything that is not a letter or a digit — so `CustomVocabulary`, `custom_vocabulary` and
/// `Custom-Vocabulary` are one name.
fn names_a_custom_vocabulary(segment: &str) -> bool {
    let words: String = segment
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .flat_map(char::to_lowercase)
        .collect();
    words == "customvocabulary"
}
