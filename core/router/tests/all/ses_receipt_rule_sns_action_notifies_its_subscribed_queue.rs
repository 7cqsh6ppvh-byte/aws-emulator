// SPDX-License-Identifier: CC0-1.0

//! What a client WATCHING a queue sees once a receipt rule's `SNSAction` publishes the mail
//! this account received — through the WHOLE mounted service set, the one
//! `core/router/src/lib.rs` assembles for the binary.
//!
//! The RULE under test: **a rule of the account's ACTIVE receipt rule set carries out its
//! `SNSAction` for a message the rule applies to — "this action publishes a notification to
//! Amazon Simple Notification Service (Amazon SNS). This action includes a complete copy of the
//! email content in the Amazon SNS notifications" — so the topic the action's `TopicArn` names
//! is published to ONCE for that message, with a notification carrying the message's `mail` and
//! `receipt` objects, the recipients the rule applied to, and the message itself encoded as the
//! action's `Encoding` says ("UTF-8 is easier to use, but may not preserve all special
//! characters … Base64 preserves all special characters. The default value is UTF-8"); and
//! because `ApproximateNumberOfMessages` is "the approximate number of messages available for
//! retrieval from the queue"
//! (`smithy_query(query="doc",shape="QueueAttributeName",member="ApproximateNumberOfMessages")`),
//! a queue subscribed to that topic reports one more available message for each notification it
//! is handed, and reports none again once a consumer has taken them.**
//!
//! Three crates have to agree for the rule to hold — Amazon SES holds the account's receipt
//! rule sets and receives the mail, Amazon SNS fans the notification out to the subscribed
//! queue, and Amazon SQS holds the message and reports the depth a consumer polls — so the
//! suite lives here: a crate-local suite only ever sees one side of it.
//!
//! The rows differ along what the rule generalises over: the `Encoding` the action names (none,
//! each of the two the model enumerates), whether the rule scans, how many of the message's
//! recipients the rule applies to (one, two, one of two, none at all), and therefore how many
//! messages the watched queue gains. The one message the recorded scenario of the owning issue
//! produces is the first of those rows.
//!
//! A message is RECEIVED behind its acceptance, so no row waits for a span of time. Each row's
//! active set holds, after the rule under test, a CONTROL rule stating no recipient condition at
//! all, publishing to a topic with a queue of its own: the steps of one message are carried out
//! in order, so a row waits for the CONTROL queue to gain the message — the last thing this
//! message does — and only then reads the watched queue's depth. That is what lets a row tell
//! "not published" from "not published yet".

use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

use crate::cloudwatch_alarm_action_reaches_its_subscribed_queue::{
    authorization, given_topic_with_subscriber, Grant,
};
use crate::query_wire::{element, form_encode};
use crate::ses_delivery_event_advances_the_subscribed_queue::{
    assert_message_members, depth, depth_reaching, published_event, received,
};
use crate::ses_send_events_reach_a_subscribed_queue::{router, REGION};

/// Amazon SES's classic API version, which an `awsQuery` body carries beside its `Action`
/// (`smithy_query(query="service_info")`: version 2010-12-01).
const SES_VERSION: &str = "2010-12-01";

/// The domain identity the account holds, and therefore the domain it both sends from and
/// receives mail for.
const DOMAIN: &str = "inbound-notices.example.com";

/// The mailbox every send below is from, which the domain identity covers.
const SENDER: &str = "postmaster@inbound-notices.example.com";

/// The two addresses the rule under test applies to.
const MATCHED: &str = "inbox@inbound-notices.example.com";
const SECOND_MATCHED: &str = "orders@inbound-notices.example.com";

/// An address of the SAME verified domain the rule under test does not apply to — so a message
/// addressed only to it is received by the account and published by the control rule, and not by
/// the rule under test.
const UNMATCHED: &str = "noreply@inbound-notices.example.com";

/// `ReceiptRule$Name` of the rule under test, and of the control rule that follows it.
const RULE: &str = "to-the-matched-addresses";
const CONTROL_RULE: &str = "every-recipient";

/// The text body every send carries, which the notification's `content` has to hold.
const BODY_TEXT: &str = "inbound probe body";

