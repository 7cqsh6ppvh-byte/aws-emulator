// SPDX-License-Identifier: CC0-1.0

//! What a FIFO SNS topic accepts as a SUBSCRIBER when the subscriber is a delivery stream
//! Firehose really holds, created under a role IAM really holds, delivering into a bucket Amazon
//! S3 really holds.
//!
//! The rule under test: **a topic created with `FifoTopic` `true` hands its subscribers the
//! topic's messages in the order they were published, and the only subscriber SNS has an ordered
//! delivery for is an Amazon SQS queue ("sqs – delivery of JSON-encoded message to an Amazon SQS
//! queue", `smithy_query(query="doc",shape="SubscribeInput",member="Protocol")`), so `Subscribe`
//! over any OTHER protocol of that member's list against a FIFO topic is refused with HTTP 400
//! under the modelled `InvalidParameterException` (`awsQueryError` code `InvalidParameter`) and
//! the sentence `Invalid parameter: Invalid protocol type: ` followed by the `Protocol` value the
//! request carried, with nothing written — while the same protocol, endpoint and attributes on a
//! STANDARD topic are accepted and read back as the subscription that was asked for.** The
//! refusal is the TOPIC's kind and nothing else: not the protocol on its own, not the endpoint,
//! not the attributes the protocol cannot be subscribed without, and not whether the resource the
//! endpoint names exists.
//!
//! Four services have to agree for the `firehose` rows to mean anything, which is why this suite
//! lives here rather than in the SNS crate: the endpoint of each is the ARN of a delivery stream
//! FIREHOSE reports `ACTIVE` through its own `DescribeDeliveryStream`, created with the delivery
//! role IAM holds and the destination bucket Amazon S3 holds, and the subscription carries the
//! `SubscriptionRoleArn` of a second role IAM holds — so a FIFO topic refusing that stream cannot
//! be the stream failing to resolve or the role being absent, and the standard topic accepting it
//! cannot be SNS ignoring the endpoint. The protocol CATALOG of the same rule is pinned beside
//! this suite over endpoint forms rather than live resources
//! ([`super::sns_fifo_topic_refuses_a_lambda_subscriber`] and the SNS crate's
//! `fifo_pairing_and_subscribe_conflicts`); what only this suite reaches is the live Firehose leg.
//!
//! The rows differ along what the rule generalises over: the FORM of the endpoint behind the
//! refused protocol (a stream created with the extended Amazon S3 destination, one created with
//! the plain Amazon S3 destination, and a delivery-stream ARN Firehose holds no stream for), the
//! protocol token the refusal has to echo (a one-word one and a hyphenated one), and the ordered
//! protocol the same FIFO topic does accept.
//!
//! Nothing here sleeps a span out or reads the wall clock: a stream still `CREATING` is looked at
//! again until Firehose reports it usable, under one deadline far longer than that span.

use std::time::Instant;

use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

use crate::cloudwatch_alarm_action_reaches_its_subscribed_queue::router;
use crate::events_rule_fans_out_to_firehose_and_queue_targets::{
    firehose, given_queue, DEADLINE, LOOK_AGAIN,
};
use crate::events_rule_firehose_target_delivery::{given_role, send, REGION};
use crate::query_wire::{decoded_entries, element, elements, form_encode};

/// The code SNS refuses a parameter under, as the modelled `InvalidParameterException`'s
/// `awsQueryError` declares it.
const INVALID_PARAMETER: &str = "InvalidParameter";

/// The protocol SNS has an ordered delivery for, so the one a FIFO topic is subscribed over.
const ORDERED_PROTOCOL: &str = "sqs";

/// The protocol a delivery-stream subscriber is addressed over ("firehose – delivery of
/// JSON-encoded message to an Amazon Data Firehose delivery stream", `SubscribeInput$Protocol`).
const FIREHOSE_PROTOCOL: &str = "firehose";

/// The attribute a Firehose subscription cannot be created without: "Specifying a valid ARN for
/// this attribute is required for Firehose delivery stream subscriptions"
/// (`SubscribeInput$Attributes`).
const SUBSCRIPTION_ROLE_ARN: &str = "SubscriptionRoleArn";

/// The suffix the name of a FIFO topic carries (`CreateTopicInput$Name`).
const FIFO_SUFFIX: &str = ".fifo";

