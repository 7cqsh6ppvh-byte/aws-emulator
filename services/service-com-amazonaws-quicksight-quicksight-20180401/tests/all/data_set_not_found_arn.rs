// SPDX-License-Identifier: CC0-1.0

//! How a not-found refusal names the data set it is about, over generated addresses.
//!
//! Every case drives the real wire path — `MultiServiceRouter::dispatch` with a signed
//! restJson1 request — so what is asserted is what a QuickSight SDK client would see:
//! the status, the error code, and the message body the handler rendered.
//!
//! The rule under test is an invariant rather than one recorded sentence: a refusal about
//! a data set the account holds none of reports the resource by the very ARN the live
//! data set carries — fixed text `"DataSet "` and `" is not found"` around that ARN, with
//! no trailing period and no bare id — and every operation keyed on a `DataSetId` reports
//! it the same way, so the wording does not depend on which call a client made. The ARN
//! itself is derived from the region the request was signed for and the request's own
//! `AwsAccountId` and `DataSetId` path labels.
//!
//! So each case is a generated address — a random region, a random 12-digit account and a
//! random `DataSetId` of random length and composition — and the expected ARN is read back
//! out of the live resource instead of being written into the test: create the data set,
//! take the ARN it reports, delete it, and require every data-set-keyed operation's
//! refusal to name that same string. The generator is seeded from entropy and the seed is
//! reported with every failure so a case can be replayed; the case count is bounded and
//! nothing is written to disk.
//!
//! The last suite is the other half of that rule, for the one path that does NOT name the
//! data set by an ARN: an operation addressed at an INGESTION of a data set reports a data
//! set the account holds none of as the prepared data source the refresh would have
//! loaded, named by the `DataSetId` label the request itself carried — fixed text
//! `"PreparedDataSource "` and `" is not found."` around that bare id, terminating period
//! included — and leaves `ResourceNotFoundException`'s optional `ResourceType` member
//! unset, so nothing of the emulator's own region or account rendering reaches the caller
//! and no classification is reported for a miss the service does not classify. It too is
//! driven over generated addresses rather than over one recorded id.

use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};
use serde_json::{json, Value};

use super::data_source_data_set_lifecycle::Harness;
use super::refresh_schedule_lifecycle::daily_schedule;

/// How many generated addresses one run exercises. Bounded, so the suite stays fast.
const CASES: usize = 8;

/// The regions a case can sign for; the handlers take the region from the request's
/// SigV4 credential scope, so this is what varies the region half of the ARN.
const REGIONS: [&str; 4] = ["us-west-2", "us-east-1", "eu-central-1", "ap-southeast-2"];

/// The characters a generated `DataSetId` is drawn from. `ResourceId` carries no length
/// bound and no pattern, so the service accepts any id; these are the ones that also
/// travel unescaped in the URI path label.
/// Source: smithy_query(query="shape", shape="ResourceId").
const ID_ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_-";

/// The longest generated id. The model sets no ceiling; this keeps a case's URI short.
const MAX_ID_LEN: usize = 48;

/// One operation keyed on a `DataSetId`: its name, its HTTP method, the path suffix after
/// `/accounts/{AwsAccountId}/data-sets/{DataSetId}`, and the request body it needs.
/// Source: smithy_query(query="operation", operation="DescribeDataSet,DeleteDataSet,\
/// DescribeDataSetPermissions,UpdateDataSetPermissions,CreateRefreshSchedule,\
/// DescribeRefreshSchedule,ListRefreshSchedules").
struct DataSetCall {
    operation: &'static str,
    method: &'static str,
    suffix: &'static str,
    body: Option<Value>,
}

/// Every operation this crate serves that is keyed on a `DataSetId`: the read, the
/// delete, the two permission calls, and the refresh-schedule calls addressed through the
/// data set they belong to.
fn data_set_calls() -> Vec<DataSetCall> {
    vec![
        DataSetCall {
            operation: "DescribeDataSet",
            method: "GET",
            suffix: "",
            body: None,
        },
        DataSetCall {
            operation: "DeleteDataSet",
            method: "DELETE",
            suffix: "",
            body: None,
        },
        DataSetCall {
            operation: "DescribeDataSetPermissions",
            method: "GET",
            suffix: "/permissions",
            body: None,
        },
        DataSetCall {
            operation: "UpdateDataSetPermissions",
            method: "POST",
            suffix: "/permissions",
            body: Some(json!({})),
        },
        DataSetCall {
            operation: "CreateRefreshSchedule",
            method: "POST",
            suffix: "/refresh-schedules",
            body: Some(json!({ "Schedule": daily_schedule("nightly", "DAILY") })),
        },
        DataSetCall {
            operation: "DescribeRefreshSchedule",
            method: "GET",
            suffix: "/refresh-schedules/nightly",
            body: None,
        },
        DataSetCall {
            operation: "ListRefreshSchedules",
            method: "GET",
            suffix: "/refresh-schedules",
            body: None,
        },
    ]
}

