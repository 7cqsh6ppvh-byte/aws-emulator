// SPDX-License-Identifier: CC0-1.0

//! WHICH customer-provided key a COPY leaves the destination object sealed under, end to end
//! over the wire.
//!
//! RULE: the encryption a stored object is sealed under is settled by the WRITE that stored it,
//! and a copy is such a write — "when copying an object, if you don't specify encryption
//! information in your copy request, the encryption setting of the target object is set to the
//! default encryption configuration of the destination bucket"
//! (`CopyObjectRequest$ServerSideEncryption`), and a copy that DOES name a customer-provided key
//! stores the destination object under that key: "specifies the algorithm to use when encrypting
//! the object (for example, `AES256`)" with the key and the client's digest of it beside it
//! (`CopyObjectRequest$SSECustomerAlgorithm`, `$SSECustomerKey`, `$SSECustomerKeyMD5`). So every
//! later read of that object is decided against the key the LAST write named — that key is
//! served, and every other key, the one the object was sealed under before the copy included, is
//! refused — and the copy reports the algorithm and the digest of the key it stored the object
//! under, which is all S3 keeps of a key the caller supplied.
//!
//! The consequence this suite exists for: a re-key has to be usable in both directions. The
//! caller that holds the key the copy named can read its own object, and the key it rotated away
//! from can no longer open it — a rotation that left the old key working would provide no
//! revocation at all.
//!
//! Two further halves of the same rule, asserted beside it: the three members that carry the
//! destination's key are judged exactly as a one-shot write's own are (one key, each member
//! checked, nothing stored for a copy whose members do not name one usable key), and the
//! destination bucket's `BlockedEncryptionTypes` setting decides a copy that asks for this
//! encryption type exactly as it decides a write, because such a copy IS "the upload of new
//! objects encrypted with the specified server-side encryption type"
//! (`ServerSideEncryptionRule$BlockedEncryptionTypes`).
//!
//! The rows differ along what the rule generalises over: the key the SOURCE object is sealed
//! under (a key, or nothing at all), the key the COPY names (a different key, the same key, or
//! nothing — in which case the destination bucket's own default settles the encryption), whether
//! the copy writes a NEW key or re-keys the source object onto ITSELF, and the form of the object
//! key. Each row is then read back with every key in play — the one the copy named, the source's,
//! an unrelated one and none at all — so each row pins both halves of the verdict rather than
//! only the one it was written for.
//!
//! Every assertion drives a real HTTP request through the router, so what is pinned is the wire
//! answer a client sees: the status, the bound SSE-C response headers, the bytes served and the
//! `<Code>` and `<Message>` of each refusal.

use smithy_server_runtime::MultiServiceRouter;

use super::bucket_lifecycle::router;
use super::kms_key_references::copy_object;
use super::object_and_tagging_roundtrip::{bucket, get_object, put_object, text};
use super::object_customer_key_encryption::{
    borrowed, bucket_permitting_customer_keys, customer_key, key_digest, presenting,
    presenting_source,
};

/// The one algorithm a customer-provided key is presented and reported under: "`AES256` is the
/// only supported value" (`CopyObjectRequest$SSECustomerAlgorithm`).
const ALGORITHM: &str = "AES256";

/// The two SSE-C members a write and a read of such an object report back
/// (`CopyObjectOutput$SSECustomerAlgorithm` and `$SSECustomerKeyMD5`, and the same pair on
/// `GetObject`'s output), and the header the key itself travels in — which the member table
/// below sends without the other two.
const ALGORITHM_HEADER: &str = "x-amz-server-side-encryption-customer-algorithm";
const KEY_HEADER: &str = "x-amz-server-side-encryption-customer-key";
const KEY_MD5_HEADER: &str = "x-amz-server-side-encryption-customer-key-md5";

/// The codes the refusals below carry.
const ACCESS_DENIED: &str = "AccessDenied";
const INVALID_REQUEST: &str = "InvalidRequest";

/// The sentence S3 answers a read presenting a well-formed key that is NOT the one the object is
/// sealed under — spelled out here rather than read from the crate, so this suite pins the
/// wording a client branches on. Fixed text, interpolating nothing of the request.
const WRONG_SECRET_KEY_MESSAGE: &str =
    "Requests specifying Server Side Encryption with Customer provided keys must provide the \
     correct secret key.";

/// The sentence S3 answers a read of such an object that presents NO key at all.
const KEY_REQUIRED_MESSAGE: &str =
    "The object was stored using a form of Server Side Encryption. The correct parameters \
     must be provided to retrieve the object.";

