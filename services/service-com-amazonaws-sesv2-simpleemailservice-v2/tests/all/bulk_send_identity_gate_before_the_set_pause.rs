// SPDX-License-Identifier: CC0-1.0

//! The ORDER a bulk send weighs its refusals in: the sending identity before the
//! configuration set's sending switch, end to end over HTTP.
//!
//! Every case drives the real wire path — `MultiServiceRouter::dispatch` with this
//! service registered — so routing, deserialization, the handler and serialization are
//! all exercised, and what each refusal left behind is read back through the implemented
//! readers of the account (`GetConfigurationSet`, `GetAccount`).
//!
//! The rules these cases pin:
//!
//! * `SendBulkEmail` weighs the identity every message of the call is sent from
//!   (`FromEmailAddressRequest$FromEmailAddress`: "the address that you specify has to be
//!   verified") BEFORE the configuration set's own sending switch, so a call from an
//!   identity the account has not verified is refused 400 `MessageRejected` in the
//!   sentence naming the identities that failed the check — whether the set it names is
//!   sending or paused, and however many entries it carries. A call whose sender DID pass
//!   that check and whose set is paused is refused 400 `SendingPausedException` naming
//!   that set.
//! * The set the request names is still RESOLVED ahead of both gates: a name the account
//!   holds nothing under is refused 404 `NotFoundException` for the set, whatever the
//!   sender.
//! * The ordering belongs to the bulk path alone: a single `SendEmail` through the same
//!   paused set from the same unverified sender is still refused
//!   `SendingPausedException`, and the paused set still reports
//!   `SendingOptions$SendingEnabled` false afterwards. No refusal charges the account's
//!   sending quota.
//!
//! The table spans what the rule generalises over: the set's state (none named, sending,
//! paused, absent), the sender (verified under a domain identity, two different
//! unverified addresses), and the number of entries the call carries.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use service_com_amazonaws_sesv2_simpleemailservice_v2::state::ComAmazonawsSesv2SimpleemailserviceV2State;
use service_com_amazonaws_sesv2_simpleemailservice_v2::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The Region every call below is signed for, which is the Region whose identity list a
/// failed verification check is reported against.
const HOME: &str = "us-east-1";

/// The verified sender, and the domain identity that authorises it.
const SENDER: &str = "sender@senders.example.com";
const SENDER_DOMAIN: &str = "senders.example.com";

/// Two addresses no identity of this account authorises.
const UNVERIFIED: &str = "stranger@nowhere.example";
const UNVERIFIED_OTHER: &str = "someone.else@elsewhere.example";

/// The stored template every call sends through, and the values it is rendered with.
const TEMPLATE: &str = "receipt";
const DATA: &str = "{\"name\":\"Ada\"}";

/// The configuration sets the cases send through: one left sending, one switched off.
const RUNNING_SET: &str = "running-set";
const PAUSED_SET: &str = "paused-set";

/// A set name the account holds nothing under.
const ABSENT_SET: &str = "no-such-set";

/// A mailbox of the Amazon SES mailbox simulator, which belongs to no account and so
/// fails no verification check: the recipient every entry addresses, so a sandbox
/// account's destination gate has nothing to refuse and the cases weigh the SENDER alone.
const RECIPIENT: &str = "success@simulator.amazonses.com";

/// One answered request: the status, the error shape when there was one, and the parsed
/// body.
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

    /// The `Status` of every `BulkEmailEntryResults` entry, in the order reported.
    fn statuses(&self) -> Vec<String> {
        self.body
            .get("BulkEmailEntryResults")
            .and_then(Value::as_array)
            .map(|rows| {
                rows.iter()
                    .map(|row| {
                        row.get("Status")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string()
                    })
                    .collect()
            })
            .unwrap_or_default()
    }
}

