// SPDX-License-Identifier: CC0-1.0

//! WHICH ENDPOINT serves a tagging call, and what a call that reached the wrong one is
//! told.
//!
//! A table is a REGIONAL resource, so the `ResourceArn` that is the whole selector of
//! `TagResource`, `UntagResource` and `ListTagsOfResource` is resolved in the Region the
//! request is signed for. One rule, asserted over a set of inputs rather than over one
//! example:
//!
//! * a value that READS AS A TABLE ARN of this service and addresses no table of the
//!   endpoint the request reached — another Region, another account, another partition, no
//!   Region at all — is an INPUT failure: HTTP 400 `ValidationException` whose message is
//!   the fixed text `Invalid TableArn: Invalid ResourceArn provided as input ` followed by
//!   the `ResourceArn` exactly as the request spelled it, and never the sentence a value no
//!   addressable DynamoDB resource can be read from at all earns;
//! * the refusal writes nothing: neither the table the foreign ARN names in its own Region
//!   nor the same-named table of the endpoint that refused the call changes what it carries;
//! * and the SAME ARN sent to the endpoint whose Region it names is served, so the refusal
//!   is about scope and not about the value's shape.
//!
//! Tables of one name in several Regions are what makes the second half observable: an
//! endpoint that resolved a foreign ARN against its own store would tag a real table, and
//! answer success instead of refusing.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::emulator::{
    call_in, emulator, error_code, message, ok_in, table_when, ACTIVE_DEADLINE, POLL_INTERVAL,
};

/// The account every ARN this emulator mints carries, and so the only account an
/// ARN-addressed request can address.
const ACCOUNT: &str = engine::EMULATOR_ACCOUNT_ID;

/// The one table NAME created in each Region below: a table name is unique within ONE
/// Region, so the same name names a different table in each of them.
const TABLE: &str = "ScopedTags";

/// The Regions each holding a table of that name. Three rather than two, so a refusal is
/// asserted for every ordered pair of endpoints and not only for one direction.
const REGIONS: [&str; 3] = ["us-west-2", "us-east-1", "eu-west-1"];

/// The whole message a `ResourceArn` that reads as a table ARN of this service and
/// addresses no table of the endpoint the request reached is refused with.
fn invalid_table_arn(arn: &str) -> String {
    format!("Invalid TableArn: Invalid ResourceArn provided as input {arn}")
}

/// Every operation whose whole selector is a tagging `ResourceArn`, each with a body that
/// is otherwise valid — the members the model marks required on that input
/// (`TagResource$Tags`, `UntagResource$TagKeys`).
///
/// The removal names the key the positive controls below write, so a call served by the
/// wrong endpoint would show up as a tag that went missing and not only as a wrong answer.
fn tagging_requests(resource_arn: &str) -> Vec<(&'static str, Value)> {
    vec![
        (
            "TagResource",
            json!({"ResourceArn": resource_arn, "Tags": [{"Key": "owner", "Value": "intruder"}]}),
        ),
        (
            "UntagResource",
            json!({"ResourceArn": resource_arn, "TagKeys": ["owner"]}),
        ),
        ("ListTagsOfResource", json!({"ResourceArn": resource_arn})),
    ]
}

