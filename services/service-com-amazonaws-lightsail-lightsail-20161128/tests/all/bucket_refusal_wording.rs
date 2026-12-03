// SPDX-License-Identifier: CC0-1.0

//! How the Lightsail BUCKET operations word the two refusals a bucket request
//! earns, driven over the wire through the same front door a client uses: `POST /`
//! with `X-Amz-Target: Lightsail_20161128.<Operation>` and an `awsJson1_1` body,
//! dispatched by the multi-service router — so the modelled-constraint walk, the
//! handlers and the awsJson error envelope are all exercised rather than bypassed.
//!
//! Two rules are under test, each about the `message` a caller surfaces, matches
//! or scrapes:
//!
//! * A bucket READER — an operation that REPORTS a bucket's state, which is
//!   `GetBuckets` and the bucket metric read — is handed a bucket name and, when
//!   the account holds no bucket under it in the Region the call was made in,
//!   states that the identifier resolves to nothing: `NotFoundException` with
//!   `Requested resource not found: {<bucketName>}`, the braces fixed text around
//!   the name copied from the request. The bucket operations that act ON the
//!   record (`DeleteBucket`, `GetBucketAccessKeys`, …) word theirs the
//!   resource-addressed way instead (`The <ResourceType> does not exist: <name>`,
//!   pinned by `bucket_error_envelope.rs`), and this suite pins that boundary too.
//! * A request naming a bucket BUNDLE the service does not offer — on the create
//!   that puts a bucket on a plan and on the change that moves one — is refused
//!   `InvalidInputException` with `The bundle id <bundleId> you provided is not
//!   valid.`, the id copied verbatim and unquoted from the request.
//!
//! So each case is a TABLE: the reader rule across the two readers crossed with
//! names that differ in length (the modelled `BucketName` bounds), separators and
//! digits — plus a bucket the account holds in ANOTHER Region and one it held and
//! deleted, which are the two ways a name that once worked stops resolving; and
//! the bundle rule across both operations that take a `bundleId`, crossed with ids
//! that differ in form, case and generation.
//!
//! The HTTP harness, the bucket create and the metric request body are the ones
//! `bucket_metric_data.rs` already has: Lightsail and Amazon S3 on ONE shared
//! engine, the way the router mounts them.

use serde_json::{json, Value};

use crate::bucket_metric_data::{
    error_code, now_secs, request as metric_request, Emulator, BUNDLE_ID, MAX_PERIOD,
};

/// The Region every call of this suite is made in unless a case says otherwise.
const REGION: &str = "us-east-1";

/// Another Region, where a bucket a call in [`REGION`] cannot see is held: a
/// bucket is "in the Amazon Web Services Region where the request is made".
const OTHER_REGION: &str = "us-west-2";

/// The wire error (awsJson `__type`) of a not-found refusal: the modelled shape's
/// own name.
const NOT_FOUND: &str = "NotFoundException";

/// The wire error of an input refusal: the one client-input error the bucket
/// operations model.
const INVALID_INPUT: &str = "InvalidInputException";

/// The body `code` a bucket READER reports for an identifier that resolves to
/// nothing: the modelled exception's own name.
const NOT_FOUND_CODE: &str = "NotFoundException";

/// The body `code` the operations that act on the bucket RECORD report for the
/// same condition.
const DOES_NOT_EXIST_CODE: &str = "DoesNotExist";

/// How a bucket READER words a refusal naming a bucket this account does not
/// hold: fixed text around the single variable part, the identifier the request
/// carried.
///
/// SOURCE: the recorded refusals of a bucket read naming a bucket the account no
/// longer holds — `Requested resource not found: {<bucketName>}`. Nothing in it is
/// per-run: the fixed text and the braces are the service's, and the one variable
/// part is the request's own `bucketName`.
fn requested_resource_not_found(name: &str) -> String {
    format!("Requested resource not found: {{{name}}}")
}

/// How the operations that act on the bucket RECORD word the same condition.
fn does_not_exist(name: &str) -> String {
    format!("The Bucket does not exist: {name}")
}

/// How Lightsail words a refusal naming a bucket bundle it does not offer.
///
/// SOURCE: the recorded refusal of a bucket create naming a bundle id the
/// account's Region does not offer — `The bundle id <bundleId> you provided is not
/// valid.` The fixed text is the service's and the one variable part is the
/// request's own `bundleId`, unquoted.
fn invalid_bundle(bundle_id: &str) -> String {
    format!("The bundle id {bundle_id} you provided is not valid.")
}

