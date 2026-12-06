// SPDX-License-Identifier: CC0-1.0

//! The SELF-SERVICE unsubscribe link of an `https` subscriber that VERIFIES what it is POSTed,
//! driven on the emulator a client STARTS: the built binary, on its own port, with request
//! authentication on, reached over TLS with SigV4-signed calls — and the link itself followed
//! with no credential at all, which is the only thing its recipient holds.
//!
//! Each subscription is confirmed the way its row reaches `ConfirmSubscription`: through the
//! call, which is where `AuthenticateOnUnsubscribe` can travel, and by FOLLOWING the
//! `SubscribeURL` the request carries with a signature on it — the same call, made by a client
//! that signs what it sends, which is a link visit too.
//!
//! RULES asserted here, over ONE endpoint subscribed to TWO topics:
//!
//! * "Disallows unauthenticated unsubscribes of the subscription. If the value of this parameter
//!   is true and the request has an Amazon Web Services signature, then only the topic owner and
//!   the subscription owner can unsubscribe the endpoint"
//!   (`ConfirmSubscriptionInput$AuthenticateOnUnsubscribe`) — so the flag the confirmation
//!   carried is a standing property of the subscription, reported as its
//!   `ConfirmationWasAuthenticated` attribute, and a credential-less visit to the
//!   `UnsubscribeURL` of a subscription that carries it is refused `AuthorizationError` (HTTP
//!   403) and deletes nothing, while the unflagged twin's visit performs the `Unsubscribe` the
//!   link writes — and the flagged subscription's OWN link, visited with a signature on it,
//!   performs it too, which is the half of that sentence an unsigned visit cannot reach.
//! * "If the Unsubscribe call does not require authentication and the requester is not the
//!   subscription owner, a final cancellation message is delivered to the endpoint, so that the
//!   endpoint owner can easily resubscribe to the topic if the Unsubscribe request was
//!   unintended" (`Unsubscribe`) — so the twin's endpoint is POSTed exactly one
//!   `UnsubscribeConfirmation`, naming that message, topic and subscription in its
//!   `x-amz-sns-*` headers, and the `Token` it carries restores the subscription through
//!   `ConfirmSubscription` ("if the token is valid, the action creates a new subscription").
//!
//! The rows the suite spans are the two subscriptions, differing along the ONE thing the rule
//! generalises over: whether the confirmation asked that unsubscribes be authenticated. Both
//! share one endpoint and one subscriber, so what separates them is the flag and nothing about
//! the receiver.
//!
//! The subscriber ADMITS a document only after performing the verification AWS documents — it is
//! the handler of `sns_verifying_https_subscriber_on_a_started_emulator.rs`, with a report that
//! also carries the request's path and headers — so every POST this suite counts is one a real
//! webhook would have accepted, the final cancellation included.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::cfn_deployed_pipeline_on_a_started_emulator::{deployed, output, Started};
use crate::query_wire::{element, elements, opt_element};
// The subscriber, and the harness that stands it up and reads it back, are the verifying
// suite's: this one drives the SAME subscriber through the self-service unsubscribe link, so a
// second copy of either would be two readings of one receiver.
use crate::sns_verifying_https_subscriber_on_a_started_emulator::{
    lambda, reached_host, reported, sns, sqs, VERIFYING_SUBSCRIBER,
};

/// The stack the execution role and the verifying function are deployed by.
const STACK: &str = "started-emulator-anonymous-unsubscribe";

/// How long work the clock owes is waited for (the stack settling, the function reaching
/// `Active`, a POST reaching the endpoint and its report reaching the queue, a deletion showing
/// in a listing), and how often this suite looks meanwhile. Every wait is on a CONDITION and
/// leaves as soon as it holds.
const SETTLE_DEADLINE: Duration = Duration::from_secs(180);
const LOOK_INTERVAL: Duration = Duration::from_millis(200);

/// The sentence Amazon SNS refuses an unauthenticated unsubscribe of a subscription that
/// requires authentication for deletion with: wholly fixed text, with no variable part.
const UNAUTHENTICATED_REFUSAL: &str = "This subscription may only be deleted by an authorized user.";

