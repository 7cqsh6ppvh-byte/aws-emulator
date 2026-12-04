// SPDX-License-Identifier: CC0-1.0

//! What a SERVED emulator announces to an `https` subscriber that VERIFIES the delivery it is
//! POSTed, and what that verified subscription's own retry budget then costs.
//!
//! The RULES asserted here:
//!
//! * "SigningCertURL — The URL of the certificate that was used to sign the message" (Amazon
//!   SNS Developer Guide, "Verifying the signatures of Amazon SNS messages", which tells a
//!   subscriber to RETRIEVE that URL and extract the public key from it): every URL member of
//!   one delivered document names this process's own HOST, and for a document POSTed to an
//!   endpoint this emulator serves the certificate is announced on that host's default `https`
//!   port — the address such a subscriber fetches it at, resolved inside this process — while
//!   the links beside it carry the port a client dials. So a subscriber that performs the
//!   documented verification before trusting a delivery ADMITS what it is POSTed: it can fetch
//!   the announced certificate, and the signature verifies against it.
//! * "DeliveryPolicy – The policy that defines how Amazon SNS retries failed deliveries to
//!   HTTP/S endpoints" / "RedrivePolicy – When specified, sends undeliverable messages to the
//!   specified Amazon SQS dead-letter queue" (`SetSubscriptionAttributesInput$AttributeName`):
//!   the attempts one notification costs are one plus the `healthyRetryPolicy`'s `numRetries`
//!   of the policy in force on that subscription — the one `EffectiveDeliveryPolicy` reports —
//!   and the notification the endpoint never took is then held in that queue, once.
//!
//! The two are ONE chain: the budget is observable only through a subscription whose
//! confirmation its endpoint ADMITTED, because the `Token` that confirms it travels in that
//! POST and nowhere else.
//!
//! The rows differ along what the rules generalise over: the address this emulator is served
//! at (a loopback literal and the loopback name, each on a port of its own, which is what both
//! announced addresses follow), the KIND of document the subscriber is POSTed (the
//! confirmation request and a publish's notification), and the retry budget the subscription
//! was written (none at all, and one), with both budgets spent against ONE endpoint that
//! answers every notification with a server error.
//!
//! The subscriber is a real endpoint served by another service of this same emulator — a
//! Lambda function URL — so the verification is performed by the subscriber itself, over its
//! own HTTP client, on the bytes it really received: a document announcing an address its fetch
//! cannot reach is refused here exactly as a webhook refuses one, and no token reaches the
//! subscription. The verification is the one written in `signing_certificate_address.rs`,
//! formatted with the host THIS subscriber reaches this service at.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::lambda_subscription_dead_letter::given_queue;
use crate::lambda_subscription_delivery::{
    emulator_served_at, given_function_running, publish, sns, subscribe, Emulator,
};
use crate::signing_certificate_address::{reported, SIGNATURE_VERIFIER};
use crate::sqs_subscription_delivery::element;
use crate::topics_subscriptions_publish::xml_unescape;

/// The subscription protocol under test: the endpoint is a URL, POSTed to over HTTPS.
const HTTPS_PROTOCOL: &str = "https";

/// How long a wait lasts before concluding that NO FURTHER report is coming: the span a case
/// that asserts an attempt was NOT made waits out after the whole schedule it is about has
/// already run. Kept well above the delays those schedules state so the absence is the
/// emulator's answer rather than the host's speed.
const QUIET_BUDGET: Duration = Duration::from_secs(3);

/// How often such a wait looks again.
const LOOK_INTERVAL: Duration = Duration::from_millis(25);

/// The handler of the verifying subscriber: it reports every request it was POSTed on the
/// capture queue whose url is formatted into it — the path it addressed, the reason the
/// verification refused it (empty for one it admitted) and the document itself — and then
/// answers as the request's own path asks: a confirmation is always taken, a notification to a
/// `/fail` path is refused with a server error, and every other notification is taken. A
/// request the verification refused is answered 403 and nothing else, which is what a webhook
/// that verifies its deliveries does.
const REPORTING_HANDLER: &str = r#"

