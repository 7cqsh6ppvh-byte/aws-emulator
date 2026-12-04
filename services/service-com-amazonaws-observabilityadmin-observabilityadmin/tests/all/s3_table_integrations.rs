// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the ACCOUNT-LEVEL INTEGRATION slices of this service:
//! the S3 Table integration, and the dataset integration beside it.
//!
//! Both resources are account-level and the create of each carries no identifier — the
//! S3 Table integration's handle is the ARN of an id the service mints, the dataset
//! integration's is the well-known ARN of the account's one integration — so the two
//! slices are tested together, through one harness and one set of helpers.
//!
//! Every case drives the real wire path — the production `MultiServiceRouter`,
//! restJson1 serialization, the modelled-constraint walk and the handlers — through
//! the ONE harness this test crate has (`telemetry_rules`), so what is asserted is
//! what a signed AWS SDK request observes.
//!
//! The rules under test:
//!
//! 1. `CreateS3TableIntegration` stores ONE integration record in the region the
//!    request was signed for, mints the id the integration is held by (the operation
//!    carries no caller-supplied name) and answers the ARN that id goes into; every
//!    member `GetS3TableIntegration` reports — role ARN, encryption configuration,
//!    destination table bucket, status and creation timestamp — comes from that
//!    record, for every encryption configuration and role ARN the model admits;
//! 2. the ARN is the only handle on an integration, and an ARN that names no stored
//!    integration in the region the request was signed for is a modelled 404,
//!    whatever region, account or id it carries;
//! 3. a read reports the record and changes nothing, so two reads of one integration
//!    answer identically;
//! 4. the rules the model states but cannot express as a constraint are refused with
//!    the modelled 400 and store nothing: `SseAlgorithm` carries one of
//!    `SSEAlgorithm`'s own values, and `KmsKeyArn` rides on the KMS algorithm alone;
//! 5. a create past the emulator's store cap is refused with the modelled 402 before
//!    a record is allocated.
//!
//! The S3 Table integration is the account's ONE per regional endpoint, so each case
//! above drives a create against a region that holds none; the conflict a second create
//! is refused with is asserted by [`crate::refusal_contract`].
//!
//! For the dataset integration:
//!
//! 6. `CreateDatasetIntegration` stores ONE record in the region the request was signed
//!    for and answers the well-known ARN of the account's one integration there — fixed
//!    resource text under the caller's own partition, region and account, the same
//!    string for every create and for a caller that never read a create's response;
//!    every member `GetDatasetIntegration` and `ListDatasetIntegrations` report —
//!    the ARN, the role, and the created and updated instants — comes from that one
//!    record, for every request the model admits;
//! 7. the integration is the account's ONE at the regional endpoint it was created at,
//!    so a second create there is the modelled 409 carrying AWS's already-exists
//!    sentence and naming the integration already stored, while the same create at
//!    another endpoint establishes that endpoint's own integration;
//! 8. a listing reports a summary of every dataset integration the store holds in the
//!    region the request was signed for and of no other region's, always carries the
//!    required summary list, and changes nothing a later caller sees; `MaxResults`
//!    bounds ONE page, the `NextToken` beside it resumes exactly where that page
//!    stopped, each published bound of `MaxResults` is served and a value past either
//!    bound is refused with the modelled 400, and a `NextToken` this operation could not
//!    have issued is refused rather than read as a position;
//! 9. an `Arn` that is not the dataset integration ARN of the caller's own region, or
//!    that names a region holding none, is the modelled 404 carrying AWS's not-found
//!    sentence and the requested ARN as `ResourceId`;
//! 10. an update moves the role the record carries and leaves its ARN and its
//!     `CreatedAt` alone, and the read and the listing report what it left; an `Arn` no
//!     record answers is the same 404 and writes nothing;
//! 11. a delete retires the account's integration at one endpoint and only that one: the
//!     read is the 404 afterwards, the listing reports it no more, a create is served
//!     again under the same fixed ARN, and a delete that retires nothing — a repeat, or
//!     an `Arn` no record answers — is the modelled 404.

use serde_json::{json, Value};
use service_com_amazonaws_observabilityadmin_observabilityadmin::ops::types::INTEGRATION_STATUS_VALUES;
use service_com_amazonaws_observabilityadmin_observabilityadmin::state::{
    dataset_integration_arn, is_minted_resource_id, new_resource_id, s3_table_integration_arn,
    singleton_dataset_integration_arn, table_bucket_arn,
    ComAmazonawsObservabilityadminObservabilityadminState, StoredDatasetIntegration,
    StoredS3TableIntegration, INTEGRATION_STATUS_ACTIVE,
    MAX_STORED_S3_TABLE_INTEGRATION_RECORDS, TABLE_BUCKET_NAME_PREFIX,
};

use crate::telemetry_rules::{call, emulator, error_code, Emulator, ACCOUNT};

/// The region most requests below sign for; the ARNs they mint carry exactly this one.
const HOME_REGION: &str = "us-west-2";

/// A second region, so "reachable only from the region it was created in" can be
/// shown to be per-region.
const OTHER_REGION: &str = "eu-west-1";

async fn create(emulator: &Emulator, region: &str, body: &Value) -> (u16, Value) {
    call(emulator, region, "/CreateS3TableIntegration", body).await
}

async fn get(emulator: &Emulator, region: &str, arn: &str) -> (u16, Value) {
    call(
        emulator,
        region,
        "/GetS3TableIntegration",
        &json!({ "Arn": arn }),
    )
    .await
}

/// The `Arn` a successful create reported.
fn created_arn(body: &Value) -> String {
    body.get("Arn")
        .and_then(Value::as_str)
        .unwrap_or("<no Arn>")
        .to_string()
}

/// A member of a `GetS3TableIntegration` response, absent members read as `None`.
fn member<'a>(response: &'a Value, name: &str) -> Option<&'a Value> {
    response
        .get(name)
        .filter(|value| !matches!(value, Value::Null))
}

/// How many integration records the shared store holds.
fn stored_count(emulator: &Emulator) -> usize {
    emulator
        .engine
        .state::<ComAmazonawsObservabilityadminObservabilityadminState>()
        .lock()
        .s3_table_integrations
        .len()
}

/// Every encryption configuration and role ARN the model admits, differing along what
/// the round-trip rule generalises over: which of `SSEAlgorithm`'s two values
/// (`S_S_E_ALGORITHM_VALUES`, from
/// `smithy_query(query="shape",shape="SSEAlgorithm")`) the request carries, whether it
/// names a KMS key at all, which KMS resource form the key ARN takes, whether the
/// role ARN carries a path, and whether the create carries tags and how many.
fn valid_requests() -> Vec<(&'static str, Value)> {
    vec![
        (
            "AES256, no key, no tags",
            json!({
                "Encryption": { "SseAlgorithm": "AES256" },
                "RoleArn": "arn:aws:iam::000000000000:role/telemetry-s3-tables",
            }),
        ),
        (
            "aws:kms with a customer managed key",
            json!({
                "Encryption": {
                    "SseAlgorithm": "aws:kms",
                    "KmsKeyArn":
                        "arn:aws:kms:us-west-2:000000000000:key/1a2b3c4d-5e6f-4a7b-8c9d-0e1f2a3b4c5d",
                },
                "RoleArn": "arn:aws:iam::000000000000:role/telemetry-s3-tables",
            }),
        ),
        (
            "aws:kms with no key of its own",
            json!({
                "Encryption": { "SseAlgorithm": "aws:kms" },
                "RoleArn": "arn:aws:iam::000000000000:role/telemetry-s3-tables",
            }),
        ),
        (
            "aws:kms naming the key by alias, and a role under a path",
            json!({
                "Encryption": {
                    "SseAlgorithm": "aws:kms",
                    "KmsKeyArn": "arn:aws:kms:us-west-2:000000000000:alias/telemetry",
                },
                "RoleArn": "arn:aws:iam::000000000000:role/service-role/CloudWatchTelemetry",
            }),
        ),
        (
            "AES256 with two tags",
            json!({
                "Encryption": { "SseAlgorithm": "AES256" },
                "RoleArn": "arn:aws:iam::000000000000:role/telemetry-s3-tables",
                "Tags": { "team": "observability", "env": "prod" },
            }),
        ),
    ]
}

