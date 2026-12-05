// SPDX-License-Identifier: CC0-1.0

//! End-to-end behaviour of the Device Farm **upload** operations and the content store
//! they publish: `CreateUpload`, the `PUT` to the locator it hands back (`Upload$url`),
//! `GetUpload` and `ListUploads`.
//!
//! Every case drives the real wire path through the shared harness in [`crate::projects`]
//! — `POST /` with `X-Amz-Target: DeviceFarm_20150623.<Operation>` for the modelled
//! operations, and a plain `PUT` carrying no credential of its own to the published URL for
//! the content — so what is asserted is what an SDK client plus an HTTP client see. The
//! locator is a presigned Amazon S3 address, so the suites that store content mount the
//! object store beside this service ([`crate::projects::Emulator::with_object_store`]).
//!
//! The rule the tables span: an upload is registered INITIALIZED with a locator of its
//! own, the content stored against that locator is read as the package format the upload's
//! TYPE names, and the outcome of that read becomes the upload's terminal status — so an
//! upload of a type whose content the service does not parse accepts arbitrary bytes, while
//! an app-package type whose content is not that platform's package fails with the
//! `errorCode` of the processing step that could not read it. The rows differ along what
//! the rule generalises over: the upload type (each kind the `UploadType` enum carries),
//! the form of the content (the package, an archive that is not it, bytes that are no
//! archive at all, nothing at all), and the step of the processing that fails.
//!
//! The rule `ListUploads`' own tables span: the report is of the uploads the store holds
//! for the project the request names, in ARN order, one page at a time, narrowed to one
//! `type` when the request names one — and an upload is held by its own ARN, so it outlives
//! the project it was minted under. The rows differ along the upload's type, the number of
//! uploads a project holds (none, several, one page, more than one page), which project
//! holds them, and whether that project is still there.

use std::time::Duration;

use bytes::Bytes;
use serde_json::{json, Value};

use service_com_amazonaws_devicefarm_devicefarm_20150623::state::{
    UPLOADS_PAGE_SIZE, UPLOAD_PROCESSING_SPAN,
};

use crate::projects::{arn_of, error_code, foreign_arn, Emulator, REGION};

/// How often a case asks again for an upload whose processing is still running.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// The emulator's own base URL, which every URL a handler hands out names. The harness
/// here serves on no port, so it is the runtime's unserved base.
const EMULATOR_BASE_URL: &str = ::smithy_server_runtime::UNSERVED_URL_BASE;

/// The bucket this service keeps the content of this Region's uploads in, as the suites
/// address it directly to ask the OWNER of that content about the object.
fn content_bucket() -> String {
    format!(
        "devicefarm-uploads-{}-{}",
        engine::EMULATOR_ACCOUNT_ID,
        REGION.expect("the suite's calls name a Region")
    )
}

/// The query fields a SigV4 query-presigned URL carries, as SigV4 spells them.
///
/// `Upload$url` is documented as "the presigned Amazon S3 URL that was used to store a file
/// using a PUT request", and the signature in it is the whole credential of the write it
/// admits: it is what lets the published locator be followed with no credential of the
/// caller's own, and what makes a locator nobody was handed unusable.
const PRESIGNED_QUERY_FIELDS: [&str; 6] = [
    "X-Amz-Algorithm",
    "X-Amz-Credential",
    "X-Amz-Date",
    "X-Amz-Expires",
    "X-Amz-SignedHeaders",
    "X-Amz-Signature",
];

/// A zip container carrying `entries`, written by the same crate the service reads it back
/// with.
fn zip_of(entries: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, body) in entries {
        writer
            .start_file(*name, zip::write::SimpleFileOptions::default())
            .expect("the entry name is a plain relative path");
        std::io::Write::write_all(&mut writer, body).expect("writing to a Vec");
    }
    writer
        .finish()
        .expect("finishing a zip in memory")
        .into_inner()
}

/// A file in Android's binary-XML form, which is what an application package carries its
/// manifest as: the platform's resource-chunk framing (chunk type 0x0003 for an XML
/// document, an 8-byte header, then the file size) followed by `body`.
fn android_binary_xml(body: &[u8]) -> Vec<u8> {
    let size = u32::try_from(8 + body.len()).expect("the test manifest is small");
    let mut manifest = vec![0x03, 0x00, 0x08, 0x00];
    manifest.extend_from_slice(&size.to_le_bytes());
    manifest.extend_from_slice(body);
    manifest
}

/// An Android application package: a zip container whose `AndroidManifest.xml` is in the
/// binary-XML form `aapt debug badging` reads.
fn apk() -> Vec<u8> {
    zip_of(&[
        ("AndroidManifest.xml", android_binary_xml(b"com.example.app")),
        ("classes.dex", b"dex\n035\0".to_vec()),
    ])
}

/// An iOS application archive: a zip container carrying one app bundle under `Payload/`.
fn ipa() -> Vec<u8> {
    zip_of(&[
        ("Payload/Demo.app/Info.plist", b"bplist00".to_vec()),
        ("Payload/Demo.app/Demo", b"\xcf\xfa\xed\xfe".to_vec()),
    ])
}

/// A zip container that is no platform package: the shape a test package has.
fn test_package() -> Vec<u8> {
    zip_of(&[
        ("tests/test_smoke.py", b"def test_smoke():\n    assert True\n".to_vec()),
        ("requirements.txt", b"pytest\n".to_vec()),
    ])
}

/// A zip container whose `AndroidManifest.xml` is a TEXT document rather than Android's
/// binary XML — a file of the right name that is not a manifest.
fn zip_with_text_manifest() -> Vec<u8> {
    zip_of(&[(
        "AndroidManifest.xml",
        br#"<?xml version="1.0"?><manifest package="com.example.app"/>"#.to_vec(),
    )])
}

/// Bytes that are no archive at all.
fn not_an_archive() -> Vec<u8> {
    b"this is not a zip container, it is just some bytes".to_vec()
}

/// The `upload` object of a successful `CreateUpload`/`GetUpload` answer.
async fn upload_of(emu: &Emulator, op: &str, request: &Value) -> Value {
    let (status, response) = emu.call(op, REGION, request).await;
    assert_eq!(
        status, 200,
        "case {op} {request}: expected 200, got {status:?} with {response}"
    );
    response["upload"].clone()
}

/// One row of the processing table: what is uploaded, and what the service reports once it
/// has read it.
struct Row {
    case: &'static str,
    upload_type: &'static str,
    name: &'static str,
    content: Vec<u8>,
    /// The terminal status the content puts the upload in.
    status: &'static str,
    /// The `errorCode` the metadata document carries, for a row that fails.
    error_code: Option<String>,
}

