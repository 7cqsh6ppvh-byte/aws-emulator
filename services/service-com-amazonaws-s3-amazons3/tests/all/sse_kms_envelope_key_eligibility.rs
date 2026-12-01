// SPDX-License-Identifier: CC0-1.0

//! Whether the KMS key an SSE-KMS write names seals a data key AT ALL, asked by every write
//! that stores bytes under it.
//!
//! RULE: an object S3 stores under SSE-KMS is sealed by a data key KMS generates under the
//! key the write names, so every write that stores bytes performs that envelope call on that
//! key before anything is stored, and a call KMS fails is relayed to the caller — HTTP 400,
//! the KMS exception's own name qualified by the service that raised it, KMS's own sentence —
//! with nothing written. Two things decide whether KMS performs it:
//!
//! * the KIND of key named. A data key is generated under a SYMMETRIC ENCRYPTION KMS key:
//!   "for encrypting, decrypting, re-encrypting, and generating data keys, the KeyUsage must
//!   be ENCRYPT_DECRYPT"
//!   (`smithy_query(query="doc",shape="InvalidKeyUsageException",model_path="services/service-com-amazonaws-kms-trentservice/smithy-model/com-amazonaws-kms-trentservice.json")`)
//!   and "you must use a symmetric encryption KMS key to encrypt data keys. You cannot use an
//!   asymmetric KMS key or a KMS key in a custom key store"
//!   (`smithy_query(query="doc",shape="GenerateDataKey",model_path="services/service-com-amazonaws-kms-trentservice/smithy-model/com-amazonaws-kms-trentservice.json")`).
//!   So a key whose `KeyUsage` belongs to another operation — signing, MACs, key agreement,
//!   key encapsulation — and an `ENCRYPT_DECRYPT` key whose material is a key PAIR are both
//!   refused inside KMS whatever their key state and whoever asks;
//! * WHEN it is asked. What KMS answers about a key is a fact of the moment of the call, so a
//!   multipart upload whose key is disabled, scheduled for deletion or deleted after the
//!   initiation has its NEXT write refused: the parts and the completion are writes of their
//!   own, each sealed under that key, and a refused part does not land. The refusal lifts the
//!   moment the key's state runs cryptographic operations again.
//!
//! Neither refusal is modelled by the s3 model (it binds no error shape for a relayed KMS
//! failure), so what every expectation below is grounded in is KMS ITSELF: each row asks KMS
//! for a data key under the very key the write names, through KMS's own `GenerateDataKey`
//! over the same engine, and requires S3 to answer the exception and the sentence KMS
//! answered — which is what makes the answer a RELAY rather than a second opinion. Every key,
//! key spec, key usage and key-state change is made with KMS's own operations
//! ([`super::kms_key_references::router_with_kms`] mounts S3 and KMS on one engine); nothing
//! here plants anything in a store.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::bucket_lifecycle::{send, send_bytes, Answer};
use super::kms_key_references::{copy_object, create_multipart_upload, kms, router_with_kms};
use super::multipart_part_checksums::list_parts;
use super::multipart_part_copy::upload_part_copy;
use super::multipart_upload_completion::completion_payload;
use super::object_and_tagging_roundtrip::{bucket, get_object, put_object, text};

/// The bound headers a write states its server-side encryption and its KMS key in
/// (`smithy_query(query="operation",operation="PutObject")`).
const ALGORITHM_HEADER: &str = "x-amz-server-side-encryption";
const KEY_ID_HEADER: &str = "x-amz-server-side-encryption-aws-kms-key-id";

/// The `ServerSideEncryption` value a KMS key id belongs to
/// (`smithy_query(query="shape",shape="ServerSideEncryption")`).
const KMS_ALGORITHM: &str = "aws:kms";

/// The status every relayed KMS failure carries. Recorded behaviour: the s3 model binds no
/// error shape for the relay, so the status cannot come from it.
const KMS_RELAY_STATUS: u16 = 400;

/// How S3 qualifies a relayed exception's name: the service that raised it, then the KMS
/// exception's own name.
const RELAY_PREFIX: &str = "KMS.";

/// The bytes every write in this suite carries.
const BODY: &[u8] = b"sse-kms-envelope-payload";

