// SPDX-License-Identifier: CC0-1.0

//! WHICH CLASS the tagging surface (`TagResource`, `UntagResource`, `ListTagsOfResource`)
//! refuses a `ResourceArn` it cannot address in.
//!
//! One rule, asserted over a TABLE of inputs rather than over one example: a value that
//! READS AS A TABLE ARN of this service — `arn:<partition>:dynamodb:<region>:<account>:\
//! table/<name>`, with a name segment no longer than a table name may be — and that
//! addresses no table of the endpoint the request reached is refused as the `TableArn` it
//! failed as: HTTP 400 `ValidationException` with `Invalid TableArn: Invalid ResourceArn
//! provided as input <the ResourceArn as sent>`. Whether the ARN failed on its NAME (a
//! segment outside the form a table name takes) or on its SCOPE (a partition, account or
//! Region that is not this endpoint's) is the same class: the caller sent a table ARN, and
//! what it has to correct is which table the ARN names.
//!
//! The classes beside it are asserted in the same table, because a class only means
//! anything against the others: a value that is NO ARN at all is told the rule every ARN
//! keeps, and a value no table ARN could be read from — another service's ARN, a resource
//! field in no form this service mints, a sub-resource of a table, or a name segment past
//! the maximum a table name may have — is told it is no DynamoDB resource ARN. The
//! boundary between the last of those and the invalid-`TableArn` class is the table-name
//! form itself, so the rows walk each published bound of that form and one past it, and a
//! name INSIDE the form that addresses this endpoint reaches the lookup instead of any
//! refusal.
//!
//! The member's own declared bound is not the rule either: `ResourceArn` targets
//! `ResourceArnString` (`smithy_query(query="operation", operation="TagResource")` gives
//! `@required`, `@length` 1..1283), and a value inside that bound is still held to the ARN
//! rule, while a value outside it is refused by the ARN rule too rather than by the bound.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::emulator::{
    call_in, describe_when_active, emulator, error_code, message, ok, ok_in, table_when,
    ACTIVE_DEADLINE, POLL_INTERVAL, REGION,
};

/// The account every ARN this emulator mints carries, and so the only account an
/// ARN-addressed request can address.
const ACCOUNT: &str = engine::EMULATOR_ACCOUNT_ID;

/// A second Region, for the SCOPE half of the rule: the same ARN addresses a table of the
/// endpoint it names and of no other.
const OTHER_REGION: &str = "eu-west-1";

/// The table every row is driven beside, so a refusal is about the value that was sent and
/// never about an empty store.
const TABLE: &str = "arn-classes";

/// The form a DynamoDB table NAME takes: 3..=255 characters of `[a-zA-Z0-9_.-]` — the
/// length and pattern the `CreateTable$TableName` doc states for a name (the ARN-accepting
/// members widen the MEMBER's bound, never the name's).
const MIN_NAME_LENGTH: usize = 3;
const MAX_NAME_LENGTH: usize = 255;

/// The whole message a value that reads as a table ARN of this service and addresses no
/// table of this endpoint earns.
fn invalid_table_arn(resource_arn: &str) -> String {
    format!("Invalid TableArn: Invalid ResourceArn provided as input {resource_arn}")
}

/// The whole message a value no DynamoDB resource ARN can be read from earns.
fn not_a_resource_arn(resource_arn: &str) -> String {
    format!(
        "One or more parameter values were invalid: Provided Arn is not a DynamoDB resource \
         arn: {resource_arn}"
    )
}

/// The whole message a value that is no ARN at all earns.
fn not_an_arn(value: &str) -> String {
    format!("One or more parameter values were invalid: ARNs must start with 'arn:': {value}")
}

/// The message the lookup answers for an addressable ARN naming a resource this endpoint
/// does not hold — the refusal a value INSIDE the ARN rule earns instead of a validation.
fn not_found(resource_arn: &str) -> String {
    format!("Requested resource not found: ResourceArn: {resource_arn} not found")
}

/// An in-scope table ARN of this endpoint for `name`, whether or not a table of that name
/// exists.
fn table_arn(name: &str) -> String {
    format!("arn:aws:dynamodb:{REGION}:{ACCOUNT}:table/{name}")
}

