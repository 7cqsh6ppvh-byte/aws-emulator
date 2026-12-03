// SPDX-License-Identifier: CC0-1.0

//! The CSV file of a user import job: the OBJECT STORE address the job publishes
//! for it, and the file an import reads back out of that address.
//!
//! `UserImportJobType.PreSignedUrl` is "the pre-signed URL target for uploading
//! the CSV file", and the output member that carries it is documented as "the
//! Amazon S3 pre-signed URL for CSV upload"
//! (`CreateUserImportJobResponse.UserImportJob` in this service's model). A
//! pre-signed Amazon S3 write URL is an address of the OBJECT STORE whose query
//! IS the credential of the write it admits: a client presents no credential of
//! its OWN, it presents that one, and the store answers 200 and holds the object
//! only once the emulator has VERIFIED it. So the address this service signs is
//! the object's own path in the Amazon S3 this emulator serves
//! ([`user_import_csv_bucket`] / [`user_import_csv_key`]), signed for that
//! store's signing name ([`OBJECT_STORE_SIGNING_NAME`]), and the file a start
//! imports is the object a client wrote there ([`uploaded_user_import_csv`]). ONE
//! place states the address, so the URL a create hands out and the object a start
//! reads cannot disagree about which upload is named.
//!
//! WHAT VERIFIES THE WRITE. The address is query-signed through the framework's
//! own signer ([`::smithy_server_runtime::UrlSigner`]), never by hand, so it
//! carries the SigV4 presigning parameters and the emulator's front door checks
//! that signature — and the expiry, the method, the object path, the host and
//! every header the signature binds — before any operation of the object store
//! runs. A `PUT` presenting no signature, one altered in flight, one whose window
//! has closed, one minted for another job's object, or one omitting
//! [`CSV_UPLOAD_ENCRYPTION_HEADER`] therefore stores nothing; this service checks
//! no signature itself, because the emulator verifies every request signature at
//! its front door and a service that re-checked one could only disagree with it.
//!
//! The signature BINDS the server-side encryption header the import bucket's
//! writes carry ([`CSV_UPLOAD_ENCRYPTION_HEADER`]): the bucket holds the file
//! under an Amazon Web Services KMS key, so the upload AWS documents for this
//! procedure is a `PUT` carrying exactly that header (Amazon Cognito Developer
//! Guide, "Importing users into user pools from a CSV file").

use super::*;

/// The signing name of the object store a published upload address names, which
/// is the service a client following that address reaches: the file is written
/// there, so the signed address names the very service that holds it.
///
/// It is also what makes the published URL FOLLOWABLE the way AWS's own is: a
/// pre-signed Amazon S3 URL is honoured on a plain request carrying nothing but
/// the query the URL already has and the headers its signature names, which is
/// how the store's own pre-signed writes are authenticated.
pub const OBJECT_STORE_SIGNING_NAME: &str = "s3";

/// The header a client sends with the CSV upload, bound into the signature of the
/// address this service publishes: the import bucket's objects are encrypted with
/// an Amazon Web Services KMS key, which is the server-side encryption Amazon S3
/// names `aws:kms` (`ServerSideEncryption` in the Amazon S3 model).
pub const CSV_UPLOAD_ENCRYPTION_HEADER: (&str, &str) =
    ("x-amz-server-side-encryption", "aws:kms");

/// How long the upload address of a user import job's CSV file stays signed.
///
/// The file is uploaded so that the job can import it, and a job that is not
/// started "within 24-48 hours" holds nothing to import any more
/// ([`JOB_EXPIRY_SPAN`], whose documented sentence this reads), so the address a
/// create hands out verifies for exactly as long as the job it belongs to can
/// still be started.
pub const USER_IMPORT_CSV_UPLOAD_URL_EXPIRY: Duration = JOB_EXPIRY_SPAN;

/// The suffix the object key of an uploaded file ends in — the comma-separated
/// values file it addresses.
const USER_IMPORT_CSV_KEY_SUFFIX: &str = ".csv";

/// The bucket this service keeps one Region's uploaded user-import files in.
///
/// Per-account and per-Region, because an import job is a regional resource of
/// one account: a file uploaded for a job of one Region is not an object of
/// another's. The Region is reduced to the form a Region name has
/// ([`shaped_region`]) HERE rather than only at the callers, so the name this
/// returns satisfies Amazon S3's own bucket naming
/// (`::service_common::s3_bucket_name::is_well_formed`) for every string it is
/// handed — which is what the read of an object checks the address against before
/// anything is asked of the store.
#[must_use]
pub fn user_import_csv_bucket(region: &str) -> String {
    format!(
        "cognito-idp-user-import-{account}-{region}",
        account = ::engine::emulator_account_id(),
        region = shaped_region(region),
    )
}