/// A create answers the ARN of the one record it stored, and every member a read
/// reports comes from that record — for every request the model admits.
#[tokio::test]
async fn a_create_persists_the_integration_a_read_reports() {
    let mut minted: Vec<String> = Vec::new();

    for (case, request) in valid_requests() {
        // One emulator per case: the account holds one integration per regional
        // endpoint, so each create needs a region that holds none.
        let emulator = emulator();
        let before = now_millis();
        let (status, response) = create(&emulator, HOME_REGION, &request).await;
        let after = now_millis();
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200, got {status} {response:?}"
        );

        let arn = created_arn(&response);
        let id = arn
            .rsplit('/')
            .next()
            .unwrap_or("<no id>")
            .to_string();
        assert!(
            // The service's own predicate, so the test cannot drift from the site
            // that mints the id.
            is_minted_resource_id(&id),
            "case {case:?}: expected the minted id to be an opaque hexadecimal token, \
             got {id:?}"
        );
        assert_eq!(
            arn,
            s3_table_integration_arn(HOME_REGION, &id),
            "case {case:?}: expected \
             arn:aws:observabilityadmin:{HOME_REGION}:{ACCOUNT}:s3tableintegration/<id>, \
             got {arn:?}"
        );
        assert!(
            !minted.contains(&arn),
            "case {case:?}: expected a fresh integration ARN, got the already-minted {arn:?}"
        );
        minted.push(arn.clone());

        let (status, read) = get(&emulator, HOME_REGION, &arn).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the read of {arn} to answer 200, got {status} {read:?}"
        );
        assert_eq!(
            member(&read, "Arn").and_then(Value::as_str),
            Some(arn.as_str()),
            "case {case:?}: expected Arn {arn:?}, got {read:?}"
        );
        assert_eq!(
            member(&read, "RoleArn"),
            request.get("RoleArn"),
            "case {case:?}: expected the stored RoleArn back, got {read:?}"
        );
        assert_eq!(
            member(&read, "Encryption"),
            request.get("Encryption"),
            "case {case:?}: expected the stored Encryption back, got {read:?}"
        );
        let integration_status = member(&read, "Status")
            .and_then(Value::as_str)
            .unwrap_or("<no Status>");
        assert_eq!(
            integration_status, INTEGRATION_STATUS_ACTIVE,
            "case {case:?}: expected Status {INTEGRATION_STATUS_ACTIVE}, got {read:?}"
        );
        assert!(
            INTEGRATION_STATUS_VALUES.contains(&integration_status),
            "case {case:?}: expected the reported status to be one of IntegrationStatus' own \
             values {INTEGRATION_STATUS_VALUES:?}, got {integration_status:?}"
        );
        let bucket = member(&read, "DestinationTableBucketArn")
            .and_then(Value::as_str)
            .unwrap_or("<no DestinationTableBucketArn>");
        assert_eq!(
            bucket,
            table_bucket_arn(HOME_REGION, &id),
            "case {case:?}: expected the integration's own table bucket \
             arn:aws:s3tables:{HOME_REGION}:{ACCOUNT}:bucket/{TABLE_BUCKET_NAME_PREFIX}{id}, \
             got {bucket:?}"
        );
        let created = member(&read, "CreatedTimeStamp")
            .and_then(Value::as_i64)
            .unwrap_or_default();
        assert!(
            (before..=after).contains(&created),
            "case {case:?}: expected CreatedTimeStamp within [{before}, {after}], got {created}"
        );
        assert_eq!(
            stored_count(&emulator),
            1,
            "case {case:?}: expected the create to store exactly one record, got {}",
            stored_count(&emulator)
        );
    }
}

/// Now, in the epoch milliseconds the modelled `CreatedTimeStamp` carries — read from
/// `SystemTime` here rather than through the service's own helper, so the assertion
/// bounds are the test's.
fn now_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as i64)
}

/// A read reports the record and changes nothing, so a second read of the same
/// integration answers exactly what the first did.
#[tokio::test]
async fn a_read_changes_nothing_a_later_caller_sees() {
    let emulator = emulator();
    let (status, response) = create(
        &emulator,
        HOME_REGION,
        &json!({
            "Encryption": { "SseAlgorithm": "AES256" },
            "RoleArn": "arn:aws:iam::000000000000:role/telemetry-s3-tables",
        }),
    )
    .await;
    assert_eq!(status, 200, "expected 200, got {status} {response:?}");
    let arn = created_arn(&response);

    let (first_status, first) = get(&emulator, HOME_REGION, &arn).await;
    let (second_status, second) = get(&emulator, HOME_REGION, &arn).await;
    assert_eq!(
        (first_status, &first),
        (second_status, &second),
        "case {:?}: expected two reads of one integration to answer identically, got {first:?} \
         then {second:?}",
        "read twice"
    );
    assert_eq!(
        stored_count(&emulator),
        1,
        "case {:?}: expected the reads to leave the one stored record alone, got {} records",
        "read twice",
        stored_count(&emulator)
    );
}

/// The ARN is the only handle on an integration, and it resolves only in the region
/// the integration was created in: anything else is the modelled 404.
#[tokio::test]
async fn an_arn_that_names_no_stored_integration_is_a_404() {
    let emulator = emulator();
    let (status, response) = create(
        &emulator,
        HOME_REGION,
        &json!({
            "Encryption": { "SseAlgorithm": "aws:kms" },
            "RoleArn": "arn:aws:iam::000000000000:role/telemetry-s3-tables",
        }),
    )
    .await;
    assert_eq!(status, 200, "expected 200, got {status} {response:?}");
    let arn = created_arn(&response);
    let id = arn.rsplit('/').next().unwrap_or_default().to_string();

    // The integration resolves from its own region, and from no other.
    let (status, read) = get(&emulator, HOME_REGION, &arn).await;
    assert_eq!(
        status, 200,
        "case {:?}: expected 200, got {status} {read:?}",
        "the integration's own region"
    );

    let rows: Vec<(&str, String, &str)> = vec![
        (
            "the same ARN read from another region",
            arn.clone(),
            OTHER_REGION,
        ),
        (
            "an ARN naming the integration's id in another region",
            s3_table_integration_arn(OTHER_REGION, &id),
            HOME_REGION,
        ),
        (
            "an ARN naming an id nothing was created under",
            s3_table_integration_arn(HOME_REGION, &"f".repeat(32)),
            HOME_REGION,
        ),
        (
            "an ARN of another account",
            format!("arn:aws:observabilityadmin:{HOME_REGION}:000000000001:s3tableintegration/{id}"),
            HOME_REGION,
        ),
        (
            "an ARN of another partition",
            format!("arn:aws-us-gov:observabilityadmin:{HOME_REGION}:{ACCOUNT}:s3tableintegration/{id}"),
            HOME_REGION,
        ),
        (
            "an ARN of another service's resource",
            format!("arn:aws:observabilityadmin:{HOME_REGION}:{ACCOUNT}:telemetry-rule/{id}"),
            HOME_REGION,
        ),
    ];

    for (case, candidate, region) in rows {
        let (status, read) = get(&emulator, region, &candidate).await;
        assert_eq!(
            status, 404,
            "case {case:?} ({candidate}): expected 404, got {status} {read:?}"
        );
        assert_eq!(
            error_code(&read),
            "ResourceNotFoundException",
            "case {case:?}: expected ResourceNotFoundException, got {read:?}"
        );
    }
}

