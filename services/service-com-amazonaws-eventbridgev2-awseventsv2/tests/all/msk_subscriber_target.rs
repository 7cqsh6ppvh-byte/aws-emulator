// SPDX-License-Identifier: CC0-1.0

//! The Amazon MSK cluster a subscriber may target, and the parameters block such a target
//! takes.
//!
//! RULE — the parameters member of `InvokeConfiguration` a subscriber may state follows from
//! the SERVICE its `TargetArn` names: `MskParameters` is "MSK (Apache Kafka) invocation
//! parameters for subscribers targeting an Amazon MSK cluster"
//! (`smithy_query(query="shape", shape="MskParameters")`), so a subscriber whose target is an
//! MSK cluster states that block and no other, and `MskParameters` on a target of any other
//! service names a call that cannot be made to it — a request parameter that is not valid.
//! What the subscriber stated is read back out of the store by every later read of it.
//!
//! RULE — `SubscriberDetails` carries "Values EventBridge manages for a subscriber that
//! depend on its target type. Only the member for the subscriber's target type is set", and
//! its one member reports the connectivity EventBridge sets up to an MSK cluster. This
//! emulator sets up none, so no read reports a provisioning state for it: a status for work
//! nothing did would say more than the emulator knows.
//!
//! The rows span what the rule generalises over: the MSK target and the parameters it takes,
//! the same block on targets of three other services, and another service's block on the MSK
//! target.

use engine::InMemoryEngine;

use service_com_amazonaws_eventbridgev2_awseventsv2 as eventsv2;

use eventsv2::ops::create_subscriber::CreateSubscriber;
use eventsv2::ops::describe_subscriber::DescribeSubscriber;
use eventsv2::ops::types::{
    CreateSubscriberInput, DescribeSubscriberInput, InvokeConfiguration, MskHeader, MskParameters,
    SqsParameters,
};

use crate::modelled_input_refusal::{
    fresh_client_token, refusal, rendered, INVALID_INPUT_EXCEPTION, REGION,
};
use crate::webhook_event_source::{Webhooks, ACCOUNT, ROLE_ARN};

/// An MSK cluster ARN of the calling account, of the form that service mints:
/// `arn:aws:kafka:<region>:<account>:cluster/<name>/<id>`.
fn cluster(name: &str) -> String {
    format!(
        "arn:aws:kafka:{REGION}:{ACCOUNT}:cluster/{name}/\
         11111111-2222-3333-4444-555555555555-7"
    )
}

/// The MSK parameters a subscriber states: the topic it produces to, how it connects, and
/// the record shape — every member read back by a later read of the subscriber.
fn msk_parameters() -> MskParameters {
    MskParameters {
        topic_name: "orders".to_string(),
        compression: Some("GZIP".to_string()),
        acks: Some("ALL".to_string()),
        partition_key: Some("{% $events.data.customerId %}".to_string()),
        headers: Some(vec![MskHeader {
            key: "event-source".to_string(),
            value: Some("eventbridge".to_string()),
        }]),
        client_id: Some("eventbridge-subscriber".to_string()),
        connectivity: "PUBLIC".to_string(),
    }
}

/// A `CreateSubscriberInput` on `event_bus_arn` invoking `target_arn` with
/// `invoke_configuration`'s parameters.
fn create_subscriber(
    name: &str,
    event_bus_arn: &str,
    invoke_configuration: InvokeConfiguration,
) -> CreateSubscriberInput {
    CreateSubscriberInput {
        name: name.to_string(),
        event_bus_arn: event_bus_arn.to_string(),
        invoke_configuration,
        client_token: Some(fresh_client_token()),
        ..Default::default()
    }
}

