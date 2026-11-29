// SPDX-License-Identifier: CC0-1.0

//! ONE account-wide sending switch behind the account's email APIs.
//!
//! The rule under test: **the account-level sending switch belongs to the ACCOUNT, not to
//! the API that wrote it.** Amazon SES publishes two APIs over one account — the classic
//! `awsQuery` surface (`UpdateAccountSendingEnabled` / `GetAccountSendingEnabled`) and the
//! v2 REST surface (`PutAccountSendingAttributes` / `GetAccount`'s `SendingEnabled`) — and
//! there is exactly one such switch per account per Region, so the setting written through
//! either API is what BOTH readers report and what BOTH send paths are gated on: while it
//! is off every send is refused as paused, whichever API paused it, and re-enabling it
//! through either API restores sending.
//!
//! The rows differ along what the rule generalises over: which surface WRITES the switch,
//! the setting it writes, the repetitions and alternations of those writes, and which
//! surface READS the account back. Every expected value is computed from what the row
//! declares.
//!
//! This suite needs the two services over ONE engine, with the other members of the `ses`
//! signing-name family mounted beside them — the same assembly `core/router/src/lib.rs`
//! performs — because the hand-off being asserted exists only when one engine is shared,
//! and the claim that resolves each request to one service exists only when the peers are
//! there to compete for it.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{element, elements, form_encode, opt_element};

/// The Region every row signs for and addresses.
///
/// `pub(crate)` with the request helpers below: the sibling suite over the refusals these
/// two APIs answer for a resource the account does not hold
/// (`ses_v1_v2_refusals_for_absent_resources.rs`) drives the same two surfaces over the
/// same assembly, and a second copy of the harness would drift from this one.
pub(crate) const REGION: &str = "us-east-1";

/// SES v1's API version, which an `awsQuery` body carries beside its `Action`
/// (`smithy_query(query="service_info")`: version 2010-12-01).
const SES_V1_API_VERSION: &str = "2010-12-01";

/// The two routing refusals the router answers itself, which no row here may provoke:
/// `AmbiguousService` (several services claimed one request) and `UnknownService` (none
/// did). Neither is in any AWS model.
const ROUTER_REFUSALS: &[&str] = &["AmbiguousService", "UnknownService"];

/// A mailbox of the Amazon SES mailbox simulator, which belongs to no account and so needs
/// no identity: a send addressed there is weighed on its SENDING identity alone, which is
/// what the data-plane rows are about.
const SIMULATOR_MAILBOX: &str = "success@simulator.amazonses.com";

/// A sending address no row verifies, so a send from it is weighed by the identity gate —
/// the refusal a send gets once the account's switch is back on.
const UNVERIFIED_SENDER: &str = "nobody@unverified.example";

/// Which API a call is made on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Surface {
    /// The classic `awsQuery` API.
    V1,
    /// The v2 REST API.
    V2,
}

/// The services sharing the SigV4 signing name `ses`, over ONE shared engine, as
/// `core/router/src/lib.rs` mounts them.
pub(crate) fn router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // These rows exercise routing and handler behaviour, not SigV4.
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_sesv2_simpleemailservice_v2::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_ses_simpleemailservice::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(
        service_com_amazonaws_pinpointemail_amazonpinpointemailservice::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_mailmanager_mailmanagersvc::EmulatedService::new(engine),
    );
    router
}

/// A SigV4 `Authorization` header whose credential scope names `ses` — the signal the
/// router resolves a routing key from. The signature itself is never checked.
fn authorization() -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/ses/aws4_request, \
         SignedHeaders=host;x-amz-date, Signature=deadbeef"
    )
}

/// One answered request: its status and its body, as text and as JSON.
pub(crate) struct Answer {
    pub(crate) status: u16,
    pub(crate) text: String,
    json: Value,
}