/// The rules the model states in prose are refused with the modelled 400, and a
/// refused create stores nothing.
#[tokio::test]
async fn a_request_outside_the_modelled_rules_is_refused_and_stores_nothing() {
    let role = "arn:aws:iam::000000000000:role/telemetry-s3-tables";
    let key = "arn:aws:kms:us-west-2:000000000000:key/1a2b3c4d-5e6f-4a7b-8c9d-0e1f2a3b4c5d";

    // Each row is outside ONE of the two prose rules: `SseAlgorithm`'s value set (the
    // `SSEAlgorithm` catalog the model declares) and `KmsKeyArn`'s pairing with the KMS
    // algorithm. The rows differ along what each rule generalises over: which value is
    // named and how it is misspelled, and which algorithm the key rides on.
    let rows: Vec<(&str, Value)> = vec![
        (
            "SseAlgorithm spelled the way S3 writes AES-256",
            json!({ "Encryption": { "SseAlgorithm": "AES-256" }, "RoleArn": role }),
        ),
        (
            "SseAlgorithm naming no encryption at all",
            json!({ "Encryption": { "SseAlgorithm": "none" }, "RoleArn": role }),
        ),
        (
            "SseAlgorithm in the wrong case",
            json!({ "Encryption": { "SseAlgorithm": "aws:KMS" }, "RoleArn": role }),
        ),
        (
            "SseAlgorithm naming the KMS algorithm the way KMS writes its own name",
            json!({ "Encryption": { "SseAlgorithm": "kms" }, "RoleArn": role }),
        ),
        (
            "a KMS key on the S3 managed algorithm",
            json!({
                "Encryption": { "SseAlgorithm": "AES256", "KmsKeyArn": key },
                "RoleArn": role,
            }),
        ),
        (
            "a KMS key alias on the S3 managed algorithm",
            json!({
                "Encryption": {
                    "SseAlgorithm": "AES256",
                    "KmsKeyArn": "arn:aws:kms:us-west-2:000000000000:alias/telemetry",
                },
                "RoleArn": role,
            }),
        ),
    ];

    for (case, request) in rows {
        let emulator = emulator();
        let (status, response) = create(&emulator, HOME_REGION, &request).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400, got {status} {response:?}"
        );
        assert_eq!(
            error_code(&response),
            "ValidationException",
            "case {case:?}: expected ValidationException, got {response:?}"
        );
        assert_eq!(
            stored_count(&emulator),
            0,
            "case {case:?}: expected a refused create to store nothing, got {} records",
            stored_count(&emulator)
        );
    }
}

/// The store-wide cap is refused before a record is allocated: it bounds every
/// regional endpoint together, where the singleton bounds one. The store is
/// pre-filled directly through the shared engine, so the test states the cap rather
/// than paying for hundreds of requests to reach it.
#[tokio::test]
async fn a_create_past_the_store_cap_is_refused_and_stores_nothing() {
    let case = "the store-wide cap is reached from other regions";
    let records = MAX_STORED_S3_TABLE_INTEGRATION_RECORDS;
    let emulator = emulator();
    {
        let state = emulator
            .engine
            .state::<ComAmazonawsObservabilityadminObservabilityadminState>();
        let mut store = state.lock();
        for index in 0..records {
            // Every pre-filled row sits in a region OTHER than the one the create
            // below signs for, so it is the store-wide cap that refuses it and not
            // the one-integration-per-endpoint conflict.
            let region = format!("{OTHER_REGION}-{}", index / 10);
            let id = format!("filler-{index}");
            store.insert_s3_table_integration(StoredS3TableIntegration {
                id: id.clone(),
                region: region.clone(),
                arn: s3_table_integration_arn(&region, &id),
                role_arn: "arn:aws:iam::000000000000:role/telemetry-s3-tables".to_string(),
                sse_algorithm: "AES256".to_string(),
                kms_key_arn: None,
                destination_table_bucket_arn: table_bucket_arn(&region, &id),
                created_timestamp_ms: 1_700_000_000_000,
                tags: Default::default(),
            });
        }
    }

    let (status, response) = create(
        &emulator,
        HOME_REGION,
        &json!({
            "Encryption": { "SseAlgorithm": "AES256" },
            "RoleArn": "arn:aws:iam::000000000000:role/telemetry-s3-tables",
        }),
    )
    .await;
    assert_eq!(
        status, 402,
        "case {case:?}: expected 402, got {status} {response:?}"
    );
    assert_eq!(
        error_code(&response),
        "ServiceQuotaExceededException",
        "case {case:?}: expected ServiceQuotaExceededException, got {response:?}"
    );
    assert_eq!(
        stored_count(&emulator),
        records,
        "case {case:?}: expected the refused create to allocate nothing, got {} records \
         beside the {records} pre-filled ones",
        stored_count(&emulator)
    );
}

// =============================================================================
// The dataset integration slice (rules 6 to 9)
// =============================================================================

/// The role ARN a dataset integration create carries unless its row names another: the
/// member's own `^arn:aws…` pattern is what the create is held to, and this value
/// satisfies it.
const DATASET_ROLE_ARN: &str = "arn:aws:iam::000000000000:role/CloudWatchDatasetIntegration";

/// The whole sentence a read of a dataset integration no record answers carries, period
/// included. The requested ARN is NOT in it: it travels as `ResourceId`.
const DATASET_NOT_FOUND_MESSAGE: &str = "Dataset integration not found.";

/// The whole sentence a create carries when the account already holds its one dataset
/// integration at the regional endpoint the request was signed for.
const DATASET_ALREADY_EXISTS_MESSAGE: &str = "Dataset integration already exists for this account.";

/// The ARN the dataset integration of this account in `region` has: the hyphenated
/// resource type and the fixed id of the account's single integration, spelled out here
/// rather than read from the service, so these cases pin the form rather than agree
/// with whatever the service builds.
fn canonical_dataset_arn(region: &str) -> String {
    format!("arn:aws:observabilityadmin:{region}:{ACCOUNT}:dataset-integration/default")
}

async fn create_dataset(emulator: &Emulator, region: &str, body: &Value) -> (u16, Value) {
    call(emulator, region, "/CreateDatasetIntegration", body).await
}

async fn get_dataset(emulator: &Emulator, region: &str, arn: &str) -> (u16, Value) {
    call(
        emulator,
        region,
        "/GetDatasetIntegration",
        &json!({ "Arn": arn }),
    )
    .await
}

async fn delete_dataset(emulator: &Emulator, region: &str, arn: &str) -> (u16, Value) {
    call(
        emulator,
        region,
        "/DeleteDatasetIntegration",
        &json!({ "Arn": arn }),
    )
    .await
}

/// How many dataset integration records the shared store holds, across every region.
fn stored_dataset_count(emulator: &Emulator) -> usize {
    emulator
        .engine
        .state::<ComAmazonawsObservabilityadminObservabilityadminState>()
        .lock()
        .dataset_integrations
        .len()
}

/// The epoch-second instant the modelled timestamp member `name` of `response` carries,
/// which restJson1 renders as a JSON number.
fn instant(response: &Value, name: &str, case: &str) -> f64 {
    response.get(name).and_then(Value::as_f64).unwrap_or_else(|| {
        panic!("case {case:?}: expected the timestamp {name}, got {response:?}")
    })
}

/// Create the account's one dataset integration in `region` through the wire — the real
/// create path, so what the reads below report is what a create actually stored — and
/// answer the ARN the create reported.
async fn create_one_dataset(emulator: &Emulator, region: &str, case: &str) -> String {
    let (status, response) =
        create_dataset(emulator, region, &json!({ "RoleArn": DATASET_ROLE_ARN })).await;
    assert_eq!(
        status, 201,
        "case {case:?}: expected the create in {region} to answer the modelled 201, got \
         {status} {response:?}"
    );
    created_arn(&response)
}

/// Store one more dataset integration in `region` directly through the shared engine,
/// and answer the ARN it was stored under.
///
/// A region holding SEVERAL of them is a store state the create path does not reach —
/// the account is served ONE integration per regional endpoint, under that one
/// integration's own well-known ARN — so the cases about the collection a listing walks
/// fill it this way, each extra record under a synthetic resource id so the listing has
/// several positions to page over.
fn store_one_more_dataset(emulator: &Emulator, region: &str) -> String {
    let id = new_resource_id();
    let arn = dataset_integration_arn(region, &id);
    emulator
        .engine
        .state::<ComAmazonawsObservabilityadminObservabilityadminState>()
        .lock()
        .insert_dataset_integration(StoredDatasetIntegration {
            id,
            region: region.to_string(),
            arn: arn.clone(),
            role_arn: DATASET_ROLE_ARN.to_string(),
            created_at_ms: 1_700_000_000_000,
            updated_at_ms: 1_700_000_000_000,
            tags: Default::default(),
        });
    arn
}

