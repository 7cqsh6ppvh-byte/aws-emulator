// SPDX-License-Identifier: CC0-1.0

//! Where the CONTENT of an upload is stored, and how an upload's reported status is read
//! back off it.
//!
//! # The locator is an Amazon S3 address
//!
//! `Upload$url` is documented as "the presigned Amazon S3 URL that was used to store a file
//! using a PUT request" (`smithy_query(query="doc",shape="Upload",member="url")`), and that
//! is what this module publishes: a SigV4 query-signed `PUT` of one object in the bucket
//! this service keeps one Region's upload content in ([`upload_content_bucket`]), served by
//! the Amazon S3 this emulator holds. So the locator is followed exactly as a presigned
//! Amazon S3 URL is — no credential of the caller's own, no header the URL did not bind, any
//! body — and the store that answers it is the component that OWNS objects, which is what
//! makes the content a later read serves real rather than reported.
//!
//! [`crate::ops::create_upload`] stands the bucket up for the locator it publishes and signs
//! the address; nothing else in this service writes an upload's content.
//!
//! # The status is derived from the object
//!
//! An upload's `status`, `message` and `metadata` are not stored on the upload's record:
//! they are READ, per call, off the object the locator names ([`stored_upload_content`]) and
//! the clock ([`reported_processing`]):
//!
//! * no object at the address — nothing has been stored yet, so the upload is INITIALIZED,
//!   the status `CreateUpload` registers it under;
//! * an object stored less than [`UPLOAD_PROCESSING_SPAN`] ago — the content is being
//!   read, so the upload is PROCESSING;
//! * an object stored longer ago than that — its content is read as the package format the
//!   upload's TYPE names, and the outcome of that read is the upload's terminal status.
//!
//! Deriving it is what keeps a report a report: no operation writes a status because
//! something was read, a second read of an unchanged object answers identically, and
//! content stored a second time is processed again because the object it is read from is
//! the one the store now holds.
//!
//! What is READ is bounded: an object past [`MAX_CONTENT_BYTES`] is not buffered at all (its
//! size is asked for first), only [`MAX_ARCHIVE_ENTRIES`] of an archive's entries are
//! visited, and only [`MAX_ENTRY_PREFIX_BYTES`] of the one entry a format requires are
//! inflated — so a large or hostile upload costs those bounds and nothing more.

use ::std::time::{Duration, SystemTime};

use super::{
    ProcessingOutcome, UploadContentFormat, UPLOAD_PROCESSING_SPAN, UPLOAD_RESOURCE_TYPE,
    UPLOAD_STATUS_FAILED, UPLOAD_STATUS_INITIALIZED, UPLOAD_STATUS_PROCESSING,
    UPLOAD_STATUS_SUCCEEDED,
};

/// The signing name of the store that serves a published upload locator: Amazon S3's, which
/// is the service the member documents the URL as belonging to. Signing the address for that
/// store is what makes it a presigned Amazon S3 URL rather than an address of this service.
const OBJECT_STORE_SIGNING_NAME: &str = "s3";

/// How long the published locator stays usable.
///
/// Neither the model nor AWS documents how long a Device Farm upload URL is valid, so this
/// span is the emulator's OWN: long enough for a caller to store the content of the upload
/// it has just registered, and short enough that the URL is plainly a temporary grant rather
/// than a standing one.
pub const UPLOAD_URL_VALIDITY: Duration = Duration::from_secs(60 * 60);

/// How many bytes of one upload's content a judgement of it reads.
///
/// The emulator's OWN bound, not a claim about any published limit: it is what keeps the
/// work of reading one archive's directory proportional to something fixed. The SIZE of the
/// object is asked for before any of it is fetched, so an object past the bound costs this
/// service no memory at all.
const MAX_CONTENT_BYTES: u64 = 64 * 1024 * 1024;

/// How many entries of one archive are visited while looking for the files the package
/// format requires: enough for a real app package's manifest to be found, bounded so a
/// hostile archive's entry count is not this process's problem.
const MAX_ARCHIVE_ENTRIES: usize = 4096;