/// The `Type` of the final cancellation a subscription's endpoint is POSTed.
const UNSUBSCRIBE_CONFIRMATION: &str = "UnsubscribeConfirmation";

/// What a topic's listing reports in place of the ARN of a subscription a credential-less visit
/// ended: it is still held for the token that cancellation carries, so it is still reported.
const DELETED_LISTED: &str = "Deleted";

/// The opening of the document a performed `Unsubscribe` answers: this API's own response
/// element, in the namespace its wire protocol declares.
const UNSUBSCRIBE_RESPONSE: &str =
    "<UnsubscribeResponse xmlns=\"http://sns.amazonaws.com/doc/2010-03-31/\">";

/// The report the verifying subscriber writes for every request it was POSTed: the path it
/// addressed, the request's headers, the reason the verification refused it (empty for one it
/// admitted) and the document itself.
///
/// It REPLACES the entry point of [`VERIFYING_SUBSCRIBER`] — a later `def` of the same name is
/// the one the runtime calls — so the verification itself is that module's and only what is
/// reported about an admitted request is this suite's.
const REPORTING_HANDLER: &str = r#"

def handler(event, context):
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
        QueueUrl=os.environ["QUEUE_URL"],
        MessageBody=json.dumps({
            "path": path,
            "headers": headers,
            "refused": refused,
            "document": document,
        }),
    )
    if refused:
        return {"statusCode": 403, "body": "refused"}
    return {"statusCode": 200, "body": "admitted"}
"#;

/// The stack this suite deploys: the execution role the handler's own write is judged against,
/// and the verifying, reporting function running as it.
fn wiring(queue_url: &str, cert_host: &str) -> Value {
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": {
            "VerifierRole": {
                "Type": "AWS::IAM::Role",
                "Properties": {
                    "AssumeRolePolicyDocument": {
                        "Version": "2012-10-17",
                        "Statement": [{
                            "Effect": "Allow",
                            "Principal": { "Service": "lambda.amazonaws.com" },
                            "Action": "sts:AssumeRole",
                        }],
                    },
                    "Policies": [{
                        "PolicyName": "report-what-it-admitted",
                        "PolicyDocument": {
                            "Version": "2012-10-17",
                            "Statement": [{
                                "Effect": "Allow",
                                "Action": ["sqs:SendMessage"],
                                "Resource": "*",
                            }],
                        },
                    }],
                },
            },
            "Verifier": {
                "Type": "AWS::Lambda::Function",
                "Properties": {
                    "Runtime": "python3.12",
                    "Handler": "index.handler",
                    "Role": { "Fn::GetAtt": ["VerifierRole", "Arn"] },
                    "Timeout": 60,
                    "Environment": {
                        "Variables": { "QUEUE_URL": queue_url, "CERT_HOST": cert_host },
                    },
                    "Code": { "ZipFile": format!("{VERIFYING_SUBSCRIBER}{REPORTING_HANDLER}") },
                },
            },
        },
        "Outputs": { "FunctionName": { "Value": { "Ref": "Verifier" } } },
    })
}