/// Assert that a read of `arn` signed for `region` is the modelled 404: AWS's own
/// sentence, and the requested ARN reported as `ResourceId`.
async fn assert_dataset_not_found(emulator: &Emulator, region: &str, arn: &str, row: &str) {
    let (status, read) = get_dataset(emulator, region, arn).await;
    assert_eq!(
        status, 404,
        "case {row:?} ({arn}): expected 404, got {status} {read:?}"
    );
    assert_eq!(
        error_code(&read),
        "ResourceNotFoundException",
        "case {row:?}: expected ResourceNotFoundException, got {read:?}"
    );
    assert_eq!(
        read.get("Message").and_then(Value::as_str),
        Some(DATASET_NOT_FOUND_MESSAGE),
        "case {row:?}: expected the not-found sentence, got {read:?}"
    );
    assert_eq!(
        read.get("ResourceId").and_then(Value::as_str),
        Some(arn),
        "case {row:?}: expected the refusal to report the requested ARN, got {read:?}"
    );
}

/// One listing page: its summaries and the `NextToken` beside them.
///
/// `DatasetIntegrationSummaries` is modelled REQUIRED, so a page that reports no
/// integration at all still carries the list — which is what the lookup below asserts.
async fn list_datasets(
    emulator: &Emulator,
    region: &str,
    request: &Value,
    case: &str,
) -> (Vec<Value>, Option<String>) {
    let (status, response) = call(emulator, region, "/ListDatasetIntegrations", request).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the listing to answer 200, got {status} {response:?}"
    );
    let summaries = response
        .get("DatasetIntegrationSummaries")
        .and_then(Value::as_array)
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: a listing always answers DatasetIntegrationSummaries, got \
                 {response:?}"
            )
        })
        .clone();
    let next = response
        .get("NextToken")
        .and_then(Value::as_str)
        .map(str::to_string);
    (summaries, next)
}

/// Put `count` dataset integrations in `region` and answer their ARNs: the first through
/// the wire create, so the real create path is what a listing reads back, and any
/// further ones through [`store_one_more_dataset`].
async fn fill_datasets(emulator: &Emulator, region: &str, count: usize, case: &str) -> Vec<String> {
    let mut arns: Vec<String> = Vec::new();
    for index in 0..count {
        if index == 0 {
            arns.push(create_one_dataset(emulator, region, case).await);
        } else {
            arns.push(store_one_more_dataset(emulator, region));
        }
    }
    arns
}

/// The ARNs a page of summaries reports, in the order the page reported them.
fn summary_arns(summaries: &[Value]) -> Vec<String> {
    summaries
        .iter()
        .map(|summary| {
            summary
                .get("Arn")
                .and_then(Value::as_str)
                .unwrap_or("<no Arn>")
                .to_string()
        })
        .collect()
}

/// Every dataset integration `region` reports, walked page by page with `page_size` (or
/// in one call when it is `None`), with the number of pages the walk took.
async fn walk_datasets(
    emulator: &Emulator,
    region: &str,
    page_size: Option<usize>,
    case: &str,
) -> (Vec<Value>, usize) {
    let mut seen: Vec<Value> = Vec::new();
    let mut token: Option<String> = None;
    let mut pages = 0usize;
    loop {
        let mut request = json!({});
        if let Some(size) = page_size {
            request["MaxResults"] = json!(size);
        }
        if let Some(token) = &token {
            request["NextToken"] = json!(token);
        }
        let (page, next) = list_datasets(emulator, region, &request, case).await;
        pages += 1;
        if let Some(size) = page_size {
            assert!(
                page.len() <= size,
                "case {case:?}: expected at most {size} summaries per page, got {}",
                page.len()
            );
        }
        if next.is_some() {
            assert_eq!(
                page.len(),
                page_size.unwrap_or(page.len()),
                "case {case:?}: a NextToken may only follow a page that filled the limit, got \
                 {page:?}"
            );
        }
        seen.extend(page);
        match next {
            Some(next) => token = Some(next),
            None => break,
        }
        assert!(
            pages < 64,
            "case {case:?}: expected the walk to terminate, got {pages} pages"
        );
    }
    (seen, pages)
}

/// A create answers the FIXED ARN its account and region give the integration, stores
/// the one record behind it, and every member the read and the listing report comes from
/// that record — for every request the model admits.
#[tokio::test]
async fn a_dataset_integration_create_persists_what_the_reads_report() {
    // The rows differ along what the rule generalises over: the form the role ARN takes
    // (a plain role, a role under a path, a role of another partition — every one the
    // member's own pattern admits) and whether the create carries tags and how many,
    // including a tag whose value is the empty string `TagValue`'s 0..256 length admits.
    let rows: Vec<(&str, Value)> = vec![
        ("a role and no tags", json!({ "RoleArn": DATASET_ROLE_ARN })),
        (
            "a role under a path",
            json!({ "RoleArn": "arn:aws:iam::000000000000:role/service-role/CloudWatchDataset" }),
        ),
        (
            "a role of another partition",
            json!({ "RoleArn": "arn:aws-us-gov:iam::000000000000:role/CloudWatchDataset" }),
        ),
        (
            "one tag",
            json!({ "RoleArn": DATASET_ROLE_ARN, "Tags": { "team": "observability" } }),
        ),
        (
            "two tags, one with an empty value",
            json!({ "RoleArn": DATASET_ROLE_ARN, "Tags": { "team": "observability", "env": "" } }),
        ),
    ];

    let mut answered: Vec<String> = Vec::new();
    for (case, request) in rows {
        // One emulator per case: the account holds one dataset integration per regional
        // endpoint, so each create needs a region that holds none.
        let emulator = emulator();
        let before = now_millis() as f64 / 1_000.0;
        let (status, response) = create_dataset(&emulator, HOME_REGION, &request).await;
        let after = now_millis() as f64 / 1_000.0;
        assert_eq!(
            status, 201,
            "case {case:?}: expected the modelled 201, got {status} {response:?}"
        );

        let arn = created_arn(&response);
        // The handle is the account's own integration at this endpoint, so it is the
        // well-known ARN whatever the request carried — built here by the service's own
        // constructor, so the test cannot drift from the site that builds it.
        assert_eq!(
            arn,
            singleton_dataset_integration_arn(HOME_REGION),
            "case {case:?}: expected \
             arn:aws:observabilityadmin:{HOME_REGION}:{ACCOUNT}:dataset-integration/default, got \
             {arn:?}"
        );
        // And that constructor's string is the published one, spelled out here rather
        // than read from the service, so the form is pinned and not merely agreed with —
        // and it is the same string for every create of this account and region.
        assert_eq!(
            arn,
            canonical_dataset_arn(HOME_REGION),
            "case {case:?}: expected the published ARN of the account's one integration in \
             {HOME_REGION}, got {arn:?}"
        );
        assert!(
            answered.iter().all(|earlier| *earlier == arn),
            "case {case:?}: expected every create of this account and region to answer the one \
             ARN {arn:?}, got {answered:?}"
        );
        answered.push(arn.clone());

        assert_eq!(
            member(&response, "RoleArn"),
            request.get("RoleArn"),
            "case {case:?}: expected the create to answer the RoleArn it stored, got {response:?}"
        );
        let created = instant(&response, "CreatedAt", case);
        let updated = instant(&response, "UpdatedAt", case);
        assert!(
            (before..=after).contains(&created),
            "case {case:?}: expected CreatedAt within [{before}, {after}], got {created}"
        );
        assert_eq!(
            created, updated,
            "case {case:?}: expected UpdatedAt to be the create's own instant {created}, got \
             {updated}"
        );

        // The read reports that record, member for member.
        let (status, read) = get_dataset(&emulator, HOME_REGION, &arn).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the read of {arn} to answer 200, got {status} {read:?}"
        );
        for name in ["Arn", "RoleArn", "CreatedAt", "UpdatedAt"] {
            assert_eq!(
                member(&read, name),
                member(&response, name),
                "case {case:?}: expected the read's {name} to be the create's, got {read:?}"
            );
        }

        // And so does the listing: the collection this region holds is this one
        // integration, reported from the same record.
        let (summaries, next) = list_datasets(&emulator, HOME_REGION, &json!({}), case).await;
        assert!(
            next.is_none(),
            "case {case:?}: expected no NextToken past the only page, got {next:?}"
        );
        assert_eq!(
            summaries.len(),
            1,
            "case {case:?}: expected one summary, got {summaries:?}"
        );
        for name in ["Arn", "RoleArn", "CreatedAt", "UpdatedAt"] {
            assert_eq!(
                member(&summaries[0], name),
                member(&read, name),
                "case {case:?}: expected the summary's {name} to be the read's, got {:?}",
                summaries[0]
            );
        }
        assert_eq!(
            stored_dataset_count(&emulator),
            1,
            "case {case:?}: expected the create to store exactly one record, got {}",
            stored_dataset_count(&emulator)
        );
    }
}