/// How many bytes of a found entry are read: enough to judge the form of the file's header,
/// and bounded so an entry that claims to be huge costs no more than that.
const MAX_ENTRY_PREFIX_BYTES: u64 = 64;

/// The key prefix every object this service stores an upload's content under carries, so the
/// bucket's namespace says what its objects are.
const UPLOAD_CONTENT_KEY_PREFIX: &str = "uploads";

/// The bucket this service keeps one Region's upload content in.
///
/// Per-account and per-Region, because an upload is a regional resource of one account: the
/// content of an upload minted in one Region is not an object of another's. The name
/// satisfies Amazon S3's own bucket naming
/// (`::service_common::s3_bucket_name::is_well_formed`) for every Region name, which is what
/// the store requires of a bucket it is asked to hold.
#[must_use]
pub fn upload_content_bucket(region: &str) -> String {
    format!(
        "devicefarm-uploads-{account}-{region}",
        account = ::engine::emulator_account_id(),
    )
}

/// The key the content of the upload `arn` names is held under, or `None` for an ARN that
/// names no upload of this service.
///
/// ONE place states the form, so the address [`upload_content_url`] signs and the object
/// [`stored_upload_content`] reads cannot disagree about it. The key carries the upload's own
/// resource id (`<project-id>/<upload-id>`), which no two uploads the store holds share
/// ([`super::ComAmazonawsDevicefarmDevicefarm20150623State::mint_upload_arn`]), so one
/// upload's content is never the object another upload's read serves.
#[must_use]
pub fn upload_content_key(arn: &str) -> Option<String> {
    let resource_id = super::devicefarm_resource_id(arn, UPLOAD_RESOURCE_TYPE)?;
    Some(format!("{UPLOAD_CONTENT_KEY_PREFIX}/{resource_id}"))
}

/// The Region the content of the upload `arn` lives in: the one the upload's own ARN names.
///
/// Read off the ARN rather than off the request, so every call reaches the one bucket the
/// upload's content was stored in, whatever Region a later request happens to be signed for.
fn upload_region(arn: &str) -> Option<&str> {
    ::service_common::arn::region_of(arn, "devicefarm")
}

/// Where the content of the upload `arn` is stored, as the modelled `url` member reports it:
/// a SigV4 query-signed `PUT` of that upload's object, signed through the emulator's own
/// signer for the store that serves it.
///
/// Signing it through the framework's signer is what makes the published address both
/// presigned and one this emulator ANSWERS: the signature covers the `PUT`, the object's
/// address and the host this emulator is reachable at, so a caller follows the URL with no
/// credential of its own, a caller that was never handed it cannot write the object, and the
/// emulator's own front door verifies the signature before the store takes the content. A
/// presigned Amazon S3 write binds no header, so the request verifies whatever body and
/// whatever media type the caller sends with it.
///
/// `None` for an ARN that names no upload, and for an address that cannot be signed at all —
/// which the optional member then reports as the absent URL it is rather than as a locator
/// that leads nowhere.
#[must_use]
pub fn upload_content_url(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    arn: &str,
) -> Option<String> {
    let region = upload_region(arn)?;
    let path = format!(
        "/{bucket}/{key}",
        bucket = upload_content_bucket(region),
        key = upload_content_key(arn)?,
    );
    let signed = ::smithy_server_runtime::SignedUrlRequest::new(
        ::http::Method::PUT,
        OBJECT_STORE_SIGNING_NAME,
        &path,
    )
    .region(region);
    match ctx.url_signer().sign(signed, UPLOAD_URL_VALIDITY) {
        Ok(url) => Some(url.as_str().to_string()),
        Err(error) => {
            ::tracing::warn!(%error, "the upload content locator could not be signed");
            None
        }
    }
}

/// What Amazon S3 answers a `CreateBucket` for a name the one bucket namespace already
/// holds, which is this service's own bucket already being there.
const BUCKET_EXISTS_STATUS: u16 = 409;

/// The Region whose buckets are created with no location constraint, which is the one Amazon
/// S3 takes as the absence of one.
const UNCONSTRAINED_BUCKET_REGION: &str = "us-east-1";

