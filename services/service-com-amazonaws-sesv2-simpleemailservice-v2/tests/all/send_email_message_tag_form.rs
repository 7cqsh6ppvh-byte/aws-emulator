// SPDX-License-Identifier: CC0-1.0

//! The form a message tag of a single send has to be written in, and WHERE the send reads
//! it among its refusals, end to end over HTTP.
//!
//! `SendEmail$EmailTags` is "a list of tags, in the form of name/value pairs, to apply to an
//! email that you send using the SendEmail operation", and `MessageTag$Name`/`MessageTag$Value`
//! each state two criteria one has to meet ("It can only contain ASCII letters (a–z, A–Z),
//! numbers (0–9), underscores (_), or dashes (-)" and "It can contain no more than 256
//! characters"). The two members do not admit the same set: a tag's VALUE also carries the
//! two marks an address is written with, `.` and `@`, which is what the refusal for a value
//! enumerates beside the letters, digits, underscore and dash a NAME admits. A defect in the
//! character set is reported as the text SES could not read, naming the member and echoing
//! that text; text past the ceiling is reported as the bound it broke, naming the member and
//! the ceiling and echoing nothing.
//!
//! And the tags a request states for the message it sends belong to the REQUEST's own form:
//! they are read with the addresses, the recipient set, the headers and the attachments,
//! ahead of everything the account holds — the sending identity's verification check
//! included. So a send carrying a tag outside the set its member admits is refused for that
//! tag whatever the account has verified, and the very same send with a tag the set admits
//! reaches the verification check and is refused as the unverified send it is.
//!
//! The rows below span what those rules generalise over: which member carries the tag (its
//! name and its value), the class of character the value carries (the marks of an address, a
//! space, a symbol outside the set, a non-ASCII letter), the length of the text against the
//! stated ceiling and one character past it, and whether the account has verified the sending
//! identity.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use service_com_amazonaws_sesv2_simpleemailservice_v2::state::ComAmazonawsSesv2SimpleemailserviceV2State;
use service_com_amazonaws_sesv2_simpleemailservice_v2::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The Region every call below is signed for; the refusal of a failed verification check
/// names it upper-cased.
const HOME: &str = "us-east-1";

/// The verified sending domain the accepted rows send from, and an address inside it.
const VERIFIED_DOMAIN: &str = "senders.example.com";
const VERIFIED_SENDER: &str = "sender@senders.example.com";

/// A sender whose syntax is fine and whose identity the account has NOT verified: the rows
/// that read the ORDER of the two refusals send from it.
const UNVERIFIED_SENDER: &str = "stranger@example.com";

/// One of the mailbox SIMULATOR's own mailboxes: it belongs to no account and needs no
/// identity, so the one identity a verification refusal can name is the sender.
const SIMULATOR: &str = "success@simulator.amazonses.com";

/// The longest a message tag's name or value may be: "It can contain no more than 256
/// characters" (`MessageTag$Name`, `MessageTag$Value`).
const MAX_TAG_LENGTH: usize = 256;

/// The characters a message tag's NAME may be written in, as the refusal for a name states
/// them.
const NAME_FORM: &str = "only alphanumeric ASCII characters, '_',  '-' are allowed.";

/// The characters a message tag's VALUE may be written in, as the refusal for a value states
/// them: a name's characters and the two marks of an address besides.
const VALUE_FORM: &str = "only alphanumeric ASCII characters, '_',  '-' , '.', '@' are allowed.";

/// One answered request: the status, the error shape when there was one, and the parsed body.
struct Reply {
    status: u16,
    error_type: Option<String>,
    body: Value,
}

impl Reply {
    /// The modelled error code the response names, or an empty string on success.
    fn error_code(&self) -> String {
        let raw = self
            .error_type
            .as_deref()
            .or_else(|| self.body.get("__type").and_then(Value::as_str))
            .unwrap_or_default();
        let name = raw.split('#').next_back().unwrap_or(raw);
        name.split(':').next().unwrap_or(name).to_string()
    }