/// The key the file of `job_id` of `user_pool_id` is held under, or `None` for an
/// id that names no object of this service ([`is_key_segment`]).
///
/// ONE place states the form, so the address [`user_import_csv_upload_url`] signs
/// and the object [`uploaded_user_import_csv`] reads cannot disagree about it. It
/// names the pool as well as the job, and each id has to be a single SEGMENT — no
/// separator, no dot segment, nothing but the characters this service's own ids
/// carry — so one pool's upload is never the object another pool's job would
/// import, whatever an id a request carried looks like.
#[must_use]
pub fn user_import_csv_key(user_pool_id: &str, job_id: &str) -> Option<String> {
    (is_key_segment(user_pool_id) && is_key_segment(job_id))
        .then(|| format!("{user_pool_id}/{job_id}{USER_IMPORT_CSV_KEY_SUFFIX}"))
}

/// Whether `candidate` is one key segment of this service's own making: a
/// `UserPoolId` (`^[\w-]+_[0-9a-zA-Z]+$`, len 1..55) and a `JobId`
/// (`^import-[0-9a-zA-Z-]+$`, len 1..55) each carry only word characters and
/// hyphens, so anything else — a path separator, a dot segment, an empty value, a
/// value past those lengths — names no object of this service.
fn is_key_segment(candidate: &str) -> bool {
    !candidate.is_empty()
        && candidate.len() <= 64
        && candidate
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

/// Where a client uploads the CSV file of the import job `job_id` of
/// `user_pool_id` in `region`: `UserImportJobType.PreSignedUrl`, "the pre-signed
/// URL target for uploading the CSV file".
///
/// Signed through the framework's own URL signer, so the URL arrives carrying
/// `X-Amz-Algorithm`, `X-Amz-Credential`, `X-Amz-Date`, `X-Amz-Expires`,
/// `X-Amz-SignedHeaders` and `X-Amz-Signature` — the credential of the write it
/// admits, which the emulator's front door verifies before the object store
/// serves one. The signature names the `PUT`, the object path it was minted for,
/// the host this emulator is reachable at and the encryption header the upload
/// carries ([`CSV_UPLOAD_ENCRYPTION_HEADER`]), so a client needs no credential of
/// its own and a request differing in any of those is not the request this
/// address was signed for.
///
/// `None` for an id that names no object of this service ([`user_import_csv_key`])
/// and for a request whose address cannot be signed, so no job reports a locator
/// that was never minted.
pub fn user_import_csv_upload_url(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    user_pool_id: &str,
    job_id: &str,
) -> Option<String> {
    let path = format!(
        "/{bucket}/{key}",
        bucket = user_import_csv_bucket(region),
        key = user_import_csv_key(user_pool_id, job_id)?,
    );
    let (header, value) = CSV_UPLOAD_ENCRYPTION_HEADER;
    let request = smithy_server_runtime::SignedUrlRequest::new(
        ::http::Method::PUT,
        OBJECT_STORE_SIGNING_NAME,
        &path,
    )
    .region(region)
    .header(header, value);
    match ctx
        .url_signer()
        .sign(request, USER_IMPORT_CSV_UPLOAD_URL_EXPIRY)
    {
        Ok(signed) => Some(signed.as_str().to_string()),
        Err(error) => {
            ::tracing::warn!(%error, "a user import CSV upload target could not be signed");
            None
        }
    }
}

/// The Region whose buckets are created with no location constraint, which is the
/// one Amazon S3 takes as the absence of one.
const UNCONSTRAINED_BUCKET_REGION: &str = "us-east-1";

/// What Amazon S3 answers a `CreateBucket` for a name the one bucket namespace
/// already holds, which is this service's own bucket already being there.
const BUCKET_EXISTS_STATUS: u16 = 409;

/// Stand up the bucket a published upload address names, so the write that
/// address admits has a bucket to land in.
///
/// Called by `CreateUserImportJob`, the one operation that publishes such an
/// address — the bucket is stood up for an address that was handed out, never by
/// a read. Idempotent in effect: a name the one bucket namespace already holds
/// answers [`BUCKET_EXISTS_STATUS`], which is this bucket already being there.
/// The object store answering nothing says nothing about this service's own
/// record, so a failure is logged and the call still answers; what a client then
/// finds at the address is the store's own answer.
///
/// Call it with NO state guard held — it awaits.
pub async fn create_user_import_csv_bucket(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
) {
    let bucket = user_import_csv_bucket(region);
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
                "the bucket this service keeps uploaded user-import files in was not created"
            );
        }
    }
}