/// Stand up the bucket a published locator names, so the write that locator admits has a
/// bucket to land in.
///
/// Called by `CreateUpload`, the one operation that publishes such a locator — the bucket is
/// stood up for an address that was handed out, never by a read. Idempotent in effect: a
/// name the one bucket namespace already holds answers [`BUCKET_EXISTS_STATUS`], which is
/// this bucket already being there. The object store answering nothing says nothing about
/// this service's own record, so a failure is logged and the call still answers; what a
/// client then finds at the address is the store's own answer.
///
/// Call it with NO state guard held — it awaits.
pub async fn open_upload_content_store(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
) {
    let bucket = upload_content_bucket(region);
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
                "the bucket this service keeps upload content in was not created"
            );
        }
    }
}

/// Release the content stored for the upload `arn`, which `DeleteUpload` does after the
/// record leaves the store: an upload that is gone holds nothing, so the object it was
/// reading its status off goes with it.
///
/// A failure is logged rather than reported: the upload has already been released, and what
/// the object store holds is the object store's own answer.
///
/// Call it with NO state guard held — it awaits.
pub async fn release_upload_content(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    arn: &str,
) {
    let (Some(region), Some(key)) = (upload_region(arn), upload_content_key(arn)) else {
        return;
    };
    let bucket = upload_content_bucket(region);
    let client = ::service_common::s3_client::s3_client(ctx.callback(), region);
    if let Err(error) = client
        .delete_object()
        .bucket(&bucket)
        .key(&key)
        .send()
        .await
    {
        ::tracing::debug!(
            bucket = %bucket,
            detail = %::aws_smithy_types::error::display::DisplayErrorContext(&error),
            "the content of a released upload was not deleted"
        );
    }
}

/// What the object store holds for one upload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoredContent {
    /// The store served the object: these are its bytes, and this is when it was stored.
    Stored {
        content: Vec<u8>,
        stored_at: SystemTime,
    },
    /// The store answered that it holds nothing at the upload's address — nothing has been
    /// stored for this upload yet.
    Absent,
    /// Nothing is known about the object: no object store answered the read, the read was
    /// refused, or the object carries more than one judgement of it reads.
    Unknown,
}

/// The content stored for the upload `arn`, read back through this emulator's own Amazon S3
/// over the in-process callback (`::service_common::s3_client`, which opens no socket and
/// reaches nothing outside this process) — so the bytes a judgement reads are the bytes a
/// client wrote to the published locator.
///
/// The object's SIZE is asked for first and the body is fetched only for an object within
/// [`MAX_CONTENT_BYTES`], so no request can make this read buffer more than that bound.
///
/// Call it with NO state guard held — it awaits.
pub async fn stored_upload_content(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    arn: &str,
) -> StoredContent {
    let (Some(region), Some(key)) = (upload_region(arn), upload_content_key(arn)) else {
        return StoredContent::Unknown;
    };
    let bucket = upload_content_bucket(region);
    let client = ::service_common::s3_client::s3_client(ctx.callback(), region);
    let described = match client
        .head_object()
        .bucket(&bucket)
        .key(&key)
        .send()
        .await
    {
        Ok(described) => described,
        Err(error) => return absent_or_unknown(&error),
    };
    let Some(stored_at) = described
        .last_modified
        .and_then(|at| SystemTime::try_from(at).ok())
    else {
        return StoredContent::Unknown;
    };
    let length = u64::try_from(described.content_length.unwrap_or_default()).unwrap_or(u64::MAX);
    if length > MAX_CONTENT_BYTES {
        ::tracing::debug!(
            bytes = length,
            "an upload's content is larger than one judgement of it reads"
        );
        return StoredContent::Unknown;
    }
    // An object of no bytes is content that was stored: it is judged as the empty content it
    // is, and never fetched, because a ranged read of it has no first byte to serve.
    if length == 0 {
        return StoredContent::Stored {
            content: Vec::new(),
            stored_at,
        };
    }
    let served = match client
        .get_object()
        .bucket(&bucket)
        .key(&key)
        // Ranged to the bound as well, so the body cannot exceed what the size just
        // admitted even if the object were replaced between the two reads.
        .range(format!("bytes=0-{}", MAX_CONTENT_BYTES - 1))
        .send()
        .await
    {
        Ok(served) => served,
        Err(error) => return absent_or_unknown(&error),
    };
    match served.body.collect().await {
        Ok(body) => StoredContent::Stored {
            content: body.into_bytes().to_vec(),
            stored_at,
        },
        Err(error) => {
            ::tracing::warn!(
                %error,
                "an upload's content did not arrive in full from the emulator's Amazon S3"
            );
            StoredContent::Unknown
        }
    }
}