/// Create one table of `name` in `region`, wait for the documented `CREATING` -> `ACTIVE`
/// transition, and answer the ARN THAT Region's endpoint minted for it — read back off the
/// service's own description rather than built here.
async fn create_active_table(router: &MultiServiceRouter, region: &str, name: &str) -> String {
    let created = ok_in(
        router,
        region,
        "CreateTable",
        json!({
            "TableName": name,
            "KeySchema": [{"AttributeName": "Id", "KeyType": "HASH"}],
            "AttributeDefinitions": [{"AttributeName": "Id", "AttributeType": "S"}],
            "BillingMode": "PAY_PER_REQUEST",
        }),
    )
    .await;
    let case = format!("the table {name} of {region}");
    table_when(router, &case, region, name, |table| {
        table["TableStatus"] == json!("ACTIVE")
    })
    .await;
    created["TableDescription"]["TableArn"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// The tag set `region`'s endpoint reports for `arn`, as `Key=Value` pairs in key order.
async fn listed_tags(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    arn: &str,
) -> Vec<String> {
    let listed = ok_in(router, region, "ListTagsOfResource", json!({"ResourceArn": arn})).await;
    assert!(
        listed["Tags"].is_array(),
        "case {case:?}: a tag listing reports a Tags list, got {listed}"
    );
    let mut pairs: Vec<String> = listed["Tags"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|tag| {
            format!(
                "{}={}",
                tag["Key"].as_str().unwrap_or("<missing>"),
                tag["Value"].as_str().unwrap_or("<missing>")
            )
        })
        .collect();
    pairs.sort();
    pairs
}

/// Write one tag on `arn` through the endpoint of `region` and wait until that Region's
/// listing reports exactly `expected`.
///
/// A tag write is eventually consistent — "The application or removal of tags using
/// TagResource and UntagResource APIs is eventually consistent" (the `TagResource` doc) —
/// so the wait is for the CONDITION, bounded generously, and a set that never becomes
/// visible fails naming the last one reported.
async fn tag_and_wait(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    arn: &str,
    key: &str,
    value: &str,
) {
    ok_in(
        router,
        region,
        "TagResource",
        json!({"ResourceArn": arn, "Tags": [{"Key": key, "Value": value}]}),
    )
    .await;
    let expected = vec![format!("{key}={value}")];
    let started = std::time::Instant::now();
    let mut last: Vec<String> = Vec::new();
    while started.elapsed() < ACTIVE_DEADLINE {
        last = listed_tags(router, case, region, arn).await;
        if last == expected {
            return;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
    panic!(
        "case {case:?}: the tag set {expected:?} never became visible within \
         {ACTIVE_DEADLINE:?}, last {last:?}"
    );
}

#[tokio::test]
async fn a_table_is_tagged_only_through_the_endpoint_its_arn_names() {
    let router = emulator();

    // One table of the SAME name in each Region, so every ARN below names a table that
    // really exists — in exactly one Region.
    let mut arns: Vec<String> = Vec::new();
    for region in REGIONS {
        arns.push(create_active_table(&router, region, TABLE).await);
    }
    for (region, arn) in REGIONS.iter().zip(&arns) {
        assert_eq!(
            arn,
            &format!("arn:aws:dynamodb:{region}:{ACCOUNT}:table/{TABLE}"),
            "case {region:?}: the minted ARN names the Region it was created in, got {arn:?}"
        );
    }

    // The positive control, in every Region: the ARN's own endpoint serves the write, and
    // the tag becomes visible there.
    for (region, arn) in REGIONS.iter().zip(&arns) {
        let case = format!("the table of {region} through its own endpoint");
        tag_and_wait(&router, &case, region, arn, "owner", region).await;
    }

    // Every ordered pair of endpoint and foreign ARN, over the whole tagging surface.
    for endpoint in REGIONS {
        for (owner, arn) in REGIONS.iter().zip(&arns) {
            if *owner == endpoint {
                continue;
            }
            for (operation, body) in tagging_requests(arn) {
                let case = format!("the ARN of {owner} sent to {endpoint}");
                let (status, answered) = call_in(&router, endpoint, operation, body).await;
                assert_eq!(
                    (status, error_code(&answered).as_str()),
                    (400, "ValidationException"),
                    "case {case:?} ({operation}): expected 400 ValidationException, got {status} \
                     with {answered}"
                );
                assert_eq!(
                    message(&answered),
                    invalid_table_arn(arn),
                    "case {case:?} ({operation}): expected the out-of-scope table-ARN sentence, \
                     got {:?}",
                    message(&answered)
                );
            }
        }
    }

    // None of those refusals read or wrote any Region's table: each one still carries
    // exactly the tag its own endpoint wrote.
    for (region, arn) in REGIONS.iter().zip(&arns) {
        let case = format!("the table of {region} after every cross-Region call");
        let listed = listed_tags(&router, &case, region, arn).await;
        assert_eq!(
            listed,
            vec![format!("owner={region}")],
            "case {case:?}: the refused calls left the stored set alone, got {listed:?}"
        );
    }
}

#[tokio::test]
async fn an_out_of_scope_table_arn_refusal_states_the_value_as_it_was_sent() {
    let router = emulator();
    // The endpoint every call below reaches, and a second Region holding a table of the
    // same name — so one row names a table that exists elsewhere and another names one
    // that exists nowhere, and both earn the same sentence.
    let endpoint = REGIONS[0];
    let elsewhere = REGIONS[1];
    let here = create_active_table(&router, endpoint, TABLE).await;
    let there = create_active_table(&router, elsewhere, TABLE).await;
    tag_and_wait(&router, "the table here", endpoint, &here, "owner", "here").await;
    tag_and_wait(
        &router,
        "the table elsewhere",
        elsewhere,
        &there,
        "owner",
        "there",
    )
    .await;

    // (case, the submitted ResourceArn). The rows differ along WHICH field of an otherwise
    // well-formed table ARN is not this endpoint's, and along whether the table it names
    // exists at all: the Region of a table that is really there, a Region holding no such
    // table, a Region field left empty, another account and another partition.
    let rows: Vec<(&str, String)> = vec![
        ("the Region of a table of the same name", there.clone()),
        (
            "a Region holding no table of that name",
            format!("arn:aws:dynamodb:ap-south-1:{ACCOUNT}:table/{TABLE}"),
        ),
        (
            "another Region and another table name",
            format!("arn:aws:dynamodb:{elsewhere}:{ACCOUNT}:table/OtherName"),
        ),
        (
            "no Region at all",
            format!("arn:aws:dynamodb::{ACCOUNT}:table/{TABLE}"),
        ),
        (
            "another account",
            format!("arn:aws:dynamodb:{endpoint}:111111111111:table/{TABLE}"),
        ),
        (
            "another partition",
            format!("arn:aws-cn:dynamodb:{endpoint}:{ACCOUNT}:table/{TABLE}"),
        ),
    ];

    for (case, arn) in &rows {
        for (operation, body) in tagging_requests(arn) {
            let (status, answered) = call_in(&router, endpoint, operation, body).await;
            assert_eq!(
                (status, error_code(&answered).as_str()),
                (400, "ValidationException"),
                "case {case:?} ({operation}): expected 400 ValidationException, got {status} with \
                 {answered}"
            );
            assert_eq!(
                message(&answered),
                invalid_table_arn(arn),
                "case {case:?} ({operation}): expected the out-of-scope table-ARN sentence over \
                 the value as sent, got {:?}",
                message(&answered)
            );
        }
    }

    // Neither table changed: the endpoint that refused the calls tagged nothing of its own,
    // and the foreign table keeps what its own endpoint wrote.
    for (case, region, arn, expected) in [
        ("the table here", endpoint, &here, "owner=here"),
        ("the table elsewhere", elsewhere, &there, "owner=there"),
    ] {
        let listed = listed_tags(&router, case, region, arn).await;
        assert_eq!(
            listed,
            vec![expected.to_string()],
            "case {case:?}: every refusal left the stored set alone, got {listed:?}"
        );
    }
}
