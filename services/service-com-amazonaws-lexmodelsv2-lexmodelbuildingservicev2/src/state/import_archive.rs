// SPDX-License-Identifier: CC0-1.0

//! The archive an import reads: the address it is uploaded to, and the definition files
//! read back out of it.
//!
//! `CreateUploadUrl` hands out "a pre-signed S3 write URL. Upload the zip archive file that
//! contains the definition of your bot or bot locale", and the location this emulator keeps
//! such an upload at is this emulator itself: the call signs a URL addressing the path
//! [`import_upload_path`] gives the `importId` it issued, so the URL leads back here and
//! verifies, and `crate::service`'s upload route takes the archive written to it (see
//! `crate::service::import_upload`). The path space is read back by the same rule the
//! address is built from ([`import_upload_id`]), so the URL this service mints and the
//! request it serves cannot disagree about which upload is named.
//!
//! What the archive CARRIES is read here. It is the tree `CreateExport` writes — a manifest
//! beside one directory per bot, each holding the bot's definition, its locales, each
//! locale's intents and slot types, and each intent's slots (see [`super::export_archive`])
//! — so an archive this emulator exported is an archive it imports, which is the round trip
//! AWS documents importing and exporting bots as. Reading it yields the DEFINITION
//! DOCUMENTS; what those documents become in the store is
//! [`super::imported_resources`].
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

/// How many bytes of archive one upload accepts.
///
/// The same bound the READ of an archive is charged against
/// ([`IMPORT_ARCHIVE_MAX_BYTES`]), so an archive this store holds is one an import can
/// read: a `PUT` past it is refused by the upload route rather than held for an import that
/// would refuse it.
pub const IMPORT_UPLOAD_MAX_BYTES: usize = IMPORT_ARCHIVE_MAX_BYTES;

/// The first path segment every upload address carries, which is what makes a request the
/// upload route's rather than one of this model's own operations: no operation of this
/// service binds a URI under it (`smithy_query(query="digest")` lists every bound route).
pub const IMPORT_UPLOAD_PATH_SEGMENT: &str = "lexv2-import-archives";

/// The suffix an uploaded archive's path ends in — the zip archive it addresses.
const IMPORT_UPLOAD_PATH_SUFFIX: &str = ".zip";

/// The method an archive is uploaded with, which is the method its address is signed for:
/// the published URL is a WRITE URL, and a pre-signed S3 write URL is followed with `PUT`.
pub const IMPORT_UPLOAD_METHOD: &str = "PUT";

/// The path an uploaded archive is addressed at: the published segment, the account whose
/// imports this store holds, and the issued `importId`.
///
/// ONE place states the form, so the address [`import_upload_url`] signs and the request
/// `crate::service` claims back cannot disagree about it (see [`import_upload_id`]).
#[must_use]
pub fn import_upload_path(import_id: &str) -> String {
    format!(
        "/{IMPORT_UPLOAD_PATH_SEGMENT}/{account}/{import_id}{IMPORT_UPLOAD_PATH_SUFFIX}",
        account = ::engine::emulator_account_id(),
    )
}

/// The issued `importId` whose upload `path` addresses, or `None` when it addresses none.
///
/// Read from the SAME parts [`import_upload_path`] lays out: the published segment, this
/// emulator's account, and an id of the modelled `Id` shape (len 10..10, pattern
/// `^[0-9a-zA-Z]+$`, `smithy_query(query="shape",shape="Id")`). Whether the store HOLDS an
/// issued upload under that id is not decided here but where those records are, so an
/// address for an id this service never issued is answered as the upload it does not hold.
#[must_use]
pub fn import_upload_id(path: &str) -> Option<String> {
    let rest = path.strip_prefix(&format!("/{IMPORT_UPLOAD_PATH_SEGMENT}/"))?;
    let (account, object) = rest.split_once('/')?;
    if account != ::engine::emulator_account_id() {
        return None;
    }
    let import_id = object.strip_suffix(IMPORT_UPLOAD_PATH_SUFFIX)?;
    let modelled_id =
        import_id.len() == 10 && import_id.bytes().all(|byte| byte.is_ascii_alphanumeric());
    modelled_id.then(|| import_id.to_string())
}

/// Whether `path` addresses an import upload at all — the published segment it opens with.
///
/// The SEGMENT is what makes a request the upload route's: a URL this service announced is
/// addressed to its own endpoint, which every modelled operation is addressed to as well.
/// The id is no part of that reading, so an address naming an upload this store does not
/// hold is answered by the route as the upload it does not hold, rather than by the router
/// as a request naming no operation.
#[must_use]
pub fn addresses_import_upload(path: &str) -> bool {
    path.trim_start_matches('/')
        .split('/')
        .next()
        .is_some_and(|segment| segment == IMPORT_UPLOAD_PATH_SEGMENT)
}

/// The address `CreateUploadUrl` hands out for one issued `importId`, pre-signed against
/// the base URL this emulator is reached on, or `None` for a request that cannot be signed.
///
/// Signed through the framework's own URL signer, exactly as the archive of an export is
/// announced ([`export_archive_url`]): the signature names the `PUT` and the path it was
/// minted for and the instant it stops verifying, and the host is the host the caller
/// reached this service on rather than one only AWS serves. The emulator verifies that
/// signature before the upload route runs, so the write is admitted by a credential this
/// emulator issued rather than by possession of the path.
#[must_use]
pub fn import_upload_url(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    import_id: &str,
) -> Option<String> {
    let path = import_upload_path(import_id);
    let request = smithy_server_runtime::SignedUrlRequest::new(
        smithy_server_runtime::http::Method::PUT,
        ctx.identity().signing_name(),
        &path,
    );
    match ctx.url_signer().sign(request, IMPORT_UPLOAD_URL_EXPIRY) {
        Ok(signed) => Some(signed.as_str().to_string()),
        Err(error) => {
            ::tracing::warn!(%error, "an import upload URL could not be signed");
            None
        }
    }
}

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
/// is, keyed by its path in the archive's tree.
///
/// Only the files this service READS are kept — the bot, locale, intent, slot and slot type
/// definitions the tree lays out — so an archive carrying anything else costs the bounds
/// above and nothing more.
#[derive(Debug, Clone, Default)]
pub struct ImportArchive {
    files: BTreeMap<String, Value>,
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
            if !is_definition_file(&name) {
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
            let Ok(parsed) = ::serde_json::from_str::<Value>(&document) else {
                continue;
            };
            if parsed.is_object() {
                files.insert(name, parsed);
            }
        }
        if files.is_empty() {
            return Err(ImportArchiveRefused::NoDefinition);
        }
        Ok(Self { files })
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
