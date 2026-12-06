// SPDX-License-Identifier: CC0-1.0

//! The two options the model scopes to the SHARD event sources, stated for a mapping whose
//! source delivers no shards.
//!
//! RULE: `TumblingWindowInSeconds` and `ParallelizationFactor` are each "(Kinesis and DynamoDB
//! Streams only)" — one is the window a shard's records are aggregated over, the other how many
//! batches of ONE shard are processed at once — so a mapping on a source that delivers no
//! shards has neither, and a create or update stating one for such a source is refused with the
//! modelled `InvalidParameterValueException` (HTTP 400), leaving the mapping as it was. A
//! mapping on one of the two shard sources takes both.
//!
//! The rows differ along what the rule generalises over: WHICH option is stated, WHICH source
//! the mapping polls (an Amazon SQS queue this emulator minted, an Amazon MQ broker, a Kinesis
//! data stream and a DynamoDB table's stream — the two shard sources being the controls), and
//! WHICH call states it (the create that wires the mapping, and the update that reconfigures
//! one already wired).
//!
//! Sources: the member documentation quoted above
//! (`smithy_query(query="operation",operation="CreateEventSourceMapping")`), which scopes both
//! members to the same pair.

use serde_json::{json, Value};

use crate::event_source_mappings::{
    call, create_function, create_mapping, create_request, get_mapping, given_broker,
    list_mappings, refusal_message, router_with_queues, Answer, DYNAMODB_SOURCE, KINESIS_SOURCE,
    MAPPINGS_URI, MQ_BROKER_NAME,
};

/// The modelled 400 an option the mapping's source does not take is refused with.
const INVALID_PARAMETER: &str = "InvalidParameterValueException";

/// One row: the option stated, the member name the refusal has to name, and the value.
struct Option_ {
    member: &'static str,
    value: Value,
}

/// The two options the rule covers, each with a value inside its own modelled range
/// (`TumblingWindowInSeconds` 0..900, `ParallelizationFactor` 1..10).
fn options() -> Vec<Option_> {
    vec![
        Option_ {
            member: "TumblingWindowInSeconds",
            value: json!(60),
        },
        Option_ {
            member: "ParallelizationFactor",
            value: json!(2),
        },
    ]
}

/// The sentence a stated option is refused with, which names the member and nothing else.
fn expected_refusal(member: &str) -> String {
    format!("Unsupported {member} parameter for given event source mapping type.")
}

/// Whether `answer` is the refusal `member` owes.
fn assert_refused(case: &str, member: &str, answer: &Answer) {
    assert_eq!(
        (answer.status, answer.error_code().as_str()),
        (400, INVALID_PARAMETER),
        "case {case:?}: expected 400 {INVALID_PARAMETER}, got {} {}",
        answer.status,
        answer.text()
    );
    assert_eq!(
        refusal_message(answer).as_deref(),
        Some(expected_refusal(member).as_str()),
        "case {case:?}: expected {:?}, got {}",
        expected_refusal(member),
        answer.text()
    );
}

/// A create stating a shard-only option is refused for a source with no shards and served for
/// one with shards, and the refused create leaves no mapping behind.
#[tokio::test]
async fn a_shard_only_option_is_refused_for_a_source_that_delivers_no_shards() {
    let router = router_with_queues();
    let (_url, queue_arn) = crate::event_source_mappings::create_queue(
        &router,
        "a queue source",
        "shard-only-options",
        &json!({}),
    )
    .await;
    let broker_arn = given_broker(&router, MQ_BROKER_NAME).await;

    // (case, the source the mapping polls, whether it delivers shards)
    let sources: Vec<(&str, String, bool)> = vec![
        ("an Amazon SQS queue", queue_arn, false),
        ("an Amazon MQ broker", broker_arn, false),
        ("a Kinesis data stream", KINESIS_SOURCE.to_string(), true),
        ("a DynamoDB table's stream", DYNAMODB_SOURCE.to_string(), true),
    ];

    for (index, option) in options().iter().enumerate() {
        for (position, (source_case, source, shards)) in sources.iter().enumerate() {
            let case = format!("{} with {}", source_case, option.member);
            let function = format!("shard-only-{index}-{position}");
            create_function(&router, &function).await;
            let mut extras = json!({ option.member: option.value.clone() });
            if *shards {
                // "Required for Amazon Kinesis and Amazon DynamoDB Stream event sources."
                extras["StartingPosition"] = json!("LATEST");
            }
            let answered =
                create_mapping(&router, &create_request(&function, Some(source), &extras)).await;
            if *shards {
                assert_eq!(
                    answered.status,
                    202,
                    "case {case:?}: a shard source takes the option, got {} {}",
                    answered.status,
                    answered.text()
                );
                let uuid = answered
                    .string("UUID")
                    .unwrap_or_else(|| panic!("case {case:?}: no UUID in {}", answered.text()));
                let reading = get_mapping(&router, &uuid).await;
                assert_eq!(
                    reading.json().get(option.member),
                    Some(&option.value),
                    "case {case:?}: the mapping must read back carrying the option, got {}",
                    reading.text()
                );
                continue;
            }
            assert_refused(&case, option.member, &answered);
            let listed = list_mappings(&router, &format!("FunctionName={function}")).await;
            assert_eq!(
                (listed.status, listed.listed_uuids()),
                (200, Vec::new()),
                "case {case:?}: a refused create must leave no mapping behind, got {} {}",
                listed.status,
                listed.text()
            );
        }
    }
}

/// An update stating a shard-only option is refused for a mapping whose source delivers no
/// shards, and the mapping is left exactly as it was.
#[tokio::test]
async fn an_update_cannot_add_a_shard_only_option_to_a_mapping_with_no_shards() {
    let router = router_with_queues();
    let (_url, queue_arn) = crate::event_source_mappings::create_queue(
        &router,
        "an update on a queue source",
        "shard-only-update",
        &json!({}),
    )
    .await;
    create_function(&router, "shard-only-update-fn").await;
    let created = create_mapping(
        &router,
        &create_request("shard-only-update-fn", Some(&queue_arn), &json!({})),
    )
    .await;
    assert_eq!(
        created.status,
        202,
        "the mapping under test must be created, got {} {}",
        created.status,
        created.text()
    );
    let uuid = created
        .string("UUID")
        .unwrap_or_else(|| panic!("no UUID in {}", created.text()));

    for option in options() {
        let case = format!("an update stating {}", option.member);
        let answered = call(
            &router,
            "PUT",
            &format!("{MAPPINGS_URI}/{uuid}"),
            &json!({ option.member: option.value.clone() }),
        )
        .await;
        assert_refused(&case, option.member, &answered);
        let reading = get_mapping(&router, &uuid).await;
        assert_eq!(
            reading.json().get(option.member),
            None,
            "case {case:?}: a refused update leaves the mapping without the option, got {}",
            reading.text()
        );
    }
}