/// The `Encoding` an `SNSAction` that names none carries: "the default value is UTF-8"
/// (`SNSAction$Encoding`). The other value the model enumerates is `Base64`
/// (`smithy_query(query="shape", shape="SNSActionEncoding")`).
const DEFAULT_ENCODING: &str = "UTF-8";
const BASE64_ENCODING: &str = "Base64";

/// The `notificationType` a notification about a message this account received carries.
const RECEIVED: &str = "Received";

/// The verdict members the notification's `receipt` reports a check's outcome in, each of which
/// a received message has one of.
const VERDICTS: &[&str] = &[
    "spamVerdict",
    "virusVerdict",
    "spfVerdict",
    "dkimVerdict",
    "dmarcVerdict",
];

/// `Received-SPF` (RFC 7208 §9.1) and `Authentication-Results` (RFC 7601 §2), and the two fields
/// Amazon SES reports each scan's verdict in — the fields a rule whose `ScanEnabled` is set has
/// stamped on the message it then publishes, and a rule that does not scan has not. Compared
/// against the content lower-cased, which is how a header name compares.
const SCAN_HEADERS: &[&str] = &[
    "received-spf",
    "authentication-results",
    "x-ses-spam-verdict",
    "x-ses-virus-verdict",
];

/// How long a wait for a condition goes on for, and how often it looks again.
///
/// Many times longer than the in-process work takes, and deliberately so: what a row asserts is
/// the state reached, never how quickly it was reached, so a host running the whole workspace's
/// suites at once makes these waits more patient and never less. A row that reaches the state
/// returns as soon as it sees it, so the span only ever bounds a row that is going to fail.
const DEADLINE: Duration = Duration::from_secs(180);
const POLL: Duration = Duration::from_millis(50);

/// The two refusals the ROUTER itself answers, which no call here may provoke.
const ROUTER_REFUSALS: &[&str] = &["AmbiguousService", "UnknownService"];

/// One form field of an Amazon SES query call.
pub(crate) fn field(name: impl Into<String>, value: impl Into<String>) -> (String, String) {
    (name.into(), value.into())
}

/// One Amazon SES classic (`awsQuery`) call, which must be served with 200, as its XML body.
pub(crate) async fn ses(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    fields: &[(String, String)],
) -> String {
    let mut body = format!("Action={action}&Version={SES_VERSION}");
    for (name, value) in fields {
        body.push('&');
        body.push_str(&form_encode(name));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let host = format!("email.{REGION}.amazonaws.com");
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("https://{host}/"))
        .header("host", &host)
        .header("authorization", authorization("ses", REGION))
        .header("content-type", "application/x-www-form-urlencoded")
        .body(Bytes::from(body))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let text = String::from_utf8_lossy(response.body()).to_string();
    for refusal in ROUTER_REFUSALS {
        assert!(
            !text.contains(refusal),
            "case {case:?}: Amazon SES {action} must be served by exactly one service, got HTTP \
             {status}: {text}"
        );
    }
    assert_eq!(
        status, 200,
        "case {case:?}: Amazon SES {action} must be served, got HTTP {status}: {text}"
    );
    text
}

/// The account's domain identity for `domain`, waited for until the verification the clock owes
/// it is due — which is what makes the account both a sender from that domain and a receiver of
/// mail for it.
pub(crate) async fn given_verified_identity(
    router: &MultiServiceRouter,
    case: &str,
    domain: &str,
) {
    ses(
        router,
        case,
        "VerifyDomainIdentity",
        &[field("Domain", domain)],
    )
    .await;
    let deadline = Instant::now() + DEADLINE;
    loop {
        let read = ses(
            router,
            case,
            "GetIdentityVerificationAttributes",
            &[field("Identities.member.1", domain)],
        )
        .await;
        if element(&read, "VerificationStatus") == "Success" {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the identity for {domain} must reach VerificationStatus Success, last \
             read {read}"
        );
        tokio::time::sleep(POLL).await;
    }
}