    /// The message the error carried.
    fn message(&self) -> String {
        self.body
            .get("message")
            .or_else(|| self.body.get("Message"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }
}

/// The emulated service behind its router, plus the shared engine so a case can settle the
/// verification transition the clock owes an identity.
struct Ses {
    engine: Arc<engine::InMemoryEngine>,
    router: MultiServiceRouter,
}

impl Ses {
    fn new() -> Self {
        let engine = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // These cases exercise handler behaviour, not SigV4.
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(Arc::clone(&engine)));
        Self { engine, router }
    }

    /// One call, signed for [`HOME`]: the credential scope is what the handler reads the
    /// Region of the call from.
    async fn call(&self, method: &str, path: &str, body: Value) -> Reply {
        let payload = bytes::Bytes::from(serde_json::to_vec(&body).expect("serialize body"));
        let request = http::Request::builder()
            .method(method)
            .uri(format!("https://email.{HOME}.amazonaws.com{path}"))
            .header("host", format!("email.{HOME}.amazonaws.com"))
            .header("content-type", "application/json")
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 \
                     Credential=AKIAEMULATOR0000000/20260101/{HOME}/ses/aws4_request, \
                     SignedHeaders=host, Signature=00"
                ),
            )
            .body(payload)
            .expect("build request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let error_type = response
            .headers()
            .get("x-amzn-errortype")
            .and_then(|value| value.to_str().ok())
            .map(str::to_string);
        let bytes = response.into_body();
        let body = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap_or(Value::Null)
        };
        Reply {
            status,
            error_type,
            body,
        }
    }

    /// `SendEmail` from `from`, addressed to the mailbox simulator, carrying `tags`.
    async fn send(&self, from: &str, tags: Value) -> Reply {
        self.call(
            "POST",
            "/v2/email/outbound-emails",
            json!({
                "FromEmailAddress": from,
                "Destination": {"ToAddresses": [SIMULATOR]},
                "EmailTags": tags,
                "Content": {"Simple": {
                    "Subject": {"Data": "s"},
                    "Body": {"Text": {"Data": "t"}},
                }},
            }),
        )
        .await
    }

    /// Bring every identity's verification transition into the past, so a case that sends
    /// from an identity the account holds does not race the span the clock owes it.
    fn settle_identities(&self) {
        let state = self
            .engine
            .state::<ComAmazonawsSesv2SimpleemailserviceV2State>();
        let mut store = state.lock();
        let past = SystemTime::now()
            .checked_sub(Duration::from_secs(1))
            .expect("an instant before now");
        for record in store.identities.values_mut() {
            record.verification_due_at = past;
        }
        store.settle(SystemTime::now());
    }
}

/// A service holding the verified sending domain the accepted rows send from.
async fn verified() -> Ses {
    let ses = Ses::new();
    let created = ses
        .call(
            "POST",
            "/v2/email/identities",
            json!({"EmailIdentity": VERIFIED_DOMAIN}),
        )
        .await;
    assert_eq!(
        created.status, 200,
        "the sending domain must be created first, got {} {:?}",
        created.status, created.body
    );
    ses.settle_identities();
    ses
}

/// How the send reports a sending identity the account has not verified.
fn unverified_refusal() -> String {
    format!(
        "Email address is not verified. The following identities failed the check in region {}: \
         {UNVERIFIED_SENDER}",
        HOME.to_uppercase()
    )
}

/// Assert that `reply` is the 400 `BadRequestException` carrying `message`.
fn refused(case: &str, reply: &Reply, message: &str) {
    assert_eq!(
        (reply.status, reply.error_code().as_str()),
        (400, "BadRequestException"),
        "case {case:?}: expected a 400 BadRequestException, got {} {:?}",
        reply.status,
        reply.body
    );
    assert_eq!(
        reply.message(),
        message,
        "case {case:?}: expected the message {message:?}, got {:?}",
        reply.message()
    );
}

/// Assert that `reply` accepted the send: a 200 carrying a `MessageId`.
fn accepted(case: &str, reply: &Reply) {
    assert_eq!(
        reply.status, 200,
        "case {case:?}: expected the send to be accepted, got {} {:?}",
        reply.status, reply.body
    );
    let message_id = reply
        .body
        .get("MessageId")
        .and_then(Value::as_str)
        .unwrap_or_default();
    assert!(
        !message_id.is_empty(),
        "case {case:?}: expected a MessageId, got {:?}",
        reply.body
    );
}

/// How SES refuses a message tag's name or value that is longer than one may be: the
/// sentence names the member and the ceiling, and echoes nothing of the request.
fn too_long(member: &str) -> String {
    format!("Tag {member} cannot exceed {MAX_TAG_LENGTH} characters.")
}

/// The values a message tag's VALUE member admits, and the refusal each one it does not
/// earns: the classes of character, and the stated ceiling with one character past it.
fn tag_values() -> Vec<(&'static str, String, Option<String>)> {
    let past_maximum = "a".repeat(MAX_TAG_LENGTH + 1);
    vec![
        (
            "letters, digits and the two name marks",
            "Spring-2026_v2".to_string(),
            None,
        ),
        (
            "the marks of an address",
            "v2.1@news-letter_a".to_string(),
            None,
        ),
        ("a value stating nothing", String::new(), None),
        (
            "a value of exactly the stated maximum",
            "y".repeat(MAX_TAG_LENGTH),
            None,
        ),
        (
            "a space",
            "spring sale".to_string(),
            Some(format!("Invalid tag value <spring sale>: {VALUE_FORM}")),
        ),
        (
            "a symbol outside the set",
            "spring sale!".to_string(),
            Some(format!("Invalid tag value <spring sale!>: {VALUE_FORM}")),
        ),
        (
            "another symbol outside the set",
            "slot#1".to_string(),
            Some(format!("Invalid tag value <slot#1>: {VALUE_FORM}")),
        ),
        (
            "a path separator",
            "spring/2026".to_string(),
            Some(format!("Invalid tag value <spring/2026>: {VALUE_FORM}")),
        ),
        (
            "a non-ASCII letter",
            "naïve".to_string(),
            Some(format!("Invalid tag value <naïve>: {VALUE_FORM}")),
        ),
        (
            "a value one character past the stated maximum",
            past_maximum,
            Some(too_long("value")),
        ),
    ]
}