/// The integration is the account's ONE at the regional endpoint it was created at: a
/// second create there is the modelled 409 naming the integration already stored, and
/// the same create at another endpoint establishes that endpoint's own integration.
#[tokio::test]
async fn a_second_dataset_integration_create_at_one_endpoint_is_a_conflict() {
    let case = "a second create at the same endpoint";
    let emulator = emulator();
    let first = create_one_dataset(&emulator, HOME_REGION, case).await;

    // The rows differ along what the second create carries: the same role, another role,
    // and tags the first did not — none of them is a new integration.
    let rows: Vec<(&str, Value)> = vec![
        ("the same role again", json!({ "RoleArn": DATASET_ROLE_ARN })),
        (
            "another role",
            json!({ "RoleArn": "arn:aws:iam::000000000000:role/OtherDatasetRole" }),
        ),
        (
            "the same role with tags",
            json!({ "RoleArn": DATASET_ROLE_ARN, "Tags": { "team": "observability" } }),
        ),
    ];
    for (row, request) in rows {
        let (status, response) = create_dataset(&emulator, HOME_REGION, &request).await;
        assert_eq!(
            status, 409,
            "case {row:?}: expected the modelled 409, got {status} {response:?}"
        );
        assert_eq!(
            error_code(&response),
            "ConflictException",
            "case {row:?}: expected ConflictException, got {response:?}"
        );
        assert_eq!(
            response.get("Message").and_then(Value::as_str),
            Some(DATASET_ALREADY_EXISTS_MESSAGE),
            "case {row:?}: expected the already-exists sentence, got {response:?}"
        );
        assert_eq!(
            response.get("ResourceId").and_then(Value::as_str),
            Some(first.as_str()),
            "case {row:?}: expected the refusal to name the integration already stored, got \
             {response:?}"
        );
        assert_eq!(
            stored_dataset_count(&emulator),
            1,
            "case {row:?}: expected the refused create to store nothing, got {} records",
            stored_dataset_count(&emulator)
        );
    }

    // The first integration is untouched, and another endpoint has its own slot.
    let (status, read) = get_dataset(&emulator, HOME_REGION, &first).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the stored integration to still read back, got {status} {read:?}"
    );
    let elsewhere = create_one_dataset(&emulator, OTHER_REGION, case).await;
    assert_eq!(
        elsewhere,
        canonical_dataset_arn(OTHER_REGION),
        "case {case:?}: expected the integration in {OTHER_REGION} to carry the ARN its own \
         account and region give it, got {elsewhere}"
    );
    assert_ne!(
        elsewhere, first,
        "case {case:?}: expected the create in {OTHER_REGION} to be its own integration, got \
         {elsewhere}"
    );
    assert_eq!(
        stored_dataset_count(&emulator),
        2,
        "case {case:?}: expected one record per endpoint, got {}",
        stored_dataset_count(&emulator)
    );
}

/// A listing reports every dataset integration of the caller's own region and none of
/// another region's, whatever the number each region holds — and it changes nothing a
/// later caller sees.
#[tokio::test]
async fn a_dataset_integration_listing_reports_this_regions_integrations_and_changes_nothing() {
    // The rows differ along what the rule generalises over: how many integrations the
    // caller's region holds (none, one, several) and how many another region holds
    // beside them. Only the first of each is reachable through the wire — the account is
    // served one per endpoint — so the rest are pre-filled directly.
    for (case, home, other) in [
        ("no integration at all", 0usize, 0usize),
        ("one integration, nothing elsewhere", 1, 0),
        ("one integration beside another region's", 1, 2),
        ("several integrations beside another region's", 4, 3),
        ("nothing here, several elsewhere", 0, 2),
    ] {
        let emulator = emulator();
        let home_arns: Vec<String> = fill_datasets(&emulator, HOME_REGION, home, case).await;
        let other_arns: Vec<String> = fill_datasets(&emulator, OTHER_REGION, other, case).await;

        let (summaries, pages) = walk_datasets(&emulator, HOME_REGION, None, case).await;
        assert_eq!(
            pages, 1,
            "case {case:?}: expected one unpaged call to answer every integration, got {pages} \
             pages"
        );
        let mut listed = summary_arns(&summaries);
        let mut expected = home_arns.clone();
        listed.sort();
        expected.sort();
        assert_eq!(
            listed, expected,
            "case {case:?}: expected the listing to report exactly {HOME_REGION}'s integrations, \
             got {summaries:?}"
        );
        for arn in &listed {
            // The summary and the read of the same integration cannot disagree.
            let (status, read) = get_dataset(&emulator, HOME_REGION, arn).await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected the read of {arn} to answer 200, got {status} {read:?}"
            );
            let summary = summaries
                .iter()
                .find(|summary| {
                    summary.get("Arn").and_then(Value::as_str) == Some(arn.as_str())
                })
                .unwrap_or_else(|| panic!("case {case:?}: {arn} was just listed"));
            for name in ["Arn", "RoleArn", "CreatedAt", "UpdatedAt"] {
                assert_eq!(
                    member(summary, name),
                    member(&read, name),
                    "case {case:?}: expected the summary's {name} to be the read's, got {summary:?}"
                );
            }
        }

        // The other region's listing is its own, and neither listing moved a record.
        let (elsewhere, _) = walk_datasets(&emulator, OTHER_REGION, None, case).await;
        let mut elsewhere_arns = summary_arns(&elsewhere);
        let mut expected_elsewhere = other_arns.clone();
        elsewhere_arns.sort();
        expected_elsewhere.sort();
        assert_eq!(
            elsewhere_arns, expected_elsewhere,
            "case {case:?}: expected {OTHER_REGION}'s listing to report its own integrations, got \
             {elsewhere:?}"
        );
        assert_eq!(
            stored_dataset_count(&emulator),
            home + other,
            "case {case:?}: expected the listings to leave all {} records alone, got {}",
            home + other,
            stored_dataset_count(&emulator)
        );
    }
}

/// `MaxResults` bounds one page and the `NextToken` beside it resumes exactly where that
/// page stopped: for every page size, the walk reports each integration once.
#[tokio::test]
async fn dataset_integration_pages_cover_the_collection_once_each() {
    // The sizes span the page size against the number of integrations: under, equal to
    // and over the count, including the smallest size the model admits and one size the
    // count is an exact multiple of.
    let count = 6usize;
    let case = "paged walk";
    let emulator = emulator();
    let created = fill_datasets(&emulator, HOME_REGION, count, case).await;
    assert_eq!(
        created.len(),
        count,
        "case {case:?}: expected {count} integrations to walk, got {created:?}"
    );
    let (unpaged, _) = walk_datasets(&emulator, HOME_REGION, None, case).await;
    let order = summary_arns(&unpaged);

    for size in [1usize, 2, 3, 5, count, count + 1, 100] {
        let row = format!("MaxResults {size} over {count} integrations");
        let (seen, pages) = walk_datasets(&emulator, HOME_REGION, Some(size), &row).await;
        assert_eq!(
            summary_arns(&seen),
            order,
            "case {row:?}: expected the paged walk to report the unpaged order once each, got \
             {seen:?}"
        );
        let expected_pages = count / size + usize::from(!count.is_multiple_of(size));
        assert_eq!(
            pages,
            expected_pages.max(1),
            "case {row:?}: expected {} pages, got {pages}",
            expected_pages.max(1)
        );
    }
}