/// Stand the subscriber up: the capture queue's url beside the function URL a subscription
/// addresses.
fn given_verifier(emulator: &Started, case: &str) -> (String, String) {
    let created = sqs(
        emulator,
        "CreateQueue",
        &json!({"QueueName": format!("{STACK}-capture")}),
    );
    let capture_url = created["QueueUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("the capture queue reports no url, got {created}"))
        .to_string();

    let outputs = deployed(
        emulator,
        case,
        STACK,
        &wiring(&capture_url, &reached_host(emulator)).to_string(),
    );
    let function = output(&outputs, case, "FunctionName");

    // An invocation needs the function Active, which is a span the service owes.
    let giving_up_at = Instant::now() + SETTLE_DEADLINE;
    loop {
        let (_, configuration) = lambda(
            emulator,
            "GET",
            &format!("/2015-03-31/functions/{function}/configuration"),
            None,
        );
        if configuration["State"].as_str() == Some("Active") {
            break;
        }
        assert!(
            Instant::now() < giving_up_at,
            "the function {function} never reached Active, last read {configuration}; the \
             log:\n{}",
            emulator.log()
        );
        std::thread::sleep(LOOK_INTERVAL);
    }

    let (status, url) = lambda(
        emulator,
        "POST",
        &format!("/2021-10-31/functions/{function}/url"),
        Some(&json!({"AuthType": "NONE"})),
    );
    assert_eq!(
        status, 201,
        "CreateFunctionUrlConfig must answer 201, got {status} with {url}; the log:\n{}",
        emulator.log()
    );
    for (sid, action) in [
        ("public-url", "lambda:InvokeFunctionUrl"),
        ("public-invoke", "lambda:InvokeFunction"),
    ] {
        let (status, granted) = lambda(
            emulator,
            "POST",
            &format!("/2015-03-31/functions/{function}/policy"),
            Some(&json!({
                "StatementId": sid,
                "Action": action,
                "Principal": "*",
                "FunctionUrlAuthType": "NONE",
            })),
        );
        assert_eq!(
            status, 201,
            "AddPermission({action}) must answer 201, got {status} with {granted}; the log:\n{}",
            emulator.log()
        );
    }
    let endpoint = url["FunctionUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("no FunctionUrl in {url}"))
        .trim_end_matches('/')
        .to_string();
    (capture_url, endpoint)
}

/// What the subscriber reported, held across the phases of the run: BOTH subscriptions address
/// ONE endpoint — the recorded shape of this scenario — so every POST is reported on one queue
/// and a phase reads its own by the TOPIC the document names, leaving the rest in hand for a
/// later phase rather than dropping it.
struct Capture<'a> {
    emulator: &'a Started,
    url: String,
    held: Vec<Value>,
}

impl Capture<'_> {
    /// The ONE report of a document of `topic` carrying `message_type`, waited for and then
    /// required to be alone: a second POST of the same kind for the same topic is a delivery
    /// the rule does not allow, so a row fails on it rather than reading the first.
    fn only(&mut self, case: &str, topic: &str, message_type: &str) -> Value {
        let giving_up_at = Instant::now() + SETTLE_DEADLINE;
        loop {
            self.held.extend(reported(self.emulator, &self.url, 1));
            let mine: Vec<usize> = self
                .held
                .iter()
                .enumerate()
                .filter(|(_, report)| {
                    report["document"]["TopicArn"].as_str() == Some(topic)
                        && report["document"]["Type"].as_str() == Some(message_type)
                })
                .map(|(index, _)| index)
                .collect();
            if let [index] = mine.as_slice() {
                return self.held.remove(*index);
            }
            assert!(
                Instant::now() < giving_up_at,
                "case {case:?}: expected exactly one {message_type} for {topic}, got {:?}; the \
                 log:\n{}",
                self.held,
                self.emulator.log()
            );
            std::thread::sleep(LOOK_INTERVAL);
        }
    }
}

/// The subscriptions `topic` lists, as `ListSubscriptionsByTopic` reports them.
fn listed(emulator: &Started, topic: &str) -> Vec<String> {
    elements(
        &sns(emulator, "ListSubscriptionsByTopic", &[("TopicArn", topic)]),
        "SubscriptionArn",
    )
}

/// Look again until `topic` lists exactly `expected`, or the deadline passes with it listing
/// something else — which is how a case that expected a deletion fails with what it saw.
fn until_listed(emulator: &Started, case: &str, topic: &str, expected: &[&str]) {
    let giving_up_at = Instant::now() + SETTLE_DEADLINE;
    loop {
        let found = listed(emulator, topic);
        if found == expected {
            return;
        }
        assert!(
            Instant::now() < giving_up_at,
            "case {case:?}: expected {topic} to list {expected:?}, got {found:?}; the log:\n{}",
            emulator.log()
        );
        std::thread::sleep(LOOK_INTERVAL);
    }
}

