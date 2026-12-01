// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the REGION the Amazon S3 bucket a deployment package or a layer
//! archive is read out of lives in.
//!
//! The RULE asserted here, over a table of Regions and over each of the three writes that
//! store such a package: **Amazon S3 serves a bucket only through the endpoint of the Region
//! the bucket is in, and Lambda reads the package in the Region the package is being written
//! in — so a location naming a bucket in ANY other Region is a read Amazon S3 will not serve
//! at all, whatever the bucket holds under the key, and the write is refused
//! `InvalidParameterValueException` (HTTP 400) reporting Amazon S3's `PermanentRedirect` and
//! the sentence naming the Region the bucket IS in, with nothing stored.** The redirect is
//! about the BUCKET, so it is answered ahead of anything about the key, and the Amazon S3 API
//! it names is the one the read would have been made with — the versioned one for a location
//! that pins an object version.
//!
//! Why it matters: a client that stages its archive in the wrong Region is told so by the call
//! AWS refuses, instead of ending up with a function or a layer version that exists and has no
//! usable content.
//!
//! The rows differ along what the rule generalises over: WHICH Region the bucket is in (the one
//! the unspecified location constraint stands for, and three others of different shapes),
//! whether the bucket holds an object under the named key at all, whether the location pins an
//! object version, and which write names the location (`PublishLayerVersion`, `CreateFunction`,
//! `UpdateFunctionCode`).
//!
//! Every expected value is computed here — from the Region the row creates the bucket in and
//! from the wording Amazon S3 publishes for that refusal — never read back out of the answer
//! being checked. Amazon S3 is mounted beside Lambda on one engine (the harness
//! [`crate::s3_package_source`] publishes), and every bucket and object here is created through
//! Amazon S3's own `CreateBucket`/`PutObject`, each addressed to the endpoint of the Region its
//! bucket lives in.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::function_lifecycle::{
    create_function, json_call, make_activation_due, Answer, REGION, ROLE,
};
use crate::s3_package_source::{
    archive_bytes, digest_of, emulator, get_layer_version, list_layer_versions, member, message,
    publish_layer_version,
};

/// The error code every refusal in this suite carries, and its status:
/// `InvalidParameterValueException`'s own `httpError`
/// (`smithy_query(query="operation",operation="PublishLayerVersion,CreateFunction,UpdateFunctionCode")`).
const INVALID_PARAMETER: &str = "InvalidParameterValueException";
const REFUSAL_STATUS: u16 = 400;

/// The Region a bucket created with NO location constraint is in: "if you don't specify a
/// Region, the bucket is created in the US East (N. Virginia) Region (us-east-1) by default"
/// (`CreateBucketConfiguration$LocationConstraint`) — which is the Region this harness signs
/// every Lambda call for ([`REGION`]), so a bucket created that way is the control.
const DEFAULT_LOCATION_REGION: &str = "us-east-1";

/// The XML namespace an Amazon S3 request payload carries.
const XMLNS: &str = "http://s3.amazonaws.com/doc/2006-03-01/";

/// An `S3ObjectVersion` of the documented form, for the row whose location PINS one: the read
/// is redirected for the bucket before any version is looked up, so what the id names is never
/// reached — only WHICH Amazon S3 API the read would have been made with.
const PINNED_OBJECT_VERSION: &str = "3HL4kqtJlcpXroDTDmjVBH40Nrjfkd";

/// The sentence Amazon S3 answers a read of a bucket that is not in the Region the read was
/// made in: its `PermanentRedirect` error response, whose message names the Region the bucket
/// resides in and the Region the request has to be retried in. Spelled here rather than taken
/// from the emulator's own constants, so this suite pins AWS's wording and not the
/// implementation's.
fn redirect_sentence(bucket_region: &str) -> String {
    format!(
        "The bucket is in this region: {bucket_region}. Please use this region to retry the \
         request"
    )
}

/// The sentence a write is refused with for an object Amazon S3 answered `code`/`message`
/// about: fixed text around the Amazon S3 API the read was made with, the code it classified
/// the refusal under and the message it worded.
fn refusal(call: &str, code: &str, message: &str) -> String {
    format!("Error occurred while {call}. S3 Error Code: {code}. S3 Error Message: {message}")
}

/// The whole refusal a write naming a bucket in `bucket_region` earns, for a location that
/// pins an object version or not.
fn cross_region_refusal(bucket_region: &str, pinned: bool) -> String {
    // The Amazon S3 API the read performs: pinning a version reads that one stored version
    // ("to retrieve a specific version, you must use the versionId subresource", `GetObject`),
    // and naming none reads the object.
    let call = match pinned {
        true => "GetObjectVersion",
        false => "GetObject",
    };
    refusal(call, "PermanentRedirect", &redirect_sentence(bucket_region))
}