/// The status a delivery stream that takes data reports
/// (`DeliveryStreamDescription$DeliveryStreamStatus`).
const ACTIVE: &str = "ACTIVE";

/// The bucket every stream this suite creates delivers into.
const BUCKET: &str = "sns-fifo-firehose-destination";

/// The role each STREAM delivers into that bucket under, and the service principal Firehose
/// assumes it as.
const DELIVERY_ROLE: &str = "sns-fifo-firehose-delivery-role";
const FIREHOSE_PRINCIPAL: &str = "firehose.amazonaws.com";
const DELIVERY_ACTION: &str = "s3:PutObject";

/// The role the SUBSCRIPTION names, the principal SNS makes its delivery as, and the call that
/// delivery performs on the stream.
const SUBSCRIPTION_ROLE: &str = "sns-fifo-firehose-subscription-role";
const SNS_PRINCIPAL: &str = "sns.amazonaws.com";
const PUT_RECORD_ACTION: &str = "firehose:PutRecord";

/// The two streams this suite creates, by the destination member each is configured through:
/// `ExtendedS3DestinationConfiguration` and `S3DestinationConfiguration`.
const EXTENDED_STREAM: &str = "sns-fifo-extended-destination";
const PLAIN_STREAM: &str = "sns-fifo-plain-destination";

/// A delivery stream Firehose is never asked to create, so a name it holds nothing under.
const ABSENT_STREAM: &str = "sns-fifo-no-such-stream";

/// The protocols whose subscriber confirms the subscription itself: "If the endpoint type is
/// HTTP/S or email … the endpoint owner must run the ConfirmSubscription action to confirm the
/// subscription" (`Subscribe`). Every other protocol addresses a resource the caller owns, so it
/// is confirmed at once.
const CONFIRMED_BY_THE_SUBSCRIBER: &[&str] = &["http", "https", "email", "email-json"];

/// The sentence SNS refuses a protocol a FIFO topic has no delivery for with: fixed text whose
/// one variable part is the `Protocol` value the request carried.
fn protocol_refusal(protocol: &str) -> String {
    format!("Invalid parameter: Invalid protocol type: {protocol}")
}