/// A bucket name of the modelled maximum length: 1 + 52 + 1 characters
/// (`BucketName` is `length 3..54, pattern ^[a-z0-9][a-z0-9-]{1,52}[a-z0-9]$`,
/// `smithy_query(query="operation",operation="GetBuckets")`).
fn longest_name() -> String {
    format!("a{}z", "b".repeat(52))
}

/// The `message` of a failure body.
fn message(body: &Value) -> String {
    body["message"]
        .as_str()
        .unwrap_or("<no message>")
        .to_string()
}

/// `GetBucketMetricData` for `name`, asking for a series the handler would serve
/// if the bucket were there: the published metric and unit, the widest modelled
/// period and a window around now.
fn metric_body(name: &str) -> Value {
    let now = now_secs();
    metric_request(
        name,
        "NumberOfObjects",
        "Count",
        MAX_PERIOD,
        now - MAX_PERIOD,
        now + MAX_PERIOD,
        &["Average"],
    )
}

/// RULE: a bucket reader handed a name this account holds no bucket under in the
/// Region of the call refuses with `NotFoundException` and the identifier-only
/// sentence, whichever reader is asked and however the name got to resolve to
/// nothing.
#[tokio::test]
async fn both_bucket_readers_word_a_missing_bucket_the_same_way() {
    let emulator = Emulator::new();

    // A bucket this account holds in ANOTHER Region, so a reader in `REGION`
    // refuses a name the account really does hold — elsewhere.
    emulator
        .create_bucket(OTHER_REGION, "held-in-another-region", false)
        .await;
    // And one it held in `REGION` and deleted, so the name resolved once.
    emulator.create_bucket(REGION, "deleted-bucket", false).await;
    emulator
        .ok(
            REGION,
            "DeleteBucket",
            json!({"bucketName": "deleted-bucket", "forceDelete": true}),
            200,
        )
        .await;
    // One bucket that IS there, so every refusal below is about the name asked
    // for and not about an empty store.
    emulator.create_bucket(REGION, "surviving-bucket", false).await;

    let cases: Vec<(&str, String)> = vec![
        ("the modelled minimum length", "ab0".to_string()),
        ("a hyphenated name", "never-created-bucket".to_string()),
        ("a name carrying digits", "b2-9f2c242d-probe".to_string()),
        ("the modelled maximum length", longest_name()),
        (
            "a name that differs from a held one by one character",
            "surviving-bucket-2".to_string(),
        ),
        (
            "a bucket the account holds in another Region",
            "held-in-another-region".to_string(),
        ),
        ("a bucket the account deleted", "deleted-bucket".to_string()),
    ];

    for (case, name) in &cases {
        for (reader, body) in [
            ("GetBuckets", json!({"bucketName": name})),
            ("GetBucketMetricData", metric_body(name)),
        ] {
            let (status, refused) = emulator.call(REGION, reader, body).await;
            assert_eq!(
                status, 400,
                "case {reader} on {case}: expected HTTP 400, got {status} {refused:?}"
            );
            assert_eq!(
                error_code(&refused),
                NOT_FOUND,
                "case {reader} on {case}: expected the wire error {NOT_FOUND}, got {refused:?}"
            );
            assert_eq!(
                refused["code"].as_str(),
                Some(NOT_FOUND_CODE),
                "case {reader} on {case}: expected the body code {NOT_FOUND_CODE}, got \
                 {refused:?}"
            );
            assert_eq!(
                message(&refused),
                requested_resource_not_found(name),
                "case {reader} on {case}: expected the identifier-only sentence, got {refused:?}"
            );
        }
    }

    // The refusals changed nothing: the bucket that was there still reads back.
    let still_there = emulator.read_bucket(REGION, "surviving-bucket").await;
    assert_eq!(
        still_there["name"].as_str(),
        Some("surviving-bucket"),
        "case after every refusal: expected the surviving bucket to read back, got \
         {still_there:?}"
    );
}

/// RULE (the boundary of the one above): a bucket operation that acts on the
/// RECORD rather than reporting its state words the same condition the
/// resource-addressed way, naming the modelled `ResourceType` and the identifier.
#[tokio::test]
async fn the_operations_that_act_on_the_record_name_the_resource_type() {
    let emulator = Emulator::new();
    emulator.create_bucket(REGION, "record-bucket", false).await;

    let absent = ["ab0", "never-created-bucket", "record-bucket-2"];
    for name in absent {
        for (operation, body) in [
            ("GetBucketAccessKeys", json!({"bucketName": name})),
            (
                "DeleteBucket",
                json!({"bucketName": name, "forceDelete": true}),
            ),
        ] {
            let (status, refused) = emulator.call(REGION, operation, body).await;
            assert_eq!(
                status, 400,
                "case {operation} on {name}: expected HTTP 400, got {status} {refused:?}"
            );
            assert_eq!(
                refused["code"].as_str(),
                Some(DOES_NOT_EXIST_CODE),
                "case {operation} on {name}: expected the body code {DOES_NOT_EXIST_CODE}, got \
                 {refused:?}"
            );
            assert_eq!(
                message(&refused),
                does_not_exist(name),
                "case {operation} on {name}: expected the resource-addressed sentence, got \
                 {refused:?}"
            );
        }
    }
}