/// A generated `DataSetId`: a random length over [`ID_ALPHABET`], so a case varies the
/// id's length and composition rather than re-running one recorded id.
fn generated_id(rng: &mut StdRng) -> String {
    let len = rng.random_range(1..=MAX_ID_LEN);
    (0..len)
        .map(|_| char::from(ID_ALPHABET[rng.random_range(0..ID_ALPHABET.len())]))
        .collect()
}

/// A generated `AwsAccountId`: twelve digits, as the member's length bound and pattern
/// `^[0-9]{12}$` require.
/// Source: smithy_query(query="shape", shape="AwsAccountId").
fn generated_account(rng: &mut StdRng) -> String {
    (0..12)
        .map(|_| char::from(b'0' + rng.random_range(0..10u8)))
        .collect()
}

/// A one-entry `PhysicalTableMap` reading `data_source_arn`, so a case can create the data
/// set whose ARN a refusal has to name.
fn relational_table_map(data_source_arn: &str) -> Value {
    json!({
        "orders-table": {
            "RelationalTable": {
                "DataSourceArn": data_source_arn,
                "Schema": "public",
                "Name": "orders",
                "InputColumns": [{ "Name": "order_id", "Type": "INTEGER" }],
            }
        }
    })
}

/// Create one data source and one data set of `import_mode` at
/// `(region, account, data_set_id)`, and answer the ARN the data-set create reported.
async fn create_data_set(
    harness: &Harness,
    seed: u64,
    case: &str,
    region: &str,
    account: &str,
    data_set_id: &str,
    import_mode: &str,
) -> String {
    let data_source_id = format!("src-{data_set_id}");
    let (status, body) = harness
        .call_in_region(
            region,
            "POST",
            &format!("/accounts/{account}/data-sources"),
            Some(json!({
                "DataSourceId": data_source_id,
                "Name": "a generated source",
                "Type": "ATHENA",
            })),
        )
        .await;
    assert_eq!(
        status, 202,
        "seed {seed}, case {case:?}: the data-source create expected 202, got {status} \
         with {body}"
    );
    let source_arn = body["Arn"]
        .as_str()
        .unwrap_or_else(|| {
            panic!("seed {seed}, case {case:?}: the data-source create reported no Arn: {body}")
        })
        .to_string();

    let (status, body) = harness
        .call_in_region(
            region,
            "POST",
            &format!("/accounts/{account}/data-sets"),
            Some(json!({
                "DataSetId": data_set_id,
                "Name": "a generated set",
                "ImportMode": import_mode,
                "PhysicalTableMap": relational_table_map(&source_arn),
            })),
        )
        .await;
    assert_eq!(
        status, 200,
        "seed {seed}, case {case:?}: the data-set create expected 200, got {status} with {body}"
    );
    body["Arn"]
        .as_str()
        .unwrap_or_else(|| {
            panic!("seed {seed}, case {case:?}: the data-set create reported no Arn: {body}")
        })
        .to_string()
}

/// One data-set-keyed operation, addressed to `(account, data_set_id)` in `region`.
async fn call_data_set(
    harness: &Harness,
    call: &DataSetCall,
    region: &str,
    account: &str,
    data_set_id: &str,
) -> (u16, Value) {
    harness
        .call_in_region(
            region,
            call.method,
            &format!(
                "/accounts/{account}/data-sets/{data_set_id}{suffix}",
                suffix = call.suffix
            ),
            call.body.clone(),
        )
        .await
}

/// Require every data-set operation keyed on `(region, account, data_set_id)` to refuse
/// with 404, `ResourceNotFoundException` and the message naming `expected_arn`.
async fn assert_not_found_by_arn(
    harness: &Harness,
    case: &str,
    seed: u64,
    region: &str,
    account: &str,
    data_set_id: &str,
    expected_arn: &str,
) {
    let expected = format!("DataSet {expected_arn} is not found");
    for call in data_set_calls() {
        let operation = call.operation;
        let (status, body) = call_data_set(harness, &call, region, account, data_set_id).await;
        assert_eq!(
            status, 404,
            "seed {seed}, case {case:?}/{operation}: expected 404 for a data set the \
             account holds none of, got {status} with {body}"
        );
        assert_eq!(
            body["__type"],
            json!("ResourceNotFoundException"),
            "seed {seed}, case {case:?}/{operation}: expected ResourceNotFoundException, \
             got {body}"
        );
        assert_eq!(
            body["Message"],
            json!(expected),
            "seed {seed}, case {case:?}/{operation}: expected Message {expected:?}, got {body}"
        );
    }
}