/// `MaxResults` is served at each bound its own shape publishes and refused past either
/// one, and a refused call reports no page and leaves the collection alone.
#[tokio::test]
async fn dataset_integration_max_results_is_served_at_each_published_bound() {
    // The bounds are the ones `ListDatasetIntegrationsMaxResults` declares:
    // smithy_query(query="shape",shape="ListDatasetIntegrationsMaxResults") reports
    // range 1..100. The rows are each bound, one step past each bound, and a value
    // beyond any page a caller could ask for.
    const MIN_MAX_RESULTS: i64 = 1;
    const MAX_MAX_RESULTS: i64 = 100;
    let count = 3usize;
    let case = "MaxResults bounds";
    let emulator = emulator();
    fill_datasets(&emulator, HOME_REGION, count, case).await;
    let (everything, _) = walk_datasets(&emulator, HOME_REGION, None, case).await;

    for served in [MIN_MAX_RESULTS, MAX_MAX_RESULTS] {
        let row = format!("MaxResults {served}, a published bound");
        let (page, next) = list_datasets(
            &emulator,
            HOME_REGION,
            &json!({ "MaxResults": served }),
            &row,
        )
        .await;
        let expected_len = (served as usize).min(count);
        assert_eq!(
            page.len(),
            expected_len,
            "case {row:?}: expected {expected_len} summaries, got {page:?}"
        );
        assert_eq!(
            summary_arns(&page),
            summary_arns(&everything[..expected_len]),
            "case {row:?}: expected the page to be the first {expected_len} of the listing's own \
             order, got {page:?}"
        );
        assert_eq!(
            next.is_some(),
            expected_len < count,
            "case {row:?}: a NextToken follows a page only when something is left beyond it, got \
             {next:?}"
        );
    }

    for refused in [
        MIN_MAX_RESULTS - 1,
        MAX_MAX_RESULTS + 1,
        -1,
        i64::from(i32::MAX),
    ] {
        let row = format!("MaxResults {refused}, outside the modelled range");
        let (status, response) = call(
            &emulator,
            HOME_REGION,
            "/ListDatasetIntegrations",
            &json!({ "MaxResults": refused }),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {row:?}: expected the modelled 400, got {status} {response:?}"
        );
        assert_eq!(
            error_code(&response),
            "ValidationException",
            "case {row:?}: expected ValidationException, got {response:?}"
        );
        assert!(
            response.get("DatasetIntegrationSummaries").is_none(),
            "case {row:?}: expected a refusal to report no page, got {response:?}"
        );
    }

    // The refusals neither stored nor retired anything, so the collection still reads
    // back exactly as it did.
    let (after, _) = walk_datasets(&emulator, HOME_REGION, None, case).await;
    assert_eq!(
        summary_arns(&after),
        summary_arns(&everything),
        "case {case:?}: expected the refused calls to leave the collection alone, got {after:?}"
    );
}

/// A `NextToken` this operation did not issue is refused with the modelled 400, and a
/// token it did issue is served.
#[tokio::test]
async fn a_dataset_integration_next_token_this_operation_did_not_issue_is_refused() {
    let case = "forged token";
    let emulator = emulator();
    fill_datasets(&emulator, HOME_REGION, 3, case).await;
    let (_, issued) = list_datasets(&emulator, HOME_REGION, &json!({ "MaxResults": 1 }), case).await;
    let issued = issued.expect("a page that stopped short of the store issues a NextToken");

    // The rows differ along the ways a token can fail to carry a resource id this
    // operation hands out: not hex at all, hex that is not UTF-8, hex of free text, hex
    // of an ARN rather than the id inside it, an id one digit short of the minted form,
    // an id in upper case, and the issued token with one hex digit dropped.
    let rows: Vec<(&str, String)> = vec![
        ("not hex at all", "not-a-token".to_string()),
        ("hex that is not UTF-8", "ff".to_string()),
        (
            "hex of a value no resource id can take",
            hex::encode("Not An Id"),
        ),
        (
            "hex of an ARN rather than an id",
            hex::encode(canonical_dataset_arn(HOME_REGION)),
        ),
        ("hex of an id one digit short", hex::encode("f".repeat(31))),
        ("hex of an id in upper case", hex::encode("F".repeat(32))),
        (
            "the issued token with one hex digit dropped",
            issued[..issued.len() - 1].to_string(),
        ),
    ];
    for (row, token) in rows {
        let (status, response) = call(
            &emulator,
            HOME_REGION,
            "/ListDatasetIntegrations",
            &json!({ "NextToken": token }),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {row:?}: expected 400 for {token:?}, got {status} {response:?}"
        );
        assert_eq!(
            error_code(&response),
            "ValidationException",
            "case {row:?}: expected ValidationException, got {response:?}"
        );
    }

    // The token the operation did issue still resumes the walk.
    let (page, _) = list_datasets(
        &emulator,
        HOME_REGION,
        &json!({ "MaxResults": 1, "NextToken": issued }),
        "the issued token",
    )
    .await;
    assert_eq!(
        page.len(),
        1,
        "case {:?}: expected the issued token to resume the walk, got {page:?}",
        "the issued token"
    );

    // And a token of a form this operation issues whose id the store does not hold is a
    // POSITION, not a forgery: the page resumes AT it. This id sorts past every stored
    // one, so nothing is left beyond it and the page is empty and final.
    let row = "a well-formed id the store does not hold";
    let (page, next) = list_datasets(
        &emulator,
        HOME_REGION,
        &json!({ "NextToken": hex::encode("f".repeat(32)) }),
        row,
    )
    .await;
    assert!(
        page.is_empty() && next.is_none(),
        "case {row:?}: expected the page after the last position to be empty and final, got \
         {page:?} with {next:?}"
    );
}

/// The ARN is the only handle on a dataset integration, and the only one that resolves
/// in a region is that region's own: anything else, and a region that holds none, is the
/// modelled 404.
#[tokio::test]
async fn an_arn_that_names_no_dataset_integration_is_a_404() {
    let case = "unresolvable read";
    // A second emulator, whose account has created nothing: the state a caller is in
    // before any create. Bound before the one below shadows the constructor.
    let empty = emulator();
    let emulator = emulator();
    let home = create_one_dataset(&emulator, HOME_REGION, case).await;
    let elsewhere = create_one_dataset(&emulator, OTHER_REGION, case).await;

    // The rows differ along which field of the ARN fails to resolve, and along the region
    // the request is signed for.
    let rows: Vec<(&str, String, &str)> = vec![
        (
            "another region's integration",
            elsewhere.clone(),
            HOME_REGION,
        ),
        (
            "this integration read from another region",
            home.clone(),
            OTHER_REGION,
        ),
        (
            "an ARN of a region holding none",
            canonical_dataset_arn("ap-south-1"),
            HOME_REGION,
        ),
        (
            "an ARN of another account",
            format!(
                "arn:aws:observabilityadmin:{HOME_REGION}:000000000001:dataset-integration/default"
            ),
            HOME_REGION,
        ),
        (
            "an ARN of another partition",
            format!(
                "arn:aws-us-gov:observabilityadmin:{HOME_REGION}:{ACCOUNT}:dataset-integration/default"
            ),
            HOME_REGION,
        ),
        (
            "an ARN of another resource type",
            format!("arn:aws:observabilityadmin:{HOME_REGION}:{ACCOUNT}:telemetry-rule/default"),
            HOME_REGION,
        ),
        (
            "an ARN whose resource type token is unseparated",
            format!(
                "arn:aws:observabilityadmin:{HOME_REGION}:{ACCOUNT}:datasetintegration/default"
            ),
            HOME_REGION,
        ),
        (
            "an ARN naming another id of this resource type",
            format!(
                "arn:aws:observabilityadmin:{HOME_REGION}:{ACCOUNT}:dataset-integration/\
                 d72d562ff8ab470da7fe2feb36bb8ed3"
            ),
            HOME_REGION,
        ),
    ];
    for (row, candidate, region) in rows {
        assert_dataset_not_found(&emulator, region, &candidate, row).await;
    }

    // A region whose account holds no integration at all answers the same 404 for its
    // own canonical ARN — which is what a caller holds before any create.
    assert_dataset_not_found(
        &empty,
        HOME_REGION,
        &canonical_dataset_arn(HOME_REGION),
        "no integration created yet",
    )
    .await;

    // Each integration still resolves from its own region, so none of the refusals above
    // touched the store.
    for (arn, region) in [(&home, HOME_REGION), (&elsewhere, OTHER_REGION)] {
        let (status, read) = get_dataset(&emulator, region, arn).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected {arn} to still read back in {region}, got {status} {read:?}"
        );
    }
}

