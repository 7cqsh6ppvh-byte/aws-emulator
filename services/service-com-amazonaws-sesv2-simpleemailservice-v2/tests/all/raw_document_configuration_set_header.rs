// SPDX-License-Identifier: CC0-1.0

//! The configuration set a send of a RAW MIME document is made through, end to end
//! over HTTP.
//!
//! Every case drives the real wire path — `MultiServiceRouter::dispatch` with this
//! service registered — so routing, deserialization, the handler and serialization are
//! all exercised.
//!
//! The rule these cases pin: **a send whose content is a MIME document the caller
//! composed itself takes its configuration set from the request's
//! `ConfigurationSetName` when the request names one and otherwise from the document's
//! own `X-SES-CONFIGURATION-SET` header, and the set-level gates — the set has to
//! exist, and its sending has to be enabled — are run on the name that resolution
//! yields, ahead of the sending-identity gate.** The resolved name is also the set the
//! accepted message is recorded under, which is what a metric query dimensioned by
//! `CONFIGURATION_SET` counts it in.
//!
//! The refusals are the ones the model declares for this operation
//! (`smithy_query(query="operation",operation="SendEmail")`): `NotFoundException`
//! (HTTP 404) for a set the account does not hold, and `SendingPausedException`
//! (HTTP 400) for one whose sending is off.
//!
//! The rows span what the rule generalises over: where the set is named (the request,
//! the document, both, neither), the state of the named set (never created, created
//! and enabled, created and paused, created and then deleted), the spelling of the
//! header's field name (a header block's field names are case-insensitive) and of its
//! value (surrounded by spaces, empty, blank), and the forms a configuration-set name
//! itself takes.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use service_com_amazonaws_sesv2_simpleemailservice_v2::state::{
    ComAmazonawsSesv2SimpleemailserviceV2State, MAX_CONFIGURATION_SET_NAME_LEN,
    MAX_SCANNED_HEADER_BLOCK_BYTES,
};
use service_com_amazonaws_sesv2_simpleemailservice_v2::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The header line a MIME document names its configuration set on.
const CONFIGURATION_SET_HEADER: &str = "X-SES-CONFIGURATION-SET";

/// The domain identity every send in this suite is from.
const SENDER_DOMAIN: &str = "raw-sets.example.com";

/// The single recipient every message here is addressed to.
const RECIPIENT: &str = "reader@recipient.example";

/// A set the account holds with its sending enabled.
const ENABLED_SET: &str = "enabled-set";

/// A set the account holds with its sending paused.
const PAUSED_SET: &str = "paused-set";

/// A set the account created and then deleted, so it holds it no longer.
const DELETED_SET: &str = "deleted-set";

/// A name the account never created a set under.
const UNKNOWN_SET: &str = "never-created-set";

/// The only namespace `MetricNamespace` publishes, which the recorded activity is
/// queried under.
const VDM: &str = "VDM";

/// The metric that counts the messages the outbound log holds.
const SEND: &str = "SEND";

/// Seconds in a day, which is the span one data point of a metric covers.
const DAY: u64 = 24 * 60 * 60;

/// One answered request: the status, the error shape when there was one, and the
/// parsed body.
struct Reply {
    status: u16,
    error_type: Option<String>,
    body: Value,
}

impl Reply {
    /// The modelled error code the response names, or an empty string on success.
    ///
    /// restJson1 resolves the error shape from `x-amzn-errortype`; the JSON body's
    /// `__type` carries the same name, so either is read.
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

    /// The `MessageId` a send reports, or `""` when the reply carries none.
    fn message_id(&self) -> String {
        self.body
            .get("MessageId")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }
}

/// The emulated service behind its router, plus the shared engine so a case can settle
/// the verification span the clock owes an identity.
struct Ses {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
}

