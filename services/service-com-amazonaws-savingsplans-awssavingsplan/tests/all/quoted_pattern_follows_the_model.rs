// SPDX-License-Identifier: CC0-1.0

//! The expression a constraint refusal ADVERTISES is the expression the refused
//! member's model DECLARES — and that same expression is what the front door
//! ENFORCES.
//!
//! Both halves are one rule: a `@pattern` member is admitted exactly when its
//! value satisfies the expression its shape declares, and a value that does not
//! is refused with a 400 `ValidationException` quoting that expression verbatim
//! at the member's request-rooted path. So a client that compiles the quoted
//! expression derives exactly the set the boundary decides, and the two can
//! never drift apart.
//!
//! The sibling suites assert that rule against the expression written out as a
//! constant; this one reads the expression OUT OF THE MODEL FILE the member is
//! declared from and asserts both halves against it, over several members, two
//! shapes and both of this crate's models — the published snapshot and the
//! overlay beside it (see `smithy-model/LOCAL-ADDITIONS.md`). An expression that
//! moves in a model therefore moves in the refusal text and in the admitted set
//! together, or this suite fails.
//!
//! Everything goes through the same `MultiServiceRouter` the emulator boots,
//! reusing the harness in [`crate::savings_plans_lifecycle`].

use regex::Regex;
use serde_json::{json, Value};

use crate::savings_plans_lifecycle::{text, Emulator};
use crate::tagging_error_paths::SAVINGS_PLAN_ARN_PATTERN;

/// The published model snapshot, from which every shape this crate does not
/// restate is declared.
const SNAPSHOT: &str = "smithy-model/com-amazonaws-savingsplans-awssavingsplan.json";

/// This crate's overlay model, from which the inputs carrying a Savings Plan
/// ARN are declared (see `smithy-model/LOCAL-ADDITIONS.md`).
const OVERLAY: &str = "smithy-model/local-additions.json";

/// The shape of a Savings Plan ARN, and the shape of a page cursor: two
/// `@pattern` shapes, reached by different operations, declared in different
/// models.
///
/// Source: `smithy_query(query="operation",
/// operation="ListTagsForResource,TagResource,UntagResource,DescribeSavingsPlans,\
/// DescribeSavingsPlansOfferingRates", model_path=<SNAPSHOT>)`.
const SAVINGS_PLAN_ARN: &str = "com.amazonaws.savingsplans#SavingsPlanArn";
const PAGINATION_TOKEN: &str = "com.amazonaws.savingsplans#PaginationToken";

/// This service's ARN namespace — the service field an ARN of ours carries.
///
/// Source: `smithy_query(query="service_info", model_path=<SNAPSHOT>)` →
/// `awsService.arnNamespace`.
const ARN_NAMESPACE: &str = "savingsplans";

/// The operations whose input carries a `resourceArn` typed `SavingsPlanArn`.
///
/// Source: `smithy_query(query="digest", model_path=<SNAPSHOT>)`.
const RESOURCE_ARN_OPERATIONS: [&str; 3] = ["ListTagsForResource", "TagResource", "UntagResource"];

/// The expression the model `model` declares for shape `shape`, read from the
/// file the declaration names so this suite quotes no expression of its own.
fn declared_pattern(model: &str, shape: &str) -> String {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(model);
    let source = std::fs::read_to_string(&path).unwrap_or_else(|error| {
        panic!(
            "model {model}: expected to read it at {}, got {error}",
            path.display()
        )
    });
    let declarations: Value = serde_json::from_str(&source)
        .unwrap_or_else(|error| panic!("model {model}: expected JSON, got {error}"));
    declarations
        .pointer(&format!("/shapes/{shape}/traits/smithy.api#pattern"))
        .and_then(Value::as_str)
        .unwrap_or_else(|| {
            panic!("model {model}: expected shape {shape} to declare a pattern, got none")
        })
        .to_string()
}

/// The whole message a request with one refused `@pattern` member is answered
/// with: the AWS envelope, the value echoed from the request, the member path
/// rooted at the request object, and the expression the member's shape declares.
fn refusal(value: &str, path: &str, pattern: &str) -> String {
    format!(
        "1 validation error detected: Value '{value}' at '{path}' failed to satisfy constraint: \
         Member must satisfy regular expression pattern: {pattern}"
    )
}

/// One member that a request can put a refused value in.
struct Row {
    /// What this row varies, named in every assertion.
    case: &'static str,
    operation: &'static str,
    /// The whole request, carrying the operation's other required members so
    /// the only violation is the one this row is about.
    request: Value,
    /// The value the row expects echoed back.
    value: &'static str,
    /// The member's path, rooted at the request object.
    path: &'static str,
    /// The model the member's shape is declared in, and that shape.
    model: &'static str,
    shape: &'static str,
}