def lambda_handler(event, context):
    path = event.get("rawPath") or "/"
    headers = event.get("headers") or {}
    body = event.get("body") or ""
    if event.get("isBase64Encoded"):
        body = base64.b64decode(body).decode("utf-8")
    try:
        document = json.loads(body)
    except ValueError:
        document = {}
    refused = refusal(document) if document else "the request carries no document"
    boto3.client("sqs").send_message(
        QueueUrl="{queue_url}",
        MessageBody=json.dumps({"path": path, "refused": refused, "document": document}),
    )
    if refused:
        return {"statusCode": 403, "body": "refused"}
    if headers.get("x-amz-sns-message-type") == "SubscriptionConfirmation":
        return {"statusCode": 200, "body": "confirmed"}
    if path.startswith("/fail"):
        return {"statusCode": 500, "body": "the subscriber could not take this notification"}
    return {"statusCode": 200, "body": "taken"}
"#;

/// Stand the verifying subscriber up on `emulator`: a function whose handler performs the
/// documented verification against `announced_host` — the host this subscriber reaches this
/// service at — and reports on the capture queue it is given. The capture queue's url and the
/// function URL the subscriber is addressed at.
async fn given_verifying_subscriber(
    emulator: &Emulator,
    name: &str,
    announced_host: &str,
) -> (String, String) {
    let (capture_url, _capture_arn) = given_queue(emulator, &format!("{name}-capture")).await;
    given_function_running(
        emulator,
        name,
        &format!("{SIGNATURE_VERIFIER}{REPORTING_HANDLER}")
            .replace("{queue_url}", &capture_url)
            .replace("{announced_host}", announced_host),
    )
    .await;
    let sink = crate::https_subscription_delivery::given_function_url(emulator, name).await;
    (capture_url, sink)
}

/// Write one subscription attribute, through the call a client configures it with.
async fn set_attribute(emulator: &Emulator, subscription: &str, name: &str, value: &str) {
    sns(
        emulator,
        "SetSubscriptionAttributes",
        &[
            ("SubscriptionArn", subscription),
            ("AttributeName", name),
            ("AttributeValue", value),
        ],
    )
    .await;
}

/// The `numRetries` the `healthyRetryPolicy` of `subscription`'s EFFECTIVE delivery policy
/// states, which is the budget its deliveries really run under
/// (`GetSubscriptionAttributesResponse$Attributes`).
async fn effective_retries(emulator: &Emulator, case: &str, subscription: &str) -> Option<u64> {
    let reported = sns(
        emulator,
        "GetSubscriptionAttributes",
        &[("SubscriptionArn", subscription)],
    )
    .await;
    let entry = reported
        .split("<entry>")
        .find(|entry| entry.contains("<key>EffectiveDeliveryPolicy</key>"))
        .unwrap_or_else(|| {
            panic!("case {case:?}: no EffectiveDeliveryPolicy entry in {reported}")
        });
    let document = xml_unescape(&element(entry, "value"));
    let policy: Value = serde_json::from_str(&document).unwrap_or_else(|error| {
        panic!(
            "case {case:?}: EffectiveDeliveryPolicy must be a JSON document, got {error} for \
             {document:?}"
        )
    });
    policy["healthyRetryPolicy"]["numRetries"].as_u64()
}

/// A `healthyRetryPolicy` allowing `retries` retries, each a second apart: the policy a client
/// writes to bound how often a failing endpoint is POSTed to.
fn retry_policy(retries: u32) -> String {
    json!({
        "healthyRetryPolicy": {
            "numRetries": retries,
            "minDelayTarget": 1,
            "maxDelayTarget": 1,
            "numNoDelayRetries": 0,
            "numMinDelayRetries": 0,
            "numMaxDelayRetries": 0,
            "backoffFunction": "linear",
        },
    })
    .to_string()
}