/// The sentence S3 answers a read presenting a customer key for an object sealed under some
/// other form of encryption.
const KEY_NOT_APPLICABLE_MESSAGE: &str = "The encryption parameters are not applicable to this \
                                          object.";

/// The content type an error document is served as.
const XML: &str = "application/xml";

/// The bytes every row writes, and the content type they are written under — carried over by the
/// copy, so a served read reports it rather than the error document's.
const BODY: &[u8] = b"id,name\n1,alice\n2,bob\n";
const BODY_TYPE: &str = "text/plain";

/// The key the SOURCE object of every row is written at.
const SOURCE_KEY: &str = "origin/source.csv";

/// A key seed no row writes anything under, so a read presenting it presents a key that is
/// nobody's.
const UNRELATED_SEED: u8 = 211;

/// One row: how the source object came to be sealed, what the copy names, and where it writes.
struct Row {
    case: &'static str,
    /// The bucket the row stands up — one per row, so no row can see another's objects.
    bucket_name: &'static str,
    /// The key the SOURCE object is sealed under, as a seed, or `None` for a source held in the
    /// clear.
    source_seed: Option<u8>,
    /// The key the COPY names for the destination object, or `None` for a copy naming no
    /// encryption member at all — which takes the destination bucket's own default.
    destination_seed: Option<u8>,
    /// The key the copy writes. Equal to [`SOURCE_KEY`] for a row that re-keys the source object
    /// onto itself, which is the documented way to change an object's encryption in place.
    destination_key: &'static str,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a source sealed with one key re-keyed onto ITSELF under another",
            bucket_name: "copy-sse-c-rekey-in-place",
            source_seed: Some(3),
            destination_seed: Some(5),
            destination_key: SOURCE_KEY,
        },
        Row {
            case: "a source sealed with one key copied to a new key under another",
            bucket_name: "copy-sse-c-rekey-new-key",
            source_seed: Some(7),
            destination_seed: Some(11),
            destination_key: "copies/rekeyed.csv",
        },
        Row {
            case: "a source sealed with one key copied under the SAME key",
            bucket_name: "copy-sse-c-same-key",
            source_seed: Some(13),
            destination_seed: Some(13),
            destination_key: "copies/same-key.csv",
        },
        Row {
            case: "a source held in the clear copied under a key the request supplies",
            bucket_name: "copy-sse-c-from-plaintext",
            source_seed: None,
            destination_seed: Some(17),
            destination_key: "copies/newly-sealed.csv",
        },
        Row {
            case: "a source sealed with a key copied naming no encryption, so the bucket's own \
                   default",
            bucket_name: "copy-sse-c-to-bucket-default",
            source_seed: Some(19),
            destination_seed: None,
            destination_key: "copies/bucket-default.csv",
        },
    ]
}