#[tokio::test]
async fn a_subscriber_on_an_msk_cluster_states_and_reports_its_msk_parameters() {
    let wire = Webhooks::new();
    let case = "an MSK cluster target";
    let bus = wire.active_bus(case, "msk-subscriber-bus").await;

    let created = wire
        .ok::<CreateSubscriber<InMemoryEngine>>(
            case,
            &create_subscriber(
                "msk-subscriber",
                &bus,
                InvokeConfiguration {
                    role_arn: ROLE_ARN.to_string(),
                    target_arn: cluster("orders"),
                    msk_parameters: Some(msk_parameters()),
                    ..Default::default()
                },
            ),
        )
        .await;
    let arn = created
        .subscriber_arn
        .clone()
        .unwrap_or_else(|| panic!("case {case:?}: the create reports a SubscriberArn"));
    assert!(
        created.subscriber_details.is_none(),
        "case {case:?}: this emulator provisions no MSK connectivity, so it reports no \
         SubscriberDetails, got {:?}",
        created.subscriber_details
    );

    let described = wire
        .ok::<DescribeSubscriber<InMemoryEngine>>(
            case,
            &DescribeSubscriberInput {
                subscriber_arn: arn.clone(),
            },
        )
        .await;
    let configuration = described
        .invoke_configuration
        .as_ref()
        .unwrap_or_else(|| panic!("case {case:?}: the read reports the InvokeConfiguration"));
    let read = configuration
        .msk_parameters
        .as_ref()
        .unwrap_or_else(|| panic!("case {case:?}: the read reports MskParameters, got {configuration:?}"));
    let stated = msk_parameters();
    assert_eq!(
        (
            read.topic_name.as_str(),
            read.connectivity.as_str(),
            read.compression.as_deref(),
            read.acks.as_deref(),
            read.partition_key.as_deref(),
            read.client_id.as_deref(),
        ),
        (
            stated.topic_name.as_str(),
            stated.connectivity.as_str(),
            stated.compression.as_deref(),
            stated.acks.as_deref(),
            stated.partition_key.as_deref(),
            stated.client_id.as_deref(),
        ),
        "case {case:?}: every member stated must be read back, got {read:?}"
    );
    let headers = read
        .headers
        .as_ref()
        .unwrap_or_else(|| panic!("case {case:?}: the read reports the record headers"));
    assert_eq!(
        headers
            .iter()
            .map(|header| (header.key.clone(), header.value.clone()))
            .collect::<Vec<_>>(),
        vec![("event-source".to_string(), Some("eventbridge".to_string()))],
        "case {case:?}: the record headers must be read back as stated"
    );
    assert!(
        described.subscriber_details.is_none(),
        "case {case:?}: every read reports no SubscriberDetails while no connectivity is \
         provisioned"
    );
}

#[tokio::test]
async fn a_parameters_block_the_target_does_not_take_is_refused() {
    let wire = Webhooks::new();
    let bus = wire.active_bus("mismatched", "msk-mismatch-bus").await;

    // (case, the target, the configuration, the whole `Message` the refusal carries)
    let rows: Vec<(&str, InvokeConfiguration, String)> = vec![
        (
            "MskParameters on an SQS queue",
            InvokeConfiguration {
                role_arn: ROLE_ARN.to_string(),
                target_arn: format!("arn:aws:sqs:{REGION}:{ACCOUNT}:deliveries"),
                msk_parameters: Some(msk_parameters()),
                ..Default::default()
            },
            format!(
                "MskParameters is not supported for target arn:aws:sqs:{REGION}:{ACCOUNT}:\
                 deliveries. Expected SqsParameters"
            ),
        ),
        (
            "MskParameters on an MSK VPC connection, which is no cluster",
            InvokeConfiguration {
                role_arn: ROLE_ARN.to_string(),
                target_arn: format!(
                    "arn:aws:kafka:{REGION}:{ACCOUNT}:vpc-connection/orders/\
                     11111111-2222-3333-4444-555555555555-7"
                ),
                msk_parameters: Some(msk_parameters()),
                ..Default::default()
            },
            format!(
                "MskParameters is not supported for target arn:aws:kafka:{REGION}:{ACCOUNT}:\
                 vpc-connection/orders/11111111-2222-3333-4444-555555555555-7. Expected no \
                 target parameters"
            ),
        ),
        (
            "SqsParameters on an MSK cluster",
            InvokeConfiguration {
                role_arn: ROLE_ARN.to_string(),
                target_arn: cluster("orders"),
                sqs_parameters: Some(SqsParameters::default()),
                ..Default::default()
            },
            format!(
                "SqsParameters is not supported for target {}. Expected MskParameters",
                cluster("orders")
            ),
        ),
    ];

    for (index, (case, configuration, message)) in rows.into_iter().enumerate() {
        let (status, body) = wire
            .call::<CreateSubscriber<InMemoryEngine>>(&create_subscriber(
                &format!("mismatched-subscriber-{index}"),
                &bus,
                configuration,
            ))
            .await;
        assert_eq!(
            status, 400,
            "case {case:?}: CreateSubscriber must answer 400, got {status} with {:?}",
            rendered(&body)
        );
        let (code, answered) = refusal(case, &body);
        assert_eq!(
            (code.as_str(), answered.as_str()),
            (INVALID_INPUT_EXCEPTION, message.as_str()),
            "case {case:?}: expected {INVALID_INPUT_EXCEPTION} {message:?}"
        );
    }
}