/// An update moves the role the record carries, leaves its ARN and its `CreatedAt`
/// alone, and is what the read and the listing report afterwards — for every role the
/// model admits.
#[tokio::test]
async fn a_dataset_integration_update_moves_the_role_the_reads_report() {
    let case = "update the role";
    let emulator = emulator();
    let arn = create_one_dataset(&emulator, HOME_REGION, case).await;
    let (_, created_read) = get_dataset(&emulator, HOME_REGION, &arn).await;
    let created = instant(&created_read, "CreatedAt", case);

    // The rows differ along the form the new role ARN takes — every one the member's own
    // pattern admits — and include the role the record already carries, since the same
    // update submitted again leaves the same role on it.
    let rows: Vec<(&str, &str)> = vec![
        (
            "another plain role",
            "arn:aws:iam::000000000000:role/OtherCloudWatchDataset",
        ),
        (
            "a role under a path",
            "arn:aws:iam::000000000000:role/service-role/CloudWatchDataset",
        ),
        (
            "a role of another partition",
            "arn:aws-us-gov:iam::000000000000:role/CloudWatchDataset",
        ),
        ("the role it already carries", DATASET_ROLE_ARN),
        ("that same role once more", DATASET_ROLE_ARN),
    ];
    for (row, role) in rows {
        let (status, response) = call(
            &emulator,
            HOME_REGION,
            "/UpdateDatasetIntegration",
            &json!({ "Arn": arn, "RoleArn": role }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {row:?}: expected the modelled 200, got {status} {response:?}"
        );
        assert_eq!(
            member(&response, "Arn").and_then(Value::as_str),
            Some(arn.as_str()),
            "case {row:?}: expected the update to answer the integration's own ARN, got \
             {response:?}"
        );
        assert_eq!(
            member(&response, "RoleArn").and_then(Value::as_str),
            Some(role),
            "case {row:?}: expected the update to answer the role it stored, got {response:?}"
        );
        assert_eq!(
            instant(&response, "CreatedAt", row),
            created,
            "case {row:?}: expected CreatedAt to stay the create's instant {created}, got \
             {response:?}"
        );
        let updated = instant(&response, "UpdatedAt", row);
        assert!(
            updated >= created,
            "case {row:?}: expected UpdatedAt at or after CreatedAt {created}, got {updated}"
        );

        // The read and the listing report the record the update left.
        let (status, read) = get_dataset(&emulator, HOME_REGION, &arn).await;
        assert_eq!(
            status, 200,
            "case {row:?}: expected the updated integration to read back, got {status} {read:?}"
        );
        let (summaries, _) = list_datasets(&emulator, HOME_REGION, &json!({}), row).await;
        assert_eq!(
            summaries.len(),
            1,
            "case {row:?}: expected the one integration, got {summaries:?}"
        );
        for name in ["Arn", "RoleArn", "CreatedAt", "UpdatedAt"] {
            assert_eq!(
                member(&read, name),
                member(&response, name),
                "case {row:?}: expected the read's {name} to be the update's, got {read:?}"
            );
            assert_eq!(
                member(&summaries[0], name),
                member(&response, name),
                "case {row:?}: expected the summary's {name} to be the update's, got {:?}",
                summaries[0]
            );
        }
        assert_eq!(
            stored_dataset_count(&emulator),
            1,
            "case {row:?}: expected the update to store no second record, got {}",
            stored_dataset_count(&emulator)
        );
    }

    // An ARN that names no dataset integration of this caller is the same 404 a read of
    // it answers, and it writes nothing.
    let (_, before) = get_dataset(&emulator, HOME_REGION, &arn).await;
    for (row, candidate) in [
        ("another region's integration", canonical_dataset_arn(OTHER_REGION)),
        (
            "an ARN of another account",
            format!(
                "arn:aws:observabilityadmin:{HOME_REGION}:000000000001:dataset-integration/default"
            ),
        ),
        (
            "an ARN whose resource type token is unseparated",
            format!(
                "arn:aws:observabilityadmin:{HOME_REGION}:{ACCOUNT}:datasetintegration/default"
            ),
        ),
    ] {
        let (status, response) = call(
            &emulator,
            HOME_REGION,
            "/UpdateDatasetIntegration",
            &json!({ "Arn": candidate, "RoleArn": DATASET_ROLE_ARN }),
        )
        .await;
        assert_eq!(
            status, 404,
            "case {row:?} ({candidate}): expected 404, got {status} {response:?}"
        );
        assert_eq!(
            error_code(&response),
            "ResourceNotFoundException",
            "case {row:?}: expected ResourceNotFoundException, got {response:?}"
        );
        assert_eq!(
            response.get("Message").and_then(Value::as_str),
            Some(DATASET_NOT_FOUND_MESSAGE),
            "case {row:?}: expected the not-found sentence, got {response:?}"
        );
        assert_eq!(
            response.get("ResourceId").and_then(Value::as_str),
            Some(candidate.as_str()),
            "case {row:?}: expected the refusal to report the requested ARN, got {response:?}"
        );
    }
    let (_, after) = get_dataset(&emulator, HOME_REGION, &arn).await;
    assert_eq!(
        after, before,
        "case {case:?}: expected the refused updates to leave the record alone, got {after:?}"
    );
}

/// A delete retires the account's integration at one endpoint: the read is the 404
/// afterwards, the listing reports it no more, a create is served again under the same
/// fixed ARN, and a delete that retires nothing is the modelled 404.
#[tokio::test]
async fn a_dataset_integration_delete_retires_it_and_frees_the_endpoint() {
    let case = "delete and recreate";
    let emulator = emulator();
    let home = create_one_dataset(&emulator, HOME_REGION, case).await;
    let elsewhere = create_one_dataset(&emulator, OTHER_REGION, case).await;

    // An ARN that names no dataset integration of this caller retires nothing: the rows
    // differ along which field of the ARN fails to resolve.
    for (row, candidate) in [
        ("another region's integration", elsewhere.clone()),
        (
            "an ARN of another account",
            format!(
                "arn:aws:observabilityadmin:{HOME_REGION}:000000000001:dataset-integration/default"
            ),
        ),
        (
            "an ARN of another partition",
            format!(
                "arn:aws-us-gov:observabilityadmin:{HOME_REGION}:{ACCOUNT}:dataset-integration/default"
            ),
        ),
        (
            "an ARN of another resource type",
            format!("arn:aws:observabilityadmin:{HOME_REGION}:{ACCOUNT}:telemetry-rule/default"),
        ),
        (
            "an ARN whose resource type token is unseparated",
            format!(
                "arn:aws:observabilityadmin:{HOME_REGION}:{ACCOUNT}:datasetintegration/default"
            ),
        ),
    ] {
        let (status, response) = delete_dataset(&emulator, HOME_REGION, &candidate).await;
        assert_eq!(
            status, 404,
            "case {row:?} ({candidate}): expected 404, got {status} {response:?}"
        );
        assert_eq!(
            error_code(&response),
            "ResourceNotFoundException",
            "case {row:?}: expected ResourceNotFoundException, got {response:?}"
        );
        assert_eq!(
            response.get("Message").and_then(Value::as_str),
            Some(DATASET_NOT_FOUND_MESSAGE),
            "case {row:?}: expected the not-found sentence, got {response:?}"
        );
    }
    assert_eq!(
        stored_dataset_count(&emulator),
        2,
        "case {case:?}: expected the refused deletes to retire nothing, got {} records",
        stored_dataset_count(&emulator)
    );

    // The delete of the account's own integration retires it, and only that endpoint's.
    let (status, response) = delete_dataset(&emulator, HOME_REGION, &home).await;
    assert_eq!(
        status, 204,
        "case {case:?}: expected the modelled 204, got {status} {response:?}"
    );
    assert_dataset_not_found(&emulator, HOME_REGION, &home, "the retired integration").await;
    let (summaries, next) = list_datasets(&emulator, HOME_REGION, &json!({}), case).await;
    assert!(
        summaries.is_empty() && next.is_none(),
        "case {case:?}: expected {HOME_REGION}'s listing to report nothing, got {summaries:?} \
         with {next:?}"
    );
    let (status, read) = get_dataset(&emulator, OTHER_REGION, &elsewhere).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected {OTHER_REGION}'s integration to be untouched, got {status} \
         {read:?}"
    );

    // A repeat retires nothing, so it reports the resource is not there.
    let (status, response) = delete_dataset(&emulator, HOME_REGION, &home).await;
    assert_eq!(
        status, 404,
        "case {case:?}: expected a repeat of the delete to answer 404, got {status} {response:?}"
    );
    assert_eq!(
        error_code(&response),
        "ResourceNotFoundException",
        "case {case:?}: expected ResourceNotFoundException, got {response:?}"
    );

    // The endpoint is free again, and the integration created there carries the same
    // fixed ARN as the one that was retired.
    let again = create_one_dataset(&emulator, HOME_REGION, case).await;
    assert_eq!(
        again, home,
        "case {case:?}: expected the re-created integration to carry the ARN its account and \
         region give it, got {again}"
    );
    let (status, read) = get_dataset(&emulator, HOME_REGION, &again).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the re-created integration to read back, got {status} {read:?}"
    );
}

