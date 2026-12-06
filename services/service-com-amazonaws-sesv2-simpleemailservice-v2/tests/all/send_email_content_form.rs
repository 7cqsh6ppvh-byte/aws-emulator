// SPDX-License-Identifier: CC0-1.0

//! WHICH form of `EmailContent` a single send is composed from, and how content naming no
//! single form is refused, end to end over HTTP.
//!
//! Every case drives the real wire path — `MultiServiceRouter::dispatch` with this service
//! registered — so routing, deserialization, the handler and serialization are all
//! exercised.
//!
//! The rule these cases pin: `SendEmailRequest$Content` is required and is "an object that
//! contains the body of the message. You can send either a Simple message, Raw message, or a
//! Templated message", so exactly ONE of `EmailContent`'s three members carries it. Content
//! carrying none of them has not said what to send, and content carrying several names no
//! single content type; each is the caller's mistake about the same member
//! (`BadRequestException`, HTTP 400) and each is reported as what it IS, in its own sentence.
//! Content that does name one form is composed from that form, whichever of the three it is.
//!
//! The form the request takes is part of the REQUEST, so it is read before anything the
//! ACCOUNT holds: a send whose content names no single form is refused for the content even
//! when the addresses it names are identities the account has not verified.
//!
//! The rows differ along what the rule generalises over: which members are set (each one
//! alone, each pair of them, all three, none at all) and whether the addresses the request
//! names would pass the account's verification check.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use service_com_amazonaws_sesv2_simpleemailservice_v2::state::ComAmazonawsSesv2SimpleemailserviceV2State;
use service_com_amazonaws_sesv2_simpleemailservice_v2::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The Region every call below is signed for.
const HOME: &str = "us-east-1";

/// The verified sending identity, and the domain identity that authorises it.
const SENDER: &str = "sender@senders.example.com";
const SENDER_DOMAIN: &str = "senders.example.com";

/// A mailbox no identity of this account authorises, for the rows that prove the content is
/// read ahead of the verification check.
const STRANGER: &str = "stranger@nowhere.example";

/// A mailbox of the Amazon SES mailbox simulator: it belongs to no account, so a send
/// addressed to it is weighed on its sending identity alone even in the sandbox.
const SIMULATOR: &str = "success@simulator.amazonses.com";

/// The stored template a templated row renders from, and the values that go with it.
const TEMPLATE: &str = "receipt";
const DATA: &str = "{\"name\":\"Ada\"}";