/// The ONE report a case expects, with the whole batch named when there is not exactly one.
fn only_report(case: &str, collected: &[Value]) -> Value {
    assert_eq!(
        collected.len(),
        1,
        "case {case:?}: expected exactly one report from the subscriber, got {collected:?}"
    );
    collected[0].clone()
}

/// The authority a URL member addresses: what follows its `https://` up to the path, which is
/// the `host[:port]` a client would connect to.
fn authority_of(case: &str, member: &str, url: &str) -> String {
    let rest = url
        .strip_prefix("https://")
        .unwrap_or_else(|| panic!("case {case:?}: {member} must be an https URL, got {url:?}"));
    rest.split(['/', '?', '#'])
        .next()
        .unwrap_or_default()
        .to_string()
}

/// One row of the addressing rule: the base this emulator is published at, the authority its
/// LINKS then name — the address a client dials, port included — and the host its signing
/// CERTIFICATE is announced on, that same host on the default `https` port.
struct ServedRow {
    case: &'static str,
    served_at: &'static str,
    announced: &'static str,
    announced_host: &'static str,
}

/// The rows differ along the FORM of the address this process is served at — a loopback
/// literal and the loopback name, each on a port of its own — which is what both announced
/// addresses follow: the links carry that port, because the endpoint's owner dials them with
/// an ordinary client, and the certificate carries the host alone, because the subscriber's
/// own fetch is resolved inside this process by the host it names and the documented
/// verification reads that address on the default `https` port.
fn served_rows() -> Vec<ServedRow> {
    vec![
        ServedRow {
            case: "a loopback address on the default data port",
            served_at: "https://127.0.0.1:9297",
            announced: "127.0.0.1:9297",
            announced_host: "127.0.0.1",
        },
        ServedRow {
            case: "the loopback name on an OS-assigned port",
            served_at: "https://localhost:43677",
            announced: "localhost:43677",
            announced_host: "localhost",
        },
    ]
}