#[tokio::test]
async fn a_copy_seals_its_destination_with_the_key_it_names_and_no_other() {
    let router = router();

    for row in rows() {
        let case = row.case;
        let name = row.bucket_name;
        // The bucket permits uploads that supply their own key, which is the state a general
        // purpose bucket is put in by a configuration naming the set that blocks nothing.
        bucket_permitting_customer_keys(&router, name).await;

        // The SOURCE object, sealed with its own key or held in the clear.
        let source_key = row.source_seed.map(customer_key);
        let source_headers = headers(source_key.as_deref());
        let written = put_object(
            &router,
            name,
            SOURCE_KEY,
            BODY,
            &[
                borrowed(&source_headers),
                vec![("content-type", BODY_TYPE)],
            ]
            .concat(),
        )
        .await;
        assert_eq!(
            written.status, 200,
            "case {case:?}: the source object must be written first, got {} with body {:?}",
            written.status,
            text(&written)
        );

        // The COPY, naming the destination's own key — or naming no encryption at all, which
        // takes the destination bucket's default configuration instead.
        let destination_key = row.destination_seed.map(customer_key);
        let destination_headers = headers(destination_key.as_deref());
        // A copy READS its source, so it presents the source's key in the `x-amz-copy-source-`
        // spelling of the same three members.
        let copy_source_headers = copy_source_headers(source_key.as_deref());
        let copied = copy_object(
            &router,
            name,
            row.destination_key,
            &format!("{name}/{SOURCE_KEY}"),
            &[
                borrowed(&destination_headers),
                borrowed(&copy_source_headers),
            ]
            .concat(),
        )
        .await;
        assert_eq!(
            copied.status, 200,
            "case {case:?}: the copy must be served, got {} with body {:?}",
            copied.status,
            text(&copied)
        );
        let expected_digest = destination_key.as_deref().map(key_digest);
        assert_eq!(
            (
                copied.header(ALGORITHM_HEADER),
                copied.header(KEY_MD5_HEADER)
            ),
            (
                expected_digest.as_ref().map(|_| ALGORITHM.to_string()),
                expected_digest.clone()
            ),
            "case {case:?}: the copy must report the key it sealed the destination with, got \
             {:?}",
            (
                copied.header(ALGORITHM_HEADER),
                copied.header(KEY_MD5_HEADER)
            )
        );

        // And what every later read of that object is decided by: the key the COPY named, and
        // no other — the source's superseded key and an unrelated key alike.
        match &destination_key {
            Some(sealed) => {
                assert_served(&router, name, row.destination_key, case, sealed).await;
                for (presented_case, other) in [
                    ("the key the source was sealed under", source_key.clone()),
                    (
                        "a key nothing was sealed under",
                        Some(customer_key(UNRELATED_SEED)),
                    ),
                ] {
                    let Some(other) = other.filter(|other| other != sealed) else {
                        continue;
                    };
                    assert_refused(
                        &router,
                        name,
                        row.destination_key,
                        &format!("{case}: presenting {presented_case}"),
                        &borrowed(&presenting(&other)),
                        Refusal {
                            status: 403,
                            code: ACCESS_DENIED,
                            message: WRONG_SECRET_KEY_MESSAGE,
                        },
                    )
                    .await;
                }
                assert_refused(
                    &router,
                    name,
                    row.destination_key,
                    &format!("{case}: presenting no key at all"),
                    &[],
                    Refusal {
                        status: 400,
                        code: INVALID_REQUEST,
                        message: KEY_REQUIRED_MESSAGE,
                    },
                )
                .await;
            }
            // A destination the copy named no key for is sealed by the bucket's own default
            // instead, so the read that is served is the one presenting NOTHING — and the
            // source's key names parameters this object has nothing to do with.
            None => {
                let served = get_object(&router, name, row.destination_key, "", &[]).await;
                assert_eq!(
                    served.status, 200,
                    "case {case:?}: the copy named no key, so a read presenting none must be \
                     served, got {} with body {:?}",
                    served.status,
                    text(&served)
                );
                assert_eq!(
                    served.body.as_ref(),
                    BODY,
                    "case {case:?}: the read must serve the copied bytes, got {} bytes",
                    served.body.len()
                );
                assert_eq!(
                    (
                        served.header(ALGORITHM_HEADER),
                        served.header(KEY_MD5_HEADER)
                    ),
                    (None, None),
                    "case {case:?}: an object sealed under no customer key reports neither SSE-C \
                     header, got {:?}",
                    (
                        served.header(ALGORITHM_HEADER),
                        served.header(KEY_MD5_HEADER)
                    )
                );
                let presented = source_key
                    .clone()
                    .unwrap_or_else(|| customer_key(UNRELATED_SEED));
                assert_refused(
                    &router,
                    name,
                    row.destination_key,
                    &format!("{case}: presenting a key for an object sealed under none"),
                    &borrowed(&presenting(&presented)),
                    Refusal {
                        status: 400,
                        code: INVALID_REQUEST,
                        message: KEY_NOT_APPLICABLE_MESSAGE,
                    },
                )
                .await;
            }
        }
    }
}

/// The fixed clause the refusal of a write into a bucket that BLOCKS this encryption type
/// carries, naming the setting that refused it — the principal and the object the sentence around
/// it names come from the request, and the clause itself interpolates nothing.
const BLOCKED_CLAUSE: &str = "because this bucket has blocked upload requests that specify \
                              Server Side Encryption with Customer provided keys (SSE-C). \
                              Please specify a different server-side encryption type.";