/// What the object store's refusal establishes about the upload's content: the store saying
/// it holds nothing at that address is an upload nothing has been stored for, and every
/// other answer leaves the content unknown.
///
/// Which answer is which is the workspace's one reading of an object store's refusal
/// (`::service_common::s3_object_read::answered_refusal`), so this service and every other
/// agree about what the store's answer MEANT.
fn absent_or_unknown<E>(error: &E) -> StoredContent
where
    E: ::aws_smithy_types::error::metadata::ProvideErrorMetadata + ::std::fmt::Debug,
{
    match ::service_common::s3_object_read::answered_refusal(error) {
        ::service_common::s3_object_read::ObjectRead::Absent => StoredContent::Absent,
        _ => StoredContent::Unknown,
    }
}

/// What an upload REPORTS about the content stored for it: the three members whose values
/// are the processing's rather than the registration's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportedProcessing {
    /// One of the modelled `UploadStatus` values ([`UPLOAD_STATUS_INITIALIZED`] and the
    /// three below it).
    pub status: &'static str,
    /// "A message about the upload's result" (`Upload$message`).
    pub message: Option<String>,
    /// "The upload's metadata" (`Upload$metadata`).
    pub metadata: Option<String>,
}

impl ReportedProcessing {
    /// What an upload no content has been stored for reports: the status `CreateUpload`
    /// registers it under, and nothing to say about a read that has not happened.
    #[must_use]
    pub fn initialized() -> Self {
        Self {
            status: UPLOAD_STATUS_INITIALIZED,
            message: None,
            metadata: None,
        }
    }
}

/// What the upload of `upload_type` reports at `now`, given the content stored for it.
///
/// The status is the CLOCK's: an object stored less than [`UPLOAD_PROCESSING_SPAN`] before
/// `now` is still being read, and one stored longer ago than that has been read, so the
/// terminal status was owed at the same instant whether or not anybody asked for it.
#[must_use]
pub fn reported_processing(
    upload_type: &str,
    stored: &StoredContent,
    now: SystemTime,
) -> ReportedProcessing {
    let StoredContent::Stored { content, stored_at } = stored else {
        return ReportedProcessing::initialized();
    };
    let due = stored_at
        .checked_add(UPLOAD_PROCESSING_SPAN)
        .unwrap_or(*stored_at);
    if now < due {
        return ReportedProcessing {
            status: UPLOAD_STATUS_PROCESSING,
            message: None,
            metadata: None,
        };
    }
    let outcome = processing_outcome(upload_type, content);
    ReportedProcessing {
        status: outcome.status,
        message: outcome.message,
        metadata: outcome.metadata,
    }
}

/// What an upload whose content is not the package its type names reports: the step of the
/// processing that could not read it, the sentence on `Upload$message`, and the JSON
/// document on `Upload$metadata` a caller reads the failure out of.
///
/// Device Farm reports the failure of a processing step as an `errorCode` on the metadata
/// document, named for the upload's type and the step: the unpacking of the archive is
/// `<TYPE>_UNZIP_FAILED`, and the steps that read inside it carry their own tool's name
/// (an Android package's badging is read with `aapt debug badging`, so a package whose
/// badging cannot be read is `ANDROID_APP_AAPT_DEBUG_BADGING_FAILED`). The model fixes no
/// text for either member ("a message about the upload's result", "the upload's
/// metadata"), so the sentence states what the step required of the content.
fn failed(error_code: String, required: &str) -> ProcessingOutcome {
    let message = format!("We could not parse your file. Please make sure that it is {required}.");
    ProcessingOutcome {
        status: UPLOAD_STATUS_FAILED,
        metadata: Some(
            ::serde_json::json!({ "errorCode": error_code, "errorMessage": message }).to_string(),
        ),
        message: Some(message),
    }
}

