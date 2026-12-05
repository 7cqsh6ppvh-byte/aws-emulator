// SPDX-License-Identifier: CC0-1.0

//! What kind of SUBSCRIBER a FIFO SNS topic takes, over the whole mounted service set: the
//! ordered one, and no other — a Lambda function included, however real the function is.
//!
//! The rule under test: **a topic created with `FifoTopic` `true` delivers its messages in the
//! order they were published, and the only subscriber SNS has an ordered delivery for is an
//! Amazon SQS queue ("sqs – delivery of JSON-encoded message to an Amazon SQS queue",
//! `smithy_query(query="doc",shape="SubscribeInput",member="Protocol")`), so `Subscribe` over
//! any OTHER protocol of that member's list against a FIFO topic is refused with HTTP 400 under
//! the modelled `InvalidParameterException` (`awsQueryError` code `InvalidParameter`) and the
//! sentence `Invalid parameter: Invalid protocol type: ` followed by the protocol the request
//! asked for, with nothing created — while the same protocol, endpoint and attributes on a
//! STANDARD topic are accepted and read back as the subscription asked for.** The refusal is
//! the TOPIC's kind and nothing else: neither the protocol on its own, nor the endpoint, nor
//! whether the resource it names exists.
//!
//! Two services have to agree about the same value for the `lambda` rows to mean anything, which
//! is why the suite lives here rather than in the SNS crate: their endpoint is the ARN of a
//! function Lambda really HOLDS — its unqualified ARN and the ARN of a version it really
//! PUBLISHED, both read back through that service's own `GetFunction` — so a FIFO topic refusing
//! it cannot be the function failing to resolve, and the standard topic accepting it cannot be
//! SNS ignoring the endpoint.
//!
//! The rows differ along what the rule generalises over: every protocol
//! `SubscribeInput$Protocol` lists, each with an endpoint in the form
//! `SubscribeInput$Endpoint` gives for it (a URL under the protocol's own scheme, an email
//! address, a phone number, or the ARN of the resource the protocol names), the `lambda` one
//! twice for the two qualifier forms a function ARN carries; crossed with the two ways a FIFO
//! topic is created (the `FifoTopic` attribute alone, and beside the content-based deduplication
//! a FIFO topic also takes).

use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

use crate::cloudwatch_alarm_action_reaches_its_subscribed_queue::router;
use crate::lambda_signing_name_routing::{ACCOUNT, REGION, ROLE, ZIP_FILE};
use crate::query_wire::{decoded_entries, element, elements};
use crate::sns_lambda_subscribe_judges_the_endpoint_form::sns;
use crate::sns_lambda_subscription_permission_boundary::lambda;

/// The code SNS refuses a parameter under, as the modelled `InvalidParameterException`'s
/// `awsQueryError` declares it.
const INVALID_PARAMETER: &str = "InvalidParameter";

/// The protocol SNS has an ordered delivery for, so the one a FIFO topic is subscribed over.
const ORDERED_PROTOCOL: &str = "sqs";

/// The suffix the name of a FIFO topic carries (`CreateTopicInput$Name`).
const FIFO_SUFFIX: &str = ".fifo";

/// The function this suite creates where Lambda holds it: the endpoint of the `lambda` rows is
/// its ARN, so neither half of the rule can be passing because the function does not resolve.
const FUNCTION: &str = "sns-fifo-subscriber";

/// The version that function publishes, which is the qualifier the second `lambda` row's
/// endpoint carries.
const VERSION: &str = "1";

/// The protocols whose subscriber has to confirm the subscription before SNS delivers to it:
/// "If the endpoint type is HTTP/S or email … the endpoint owner must run the
/// ConfirmSubscription action to confirm the subscription" (`Subscribe`). Every other protocol
/// addresses an AWS resource the caller already owns, so it is confirmed at once.
const CONFIRMED_BY_THE_SUBSCRIBER: &[&str] = &["http", "https", "email", "email-json"];