/// What a start found at the upload address of the job it names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UploadedCsv {
    /// The store served the file, and these are its bytes.
    Served(Vec<u8>),
    /// Nothing an import can read is at the address the job published: no object
    /// was ever written there, the store holds no such bucket, or it declined the
    /// read.
    Absent,
    /// There is an object and this import cannot read it: it carries more than
    /// [`MAX_USER_IMPORT_CSV_BYTES`].
    TooLarge,
}

/// The file uploaded to the address the job `job_id` of `user_pool_id` published,
/// or why there is none to import.
///
/// The bytes are the OBJECT's: the address is the object store's own, so what an
/// import reads is what a client wrote there, read back through this emulator's
/// Amazon S3 over the in-process callback
/// ([`::service_common::s3_object_read`], which opens no socket and reaches
/// nothing outside this process).
///
/// Which of the three answers this is, is decided by the object's OWN SIZE, asked
/// of the store first: a ranged read cannot tell an EMPTY object from one past the
/// bound, because an empty object has no first byte to serve and the store
/// answers both with a range it could not satisfy. So the size says which it is —
/// no object and an empty one are both an upload no import can read, an object
/// past [`MAX_USER_IMPORT_CSV_BYTES`] is reported rather than buffered whole, and
/// only an object within the bound is then read.
///
/// Call it with NO state guard held — it awaits.
pub async fn uploaded_user_import_csv(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    user_pool_id: &str,
    job_id: &str,
) -> UploadedCsv {
    // An id that names no object of this service ([`user_import_csv_key`]) names no
    // upload either, so nothing is asked of the store for one.
    let Some(key) = user_import_csv_key(user_pool_id, job_id) else {
        return UploadedCsv::Absent;
    };
    let bucket = user_import_csv_bucket(region);
    // "You can use this operation to determine if a bucket exists and you have
    // permission to access it" is `HeadBucket`'s; `HeadObject` "retrieves metadata
    // from an object without returning the object itself", which is the size this
    // decision needs and nothing more.
    let head = ::service_common::s3_client::s3_client(ctx.callback(), region)
        .head_object()
        .bucket(&bucket)
        .key(&key)
        .send()
        .await;
    let bytes = match head {
        // A zero-byte object uploads no CSV: a file of no bytes carries neither the
        // header row nor a user.
        Ok(answered) => match answered.content_length().unwrap_or_default() {
            size if size <= 0 => return UploadedCsv::Absent,
            size => size,
        },
        // Nothing established that a file is there — the store holds no such object
        // or bucket, declined the read, or there was no store to ask — so there is
        // none to import.
        Err(_) => return UploadedCsv::Absent,
    };
    if usize::try_from(bytes).is_ok_and(|bytes| bytes <= MAX_USER_IMPORT_CSV_BYTES) {
        let read = ::service_common::s3_object_read::read_object(
            ctx.callback(),
            region,
            &bucket,
            &key,
            None,
            MAX_USER_IMPORT_CSV_BYTES,
        )
        .await;
        return match read {
            ::service_common::s3_object_read::ObjectRead::Served(bytes) if !bytes.is_empty() => {
                UploadedCsv::Served(bytes)
            }
            // The object grew past the bound between the two calls, so the read
            // found more than one import reads.
            ::service_common::s3_object_read::ObjectRead::Unreadable => UploadedCsv::TooLarge,
            // It is gone, or the store would not serve it after all.
            _ => UploadedCsv::Absent,
        };
    }
    UploadedCsv::TooLarge
}

/// The Region the object store address of a request's import files is built for:
/// the Region the request was signed for ([`request_region`]), in the form a
/// Region name has ([`shaped_region`]).
#[must_use]
pub fn object_store_region(parts: &::http::request::Parts) -> String {
    shaped_region(&request_region(parts))
}

/// `region` in the form a Region name has — lowercase letters, digits and hyphens,
/// at most 32 of them — so a bucket named after it is one Amazon S3 accepts and an
/// address signed for it carries a Region the signer will sign. Anything else is
/// [`DEFAULT_REGION`].
///
/// The ONE reduction, applied by [`user_import_csv_bucket`] itself as well as by
/// [`object_store_region`], so no caller can name a bucket after a Region the store
/// would refuse.
#[must_use]
fn shaped_region(region: &str) -> String {
    let region = region.to_ascii_lowercase();
    let shaped = (1..=32).contains(&region.len())
        && region
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-');
    if shaped {
        region
    } else {
        DEFAULT_REGION.to_string()
    }
}