/// The `DataKeySpec` a data key is asked for under, when the question put to KMS is whether
/// it generates one at all ("use AES_256 to generate a 256-bit symmetric key",
/// `smithy_query(query="doc",shape="GenerateDataKeyRequest",member="KeySpec")`).
const DATA_KEY_SPEC: &str = "AES_256";

/// A key of `key_spec` for `key_usage`, created with KMS's own `CreateKey`, as
/// `(key id, key ARN)`.
///
/// The pair of members is what decides whether a key seals a data key, so each row names
/// both: "the KeySpec determines whether the KMS key contains a symmetric key or an
/// asymmetric key pair" and the usage "is required" for every spec but the symmetric default
/// (`smithy_query(query="doc",shape="CreateKeyRequest",member="KeySpec")` and its `KeyUsage`
/// member).
async fn created_key_of(
    router: &MultiServiceRouter,
    key_spec: &str,
    key_usage: &str,
) -> (String, String) {
    let (status, payload) = kms(
        router,
        "CreateKey",
        &json!({
            "Description": format!("a {key_spec} key for {key_usage}"),
            "KeySpec": key_spec,
            "KeyUsage": key_usage,
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "creating a {key_spec} key for {key_usage} must succeed, got {status} with {payload}"
    );
    let metadata = &payload["KeyMetadata"];
    let member = |name: &str| {
        metadata[name]
            .as_str()
            .unwrap_or_else(|| panic!("CreateKey must answer {name}, got {payload}"))
            .to_string()
    };
    (member("KeyId"), member("Arn"))
}

/// What KMS itself answers when asked for a data key under `key_arn`, as
/// `(exception name, sentence)` — the failure S3 has to relay for a write under that key.
///
/// Asked through KMS's own `GenerateDataKey` over the same engine and as the same caller, so
/// the expectation a row asserts is KMS's answer about that key rather than a sentence this
/// suite composed.
async fn kms_envelope_refusal(router: &MultiServiceRouter, key_arn: &str) -> (String, String) {
    let (status, payload) = kms(
        router,
        "GenerateDataKey",
        &json!({"KeyId": key_arn, "KeySpec": DATA_KEY_SPEC}),
    )
    .await;
    assert_eq!(
        status, KMS_RELAY_STATUS,
        "KMS must refuse a data key under {key_arn:?} with HTTP {KMS_RELAY_STATUS}, got {status} \
         with {payload}"
    );
    (exception_name(&payload), sentence(&payload))
}

/// The exception name an awsJson error document carries, without the shape id qualifying it.
fn exception_name(payload: &Value) -> String {
    payload["__type"]
        .as_str()
        .unwrap_or_default()
        .rsplit(['#', ':'])
        .next()
        .unwrap_or_default()
        .to_string()
}

/// The sentence that same document carries.
fn sentence(payload: &Value) -> String {
    payload["message"]
        .as_str()
        .or_else(|| payload["Message"].as_str())
        .unwrap_or_default()
        .to_string()
}

/// The encryption headers a write naming `key_arn` for SSE-KMS carries.
fn sse_kms_headers(key_arn: &str) -> Vec<(&'static str, &str)> {
    vec![(ALGORITHM_HEADER, KMS_ALGORITHM), (KEY_ID_HEADER, key_arn)]
}

/// `PUT /<bucket>/<key>?partNumber=<n>&uploadId=<id>` — `UploadPart`, answered whole, since
/// what a row asserts may be a refusal.
async fn upload_part(
    router: &MultiServiceRouter,
    name: &str,
    key: &str,
    upload_id: &str,
    part_number: i32,
    body: &[u8],
) -> Answer {
    send_bytes(
        router,
        "PUT",
        &format!("/{name}/{key}?partNumber={part_number}&uploadId={upload_id}&x-id=UploadPart"),
        &[],
        body,
    )
    .await
}

/// `POST /<bucket>/<key>?uploadId=<id>` — `CompleteMultipartUpload`, naming the parts given.
async fn complete(
    router: &MultiServiceRouter,
    name: &str,
    key: &str,
    upload_id: &str,
    parts: &[(i32, String)],
) -> Answer {
    send(
        router,
        "POST",
        &format!("/{name}/{key}?uploadId={upload_id}"),
        &[],
        &completion_payload(parts),
    )
    .await
}

/// The upload id an initiation answered.
fn initiated(answer: &Answer) -> String {
    assert_eq!(
        answer.status,
        200,
        "the initiation must be served, got {} with body {:?}",
        answer.status,
        text(answer)
    );
    answer
        .element("UploadId")
        .expect("an initiation must report an UploadId")
}

/// Require `answer` to be the relay of `(code, message)`: the status, the qualified exception
/// name and KMS's own sentence.
fn assert_relay(case: &str, operation: &str, answer: &Answer, code: &str, message: &str) {
    let expected = format!("{RELAY_PREFIX}{code}");
    assert_eq!(
        answer.status, KMS_RELAY_STATUS,
        "case {case:?}/{operation}: expected HTTP {KMS_RELAY_STATUS}, got {} with body {:?}",
        answer.status,
        text(answer)
    );
    assert_eq!(
        answer.error_code(),
        expected,
        "case {case:?}/{operation}: expected the code {expected:?}, got {:?} ({:?})",
        answer.error_code(),
        text(answer)
    );
    assert_eq!(
        answer.error_message(),
        message,
        "case {case:?}/{operation}: expected KMS's own sentence {message:?}, got {:?}",
        answer.error_message()
    );
}

/// The part numbers a `ListParts` reports, in document order.
async fn listed_part_numbers(
    router: &MultiServiceRouter,
    name: &str,
    key: &str,
    upload_id: &str,
) -> Vec<String> {
    let listed = list_parts(router, name, key, upload_id).await;
    assert_eq!(
        listed.status,
        200,
        "listing the parts must be served, got {} with body {:?}",
        listed.status,
        text(&listed)
    );
    listed.elements("PartNumber")
}

/// One row of the key-KIND table: the case, the `KeySpec` and the `KeyUsage` the key carries.
///
/// The specs and usages are `smithy_query(query="shape",shape="KeySpec")` and
/// `smithy_query(query="shape",shape="KeyUsageType")` values, each paired with a usage that
/// spec supports (the key spec reference the `KeySpec` doc links): every family of key KMS
/// mints that is not a symmetric encryption key — RSA and SM2 key pairs for encryption, an
/// elliptic curve pair for signing, one for key agreement, an HMAC key, and an ML-KEM pair
/// for key encapsulation.
const WRONG_KIND_ROWS: [(&str, &str, &str); 6] = [
    ("an RSA key pair for encryption", "RSA_2048", "ENCRYPT_DECRYPT"),
    ("an SM2 key pair for encryption", "SM2", "ENCRYPT_DECRYPT"),
    (
        "an elliptic curve key pair for signing",
        "ECC_NIST_P384",
        "SIGN_VERIFY",
    ),
    ("an HMAC key", "HMAC_256", "GENERATE_VERIFY_MAC"),
    (
        "an elliptic curve key pair for key agreement",
        "ECC_NIST_P256",
        "KEY_AGREEMENT",
    ),
    (
        "an ML-KEM key pair for key encapsulation",
        "ML_KEM_512",
        "ENCAPSULATE_DECAPSULATE",
    ),
];

#[tokio::test]
async fn an_sse_kms_write_under_a_key_that_seals_no_data_key_is_refused_and_stores_nothing() {
    let router = router_with_kms();
    let name = "kms-envelope-key-kind";
    bucket(&router, name).await;
    // The source of every copy: an object written under the bucket's own default encryption,
    // so a refused copy is refused for its DESTINATION's key and nothing else.
    let source = put_object(&router, name, "source.bin", BODY, &[]).await;
    assert_eq!(
        source.status,
        200,
        "the copy source must be stored first, got {} with body {:?}",
        source.status,
        text(&source)
    );

    // The served control: the one kind of key a data key IS generated under.
    let (_, symmetric_arn) = created_key_of(&router, "SYMMETRIC_DEFAULT", "ENCRYPT_DECRYPT").await;
    let served = put_object(
        &router,
        name,
        "served.bin",
        BODY,
        &sse_kms_headers(&symmetric_arn),
    )
    .await;
    assert_eq!(
        served.status,
        200,
        "case a symmetric encryption key: the write must be served, got {} with body {:?}",
        served.status,
        text(&served)
    );
    assert_eq!(
        served.header(KEY_ID_HEADER).as_deref(),
        Some(symmetric_arn.as_str()),
        "case a symmetric encryption key: the served write must name the key ARN \
         {symmetric_arn:?}, got {:?}",
        served.header(KEY_ID_HEADER)
    );

    for (case, key_spec, key_usage) in WRONG_KIND_ROWS {
        let (_, key_arn) = created_key_of(&router, key_spec, key_usage).await;
        // The row's premise, in KMS's own words: KMS generates no data key under this key, and
        // this is the exception and the sentence it answers.
        let (code, message) = kms_envelope_refusal(&router, &key_arn).await;
        let headers = sse_kms_headers(&key_arn);
        let slug = key_spec.to_lowercase();

        for (operation, object_key, refused) in [
            (
                "PutObject",
                format!("refused/{slug}-put.bin"),
                put_object(
                    &router,
                    name,
                    &format!("refused/{slug}-put.bin"),
                    BODY,
                    &headers,
                )
                .await,
            ),
            (
                "CopyObject",
                format!("refused/{slug}-copy.bin"),
                copy_object(
                    &router,
                    name,
                    &format!("refused/{slug}-copy.bin"),
                    &format!("/{name}/source.bin"),
                    &headers,
                )
                .await,
            ),
            (
                "CreateMultipartUpload",
                format!("refused/{slug}-upload.bin"),
                create_multipart_upload(
                    &router,
                    name,
                    &format!("refused/{slug}-upload.bin"),
                    &headers,
                )
                .await,
            ),
        ] {
            assert_relay(case, operation, &refused, &code, &message);
            // Nothing was stored under a key that seals nothing: the relay comes first.
            let read = get_object(&router, name, &object_key, "", &[]).await;
            assert_eq!(
                read.status,
                404,
                "case {case:?}/{operation}: the refused write must leave nothing at \
                 {object_key:?}, got {} with body {:?}",
                read.status,
                text(&read)
            );
        }
    }
}

/// One row of the key-STATE table: the case, the KMS operation that moves the upload's key
/// into that state, and the body of that call beside the key id.
///
/// The states are `smithy_query(query="shape",shape="KeyState")` values a key reaches after
/// an upload has been initiated under it, each through KMS's own operation: `DisableKey` for
/// `Disabled` and `ScheduleKeyDeletion` for `PendingDeletion`.
type StateRow = (&'static str, &'static str, Value);

/// The rows, built per call because each names a key of its own.
fn state_rows() -> Vec<StateRow> {
    vec![
        ("the key is disabled", "DisableKey", json!({})),
        (
            "the key's deletion is scheduled",
            "ScheduleKeyDeletion",
            json!({"PendingWindowInDays": 7}),
        ),
    ]
}

#[tokio::test]
async fn every_write_into_an_sse_kms_upload_is_refused_once_its_key_stops_sealing_data_keys() {
    let router = router_with_kms();
    let name = "kms-envelope-upload-state";
    bucket(&router, name).await;
    let source = put_object(&router, name, "source.bin", BODY, &[]).await;
    assert_eq!(
        source.status,
        200,
        "the copy source must be stored first, got {} with body {:?}",
        source.status,
        text(&source)
    );

    for (case, operation, mut body) in state_rows() {
        let slug = operation.to_lowercase();
        let object_key = format!("upload/{slug}.bin");
        let (key_id, key_arn) = created_key_of(&router, "SYMMETRIC_DEFAULT", "ENCRYPT_DECRYPT").await;

        // The upload, and the one part written while the key still seals data keys.
        let upload_id = initiated(
            &create_multipart_upload(&router, name, &object_key, &sse_kms_headers(&key_arn)).await,
        );
        let first = upload_part(&router, name, &object_key, &upload_id, 1, BODY).await;
        assert_eq!(
            first.status,
            200,
            "case {case:?}: the part written while the key was usable must be served, got {} with \
             body {:?}",
            first.status,
            text(&first)
        );
        let first_etag = first
            .header("etag")
            .expect("a served part write must report an ETag");

        // The state change, made with KMS's own operation.
        body["KeyId"] = json!(key_id);
        let (moved, payload) = kms(&router, operation, &body).await;
        assert_eq!(
            moved, 200,
            "case {case:?}: {operation} must succeed, got {moved} with {payload}"
        );

        // The row's premise, in KMS's own words.
        let (code, message) = kms_envelope_refusal(&router, &key_arn).await;

        for (write, refused) in [
            (
                "UploadPart",
                upload_part(&router, name, &object_key, &upload_id, 2, BODY).await,
            ),
            (
                "UploadPartCopy",
                upload_part_copy(
                    &router,
                    name,
                    &object_key,
                    &upload_id,
                    3,
                    &format!("/{name}/source.bin"),
                    &[],
                )
                .await,
            ),
            (
                "CompleteMultipartUpload",
                complete(
                    &router,
                    name,
                    &object_key,
                    &upload_id,
                    &[(1, first_etag.clone())],
                )
                .await,
            ),
        ] {
            assert_relay(case, write, &refused, &code, &message);
        }

        // The refused parts did not land, and the refused completion assembled nothing: what
        // the upload holds is the one part written before the key stopped sealing data keys.
        let listed = listed_part_numbers(&router, name, &object_key, &upload_id).await;
        assert_eq!(
            listed,
            vec!["1".to_string()],
            "case {case:?}: only the part written before the state change may be listed, got \
             {listed:?}"
        );
        let read = get_object(&router, name, &object_key, "", &[]).await;
        assert_eq!(
            read.status,
            404,
            "case {case:?}: the refused completion must assemble no object, got {} with body {:?}",
            read.status,
            text(&read)
        );
    }
}

#[tokio::test]
async fn a_key_whose_state_is_restored_serves_the_upload_writes_its_state_refused() {
    // The refusal is about the key STATE at the moment of the write, not about the upload: the
    // one upload is refused its next part while its key is disabled and serves the identical
    // part — and the completion — once `EnableKey` restores it.
    let router = router_with_kms();
    let name = "kms-envelope-upload-restored";
    bucket(&router, name).await;
    let (key_id, key_arn) =
        created_key_of(&router, "SYMMETRIC_DEFAULT", "ENCRYPT_DECRYPT").await;
    let object_key = "upload/restored.bin";
    let upload_id = initiated(
        &create_multipart_upload(&router, name, object_key, &sse_kms_headers(&key_arn)).await,
    );
    let first = upload_part(&router, name, object_key, &upload_id, 1, BODY).await;
    assert_eq!(
        first.status,
        200,
        "case usable: the first part must be served, got {} with body {:?}",
        first.status,
        text(&first)
    );
    let first_etag = first
        .header("etag")
        .expect("a served part write must report an ETag");

    let (turned_off, payload) = kms(&router, "DisableKey", &json!({"KeyId": key_id})).await;
    assert_eq!(
        turned_off, 200,
        "case disabled: disabling the key must succeed, got {turned_off} with {payload}"
    );
    let (code, message) = kms_envelope_refusal(&router, &key_arn).await;
    let refused = upload_part(&router, name, object_key, &upload_id, 2, BODY).await;
    assert_relay("the key is disabled", "UploadPart", &refused, &code, &message);

    let (turned_on, payload) = kms(&router, "EnableKey", &json!({"KeyId": key_id})).await;
    assert_eq!(
        turned_on, 200,
        "case enabled: enabling the key must succeed, got {turned_on} with {payload}"
    );
    let served = upload_part(&router, name, object_key, &upload_id, 2, BODY).await;
    assert_eq!(
        served.status,
        200,
        "case enabled: the identical part write must be served, got {} with body {:?}",
        served.status,
        text(&served)
    );
    assert_eq!(
        served.header(KEY_ID_HEADER).as_deref(),
        Some(key_arn.as_str()),
        "case enabled: the served part must report the upload's key ARN {key_arn:?}, got {:?}",
        served.header(KEY_ID_HEADER)
    );
    let listed = listed_part_numbers(&router, name, object_key, &upload_id).await;
    assert_eq!(
        listed,
        vec!["1".to_string(), "2".to_string()],
        "case enabled: both parts must be listed once the key seals data keys again, got \
         {listed:?}"
    );

    // And the completion the disabled key refused: served under the restored key, reporting
    // the key the upload was initiated under.
    let completed = complete(&router, name, object_key, &upload_id, &[(1, first_etag)]).await;
    assert_eq!(
        completed.status,
        200,
        "case enabled: the completion must be served, got {} with body {:?}",
        completed.status,
        text(&completed)
    );
    assert_eq!(
        completed.header(KEY_ID_HEADER).as_deref(),
        Some(key_arn.as_str()),
        "case enabled: the completion must report the key ARN {key_arn:?}, got {:?}",
        completed.header(KEY_ID_HEADER)
    );
}