/// One path-style Amazon S3 request, addressed to the endpoint of `region` and signed for it —
/// which is what tells the emulator WHICH endpoint a client reached, and so which Region a
/// `CreateBucket` sent there may place its bucket in.
async fn s3_in_region(
    router: &MultiServiceRouter,
    region: &str,
    method: &str,
    uri: &str,
    body: &[u8],
) -> Answer {
    let host = format!("s3.{region}.amazonaws.com");
    let authorization = format!(
        "AWS4-HMAC-SHA256 Credential=emulator-test-key/20260101/{region}/s3/aws4_request, \
         SignedHeaders=host, Signature=not-verified"
    );
    let request = ::http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{uri}"))
        .header("host", host.clone())
        .header("authorization", authorization)
        .body(bytes::Bytes::copy_from_slice(body))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let (parts, answered) = response.into_parts();
    Answer {
        status: parts.status.as_u16(),
        headers: parts.headers,
        body: answered,
    }
}

/// Create `bucket` in `region`, through Amazon S3's own `CreateBucket`: a create naming a
/// Region other than the one the unspecified constraint stands for carries that Region as its
/// location constraint and goes to that Region's own endpoint.
async fn create_bucket_in(router: &MultiServiceRouter, case: &str, region: &str, bucket: &str) {
    let body = match region == DEFAULT_LOCATION_REGION {
        true => String::new(),
        false => format!(
            "<CreateBucketConfiguration xmlns=\"{XMLNS}\">\
             <LocationConstraint>{region}</LocationConstraint>\
             </CreateBucketConfiguration>"
        ),
    };
    let created = s3_in_region(router, region, "PUT", &format!("/{bucket}"), body.as_bytes()).await;
    assert_eq!(
        created.status,
        200,
        "case {case:?}: Amazon S3 must create {bucket:?} in {region:?}, got {} {}",
        created.status,
        String::from_utf8_lossy(&created.body)
    );
}

/// Stage `bytes` under `key` in `bucket`, through Amazon S3's own `PutObject`, addressed to the
/// endpoint of the Region the bucket lives in.
async fn stage_object_in(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    bucket: &str,
    key: &str,
    bytes: &[u8],
) {
    let staged = s3_in_region(router, region, "PUT", &format!("/{bucket}/{key}"), bytes).await;
    assert!(
        (200..300).contains(&staged.status),
        "case {case:?}: Amazon S3 must store {key:?} in {bucket:?}, got {} {}",
        staged.status,
        String::from_utf8_lossy(&staged.body)
    );
}

/// The version numbers a layer's listing reports, in the order it reports them.
fn listed_versions(answer: &Answer) -> Vec<i64> {
    member(&answer.json(), "/LayerVersions")
        .and_then(|versions| {
            versions.as_array().map(|versions| {
                versions
                    .iter()
                    .filter_map(|version| {
                        version.get("Version").and_then(serde_json::Value::as_i64)
                    })
                    .collect()
            })
        })
        .unwrap_or_default()
}

/// One row of the publish table: the Region the content's bucket is in, and what that bucket
/// holds.
struct Row {
    case: &'static str,
    /// The Region the bucket is created in.
    bucket_region: &'static str,
    /// The bucket the content names.
    bucket: &'static str,
    /// Whether an object is staged under the key the content names.
    staged: bool,
    /// Whether the content pins an object version.
    pinned: bool,
}

/// The key every row's content names.
const CONTENT_KEY: &str = "layers/helpers.zip";

/// The layer every publish below is made under, so the refused ones are judged against the
/// versions the layer actually holds.
const LAYER: &str = "helpers-from-s3";

const ROWS: &[Row] = &[
    Row {
        // The control: the bucket is in the Region the publish is made in, so the read is
        // served and the version is minted.
        case: "a bucket in the Region the publish is made in",
        bucket_region: DEFAULT_LOCATION_REGION,
        bucket: "layer-archives-home",
        staged: true,
        pinned: false,
    },
    Row {
        case: "a bucket in another Region of the same area",
        bucket_region: "us-west-2",
        bucket: "layer-archives-us-west-2",
        staged: true,
        pinned: false,
    },
    Row {
        case: "a bucket in a Region on another continent",
        bucket_region: "eu-west-1",
        bucket: "layer-archives-eu-west-1",
        staged: true,
        pinned: false,
    },
    Row {
        // The key is beside the point: the redirect is about the bucket, so it is answered
        // ahead of anything about what the bucket holds — a same-Region bucket holding
        // nothing under this key would be refused for the KEY instead.
        case: "a bucket in another Region that holds nothing under the key",
        bucket_region: "ap-southeast-7",
        bucket: "layer-archives-ap-southeast-7",
        staged: false,
        pinned: false,
    },
    Row {
        case: "a bucket in another Region, for a location that pins an object version",
        bucket_region: "us-west-2",
        bucket: "layer-archives-pinned",
        staged: true,
        pinned: true,
    },
];