/// The dataset integration's handle is a CONSTANT of the caller's identity: the create
/// answers the well-known ARN of the account's one integration at the endpoint the
/// request was signed for — the fixed resource text under that caller's partition,
/// region and account, with nothing generated per call — so a client that built the ARN
/// itself, never having read a create's response, addresses the integration the create
/// established, and a second create there is the singleton's conflict.
#[tokio::test]
async fn a_dataset_integration_handle_is_the_accounts_well_known_arn() {
    /// AWS's sentence for a create while the account already holds an integration at the
    /// endpoint, asserted here as text so the wording is pinned independently of the
    /// constant the handler reads it from.
    const CONFLICT_SENTENCE: &str = "Dataset integration already exists for this account.";

    // The rows differ along what the rule takes from the caller — the region the request
    // is signed for — and along the role ARN the create carries, which is the one input
    // the operation has and which the handle does not depend on at all.
    let rows: Vec<(&str, &str, &str)> = vec![
        ("the home endpoint", HOME_REGION, DATASET_ROLE_ARN),
        (
            "another endpoint, with a role under a path",
            OTHER_REGION,
            "arn:aws:iam::000000000000:role/service-role/CloudWatchDataset",
        ),
        (
            "an endpoint in another geography",
            "ap-southeast-2",
            "arn:aws:iam::000000000000:role/OtherDatasetRole",
        ),
        ("the partition's first endpoint", "us-east-1", DATASET_ROLE_ARN),
    ];

    for (case, region, role_arn) in rows {
        // The ARN an AWS client builds for this account singleton, written out here
        // rather than read back from the service: ':observabilityadmin:' and
        // ':dataset-integration/default' are fixed text, and the partition, region and
        // account are the caller's own.
        let well_known =
            format!("arn:aws:observabilityadmin:{region}:{ACCOUNT}:dataset-integration/default");

        let emulator = emulator();
        let (status, created) =
            create_dataset(&emulator, region, &json!({ "RoleArn": role_arn })).await;
        assert_eq!(
            status, 201,
            "case {case:?}: expected the modelled 201, got {status} {created:?}"
        );
        assert_eq!(
            created_arn(&created),
            well_known,
            "case {case:?}: expected the create to answer {well_known}, got {created:?}"
        );
        assert_eq!(
            created.get("RoleArn").and_then(Value::as_str),
            Some(role_arn),
            "case {case:?}: expected the create to echo the role it stored, got {created:?}"
        );

        // A caller that constructed the ARN itself reads the record the create stored.
        let (status, read) = get_dataset(&emulator, region, &well_known).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the read of {well_known} to answer 200, got {status} \
             {read:?}"
        );
        for name in ["Arn", "RoleArn", "CreatedAt", "UpdatedAt"] {
            assert_eq!(
                member(&read, name),
                member(&created, name),
                "case {case:?}: expected the read's {name} to be the create's, got {read:?}"
            );
        }

        // The listing reports that one integration under the same handle.
        let (summaries, _) = list_datasets(&emulator, region, &json!({}), case).await;
        assert_eq!(
            summary_arns(&summaries),
            vec![well_known.clone()],
            "case {case:?}: expected the listing to report {well_known} alone, got {summaries:?}"
        );

        // A second create at the endpoint is the singleton's conflict, never a second
        // handle, and it names the integration already stored.
        let (status, again) =
            create_dataset(&emulator, region, &json!({ "RoleArn": role_arn })).await;
        assert_eq!(
            status, 409,
            "case {case:?}: expected the modelled 409, got {status} {again:?}"
        );
        assert_eq!(
            error_code(&again),
            "ConflictException",
            "case {case:?}: expected ConflictException, got {again:?}"
        );
        assert_eq!(
            again.get("Message").and_then(Value::as_str),
            Some(CONFLICT_SENTENCE),
            "case {case:?}: expected {CONFLICT_SENTENCE:?}, got {again:?}"
        );
        assert_eq!(
            again.get("ResourceId").and_then(Value::as_str),
            Some(well_known.as_str()),
            "case {case:?}: expected the refusal to name {well_known}, got {again:?}"
        );

        // Nothing about the handle is per-call: an independent store, created from
        // another role, answers the very same ARN at the same endpoint.
        let other = crate::telemetry_rules::emulator();
        let (status, elsewhere) =
            create_dataset(&other, region, &json!({ "RoleArn": DATASET_ROLE_ARN })).await;
        assert_eq!(
            status, 201,
            "case {case:?}: expected the modelled 201, got {status} {elsewhere:?}"
        );
        assert_eq!(
            created_arn(&elsewhere),
            well_known,
            "case {case:?}: expected a second, independent create to answer the same \
             {well_known}, got {elsewhere:?}"
        );
    }

    // The only field of the handle that varies is the region the request was signed for:
    // two endpoints of one account differ there and nowhere else.
    let emulator = emulator();
    let mut minted: Vec<String> = Vec::new();
    for region in [HOME_REGION, OTHER_REGION] {
        let (status, created) =
            create_dataset(&emulator, region, &json!({ "RoleArn": DATASET_ROLE_ARN })).await;
        assert_eq!(
            status, 201,
            "case {region:?}: expected the modelled 201, got {status} {created:?}"
        );
        minted.push(created_arn(&created));
    }
    assert_eq!(
        minted,
        vec![
            format!(
                "arn:aws:observabilityadmin:{HOME_REGION}:{ACCOUNT}:dataset-integration/default"
            ),
            format!(
                "arn:aws:observabilityadmin:{OTHER_REGION}:{ACCOUNT}:dataset-integration/default"
            ),
        ],
        "expected one integration per endpoint, differing only in the ARN's region, got {minted:?}"
    );
}