#[tokio::test]
async fn every_data_set_refusal_names_the_arn_the_live_data_set_reported() {
    let seed: u64 = rand::random();
    // The seed, so a failing case can be replayed exactly.
    println!("data-set not-found ARN property seed: {seed}");
    let mut rng = StdRng::seed_from_u64(seed);
    let harness = Harness::new();

    for case_index in 0..CASES {
        let region = REGIONS[rng.random_range(0..REGIONS.len())];
        let account = generated_account(&mut rng);
        let data_set_id = generated_id(&mut rng);
        let case = format!("{region}/{account}/{data_set_id} (#{case_index})");

        // The live resource is what says which ARN addresses it; the test does not get
        // to decide.
        let created_arn = create_data_set(
            &harness,
            seed,
            &case,
            region,
            &account,
            &data_set_id,
            "DIRECT_QUERY",
        )
        .await;
        // The ARN the service reports is assembled from the signed region and the
        // request's own path labels, which is the derivation a refusal has to reuse.
        let derived_arn = format!("arn:aws:quicksight:{region}:{account}:dataset/{data_set_id}");
        assert_eq!(
            created_arn, derived_arn,
            "seed {seed}, case {case:?}: expected the created ARN {derived_arn:?}, got \
             {created_arn:?}"
        );

        let (status, body) = harness
            .call_in_region(
                region,
                "DELETE",
                &format!("/accounts/{account}/data-sets/{data_set_id}"),
                None,
            )
            .await;
        assert_eq!(
            status, 200,
            "seed {seed}, case {case:?}: the delete expected 200, got {status} with {body}"
        );
        assert_eq!(
            body["Arn"],
            json!(created_arn),
            "seed {seed}, case {case:?}: the delete expected to report ARN \
             {created_arn:?}, got {body}"
        );

        // The deleted id: the refusal names the same ARN the resource carried while it
        // existed, through every operation keyed on the id.
        assert_not_found_by_arn(
            &harness,
            &format!("{case} after the delete"),
            seed,
            region,
            &account,
            &data_set_id,
            &created_arn,
        )
        .await;

        // An id nothing ever created, in the same account and region: the same template,
        // with the ARN differing only in the id the request named.
        let never_created = format!("never-created-{}", generated_id(&mut rng));
        assert_not_found_by_arn(
            &harness,
            &format!("{case} with an id nothing created"),
            seed,
            region,
            &account,
            &never_created,
            &format!("arn:aws:quicksight:{region}:{account}:dataset/{never_created}"),
        )
        .await;

        // Another account's request for the same id: the ARN carries the account the
        // request named, not the one that held the data set.
        let other_account = generated_account(&mut rng);
        assert_not_found_by_arn(
            &harness,
            &format!("{case} read by another account"),
            seed,
            region,
            &other_account,
            &data_set_id,
            &format!("arn:aws:quicksight:{region}:{other_account}:dataset/{data_set_id}"),
        )
        .await;
    }
}

#[tokio::test]
async fn a_live_data_set_is_still_readable_after_refusals_in_every_region() {
    let seed: u64 = rand::random();
    // The seed, so a failing case can be replayed exactly.
    println!("data-set refusal purity property seed: {seed}");
    let mut rng = StdRng::seed_from_u64(seed);
    let harness = Harness::new();

    // One held data set per region: a refusal is a report, so none of the misses may
    // disturb the data set that does exist, whichever region the miss was signed for.
    for region in REGIONS {
        let account = generated_account(&mut rng);
        let held = generated_id(&mut rng);
        let case = format!("{region}/{account}/{held}");
        let arn =
            create_data_set(&harness, seed, &case, region, &account, &held, "DIRECT_QUERY").await;

        let absent = format!("absent-{}", generated_id(&mut rng));
        assert_not_found_by_arn(
            &harness,
            &format!("{case} with an absent id"),
            seed,
            region,
            &account,
            &absent,
            &format!("arn:aws:quicksight:{region}:{account}:dataset/{absent}"),
        )
        .await;

        let (status, body) = harness
            .call_in_region(
                region,
                "GET",
                &format!("/accounts/{account}/data-sets/{held}"),
                None,
            )
            .await;
        assert_eq!(
            status, 200,
            "seed {seed}, case {case:?}: the held data set must stay readable, got \
             {status} with {body}"
        );
        assert_eq!(
            body["DataSet"]["Arn"],
            json!(arn),
            "seed {seed}, case {case:?}: expected the held data set to keep ARN {arn:?}, \
             got {body}"
        );
    }
}

