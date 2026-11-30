// SPDX-License-Identifier: CC0-1.0

//! Which PARTITION a `SavingsPlanArn` may name, on every operation that carries
//! a member of that shape.
//!
//! The rule is the shape's own expression: the partition field is `aws`
//! optionally continued by a partition name of lower-case letters and hyphens,
//! so an ARN in any AWS partition — the commercial one and every suffixed one
//! beside it — is a well-formed value and reaches the handler, where the store
//! decides (a 404 when nothing holds the plan), while a partition field outside
//! that family is refused at the boundary with a 400 `ValidationException`
//! quoting the expression verbatim.
//!
//! The enforced set and the quoted text are the same expression, so this suite
//! asserts both halves: which partitions get through, and what the refusal says
//! for one that does not.
//!
//! Everything goes through the same `MultiServiceRouter` the emulator boots,
//! reusing the harness in [`crate::savings_plans_lifecycle`].

use serde_json::{json, Value};

use crate::savings_plans_lifecycle::{text, Emulator, ONE_YEAR};
use crate::tagging_error_paths::SAVINGS_PLAN_ARN_PATTERN;

/// This service's ARN namespace — the service field an ARN of ours carries.
///
/// Source: `smithy_query(query="service_info",
/// model_path="services/service-com-amazonaws-savingsplans-awssavingsplan/\
/// smithy-model/com-amazonaws-savingsplans-awssavingsplan.json")` →
/// `awsService.arnNamespace`.
const ARN_NAMESPACE: &str = "savingsplans";

/// Every operation whose input carries a `resourceArn` typed `SavingsPlanArn`.
///
/// Source: `smithy_query(query="digest", model_path=…)`.
const RESOURCE_ARN_OPERATIONS: [&str; 3] = ["ListTagsForResource", "TagResource", "UntagResource"];

/// Partition names the shape's `aws([-a-z]*)?` group admits: the commercial
/// partition and the suffixed ones AWS publishes, plus a name it does not
/// publish, since the group constrains the SPELLING and not the catalog.
///
/// Source: the partition field of the expression the `SavingsPlanArn` declaration in
/// `smithy-model/local-additions.json` (this crate's overlay model, see
/// `smithy-model/LOCAL-ADDITIONS.md`) spells.
const PARTITIONS_IN_THE_FAMILY: [&str; 7] = [
    "aws",
    "aws-cn",
    "aws-us-gov",
    "aws-iso",
    "aws-iso-b",
    "aws-iso-f",
    "aws-unpublished-partition",
];

/// Partition fields outside that group, each missing it a different way.
const PARTITIONS_OUTSIDE_THE_FAMILY: [(&str, &str); 6] = [
    ("another cloud entirely", "azure"),
    ("upper case", "AWS"),
    ("an upper-case suffix", "aws-US-GOV"),
    ("a digit in the stem", "aws1"),
    ("a digit in the suffix", "aws-gov1"),
    ("the empty partition field", ""),
];

/// An ARN of `service` in `partition`, assembled field by field so a row can
/// vary one field at a time. The region alternative is left empty and the
/// resource id is a uuid of the version and variant the expression admits.
fn arn(partition: &str, service: &str, resource_id: &str) -> String {
    format!("arn:{partition}:{service}::000000000000:savingsplan/{resource_id}")
}

/// A distinct well-formed uuid per `index`, with a `[1-5]` version nibble and an
/// `[89ab]` variant nibble, as the expression requires.
fn uuid(index: usize) -> String {
    let version = index % 5 + 1;
    let variant = ['8', '9', 'a', 'b'][index % 4];
    format!("{index:08x}-1111-{version}111-{variant}111-111111111111")
}

/// A request for `operation` pointed at `resource_arn`, carrying whatever else
/// that operation requires so the only thing under test is the ARN.
fn request(operation: &str, resource_arn: &str) -> Value {
    let mut request = json!({ "resourceArn": resource_arn });
    if operation == "TagResource" {
        request["tags"] = json!({ "k": "v" });
    }
    if operation == "UntagResource" {
        request["tagKeys"] = json!(["k"]);
    }
    request
}