/// The `errorCode` of an upload of `upload_type` whose content could not be unpacked as an
/// archive at all.
fn unzip_failed(upload_type: &str) -> String {
    format!("{upload_type}_UNZIP_FAILED")
}

/// The `errorCode` of an Android application package whose badging — the manifest `aapt
/// debug badging` reads — could not be read.
const ANDROID_BADGING_FAILED: &str = "ANDROID_APP_AAPT_DEBUG_BADGING_FAILED";

/// The `errorCode` of an iOS application archive that carries no app bundle property list
/// to read.
const IOS_PLIST_NOT_FOUND: &str = "IOS_APP_PLIST_FILE_NOT_FOUND";

/// How the content `read` stored against an upload of `upload_type` was read.
///
/// The judgement is a real read of the content: the zip container is opened by the `zip`
/// crate, the entry the format requires is looked for in it, and for an Android package the
/// manifest's own bytes are read. Content the service does not read
/// ([`UploadContentFormat::Opaque`]) succeeds whatever it carries, which is what lets an
/// `EXTERNAL_DATA` upload hold arbitrary data.
fn processing_outcome(upload_type: &str, read: &[u8]) -> ProcessingOutcome {
    let succeeded = ProcessingOutcome {
        status: UPLOAD_STATUS_SUCCEEDED,
        // "A message about the upload's result": an upload that processed cleanly has
        // nothing to report about it.
        message: None,
        // "Information that is parsed from the manifest": this judgement reads the content
        // far enough to tell the format it is in, and parses no manifest out of it, so a
        // clean upload reports no document rather than a synthesised one.
        metadata: None,
    };
    match super::upload_content_format(upload_type) {
        UploadContentFormat::AndroidApp => match read_entry(read, is_android_manifest_entry) {
            // An APK's manifest is Android's own BINARY XML, not text: a zip that merely
            // carries a file of that name is not an application package, so the manifest
            // itself is read rather than just found.
            ArchiveEntry::Found(manifest) if is_android_binary_xml(&manifest) => succeeded,
            ArchiveEntry::NotAnArchive => failed(
                unzip_failed(upload_type),
                "a valid Android application package (APK)",
            ),
            ArchiveEntry::Found(_) | ArchiveEntry::Absent => failed(
                ANDROID_BADGING_FAILED.to_string(),
                "a valid Android application package (APK) carrying an AndroidManifest.xml",
            ),
        },
        UploadContentFormat::IosApp => match read_entry(read, is_ios_app_bundle_entry) {
            ArchiveEntry::Found(_) => succeeded,
            ArchiveEntry::NotAnArchive => failed(
                unzip_failed(upload_type),
                "a valid iOS application archive (IPA)",
            ),
            ArchiveEntry::Absent => failed(
                IOS_PLIST_NOT_FOUND.to_string(),
                "a valid iOS application archive (IPA) carrying a Payload/*.app bundle with \
                 an Info.plist",
            ),
        },
        UploadContentFormat::ZipArchive if is_zip_archive(read) => succeeded,
        UploadContentFormat::ZipArchive => {
            failed(unzip_failed(upload_type), "a valid .zip archive")
        }
        UploadContentFormat::Opaque => succeeded,
    }
}

/// Whether `bytes` is a zip container at all — the only thing a test package's content
/// has to be, since what it carries is the caller's test code rather than a fixed layout.
///
/// Opening the container is the `zip` crate's job; nothing inside it is read.
fn is_zip_archive(bytes: &[u8]) -> bool {
    ::zip::ZipArchive::new(::std::io::Cursor::new(bytes)).is_ok()
}