// ---------------------------------------------------------------------------
// The other half of the rule: the ingestion path, which names the data set by the
// identifier the request carried rather than by an ARN.
// ---------------------------------------------------------------------------

/// The characters a generated `IngestionId` is drawn from: exactly the members of the
/// member's own pattern class.
/// Source: smithy_query(query="shape", shape="IngestionId") — length 1..128,
/// pattern `^[a-zA-Z0-9-_]+$`.
const INGESTION_ID_ALPHABET: &[u8] =
    b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-_";

/// The longest `IngestionId` the model admits, which a generated id may reach.
/// Source: smithy_query(query="shape", shape="IngestionId").
const MAX_INGESTION_ID_LEN: usize = 128;

/// A generated `IngestionId`: a random length over the member's whole pattern class, so a
/// case varies the id the path carries as well as the data set it addresses. The id the
/// refusal is about is the DATA SET's, so this one only has to be admissible.
fn generated_ingestion_id(rng: &mut StdRng) -> String {
    let len = rng.random_range(1..=MAX_INGESTION_ID_LEN);
    (0..len)
        .map(|_| char::from(INGESTION_ID_ALPHABET[rng.random_range(0..INGESTION_ID_ALPHABET.len())]))
        .collect()
}

/// One operation addressed at an ingestion through the data set it refreshes: its name,
/// its HTTP method and the request body it needs — the refresh takes one, the read and the
/// cancel take none.
/// Source: smithy_query(query="operation",
/// operation="CreateIngestion,DescribeIngestion,CancelIngestion").
struct IngestionRoute {
    operation: &'static str,
    method: &'static str,
    body: Option<Value>,
}

/// Every operation this crate serves at
/// `/accounts/{AwsAccountId}/data-sets/{DataSetId}/ingestions/{IngestionId}`: the refresh
/// that starts an ingestion, the read, and the cancel. The rule is about the data set the
/// ingestion is addressed through, so it holds for all three alike.
fn ingestion_routes() -> Vec<IngestionRoute> {
    vec![
        IngestionRoute {
            operation: "CreateIngestion",
            method: "PUT",
            body: Some(json!({})),
        },
        IngestionRoute {
            operation: "DescribeIngestion",
            method: "GET",
            body: None,
        },
        IngestionRoute {
            operation: "CancelIngestion",
            method: "DELETE",
            body: None,
        },
    ]
}

/// Require every ingestion route addressed at `(region, account, data_set_id)` to refuse
/// with 404, `ResourceNotFoundException`, the prepared-data-source wording naming the
/// request's own `DataSetId`, and no `ResourceType`.
async fn assert_prepared_data_source_not_found(
    harness: &Harness,
    case: &str,
    seed: u64,
    region: &str,
    account: &str,
    data_set_id: &str,
    ingestion_id: &str,
) {
    let expected = format!("PreparedDataSource {data_set_id} is not found.");
    for route in ingestion_routes() {
        let operation = route.operation;
        let (status, body, headers) = harness
            .call_reporting_headers(
                region,
                route.method,
                &format!("/accounts/{account}/data-sets/{data_set_id}/ingestions/{ingestion_id}"),
                route.body.clone(),
            )
            .await;
        assert_eq!(
            status, 404,
            "seed {seed}, case {case:?}/{operation}: a data set the account holds none of \
             expected 404, got {status} with {body}"
        );
        assert_eq!(
            body["__type"],
            json!("ResourceNotFoundException"),
            "seed {seed}, case {case:?}/{operation}: expected ResourceNotFoundException, \
             got {body}"
        );
        let error_type = headers
            .get("x-amzn-errortype")
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_string();
        assert!(
            error_type.starts_with("ResourceNotFoundException"),
            "seed {seed}, case {case:?}/{operation}: expected the ResourceNotFoundException \
             error class on the wire, got {error_type:?}"
        );
        assert_eq!(
            body["Message"],
            json!(expected),
            "seed {seed}, case {case:?}/{operation}: expected Message {expected:?}, got {:?}",
            body["Message"]
        );
        assert!(
            body.get("ResourceType").is_none(),
            "seed {seed}, case {case:?}/{operation}: this miss carries no ResourceType, got \
             {:?}",
            body.get("ResourceType")
        );
        // Nothing the emulator renders of the address itself reaches the caller: no ARN is
        // built around the id the request sent.
        let message = body["Message"].as_str().unwrap_or_default();
        assert!(
            !message.contains("arn:"),
            "seed {seed}, case {case:?}/{operation}: the message must carry the bare id, got \
             {message:?}"
        );
    }
}