impl Answer {
    /// The error code the answer names, whichever protocol carried it: the query
    /// envelope's `<Code>`, the restJson1 `__type` or the `x-amzn-errortype` header the
    /// caller already folded into `error_type`.
    pub(crate) fn code(&self) -> String {
        if let Some(code) = opt_element(&self.text, "Code") {
            return code;
        }
        let raw = self
            .json
            .get("__type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let name = raw.split('#').next_back().unwrap_or(raw);
        name.split(':').next().unwrap_or(name).to_string()
    }

    /// The message the answer carried, whichever protocol carried it. The query envelope's
    /// text node is read with the entities its serializer escaped decoded back, so a
    /// sentence that quotes a value in angle brackets compares as the service wrote it.
    pub(crate) fn message(&self) -> String {
        if let Some(message) = elements(&self.text, "Message").first() {
            return message.clone();
        }
        self.json
            .get("message")
            .or_else(|| self.json.get("Message"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }
}

/// Send one request, refusing at the door the two answers the ROUTER itself produces: a
/// request that reached nobody, or one several services claimed.
async fn send(
    router: &MultiServiceRouter,
    case: &str,
    leg: &str,
    request: http::Request<Bytes>,
) -> Answer {
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let error_type = response
        .headers()
        .get("x-amzn-errortype")
        .and_then(|value| value.to_str().ok())
        .map(str::to_string)
        .unwrap_or_default();
    let text = String::from_utf8_lossy(response.body()).to_string();
    for refusal in ROUTER_REFUSALS {
        assert!(
            !text.contains(refusal) && !error_type.contains(refusal),
            "case {case:?}: {leg} must be served by exactly one service, got HTTP {status}: \
             {text}"
        );
    }
    let mut json: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    if !error_type.is_empty() {
        if let Some(object) = json.as_object_mut() {
            object
                .entry("__type")
                .or_insert_with(|| Value::String(error_type));
        }
    }
    Answer { status, text, json }
}

/// One classic-API call: `awsQuery` under the `ses` credential scope, `POST /` with the
/// operation in the `Action` form field.
pub(crate) async fn v1(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    fields: &[(&str, String)],
) -> Answer {
    let mut body = format!("Action={action}&Version={SES_V1_API_VERSION}");
    for (name, value) in fields {
        body.push('&');
        body.push_str(name);
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("https://email.{REGION}.amazonaws.com/"))
        .header("host", format!("email.{REGION}.amazonaws.com"))
        .header("authorization", authorization())
        .header("content-type", "application/x-www-form-urlencoded")
        .body(Bytes::from(body))
        .expect("a well-formed request");
    send(router, case, &format!("SES v1 {action}"), request).await
}

/// [`v1`] where the call must succeed.
pub(crate) async fn v1_ok(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    fields: &[(&str, String)],
) -> String {
    let answered = v1(router, case, action, fields).await;
    assert_eq!(
        answered.status, 200,
        "case {case:?}: SES v1 {action} expected HTTP 200, got {}: {}",
        answered.status, answered.text
    );
    answered.text
}

/// One v2-API call: `restJson1` under the `ses` credential scope, in the `/v2/email/…`
/// path space.
pub(crate) async fn v2(
    router: &MultiServiceRouter,
    case: &str,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> Answer {
    let payload = match &body {
        Some(value) => Bytes::from(value.to_string()),
        None => Bytes::new(),
    };
    let request = http::Request::builder()
        .method(method)
        .uri(format!("https://email.{REGION}.amazonaws.com{path}"))
        .header("host", format!("email.{REGION}.amazonaws.com"))
        .header("authorization", authorization())
        .header("content-type", "application/json")
        .body(payload)
        .expect("a well-formed request");
    send(router, case, &format!("SESv2 {method} {path}"), request).await
}

/// [`v2`] where the call must succeed.
pub(crate) async fn v2_ok(
    router: &MultiServiceRouter,
    case: &str,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> Value {
    let answered = v2(router, case, method, path, body).await;
    assert_eq!(
        answered.status, 200,
        "case {case:?}: SESv2 {method} {path} expected HTTP 200, got {}: {}",
        answered.status, answered.text
    );
    answered.json
}

/// Write the account's sending switch on `surface`.
async fn write_switch(router: &MultiServiceRouter, case: &str, surface: Surface, enabled: bool) {
    match surface {
        Surface::V1 => {
            v1_ok(
                router,
                case,
                "UpdateAccountSendingEnabled",
                &[("Enabled", enabled.to_string())],
            )
            .await;
        }
        Surface::V2 => {
            v2_ok(
                router,
                case,
                "PUT",
                "/v2/email/account/sending",
                Some(json!({ "SendingEnabled": enabled })),
            )
            .await;
        }
    }
}

/// The switch as `surface` reports it: the classic API's `GetAccountSendingEnabled$Enabled`
/// or the v2 API's `GetAccount$SendingEnabled`.
async fn read_switch(router: &MultiServiceRouter, case: &str, surface: Surface) -> bool {
    match surface {
        Surface::V1 => {
            let text = v1_ok(router, case, "GetAccountSendingEnabled", &[]).await;
            let reported = element(&text, "Enabled");
            reported.parse::<bool>().unwrap_or_else(|_| {
                panic!("case {case:?}: GetAccountSendingEnabled must report a boolean, got {reported:?}")
            })
        }
        Surface::V2 => {
            let account = v2_ok(router, case, "GET", "/v2/email/account", None).await;
            account
                .get("SendingEnabled")
                .and_then(Value::as_bool)
                // The member is modelled without a default, and the v2 report states it
                // for every account, so an absent member is a defect rather than `false`.
                .unwrap_or_else(|| {
                    panic!("case {case:?}: GetAccount must report SendingEnabled, got {account:?}")
                })
        }
    }
}

/// One classic-API `SendEmail` from the address no row verifies, addressed to the mailbox
/// simulator.
async fn v1_send(router: &MultiServiceRouter, case: &str) -> Answer {
    v1(
        router,
        case,
        "SendEmail",
        &[
            ("Source", UNVERIFIED_SENDER.to_string()),
            (
                "Destination.ToAddresses.member.1",
                SIMULATOR_MAILBOX.to_string(),
            ),
            ("Message.Subject.Data", "Parity".to_string()),
            ("Message.Body.Text.Data", "Body".to_string()),
        ],
    )
    .await
}

/// One v2-API `SendEmail` with the same addresses.
async fn v2_send(router: &MultiServiceRouter, case: &str) -> Answer {
    v2(
        router,
        case,
        "POST",
        "/v2/email/outbound-emails",
        Some(json!({
            "FromEmailAddress": UNVERIFIED_SENDER,
            "Destination": { "ToAddresses": [SIMULATOR_MAILBOX] },
            "Content": {"Simple": {
                "Subject": {"Data": "Parity"},
                "Body": {"Text": {"Data": "Body"}}
            }}
        })),
    )
    .await
}

/// What the classic API answers a send with while the account is paused:
/// `AccountSendingPausedException` ("Indicates that email sending is disabled for your
/// entire Amazon SES account") and its own FIXED sentence, which names no value.
const V1_PAUSED: (&str, &str) = (
    "AccountSendingPausedException",
    "Sending is paused for this account.",
);

/// What the v2 API answers a send with while the account is paused: `SendingPausedException`
/// and its own fixed sentence, which names no value either.
const V2_PAUSED: (&str, &str) = (
    "SendingPausedException",
    "The message can't be sent because the account's ability to send email is currently \
     paused.",
);

/// One row of the switch table: the surface that writes the setting, and the setting.
struct Write {
    case: &'static str,
    on: Surface,
    enabled: bool,
}

/// The writes the rule has to hold for, in an order that spans both surfaces, both
/// settings, each setting written from both of its predecessors, the same value written
/// twice in a row through the same API and through the other one, and an alternation.
fn writes() -> Vec<Write> {
    vec![
        Write {
            case: "the classic API pauses the account",
            on: Surface::V1,
            enabled: false,
        },
        Write {
            case: "the v2 API writes the pause the classic API already wrote",
            on: Surface::V2,
            enabled: false,
        },
        Write {
            case: "the v2 API resumes the account",
            on: Surface::V2,
            enabled: true,
        },
        Write {
            case: "the classic API writes the resume the v2 API already wrote",
            on: Surface::V1,
            enabled: true,
        },
        Write {
            case: "the v2 API pauses the account",
            on: Surface::V2,
            enabled: false,
        },
        Write {
            case: "the classic API resumes it again",
            on: Surface::V1,
            enabled: true,
        },
        Write {
            case: "the classic API pauses it twice over",
            on: Surface::V1,
            enabled: false,
        },
        Write {
            case: "the classic API pauses it once more",
            on: Surface::V1,
            enabled: false,
        },
        Write {
            case: "the v2 API has the last word",
            on: Surface::V2,
            enabled: true,
        },
    ]
}

#[tokio::test]
async fn the_switch_either_api_writes_is_what_both_apis_report() {
    let router = router();

    // A fresh account's switch is the one BOTH readers already agree on, so the writes
    // below are what changes it rather than the first read of either API.
    for surface in [Surface::V1, Surface::V2] {
        assert!(
            read_switch(&router, "a fresh account", surface).await,
            "case a fresh account: expected {surface:?} to report an account that may send"
        );
    }

    for write in writes() {
        let case = write.case;
        write_switch(&router, case, write.on, write.enabled).await;
        // Both readers, twice each: the write is what both report, and a read of either
        // moves nothing for the next reader.
        for round in ["first", "second"] {
            for surface in [Surface::V1, Surface::V2] {
                let reported = read_switch(&router, case, surface).await;
                assert_eq!(
                    reported, write.enabled,
                    "case {case:?} ({round} read): expected {surface:?} to report \
                     {}, got {reported}",
                    write.enabled
                );
            }
        }
    }
}

#[tokio::test]
async fn a_pause_written_through_either_api_refuses_a_send_made_through_either() {
    let router = router();

    // Each row pauses or resumes through one surface and sends through both: the gate is
    // the ACCOUNT's switch, so which API wrote it cannot change which sends it refuses.
    let rows: &[(&str, Surface, bool)] = &[
        ("the classic API pauses", Surface::V1, false),
        ("the classic API resumes", Surface::V1, true),
        ("the v2 API pauses", Surface::V2, false),
        ("the v2 API resumes", Surface::V2, true),
        ("the v2 API pauses again", Surface::V2, false),
        ("the classic API resumes after it", Surface::V1, true),
    ];

    for (case, surface, enabled) in rows {
        write_switch(&router, case, *surface, *enabled).await;

        let v1_answer = v1_send(&router, case).await;
        assert_eq!(
            v1_answer.status, 400,
            "case {case:?}: the classic send is refused either way, got {} with {}",
            v1_answer.status, v1_answer.text
        );
        let expected_v1 = if *enabled {
            // The account may send, so the message is weighed on its sending identity:
            // the address this suite never verified, named by the region's own gate.
            (
                "MessageRejected".to_string(),
                format!(
                    "Email address is not verified. The following identities failed the check \
                     in region {}: {UNVERIFIED_SENDER}",
                    REGION.to_uppercase()
                ),
            )
        } else {
            (V1_PAUSED.0.to_string(), V1_PAUSED.1.to_string())
        };
        assert_eq!(
            (v1_answer.code(), v1_answer.message()),
            expected_v1,
            "case {case:?}: expected the classic send to be refused with {expected_v1:?}, got \
             {:?}",
            (v1_answer.code(), v1_answer.message())
        );

        let v2_answer = v2_send(&router, case).await;
        assert_eq!(
            v2_answer.status, 400,
            "case {case:?}: the v2 send is refused either way, got {} with {}",
            v2_answer.status, v2_answer.text
        );
        if *enabled {
            // Whatever the v2 surface weighs the message on next, it is no longer the
            // account's ability to send: that refusal is gone once the switch is on.
            assert_ne!(
                v2_answer.code(),
                V2_PAUSED.0,
                "case {case:?}: expected the v2 send to be past the account pause, got {}",
                v2_answer.text
            );
        } else {
            assert_eq!(
                (v2_answer.code(), v2_answer.message()),
                (V2_PAUSED.0.to_string(), V2_PAUSED.1.to_string()),
                "case {case:?}: expected the v2 send to be refused as paused, got {:?}",
                (v2_answer.code(), v2_answer.message())
            );
        }
    }
}