/// RULE: `PublishLayerVersion` reads the archive in the Region the version is published in, so
/// a `Content` naming a bucket in any other Region is refused with Amazon S3's permanent
/// redirect naming the Region the bucket is in, and the layer keeps exactly the versions it
/// already had.
#[tokio::test]
async fn a_layer_publish_is_refused_for_a_bucket_in_another_region() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = emulator(&engine);

    // The archive every row's object is, so the control's reported size and digest are known
    // here and no row differs in what the bucket holds.
    let archive = archive_bytes(256);

    // The versions the layer holds, grown by each publish that is SERVED — which is what a
    // refused row is judged against.
    let mut minted: Vec<i64> = Vec::new();

    for row in ROWS {
        let case = row.case;
        create_bucket_in(&router, case, row.bucket_region, row.bucket).await;
        if row.staged {
            stage_object_in(
                &router,
                case,
                row.bucket_region,
                row.bucket,
                CONTENT_KEY,
                &archive,
            )
            .await;
        }

        let mut content = json!({ "S3Bucket": row.bucket, "S3Key": CONTENT_KEY });
        if row.pinned {
            content["S3ObjectVersion"] = Value::String(PINNED_OBJECT_VERSION.to_string());
        }
        let published =
            publish_layer_version(&router, LAYER, &json!({ "Content": content })).await;

        if row.bucket_region == REGION {
            assert_eq!(
                published.status,
                201,
                "case {case:?}: a bucket in this Region must be read, got {} {}",
                published.status,
                String::from_utf8_lossy(&published.body)
            );
            let version = member(&published.json(), "/Version")
                .and_then(|version| version.as_i64())
                .unwrap_or_default();
            minted.push(version);

            // The version carries the OBJECT's own size and digest, computed here.
            let expected_size = i64::try_from(archive.len()).unwrap_or(i64::MAX);
            let expected_digest = digest_of(&archive);
            let read = get_layer_version(&router, LAYER, version).await;
            for (surface, document) in [
                ("the publish's own answer", published.json()),
                ("GetLayerVersion", read.json()),
            ] {
                let size = member(&document, "/Content/CodeSize").and_then(|size| size.as_i64());
                assert_eq!(
                    size,
                    Some(expected_size),
                    "case {case:?} on {surface}: expected CodeSize {expected_size}, got {size:?}"
                );
                let digest = member(&document, "/Content/CodeSha256")
                    .and_then(|digest| digest.as_str().map(str::to_string));
                assert_eq!(
                    digest.as_deref(),
                    Some(expected_digest.as_str()),
                    "case {case:?} on {surface}: expected CodeSha256 {expected_digest:?}, got \
                     {digest:?}"
                );
            }
            continue;
        }

        let expected = cross_region_refusal(row.bucket_region, row.pinned);
        assert_eq!(
            published.status, REFUSAL_STATUS,
            "case {case:?}: expected {REFUSAL_STATUS}, got {} {}",
            published.status,
            String::from_utf8_lossy(&published.body)
        );
        assert!(
            published.error_code().contains(INVALID_PARAMETER),
            "case {case:?}: expected {INVALID_PARAMETER}, got {:?}",
            published.error_code()
        );
        let worded = message(&published);
        assert_eq!(
            worded.as_deref(),
            Some(expected.as_str()),
            "case {case:?}: expected {expected:?}, got {worded:?}"
        );
        // Nothing was published: the layer holds exactly the versions the served publishes
        // minted.
        let listed = list_layer_versions(&router, LAYER).await;
        let held = listed_versions(&listed);
        assert_eq!(
            held, minted,
            "case {case:?}: expected the layer to hold {minted:?}, got {held:?} in {}",
            String::from_utf8_lossy(&listed.body)
        );
    }

    assert!(
        !minted.is_empty(),
        "the table must carry the control that IS served, got {minted:?}"
    );
}

/// The function the code-update half of the rule is asserted on.
const FUNCTION: &str = "worker-from-s3";