#[tokio::test]
async fn every_ingestion_call_names_the_requested_data_set_id_over_generated_addresses() {
    let seed: u64 = rand::random();
    // The seed, so a failing case can be replayed exactly.
    println!("prepared-data-source not-found property seed: {seed}");
    let mut rng = StdRng::seed_from_u64(seed);
    let harness = Harness::new();

    for case_index in 0..CASES {
        let region = REGIONS[rng.random_range(0..REGIONS.len())];
        let account = generated_account(&mut rng);
        let held = generated_id(&mut rng);
        let ingestion_id = generated_ingestion_id(&mut rng);
        let case = format!("{region}/{account}/{held} (#{case_index})");

        // A data set this account does hold, in SPICE, so the refusals below come from the
        // address a call named rather than from a path that refuses everything.
        create_data_set(&harness, seed, &case, region, &account, &held, "SPICE").await;

        // An id nothing created, in the same account and region.
        let absent = format!("absent-{}", generated_id(&mut rng));
        assert_prepared_data_source_not_found(
            &harness,
            &format!("{case} with an id nothing created"),
            seed,
            region,
            &account,
            &absent,
            &ingestion_id,
        )
        .await;

        // The same id read by another account: the message names the id the request
        // carried, and the account that holds nothing under it changes nothing else.
        let other_account = generated_account(&mut rng);
        assert_prepared_data_source_not_found(
            &harness,
            &format!("{case} addressed by another account"),
            seed,
            region,
            &other_account,
            &held,
            &ingestion_id,
        )
        .await;

        // The held data set serves its own refresh, and the cancel of the ingestion it
        // started reports it stopped — so the wording above is the refusal for an absent
        // data set, not the answer this route always gives.
        let (status, body) = harness
            .call_in_region(
                region,
                "PUT",
                &format!("/accounts/{account}/data-sets/{held}/ingestions/{ingestion_id}"),
                Some(json!({})),
            )
            .await;
        assert_eq!(
            status, 200,
            "seed {seed}, case {case:?}: the held data set must serve a refresh, got \
             {status} with {body}"
        );
        let (status, body) = harness
            .call_in_region(
                region,
                "DELETE",
                &format!("/accounts/{account}/data-sets/{held}/ingestions/{ingestion_id}"),
                None,
            )
            .await;
        assert_eq!(
            status, 200,
            "seed {seed}, case {case:?}: the cancel of an ingestion in flight expected 200, \
             got {status} with {body}"
        );
        assert_eq!(
            body["IngestionId"],
            json!(ingestion_id),
            "seed {seed}, case {case:?}: the cancel must report the ingestion it stopped, \
             got {body}"
        );
        let (status, body) = harness
            .call_in_region(
                region,
                "GET",
                &format!("/accounts/{account}/data-sets/{held}/ingestions/{ingestion_id}"),
                None,
            )
            .await;
        assert_eq!(
            status, 200,
            "seed {seed}, case {case:?}: the cancelled ingestion must read back, got \
             {status} with {body}"
        );
        assert_eq!(
            body["Ingestion"]["IngestionStatus"],
            json!("CANCELLED"),
            "seed {seed}, case {case:?}: expected the cancelled ingestion to report \
             CANCELLED, got {body}"
        );

        // And once the data set is deleted, its own id is reported the same way as an id
        // nothing ever created: the template follows the address, not the history.
        let (status, body) = harness
            .call_in_region(
                region,
                "DELETE",
                &format!("/accounts/{account}/data-sets/{held}"),
                None,
            )
            .await;
        assert_eq!(
            status, 200,
            "seed {seed}, case {case:?}: the data-set delete expected 200, got {status} \
             with {body}"
        );
        assert_prepared_data_source_not_found(
            &harness,
            &format!("{case} after the data set was deleted"),
            seed,
            region,
            &account,
            &held,
            &ingestion_id,
        )
        .await;
    }
}