/// The one form field list of the `SNSAction` written at `at` of a rule's action list,
/// publishing to `topic` under `encoding` — and naming no `Encoding` at all when the row gives
/// none.
fn sns_action(at: usize, topic: &str, encoding: Option<&str>) -> Vec<(String, String)> {
    let action = format!("Rule.Actions.member.{at}.SNSAction");
    let mut fields = vec![field(format!("{action}.TopicArn"), topic)];
    if let Some(encoding) = encoding {
        fields.push(field(format!("{action}.Encoding"), encoding));
    }
    fields
}

/// The rule set `rule_set` of this account, made ACTIVE, holding two rules in this order:
///
/// 1. the rule under test, applying to [`MATCHED`] and [`SECOND_MATCHED`], scanning when `scan`,
///    and publishing to `watched` under `encoding`;
/// 2. the CONTROL rule, stating no recipient condition at all — so it applies to every recipient
///    of every verified domain — and publishing to `control`.
///
/// The control rule is placed with `After` naming the rule under test, because `CreateReceiptRule`
/// otherwise "insert[s] [the rule] at the beginning of the rule list": the order is what makes
/// the control notification the LAST thing a received message publishes.
async fn given_active_rule_set(
    router: &MultiServiceRouter,
    case: &str,
    rule_set: &str,
    scan: bool,
    encoding: Option<&str>,
    watched: &str,
    control: &str,
) {
    ses(
        router,
        case,
        "CreateReceiptRuleSet",
        &[field("RuleSetName", rule_set)],
    )
    .await;

    let mut under_test = vec![
        field("RuleSetName", rule_set),
        field("Rule.Name", RULE),
        field("Rule.Enabled", "true"),
        field("Rule.ScanEnabled", if scan { "true" } else { "false" }),
        field("Rule.Recipients.member.1", MATCHED),
        field("Rule.Recipients.member.2", SECOND_MATCHED),
    ];
    under_test.extend(sns_action(1, watched, encoding));
    ses(router, case, "CreateReceiptRule", &under_test).await;

    let mut control_rule = vec![
        field("RuleSetName", rule_set),
        field("After", RULE),
        field("Rule.Name", CONTROL_RULE),
        field("Rule.Enabled", "true"),
        field("Rule.ScanEnabled", "false"),
    ];
    control_rule.extend(sns_action(1, control, None));
    ses(router, case, "CreateReceiptRule", &control_rule).await;

    ses(
        router,
        case,
        "SetActiveReceiptRuleSet",
        &[field("RuleSetName", rule_set)],
    )
    .await;

    // The set a received message is evaluated against, read back from the service itself: a row
    // asserting on a notification proves nothing about a rule the account does not hold, nor
    // about one it holds in another order.
    let active = ses(router, case, "DescribeActiveReceiptRuleSet", &[]).await;
    let held = crate::query_wire::elements(&active, "Name");
    let order: Vec<&String> = held
        .iter()
        .filter(|name| *name == RULE || *name == CONTROL_RULE)
        .collect();
    assert_eq!(
        order,
        vec![&RULE.to_string(), &CONTROL_RULE.to_string()],
        "case {case:?}: the active rule set must hold {RULE} and then {CONTROL_RULE}, got {held:?}"
    );
}

/// One classic `SendEmail` addressed to `to`, answering the `MessageId` it was accepted under.
async fn send(router: &MultiServiceRouter, case: &str, to: &[&str], subject: &str) -> String {
    let mut fields = vec![
        field("Source", SENDER),
        field("Message.Subject.Data", subject),
        field("Message.Body.Text.Data", BODY_TEXT),
    ];
    for (at, address) in to.iter().enumerate() {
        fields.push(field(
            format!("Destination.ToAddresses.member.{}", at + 1),
            *address,
        ));
    }
    let answered = ses(router, case, "SendEmail", &fields).await;
    let message_id = element(&answered, "MessageId");
    assert!(
        !message_id.is_empty(),
        "case {case:?}: an accepted send must answer a MessageId, got {answered}"
    );
    message_id
}

/// The message as the notification's `content` carries it under `encoding`.
fn carried_message(case: &str, content: &str, encoding: &str) -> String {
    if encoding == BASE64_ENCODING {
        let decoded = aws_smithy_types::base64::decode(content).unwrap_or_else(|error| {
            panic!("case {case:?}: a Base64 content must be the base64 of the message ({error}): {content}")
        });
        return String::from_utf8_lossy(&decoded).into_owned();
    }
    content.to_string()
}