/// The emulated service behind its router, plus the shared engine so a case can settle
/// the verification transition the clock owes the sender's identity.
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

    /// One call, signed for `HOME`: the credential scope is what the handler reads the
    /// Region of the call from.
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

    /// `SendBulkEmail` with `body` as the whole request.
    async fn send_bulk(&self, body: Value) -> Reply {
        self.call("POST", "/v2/email/outbound-bulk-emails", Some(body))
            .await
    }

    /// `SendEmail` with `body` as the whole request.
    async fn send(&self, body: Value) -> Reply {
        self.call("POST", "/v2/email/outbound-emails", Some(body))
            .await
    }

    /// `GetConfigurationSet`, which reports the set's own sending switch.
    async fn configuration_set(&self, name: &str) -> Reply {
        self.call("GET", &format!("/v2/email/configuration-sets/{name}"), None)
            .await
    }

    /// `GetAccount`, which reports how much of the sending quota the window has charged.
    async fn account(&self) -> Reply {
        self.call("GET", "/v2/email/account", None).await
    }

    /// The recipients the account has been charged for in the quota window.
    async fn charged(&self) -> f64 {
        let account = self.account().await;
        assert_eq!(
            account.status, 200,
            "the account report must be served, got {} {:?}",
            account.status, account.body
        );
        account
            .body
            .pointer("/SendQuota/SentLast24Hours")
            .and_then(Value::as_f64)
            .unwrap_or_default()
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

/// A service holding the verified sender's domain identity, the stored template and both
/// configuration sets, with one of the two switched off.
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
        "the sender's domain identity must be created, got {} {:?}",
        identity.status, identity.body
    );
    ses.settle_identities();

    let template = ses
        .call(
            "POST",
            "/v2/email/templates",
            Some(json!({
                "TemplateName": TEMPLATE,
                "TemplateContent": {
                    "Subject": "Your receipt, {{name}}",
                    "Text": "Thanks {{name}}.",
                },
            })),
        )
        .await;
    assert_eq!(
        template.status, 200,
        "the template must be created, got {} {:?}",
        template.status, template.body
    );

    for name in [RUNNING_SET, PAUSED_SET] {
        let created = ses
            .call(
                "POST",
                "/v2/email/configuration-sets",
                Some(json!({"ConfigurationSetName": name})),
            )
            .await;
        assert_eq!(
            created.status, 200,
            "the set {name} must be created, got {} {:?}",
            created.status, created.body
        );
    }
    let paused = ses
        .call(
            "PUT",
            &format!("/v2/email/configuration-sets/{PAUSED_SET}/sending"),
            Some(json!({"SendingEnabled": false})),
        )
        .await;
    assert_eq!(
        paused.status, 200,
        "the set {PAUSED_SET} must be switched off, got {} {:?}",
        paused.status, paused.body
    );
    ses
}

/// The state of the configuration set a call names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Set {
    /// The request names no configuration set at all.
    Unnamed,
    /// A set whose own sending switch is on.
    Sending,
    /// A set whose own sending switch is off.
    Paused,
    /// A name the account holds no set under.
    Absent,
}

impl Set {
    /// The `ConfigurationSetName` this state puts in the request, if any.
    fn named(self) -> Option<&'static str> {
        match self {
            Set::Unnamed => None,
            Set::Sending => Some(RUNNING_SET),
            Set::Paused => Some(PAUSED_SET),
            Set::Absent => Some(ABSENT_SET),
        }
    }
}

/// The sender a call states.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sender {
    /// An address the account's domain identity authorises.
    Verified,
    /// An address no identity of this account authorises.
    Unverified,
    /// A second such address, under another domain.
    UnverifiedOther,
}

impl Sender {
    /// The `FromEmailAddress` this sender puts in the request.
    fn address(self) -> &'static str {
        match self {
            Sender::Verified => SENDER,
            Sender::Unverified => UNVERIFIED,
            Sender::UnverifiedOther => UNVERIFIED_OTHER,
        }
    }
}

/// The sentence this service reports a failed verification check with, for the one
/// identity `address`: fixed text up to the colon, then the Region of the call upper-cased
/// and the identities that failed
/// (`service_com_amazonaws_sesv2_simpleemailservice_v2::state::unverified_identities_message`).
fn unverified_sentence(address: &str) -> String {
    format!(
        "Email address is not verified. The following identities failed the check in region {}: \
         {address}",
        HOME.to_uppercase()
    )
}

/// The sentence this service refuses a send through a paused configuration set with.
fn paused_sentence(name: &str) -> String {
    format!("Sending is paused for configuration set {name}")
}

/// One `SendBulkEmail` request: `entries` destinations, sent from `sender` through the set
/// `set` names.
fn request(sender: Sender, set: Set, entries: usize) -> Value {
    let mut body = json!({
        "FromEmailAddress": sender.address(),
        "DefaultContent": {"Template": {"TemplateName": TEMPLATE, "TemplateData": DATA}},
        "BulkEmailEntries": (0..entries)
            .map(|_| json!({"Destination": {"ToAddresses": [RECIPIENT]}}))
            .collect::<Vec<Value>>(),
    });
    if let Some(name) = set.named() {
        body["ConfigurationSetName"] = json!(name);
    }
    body
}