/// RULE, the bucket's half of it: `BlockedEncryptionTypes` "prevent[s] the upload of new objects
/// encrypted with the specified server-side encryption type"
/// (`ServerSideEncryptionRule$BlockedEncryptionTypes`), and a copy that names a
/// customer-provided key for its destination IS such an upload — so the bucket setting decides a
/// copy exactly as it decides a one-shot write, and nothing is stored for one it refuses.
///
/// The two states are asserted against each other: a general purpose bucket carries that type
/// blocked while its configuration names no set, and the configuration naming the set that blocks
/// nothing is what serves the same copy.
#[tokio::test]
async fn the_blocked_encryption_types_of_the_destination_bucket_decide_a_copy_naming_a_key() {
    let router = router();
    let source_bucket = "copy-sse-c-blocked-origin";
    bucket(&router, source_bucket).await;
    let written = put_object(
        &router,
        source_bucket,
        SOURCE_KEY,
        BODY,
        &[("content-type", BODY_TYPE)],
    )
    .await;
    assert_eq!(
        written.status, 200,
        "the copy source must be stored first, got {} with body {:?}",
        written.status,
        text(&written)
    );

    let key = customer_key(31);
    let presented = presenting(&key);
    let headers = borrowed(&presented);
    let copy_source = format!("{source_bucket}/{SOURCE_KEY}");
    let destination_key = "copies/blocked.csv";

    // A bucket nothing has configured, which carries the customer-key type blocked.
    let blocked_bucket = "copy-sse-c-blocked";
    bucket(&router, blocked_bucket).await;
    let refused = copy_object(
        &router,
        blocked_bucket,
        destination_key,
        &copy_source,
        &headers,
    )
    .await;
    assert_eq!(
        (refused.status, refused.error_code()),
        (403, ACCESS_DENIED.to_string()),
        "a bucket blocking the customer-key type must refuse the copy 403 {ACCESS_DENIED:?}, got \
         {} with body {:?}",
        refused.status,
        text(&refused)
    );
    assert!(
        refused.error_message().ends_with(BLOCKED_CLAUSE),
        "the refusal must name the bucket setting that refused it, got {:?}",
        refused.error_message()
    );
    let absent = get_object(&router, blocked_bucket, destination_key, "", &headers).await;
    assert_eq!(
        (absent.status, absent.error_code()),
        (404, "NoSuchKey".to_string()),
        "the refused copy must have stored nothing, got {} with body {:?}",
        absent.status,
        text(&absent)
    );

    // And the same copy into a bucket whose configuration names the set that blocks nothing.
    let permitting_bucket = "copy-sse-c-permitting";
    bucket_permitting_customer_keys(&router, permitting_bucket).await;
    let served = copy_object(
        &router,
        permitting_bucket,
        destination_key,
        &copy_source,
        &headers,
    )
    .await;
    assert_eq!(
        served.status, 200,
        "a bucket permitting the customer-key type must serve the same copy, got {} with body \
         {:?}",
        served.status,
        text(&served)
    );
    assert_served(
        &router,
        permitting_bucket,
        destination_key,
        "a copy into a bucket permitting the customer-key type",
        &key,
    )
    .await;
}

/// One row of the member table: the case, the destination SSE-C headers the copy carried, and
/// the code the refusal must answer with.
type MemberRow<'a> = (&'a str, Vec<(&'static str, String)>, &'a str);

/// The three members that carry the DESTINATION's key are judged exactly as a one-shot write's
/// own are: one key, each member checked, nothing written for a copy whose members do not name
/// one usable key.
#[tokio::test]
async fn the_destination_key_members_of_a_copy_are_judged_as_a_writes_own_are() {
    let router = router();
    let name = "copy-sse-c-members";
    bucket_permitting_customer_keys(&router, name).await;
    let written = put_object(&router, name, SOURCE_KEY, BODY, &[]).await;
    assert_eq!(
        written.status, 200,
        "the source object must be written first, got {} with body {:?}",
        written.status,
        text(&written)
    );

    let key = customer_key(23);
    let digest = key_digest(&key);
    // (case, the destination SSE-C headers the copy carried, the expected `<Code>`)
    let rows: Vec<MemberRow<'_>> = vec![
        (
            "an algorithm S3 does not serve",
            vec![
                (ALGORITHM_HEADER, "AES128".to_string()),
                (KEY_HEADER, key.clone()),
                (KEY_MD5_HEADER, digest.clone()),
            ],
            "InvalidArgument",
        ),
        (
            "the algorithm with no key beside it",
            vec![(ALGORITHM_HEADER, ALGORITHM.to_string())],
            "InvalidArgument",
        ),
        (
            "a key that is not of the length the algorithm takes",
            vec![
                (ALGORITHM_HEADER, ALGORITHM.to_string()),
                (KEY_HEADER, "c2hvcnQta2V5".to_string()),
                (KEY_MD5_HEADER, digest.clone()),
            ],
            "InvalidArgument",
        ),
        (
            "a key with no digest of it",
            vec![
                (ALGORITHM_HEADER, ALGORITHM.to_string()),
                (KEY_HEADER, key.clone()),
            ],
            "InvalidArgument",
        ),
        (
            "a digest that is not the digest of the key",
            vec![
                (ALGORITHM_HEADER, ALGORITHM.to_string()),
                (KEY_HEADER, key.clone()),
                (KEY_MD5_HEADER, key_digest(&customer_key(29))),
            ],
            "InvalidDigest",
        ),
        (
            "a customer key beside a request for an S3-managed algorithm",
            [
                presenting(&key),
                vec![("x-amz-server-side-encryption", ALGORITHM.to_string())],
            ]
            .concat(),
            "InvalidArgument",
        ),
    ];

    for (index, (case, headers, code)) in rows.iter().enumerate() {
        let destination = format!("copies/member-{index}.csv");
        let refused = copy_object(
            &router,
            name,
            &destination,
            &format!("{name}/{SOURCE_KEY}"),
            &borrowed(headers),
        )
        .await;
        assert_eq!(
            (refused.status, refused.error_code()),
            (400, (*code).to_string()),
            "case {case:?}: expected HTTP 400 {code:?}, got {} with body {:?}",
            refused.status,
            text(&refused)
        );
        // Refused means nothing was written at the destination key.
        let absent = get_object(&router, name, &destination, "", &[]).await;
        assert_eq!(
            (absent.status, absent.error_code()),
            (404, "NoSuchKey".to_string()),
            "case {case:?}: the refused copy must have stored nothing, got {} with body {:?}",
            absent.status,
            text(&absent)
        );
    }
}