/// One subscription attribute, as `GetSubscriptionAttributes` reports it.
fn attribute(emulator: &Started, subscription: &str, name: &str) -> String {
    let reported = sns(
        emulator,
        "GetSubscriptionAttributes",
        &[("SubscriptionArn", subscription)],
    );
    let entry = reported
        .split("<entry>")
        .find(|entry| entry.contains(&format!("<key>{name}</key>")))
        .unwrap_or_else(|| panic!("no {name} entry in {reported}"));
    element(entry, "value")
}

/// One row of the rule: a subscription of its own topic, differing only in whether its
/// confirmation asked that unsubscribes be authenticated.
struct Row {
    case: &'static str,
    /// The topic this row's subscription is to.
    name: &'static str,
    /// Whether the confirmation carried `AuthenticateOnUnsubscribe=true`.
    authenticated_unsubscribes: bool,
    /// What `ConfirmationWasAuthenticated` then reports for it.
    reported_flag: &'static str,
    /// The status a credential-less visit to its `UnsubscribeURL` is answered with.
    visit_status: u16,
}

const ROWS: &[Row] = &[
    Row {
        case: "a subscription whose confirmation asked for authenticated unsubscribes",
        name: "protected",
        authenticated_unsubscribes: true,
        reported_flag: "true",
        visit_status: 403,
    },
    Row {
        case: "its unflagged twin",
        name: "unprotected",
        authenticated_unsubscribes: false,
        reported_flag: "false",
        visit_status: 200,
    },
];

/// The path on the endpoint BOTH subscriptions address: one URL, subscribed to two topics,
/// which is the recorded shape of this scenario — so what tells one subscription's POSTs from
/// the other's is the topic the document names and nothing about the address.
const ENDPOINT_PATH: &str = "/take/either";

/// The visit a recipient of a delivered link makes: a `GET` of that address, dialled at the
/// authority the link names — carrying no credential at all, which is what the endpoint's owner
/// holds, or SIGNED, which is what a client that signs what it sends makes of the same call.
fn visited(emulator: &Started, url: &str, signed: Signed) -> (u16, String) {
    let rest = url.split_once("://").map_or(url, |(_scheme, rest)| rest);
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    let path = format!("/{path}");
    match signed {
        Signed::Yes => emulator
            .call_at(authority, "sns", "GET", &path, &[], Vec::new())
            .unwrap_or_else(|error| panic!("the visit of {url:?} reached nothing: {error}")),
        Signed::No => emulator.unsigned(authority, "GET", &path, &[], Vec::new()),
    }
}

/// Whether a visit carries a signature.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Signed {
    Yes,
    No,
}