/// A request for `operation` pointed at `resource_arn`, with that operation's
/// other required members filled in.
fn resource_arn_request(operation: &str, resource_arn: &str) -> Value {
    let mut request = json!({ "resourceArn": resource_arn });
    if operation == "TagResource" {
        request["tags"] = json!({ "k": "v" });
    }
    if operation == "UntagResource" {
        request["tagKeys"] = json!(["k"]);
    }
    request
}

/// Whatever the operation, the member and the model it is declared in, a
/// `@pattern` refusal quotes the declared expression byte for byte.
#[tokio::test]
async fn a_pattern_refusal_quotes_the_expression_its_model_declares() {
    let emulator = Emulator::new();

    let rows = [
        Row {
            case: "a resourceArn that is not an ARN at all",
            operation: "ListTagsForResource",
            request: json!({ "resourceArn": "not-an-arn" }),
            value: "not-an-arn",
            path: "originalRequest.resourceArn",
            model: OVERLAY,
            shape: SAVINGS_PLAN_ARN,
        },
        Row {
            case: "a resourceArn whose partition is outside the aws family",
            operation: "TagResource",
            request: resource_arn_request(
                "TagResource",
                "arn:azure:savingsplans::000000000000:savingsplan/\
                 11111111-1111-1111-8111-111111111111",
            ),
            value: "arn:azure:savingsplans::000000000000:savingsplan/\
                    11111111-1111-1111-8111-111111111111",
            path: "originalRequest.resourceArn",
            model: OVERLAY,
            shape: SAVINGS_PLAN_ARN,
        },
        Row {
            case: "a resourceArn whose partition name is upper case",
            operation: "UntagResource",
            request: resource_arn_request(
                "UntagResource",
                "arn:aws-US-GOV:savingsplans::123456789012:savingsplan/\
                 22222222-2222-2222-9222-222222222222",
            ),
            value: "arn:aws-US-GOV:savingsplans::123456789012:savingsplan/\
                    22222222-2222-2222-9222-222222222222",
            path: "originalRequest.resourceArn",
            model: OVERLAY,
            shape: SAVINGS_PLAN_ARN,
        },
        Row {
            case: "the same shape nested inside a list member",
            operation: "DescribeSavingsPlans",
            request: json!({
                "savingsPlanArns": [
                    "arn:aws:savingsplans::1:savingsplan/33333333-3333-3333-a333-333333333333",
                ],
            }),
            value: "arn:aws:savingsplans::1:savingsplan/33333333-3333-3333-a333-333333333333",
            path: "originalRequest.savingsPlanArns.1.member",
            model: OVERLAY,
            shape: SAVINGS_PLAN_ARN,
        },
        Row {
            case: "another pattern shape, declared in the snapshot",
            operation: "DescribeSavingsPlansOfferingRates",
            request: json!({ "nextToken": "not a token!" }),
            value: "not a token!",
            path: "originalRequest.nextToken",
            model: SNAPSHOT,
            shape: PAGINATION_TOKEN,
        },
    ];

    for row in rows {
        let case = row.case;
        let operation = row.operation;
        let expected = refusal(
            row.value,
            row.path,
            &declared_pattern(row.model, row.shape),
        );
        let answer = emulator.call(operation, row.request).await;
        assert_eq!(
            answer.status, 400,
            "case {case:?} on {operation}: expected 400, got {} {:?}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.code, "ValidationException",
            "case {case:?} on {operation}: expected ValidationException, got {:?}",
            answer.code
        );
        assert_eq!(
            text(&answer.body, "message"),
            expected,
            "case {case:?} on {operation}: expected {expected:?}, got {:?}",
            answer.body
        );
    }
}

/// Partition fields, in and out of the family the declared expression spells.
const PARTITIONS: [&str; 8] = [
    "aws",
    "aws-cn",
    "aws-us-gov",
    "aws-iso-b",
    "aws-unpublished-partition",
    "AWS",
    "aws1",
    "azure",
];

/// Region fields: the empty alternative, two region names and a value that is
/// not region-shaped.
const REGIONS: [&str; 4] = ["", "us-east-1", "ap-southeast-1", "useast1"];

/// Account fields: two 12-digit ids and one that is not 12 digits.
const ACCOUNTS: [&str; 3] = ["000000000000", "123456789012", "12345"];

/// Resource fields: uuids at the ends of the version and variant groups, a
/// version outside them, and a resource id that is no uuid.
const RESOURCES: [&str; 4] = [
    "savingsplan/11111111-1111-1111-8111-111111111111",
    "savingsplan/44444444-4444-5444-b444-444444444444",
    "savingsplan/11111111-1111-6111-8111-111111111111",
    "savingsplan/not-a-uuid",
];

/// How many ARNs the walk below assembles: enough that every value of every
/// field above is used, with the fields stepped by strides coprime to their
/// counts so the combinations do not line up.
const ARN_CASES: usize = 24;

/// The ARN of case `index`, one field at a time.
fn arn(index: usize) -> String {
    let partition = PARTITIONS[index % PARTITIONS.len()];
    let region = REGIONS[(index * 3) % REGIONS.len()];
    let account = ACCOUNTS[(index * 5) % ACCOUNTS.len()];
    let resource = RESOURCES[(index * 7) % RESOURCES.len()];
    format!("arn:{partition}:{ARN_NAMESPACE}:{region}:{account}:{resource}")
}