/// Every operation of the tagging surface, each with a body that carries `resource_arn` and
/// is otherwise valid (the members the model marks required on that input).
fn tagging_requests(resource_arn: &str) -> Vec<(&'static str, Value)> {
    vec![
        (
            "TagResource",
            json!({"ResourceArn": resource_arn, "Tags": [{"Key": "env", "Value": "prod"}]}),
        ),
        (
            "UntagResource",
            json!({"ResourceArn": resource_arn, "TagKeys": ["env"]}),
        ),
        ("ListTagsOfResource", json!({"ResourceArn": resource_arn})),
    ]
}

/// Create the table the rows are driven beside, tagged with one tag, and answer the ARN the
/// service minted for it.
async fn tagged_table(router: &MultiServiceRouter) -> String {
    let created = ok(
        router,
        "CreateTable",
        json!({
            "TableName": TABLE,
            "KeySchema": [{"AttributeName": "pk", "KeyType": "HASH"}],
            "AttributeDefinitions": [{"AttributeName": "pk", "AttributeType": "S"}],
            "BillingMode": "PAY_PER_REQUEST",
            "Tags": [{"Key": "owner", "Value": "platform"}],
        }),
    )
    .await;
    describe_when_active(router, "the table the rows are driven beside", TABLE).await;
    created["TableDescription"]["TableArn"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// The tag set `ListTagsOfResource` reports for `arn`, as `Key=Value` pairs in key order.
async fn listed_tags(router: &MultiServiceRouter, case: &str, arn: &str) -> Vec<String> {
    let listed = ok(router, "ListTagsOfResource", json!({"ResourceArn": arn})).await;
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

/// Poll that listing until it reports `expected` — a tag change reaches the tag reader a
/// propagation span later ("The application or removal of tags using TagResource and
/// UntagResource APIs is eventually consistent" — the `TagResource` doc), so the wait is for
/// the CONDITION and is generously bounded; a set that never becomes visible fails naming
/// the last one reported.
async fn tags_when_visible(
    router: &MultiServiceRouter,
    case: &str,
    arn: &str,
    expected: &[&str],
) {
    let started = std::time::Instant::now();
    let mut last: Vec<String> = Vec::new();
    while started.elapsed() < ACTIVE_DEADLINE {
        last = listed_tags(router, case, arn).await;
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

/// Drive one value through every operation of the surface and assert each answers HTTP 400
/// `ValidationException` with `expected`.
async fn refused_with(
    router: &MultiServiceRouter,
    case: &str,
    resource_arn: &str,
    expected: &str,
) {
    for (operation, body) in tagging_requests(resource_arn) {
        let (status, answered) = call_in(router, REGION, operation, body).await;
        assert_eq!(
            (status, error_code(&answered).as_str()),
            (400, "ValidationException"),
            "case {case:?} ({operation}): expected 400 ValidationException for \
             {resource_arn:?}, got {status} with {answered}"
        );
        assert_eq!(
            message(&answered).as_str(),
            expected,
            "case {case:?} ({operation}): expected {expected:?}, got {:?}",
            message(&answered)
        );
    }
}

#[tokio::test]
async fn a_table_arn_that_addresses_no_table_of_this_endpoint_is_an_invalid_table_arn() {
    let router = emulator();
    let real = tagged_table(&router).await;

    // (case, the submitted value). Every row IS spelled as a table ARN of this service with
    // a name segment inside the maximum a table name may have, and each fails for a
    // different reason: the two halves of the rule are the NAME (a segment outside the form
    // a table name takes) and the SCOPE (an endpoint that is not this one), and the rows
    // differ along the length, the characters and the case of the name and along each field
    // of the ARN that decides the scope.
    let rows: Vec<(&str, String)> = vec![
        (
            "a name one character below the minimum length",
            table_arn("ab"),
        ),
        ("a name of a single character", table_arn("a")),
        ("no name at all", table_arn("")),
        (
            "a short name spelled in capitals, echoed as sent",
            table_arn("AB"),
        ),
        ("a name holding a space", table_arn("not a name")),
        ("a name holding a colon", table_arn("a:b")),
        ("a name holding a character the pattern excludes", table_arn("tab*le")),
        (
            "a name at the minimum length in another Region",
            format!("arn:aws:dynamodb:{OTHER_REGION}:{ACCOUNT}:table/abc"),
        ),
        (
            "the real table's own name in another Region",
            format!("arn:aws:dynamodb:{OTHER_REGION}:{ACCOUNT}:table/{TABLE}"),
        ),
        (
            "a name at the maximum length in another Region",
            format!(
                "arn:aws:dynamodb:{OTHER_REGION}:{ACCOUNT}:table/{}",
                "z".repeat(MAX_NAME_LENGTH)
            ),
        ),
        (
            "an ARN of another account",
            format!("arn:aws:dynamodb:{REGION}:111111111111:table/{TABLE}"),
        ),
        (
            "an ARN of another partition",
            format!("arn:aws-cn:dynamodb:{REGION}:{ACCOUNT}:table/{TABLE}"),
        ),
        (
            "an ARN carrying no Region",
            format!("arn:aws:dynamodb::{ACCOUNT}:table/{TABLE}"),
        ),
    ];

    for (case, resource_arn) in &rows {
        refused_with(&router, case, resource_arn, &invalid_table_arn(resource_arn)).await;
    }

    // None of those refusals reached the store: the real table still carries the one tag it
    // was created with and nothing else.
    tags_when_visible(&router, "the real table", &real, &["owner=platform"]).await;
}

#[tokio::test]
async fn a_value_no_table_arn_can_be_read_from_keeps_its_own_class_sentence() {
    let router = emulator();
    tagged_table(&router).await;

    // (case, the submitted value, the whole message it earns). The first rows are values no
    // ARN can be read from at all; the rest ARE ARNs from which no TABLE ARN of this service
    // can be read — another service's, a resource field in a form this service mints none
    // of, a sub-resource of a table, and a name segment past the maximum a table name may
    // have, the member's own declared maximum included.
    let longest_prefix = table_arn("");
    let at_member_maximum = format!("{longest_prefix}{}", "z".repeat(1283 - longest_prefix.len()));
    let rows: Vec<(&str, String, String)> = vec![
        ("no value at all", String::new(), not_an_arn("")),
        (
            "a bare table name",
            TABLE.to_string(),
            not_an_arn(TABLE),
        ),
        (
            "an ARN with its scheme missing",
            format!("aws:dynamodb:{REGION}:{ACCOUNT}:table/{TABLE}"),
            not_an_arn(&format!("aws:dynamodb:{REGION}:{ACCOUNT}:table/{TABLE}")),
        ),
        (
            "an ARN whose scheme is spelled in capitals",
            format!("ARN:aws:dynamodb:{REGION}:{ACCOUNT}:table/{TABLE}"),
            not_an_arn(&format!("ARN:aws:dynamodb:{REGION}:{ACCOUNT}:table/{TABLE}")),
        ),
        {
            let arn = format!("arn:aws:sqs:{REGION}:{ACCOUNT}:{TABLE}");
            (
                "an ARN of another service",
                arn.clone(),
                not_a_resource_arn(&arn),
            )
        },
        {
            let arn = format!("arn:aws:dynamodb:{REGION}:{ACCOUNT}:{TABLE}");
            (
                "an ARN with no resource type",
                arn.clone(),
                not_a_resource_arn(&arn),
            )
        },
        {
            let arn = format!("arn:aws:dynamodb:{REGION}:{ACCOUNT}:Table/{TABLE}");
            (
                "a resource type spelled in a form this service mints none of",
                arn.clone(),
                not_a_resource_arn(&arn),
            )
        },
        {
            let arn = format!("arn:aws:dynamodb:{REGION}:{ACCOUNT}:backup/{TABLE}");
            (
                "an ARN naming another resource type",
                arn.clone(),
                not_a_resource_arn(&arn),
            )
        },
        {
            let arn = format!("{}/index/by-rank", table_arn(TABLE));
            (
                "an index of the table",
                arn.clone(),
                not_a_resource_arn(&arn),
            )
        },
        {
            let arn = format!("{}/", table_arn(TABLE));
            (
                "a trailing slash after the table name",
                arn.clone(),
                not_a_resource_arn(&arn),
            )
        },
        {
            let arn = format!("arn:aws:dynamodb:{REGION}:table/{TABLE}");
            (
                "an ARN with too few fields",
                arn.clone(),
                not_a_resource_arn(&arn),
            )
        },
        {
            let arn = table_arn(&"z".repeat(MAX_NAME_LENGTH + 1));
            (
                "a name one character past the maximum length",
                arn.clone(),
                not_a_resource_arn(&arn),
            )
        },
        (
            "a value padded to the member's declared maximum",
            at_member_maximum.clone(),
            not_a_resource_arn(&at_member_maximum),
        ),
        (
            "a value one character past the member's declared maximum",
            format!("{at_member_maximum}z"),
            not_a_resource_arn(&format!("{at_member_maximum}z")),
        ),
    ];

    for (case, value, expected) in &rows {
        refused_with(&router, case, value, expected).await;
    }
}

#[tokio::test]
async fn the_table_name_form_is_the_boundary_between_the_two_arn_classes() {
    let router = emulator();
    let real = tagged_table(&router).await;

    // Each published bound of the name form, the value one past it, and — where the name IS
    // inside the form — the lookup the value reaches instead of any input refusal. A name
    // below the minimum and one past the maximum fall in DIFFERENT classes, which is what
    // makes the form the boundary rather than one arbitrary length.
    let below_minimum = "z".repeat(MIN_NAME_LENGTH - 1);
    let at_minimum = "z".repeat(MIN_NAME_LENGTH);
    let at_maximum = "z".repeat(MAX_NAME_LENGTH);
    let past_maximum = "z".repeat(MAX_NAME_LENGTH + 1);
    let rows: Vec<(&str, String, String)> = vec![
        (
            "one character below the minimum name length",
            table_arn(&below_minimum),
            invalid_table_arn(&table_arn(&below_minimum)),
        ),
        (
            "at the minimum name length",
            table_arn(&at_minimum),
            not_found(&table_arn(&at_minimum)),
        ),
        (
            "at the maximum name length",
            table_arn(&at_maximum),
            not_found(&table_arn(&at_maximum)),
        ),
        (
            "one character past the maximum name length",
            table_arn(&past_maximum),
            not_a_resource_arn(&table_arn(&past_maximum)),
        ),
    ];

    for (case, resource_arn, expected) in &rows {
        for (operation, body) in tagging_requests(resource_arn) {
            let (status, answered) = call_in(&router, REGION, operation, body).await;
            assert_eq!(
                status, 400,
                "case {case:?} ({operation}): expected HTTP 400, got {status} with {answered}"
            );
            assert_eq!(
                message(&answered).as_str(),
                expected,
                "case {case:?} ({operation}): expected {expected:?}, got {:?}",
                message(&answered)
            );
            // A name inside the form is a resource that could have existed, so the refusal
            // is the LOOKUP's; outside it, the value never names one.
            let classified = if expected.starts_with("Requested resource not found") {
                "ResourceNotFoundException"
            } else {
                "ValidationException"
            };
            assert_eq!(
                error_code(&answered).as_str(),
                classified,
                "case {case:?} ({operation}): expected {classified}, got {answered}"
            );
        }
    }

    // And the ARN of the table that IS there is served on every operation of the surface,
    // in the Region that holds it: the rows above are about the value, not about the
    // surface refusing everything. The write is read back through the tag reader, so what is
    // asserted is the round trip and not the acceptance of the call.
    tags_when_visible(&router, "the real table", &real, &["owner=platform"]).await;
    ok(
        &router,
        "TagResource",
        json!({"ResourceArn": &real, "Tags": [{"Key": "env", "Value": "prod"}]}),
    )
    .await;
    tags_when_visible(
        &router,
        "the real table after a write",
        &real,
        &["env=prod", "owner=platform"],
    )
    .await;
    ok(
        &router,
        "UntagResource",
        json!({"ResourceArn": &real, "TagKeys": ["env"]}),
    )
    .await;
    tags_when_visible(
        &router,
        "the real table after a removal",
        &real,
        &["owner=platform"],
    )
    .await;

    // The same name in the OTHER Region is a table of that endpoint and is served THERE,
    // so the cross-Region refusals above are about the scope of the ARN and not about the
    // name it carries.
    ok_in(
        &router,
        OTHER_REGION,
        "CreateTable",
        json!({
            "TableName": TABLE,
            "KeySchema": [{"AttributeName": "pk", "KeyType": "HASH"}],
            "AttributeDefinitions": [{"AttributeName": "pk", "AttributeType": "S"}],
            "BillingMode": "PAY_PER_REQUEST",
        }),
    )
    .await;
    table_when(
        &router,
        "the other Region's table",
        OTHER_REGION,
        TABLE,
        |table| table["TableStatus"] == json!("ACTIVE"),
    )
    .await;
    let foreign = format!("arn:aws:dynamodb:{OTHER_REGION}:{ACCOUNT}:table/{TABLE}");
    let served = ok_in(
        &router,
        OTHER_REGION,
        "ListTagsOfResource",
        json!({"ResourceArn": &foreign}),
    )
    .await;
    assert!(
        served["Tags"].is_array(),
        "case \"the other Region's table\": its own endpoint serves its ARN, got {served}"
    );
    refused_with(
        &router,
        "the other Region's table addressed from this endpoint",
        &foreign,
        &invalid_table_arn(&foreign),
    )
    .await;
}