/// How SES refuses content that carries no form at all, and content that carries several:
/// the two sentences the rows below pin.
const NO_CONTENT: &str = "Content must be provided.";
const AMBIGUOUS_CONTENT: &str = "Content must have a single content type.";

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

    /// A string member of the body, or `""` when it carries none.
    fn text(&self, member: &str) -> String {
        self.body
            .get(member)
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

    /// One call, signed for [`HOME`].
    async fn call(&self, method: &str, path: &str, body: Option<Value>) -> Reply {
        let payload = match &body {
            Some(value) => bytes::Bytes::from(serde_json::to_vec(value).expect("serialize body")),
            None => bytes::Bytes::new(),
        };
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

    /// `SendEmail` from `sender` to `to` with `content` as its whole `Content`.
    async fn send(&self, sender: &str, to: &str, content: Value) -> Reply {
        self.call(
            "POST",
            "/v2/email/outbound-emails",
            Some(json!({
                "FromEmailAddress": sender,
                "Destination": {"ToAddresses": [to]},
                "Content": content,
            })),
        )
        .await
    }

    /// Bring every identity's verification transition into the past, so a row that sends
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

/// A service holding the verified sending domain and the stored template.
async fn seeded() -> Ses {
    let ses = Ses::new();
    let identity = ses
        .call(
            "POST",
            "/v2/email/identities",
            Some(json!({"EmailIdentity": SENDER_DOMAIN})),
        )
        .await;
    assert_eq!(
        identity.status, 200,
        "the sending domain must be created first, got {} {:?}",
        identity.status, identity.body
    );
    let template = ses
        .call(
            "POST",
            "/v2/email/templates",
            Some(json!({
                "TemplateName": TEMPLATE,
                "TemplateContent": {"Subject": "Your receipt, {{name}}", "Text": "Thanks {{name}}."},
            })),
        )
        .await;
    assert_eq!(
        template.status, 200,
        "the template must be created first, got {} {:?}",
        template.status, template.body
    );
    ses.settle_identities();
    ses
}

/// `EmailContent$Simple`: "the simple email message. The message consists of a subject,
/// message body and attachments list."
fn simple() -> Value {
    json!({"Subject": {"Data": "Quarterly report"}, "Body": {"Text": {"Data": "See attached."}}})
}

/// `EmailContent$Raw`: a MIME document, carried as the blob the model declares.
fn raw() -> Value {
    json!({
        "Data": ::aws_smithy_types::base64::encode(
            "From: sender@senders.example.com\r\nSubject: Quarterly report\r\n\r\nSee attached.",
        ),
    })
}

/// `EmailContent$Template`: the stored template and the values its variables take.
fn template() -> Value {
    json!({"TemplateName": TEMPLATE, "TemplateData": DATA})
}

/// One refused row: the content the request carries and the sentence it is refused with.
struct RefusedContent {
    case: &'static str,
    content: fn() -> Value,
    message: &'static str,
}

#[tokio::test]
async fn content_naming_no_single_form_is_refused_for_what_is_wrong_with_it() {
    // The rows span every combination of the three members that names no single form: none
    // of them, each of the three pairs, and all three at once.
    let rows: &[RefusedContent] = &[
        RefusedContent {
            case: "no member at all",
            content: || json!({}),
            message: NO_CONTENT,
        },
        RefusedContent {
            case: "a simple message and a raw one",
            content: || json!({"Simple": simple(), "Raw": raw()}),
            message: AMBIGUOUS_CONTENT,
        },
        RefusedContent {
            case: "a simple message and a template",
            content: || json!({"Simple": simple(), "Template": template()}),
            message: AMBIGUOUS_CONTENT,
        },
        RefusedContent {
            case: "a raw message and a template",
            content: || json!({"Raw": raw(), "Template": template()}),
            message: AMBIGUOUS_CONTENT,
        },
        RefusedContent {
            case: "all three forms at once",
            content: || json!({"Simple": simple(), "Raw": raw(), "Template": template()}),
            message: AMBIGUOUS_CONTENT,
        },
    ];

    for RefusedContent {
        case,
        content,
        message,
    } in rows
    {
        let ses = seeded().await;
        // The same content is refused the same way whoever the send names: the request's own
        // form is read before the account's identities are weighed, so the row that sends
        // from a verified identity to the simulator and the row that names two mailboxes the
        // account has not verified get the one content refusal.
        for (addresses, sender, recipient) in [
            ("a verified sender and the mailbox simulator", SENDER, SIMULATOR),
            ("addresses the account has not verified", STRANGER, STRANGER),
        ] {
            let reply = ses.send(sender, recipient, content()).await;
            assert_eq!(
                (reply.status, reply.error_code().as_str()),
                (400, "BadRequestException"),
                "case ({case:?}, {addresses:?}): expected 400 BadRequestException, got {} {:?}",
                reply.status,
                reply.body
            );
            assert_eq!(
                reply.message(),
                *message,
                "case ({case:?}, {addresses:?}): expected {message:?}, got {:?}",
                reply.message()
            );
        }
    }
}

/// One composed row: the content that carries the message in exactly one form.
struct ComposedContent {
    case: &'static str,
    content: fn() -> Value,
}

#[tokio::test]
async fn content_naming_exactly_one_form_is_composed_from_it() {
    // The counter-cases: each of the three members ALONE is content SES composes a message
    // from, so neither sentence above is answered for it.
    let rows: &[ComposedContent] = &[
        ComposedContent {
            case: "a simple message",
            content: || json!({"Simple": simple()}),
        },
        ComposedContent {
            case: "a raw message",
            content: || json!({"Raw": raw()}),
        },
        ComposedContent {
            case: "a templated message",
            content: || json!({"Template": template()}),
        },
    ];

    for ComposedContent { case, content } in rows {
        let ses = seeded().await;
        let reply = ses.send(SENDER, SIMULATOR, content()).await;
        assert_eq!(
            reply.status,
            200,
            "case {case:?}: expected the send to be accepted, got {} {:?} ({})",
            reply.status,
            reply.body,
            reply.message()
        );
        assert!(
            !reply.text("MessageId").is_empty(),
            "case {case:?}: expected an accepted send to answer a MessageId, got {:?}",
            reply.body
        );
    }
}