/// One row: the case it stands for, the protocol asked for, the endpoint in that protocol's own
/// form, and the attributes the protocol cannot be subscribed without.
struct Row {
    case: &'static str,
    protocol: &'static str,
    endpoint: String,
    attributes: Vec<(&'static str, String)>,
}

/// The sentence SNS refuses a protocol a FIFO topic has no delivery for with: fixed text whose
/// one variable part is the protocol value the request carried.
fn protocol_refusal(protocol: &str) -> String {
    format!("Invalid parameter: Invalid protocol type: {protocol}")
}

/// EVERY protocol `SubscribeInput$Protocol` lists — "Supported protocols include: http, https,
/// email, email-json, sms, sqs, application, lambda, firehose" — each beside an endpoint in the
/// form `SubscribeInput$Endpoint` gives it, so the rule is read on the protocols a FIFO topic
/// refuses as well as on the one it takes.
///
/// `function_arn` is the ARN of the function Lambda really holds, which is what makes the two
/// `lambda` rows an observation across services rather than a string this suite made up.
fn rows(function_arn: &str) -> Vec<Row> {
    let role = format!("arn:aws:iam::{ACCOUNT}:role/sns-fifo-delivery");
    let plain = |case: &'static str, protocol: &'static str, endpoint: String| Row {
        case,
        protocol,
        endpoint,
        attributes: Vec::new(),
    };
    vec![
        plain(
            "an HTTP endpoint",
            "http",
            "http://subscriber.test/hook".to_string(),
        ),
        plain(
            "an HTTPS endpoint",
            "https",
            "https://subscriber.test/hook".to_string(),
        ),
        plain(
            "an email address",
            "email",
            "ops@subscriber.test".to_string(),
        ),
        plain(
            "an email address taking the JSON envelope",
            "email-json",
            "ops@subscriber.test".to_string(),
        ),
        plain("a phone number", "sms", "+15550100".to_string()),
        plain(
            "an Amazon SQS queue",
            ORDERED_PROTOCOL,
            format!("arn:aws:sqs:{REGION}:{ACCOUNT}:fifo-catalog-queue"),
        ),
        plain(
            "a mobile platform endpoint",
            "application",
            format!(
                "arn:aws:sns:{REGION}:{ACCOUNT}:endpoint/GCM/fifo-catalog-app/\
                 00000000-0000-4000-8000-000000000000"
            ),
        ),
        plain(
            "the unqualified ARN of a function that exists",
            "lambda",
            function_arn.to_string(),
        ),
        plain(
            "the ARN of a published version of that function",
            "lambda",
            format!("{function_arn}:{VERSION}"),
        ),
        Row {
            case: "a Firehose delivery stream with the role it is subscribed with",
            protocol: "firehose",
            endpoint: format!("arn:aws:firehose:{REGION}:{ACCOUNT}:deliverystream/fifo-catalog"),
            attributes: vec![("SubscriptionRoleArn", role)],
        },
    ]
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

/// A topic of the given kind, with its ARN: a FIFO topic is created by the attribute SNS
/// documents for it beside the name suffix it requires, and — for the second FIFO form — the
/// content-based deduplication such a topic also takes.
async fn topic(
    router: &MultiServiceRouter,
    name: &str,
    fifo: bool,
    content_based_deduplication: bool,
) -> String {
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
    if content_based_deduplication {
        params.extend([
            ("Attributes.entry.2.key", "ContentBasedDeduplication"),
            ("Attributes.entry.2.value", "true"),
        ]);
    }
    let (status, body) = sns(router, "CreateTopic", &params).await;
    assert_eq!(
        status, 200,
        "CreateTopic {name:?}: expected HTTP 200, got {status} with {body}"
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

/// Create [`FUNCTION`] where Lambda holds it, publish a version of it, and read both back
/// through that service's own `GetFunction`. Answers the function's unqualified ARN.
async fn published_function(router: &MultiServiceRouter) -> String {
    // A function RUNS AS the role its create names, resolved against this account's IAM
    // before anything is stored, and this suite mounts IAM beside Lambda — so the role is
    // provisioned there first
    // (`crate::lambda_execution_role_trust::given_execution_role`).
    crate::lambda_execution_role_trust::given_execution_role(router, FUNCTION, ROLE).await;
    let (status, created) = lambda(
        router,
        "POST",
        "/2015-03-31/functions",
        Some(json!({
            "FunctionName": FUNCTION,
            "Role": ROLE,
            "Runtime": "python3.12",
            "Handler": "index.handler",
            "Code": { "ZipFile": ZIP_FILE },
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "setup: expected HTTP 201 from CreateFunction for {FUNCTION:?}, got {status} with {created}"
    );
    let (status, published) = lambda(
        router,
        "POST",
        &format!("/2015-03-31/functions/{FUNCTION}/versions"),
        None,
    )
    .await;
    assert_eq!(
        status, 201,
        "setup: expected HTTP 201 from PublishVersion, got {status} with {published}"
    );
    assert_eq!(
        published["Version"].as_str(),
        Some(VERSION),
        "setup: expected the first published version to be {VERSION:?}, got {published}"
    );

    // Both the function and that version are what Lambda reports, so the endpoints the rows
    // below carry name resources that really exist.
    let (status, fetched) = lambda(
        router,
        "GET",
        &format!("/2015-03-31/functions/{FUNCTION}"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: Lambda must report the function it created, got {status} with {fetched}"
    );
    let arn = fetched["Configuration"]["FunctionArn"]
        .as_str()
        .unwrap_or_else(|| panic!("setup: GetFunction published no FunctionArn, got {fetched}"))
        .to_string();
    let (status, qualified) = lambda(
        router,
        "GET",
        &format!("/2015-03-31/functions/{FUNCTION}?Qualifier={VERSION}"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: Lambda must report the version it published, got {status} with {qualified}"
    );
    arn
}

/// A FIFO topic refuses every protocol but the ordered one — the ARN of a function that really
/// exists included — naming the protocol it was asked for, and writes neither a subscription nor
/// a counter; the same protocol, endpoint and attributes on a standard topic are accepted and
/// read back as the subscription asked for.
#[tokio::test]
async fn a_fifo_topic_subscribes_only_the_ordered_subscriber() {
    let router = router();
    let function_arn = published_function(&router).await;
    let rows = rows(&function_arn);

    // The two ways a FIFO topic is created: the attribute that makes it one, and that attribute
    // beside the deduplication such a topic also takes.
    for (kind, deduplicating) in [
        ("a FIFO topic", false),
        ("a FIFO topic deduplicating on content", true),
    ] {
        for (index, row) in rows.iter().enumerate() {
            let case = format!("{} over {:?} on {kind}", row.case, row.protocol);
            let fifo = topic(
                &router,
                &format!("sns-fifo-subscriber-{}-{index:02}", u8::from(deduplicating)),
                true,
                deduplicating,
            )
            .await;
            let (status, body) = subscribe(&router, &fifo, row).await;

            if row.protocol == ORDERED_PROTOCOL {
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
                continue;
            }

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
    }

    // The control: the same protocol, endpoint and attributes on a STANDARD topic, which SNS
    // accepts — so what each FIFO topic refused above is the kind of the topic rather than the
    // protocol, the endpoint or the attributes.
    for (index, row) in rows.iter().enumerate() {
        let case = format!("{} over {:?} on a standard topic", row.case, row.protocol);
        let standard = topic(
            &router,
            &format!("sns-standard-subscriber-{index:02}"),
            false,
            false,
        )
        .await;
        let (status, body) = subscribe(&router, &standard, row).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200, got {status} with {body}"
        );
        let arn = element(&body, "SubscriptionArn");
        assert!(
            arn.starts_with(&format!("{standard}:")),
            "case {case:?}: expected a subscription ARN of the topic, got {arn:?}"
        );

        let (status, read) = sns(
            &router,
            "GetSubscriptionAttributes",
            &[("SubscriptionArn", &arn)],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: GetSubscriptionAttributes expected HTTP 200, got {status} with {read}"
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
            "case {case:?}: the subscription must read back as the one asked for, got \
             {attributes:?}"
        );
    }

    // And the function the refused endpoints named is still the one Lambda holds: a refused
    // Subscribe touched neither service's state.
    let (status, fetched) = lambda(
        &router,
        "GET",
        &format!("/2015-03-31/functions/{FUNCTION}"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "the subscribed function must outlive every refusal, got {status} with {fetched}"
    );
    assert_eq!(
        fetched["Configuration"]["FunctionArn"].as_str(),
        Some(function_arn.as_str()),
        "the subscribed function must outlive every refusal, got {fetched}"
    );
}