/// RULE: a document POSTed to an `https` endpoint this emulator serves names this process's
/// own host in every URL member it carries — its `SubscribeURL` on the `host:port` a client
/// dials, its `SigningCertURL` on that host's default `https` port, which is where that
/// subscriber's own fetch reaches it — so a subscriber that performs the documented
/// verification before trusting a delivery ADMITS the confirmation request and the
/// notification that follows it, and the `Token` of the admitted confirmation confirms the
/// subscription.
#[tokio::test]
async fn a_verifying_subscriber_admits_what_a_served_emulator_posts_it() {
    for (index, row) in served_rows().iter().enumerate() {
        let case = row.case;
        let emulator = emulator_served_at(row.served_at);
        let (capture_url, sink) = given_verifying_subscriber(
            &emulator,
            &format!("verified-{index}"),
            row.announced_host,
        )
        .await;
        let topic = element(
            &sns(
                &emulator,
                "CreateTopic",
                &[("Name", &format!("verified-delivery-{index}"))],
            )
            .await,
            "TopicArn",
        );
        let subscription =
            subscribe(&emulator, &topic, HTTPS_PROTOCOL, &format!("{sink}/take/one")).await;

        // The confirmation request, which `Subscribe` itself POSTs: admitted, because its
        // SigningCertURL names an address this subscriber could fetch the certificate at.
        let report = only_report(case, &reported(&emulator, &capture_url, 1).await);
        assert_eq!(
            (
                report["refused"].as_str(),
                report["document"]["Type"].as_str(),
            ),
            (Some(""), Some("SubscriptionConfirmation")),
            "case {case:?}: the verifying subscriber must admit the confirmation it was \
             POSTed, got {report}"
        );
        let document = report["document"].clone();
        let certificate_url = document["SigningCertURL"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no SigningCertURL in {document}"))
            .to_string();
        let subscribe_url = document["SubscribeURL"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no SubscribeURL in {document}"))
            .to_string();
        for (member, url, expected) in [
            ("SigningCertURL", &certificate_url, row.announced_host),
            ("SubscribeURL", &subscribe_url, row.announced),
        ] {
            assert_eq!(
                authority_of(case, member, url),
                expected,
                "case {case:?}: {member} must be announced on {expected:?}, got {url:?}"
            );
        }
        assert!(
            certificate_url.ends_with(".pem"),
            "case {case:?}: SigningCertURL must name the certificate file, got \
             {certificate_url:?}"
        );

        // Only a subscriber that ADMITTED the POST holds the token, so this is the documented
        // confirmation path reached through the verification above.
        let token = document["Token"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no Token in {document}"))
            .to_string();
        let confirmed = sns(
            &emulator,
            "ConfirmSubscription",
            &[("TopicArn", &topic), ("Token", &token)],
        )
        .await;
        assert_eq!(
            element(&confirmed, "SubscriptionArn"),
            subscription,
            "case {case:?}: the admitted confirmation's token must confirm {subscription:?}, \
             got {confirmed}"
        );

        // And the notification of a publish is admitted the same way, over its own canonical
        // string and the same announced certificate.
        let message = format!("a body for a verifying subscriber of {}", row.announced);
        let message_id = publish(&emulator, &topic, &[("Message", &message)]).await;
        let report = only_report(case, &reported(&emulator, &capture_url, 1).await);
        assert_eq!(
            (
                report["refused"].as_str(),
                report["document"]["Type"].as_str(),
                report["document"]["MessageId"].as_str(),
                report["document"]["Message"].as_str(),
            ),
            (
                Some(""),
                Some("Notification"),
                Some(message_id.as_str()),
                Some(message.as_str()),
            ),
            "case {case:?}: the verifying subscriber must admit the notification of \
             {message_id:?}, got {report}"
        );
        assert_eq!(
            authority_of(
                case,
                "the notification's SigningCertURL",
                report["document"]["SigningCertURL"].as_str().unwrap_or_default(),
            ),
            row.announced_host,
            "case {case:?}: every document POSTed to that subscriber announces the certificate \
             at the same address, got {report}"
        );
    }
}

/// One row of the retry rule: the path the subscription's endpoint is addressed at, the
/// `numRetries` its delivery policy allows, and how many POSTs one notification then costs.
struct BudgetRow {
    case: &'static str,
    path: &'static str,
    retries: u32,
    posts: usize,
}

/// The rows differ along the retry budget the subscription was written: none at all, and one.
/// Both are spent against the SAME endpoint, which answers every notification with a server
/// error, so what separates them is the policy and nothing about the receiver.
fn budget_rows() -> Vec<BudgetRow> {
    vec![
        BudgetRow {
            case: "a subscription written no retry at all",
            path: "/fail/zero",
            retries: 0,
            posts: 1,
        },
        BudgetRow {
            case: "a subscription written one retry",
            path: "/fail/one",
            retries: 1,
            posts: 2,
        },
    ]
}

/// RULE: the attempts ONE notification costs are one plus the `numRetries` of the
/// `healthyRetryPolicy` in force on that subscription — the policy `EffectiveDeliveryPolicy`
/// reports — and the notification its endpoint never took is then held in the queue the
/// subscription's `RedrivePolicy` names, once per publish.
///
/// Both subscriptions are on ONE topic and one endpoint, so a single publish spends both
/// budgets against the same receiver, and each POST is counted on the report the SUBSCRIBER
/// wrote for it: a count no row can pass without the POSTs really being made. The handshake
/// that got there is the verified one — the endpoint admitted each confirmation — which is the
/// only path a subscription to a URL has to `ConfirmSubscription`.
#[tokio::test]
async fn the_retry_budget_of_a_verified_subscription_is_the_policys_own() {
    let case = "a verified https subscription's retry budget";
    let announced_host = "127.0.0.1";
    let emulator = emulator_served_at("https://127.0.0.1:9297");
    let (capture_url, sink) =
        given_verifying_subscriber(&emulator, "budget", announced_host).await;
    let (dead_letter_url, dead_letter_arn) = given_queue(&emulator, "budget-dlq").await;
    let topic = element(
        &sns(&emulator, "CreateTopic", &[("Name", "budget-delivery")]).await,
        "TopicArn",
    );

    let rows = budget_rows();
    for row in &rows {
        let case = row.case;
        let subscription =
            subscribe(&emulator, &topic, HTTPS_PROTOCOL, &format!("{sink}{}", row.path)).await;
        let report = only_report(case, &reported(&emulator, &capture_url, 1).await);
        assert_eq!(
            (
                report["refused"].as_str(),
                report["path"].as_str(),
                report["document"]["Type"].as_str(),
            ),
            (Some(""), Some(row.path), Some("SubscriptionConfirmation")),
            "case {case:?}: the subscriber must admit the confirmation of its own path, got \
             {report}"
        );
        let token = report["document"]["Token"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no Token in {report}"))
            .to_string();
        sns(
            &emulator,
            "ConfirmSubscription",
            &[("TopicArn", &topic), ("Token", &token)],
        )
        .await;
        set_attribute(
            &emulator,
            &subscription,
            "DeliveryPolicy",
            &retry_policy(row.retries),
        )
        .await;
        set_attribute(
            &emulator,
            &subscription,
            "RedrivePolicy",
            &json!({"deadLetterTargetArn": &dead_letter_arn}).to_string(),
        )
        .await;

        // The policy in force on the subscription is what the attempts are counted against, so
        // the budget the case is about is the one this read reports.
        let effective = effective_retries(&emulator, case, &subscription).await;
        assert_eq!(
            effective,
            Some(u64::from(row.retries)),
            "case {case:?}: EffectiveDeliveryPolicy must report the budget written, got \
             {effective:?}"
        );
    }

    // ONE publish, owed to both subscriptions: each endpoint answers every notification with a
    // server error, so each delivery runs its own budget out and is then held in the
    // dead-letter queue both subscriptions name.
    let message = "a body no subscriber takes";
    let message_id = publish(&emulator, &topic, &[("Message", message)]).await;
    let expected: usize = rows.iter().map(|row| row.posts).sum();
    let mut collected = reported(&emulator, &capture_url, expected).await;
    // The whole schedule has run by now — the larger budget's retry waits a second and has
    // been made — so anything further would be an attempt beyond what the policies allow.
    let quiet = Instant::now() + QUIET_BUDGET;
    while Instant::now() < quiet {
        tokio::time::sleep(LOOK_INTERVAL).await;
        collected.extend(reported(&emulator, &capture_url, 0).await);
    }
    for row in &rows {
        let case = row.case;
        let posted: Vec<&Value> = collected
            .iter()
            .filter(|report| {
                report["path"].as_str() == Some(row.path)
                    && report["document"]["MessageId"].as_str() == Some(message_id.as_str())
            })
            .collect();
        assert_eq!(
            posted.len(),
            row.posts,
            "case {case:?}: expected {} POST(s) of one publish at {:?}, got {posted:?}",
            row.posts,
            row.path
        );
        for report in posted {
            assert_eq!(
                report["refused"].as_str(),
                Some(""),
                "case {case:?}: every attempt is admitted by the verification, got {report}"
            );
        }
    }

    // One dead letter per subscription, each carrying the notification that was never taken.
    let held = crate::lambda_subscription_dead_letter::held(&emulator, &dead_letter_url, rows.len())
        .await;
    assert_eq!(
        held.len(),
        rows.len(),
        "case {case:?}: expected one dead letter per undeliverable subscription, got {held:?}"
    );
    for body in &held {
        let parked: Value = serde_json::from_str(body).unwrap_or_else(|error| {
            panic!("case {case:?}: a dead letter holds the notification, got {error} for {body:?}")
        });
        assert_eq!(
            (
                parked["Type"].as_str(),
                parked["MessageId"].as_str(),
                parked["Message"].as_str(),
            ),
            (
                Some("Notification"),
                Some(message_id.as_str()),
                Some(message),
            ),
            "case {case:?}: the dead letter holds the notification of {message_id:?}, got \
             {parked}"
        );
    }
}