/// RULE: the flag a confirmation carried is what decides the self-service unsubscribe link —
/// the flagged subscription's credential-less visit is refused `AuthorizationError` and deletes
/// nothing, its unflagged twin's performs the unsubscribe and draws exactly one
/// `UnsubscribeConfirmation` POST whose token restores the subscription.
#[test]
fn only_the_unflagged_twin_is_unsubscribed_by_a_credential_less_visit() {
    let case = "the anonymous unsubscribe link of a verifying https subscriber";
    let emulator = Started::start();
    let (capture_url, endpoint) = given_verifier(&emulator, case);
    let mut capture = Capture {
        emulator: &emulator,
        url: capture_url,
        held: Vec::new(),
    };

    // One endpoint, one subscription per topic: the rows are confirmed differently and are
    // otherwise the same subscription of the same subscriber.
    let mut topics: Vec<String> = Vec::new();
    let mut subscriptions: Vec<String> = Vec::new();
    for row in ROWS {
        let case = row.case;
        let topic = opt_element(
            &sns(
                &emulator,
                "CreateTopic",
                &[("Name", &format!("{STACK}-{}", row.name))],
            ),
            "TopicArn",
        )
        .unwrap_or_default();
        assert!(
            !topic.is_empty(),
            "case {case:?}: CreateTopic must answer the topic's ARN"
        );
        let subscription = opt_element(
            &sns(
                &emulator,
                "Subscribe",
                &[
                    ("TopicArn", &topic),
                    ("Protocol", "https"),
                    ("Endpoint", &format!("{endpoint}{ENDPOINT_PATH}")),
                    ("ReturnSubscriptionArn", "true"),
                ],
            ),
            "SubscriptionArn",
        )
        .unwrap_or_default();

        // The confirmation request, as the subscriber judged it: its token travels in that POST
        // and nowhere else, so this is the only path to `ConfirmSubscription`.
        let report = capture.only(case, &topic, "SubscriptionConfirmation");
        let token = report["document"]["Token"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        assert_eq!(
            report["refused"].as_str(),
            Some(""),
            "case {case:?}: the subscriber must admit the confirmation it was POSTed, got \
             {report}; the log:\n{}",
            emulator.log()
        );
        let mut confirming = vec![("TopicArn", topic.as_str()), ("Token", token.as_str())];
        let confirmed = match row.authenticated_unsubscribes {
            // The flag travels in the CALL, which is the only place it can: the `SubscribeURL`
            // a confirmation request carries writes the action, the topic and the token and
            // nothing else.
            true => {
                confirming.push(("AuthenticateOnUnsubscribe", "true"));
                sns(&emulator, "ConfirmSubscription", &confirming)
            }
            // The twin is confirmed by FOLLOWING the link the request told its owner to visit
            // ("to confirm the subscription, visit the SubscribeURL included in this message"),
            // with a signature on it — the same call, made by a client that signs what it
            // sends.
            false => {
                let link = report["document"]["SubscribeURL"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string();
                assert!(
                    link.contains(&format!("Action=ConfirmSubscription&TopicArn={topic}")),
                    "case {case:?}: the request's link must write this topic's own \
                     confirmation, got {link:?}"
                );
                let (status, answered) = visited(&emulator, &link, Signed::Yes);
                assert_eq!(
                    status, 200,
                    "case {case:?}: following {link:?} must perform the confirmation it \
                     writes, got {status} / {answered}; the log:\n{}",
                    emulator.log()
                );
                answered
            }
        };
        assert_eq!(
            opt_element(&confirmed, "SubscriptionArn").as_deref(),
            Some(subscription.as_str()),
            "case {case:?}: the admitted token must confirm the subscription it names, got \
             {confirmed}"
        );
        assert_eq!(
            attribute(&emulator, &subscription, "ConfirmationWasAuthenticated"),
            row.reported_flag,
            "case {case:?}: the flag the confirmation carried is the subscription's own standing"
        );
        topics.push(topic);
        subscriptions.push(subscription);
    }

    // Each confirmed subscription is POSTed the notification of its own topic, which is where
    // its unsubscribe link travels.
    let mut links: Vec<String> = Vec::new();
    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let message = format!("a body for the {} subscription", row.name);
        let published = sns(
            &emulator,
            "Publish",
            &[("TopicArn", &topics[index]), ("Message", &message)],
        );
        let message_id = opt_element(&published, "MessageId").unwrap_or_default();
        let report = capture.only(case, &topics[index], "Notification");
        assert_eq!(
            (
                report["refused"].as_str(),
                report["document"]["MessageId"].as_str(),
            ),
            (Some(""), Some(message_id.as_str())),
            "case {case:?}: the subscriber must admit the notification of {message_id:?}, got \
             {report}; the log:\n{}",
            emulator.log()
        );
        let link = report["document"]["UnsubscribeURL"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        assert!(
            link.contains(&format!(
                "Action=Unsubscribe&SubscriptionArn={}",
                subscriptions[index]
            )),
            "case {case:?}: the notification's link must write this subscription's own \
             unsubscribe, got {link:?}"
        );
        links.push(link);
    }

    // The visits themselves: the flag is the only thing that differs, so it is the only thing
    // that can decide them.
    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let (status, answered) = visited(&emulator, &links[index], Signed::No);
        assert_eq!(
            status,
            row.visit_status,
            "case {case:?}: visiting {:?} must be answered {}, got {status} / {answered}; the \
             log:\n{}",
            links[index],
            row.visit_status,
            emulator.log()
        );
        if row.visit_status == 200 {
            assert!(
                answered.contains(UNSUBSCRIBE_RESPONSE),
                "case {case:?}: the performed unsubscribe answers its own document, got {answered}"
            );
            // The subscription the visit ended is still held for the token its cancellation
            // carries, so the topic reports it under that state rather than dropping it.
            until_listed(&emulator, case, &topics[index], &[DELETED_LISTED]);
            continue;
        }
        assert_eq!(
            (
                opt_element(&answered, "Code").as_deref(),
                opt_element(&answered, "Message").as_deref(),
            ),
            (Some("AuthorizationError"), Some(UNAUTHENTICATED_REFUSAL)),
            "case {case:?}: the refusal names the class and states Amazon SNS's own sentence, \
             got {answered}"
        );
        // A refused visit deletes nothing: the subscription is still the topic's.
        until_listed(
            &emulator,
            case,
            &topics[index],
            &[subscriptions[index].as_str()],
        );
    }

    // ONE final cancellation, for the subscription a credential-less visit really ended, naming
    // that message, topic and subscription — and admitted by the verification, which is what a
    // webhook does with it.
    let twin = ROWS
        .iter()
        .position(|row| !row.authenticated_unsubscribes)
        .expect("one row is the unflagged twin");
    let report = capture.only(case, &topics[twin], UNSUBSCRIBE_CONFIRMATION);
    assert_eq!(
        (
            report["refused"].as_str(),
            report["headers"]["x-amz-sns-message-type"].as_str(),
            report["headers"]["x-amz-sns-topic-arn"].as_str(),
            report["headers"]["x-amz-sns-subscription-arn"].as_str(),
            report["headers"]["x-amz-sns-message-id"].as_str(),
        ),
        (
            Some(""),
            Some(UNSUBSCRIBE_CONFIRMATION),
            Some(topics[twin].as_str()),
            Some(subscriptions[twin].as_str()),
            report["document"]["MessageId"].as_str(),
        ),
        "case {case:?}: the ended subscription's endpoint must be POSTed its own final \
         cancellation, got {report}; the log:\n{}",
        emulator.log()
    );

    // And the token it carries is what restores the subscription, which is the whole reason the
    // message exists.
    let token = report["document"]["Token"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let restored = sns(
        &emulator,
        "ConfirmSubscription",
        &[("TopicArn", &topics[twin]), ("Token", &token)],
    );
    assert_eq!(
        opt_element(&restored, "SubscriptionArn").as_deref(),
        Some(subscriptions[twin].as_str()),
        "case {case:?}: the cancellation's token must restore the subscription it ended, got \
         {restored}"
    );
    until_listed(
        &emulator,
        case,
        &topics[twin],
        &[subscriptions[twin].as_str()],
    );

    // Nothing of one subscription's ending reached the other: the flagged subscription, whose
    // visit was refused, is still its topic's — and both rows share one endpoint, so this is the
    // reading that each delivery and each deletion is about ONE subscription.
    for (index, row) in ROWS.iter().enumerate() {
        until_listed(
            &emulator,
            row.case,
            &topics[index],
            &[subscriptions[index].as_str()],
        );
    }

    // And the OWNER's own call ends the flagged subscription the credential-less visit could
    // not — "only the owner of the subscription or the topic's owner can unsubscribe, and an
    // Amazon Web Services signature is required" (`Unsubscribe`), which is the other half of
    // what the flag asks for. It is made by FOLLOWING that subscription's own link with a
    // signature on it, which is the same call: so the flag refuses a visit for the credential
    // it presents and nothing else.
    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let (status, answered) = visited(&emulator, &links[index], Signed::Yes);
        assert_eq!(
            status, 200,
            "case {case:?}: the owner's own signed visit to {:?} must perform the unsubscribe \
             it writes, got {status} / {answered}; the log:\n{}",
            links[index],
            emulator.log()
        );
        assert!(
            answered.contains(UNSUBSCRIBE_RESPONSE),
            "case {case:?}: the performed unsubscribe answers its own document, got {answered}"
        );
        until_listed(&emulator, case, &topics[index], &[]);
    }
}