/// An ARN in ANY partition of the family is a value of the shape: it gets past
/// the boundary on every operation that carries one and is answered from the
/// store, which holds no such plan — so the 404 naming the ARN the caller sent,
/// never a boundary refusal.
#[tokio::test]
async fn an_arn_in_any_aws_partition_reaches_the_handler() {
    let emulator = Emulator::new();

    for (index, partition) in PARTITIONS_IN_THE_FAMILY.into_iter().enumerate() {
        let resource_arn = arn(partition, ARN_NAMESPACE, &uuid(index));
        let expected = format!("Resource with resourceArn: {resource_arn} doesn't exist");
        for operation in RESOURCE_ARN_OPERATIONS {
            let answer = emulator
                .call(operation, request(operation, &resource_arn))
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

        // The same shape nested inside a list member of another operation.
        let listed = emulator
            .call(
                "DescribeSavingsPlans",
                json!({ "savingsPlanArns": [resource_arn.clone()] }),
            )
            .await;
        assert_eq!(
            listed.status, 200,
            "partition {partition:?} on DescribeSavingsPlans: expected 200, got {} {:?}",
            listed.status, listed.body
        );
        assert!(
            listed.list("savingsPlans").is_empty(),
            "partition {partition:?} on DescribeSavingsPlans: this ARN names no plan of ours, \
             so the answer must be empty, got {:?}",
            listed.body
        );
    }
}

/// A partition field outside that group is not a value of the shape: the
/// boundary refuses it with the expression quoted exactly as the shape declares
/// it, at the member's request-rooted path, on every operation that carries one.
#[tokio::test]
async fn a_partition_outside_the_family_is_refused_quoting_the_expression() {
    let emulator = Emulator::new();

    for (index, (case, partition)) in PARTITIONS_OUTSIDE_THE_FAMILY.into_iter().enumerate() {
        let resource_arn = arn(partition, ARN_NAMESPACE, &uuid(index));
        for operation in RESOURCE_ARN_OPERATIONS {
            let answer = emulator
                .call(operation, request(operation, &resource_arn))
                .await;
            let expected = format!(
                "1 validation error detected: Value '{resource_arn}' at \
                 'originalRequest.resourceArn' failed to satisfy constraint: Member must \
                 satisfy regular expression pattern: {SAVINGS_PLAN_ARN_PATTERN}"
            );
            assert_eq!(
                answer.status, 400,
                "case {case:?} ({partition:?}) on {operation}: expected 400, got {} {:?}",
                answer.status, answer.body
            );
            assert_eq!(
                answer.code, "ValidationException",
                "case {case:?} ({partition:?}) on {operation}: expected ValidationException, \
                 got {:?}",
                answer.code
            );
            assert_eq!(
                text(&answer.body, "message"),
                expected,
                "case {case:?} ({partition:?}) on {operation}: expected {expected:?}, got {:?}",
                answer.body
            );
        }
    }
}

/// The partition is not what makes an ARN foreign: an ARN of ANOTHER service's
/// namespace is refused by the handler's own rule in every partition of the
/// family, with the one message that rule words.
#[tokio::test]
async fn a_foreign_service_arn_is_refused_the_same_way_in_every_partition() {
    let emulator = Emulator::new();

    for (index, partition) in PARTITIONS_IN_THE_FAMILY.into_iter().enumerate() {
        let resource_arn = arn(partition, "lambda", &uuid(index));
        let expected = format!(
            "resourceArn '{resource_arn}' is not the ARN of a {ARN_NAMESPACE} savingsplan resource"
        );
        for operation in RESOURCE_ARN_OPERATIONS {
            let answer = emulator
                .call(operation, request(operation, &resource_arn))
                .await;
            assert_eq!(
                answer.status, 400,
                "partition {partition:?} on {operation}: expected 400, got {} {:?}",
                answer.status, answer.body
            );
            assert_eq!(
                answer.code, "ValidationException",
                "partition {partition:?} on {operation}: expected ValidationException, got {:?}",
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

/// The control: the ARN this emulator mints still names a partition of the
/// family, so a plan it sold is still tagged and read back through its own ARN.
#[tokio::test]
async fn the_minted_arn_names_a_partition_of_the_family_and_still_round_trips() {
    let emulator = Emulator::new();
    let offering_id = text(
        &emulator.offering("Compute", "No Upfront", ONE_YEAR).await,
        "offeringId",
    );
    let savings_plan_id = emulator
        .purchase(json!({ "savingsPlanOfferingId": offering_id, "commitment": "0.1" }))
        .await;
    let resource_arn = text(&emulator.plan(&savings_plan_id).await, "savingsPlanArn");

    let partition = resource_arn.split(':').nth(1).unwrap_or_default().to_string();
    assert!(
        partition
            .strip_prefix("aws")
            .is_some_and(|name| name.bytes().all(|b| b == b'-' || b.is_ascii_lowercase())),
        "minted ARN {resource_arn}: expected a partition of the aws family, got {partition:?}"
    );

    let tagged = emulator
        .call(
            "TagResource",
            json!({ "resourceArn": resource_arn, "tags": { "env": "test" } }),
        )
        .await;
    assert_eq!(
        tagged.status, 200,
        "TagResource on {resource_arn}: expected 200, got {} {:?}",
        tagged.status, tagged.body
    );
    let listed = emulator
        .call("ListTagsForResource", json!({ "resourceArn": resource_arn }))
        .await;
    assert_eq!(
        listed.get("tags"),
        &json!({ "env": "test" }),
        "ListTagsForResource on {resource_arn}: expected the tag written, got {:?}",
        listed.body
    );
}