/// RULE: a request naming a bucket bundle the service does not offer is refused
/// `InvalidInputException` with the bundle sentence, on the create that puts a
/// bucket on a plan and on the change that moves one alike — and such a request
/// creates and moves nothing.
#[tokio::test]
async fn an_unknown_bucket_bundle_is_refused_with_the_bundle_sentence() {
    let emulator = Emulator::new();
    emulator.create_bucket(REGION, "bundle-bucket", false).await;

    // Bundle ids no published plan carries, differing along what the rule
    // generalises over: the form, the case, the generation and the size word.
    // The published ids are `small_1_0`, `medium_1_0` and `large_1_0`
    // (`GetBucketBundles`), so each row below is outside that set while the
    // modelled `NonEmptyString` pattern `\S` admits it.
    let unknown: &[(&str, &str)] = &[
        ("an id nothing publishes", "sim2real_no_such_bundle_9_9"),
        ("a published id in upper case", "SMALL_1_0"),
        ("a size with no generation", "small"),
        ("a generation nothing publishes", "small_9_9"),
        ("a size nothing publishes", "enormous_1_0"),
    ];
    for (index, (case, bundle_id)) in unknown.iter().enumerate() {
        let fresh = format!("fresh-bucket-{index}");
        let (status, refused) = emulator
            .call(
                REGION,
                "CreateBucket",
                json!({"bucketName": fresh, "bundleId": bundle_id}),
            )
            .await;
        assert_eq!(
            status, 400,
            "case CreateBucket with {case}: expected HTTP 400, got {status} {refused:?}"
        );
        assert_eq!(
            error_code(&refused),
            INVALID_INPUT,
            "case CreateBucket with {case}: expected {INVALID_INPUT}, got {refused:?}"
        );
        assert_eq!(
            message(&refused),
            invalid_bundle(bundle_id),
            "case CreateBucket with {case}: expected the bundle sentence, got {refused:?}"
        );
        // The refused create stored nothing: the name it asked for still
        // resolves to no bucket.
        let (read_status, read) = emulator
            .call(REGION, "GetBuckets", json!({"bucketName": fresh}))
            .await;
        assert_eq!(
            read_status, 400,
            "case CreateBucket with {case}: a refused create stores nothing, got {read_status} \
             {read:?}"
        );

        let (status, refused) = emulator
            .call(
                REGION,
                "UpdateBucketBundle",
                json!({"bucketName": "bundle-bucket", "bundleId": bundle_id}),
            )
            .await;
        assert_eq!(
            status, 400,
            "case UpdateBucketBundle with {case}: expected HTTP 400, got {status} {refused:?}"
        );
        assert_eq!(
            error_code(&refused),
            INVALID_INPUT,
            "case UpdateBucketBundle with {case}: expected {INVALID_INPUT}, got {refused:?}"
        );
        assert_eq!(
            message(&refused),
            invalid_bundle(bundle_id),
            "case UpdateBucketBundle with {case}: expected the bundle sentence, got {refused:?}"
        );
        // And moved nothing: the bucket is still on the plan it was created on.
        let unmoved = emulator.read_bucket(REGION, "bundle-bucket").await;
        assert_eq!(
            unmoved["bundleId"].as_str(),
            Some(BUNDLE_ID),
            "case UpdateBucketBundle with {case}: a refused change moves no bucket, got \
             {unmoved:?}"
        );
    }

    // A published id is accepted, so the rows above are refused for naming a
    // plan the service does not offer and not because every id is refused.
    emulator
        .ok(
            REGION,
            "UpdateBucketBundle",
            json!({"bucketName": "bundle-bucket", "bundleId": "medium_1_0"}),
            200,
        )
        .await;
    let moved = emulator.read_bucket(REGION, "bundle-bucket").await;
    assert_eq!(
        moved["bundleId"].as_str(),
        Some("medium_1_0"),
        "case a published bundle id: expected the bucket on the plan it was moved to, got \
         {moved:?}"
    );
}