/// The values a message tag's NAME member admits, and the refusal each one it does not
/// earns: the same classes, against the narrower set a name is written in.
fn tag_names() -> Vec<(&'static str, String, Option<String>)> {
    let past_maximum = "a".repeat(MAX_TAG_LENGTH + 1);
    vec![
        (
            "letters, digits and the two marks a name admits",
            "Campaign-1_x".to_string(),
            None,
        ),
        (
            "a name of exactly the stated maximum",
            "x".repeat(MAX_TAG_LENGTH),
            None,
        ),
        (
            "a space",
            "not a tag".to_string(),
            Some(format!("Invalid tag name <not a tag>: {NAME_FORM}")),
        ),
        (
            "a dot, which only a value admits",
            "spring.2026".to_string(),
            Some(format!("Invalid tag name <spring.2026>: {NAME_FORM}")),
        ),
        (
            "an at sign, which only a value admits",
            "ada@example.com".to_string(),
            Some(format!("Invalid tag name <ada@example.com>: {NAME_FORM}")),
        ),
        (
            "a non-ASCII letter",
            "naïve".to_string(),
            Some(format!("Invalid tag name <naïve>: {NAME_FORM}")),
        ),
        (
            "a name naming nothing",
            String::new(),
            Some(format!("Invalid tag name <>: {NAME_FORM}")),
        ),
        (
            "a name one character past the stated maximum",
            past_maximum,
            Some(too_long("name")),
        ),
    ]
}

#[tokio::test]
async fn the_value_set_a_message_tag_is_written_in() {
    for (case, value, refusal) in tag_values() {
        let ses = verified().await;
        let reply = ses
            .send(
                VERIFIED_SENDER,
                json!([{"Name": "campaign", "Value": value}]),
            )
            .await;
        match refusal {
            None => accepted(case, &reply),
            Some(message) => refused(case, &reply, &message),
        }
    }
}

#[tokio::test]
async fn the_name_set_a_message_tag_is_written_in() {
    for (case, name, refusal) in tag_names() {
        let ses = verified().await;
        let reply = ses
            .send(VERIFIED_SENDER, json!([{"Name": name, "Value": "ok"}]))
            .await;
        match refusal {
            None => accepted(case, &reply),
            Some(message) => refused(case, &reply, &message),
        }
    }
}

/// RULE: the form of the tags a send states for its message is settled with the rest of the
/// request's own form, ahead of the account's state — so a tag outside the set its member
/// admits is refused for that tag even where the sending identity is one the account has not
/// verified, and a send whose tags the set admits reaches the verification check.
#[tokio::test]
async fn the_tag_form_is_read_before_the_identity_gate() {
    // (case, the tags the send carries, the refusal it earns from a sender the account has
    // NOT verified)
    let rows: Vec<(&str, Value, String)> = vec![
        (
            "a value carrying a symbol outside the set",
            json!([{"Name": "campaign", "Value": "spring sale!"}]),
            format!("Invalid tag value <spring sale!>: {VALUE_FORM}"),
        ),
        (
            "a value one character past the stated maximum",
            json!([{"Name": "campaign", "Value": "a".repeat(MAX_TAG_LENGTH + 1)}]),
            too_long("value"),
        ),
        (
            "a name carrying a space",
            json!([{"Name": "not a tag", "Value": "ok"}]),
            format!("Invalid tag name <not a tag>: {NAME_FORM}"),
        ),
        (
            "two tags of one name",
            json!([{"Name": "probe", "Value": "a"}, {"Name": "probe", "Value": "b"}]),
            "Duplicate tag <probe>".to_string(),
        ),
    ];

    for (case, tags, tag_refusal) in rows {
        let ses = verified().await;
        let reply = ses.send(UNVERIFIED_SENDER, tags).await;
        refused(
            &format!("{case}, from an identity the account has not verified"),
            &reply,
            &tag_refusal,
        );
    }

    // And the same send with tags the two sets admit — including the marks of an address a
    // VALUE carries: nothing in the request is malformed, so the verification check is what
    // answers it.
    for (case, tags) in [
        (
            "a value carrying the marks of an address",
            json!([{"Name": "campaign", "Value": "v2.1@news-letter_a"}]),
        ),
        (
            "tags the two sets admit",
            json!([{"Name": "Campaign-1_x", "Value": "Spring-2026_v2"}]),
        ),
        ("no tags at all", json!([])),
    ] {
        let ses = verified().await;
        let reply = ses.send(UNVERIFIED_SENDER, tags).await;
        let expected = unverified_refusal();
        assert_eq!(
            (reply.status, reply.error_code().as_str()),
            (400, "MessageRejected"),
            "case {case:?}: expected the unverified-identity refusal, got {} {:?}",
            reply.status,
            reply.body
        );
        assert_eq!(
            reply.message(),
            expected,
            "case {case:?}: expected {expected:?}, got {:?}",
            reply.message()
        );
    }
}