/// One row: the action's `Encoding`, whether the rule scans, the addresses the send names, and
/// the recipients of them the rule under test applies to.
struct Row {
    /// What this row is called in every assertion it makes.
    case: &'static str,
    /// The name this row's topics, queues and rule set are made under — one set each, so a row
    /// watches its own queue and no other row's.
    name: &'static str,
    /// `SNSAction$Encoding` of the rule under test, and `None` for a row whose action names none.
    encoding: Option<&'static str>,
    /// `ReceiptRule$ScanEnabled` of the rule under test.
    scan: bool,
    /// `Destination$ToAddresses` of the send.
    to: &'static [&'static str],
    /// The recipients of the message the rule under test applies to, in the order the message
    /// states them — which is what the notification's receipt reports, and none for a row the
    /// rule does not apply to at all.
    matched: &'static [&'static str],
}

/// The rows: what the action carries the message as, whether the rule scans, and which of the
/// message's recipients the rule applies to.
const ROWS: &[Row] = &[
    Row {
        case: "the action naming no Encoding, so the message is carried as its text",
        name: "sns-action-default-encoding",
        encoding: None,
        scan: false,
        to: &[MATCHED],
        matched: &[MATCHED],
    },
    Row {
        case: "the action naming UTF-8",
        name: "sns-action-utf8",
        encoding: Some(DEFAULT_ENCODING),
        scan: false,
        to: &[MATCHED],
        matched: &[MATCHED],
    },
    Row {
        case: "the action naming Base64, on a rule that scans",
        name: "sns-action-base64",
        encoding: Some(BASE64_ENCODING),
        scan: true,
        to: &[MATCHED],
        matched: &[MATCHED],
    },
    Row {
        case: "two recipients the rule applies to",
        name: "sns-action-two-matched",
        encoding: None,
        scan: true,
        to: &[MATCHED, SECOND_MATCHED],
        matched: &[MATCHED, SECOND_MATCHED],
    },
    Row {
        case: "one recipient the rule applies to beside one it does not",
        name: "sns-action-one-of-two",
        encoding: Some(BASE64_ENCODING),
        scan: false,
        to: &[UNMATCHED, MATCHED],
        matched: &[MATCHED],
    },
    Row {
        case: "no recipient the rule applies to",
        name: "sns-action-none-matched",
        encoding: None,
        scan: false,
        to: &[UNMATCHED],
        matched: &[],
    },
];