/// The enforcement half: the set the front door admits on every operation
/// carrying a Savings Plan ARN is exactly the set the DECLARED expression
/// describes. A value it matches reaches the handler, so the store answers (a
/// 404 naming the ARN the caller sent); a value it does not match is refused at
/// the boundary with that same expression quoted.
#[tokio::test]
async fn the_declared_expression_decides_what_the_front_door_admits() {
    let emulator = Emulator::new();
    let pattern = declared_pattern(OVERLAY, SAVINGS_PLAN_ARN);
    let expression = Regex::new(&pattern)
        .unwrap_or_else(|error| panic!("declared expression {pattern:?} must compile: {error}"));

    for index in 0..ARN_CASES {
        let resource_arn = arn(index);
        let admitted = expression.is_match(&resource_arn);
        for operation in RESOURCE_ARN_OPERATIONS {
            let answer = emulator
                .call(operation, resource_arn_request(operation, &resource_arn))
                .await;
            let (status, code, expected) = if admitted {
                (
                    404,
                    "ResourceNotFoundException",
                    format!("Resource with resourceArn: {resource_arn} doesn't exist"),
                )
            } else {
                (
                    400,
                    "ValidationException",
                    refusal(&resource_arn, "originalRequest.resourceArn", &pattern),
                )
            };
            assert_eq!(
                answer.status, status,
                "case {index} ({resource_arn}, admitted {admitted}) on {operation}: expected \
                 {status}, got {} {:?}",
                answer.status, answer.body
            );
            assert_eq!(
                answer.code, code,
                "case {index} ({resource_arn}, admitted {admitted}) on {operation}: expected \
                 {code}, got {:?}",
                answer.code
            );
            assert_eq!(
                text(&answer.body, "message"),
                expected,
                "case {index} ({resource_arn}, admitted {admitted}) on {operation}: expected \
                 {expected:?}, got {:?}",
                answer.body
            );
        }
    }
}

/// The partitions AWS publishes, each of which a Savings Plan ARN can name.
///
/// Source: the partition field of an AWS ARN, whose stem is `aws` continued by
/// the partition's own name — the commercial partition, China, GovCloud and the
/// isolated ones.
const PUBLISHED_PARTITIONS: [&str; 6] = [
    "aws",
    "aws-cn",
    "aws-us-gov",
    "aws-iso",
    "aws-iso-b",
    "aws-iso-f",
];

/// The content of the rule, not just its self-consistency: an ARN in EVERY
/// published partition is a value the declared expression describes, so it gets
/// past the boundary on every operation carrying such an ARN and is answered
/// from the store.
#[tokio::test]
async fn an_arn_in_every_published_partition_is_a_value_of_the_declared_expression() {
    let emulator = Emulator::new();
    let pattern = declared_pattern(OVERLAY, SAVINGS_PLAN_ARN);
    let expression = Regex::new(&pattern)
        .unwrap_or_else(|error| panic!("declared expression {pattern:?} must compile: {error}"));

    for (index, partition) in PUBLISHED_PARTITIONS.into_iter().enumerate() {
        let resource_arn = format!(
            "arn:{partition}:{ARN_NAMESPACE}::000000000000:savingsplan/\
             {index}1111111-1111-1111-8111-111111111111"
        );
        assert!(
            expression.is_match(&resource_arn),
            "partition {partition:?}: the declared expression {pattern:?} must describe \
             {resource_arn}, and it does not"
        );
        let expected = format!("Resource with resourceArn: {resource_arn} doesn't exist");
        for operation in RESOURCE_ARN_OPERATIONS {
            let answer = emulator
                .call(operation, resource_arn_request(operation, &resource_arn))
                .await;
            assert_eq!(
                answer.status, 404,
                "partition {partition:?} on {operation}: expected 404, got {} {:?}",
                answer.status, answer.body
            );
            assert_eq!(
                answer.code, "ResourceNotFoundException",
                "partition {partition:?} on {operation}: expected ResourceNotFoundException, \
                 got {:?}",
                answer.code
            );
            assert_eq!(
                text(&answer.body, "message"),
                expected,
                "partition {partition:?} on {operation}: expected {expected:?}, got {:?}",
                answer.body
            );
        }
    }
}

/// The expression the sibling suites of this target spell out is the declared
/// one, so what they pin and what the models say cannot drift apart either.
#[test]
fn the_expression_the_sibling_suites_quote_is_the_declared_one() {
    let declared = declared_pattern(OVERLAY, SAVINGS_PLAN_ARN);
    assert_eq!(
        SAVINGS_PLAN_ARN_PATTERN, declared,
        "the constant the suites quote must be the expression {OVERLAY} declares for {SAVINGS_PLAN_ARN}, \
         got {SAVINGS_PLAN_ARN_PATTERN:?} against {declared:?}"
    );
}