/// CreateUpload registers an upload with a locator of its own, the content stored against
/// that locator is read as the package format the upload's type names, and GetUpload
/// reports the outcome of that read — the whole published workflow, end to end.
#[tokio::test]
async fn uploaded_content_is_processed_against_the_format_its_type_names() {
    let emu = Emulator::with_object_store();
    let project_arn = arn_of(&emu.create(&json!({ "name": "upload-processing" })).await);

    let rows: Vec<Row> = vec![
        Row {
            case: "an APK uploaded as an Android app",
            upload_type: "ANDROID_APP",
            name: "demo.apk",
            content: apk(),
            status: "SUCCEEDED",
            error_code: None,
        },
        Row {
            case: "a zip carrying no manifest uploaded as an Android app",
            upload_type: "ANDROID_APP",
            name: "demo.apk",
            content: test_package(),
            status: "FAILED",
            error_code: Some("ANDROID_APP_AAPT_DEBUG_BADGING_FAILED".to_string()),
        },
        Row {
            case: "a zip whose manifest is text, not binary XML, as an Android app",
            upload_type: "ANDROID_APP",
            name: "demo.apk",
            content: zip_with_text_manifest(),
            status: "FAILED",
            error_code: Some("ANDROID_APP_AAPT_DEBUG_BADGING_FAILED".to_string()),
        },
        Row {
            case: "bytes that are no archive uploaded as an Android app",
            upload_type: "ANDROID_APP",
            name: "demo.apk",
            content: not_an_archive(),
            status: "FAILED",
            error_code: Some("ANDROID_APP_UNZIP_FAILED".to_string()),
        },
        Row {
            case: "an IPA uploaded as an iOS app",
            upload_type: "IOS_APP",
            name: "demo.ipa",
            content: ipa(),
            status: "SUCCEEDED",
            error_code: None,
        },
        Row {
            case: "an APK uploaded as an iOS app",
            upload_type: "IOS_APP",
            name: "demo.ipa",
            content: apk(),
            status: "FAILED",
            error_code: Some("IOS_APP_PLIST_FILE_NOT_FOUND".to_string()),
        },
        Row {
            case: "bytes that are no archive uploaded as an iOS app",
            upload_type: "IOS_APP",
            name: "demo.ipa",
            content: not_an_archive(),
            status: "FAILED",
            error_code: Some("IOS_APP_UNZIP_FAILED".to_string()),
        },
        Row {
            case: "a zip archive uploaded as an Appium test package",
            upload_type: "APPIUM_PYTHON_TEST_PACKAGE",
            name: "tests.zip",
            content: test_package(),
            status: "SUCCEEDED",
            error_code: None,
        },
        Row {
            case: "bytes that are no archive uploaded as an Appium test package",
            upload_type: "APPIUM_PYTHON_TEST_PACKAGE",
            name: "tests.zip",
            content: not_an_archive(),
            status: "FAILED",
            error_code: Some("APPIUM_PYTHON_TEST_PACKAGE_UNZIP_FAILED".to_string()),
        },
        Row {
            case: "bytes that are no archive uploaded as an instrumentation test package",
            upload_type: "INSTRUMENTATION_TEST_PACKAGE",
            name: "tests.zip",
            content: not_an_archive(),
            status: "FAILED",
            error_code: Some("INSTRUMENTATION_TEST_PACKAGE_UNZIP_FAILED".to_string()),
        },
        Row {
            case: "arbitrary data uploaded as external data",
            upload_type: "EXTERNAL_DATA",
            name: "fixtures.zip",
            content: not_an_archive(),
            status: "SUCCEEDED",
            error_code: None,
        },
        Row {
            case: "no content at all uploaded as external data",
            upload_type: "EXTERNAL_DATA",
            name: "fixtures.zip",
            content: Vec::new(),
            status: "SUCCEEDED",
            error_code: None,
        },
        Row {
            case: "a test spec document",
            upload_type: "APPIUM_PYTHON_TEST_SPEC",
            name: "spec.yml",
            content: b"version: 0.1\nphases:\n  test:\n    commands:\n      - pytest\n".to_vec(),
            status: "SUCCEEDED",
            error_code: None,
        },
    ];

    // PHASE 1 — every upload is registered INITIALIZED, with its own ARN and locator, and
    // reads back identically.
    let mut registered: Vec<(String, String)> = Vec::new();
    for row in &rows {
        let created = upload_of(
            &emu,
            "CreateUpload",
            &json!({
                "projectArn": project_arn,
                "name": row.name,
                "type": row.upload_type,
                "contentType": "application/octet-stream"
            }),
        )
        .await;
        let arn = arn_of(&created);
        assert_eq!(
            created["status"],
            json!("INITIALIZED"),
            "case {:?}: a registered upload has no content yet, got {}",
            row.case,
            created["status"]
        );
        for (member, expected) in [
            ("name", json!(row.name)),
            ("type", json!(row.upload_type)),
            ("contentType", json!("application/octet-stream")),
            ("category", json!("PRIVATE")),
            ("metadata", Value::Null),
            ("message", Value::Null),
        ] {
            assert_eq!(
                created[member], expected,
                "case {:?}: expected {member} {expected}, got {}",
                row.case, created[member]
            );
        }
        assert!(
            created["created"].is_number(),
            "case {:?}: expected a created timestamp, got {}",
            row.case,
            created["created"]
        );
        let url = created["url"]
            .as_str()
            .unwrap_or_else(|| panic!("case {:?}: expected a content URL, got {created}", row.case))
            .to_string();
        let bucket = content_bucket();
        assert!(
            url.starts_with(&format!("{EMULATOR_BASE_URL}/{bucket}/")),
            "case {:?}: expected a presigned Amazon S3 address of this upload's own object, \
             in the bucket this service keeps upload content in ({bucket}), got {url:?}",
            row.case
        );
        for field in PRESIGNED_QUERY_FIELDS {
            assert!(
                url.contains(&format!("{field}=")),
                "case {:?}: expected the presigned locator to carry {field}, got {url:?}",
                row.case
            );
        }
        // The round trip: GetUpload reports the persisted record, byte for byte.
        let read_back = upload_of(&emu, "GetUpload", &json!({ "arn": arn })).await;
        assert_eq!(
            read_back, created,
            "case {:?}: expected GetUpload to return {created}, got {read_back}",
            row.case
        );
        registered.push((arn, url));
    }

    // Two uploads of the same name in the same project are different resources.
    let arns: std::collections::BTreeSet<&String> =
        registered.iter().map(|(arn, _url)| arn).collect();
    assert_eq!(
        arns.len(),
        registered.len(),
        "expected one fresh ARN per upload, got {} for {} uploads",
        arns.len(),
        registered.len()
    );
    let urls: std::collections::BTreeSet<&String> =
        registered.iter().map(|(_arn, url)| url).collect();
    assert_eq!(
        urls.len(),
        registered.len(),
        "expected one locator per upload, got {} for {} uploads",
        urls.len(),
        registered.len()
    );

    // PHASE 2 — the content is stored against each locator, which takes the upload into
    // processing. Asserted for every row before any of them is polled, so the span is
    // spent once for the whole table.
    for (row, (arn, url)) in rows.iter().zip(&registered) {
        let (status, body) = emu.request_url("PUT", url, row.content.clone(), None).await;
        assert_eq!(
            status,
            200,
            "case {:?}: expected the published locator to accept the content with 200, got \
             {status:?} with {:?}",
            row.case,
            String::from_utf8_lossy(&body)
        );
        let processing = upload_of(&emu, "GetUpload", &json!({ "arn": arn })).await;
        assert_eq!(
            processing["status"],
            json!("PROCESSING"),
            "case {:?}: an upload whose content has just been stored is being read, got {}",
            row.case,
            processing["status"]
        );
    }

    // PHASE 3 — the outcome of reading the content is what the upload reports.
    for (row, (arn, _url)) in rows.iter().zip(&registered) {
        let settled = settled_upload(&emu, arn, row.case).await;
        assert_eq!(
            settled["status"],
            json!(row.status),
            "case {:?}: expected status {}, got {} with {settled}",
            row.case,
            row.status,
            settled["status"]
        );
        match &row.error_code {
            Some(expected) => {
                let metadata = settled["metadata"].as_str().unwrap_or_else(|| {
                    panic!(
                        "case {:?}: expected a metadata document on a failed upload, got \
                         {settled}",
                        row.case
                    )
                });
                let document: Value = serde_json::from_str(metadata).unwrap_or_else(|error| {
                    panic!(
                        "case {:?}: expected the metadata to be a JSON document, got \
                         {metadata:?} ({error})",
                        row.case
                    )
                });
                assert_eq!(
                    document["errorCode"],
                    json!(expected),
                    "case {:?}: expected errorCode {expected}, got {}",
                    row.case,
                    document["errorCode"]
                );
                assert!(
                    settled["message"].as_str().is_some_and(|message| !message.is_empty()),
                    "case {:?}: expected a message about the result, got {}",
                    row.case,
                    settled["message"]
                );
            }
            None => {
                for member in ["metadata", "message"] {
                    assert_eq!(
                        settled[member],
                        Value::Null,
                        "case {:?}: an upload that processed cleanly reports no {member}, got \
                         {}",
                        row.case,
                        settled[member]
                    );
                }
            }
        }
        // A read does not change what a later caller sees.
        let again = upload_of(&emu, "GetUpload", &json!({ "arn": arn })).await;
        assert_eq!(
            again, settled,
            "case {:?}: expected a second read to report {settled}, got {again}",
            row.case
        );
    }
}