impl Ses {
    fn new() -> Self {
        let engine = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // These cases exercise handler behaviour, not SigV4.
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(Arc::clone(&engine)));
        // These cases are about the configuration set a raw send resolves, not about the
        // sandbox's destination gate: the account is given production access, so a send
        // of theirs is weighed on its sending identity alone
        // (`send_sandbox_destination_gate.rs`).
        crate::send_sandbox_destination_gate::given_production_access(&engine);
        Self { router, engine }
    }

    async fn call(&self, method: &str, path: &str, body: Option<Value>) -> Reply {
        let payload = match &body {
            Some(value) => bytes::Bytes::from(serde_json::to_vec(value).expect("serialize body")),
            None => bytes::Bytes::new(),
        };
        let request = http::Request::builder()
            .method(method)
            .uri(format!("https://email.us-east-1.amazonaws.com{path}"))
            .header("host", "email.us-east-1.amazonaws.com")
            .header("content-type", "application/json")
            // The SigV4 credential scope is what routes the request to the `ses`
            // signing name; the signature itself is not checked here.
            .header(
                "authorization",
                "AWS4-HMAC-SHA256 Credential=AKIAEMULATOR0000000/20260101/us-east-1/ses/aws4_request, SignedHeaders=host, Signature=00",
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

    /// `CreateConfigurationSet`, which must succeed.
    async fn create_set(&self, name: &str) {
        let created = self
            .call(
                "POST",
                "/v2/email/configuration-sets",
                Some(json!({ "ConfigurationSetName": name })),
            )
            .await;
        assert_eq!(
            created.status, 200,
            "case create {name:?}: expected 200, got {} {:?}",
            created.status, created.body
        );
    }

    /// `PutConfigurationSetSendingOptions`, which must succeed.
    async fn set_sending_enabled(&self, name: &str, enabled: bool) {
        let written = self
            .call(
                "PUT",
                &format!("/v2/email/configuration-sets/{name}/sending"),
                Some(json!({ "SendingEnabled": enabled })),
            )
            .await;
        assert_eq!(
            written.status, 200,
            "case sending {enabled} on {name:?}: expected 200, got {} {:?}",
            written.status, written.body
        );
    }

    /// `DeleteConfigurationSet`, which must succeed.
    async fn delete_set(&self, name: &str) {
        let deleted = self
            .call(
                "DELETE",
                &format!("/v2/email/configuration-sets/{name}"),
                None,
            )
            .await;
        assert_eq!(
            deleted.status, 200,
            "case delete {name:?}: expected 200, got {} {:?}",
            deleted.status, deleted.body
        );
    }

    /// `SendEmail` carrying `document` as `Content$Raw`, and `ConfigurationSetName`
    /// when the case names one.
    ///
    /// `RawMessage$Data` is a blob, which the restJson1 wire spells base64.
    async fn send_raw(&self, document: &str, member: Option<&str>) -> Reply {
        let mut body = json!({
            "FromEmailAddress": format!("sender@{SENDER_DOMAIN}"),
            "Destination": {"ToAddresses": [RECIPIENT]},
            "Content": {"Raw": {"Data": ::aws_smithy_types::base64::encode(document)}},
        });
        if let Some(name) = member {
            body["ConfigurationSetName"] = json!(name);
        }
        self.call("POST", "/v2/email/outbound-emails", Some(body))
            .await
    }

    /// How many messages the recorded activity holds for the configuration set `name`:
    /// `BatchGetMetricData`'s `SEND` metric dimensioned by `CONFIGURATION_SET`, summed
    /// over the window around now.
    ///
    /// This is the WIRE read of the set an accepted message was recorded under.
    async fn sends_recorded_for(&self, name: &str) -> i64 {
        let now = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .expect("the clock is past the epoch")
            .as_secs();
        let reply = self
            .call(
                "POST",
                "/v2/email/metrics/batch",
                Some(json!({"Queries": [{
                    "Id": "sends",
                    "Namespace": VDM,
                    "Metric": SEND,
                    "Dimensions": {"CONFIGURATION_SET": name},
                    "StartDate": now - DAY,
                    "EndDate": now + DAY,
                }]})),
            )
            .await;
        assert_eq!(
            reply.status, 200,
            "case metrics for {name:?}: expected 200, got {} {:?}",
            reply.status, reply.body
        );
        reply
            .body
            .pointer("/Results/0/Values")
            .and_then(Value::as_array)
            .map(|values| {
                values
                    .iter()
                    .map(|value| value.as_f64().unwrap_or_default() as i64)
                    .sum()
            })
            .unwrap_or_default()
    }

    /// Bring every identity's verification transition into the past, so a case that
    /// sends does not race the span the clock owes it.
    fn settle_identities(&self) {
        let state = self
            .engine
            .state::<ComAmazonawsSesv2SimpleemailserviceV2State>();
        let mut store = state.lock();
        let past = SystemTime::now()
            .checked_sub(Duration::from_millis(1))
            .expect("an instant just before now");
        for record in store.identities.values_mut() {
            record.verification_due_at = past;
        }
    }

    /// An account with [`SENDER_DOMAIN`] verified for sending and the Virtual
    /// Deliverability Manager switched on, which is what serves the metric reads.
    async fn with_verified_sender() -> Self {
        let ses = Self::new();
        let created = ses
            .call(
                "POST",
                "/v2/email/identities",
                Some(json!({ "EmailIdentity": SENDER_DOMAIN })),
            )
            .await;
        assert_eq!(
            created.status, 200,
            "the sending domain must be created first, got {} {:?}",
            created.status, created.body
        );
        ses.settle_identities();
        let vdm = ses
            .call(
                "PUT",
                "/v2/email/account/vdm",
                Some(json!({"VdmAttributes": {"VdmEnabled": "ENABLED"}})),
            )
            .await;
        assert_eq!(
            vdm.status, 200,
            "the VDM switch must be accepted, got {} {:?}",
            vdm.status, vdm.body
        );
        ses
    }
}

/// A raw RFC 5322 document from the verified sender to [`RECIPIENT`], carrying `extra`
/// header lines after its own: a header block, the blank line that ends it, and a
/// body.
fn document(extra: &[(&str, &str)]) -> String {
    let from = format!("sender@{SENDER_DOMAIN}");
    let mut raw = String::new();
    for (name, value) in [
        ("From", from.as_str()),
        ("To", RECIPIENT),
        ("Subject", "a raw document"),
    ]
    .iter()
    .chain(extra.iter())
    {
        raw.push_str(name);
        raw.push_str(": ");
        raw.push_str(value);
        raw.push_str("\r\n");
    }
    raw.push_str("\r\nbody text\r\n");
    raw
}

/// The sentence a send through a paused configuration set is refused with: fixed text
/// plus the set the send resolved.
fn paused_message(name: &str) -> String {
    format!("Sending is paused for configuration set {name}")
}

/// The sentence a send through a configuration set the account does not hold is
/// refused with.
fn missing_message(name: &str) -> String {
    format!("Configuration set <{name}> does not exist.")
}

/// What a row expects of its send.
#[derive(Debug)]
enum Expected<'a> {
    /// The send is accepted, recorded under this set (`None`: under no set at all).
    Accepted(Option<&'a str>),
    /// The send is refused 404 `NotFoundException`, naming this set.
    Missing(&'a str),
    /// The send is refused 400 `SendingPausedException`, naming this set.
    Paused(&'a str),
}

/// Drive one row: send the document, then assert the answer it was given.
async fn assert_row(
    ses: &Ses,
    case: &str,
    raw: &str,
    member: Option<&str>,
    expected: &Expected<'_>,
) {
    let reply = ses.send_raw(raw, member).await;
    match expected {
        Expected::Accepted(_) => {
            assert_eq!(
                (reply.status, reply.error_code().as_str()),
                (200, ""),
                "case {case:?}: expected the send to be accepted, got {} {:?}",
                reply.status,
                reply.body
            );
            assert!(
                !reply.message_id().is_empty(),
                "case {case:?}: an accepted send is answered with a MessageId, got {:?}",
                reply.body
            );
        }
        Expected::Missing(name) => {
            assert_eq!(
                (
                    reply.status,
                    reply.error_code().as_str(),
                    reply.message().as_str()
                ),
                (404, "NotFoundException", missing_message(name).as_str()),
                "case {case:?}: expected the unknown-set refusal naming {name:?}, got {} {:?}",
                reply.status,
                reply.body
            );
        }
        Expected::Paused(name) => {
            assert_eq!(
                (
                    reply.status,
                    reply.error_code().as_str(),
                    reply.message().as_str()
                ),
                (400, "SendingPausedException", paused_message(name).as_str()),
                "case {case:?}: expected the paused-set refusal naming {name:?}, got {} {:?}",
                reply.status,
                reply.body
            );
        }
    }
}

#[tokio::test]
async fn the_set_a_raw_send_resolves_is_the_member_or_the_documents_own_header() {
    /// One row: where the set is named, and what the send must answer.
    struct Case {
        case: &'static str,
        /// The request's `ConfigurationSetName`, when it carries one.
        member: Option<&'static str>,
        /// The header line the document carries, as `(field name, value)`.
        header: Option<(&'static str, &'static str)>,
        expected: Expected<'static>,
    }

    let rows = [
        Case {
            case: "neither the request nor the document names a set",
            member: None,
            header: None,
            expected: Expected::Accepted(None),
        },
        Case {
            case: "the request names an enabled set",
            member: Some(ENABLED_SET),
            header: None,
            expected: Expected::Accepted(Some(ENABLED_SET)),
        },
        Case {
            case: "only the document names an enabled set",
            member: None,
            header: Some((CONFIGURATION_SET_HEADER, ENABLED_SET)),
            expected: Expected::Accepted(Some(ENABLED_SET)),
        },
        Case {
            case: "only the document names an enabled set, the field name in lower case",
            member: None,
            header: Some(("x-ses-configuration-set", ENABLED_SET)),
            expected: Expected::Accepted(Some(ENABLED_SET)),
        },
        Case {
            case: "only the document names an enabled set, written with spaces around it",
            member: None,
            header: Some((CONFIGURATION_SET_HEADER, "   enabled-set   ")),
            expected: Expected::Accepted(Some(ENABLED_SET)),
        },
        Case {
            case: "only the document names a set the account never created",
            member: None,
            header: Some((CONFIGURATION_SET_HEADER, UNKNOWN_SET)),
            expected: Expected::Missing(UNKNOWN_SET),
        },
        Case {
            case: "only the document names a set whose sending is paused",
            member: None,
            header: Some((CONFIGURATION_SET_HEADER, PAUSED_SET)),
            expected: Expected::Paused(PAUSED_SET),
        },
        Case {
            case: "only the document names a paused set, the field name in mixed case",
            member: None,
            header: Some(("X-Ses-Configuration-Set", PAUSED_SET)),
            expected: Expected::Paused(PAUSED_SET),
        },
        Case {
            case: "only the document names a set the account has deleted",
            member: None,
            header: Some((CONFIGURATION_SET_HEADER, DELETED_SET)),
            expected: Expected::Missing(DELETED_SET),
        },
        Case {
            case: "the request's enabled set wins over the document's paused one",
            member: Some(ENABLED_SET),
            header: Some((CONFIGURATION_SET_HEADER, PAUSED_SET)),
            expected: Expected::Accepted(Some(ENABLED_SET)),
        },
        Case {
            case: "the request's paused set wins over the document's enabled one",
            member: Some(PAUSED_SET),
            header: Some((CONFIGURATION_SET_HEADER, ENABLED_SET)),
            expected: Expected::Paused(PAUSED_SET),
        },
        Case {
            case: "the request's unknown set wins over the document's enabled one",
            member: Some(UNKNOWN_SET),
            header: Some((CONFIGURATION_SET_HEADER, ENABLED_SET)),
            expected: Expected::Missing(UNKNOWN_SET),
        },
        Case {
            case: "the document's header carries no name at all",
            member: None,
            header: Some((CONFIGURATION_SET_HEADER, "")),
            expected: Expected::Accepted(None),
        },
        Case {
            case: "the document's header carries only spaces",
            member: None,
            header: Some((CONFIGURATION_SET_HEADER, "    ")),
            expected: Expected::Accepted(None),
        },
    ];

    let ses = Ses::with_verified_sender().await;
    ses.create_set(ENABLED_SET).await;
    ses.create_set(PAUSED_SET).await;
    ses.set_sending_enabled(PAUSED_SET, false).await;
    ses.create_set(DELETED_SET).await;
    ses.delete_set(DELETED_SET).await;

    // How many of the accepted sends each set is expected to have taken, so the
    // recorded activity can be read back per set once the table has run.
    let mut expected_for_enabled_set = 0;
    let mut accepted_through_no_set = 0;
    for row in rows {
        let extra: Vec<(&str, &str)> = row.header.into_iter().collect();
        let raw = document(&extra);
        assert_row(&ses, row.case, &raw, row.member, &row.expected).await;
        match row.expected {
            Expected::Accepted(Some(ENABLED_SET)) => expected_for_enabled_set += 1,
            Expected::Accepted(None) => accepted_through_no_set += 1,
            _ => {}
        }
    }

    // The resolved set is what the message was RECORDED under: the activity the
    // enabled set holds counts every send that resolved to it — through the member and
    // through the document's header alike — and the sets no accepted send resolved to
    // hold none.
    let recorded = ses.sends_recorded_for(ENABLED_SET).await;
    assert_eq!(
        recorded, expected_for_enabled_set,
        "case recorded activity: expected {expected_for_enabled_set} sends recorded under \
         {ENABLED_SET:?}, got {recorded}"
    );
    assert!(
        accepted_through_no_set > 0,
        "the table must accept at least one send through no set at all"
    );
    for name in [PAUSED_SET, DELETED_SET, UNKNOWN_SET] {
        let recorded = ses.sends_recorded_for(name).await;
        assert_eq!(
            recorded, 0,
            "case recorded activity: expected no send recorded under {name:?}, got {recorded}"
        );
    }
}

#[tokio::test]
async fn a_set_the_document_names_gates_the_send_whatever_the_name() {
    // separators, case, the shortest name and the longest one
    // (`MAX_CONFIGURATION_SET_NAME_LEN`) — so the rule is asserted over the name as
    // well as over the state of the set.
    let longest = "s".repeat(MAX_CONFIGURATION_SET_NAME_LEN);
    let names = ["gated-set", "Gated_Set_2", "z", longest.as_str()];

    let ses = Ses::with_verified_sender().await;
    for name in names {
        let raw = document(&[(CONFIGURATION_SET_HEADER, name)]);

        // Nothing holds this name yet.
        assert_row(
            &ses,
            &format!("{name}: before it is created"),
            &raw,
            None,
            &Expected::Missing(name),
        )
        .await;

        // Created: the document's set resolves, and the send goes through.
        ses.create_set(name).await;
        assert_row(
            &ses,
            &format!("{name}: created and enabled"),
            &raw,
            None,
            &Expected::Accepted(Some(name)),
        )
        .await;

        // Paused: the set the DOCUMENT names stops the send.
        ses.set_sending_enabled(name, false).await;
        assert_row(
            &ses,
            &format!("{name}: sending paused"),
            &raw,
            None,
            &Expected::Paused(name),
        )
        .await;

        // Enabled again: the same document is accepted again, so the refusal above was
        // the stored flag and not the name.
        ses.set_sending_enabled(name, true).await;
        assert_row(
            &ses,
            &format!("{name}: sending enabled again"),
            &raw,
            None,
            &Expected::Accepted(Some(name)),
        )
        .await;

        // Deleted: the account holds it no longer.
        ses.delete_set(name).await;
        assert_row(
            &ses,
            &format!("{name}: deleted"),
            &raw,
            None,
            &Expected::Missing(name),
        )
        .await;
    }
}

#[tokio::test]
async fn the_set_the_document_names_is_resolved_before_the_sending_identity_gate() {
    // No identity is verified in this account at all, so every send below would fail
    // the sending-identity gate — which is what makes the set-level refusals here
    // evidence of their ORDER.
    let ses = Ses::new();
    ses.create_set(ENABLED_SET).await;
    ses.create_set(PAUSED_SET).await;
    ses.set_sending_enabled(PAUSED_SET, false).await;

    for (case, name, expected) in [
        (
            "a set the account never created",
            UNKNOWN_SET,
            Expected::Missing(UNKNOWN_SET),
        ),
        (
            "a set whose sending is paused",
            PAUSED_SET,
            Expected::Paused(PAUSED_SET),
        ),
    ] {
        let raw = document(&[(CONFIGURATION_SET_HEADER, name)]);
        assert_row(&ses, case, &raw, None, &expected).await;
    }

    // And once the set the document names resolves and is enabled, the send reaches
    // that identity gate: the refusal is the unverified sender's, naming the address.
    let raw = document(&[(CONFIGURATION_SET_HEADER, ENABLED_SET)]);
    let reply = ses.send_raw(&raw, None).await;
    assert_eq!(
        (reply.status, reply.error_code().as_str()),
        (400, "MessageRejected"),
        "case an enabled set with an unverified sender: expected the identity refusal, got {} {:?}",
        reply.status,
        reply.body
    );
    assert!(
        reply.message().contains(SENDER_DOMAIN),
        "case an enabled set with an unverified sender: expected the refusal to name the sending \
         identity, got {:?}",
        reply.message()
    );
}

#[tokio::test]
async fn only_the_bounded_leading_header_block_of_a_document_is_read_for_the_set() {
    // The document is caller-sized, so the resolution reads a fixed prefix of it
    // (`MAX_SCANNED_HEADER_BLOCK_BYTES`) rather than the whole of it, cut at the last
    // COMPLETE header line inside that prefix. Each row pads the header block with one long
    // header line so that the configuration-set line that follows it begins at a chosen
    // offset: well inside the prefix, at the last offset that fits inside it, one that
    // starts inside but ends past it, and one well past it.
    let prelude = document(&[]).len() - "\r\nbody text\r\n".len();
    let set_line = format!("{CONFIGURATION_SET_HEADER}: {ENABLED_SET}\r\n").len();
    // "X-Padding: " and the CRLF that ends the line, which the padding value sits between.
    let padding_overhead = "X-Padding: ".len() + "\r\n".len();

    // (case, the offset the configuration-set line is to begin at, what the send must answer)
    let rows = [
        (
            "the set line is well inside the prefix that is read",
            MAX_SCANNED_HEADER_BLOCK_BYTES / 2,
            Expected::Accepted(Some(ENABLED_SET)),
        ),
        (
            "the set line is the last one that ends inside the prefix",
            MAX_SCANNED_HEADER_BLOCK_BYTES - set_line,
            Expected::Accepted(Some(ENABLED_SET)),
        ),
        (
            "the set line starts inside the prefix but ends past it",
            MAX_SCANNED_HEADER_BLOCK_BYTES - set_line / 2,
            Expected::Accepted(None),
        ),
        (
            "the set line is well past the prefix that is read",
            MAX_SCANNED_HEADER_BLOCK_BYTES + 1_000,
            Expected::Accepted(None),
        ),
    ];

    let ses = Ses::with_verified_sender().await;
    ses.create_set(ENABLED_SET).await;
    let mut inside = 0;
    for (case, offset, expected) in rows {
        let padded = "p".repeat(offset - prelude - padding_overhead);
        let raw = document(&[
            ("X-Padding", padded.as_str()),
            (CONFIGURATION_SET_HEADER, ENABLED_SET),
        ]);
        let at = raw
            .find(CONFIGURATION_SET_HEADER)
            .unwrap_or_else(|| panic!("case {case:?}: the document must carry the set line"));
        assert_eq!(
            at, offset,
            "case {case:?}: expected the set line to begin at {offset}, got {at}"
        );
        assert_row(&ses, case, &raw, None, &expected).await;
        if matches!(expected, Expected::Accepted(Some(_))) {
            inside += 1;
        }
    }

    // Every one of those sends was accepted; only the ones whose set line the prefix holds
    // whole were recorded under the set.
    let recorded = ses.sends_recorded_for(ENABLED_SET).await;
    assert_eq!(
        recorded, inside,
        "case recorded activity: expected the {inside} sends whose set line ends inside the \
         prefix to be recorded under {ENABLED_SET:?}, got {recorded}"
    );
}