/// The manifest every Android application package carries at its root.
const ANDROID_MANIFEST: &str = "AndroidManifest.xml";

/// The file every iOS app bundle carries its properties in.
const IOS_APP_INFO_PLIST: &str = "Info.plist";

/// Whether an archive entry is the manifest of an Android application package.
fn is_android_manifest_entry(name: &str) -> bool {
    name == ANDROID_MANIFEST
}

/// Whether an archive entry is the properties file of the app bundle an iOS application
/// archive carries: `Payload/<name>.app/Info.plist`.
fn is_ios_app_bundle_entry(name: &str) -> bool {
    let Some(rest) = name.strip_prefix("Payload/") else {
        return false;
    };
    let mut segments = rest.split('/');
    matches!(
        (segments.next(), segments.next(), segments.next()),
        (Some(bundle), Some(IOS_APP_INFO_PLIST), None) if bundle.ends_with(".app")
    )
}

/// Whether `manifest` is a file in Android's binary-XML form, which is how an application
/// package carries its manifest.
///
/// The form is the platform's resource-chunk framing: a little-endian 16-bit chunk type of
/// `0x0003` (an XML document), a 16-bit header size of 8, and a 32-bit size of the whole
/// file that covers at least that header. A manifest in any other form — plain text XML, or
/// anything else a zip entry of that name may hold — is not an application package's
/// manifest.
fn is_android_binary_xml(manifest: &[u8]) -> bool {
    /// The resource-chunk type of an XML document.
    const XML_CHUNK_TYPE: u16 = 0x0003;
    /// The size the chunk header of an XML document declares.
    const XML_HEADER_SIZE: u16 = 8;
    let Some(header) = manifest.get(..8) else {
        return false;
    };
    let word = |at: usize| u16::from_le_bytes([header[at], header[at + 1]]);
    let size = u32::from_le_bytes([header[4], header[5], header[6], header[7]]);
    word(0) == XML_CHUNK_TYPE && word(2) == XML_HEADER_SIZE && size >= u32::from(XML_HEADER_SIZE)
}

/// What reading a zip container for one entry found.
#[derive(Debug, Clone, PartialEq, Eq)]
enum ArchiveEntry {
    /// The content is not a zip container at all.
    NotAnArchive,
    /// A readable zip container that carries no entry the predicate accepts.
    Absent,
    /// The first [`MAX_ENTRY_PREFIX_BYTES`] of the entry that was found.
    Found(Vec<u8>),
}