/// One row: the case it stands for, the protocol asked for, the endpoint in that protocol's own
/// form, the attributes the protocol cannot be subscribed without, and whether a FIFO topic has
/// an ordered delivery for it.
struct Row {
    case: &'static str,
    protocol: &'static str,
    endpoint: String,
    attributes: Vec<(&'static str, String)>,
    ordered: bool,
}

/// One SNS call over the `awsQuery` form wire, with whatever status it answered.
///
/// The transport is the one every other call of this suite makes
/// ([`crate::events_rule_firehose_target_delivery::send`]), so SNS is reached in the SAME Region
/// as Firehose, IAM and Amazon S3 here and the ARNs of one service are addressable by the next.
/// The status comes back rather than being asserted: a suite reading SNS's own refusal needs the
/// code and the sentence it answered with.
async fn sns(router: &MultiServiceRouter, action: &str, params: &[(&str, &str)]) -> (u16, String) {
    let mut body = format!("Action={action}&Version=2010-03-31");
    for (name, value) in params {
        body.push('&');
        body.push_str(&form_encode(name));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let (status, answered) = send(
        router,
        "sns",
        "POST",
        "/",
        &[("content-type", "application/x-www-form-urlencoded")],
        body.into_bytes(),
    )
    .await;
    (status, String::from_utf8_lossy(&answered).to_string())
}

/// Subscribe `row`'s endpoint over its protocol to `topic`, asking for the subscription's ARN
/// whether or not it is confirmed.
async fn subscribe(router: &MultiServiceRouter, topic: &str, row: &Row) -> (u16, String) {
    let mut params: Vec<(String, String)> = vec![
        ("TopicArn".to_string(), topic.to_string()),
        ("Protocol".to_string(), row.protocol.to_string()),
        ("Endpoint".to_string(), row.endpoint.clone()),
        ("ReturnSubscriptionArn".to_string(), "true".to_string()),
    ];
    for (index, (name, value)) in row.attributes.iter().enumerate() {
        params.push((
            format!("Attributes.entry.{}.key", index + 1),
            (*name).to_string(),
        ));
        params.push((
            format!("Attributes.entry.{}.value", index + 1),
            value.clone(),
        ));
    }
    let borrowed: Vec<(&str, &str)> = params
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect();
    sns(router, "Subscribe", &borrowed).await
}

/// A topic of the given kind where SNS holds it, with its ARN: a FIFO topic is created by the
/// attribute SNS documents for it beside the name suffix it requires.
async fn topic(router: &MultiServiceRouter, name: &str, fifo: bool) -> String {
    let name = if fifo {
        format!("{name}{FIFO_SUFFIX}")
    } else {
        name.to_string()
    };
    let mut params: Vec<(&str, &str)> = vec![("Name", &name)];
    if fifo {
        params.extend([
            ("Attributes.entry.1.key", "FifoTopic"),
            ("Attributes.entry.1.value", "true"),
        ]);
    }
    let (status, body) = sns(router, "CreateTopic", &params).await;
    assert_eq!(
        status, 200,
        "setup: CreateTopic {name:?} expected HTTP 200, got {status} with {body}"
    );
    element(&body, "TopicArn")
}

/// The subscription ARNs a topic lists, and the confirmed-subscription counter it reports.
async fn held(router: &MultiServiceRouter, topic: &str) -> (Vec<String>, String) {
    let (status, listed) = sns(router, "ListSubscriptionsByTopic", &[("TopicArn", topic)]).await;
    assert_eq!(
        status, 200,
        "ListSubscriptionsByTopic {topic}: expected HTTP 200, got {status} with {listed}"
    );
    let (status, attributes) = sns(router, "GetTopicAttributes", &[("TopicArn", topic)]).await;
    assert_eq!(
        status, 200,
        "GetTopicAttributes {topic}: expected HTTP 200, got {status} with {attributes}"
    );
    let confirmed = decoded_entries(&attributes)
        .get("SubscriptionsConfirmed")
        .cloned()
        .unwrap_or_default();
    (elements(&listed, "SubscriptionArn"), confirmed)
}

/// The bucket every stream of this suite delivers into, where Amazon S3 holds it.
async fn given_bucket(router: &MultiServiceRouter) {
    let (status, body) = send(
        router,
        "s3",
        "PUT",
        &format!("/{BUCKET}"),
        &[],
        format!(
            "<CreateBucketConfiguration><LocationConstraint>{REGION}\
             </LocationConstraint></CreateBucketConfiguration>"
        )
        .into_bytes(),
    )
    .await;
    assert_eq!(
        status,
        200,
        "setup: creating s3://{BUCKET} must succeed, got {status} {}",
        String::from_utf8_lossy(&body)
    );
}

/// Create the stream `name` with the destination member `extended` names, and answer the ARN
/// `CreateDeliveryStream` minted for it. The stream is NOT waited for here: both streams are
/// started before either is waited on, so the suite spends one transition rather than two.
async fn start_stream(
    router: &MultiServiceRouter,
    name: &'static str,
    extended: bool,
    delivery_role: &str,
) -> String {
    let destination = json!({
        "RoleARN": delivery_role,
        "BucketARN": format!("arn:aws:s3:::{BUCKET}"),
        "Prefix": format!("{name}/"),
        // Far inside the published ranges (`smithy_query(query="shape",
        // shape="SizeInMBs,IntervalInSeconds")`): this suite puts no record, so the hints only
        // have to be a configuration Firehose accepts.
        "BufferingHints": { "SizeInMBs": 1, "IntervalInSeconds": 0 },
    });
    let mut request = json!({
        "DeliveryStreamName": name,
        // "DirectPut: Provider applications access the Firehose stream directly"
        // (`CreateDeliveryStreamInput$DeliveryStreamType`), which is what an SNS delivery is.
        "DeliveryStreamType": "DirectPut",
    });
    if extended {
        request["ExtendedS3DestinationConfiguration"] = destination;
    } else {
        request["S3DestinationConfiguration"] = destination;
    }
    let created = firehose(router, name, "CreateDeliveryStream", request).await;
    created["DeliveryStreamARN"]
        .as_str()
        .unwrap_or_else(|| panic!("setup: CreateDeliveryStream {name:?} minted no ARN: {created}"))
        .to_string()
}

/// Look at `name` again until Firehose reports it `ACTIVE`, and answer the ARN Firehose itself
/// reports for it — which is the endpoint the rows below subscribe.
async fn active_stream_arn(router: &MultiServiceRouter, name: &str) -> String {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let described = firehose(
            router,
            name,
            "DescribeDeliveryStream",
            json!({ "DeliveryStreamName": name }),
        )
        .await;
        let description = &described["DeliveryStreamDescription"];
        if description["DeliveryStreamStatus"] == json!(ACTIVE) {
            return description["DeliveryStreamARN"]
                .as_str()
                .unwrap_or_else(|| {
                    panic!("setup: Firehose reports {name:?} with no ARN: {described}")
                })
                .to_string();
        }
        assert!(
            Instant::now() < deadline,
            "setup: Firehose must report {name:?} {ACTIVE}, got {described}"
        );
        ::tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// A FIFO topic refuses a Firehose delivery stream Firehose really holds — naming the protocol it
/// was asked for and writing neither a subscription nor a counter — while the same stream, role
/// and attributes on a standard topic are accepted and read back as the subscription asked for.
#[tokio::test]
async fn a_fifo_topic_refuses_a_delivery_stream_firehose_holds() {
    let router = router();
    given_bucket(&router).await;
    let delivery_role = given_role(
        &router,
        "setup",
        DELIVERY_ROLE,
        FIREHOSE_PRINCIPAL,
        Some(DELIVERY_ACTION),
    )
    .await;
    let subscription_role = given_role(
        &router,
        "setup",
        SUBSCRIPTION_ROLE,
        SNS_PRINCIPAL,
        Some(PUT_RECORD_ACTION),
    )
    .await;

    // Both streams are started before either is waited on, then each is looked at until Firehose
    // reports it usable: the endpoints below are the ARNs that service itself reports.
    start_stream(&router, EXTENDED_STREAM, true, &delivery_role).await;
    start_stream(&router, PLAIN_STREAM, false, &delivery_role).await;
    let extended_arn = active_stream_arn(&router, EXTENDED_STREAM).await;
    let plain_arn = active_stream_arn(&router, PLAIN_STREAM).await;

    // And the name of the third row's endpoint is one Firehose holds nothing under, which that
    // service's own listing is what says.
    let listed = firehose(&router, "setup", "ListDeliveryStreams", json!({})).await;
    let names: Vec<String> = listed["DeliveryStreamNames"]
        .as_array()
        .unwrap_or_else(|| panic!("setup: ListDeliveryStreams listed no names: {listed}"))
        .iter()
        .filter_map(|name| name.as_str().map(str::to_string))
        .collect();
    assert!(
        names.iter().any(|name| name == EXTENDED_STREAM)
            && names.iter().any(|name| name == PLAIN_STREAM)
            && !names.iter().any(|name| name == ABSENT_STREAM),
        "setup: Firehose must hold the two streams this suite created and nothing under \
         {ABSENT_STREAM:?}, got {names:?}"
    );
    let absent_arn = format!(
        "arn:aws:firehose:{REGION}:{}:deliverystream/{ABSENT_STREAM}",
        engine::emulator_account_id()
    );

    // The ordered protocol's endpoint is a queue Amazon SQS really holds, so the row the FIFO
    // topic ACCEPTS is as real as the rows it refuses.
    let (_, queue_arn) = given_queue(&router, "setup", "sns-fifo-ordered-subscriber", None).await;

    let with_role = vec![(SUBSCRIPTION_ROLE_ARN, subscription_role.clone())];
    let rows = [
        Row {
            case: "a stream created with the extended Amazon S3 destination",
            protocol: FIREHOSE_PROTOCOL,
            endpoint: extended_arn.clone(),
            attributes: with_role.clone(),
            ordered: false,
        },
        Row {
            case: "a stream created with the plain Amazon S3 destination",
            protocol: FIREHOSE_PROTOCOL,
            endpoint: plain_arn.clone(),
            attributes: with_role.clone(),
            ordered: false,
        },
        Row {
            case: "a delivery-stream ARN Firehose holds no stream for",
            protocol: FIREHOSE_PROTOCOL,
            endpoint: absent_arn,
            attributes: with_role,
            ordered: false,
        },
        Row {
            case: "an email address taking the JSON envelope, whose protocol token is hyphenated",
            protocol: "email-json",
            endpoint: "ops@subscriber.test".to_string(),
            attributes: Vec::new(),
            ordered: false,
        },
        Row {
            case: "the Amazon SQS queue a FIFO topic does have an ordered delivery for",
            protocol: ORDERED_PROTOCOL,
            endpoint: queue_arn,
            attributes: Vec::new(),
            ordered: true,
        },
    ];


    for (index, row) in rows.iter().enumerate() {
        let case = format!("{} over {:?} on a FIFO topic", row.case, row.protocol);
        let fifo = topic(&router, &format!("sns-fifo-subscriber-{index:02}"), true).await;
        let (status, body) = subscribe(&router, &fifo, row).await;

        if row.ordered {
            assert_eq!(
                status, 200,
                "case {case:?}: expected HTTP 200, got {status} with {body}"
            );
            let arn = element(&body, "SubscriptionArn");
            let (listed, confirmed) = held(&router, &fifo).await;
            assert_eq!(
                (listed, confirmed.as_str()),
                (vec![arn], "1"),
                "case {case:?}: the FIFO topic must hold the subscription it accepted"
            );
        } else {
            assert_eq!(
                status, 400,
                "case {case:?}: expected HTTP 400, got {status} with {body}"
            );
            assert_eq!(
                element(&body, "Code"),
                INVALID_PARAMETER,
                "case {case:?}: expected the {INVALID_PARAMETER} code, got {body}"
            );
            assert_eq!(
                element(&body, "Message"),
                protocol_refusal(row.protocol),
                "case {case:?}: expected {:?}, got {body}",
                protocol_refusal(row.protocol)
            );
            let (listed, confirmed) = held(&router, &fifo).await;
            assert!(
                listed.is_empty() && confirmed == "0",
                "case {case:?}: the refused protocol must leave the FIFO topic with no \
                 subscriber, got {listed:?} and {confirmed:?} confirmed"
            );
        }

        // The control: the SAME protocol, endpoint and attributes on a STANDARD topic, which SNS
        // accepts — so what the FIFO topic answered above is the kind of the topic rather than
        // the protocol, the endpoint, the attributes or the stream behind them.
        let standard_case = format!("{} over {:?} on a standard topic", row.case, row.protocol);
        let standard = topic(&router, &format!("sns-standard-subscriber-{index:02}"), false).await;
        let (status, accepted) = subscribe(&router, &standard, row).await;
        assert_eq!(
            status, 200,
            "case {standard_case:?}: expected HTTP 200, got {status} with {accepted}"
        );
        let arn = element(&accepted, "SubscriptionArn");
        assert!(
            arn.starts_with(&format!("{standard}:")),
            "case {standard_case:?}: expected a subscription ARN of the topic, got {arn:?}"
        );

        let (status, read) = sns(
            &router,
            "GetSubscriptionAttributes",
            &[("SubscriptionArn", &arn)],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {standard_case:?}: GetSubscriptionAttributes expected HTTP 200, got {status} \
             with {read}"
        );
        let attributes = decoded_entries(&read);
        let pending = CONFIRMED_BY_THE_SUBSCRIBER.contains(&row.protocol);
        assert_eq!(
            (
                attributes.get("Protocol").map(String::as_str),
                attributes.get("Endpoint").map(String::as_str),
                attributes.get("PendingConfirmation").map(String::as_str),
            ),
            (
                Some(row.protocol),
                Some(row.endpoint.as_str()),
                Some(if pending { "true" } else { "false" }),
            ),
            "case {standard_case:?}: the subscription must read back as the one asked for, got \
             {attributes:?}"
        );
        for (name, value) in &row.attributes {
            assert_eq!(
                attributes.get(*name).map(String::as_str),
                Some(value.as_str()),
                "case {standard_case:?}: the accepted subscription must hold the {name} it was \
                 given, got {attributes:?}"
            );
        }
    }

    // And both streams are still the ones Firehose holds, usable, under the ARNs the refused
    // subscriptions named: a refusal SNS states writes nothing in the other service either.
    for (name, arn) in [(EXTENDED_STREAM, extended_arn), (PLAIN_STREAM, plain_arn)] {
        let described = firehose(
            &router,
            name,
            "DescribeDeliveryStream",
            json!({ "DeliveryStreamName": name }),
        )
        .await;
        let description = &described["DeliveryStreamDescription"];
        assert_eq!(
            (
                description["DeliveryStreamStatus"].as_str(),
                description["DeliveryStreamARN"].as_str(),
            ),
            (Some(ACTIVE), Some(arn.as_str())),
            "the subscribed stream {name:?} must outlive every refusal, got {described}"
        );
    }
}