/// Assert a read of `key` presenting `presented` is served the copied bytes and reports the key
/// it is sealed under.
async fn assert_served(
    router: &MultiServiceRouter,
    bucket_name: &str,
    key: &str,
    case: &str,
    presented: &str,
) {
    let headers = presenting(presented);
    let served = get_object(router, bucket_name, key, "", &borrowed(&headers)).await;
    assert_eq!(
        served.status, 200,
        "case {case:?}: a read presenting the key the copy named must be served, got {} with \
         body {:?}",
        served.status,
        text(&served)
    );
    assert_eq!(
        served.body.as_ref(),
        BODY,
        "case {case:?}: the read must serve the copied bytes, got {} bytes",
        served.body.len()
    );
    assert_eq!(
        served.header("content-type").as_deref(),
        Some(BODY_TYPE),
        "case {case:?}: the read must serve the object's own content type, got {:?}",
        served.header("content-type")
    );
    assert_eq!(
        (
            served.header(ALGORITHM_HEADER),
            served.header(KEY_MD5_HEADER)
        ),
        (
            Some(ALGORITHM.to_string()),
            Some(key_digest(presented))
        ),
        "case {case:?}: the read must echo the algorithm and the digest of the key presented, \
         got {:?}",
        (
            served.header(ALGORITHM_HEADER),
            served.header(KEY_MD5_HEADER)
        )
    );
}

/// The refusal one read must answer with: the status, the `<Code>` and the `<Message>`, as a
/// client reads them off the error document.
struct Refusal {
    status: u16,
    code: &'static str,
    message: &'static str,
}

/// Assert a read of `key` carrying `headers` is refused with exactly `expected`, served as an
/// error document.
async fn assert_refused(
    router: &MultiServiceRouter,
    bucket_name: &str,
    key: &str,
    case: &str,
    headers: &[(&str, &str)],
    expected: Refusal,
) {
    let Refusal {
        status,
        code,
        message,
    } = expected;
    let refused = get_object(router, bucket_name, key, "", headers).await;
    assert_eq!(
        (
            refused.status,
            refused.error_code(),
            refused.error_message()
        ),
        (status, code.to_string(), message.to_string()),
        "case {case:?}: expected HTTP {status} {code:?} {message:?}, got {} with body {:?}",
        refused.status,
        text(&refused)
    );
    assert_eq!(
        refused.header("content-type").as_deref(),
        Some(XML),
        "case {case:?}: the refusal must be served as an error document, got {:?}",
        refused.header("content-type")
    );
}

/// The three headers a write presenting `key` carries, or none for a write presenting no key.
fn headers(key: Option<&str>) -> Vec<(&'static str, String)> {
    key.map(presenting).unwrap_or_default()
}

/// The same three in the `x-amz-copy-source-` spelling a COPY reads its source with
/// (`CopyObjectRequest$CopySourceSSECustomerAlgorithm`, `$CopySourceSSECustomerKey`,
/// `$CopySourceSSECustomerKeyMD5`), or none for a source held in the clear — the one spelling
/// the suite that owns the customer-key rules already provides
/// ([`super::object_customer_key_encryption::presenting_source`]).
fn copy_source_headers(key: Option<&str>) -> Vec<(&'static str, String)> {
    key.map(presenting_source).unwrap_or_default()
}