/// The upload `arn` once its processing has reached a terminal status, waited for rather
/// than slept through.
async fn settled_upload(emu: &Emulator, arn: &str, case: &str) -> Value {
    let deadline = std::time::Instant::now() + UPLOAD_PROCESSING_SPAN * 20;
    loop {
        let upload = upload_of(emu, "GetUpload", &json!({ "arn": arn })).await;
        let status = upload["status"].as_str().unwrap_or_default().to_string();
        if status == "SUCCEEDED" || status == "FAILED" {
            return upload;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "case {case:?}: expected the processing of the content to reach a terminal \
             status within {:?}, still {status:?}",
            UPLOAD_PROCESSING_SPAN * 20
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Storing content again is a second upload of the same resource: the upload is read
/// afresh, so content that failed the first time can be replaced by content that passes.
#[tokio::test]
async fn storing_content_again_reprocesses_the_upload() {
    let emu = Emulator::with_object_store();
    let project_arn = arn_of(&emu.create(&json!({ "name": "upload-replacement" })).await);
    let created = upload_of(
        &emu,
        "CreateUpload",
        &json!({ "projectArn": project_arn, "name": "demo.apk", "type": "ANDROID_APP" }),
    )
    .await;
    let arn = arn_of(&created);
    let url = created["url"].as_str().expect("a content URL").to_string();

    // (case, content, expected status)
    let attempts: Vec<(&str, Vec<u8>, &str)> = vec![
        ("the first store, of content that is no package", not_an_archive(), "FAILED"),
        ("the second store, of the package itself", apk(), "SUCCEEDED"),
        ("the third store, of a package again", apk(), "SUCCEEDED"),
        ("the fourth store, of a zip that is no package", test_package(), "FAILED"),
    ];
    for (case, content, expected) in attempts {
        let (status, body) = emu.request_url("PUT", &url, content, None).await;
        assert_eq!(
            status,
            200,
            "case {case:?}: expected 200 from the locator, got {status:?} with {:?}",
            String::from_utf8_lossy(&body)
        );
        let settled = settled_upload(&emu, &arn, case).await;
        assert_eq!(
            settled["status"],
            json!(expected),
            "case {case:?}: expected status {expected}, got {settled}"
        );
    }
}

/// Every way an upload request can name something that is not there, or a file name the
/// type cannot carry, is refused with the modelled HTTP 400 — never a 501 and never a 200.
#[tokio::test]
async fn upload_requests_the_service_cannot_serve_are_refused() {
    let emu = Emulator::new();
    let project_arn = arn_of(&emu.create(&json!({ "name": "upload-refusals" })).await);
    let upload_arn = arn_of(
        &upload_of(
            &emu,
            "CreateUpload",
            &json!({ "projectArn": project_arn, "name": "present.zip", "type": "EXTERNAL_DATA" }),
        )
        .await,
    );

    // (case, operation, request, expected error code)
    let cases: Vec<(String, &str, Value, &str)> = vec![
        (
            "CreateUpload for a project ARN no project has".to_string(),
            "CreateUpload",
            json!({
                "projectArn": foreign_arn("project"),
                "name": "orphan.zip",
                "type": "EXTERNAL_DATA"
            }),
            // Registering an upload judges its `projectArn` as an argument, which
            // [`create_upload_refuses_an_unresolvable_project_as_a_bad_argument`] pins over
            // the whole class; the project READ operations are the ones that report a
            // project missing.
            "ArgumentException",
        ),
        (
            "CreateUpload given an upload ARN as the project".to_string(),
            "CreateUpload",
            json!({ "projectArn": upload_arn.clone(), "name": "wrong.zip", "type": "EXTERNAL_DATA" }),
            "ArgumentException",
        ),
        (
            "an Android app whose file name is not an .apk".to_string(),
            "CreateUpload",
            json!({ "projectArn": project_arn, "name": "demo.zip", "type": "ANDROID_APP" }),
            "ArgumentException",
        ),
        (
            "an Android app whose file name has no extension at all".to_string(),
            "CreateUpload",
            json!({ "projectArn": project_arn, "name": "demo", "type": "ANDROID_APP" }),
            "ArgumentException",
        ),
        (
            "an iOS app whose file name is an .apk".to_string(),
            "CreateUpload",
            json!({ "projectArn": project_arn, "name": "demo.apk", "type": "IOS_APP" }),
            "ArgumentException",
        ),
        (
            "a test spec whose file name is neither .yaml nor .yml".to_string(),
            "CreateUpload",
            json!({
                "projectArn": project_arn,
                "name": "spec.zip",
                "type": "APPIUM_PYTHON_TEST_SPEC"
            }),
            "ArgumentException",
        ),
        (
            "a file name carrying a path separator".to_string(),
            "CreateUpload",
            json!({ "projectArn": project_arn, "name": "dir/demo.zip", "type": "EXTERNAL_DATA" }),
            "ArgumentException",
        ),
        (
            "GetUpload for an upload ARN no upload has".to_string(),
            "GetUpload",
            json!({ "arn": foreign_arn("upload") }),
            "NotFoundException",
        ),
        (
            "GetUpload given the owning project's ARN".to_string(),
            "GetUpload",
            json!({ "arn": project_arn }),
            "ArgumentException",
        ),
        (
            "GetUpload given a device-pool ARN".to_string(),
            "GetUpload",
            json!({ "arn": foreign_arn("devicepool") }),
            "ArgumentException",
        ),
    ];

    for (case, op, request, expected_code) in &cases {
        let (status, response) = emu.call(op, REGION, request).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected a 400 refusal, got {status:?} with {response}"
        );
        assert_eq!(
            error_code(&response),
            *expected_code,
            "case {case:?}: expected {expected_code}, got {response}"
        );
    }

    // The accept half of the same rule: each documented extension, and the types whose
    // file name the service does not constrain (which the recording shows AWS serving) —
    // so the refusals above are a per-type rule and not a blanket one.
    for (case, upload_type, name) in [
        ("an Android app under its .apk name", "ANDROID_APP", "demo.apk"),
        ("an iOS app under its .ipa name", "IOS_APP", "demo.ipa"),
        ("a test spec under a .yml name", "APPIUM_PYTHON_TEST_SPEC", "spec.yml"),
        ("a test spec under a .yaml name", "APPIUM_PYTHON_TEST_SPEC", "spec.yaml"),
        (
            "a test package under a .zip name",
            "APPIUM_PYTHON_TEST_PACKAGE",
            "tests.zip",
        ),
        (
            "a test package under a name that is not a .zip",
            "APPIUM_PYTHON_TEST_PACKAGE",
            "tests.tar",
        ),
        ("external data under a .zip name", "EXTERNAL_DATA", "fixtures.zip"),
        (
            "external data under a name that is not a .zip",
            "EXTERNAL_DATA",
            "fixtures.bin",
        ),
        ("a web app under a name that is not a .zip", "WEB_APP", "site.tar"),
    ] {
        let created = upload_of(
            &emu,
            "CreateUpload",
            &json!({ "projectArn": project_arn, "name": name, "type": upload_type }),
        )
        .await;
        assert_eq!(
            created["name"],
            json!(name),
            "case {case:?}: expected the name {name} to be registered, got {created}"
        );
    }

    // The refused calls changed nothing: the one upload created first still reads back.
    let present = upload_of(&emu, "GetUpload", &json!({ "arn": upload_arn })).await;
    assert_eq!(
        present["name"],
        json!("present.zip"),
        "case the surviving upload after every refusal: expected name \"present.zip\", got \
         {present}"
    );
}

/// The base URL the authenticating emulator below publishes and signs its locators for;
/// its host is what a presigned signature covers.
const SIGNED_BASE: &str = "https://devicefarm-presigned.invalid";

/// The signing name this service verifies a request under (OPERATIONS.md, "Wire protocol").
const SIGNING_NAME: &str = "devicefarm";

/// One emulator that VERIFIES every request signature — the `--auth on` path the emulator
/// boots in, and the only one under which a presigned locator is a credential at all — with
/// the object store that serves the locator mounted beside this service on the same engine.
fn authenticating_emulator() -> ::smithy_server_runtime::MultiServiceRouter {
    let engine = std::sync::Arc::new(engine::InMemoryEngine::new());
    let mut router = ::smithy_server_runtime::MultiServiceRouter::new();
    router.set_request_authentication(true);
    router.set_url_base(
        ::smithy_server_runtime::EndpointUrl::parse(SIGNED_BASE).expect("the base URL parses"),
    );
    router.register_service(
        service_com_amazonaws_devicefarm_devicefarm_20150623::EmulatedService::new(
            std::sync::Arc::clone(&engine),
        ),
    );
    router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(engine));
    router
}

/// One control-plane call, SigV4-signed with the keys this emulator process publishes by the
/// workspace's own signer, so the authenticating emulator serves it.
async fn signed_call(
    router: &::smithy_server_runtime::MultiServiceRouter,
    op: &str,
    body: &Value,
) -> (u16, Value) {
    let keys = ::emulator_server::request_authentication::SigV4Authenticator::for_this_process();
    let mut request = ::http::Request::builder()
        .method("POST")
        .uri(format!("{SIGNED_BASE}/"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("DeviceFarm_20150623.{op}"))
        .body(body.to_string().into_bytes())
        .expect("the test request is well formed");
    ::service_common::in_process_sigv4::sign_in_process_request_as(
        &mut request,
        SIGNING_NAME,
        REGION.expect("the suite names a Region"),
        &keys.access_key_id,
        &keys.secret_access_key,
    )
    .await
    .expect("the test request must sign");
    let (parts, body) = request.into_parts();
    let response = router
        .dispatch(::http::Request::from_parts(parts, Bytes::from(body)))
        .await;
    let status = response.status().as_u16();
    let payload = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, payload)
}

/// Follow `url` the way a client follows a presigned address: at the address it names, with
/// `headers` of its own and no credential beyond the presigned query the URL already holds.
async fn follow(
    router: &::smithy_server_runtime::MultiServiceRouter,
    method: &str,
    url: &str,
    headers: &[(&str, &str)],
    body: Vec<u8>,
) -> (u16, Vec<u8>) {
    let authority = url
        .split_once("://")
        .and_then(|(_scheme, rest)| rest.split('/').next())
        .unwrap_or_default()
        .to_string();
    let mut builder = ::http::Request::builder()
        .method(method)
        .uri(url)
        .header("host", authority);
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    let request = builder
        .body(Bytes::from(body))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    (response.status().as_u16(), response.body().to_vec())
}

/// Register one upload of `project_arn` on the authenticating emulator and answer the
/// locator its create published.
async fn signed_upload_locator(
    router: &::smithy_server_runtime::MultiServiceRouter,
    project_arn: &str,
    name: &str,
    upload_type: &str,
    case: &str,
) -> (String, String) {
    let (status, created) = signed_call(
        router,
        "CreateUpload",
        &json!({ "projectArn": project_arn, "name": name, "type": upload_type }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateUpload must be served, got {status} with {created}"
    );
    let upload = &created["upload"];
    let arn = upload["arn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: a created upload carries an arn, got {upload}"))
        .to_string();
    let url = upload["url"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: a created upload publishes a locator: {upload}"))
        .to_string();
    (arn, url)
}

/// RULE: a locator this service presigned is honoured on the first `PUT` that follows it —
/// answered 200 with an empty body, whatever media type the caller declares and whatever
/// body it sends — because a presigned write binds no header and commits to no payload; and
/// the signature in it is the whole credential of that write, so the same address without it,
/// with it altered, or used for another method, is refused.
///
/// Driven on the emulator that VERIFIES signatures, which is the only configuration in which
/// a published locator is a credential at all. The rows differ along what the rule
/// generalises over: the media type the caller declares (none, the generic one, another) and
/// the size and form of the body.
#[tokio::test]
async fn a_presigned_locator_is_honoured_whatever_body_and_headers_follow_it() {
    let router = authenticating_emulator();
    let (status, project) =
        signed_call(&router, "CreateProject", &json!({ "name": "presigned" })).await;
    assert_eq!(
        status, 200,
        "CreateProject must be served on the authenticating emulator, got {status} with {project}"
    );
    let project_arn = arn_of(&project["project"]);

    // One row of the write table: what the client declares and what it sends.
    struct Write {
        case: &'static str,
        /// The headers the client sends with the `PUT`, none of which the locator bound.
        headers: Vec<(&'static str, &'static str)>,
        body: Vec<u8>,
    }

    let rows: Vec<Write> = vec![
        Write {
            case: "no header of the client's own, a few bytes",
            headers: Vec::new(),
            body: b"sim2real arbitrary payload".to_vec(),
        },
        Write {
            case: "the generic media type an HTTP client declares, a longer body",
            headers: vec![("content-type", "application/octet-stream")],
            body: b"EXTERNAL_DATA payload line\n".repeat(16),
        },
        Write {
            case: "another media type the locator never bound",
            headers: vec![("content-type", "text/plain")],
            body: b"any bytes are valid EXTERNAL_DATA".to_vec(),
        },
        Write {
            case: "a zip archive as the body",
            headers: vec![("content-type", "application/zip")],
            body: test_package(),
        },
    ];

    let mut stored: Vec<(&str, String)> = Vec::new();
    for Write {
        case,
        headers,
        body,
    } in &rows
    {
        let (arn, url) =
            signed_upload_locator(&router, &project_arn, "fixtures.dat", "EXTERNAL_DATA", case)
                .await;
        let (status, answered) = follow(&router, "PUT", &url, headers, body.clone()).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the locator this service signed must be honoured, got {status} \
             with {:?}",
            String::from_utf8_lossy(&answered)
        );
        assert!(
            answered.is_empty(),
            "case {case:?}: a stored write answers an empty body, got {:?}",
            String::from_utf8_lossy(&answered)
        );
        stored.push((case, arn));
    }

    // The content really reached the store: the upload leaves INITIALIZED and settles on the
    // outcome of reading it, which arbitrary bytes satisfy.
    for (case, arn) in &stored {
        let settled = settled_signed_upload(&router, arn, case).await;
        assert_eq!(
            settled["status"],
            json!("SUCCEEDED"),
            "case {case:?}: content the type admits settles SUCCEEDED, got {settled}"
        );
    }

    // The signature is the credential: the same address presented without it, with it
    // altered, or for a method it was not signed for, stores nothing.
    let (arn, url) = signed_upload_locator(
        &router,
        &project_arn,
        "guarded.dat",
        "EXTERNAL_DATA",
        "the guarded locator",
    )
    .await;
    let (address, query) = url
        .split_once('?')
        .expect("a presigned locator carries its query");
    let altered = {
        let digit = |c: char| if c == '0' { '1' } else { '0' };
        let mut parts = query.rsplitn(2, '=');
        let signature = parts.next().unwrap_or_default();
        let head = parts.next().unwrap_or_default();
        let mut chars: Vec<char> = signature.chars().collect();
        if let Some(first) = chars.first_mut() {
            *first = digit(*first);
        }
        format!("{head}={}", chars.into_iter().collect::<String>())
    };

    // (case, method, the address as the client presents it, the status it is answered)
    let refused: Vec<(&str, &str, String, u16)> = vec![
        (
            // An address presented with no credential at all names no service for the
            // router to resolve it by, so nothing claims the request: it is refused before
            // any signature is weighed, and stores nothing either way.
            "no signature at all",
            "PUT",
            address.to_string(),
            404,
        ),
        (
            "one digit of the signature altered",
            "PUT",
            format!("{address}?{altered}"),
            403,
        ),
        (
            "the signed address read instead of written",
            "GET",
            url.clone(),
            403,
        ),
        (
            "the signed address deleted instead of written",
            "DELETE",
            url.clone(),
            403,
        ),
    ];
    for (case, method, target, expected) in &refused {
        let (status, answered) = follow(&router, method, target, &[], b"content".to_vec()).await;
        assert_eq!(
            status, *expected,
            "case {case:?}: expected the write to be refused {expected}, got {status} with {:?}",
            String::from_utf8_lossy(&answered)
        );
    }

    // None of those stored anything: the guarded upload is still waiting for its content.
    let (status, read) = signed_call(&router, "GetUpload", &json!({ "arn": arn })).await;
    assert_eq!(
        status, 200,
        "the guarded upload must still read back, got {status} with {read}"
    );
    assert_eq!(
        read["upload"]["status"],
        json!("INITIALIZED"),
        "case the guarded upload after every refused request: expected INITIALIZED, got {read}"
    );
}

/// The upload `arn` on the authenticating emulator once its processing has reached a
/// terminal status, waited for rather than slept through.
async fn settled_signed_upload(
    router: &::smithy_server_runtime::MultiServiceRouter,
    arn: &str,
    case: &str,
) -> Value {
    let deadline = std::time::Instant::now() + UPLOAD_PROCESSING_SPAN * 20;
    loop {
        let (status, read) = signed_call(router, "GetUpload", &json!({ "arn": arn })).await;
        assert_eq!(
            status, 200,
            "case {case:?}: GetUpload must be served, got {status} with {read}"
        );
        let upload = read["upload"].clone();
        let reported = upload["status"].as_str().unwrap_or_default().to_string();
        if reported == "SUCCEEDED" || reported == "FAILED" {
            return upload;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "case {case:?}: expected the processing of the content to reach a terminal status \
             within {:?}, still {reported:?}",
            UPLOAD_PROCESSING_SPAN * 20
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The uploads a project holds for the `ListUploads` tables: one row per kind of upload the
/// `UploadType` enum carries that `CreateUpload` accepts a name for, with two rows of the
/// same type and name so a report of one type is never a report of one upload.
const UPLOADS_TO_LIST: [(&str, &str, &str); 5] = [
    ("external data", "fixtures.zip", "EXTERNAL_DATA"),
    ("external data again, under the same name", "fixtures.zip", "EXTERNAL_DATA"),
    ("an Android app package", "demo.apk", "ANDROID_APP"),
    ("an iOS app archive", "demo.ipa", "IOS_APP"),
    ("a test spec", "spec.yml", "APPIUM_PYTHON_TEST_SPEC"),
];

/// The `uploads` array and the `nextToken` of a successful `ListUploads` answer.
async fn listed_uploads(emu: &Emulator, request: &Value) -> (Vec<Value>, Option<String>) {
    let (status, response) = emu.call("ListUploads", REGION, request).await;
    assert_eq!(
        status, 200,
        "case ListUploads {request}: expected 200, got {status:?} with {response}"
    );
    let uploads = response["uploads"]
        .as_array()
        .unwrap_or_else(|| {
            panic!("case ListUploads {request}: expected an uploads array, got {response}")
        })
        .clone();
    let token = response["nextToken"].as_str().map(str::to_string);
    (uploads, token)
}

/// Register one upload in `project_arn` and return its ARN.
async fn registered_upload(
    emu: &Emulator,
    project_arn: &str,
    name: &str,
    upload_type: &str,
) -> String {
    arn_of(
        &upload_of(
            emu,
            "CreateUpload",
            &json!({ "projectArn": project_arn, "name": name, "type": upload_type }),
        )
        .await,
    )
}

/// `ListUploads` reports the uploads the store holds for the project its `arn` names — all
/// of them in ARN order, exactly as `GetUpload` reports each one, narrowed to one `type`
/// when the request names one, never another project's, and still after the project that
/// held them has been released; an `arn` the store holds no upload for reports the empty
/// page it has, whether the project holds none, its uploads have been released, its record
/// has been released with them, or the account never held one at all.
#[tokio::test]
async fn list_uploads_reports_the_uploads_of_the_project_it_names() {
    let emu = Emulator::new();
    let project_arn = arn_of(&emu.create(&json!({ "name": "upload-listing" })).await);
    let other_arn = arn_of(&emu.create(&json!({ "name": "upload-listing-neighbour" })).await);
    let empty_arn = arn_of(&emu.create(&json!({ "name": "upload-listing-empty" })).await);

    // A project that holds nothing reports an empty list, never a refusal and never
    // somebody else's uploads.
    let (uploads, token) = listed_uploads(&emu, &json!({ "arn": empty_arn })).await;
    assert!(
        uploads.is_empty() && token.is_none(),
        "case a project holding no uploads: expected an empty page with no nextToken, got \
         {uploads:?} and {token:?}"
    );

    // The uploads of the table, and one upload of a NEIGHBOURING project, so a report of
    // one project can never be a report of the store.
    let mut by_type: std::collections::BTreeMap<&str, Vec<String>> =
        std::collections::BTreeMap::new();
    let mut all: Vec<String> = Vec::new();
    for (case, name, upload_type) in UPLOADS_TO_LIST {
        let arn = registered_upload(&emu, &project_arn, name, upload_type).await;
        assert!(
            !all.contains(&arn),
            "case {case:?}: expected a fresh ARN, got the already-registered {arn:?}"
        );
        by_type.entry(upload_type).or_default().push(arn.clone());
        all.push(arn);
    }
    let neighbour = registered_upload(&emu, &other_arn, "neighbour.zip", "EXTERNAL_DATA").await;
    all.sort();

    // The whole project, in ARN order, each upload identical to what GetUpload reports.
    let (uploads, token) = listed_uploads(&emu, &json!({ "arn": project_arn })).await;
    let listed: Vec<String> = uploads.iter().map(arn_of).collect();
    assert_eq!(
        listed, all,
        "case the whole project: expected the uploads {all:?} in ARN order, got {listed:?}"
    );
    assert_eq!(
        token, None,
        "case the whole project: {} uploads fit one page of {UPLOADS_PAGE_SIZE}, so no \
         nextToken is owed, got {token:?}",
        all.len()
    );
    for upload in &uploads {
        let arn = arn_of(upload);
        let read_back = upload_of(&emu, "GetUpload", &json!({ "arn": arn })).await;
        assert_eq!(
            *upload, read_back,
            "case the listed upload {arn:?}: expected the identical record GetUpload reports \
             ({read_back}), got {upload}"
        );
    }

    // The neighbouring project reports its own upload and nothing else.
    let (uploads, _token) = listed_uploads(&emu, &json!({ "arn": other_arn })).await;
    let listed: Vec<String> = uploads.iter().map(arn_of).collect();
    assert_eq!(
        listed,
        vec![neighbour.clone()],
        "case the neighbouring project: expected only {neighbour:?}, got {listed:?}"
    );

    // `type` narrows the report to the uploads registered under exactly that type. The last
    // row is a type the `UploadType` enum carries that this project holds none of
    // (`smithy_query(query="operation", operation="ListUploads")`: the `type` member's
    // UploadType enum), so the filter is a selection and not a no-op.
    let mut filters: Vec<(&str, Vec<String>)> = by_type
        .iter()
        .map(|(upload_type, arns)| {
            let mut arns = arns.clone();
            arns.sort();
            (*upload_type, arns)
        })
        .collect();
    filters.push(("WEB_APP", Vec::new()));
    for (upload_type, expected) in &filters {
        let (uploads, token) =
            listed_uploads(&emu, &json!({ "arn": project_arn, "type": upload_type })).await;
        let listed: Vec<String> = uploads.iter().map(arn_of).collect();
        assert_eq!(
            listed, *expected,
            "case the type {upload_type:?}: expected {expected:?}, got {listed:?}"
        );
        assert_eq!(
            token, None,
            "case the type {upload_type:?}: expected no nextToken, got {token:?}"
        );
    }

    // A read does not change what a later caller sees.
    let (again, token) = listed_uploads(&emu, &json!({ "arn": project_arn })).await;
    let listed: Vec<String> = again.iter().map(arn_of).collect();
    assert_eq!(
        listed, all,
        "case a second report of the same project: expected {all:?}, got {listed:?}"
    );
    assert_eq!(
        token, None,
        "case a second report of the same project: expected no nextToken, got {token:?}"
    );

    // An upload is held by its own ARN, so releasing the project it was minted under leaves
    // every upload of it exactly where it is — and the report of that project ARN with it.
    let (status, response) = emu
        .call("DeleteProject", REGION, &json!({ "arn": project_arn }))
        .await;
    assert_eq!(
        status, 200,
        "case releasing the project: expected 200, got {status:?} with {response}"
    );
    let (uploads, token) = listed_uploads(&emu, &json!({ "arn": project_arn })).await;
    let listed: Vec<String> = uploads.iter().map(arn_of).collect();
    assert_eq!(
        listed, all,
        "case the project after it was released: expected its uploads {all:?} to be kept, got \
         {listed:?}"
    );
    assert_eq!(
        token, None,
        "case the project after it was released: expected no nextToken, got {token:?}"
    );
    for arn in &all {
        let kept = upload_of(&emu, "GetUpload", &json!({ "arn": arn })).await;
        assert_eq!(
            arn_of(&kept),
            *arn,
            "case the released project's upload {arn:?}: expected GetUpload to keep reporting \
             it, got {kept}"
        );
    }

    // Releasing the uploads themselves leaves the project ARN holding nothing, and a report
    // of what the store holds for an ARN it holds no upload for is the empty page it has:
    // the same answer for a project whose record was released with its uploads and for an
    // ARN this account never held a project of.
    for arn in &all {
        let (status, response) = emu
            .call("DeleteUpload", REGION, &json!({ "arn": arn }))
            .await;
        assert_eq!(
            status, 200,
            "case releasing the upload {arn:?}: expected 200, got {status:?} with {response}"
        );
    }
    for (case, arn) in [
        (
            "a released project whose uploads were released too",
            project_arn.clone(),
        ),
        (
            "a project ARN this account never held",
            foreign_arn("project"),
        ),
    ] {
        let (uploads, token) = listed_uploads(&emu, &json!({ "arn": arn })).await;
        assert!(
            uploads.is_empty() && token.is_none(),
            "case {case}: expected an empty page with no nextToken, got {uploads:?} and \
             {token:?}"
        );
    }

    // None of it touched the neighbouring project's own upload.
    let (uploads, _token) = listed_uploads(&emu, &json!({ "arn": other_arn })).await;
    let listed: Vec<String> = uploads.iter().map(arn_of).collect();
    assert_eq!(
        listed,
        vec![neighbour],
        "case the neighbouring project after every release: expected only its own upload, got \
         {listed:?}"
    );
}

/// `ListUploads` answers one page at a time: a truncated page hands back the upload ARN the
/// next page resumes from, the resumed page continues exactly there, and the pages
/// concatenate to the project's uploads in ARN order with nothing repeated or dropped.
#[tokio::test]
async fn list_uploads_pages_a_project_in_arn_order() {
    let emu = Emulator::new();
    let project_arn = arn_of(&emu.create(&json!({ "name": "upload-paging" })).await);

    // Three uploads past one page, so the second page is a short one and the token of the
    // first is in the middle of the project rather than at its end.
    let beyond = 3;
    let mut all: Vec<String> = Vec::new();
    for index in 0..UPLOADS_PAGE_SIZE + beyond {
        let name = format!("page-{index}.zip");
        all.push(registered_upload(&emu, &project_arn, &name, "EXTERNAL_DATA").await);
    }
    all.sort();

    let (first, token) = listed_uploads(&emu, &json!({ "arn": project_arn })).await;
    let listed: Vec<String> = first.iter().map(arn_of).collect();
    assert_eq!(
        listed,
        all[..UPLOADS_PAGE_SIZE].to_vec(),
        "case the first page: expected {:?}, got {listed:?}",
        &all[..UPLOADS_PAGE_SIZE]
    );
    assert_eq!(
        token.as_deref(),
        Some(all[UPLOADS_PAGE_SIZE].as_str()),
        "case the first page: expected the nextToken to be the ARN the next page resumes \
         from ({:?}), got {token:?}",
        all[UPLOADS_PAGE_SIZE]
    );

    let token = token.expect("a truncated page hands back a token");
    let (second, next) =
        listed_uploads(&emu, &json!({ "arn": project_arn, "nextToken": token })).await;
    let listed: Vec<String> = second.iter().map(arn_of).collect();
    assert_eq!(
        listed,
        all[UPLOADS_PAGE_SIZE..].to_vec(),
        "case the resumed page: expected {:?}, got {listed:?}",
        &all[UPLOADS_PAGE_SIZE..]
    );
    assert_eq!(
        next, None,
        "case the resumed page: the project has no further upload, so no nextToken is owed, \
         got {next:?}"
    );

    // The token names an ARN, not a live record: once that upload is deleted the same token
    // still resumes, from where its ARN sorts.
    let (status, response) = emu
        .call("DeleteUpload", REGION, &json!({ "arn": token }))
        .await;
    assert_eq!(
        status, 200,
        "case releasing the token's upload: expected 200, got {status:?} with {response}"
    );
    let (resumed, next) =
        listed_uploads(&emu, &json!({ "arn": project_arn, "nextToken": token })).await;
    let listed: Vec<String> = resumed.iter().map(arn_of).collect();
    assert_eq!(
        listed,
        all[UPLOADS_PAGE_SIZE + 1..].to_vec(),
        "case a token naming a deleted upload: expected {:?}, got {listed:?}",
        &all[UPLOADS_PAGE_SIZE + 1..]
    );
    assert_eq!(
        next, None,
        "case a token naming a deleted upload: expected no nextToken, got {next:?}"
    );
}

/// Every way a `ListUploads` request can name something it cannot report is refused with
/// the modelled HTTP 400 — an ARN that is not a project's as a bad argument, and a token
/// this operation never issued as a bad argument rather than a page read from an arbitrary
/// point in the store. A well-formed project ARN the store holds no upload for is not one of
/// them: that is the empty page [`list_uploads_reports_the_uploads_of_the_project_it_names`]
/// pins.
#[tokio::test]
async fn list_uploads_requests_the_service_cannot_serve_are_refused() {
    let emu = Emulator::new();
    let project_arn = arn_of(&emu.create(&json!({ "name": "upload-listing-refusals" })).await);
    let upload_arn = registered_upload(&emu, &project_arn, "present.zip", "EXTERNAL_DATA").await;

    // The rows differ along the FORM of the `arn`: the resource type it names, and the form
    // of the resource id a project ARN carries.
    let bad_arns: Vec<(&str, String)> = vec![
        ("an upload ARN", upload_arn.clone()),
        ("a device-pool ARN", foreign_arn("devicepool")),
        ("a network-profile ARN", foreign_arn("networkprofile")),
        (
            "a project ARN with an empty resource id",
            format!(
                "arn:aws:devicefarm:us-west-2:{}:project:",
                engine::EMULATOR_ACCOUNT_ID
            ),
        ),
        (
            "a project ARN carrying another resource's id after a separator",
            format!(
                "arn:aws:devicefarm:us-west-2:{}:project:0f0f0f0f-project/0b0b0b0b-resource",
                engine::EMULATOR_ACCOUNT_ID
            ),
        ),
    ];
    for (case, arn) in &bad_arns {
        let (status, response) = emu.call("ListUploads", REGION, &json!({ "arn": arn })).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected a 400 refusal, got {status:?} with {response}"
        );
        assert_eq!(
            error_code(&response),
            "ArgumentException",
            "case {case:?}: expected ArgumentException, got {response}"
        );
        let expected = format!("Invalid arn {arn}");
        assert_eq!(
            response["message"].as_str(),
            Some(expected.as_str()),
            "case {case:?}: expected the message {expected:?}, got {:?}",
            response["message"]
        );
    }

    // The rows differ along the FORM of the token. The model constrains `PaginationToken` to
    // length 4..1024, so every row is at least four characters and therefore reaches the
    // handler rather than the framework's length check.
    let bad_tokens: Vec<(&str, String)> = vec![
        ("not an ARN at all", "page-2".to_string()),
        ("the project's own ARN", project_arn.clone()),
        ("another Device Farm resource type", foreign_arn("devicepool")),
        (
            "an upload ARN with an empty resource id",
            format!(
                "arn:aws:devicefarm:us-west-2:{}:upload:",
                engine::EMULATOR_ACCOUNT_ID
            ),
        ),
        (
            "another service's ARN",
            format!("arn:aws:iam::{}:role/SomeRole", engine::EMULATOR_ACCOUNT_ID),
        ),
        ("an opaque base64-looking token", "eyJhIjoxfQ==".to_string()),
    ];
    for (case, token) in &bad_tokens {
        let (status, response) = emu
            .call(
                "ListUploads",
                REGION,
                &json!({ "arn": project_arn, "nextToken": token }),
            )
            .await;
        assert_eq!(
            status, 400,
            "case the token {case:?}: expected a 400 refusal, got {status:?} with {response}"
        );
        assert_eq!(
            error_code(&response),
            "ArgumentException",
            "case the token {case:?}: expected ArgumentException, got {response}"
        );
    }

    // A value the modelled `UploadType` enum does not carry is refused before the handler
    // runs, never answered with a page.
    let (status, response) = emu
        .call(
            "ListUploads",
            REGION,
            &json!({ "arn": project_arn, "type": "NOT_AN_UPLOAD_TYPE" }),
        )
        .await;
    assert_eq!(
        status, 400,
        "case a type the UploadType enum does not carry: expected a 400 refusal, got \
         {status:?} with {response}"
    );

    // Every refusal left the project exactly as it was: its one upload still reports.
    let (uploads, token) = listed_uploads(&emu, &json!({ "arn": project_arn })).await;
    let listed: Vec<String> = uploads.iter().map(arn_of).collect();
    assert_eq!(
        listed,
        vec![upload_arn.clone()],
        "case the project after every refusal: expected only {upload_arn:?}, got {listed:?}"
    );
    assert_eq!(
        token, None,
        "case the project after every refusal: expected no nextToken, got {token:?}"
    );
}

/// The modelled bounds on `CreateUploadInput$projectArn`, from
/// `smithy_query(query="operation", operation="CreateUpload")`: the member targets
/// `AmazonResourceName`, `@length` min 32 max 1011, `@pattern ^arn:aws:devicefarm:.+$`. An
/// ARN at either bound satisfies the model and therefore reaches the handler, so both are
/// rows below.
const PROJECT_ARN_MIN_LENGTH: usize = 32;

/// The other end of that range.
const PROJECT_ARN_MAX_LENGTH: usize = 1011;

/// Device Farm's `ArgumentException` message for a `CreateUpload` whose `projectArn` answers
/// to no project. Spelled out here as a literal, deliberately: this suite is what pins the
/// wording, so it may not ask the implementation (or a helper the implementation shares)
/// what it is.
fn expected_invalid_project_arn_message(arn: &str) -> String {
    format!("Invalid Project arn: {arn}.")
}

/// A well-formed Device Farm project ARN — the resource id of a project stands alone — in
/// `region` under `account`.
fn project_arn_of(region: &str, account: &str, id: &str) -> String {
    format!("arn:aws:devicefarm:{region}:{account}:project:{id}")
}

/// The file names and types the rows cycle through, so no single upload type or file name is
/// what the refusal is keyed to. Each pair is one `CreateUpload` would accept for a project
/// that IS there.
const ACCEPTED_NAME_TYPES: [(&str, &str); 5] = [
    ("orphan.zip", "EXTERNAL_DATA"),
    ("demo.apk", "ANDROID_APP"),
    ("demo.ipa", "IOS_APP"),
    ("spec.yaml", "APPIUM_PYTHON_TEST_SPEC"),
    ("suite.zip", "APPIUM_PYTHON_TEST_PACKAGE"),
];

/// RULE: `CreateUpload` judges its `projectArn` as an ARGUMENT — a well-formed project ARN
/// that answers to no project this emulator holds is refused with HTTP 400
/// `ArgumentException` and the message `Invalid Project arn: <arn>.`, the ARN echoed byte for
/// byte from the request's own member — whatever form that ARN takes and however it came to
/// resolve to nothing, while the operations that address a project RECORD keep reporting its
/// absence as `NotFoundException`.
///
/// The rows differ along what the rule generalises over: how the ARN came to resolve to
/// nothing (a project this emulator minted and then released, and one it never held), the
/// ARN's Region, account, and the shape, case and length of its resource id (both ends of
/// the modelled length range), and the file name and type the refused create names.
#[tokio::test]
async fn create_upload_refuses_an_unresolvable_project_as_a_bad_argument() {
    let emu = Emulator::new();
    let account = engine::EMULATOR_ACCOUNT_ID;
    let region = REGION.expect("the suite's calls name a Region");

    // A live project holding an upload, so no refusal below can be a refusal of an empty
    // store, and so the state the refusals must leave alone is there to check.
    let live_project = arn_of(&emu.create(&json!({ "name": "upload-into-a-live-project" })).await);
    let live_upload = registered_upload(&emu, &live_project, "present.zip", "EXTERNAL_DATA").await;

    // A project this emulator really minted, then released: its ARN is the emulator's own
    // text rather than this suite's, and the upload registered under it outlives it.
    let released_project = arn_of(&emu.create(&json!({ "name": "released-project" })).await);
    let survivor =
        registered_upload(&emu, &released_project, "survivor.zip", "EXTERNAL_DATA").await;
    let (status, response) = emu
        .call("DeleteProject", REGION, &json!({ "arn": released_project }))
        .await;
    assert_eq!(
        status, 200,
        "case releasing the project: expected DeleteProject to answer 200, got {status:?} with \
         {response}"
    );

    // Well-formed project ARNs that answer to no project, one row per form the rule
    // generalises over.
    let frame = project_arn_of(region, account, "").len();
    // An ARN exactly at the modelled MINIMUM length: the frame this emulator's own Region and
    // account give an ARN is already longer than 32, so the row shortens both tokens — the
    // model constrains the member by length and by `^arn:aws:devicefarm:.+$` only, so an ARN
    // with short tokens reaches the handler just the same.
    let short_frame = project_arn_of("u", "1", "");
    let shortest = project_arn_of(
        "u",
        "1",
        &"a".repeat(
            PROJECT_ARN_MIN_LENGTH
                .saturating_sub(short_frame.len())
                .max(1),
        ),
    );
    assert_eq!(
        shortest.len(),
        PROJECT_ARN_MIN_LENGTH,
        "case the minimum-length row: expected an ARN of exactly {PROJECT_ARN_MIN_LENGTH} \
         characters, got {shortest:?}"
    );
    let mut arns: Vec<(String, String)> = vec![
        (
            "a project this emulator minted and then released".to_string(),
            released_project.clone(),
        ),
        (
            "a uuid-shaped id in the request's own Region".to_string(),
            project_arn_of(region, account, "11111111-2222-3333-4444-555555555555"),
        ),
        (
            "another Region".to_string(),
            project_arn_of("eu-central-1", account, "0123456789abcdef-absent"),
        ),
        (
            "another account".to_string(),
            project_arn_of(region, "210987654321", "0123456789abcdef-absent"),
        ),
        (
            "an UPPER-CASE id, which no normalisation may fold".to_string(),
            project_arn_of(region, account, "ABCDEF0123456789-ABSENT"),
        ),
        (
            "an id of the shape this emulator's own minting gives it".to_string(),
            project_arn_of(region, account, "000000000000000f-absent"),
        ),
        (
            format!("an ARN exactly at the modelled minimum length of {PROJECT_ARN_MIN_LENGTH}"),
            shortest,
        ),
        (
            format!("an ARN exactly at the modelled maximum length of {PROJECT_ARN_MAX_LENGTH}"),
            project_arn_of(region, account, &"b".repeat(PROJECT_ARN_MAX_LENGTH - frame)),
        ),
    ];
    // One more absence: a project ARN whose id is the LIVE project's with another suffix, so
    // a prefix match on a project that IS there cannot serve it.
    arns.push((
        "the live project's id with a suffix of its own".to_string(),
        format!("{live_project}-not-the-live-one"),
    ));

    for (row, (form, arn)) in arns.iter().enumerate() {
        let (name, upload_type) = ACCEPTED_NAME_TYPES[row % ACCEPTED_NAME_TYPES.len()];
        let case = format!("CreateUpload of a {upload_type} named {name:?} against {form}");

        let (status, response) = emu
            .call(
                "CreateUpload",
                REGION,
                &json!({ "projectArn": arn, "name": name, "type": upload_type }),
            )
            .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status:?} with {response}"
        );
        assert_eq!(
            error_code(&response),
            "ArgumentException",
            "case {case:?}: expected ArgumentException, got {response}"
        );
        let expected = expected_invalid_project_arn_message(arn);
        assert_eq!(
            response["message"].as_str(),
            Some(expected.as_str()),
            "case {case:?}: expected the message {expected:?}, got {:?}",
            response["message"]
        );
        assert!(
            response["upload"].is_null(),
            "case {case:?}: expected no upload in the refusal, got {response}"
        );
    }

    // The contrasting wording the same ARN gets from the operation that addresses the project
    // RECORD: its absence, not a bad argument.
    let (status, response) = emu
        .call("GetProject", REGION, &json!({ "arn": released_project }))
        .await;
    assert_eq!(
        status, 400,
        "case GetProject on the released project: expected HTTP 400, got {status:?} with \
         {response}"
    );
    assert_eq!(
        error_code(&response),
        "NotFoundException",
        "case GetProject on the released project: expected NotFoundException, got {response}"
    );
    let expected = format!("No project was found for arn {released_project}");
    assert_eq!(
        response["message"].as_str(),
        Some(expected.as_str()),
        "case GetProject on the released project: expected the message {expected:?}, got {:?}",
        response["message"]
    );

    // No refused create left an upload behind: the released project still holds exactly the
    // upload registered before it was released, that upload still reads back, and the live
    // project still holds exactly its own.
    for (case, project, expected_arn) in [
        ("the released project", &released_project, &survivor),
        ("the live project", &live_project, &live_upload),
    ] {
        let (uploads, token) = listed_uploads(&emu, &json!({ "arn": project })).await;
        let listed: Vec<String> = uploads.iter().map(arn_of).collect();
        assert_eq!(
            listed,
            vec![expected_arn.clone()],
            "case {case} after every refusal: expected only {expected_arn:?}, got {listed:?}"
        );
        assert_eq!(
            token, None,
            "case {case} after every refusal: expected no nextToken, got {token:?}"
        );
    }
    let read_back = upload_of(&emu, "GetUpload", &json!({ "arn": survivor })).await;
    assert_eq!(
        read_back["arn"].as_str(),
        Some(survivor.as_str()),
        "case the surviving upload after every refusal: expected arn {survivor:?}, got {read_back}"
    );
}