/// RULE: a bulk send weighs the identity it would send from before the configuration
/// set's sending switch, so an unverified sender is refused for the SENDER whether the set
/// it names is sending or paused; a verified sender through the paused set is refused for
/// the SET; and a set name the account holds nothing under is refused for the set before
/// either gate.
#[tokio::test]
async fn the_sender_gate_is_weighed_before_the_configuration_set_pause() {
    for entries in [1_usize, 3] {
        for set in [Set::Unnamed, Set::Sending, Set::Paused, Set::Absent] {
            for sender in [Sender::Verified, Sender::Unverified, Sender::UnverifiedOther] {
                let case = format!("{entries} entries / {set:?} / {sender:?}");
                let ses = seeded().await;
                let reply = ses.send_bulk(request(sender, set, entries)).await;

                // The expected answer, in the order the gates are weighed: the set is
                // resolved first, then the sending identity of the call, then the set's
                // own switch.
                let expected: Option<(u16, &str, String)> = match (set, sender) {
                    (Set::Absent, _) => Some((
                        404,
                        "NotFoundException",
                        format!("Configuration set <{ABSENT_SET}> does not exist."),
                    )),
                    (_, Sender::Unverified | Sender::UnverifiedOther) => Some((
                        400,
                        "MessageRejected",
                        unverified_sentence(sender.address()),
                    )),
                    (Set::Paused, Sender::Verified) => Some((
                        400,
                        "SendingPausedException",
                        paused_sentence(PAUSED_SET),
                    )),
                    (Set::Unnamed | Set::Sending, Sender::Verified) => None,
                };

                match expected {
                    Some((status, code, sentence)) => {
                        assert_eq!(
                            (reply.status, reply.error_code().as_str()),
                            (status, code),
                            "case {case:?}: expected {status} {code}, got {} {:?}",
                            reply.status,
                            reply.body
                        );
                        assert_eq!(
                            reply.message(),
                            sentence,
                            "case {case:?}: expected the refusal naming what stopped the send, \
                             got {:?}",
                            reply.message()
                        );
                        let charged = ses.charged().await;
                        assert_eq!(
                            charged, 0.0,
                            "case {case:?}: a refused bulk send charges nothing, got {charged}"
                        );
                    }
                    None => {
                        assert_eq!(
                            reply.status, 200,
                            "case {case:?}: expected the send to be accepted, got {} {:?}",
                            reply.status, reply.body
                        );
                        let statuses = reply.statuses();
                        assert_eq!(
                            statuses,
                            vec!["SUCCESS".to_string(); entries],
                            "case {case:?}: expected one accepted result per entry, got \
                             {statuses:?}"
                        );
                    }
                }
            }
        }
    }
}

/// RULE: the ordering is the bulk path's own, and the refusal leaves the set alone: the
/// same unverified sender through the same paused set is refused `SendingPausedException`
/// by a single `SendEmail`, and the set still reports its sending switch off afterwards.
#[tokio::test]
async fn the_paused_set_still_refuses_a_single_send_and_still_reads_as_paused() {
    let ses = seeded().await;

    // The bulk call through the paused set is refused for the sender.
    let bulk = ses
        .send_bulk(request(Sender::Unverified, Set::Paused, 2))
        .await;
    assert_eq!(
        (bulk.status, bulk.error_code().as_str()),
        (400, "MessageRejected"),
        "case \"bulk through the paused set\": expected the sender refusal, got {} {:?}",
        bulk.status,
        bulk.body
    );
    assert_eq!(
        bulk.message(),
        unverified_sentence(UNVERIFIED),
        "case \"bulk through the paused set\": expected the sentence naming the failed identity, \
         got {:?}",
        bulk.message()
    );

    // The single send through that same set, from that same sender, is refused for the
    // SET: the ordering above belongs to the bulk path alone.
    let single = ses
        .send(json!({
            "FromEmailAddress": UNVERIFIED,
            "ConfigurationSetName": PAUSED_SET,
            "Destination": {"ToAddresses": [RECIPIENT]},
            "Content": {"Simple": {
                "Subject": {"Data": "Hello"},
                "Body": {"Text": {"Data": "Hello"}},
            }},
        }))
        .await;
    assert_eq!(
        (single.status, single.error_code().as_str()),
        (400, "SendingPausedException"),
        "case \"single send through the paused set\": expected the set's pause refusal, got {} {:?}",
        single.status,
        single.body
    );
    assert_eq!(
        single.message(),
        paused_sentence(PAUSED_SET),
        "case \"single send through the paused set\": expected the sentence naming the set, got \
         {:?}",
        single.message()
    );

    // The set is exactly as it was: still paused, and reported so.
    let reported = ses.configuration_set(PAUSED_SET).await;
    assert_eq!(
        reported.status, 200,
        "the set's report must be served, got {} {:?}",
        reported.status, reported.body
    );
    assert_eq!(
        reported.body.pointer("/SendingOptions/SendingEnabled"),
        Some(&json!(false)),
        "the refused sends must leave the set paused, got {:?}",
        reported.body.get("SendingOptions")
    );
    let charged = ses.charged().await;
    assert_eq!(
        charged, 0.0,
        "no refused send may charge the quota, got {charged}"
    );
}