/// Read the zip container `bytes` for the first entry `wanted` accepts.
///
/// Reading the container is the `zip` crate's job; what this function owns is the bounds on
/// how many entries one upload's judgement visits and how much of the entry it reads.
fn read_entry(bytes: &[u8], wanted: impl Fn(&str) -> bool) -> ArchiveEntry {
    let Ok(mut archive) = ::zip::ZipArchive::new(::std::io::Cursor::new(bytes)) else {
        return ArchiveEntry::NotAnArchive;
    };
    let visiting = archive.len().min(MAX_ARCHIVE_ENTRIES);
    for index in 0..visiting {
        let Ok(entry) = archive.by_index(index) else {
            continue;
        };
        // zip reports an entry's name as a `Result`, because a name that is not valid
        // UTF-8 cannot be reported as a file path at all.
        let Ok(name) = entry.name() else {
            continue;
        };
        if !wanted(&name) {
            continue;
        }
        let mut prefix: Vec<u8> = Vec::new();
        if ::std::io::Read::read_to_end(
            &mut ::std::io::Read::take(entry, MAX_ENTRY_PREFIX_BYTES),
            &mut prefix,
        )
        .is_err()
        {
            // An entry whose bytes cannot be inflated is not a file of the package
            // either: keep looking, and report the container as carrying none.
            continue;
        }
        return ArchiveEntry::Found(prefix);
    }
    ArchiveEntry::Absent
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An APK's manifest is told from a file that merely carries its name: only Android's
    /// binary-XML framing is a manifest, and a text document of the same name is not.
    #[test]
    fn only_android_binary_xml_is_a_manifest() {
        // (case, manifest bytes, is binary XML)
        let cases: Vec<(&str, Vec<u8>, bool)> = vec![
            (
                "the binary-XML framing an APK's manifest carries",
                vec![0x03, 0x00, 0x08, 0x00, 0x40, 0x00, 0x00, 0x00],
                true,
            ),
            (
                "a text XML document of the same name",
                b"<?xml version=\"1.0\"?><manifest/>".to_vec(),
                false,
            ),
            ("an empty manifest entry", Vec::new(), false),
            (
                "a header shorter than the framing",
                vec![0x03, 0x00, 0x08, 0x00],
                false,
            ),
            (
                "the framing of another resource chunk type",
                vec![0x02, 0x00, 0x0c, 0x00, 0x40, 0x00, 0x00, 0x00],
                false,
            ),
            (
                "the XML chunk type with a size smaller than its own header",
                vec![0x03, 0x00, 0x08, 0x00, 0x04, 0x00, 0x00, 0x00],
                false,
            ),
        ];
        for (case, manifest, expected) in cases {
            assert_eq!(
                is_android_binary_xml(&manifest),
                expected,
                "case {case:?}: expected is_android_binary_xml {expected}, got {}",
                is_android_binary_xml(&manifest)
            );
        }
    }

    /// Which format each `UploadType` names, and the file-name extensions that type may
    /// carry, over one type of every kind the enum carries
    /// (`smithy_query(query="shape",shape="UploadType")`).
    #[test]
    fn each_upload_type_names_the_format_its_content_is_read_as() {
        // (case, upload type, expected format, expected allowed file-name extensions)
        let cases: [(&str, &str, UploadContentFormat, Option<&[&str]>); 7] = [
            (
                "an Android app",
                "ANDROID_APP",
                UploadContentFormat::AndroidApp,
                Some(&[".apk"]),
            ),
            (
                "an iOS app",
                "IOS_APP",
                UploadContentFormat::IosApp,
                Some(&[".ipa"]),
            ),
            (
                "an Appium test package",
                "APPIUM_PYTHON_TEST_PACKAGE",
                UploadContentFormat::ZipArchive,
                None,
            ),
            (
                "an instrumentation test package",
                "INSTRUMENTATION_TEST_PACKAGE",
                UploadContentFormat::ZipArchive,
                None,
            ),
            (
                "a test spec",
                "APPIUM_PYTHON_TEST_SPEC",
                UploadContentFormat::Opaque,
                Some(&[".yaml", ".yml"]),
            ),
            (
                "external data",
                "EXTERNAL_DATA",
                UploadContentFormat::Opaque,
                None,
            ),
            ("a web app", "WEB_APP", UploadContentFormat::Opaque, None),
        ];
        for (case, upload_type, expected, extensions) in cases {
            assert_eq!(
                crate::state::upload_content_format(upload_type),
                expected,
                "case {case:?}: expected {expected:?}, got {:?}",
                crate::state::upload_content_format(upload_type)
            );
            let allowed = crate::state::upload_name_rule(upload_type)
                .map(|(extensions, _sentence)| extensions);
            assert_eq!(
                allowed, extensions,
                "case {case:?}: expected the allowed extensions {extensions:?}, got {allowed:?}"
            );
        }
    }

    /// RULE: the status an upload reports is the CLOCK's reading of the object stored for
    /// it — nothing stored is INITIALIZED, an object stored within the processing span is
    /// PROCESSING, and one stored longer ago carries the outcome of reading its bytes as the
    /// format the upload's type names.
    #[test]
    fn the_reported_status_is_read_off_the_stored_object_and_the_clock() {
        let stored_at = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let settled = stored_at + UPLOAD_PROCESSING_SPAN;
        let data = StoredContent::Stored {
            content: b"any bytes at all".to_vec(),
            stored_at,
        };

        // (case, upload type, stored content, the instant of the read, expected status)
        let rows: Vec<(&str, &str, StoredContent, SystemTime, &str)> = vec![
            (
                "nothing stored yet",
                "EXTERNAL_DATA",
                StoredContent::Absent,
                settled,
                UPLOAD_STATUS_INITIALIZED,
            ),
            (
                "an object nothing could be read about",
                "EXTERNAL_DATA",
                StoredContent::Unknown,
                settled,
                UPLOAD_STATUS_INITIALIZED,
            ),
            (
                "content stored this instant",
                "EXTERNAL_DATA",
                data.clone(),
                stored_at,
                UPLOAD_STATUS_PROCESSING,
            ),
            (
                "content stored a moment before the span is up",
                "EXTERNAL_DATA",
                data.clone(),
                settled - Duration::from_millis(1),
                UPLOAD_STATUS_PROCESSING,
            ),
            (
                "arbitrary bytes, once the span is up",
                "EXTERNAL_DATA",
                data.clone(),
                settled,
                UPLOAD_STATUS_SUCCEEDED,
            ),
            (
                "bytes that are no archive, as an Android app",
                "ANDROID_APP",
                data.clone(),
                settled,
                UPLOAD_STATUS_FAILED,
            ),
            (
                "an empty object, as external data",
                "EXTERNAL_DATA",
                StoredContent::Stored {
                    content: Vec::new(),
                    stored_at,
                },
                settled,
                UPLOAD_STATUS_SUCCEEDED,
            ),
        ];

        for (case, upload_type, stored, now, expected) in rows {
            let reported = reported_processing(upload_type, &stored, now);
            assert_eq!(
                reported.status, expected,
                "case {case:?}: expected status {expected}, got {reported:?}"
            );
            let settled_status = reported.status == UPLOAD_STATUS_FAILED;
            assert_eq!(
                reported.metadata.is_some(),
                settled_status,
                "case {case:?}: only a failed read reports a metadata document, got {reported:?}"
            );
        }
    }

    /// The address a locator names is the upload's own object, in the bucket of the Region
    /// the upload's ARN names — one key per upload, under this service's own prefix.
    #[test]
    fn the_content_address_is_the_uploads_own_object() {
        let account = ::engine::emulator_account_id();
        // (case, upload ARN, expected bucket, expected key)
        let rows: Vec<(&str, String, Option<String>, Option<String>)> = vec![
            (
                "an upload of us-west-2",
                format!("arn:aws:devicefarm:us-west-2:{account}:upload:p-1/u-1"),
                Some(format!("devicefarm-uploads-{account}-us-west-2")),
                Some("uploads/p-1/u-1".to_string()),
            ),
            (
                "an upload of another Region",
                format!("arn:aws:devicefarm:eu-central-1:{account}:upload:p-2/u-2"),
                Some(format!("devicefarm-uploads-{account}-eu-central-1")),
                Some("uploads/p-2/u-2".to_string()),
            ),
            (
                "an ARN of another resource type",
                format!("arn:aws:devicefarm:us-west-2:{account}:project:p-3"),
                None,
                None,
            ),
            (
                "an ARN of another service",
                format!("arn:aws:s3:us-west-2:{account}:upload:p-4/u-4"),
                None,
                None,
            ),
        ];
        for (case, arn, bucket, key) in rows {
            let region = upload_region(&arn).map(str::to_string);
            let addressed = region.as_deref().map(upload_content_bucket);
            // A bucket is only addressed for an ARN that names an upload at all, which is
            // what the key answers.
            let addressed = upload_content_key(&arn).and(addressed);
            assert_eq!(
                addressed, bucket,
                "case {case:?}: expected the bucket {bucket:?}, got {addressed:?}"
            );
            let addressed_key = upload_content_key(&arn);
            assert_eq!(
                addressed_key, key,
                "case {case:?}: expected the key {key:?}, got {addressed_key:?}"
            );
            if let Some(bucket) = &bucket {
                assert!(
                    ::service_common::s3_bucket_name::is_well_formed(bucket),
                    "case {case:?}: the bucket {bucket:?} must satisfy Amazon S3's bucket \
                     naming, or the store holds no bucket under it"
                );
            }
        }
    }
}