/// RULE: a receipt rule's `SNSAction` publishes the received message to the topic it names, so
/// the queue subscribed to that topic gains one available message carrying it.
#[tokio::test]
async fn a_receipt_rules_sns_action_puts_the_received_message_on_the_subscribed_queue() {
    let (router, _engine) = router();
    given_verified_identity(&router, "the receiving account", DOMAIN).await;

    for row in ROWS {
        let case = row.case;
        let (watched_topic, watched) = given_topic_with_subscriber(
            &router,
            case,
            REGION,
            &format!("{}-watched", row.name),
            Grant::Unscoped,
        )
        .await;
        let (control_topic, control) = given_topic_with_subscriber(
            &router,
            case,
            REGION,
            &format!("{}-control", row.name),
            Grant::Unscoped,
        )
        .await;
        given_active_rule_set(
            &router,
            case,
            row.name,
            row.scan,
            row.encoding,
            &watched_topic,
            &control_topic,
        )
        .await;

        // Nothing has been received, so both queues are empty: the depth a consumer polls starts
        // at zero rather than at nothing.
        for (which, url) in [("watched", &watched), ("control", &control)] {
            assert_eq!(
                depth(&router, case, url).await,
                "0",
                "case {case:?}: the {which} queue must be empty before the send"
            );
        }

        let subject = format!("probe token for {case}");
        let message_id = send(&router, case, row.to, &subject).await;

        // The control rule applies to every recipient of every verified domain and is the LAST
        // rule of the active set, so its notification being on its queue says this message's
        // steps are finished: the watched queue's depth read next says whether the rule under
        // test published anything rather than whether it has published it YET.
        let settled = depth_reaching(&router, case, &control, 1).await;
        assert_eq!(
            settled, "1",
            "case {case:?}: a rule stating no recipient condition applies to every recipient of a \
             verified domain, so the control queue must hold its notification, got {settled:?}"
        );

        let expected = row.matched.len().min(1);
        let reported = depth_reaching(&router, case, &watched, expected).await;
        assert_eq!(
            reported,
            expected.to_string(),
            "case {case:?}: the rule applying to [{MATCHED}, {SECOND_MATCHED}] must put \
             {expected} message(s) on its topic's queue for a message addressed to {:?}, got \
             {reported:?}",
            row.to
        );
        if expected == 0 {
            continue;
        }

        let messages = received(&router, case, &watched, expected).await;
        assert_eq!(
            messages.len(),
            expected,
            "case {case:?}: the action publishes once for the received message, however many of \
             its recipients the rule applied to, got {messages:?}"
        );
        assert_message_members(case, &messages[0]);
        let notification = published_event(case, &messages[0], &watched_topic);

        assert_eq!(
            notification["notificationType"].as_str(),
            Some(RECEIVED),
            "case {case:?}: the notification is about a message this account received, got \
             {notification}"
        );
        assert_eq!(
            notification["mail"]["messageId"].as_str(),
            Some(message_id.as_str()),
            "case {case:?}: the notification must name the message the send was accepted under, \
             got {notification}"
        );
        assert_eq!(
            notification["mail"]["commonHeaders"]["from"],
            json!([SENDER]),
            "case {case:?}: the notification's mail reports the message's own From, got \
             {notification}"
        );
        assert_eq!(
            notification["mail"]["destination"],
            json!(row.to),
            "case {case:?}: the notification's mail reports every recipient the message's own \
             fields name, got {notification}"
        );
        assert_eq!(
            notification["receipt"]["recipients"],
            json!(row.matched),
            "case {case:?}: the notification's receipt reports the recipients the publishing rule \
             applied to, got {notification}"
        );
        let carried_encoding = row.encoding.unwrap_or(DEFAULT_ENCODING);
        assert_eq!(
            notification["receipt"]["action"],
            json!({
                "type": "SNS",
                "topicArn": watched_topic,
                "encoding": carried_encoding,
            }),
            "case {case:?}: the notification's receipt reports the action that published it, got \
             {notification}"
        );
        for verdict in VERDICTS {
            let status = notification["receipt"][*verdict]["status"]
                .as_str()
                .unwrap_or_default();
            assert!(
                !status.is_empty(),
                "case {case:?}: the receipt must report a {verdict} status, got {notification}"
            );
        }

        let content = notification["content"].as_str().unwrap_or_default();
        assert!(
            !content.is_empty(),
            "case {case:?}: this action \"includes a complete copy of the email content\", got \
             {notification}"
        );
        if carried_encoding == BASE64_ENCODING {
            // Base64 "preserves all special characters", so the content is not the message's
            // text: it is the base64 OF it.
            assert!(
                !content.contains(&subject),
                "case {case:?}: a Base64 content carries the base64 of the message rather than \
                 its text, got {content:?}"
            );
        }
        let message = carried_message(case, content, carried_encoding);
        for written in [
            format!("Subject: {subject}"),
            format!("From: {SENDER}"),
            BODY_TEXT.to_string(),
        ] {
            assert!(
                message.contains(&written),
                "case {case:?}: the carried message must hold {written:?}, got {message:?}"
            );
        }
        let lowered = message.to_ascii_lowercase();
        for header in SCAN_HEADERS {
            assert_eq!(
                lowered.contains(header),
                row.scan,
                "case {case:?}: a rule whose ScanEnabled is {} publishes a message with {}{header} \
                 stamped on it, got {message:?}",
                row.scan,
                if row.scan { "" } else { "no " }
            );
        }

        // The depth the queue reported is the messages it HOLDS: the receive above is what took
        // them out of sight, so what it reports now is what is left behind them.
        assert_eq!(
            depth(&router, case, &watched).await,
            "0",
            "case {case:?}: the received notification must be out of sight"
        );
    }
}