/// RULE: the same reading governs a function's deployment package — `CreateFunction` and
/// `UpdateFunctionCode` read it in the Region the function lives in — so each is refused the
/// same way for a bucket in another Region, with no function created and the code of an
/// existing one left exactly as it was.
#[tokio::test]
async fn each_write_that_reads_a_package_is_refused_for_a_bucket_in_another_region() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = emulator(&engine);

    // One bucket in this Region holding the package, and one in another Region holding the
    // same bytes under the same key — so the only thing a row varies is WHERE the bucket is.
    let home = "deployment-packages-home";
    let away = "deployment-packages-away";
    let away_region = "us-west-2";
    let package = archive_bytes(512);
    create_bucket_in(&router, "the home bucket", DEFAULT_LOCATION_REGION, home).await;
    stage_object_in(
        &router,
        "the home bucket",
        DEFAULT_LOCATION_REGION,
        home,
        CONTENT_KEY,
        &package,
    )
    .await;
    create_bucket_in(&router, "the away bucket", away_region, away).await;
    stage_object_in(
        &router,
        "the away bucket",
        away_region,
        away,
        CONTENT_KEY,
        &package,
    )
    .await;

    let expected = cross_region_refusal(away_region, false);

    // A create whose `Code` names the away bucket is refused, and no function is created.
    let refused_create = create_function(
        &router,
        &json!({
            "FunctionName": FUNCTION,
            "Role": ROLE,
            "Runtime": "python3.12",
            "Handler": "index.handler",
            "Code": { "S3Bucket": away, "S3Key": CONTENT_KEY },
        }),
    )
    .await;
    let case = "CreateFunction naming a bucket in another Region";
    assert_eq!(
        refused_create.status, REFUSAL_STATUS,
        "case {case:?}: expected {REFUSAL_STATUS}, got {} {}",
        refused_create.status,
        String::from_utf8_lossy(&refused_create.body)
    );
    assert!(
        refused_create.error_code().contains(INVALID_PARAMETER),
        "case {case:?}: expected {INVALID_PARAMETER}, got {:?}",
        refused_create.error_code()
    );
    let worded = message(&refused_create);
    assert_eq!(
        worded.as_deref(),
        Some(expected.as_str()),
        "case {case:?}: expected {expected:?}, got {worded:?}"
    );
    let absent = json_call(
        &router,
        "GET",
        &format!("/2015-03-31/functions/{FUNCTION}"),
        &Value::Null,
    )
    .await;
    assert_eq!(
        absent.status,
        404,
        "case {case:?}: expected no function to have been created, got {} {}",
        absent.status,
        String::from_utf8_lossy(&absent.body)
    );

    // The same create against the HOME bucket is served, which is the control for the update
    // below.
    let created = create_function(
        &router,
        &json!({
            "FunctionName": FUNCTION,
            "Role": ROLE,
            "Runtime": "python3.12",
            "Handler": "index.handler",
            "Code": { "S3Bucket": home, "S3Key": CONTENT_KEY },
        }),
    )
    .await;
    assert_eq!(
        created.status,
        201,
        "the control create must be served, got {} {}",
        created.status,
        String::from_utf8_lossy(&created.body)
    );
    // The create answers the function `Pending`, and Lambda refuses a modification in that
    // window; the transition is owed by the CLOCK, so the due instant is brought forward
    // rather than waited out.
    make_activation_due(&engine);

    // And an update naming the away bucket is refused, with the function's code untouched.
    let case = "UpdateFunctionCode naming a bucket in another Region";
    let refused_update = json_call(
        &router,
        "PUT",
        &format!("/2015-03-31/functions/{FUNCTION}/code"),
        &json!({ "S3Bucket": away, "S3Key": CONTENT_KEY }),
    )
    .await;
    assert_eq!(
        refused_update.status, REFUSAL_STATUS,
        "case {case:?}: expected {REFUSAL_STATUS}, got {} {}",
        refused_update.status,
        String::from_utf8_lossy(&refused_update.body)
    );
    assert!(
        refused_update.error_code().contains(INVALID_PARAMETER),
        "case {case:?}: expected {INVALID_PARAMETER}, got {:?}",
        refused_update.error_code()
    );
    let worded = message(&refused_update);
    assert_eq!(
        worded.as_deref(),
        Some(expected.as_str()),
        "case {case:?}: expected {expected:?}, got {worded:?}"
    );

    let expected_digest = digest_of(&package);
    let read = json_call(
        &router,
        "GET",
        &format!("/2015-03-31/functions/{FUNCTION}"),
        &Value::Null,
    )
    .await;
    let reported = member(&read.json(), "/Configuration/CodeSha256")
        .and_then(|digest| digest.as_str().map(str::to_string));
    assert_eq!(
        reported.as_deref(),
        Some(expected_digest.as_str()),
        "case {case:?}: expected the stored package to be unchanged with CodeSha256 \
         {expected_digest:?}, got {reported:?}"
    );
}
