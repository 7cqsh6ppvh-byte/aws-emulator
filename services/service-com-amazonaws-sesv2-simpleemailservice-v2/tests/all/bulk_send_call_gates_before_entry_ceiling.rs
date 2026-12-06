// SPDX-License-Identifier: CC0-1.0

//! WHEN a bulk send's own gates are weighed and when the call is settled on its entries
//! instead, end to end over HTTP.
//!
//! Every case drives the real wire path — `MultiServiceRouter::dispatch` with this service
//! registered — so routing, deserialization, the handler and serialization are all
//! exercised, and what each answer left behind is read back through the account's own
//! readers (`GetAccount`) and its outbound log.
//!
//! The rule these cases pin: the verification check
//! (`FromEmailAddressRequest$FromEmailAddress`: "the address that you specify has to be
//! verified", and `GetAccount$ProductionAccessEnabled` false: "when your account is in the
//! sandbox, you can only send email to verified identities") is a gate on the CALL, weighed
//! over the one identity every message of the call is sent from and over every mailbox the
//! call's entries NAME, before any entry's own result is settled. How many recipients one
//! message may carry
//! (`service_com_amazonaws_sesv2_simpleemailservice_v2::state::send_validation::MAX_RECIPIENTS_PER_MESSAGE`)
//! is a quota on that message, so the addresses of an entry past it are still mailboxes the
//! call asks Amazon SES to mail: they are weighed by that gate, and the entry's own
//! `INVALID_PARAMETER` is what its result reports once the call has passed it. Only a call
//! every entry of which names NO mailbox at all — a destination addressing nobody, or one
//! whose recipients name no mailbox — is settled on its entries alone, with nothing of the
//! account weighed (`bulk_send_settled_on_its_entries.rs`).
//!
//! The rows differ along what the rule generalises over: how many recipients an entry names
//! (at the published ceiling, one past it, far past it), which recipient line carries them,
//! how many entries the call has, which address fails the check (a destination, two
//! destinations, the sending identity) and whether the call's gates pass at all.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use service_com_amazonaws_sesv2_simpleemailservice_v2::state::send_validation::{
    too_many_recipients, EMPTY_DESTINATION, MAX_RECIPIENTS_PER_MESSAGE,
};
use service_com_amazonaws_sesv2_simpleemailservice_v2::state::ComAmazonawsSesv2SimpleemailserviceV2State;
use service_com_amazonaws_sesv2_simpleemailservice_v2::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The Region every call below is signed for, which is the Region whose identity list the
/// check runs against and the one its refusal names.
const HOME: &str = "us-east-1";

/// The verified sending identity every served call sends from, and the domain identity that
/// authorises it.
const SENDER: &str = "sender@senders.example.com";
const SENDER_DOMAIN: &str = "senders.example.com";

/// Two mailboxes no identity of this account authorises.
const STRANGER: &str = "stranger@nowhere.example";
const STRANGER_OTHER: &str = "someone.else@elsewhere.example";

/// The stored template every call renders from, and the values it is rendered with.
const TEMPLATE: &str = "receipt";
const TEMPLATE_SUBJECT: &str = "Your receipt, {{name}}";
const TEMPLATE_TEXT: &str = "Thanks {{name}}.";
const DATA: &str = "{\"name\":\"Ada\"}";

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

    /// The `(Status, MessageId, Error)` of every `BulkEmailEntryResults` entry, in the order
    /// the response reported them.
    fn results(&self) -> Vec<(String, String, String)> {
        self.body
            .get("BulkEmailEntryResults")
            .and_then(Value::as_array)
            .map(|rows| {
                rows.iter()
                    .map(|row| {
                        let member = |name: &str| {
                            row.get(name)
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_string()
                        };
                        (member("Status"), member("MessageId"), member("Error"))
                    })
                    .collect()
            })
            .unwrap_or_default()
    }
}

/// The emulated service behind its router, plus the shared engine so a case can settle the
/// verification transition the clock owes an identity and read the outbound log back.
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

    /// `SendBulkEmail` from `sender` with `entries` as its `BulkEmailEntries`.
    async fn send_bulk(&self, sender: &str, entries: Vec<Value>) -> Reply {
        self.call(
            "POST",
            "/v2/email/outbound-bulk-emails",
            Some(json!({
                "FromEmailAddress": sender,
                "DefaultContent": {
                    "Template": {"TemplateName": TEMPLATE, "TemplateData": DATA},
                },
                "BulkEmailEntries": entries,
            })),
        )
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

    /// How many messages the outbound log holds, which is what proves a refused call
    /// composed nothing.
    fn logged_messages(&self) -> usize {
        self.engine
            .state::<ComAmazonawsSesv2SimpleemailserviceV2State>()
            .lock()
            .sent_messages
            .len()
    }

    /// Bring every identity's verification transition into the past, so a case sending from
    /// an identity the account holds does not race the span the clock owes it.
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

/// A service holding the verified sending domain and the stored template. The account is
/// left in the SANDBOX, which is the state that weighs the mailboxes a call addresses.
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
                "TemplateContent": {"Subject": TEMPLATE_SUBJECT, "Text": TEMPLATE_TEXT},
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

/// A mailbox of the Amazon SES mailbox simulator, which belongs to no account and so fails
/// no verification check: `count` of them, so a row can fill a recipient line without
/// naming anything the check would reject.
fn simulator_mailboxes(count: usize) -> Vec<String> {
    (0..count)
        .map(|index| format!("success+{index}@simulator.amazonses.com"))
        .collect()
}

/// One `BulkEmailEntries` entry whose `ToAddresses` names `to`.
fn to_entry(to: Vec<String>) -> Value {
    json!({"Destination": {"ToAddresses": to}})
}

/// The sentence a call whose addresses failed the verification check is refused with: the
/// Region the check ran in, upper-cased, then every identity that failed it, in the order
/// the request states them.
fn refusal(identities: &[&str]) -> String {
    format!(
        "Email address is not verified. The following identities failed the check in region \
         {}: {}",
        HOME.to_uppercase(),
        identities.join(", ")
    )
}

/// One refused row: the sender and entries the call carries, and the identities its refusal
/// has to name.
struct Refused {
    case: &'static str,
    sender: &'static str,
    entries: fn() -> Vec<Value>,
    named: fn() -> Vec<String>,
}

/// The rows a call is refused whole on: each carries at least one entry that NAMES mailboxes
/// — every one of them past the ceiling on a single message's recipients, so none of them
/// could be reached at all if the entry's own result were settled first — and at least one
/// identity the account has not verified.
const REFUSED_ROWS: &[Refused] = &[
    Refused {
        case: "one entry one recipient past the ceiling, one of them unverified",
        sender: SENDER,
        entries: || {
            let mut to = simulator_mailboxes(MAX_RECIPIENTS_PER_MESSAGE);
            to.push(STRANGER.to_string());
            vec![to_entry(to)]
        },
        named: || vec![STRANGER.to_string()],
    },
    Refused {
        case: "one entry far past the ceiling, two of its recipients unverified",
        sender: SENDER,
        entries: || {
            let mut to = simulator_mailboxes(MAX_RECIPIENTS_PER_MESSAGE * 2);
            to.push(STRANGER.to_string());
            to.push(STRANGER_OTHER.to_string());
            vec![to_entry(to)]
        },
        // The refusal names every identity that failed, in the order the request states
        // them, and names one mailbox once however many lines carry it.
        named: || vec![STRANGER.to_string(), STRANGER_OTHER.to_string()],
    },
    Refused {
        case: "an entry past the ceiling whose Cc and Bcc lines carry the recipients",
        sender: SENDER,
        entries: || {
            vec![json!({"Destination": {
                "ToAddresses": [STRANGER],
                "CcAddresses": simulator_mailboxes(MAX_RECIPIENTS_PER_MESSAGE),
                "BccAddresses": [STRANGER_OTHER],
            }})]
        },
        named: || vec![STRANGER.to_string(), STRANGER_OTHER.to_string()],
    },
    Refused {
        case: "an entry past the ceiling beside an entry addressing nobody",
        sender: SENDER,
        entries: || {
            let mut to = simulator_mailboxes(MAX_RECIPIENTS_PER_MESSAGE);
            to.push(STRANGER.to_string());
            vec![json!({"Destination": {}}), to_entry(to)]
        },
        named: || vec![STRANGER.to_string()],
    },
    Refused {
        case: "an entry past the ceiling addressing the simulator alone, from an \
               unverified sender",
        sender: STRANGER,
        entries: || vec![to_entry(simulator_mailboxes(MAX_RECIPIENTS_PER_MESSAGE + 1))],
        named: || vec![STRANGER.to_string()],
    },
];

#[tokio::test]
async fn a_call_naming_mailboxes_is_weighed_whole_before_its_entries_are_settled() {
    for row in REFUSED_ROWS {
        let ses = seeded().await;
        let reply = ses.send_bulk(row.sender, (row.entries)()).await;
        assert_eq!(
            (reply.status, reply.error_code().as_str()),
            (400, "MessageRejected"),
            "case {:?}: expected the call to be refused whole, got {} {:?}",
            row.case,
            reply.status,
            reply.body
        );
        let named = (row.named)();
        let expected = refusal(
            &named
                .iter()
                .map(String::as_str)
                .collect::<Vec<&str>>(),
        );
        assert_eq!(
            reply.message(),
            expected,
            "case {:?}: expected {expected:?}, got {:?}",
            row.case,
            reply.message()
        );
        assert!(
            reply.results().is_empty(),
            "case {:?}: a refused call reports no per-entry result, got {:?}",
            row.case,
            reply.results()
        );
        assert_eq!(
            ses.logged_messages(),
            0,
            "case {:?}: a refused call appends no message to the outbound log, got {}",
            row.case,
            ses.logged_messages()
        );
        assert_eq!(
            ses.charged().await,
            0.0,
            "case {:?}: a refused call charges nothing against the quota",
            row.case
        );
    }
}

/// One served row: the entries the call carries, and the `(Status, Error)` each one's result
/// reports.
struct Served {
    case: &'static str,
    entries: fn() -> Vec<Value>,
    expected: fn() -> Vec<(&'static str, String)>,
    /// The recipients the quota is charged for, which is what the entries SES composed
    /// addressed.
    charged: f64,
}

/// The rows a call passes its gates on: every mailbox any entry names is the simulator's, so
/// the check has nothing to reject and each entry's own result is what the answer reports —
/// the recipient ceiling among them.
const SERVED_ROWS: &[Served] = &[
    Served {
        case: "one entry one recipient past the ceiling, every one of them the simulator",
        entries: || vec![to_entry(simulator_mailboxes(MAX_RECIPIENTS_PER_MESSAGE + 1))],
        expected: || vec![("INVALID_PARAMETER", too_many_recipients())],
        charged: 0.0,
    },
    Served {
        case: "an entry AT the ceiling beside one past it",
        entries: || {
            vec![
                to_entry(simulator_mailboxes(MAX_RECIPIENTS_PER_MESSAGE)),
                to_entry(simulator_mailboxes(MAX_RECIPIENTS_PER_MESSAGE + 1)),
            ]
        },
        expected: || {
            vec![
                ("SUCCESS", String::new()),
                ("INVALID_PARAMETER", too_many_recipients()),
            ]
        },
        charged: MAX_RECIPIENTS_PER_MESSAGE as f64,
    },
    Served {
        case: "an entry past the ceiling beside one addressing nobody",
        entries: || {
            vec![
                json!({"Destination": {}}),
                to_entry(simulator_mailboxes(MAX_RECIPIENTS_PER_MESSAGE + 1)),
            ]
        },
        expected: || {
            vec![
                ("INVALID_PARAMETER", EMPTY_DESTINATION.to_string()),
                ("INVALID_PARAMETER", too_many_recipients()),
            ]
        },
        charged: 0.0,
    },
    Served {
        // More mailboxes than the check weighs for one call — the destinations one call may
        // carry times the recipients one message may address — so the handler weighs the
        // bound and no more, and the entry is still reported for its own recipient count.
        case: "an entry naming more mailboxes than one call is weighed for",
        entries: || vec![to_entry(simulator_mailboxes(MAX_RECIPIENTS_PER_MESSAGE * 51))],
        expected: || vec![("INVALID_PARAMETER", too_many_recipients())],
        charged: 0.0,
    },
];

#[tokio::test]
async fn an_entry_past_the_ceiling_reports_its_own_result_once_the_call_passes_its_gates() {
    for row in SERVED_ROWS {
        let ses = seeded().await;
        let reply = ses.send_bulk(SENDER, (row.entries)()).await;
        assert_eq!(
            reply.status,
            200,
            "case {:?}: expected the call to be served, got {} {:?} ({})",
            row.case,
            reply.status,
            reply.body,
            reply.message()
        );
        let results = reply.results();
        let expected = (row.expected)();
        assert_eq!(
            results.len(),
            expected.len(),
            "case {:?}: expected one result per entry, got {results:?}",
            row.case
        );
        for (index, (status, error)) in expected.iter().enumerate() {
            assert_eq!(
                (results[index].0.as_str(), results[index].2.as_str()),
                (*status, error.as_str()),
                "case {:?}: expected entry {index} to report ({status:?}, {error:?}), got {:?}",
                row.case,
                results[index]
            );
            assert_eq!(
                !results[index].1.is_empty(),
                *status == "SUCCESS",
                "case {:?}: only an entry SES took answers a MessageId, got {:?}",
                row.case,
                results[index]
            );
        }
        assert_eq!(
            ses.charged().await,
            row.charged,
            "case {:?}: expected the quota to be charged for the recipients SES took",
            row.case
        );
    }
}

/// One row of the settled table: entries that between them name no mailbox, and the
/// `(Status, Error)` each one's result reports.
struct Settled {
    case: &'static str,
    entries: fn() -> Vec<Value>,
    expected: fn() -> Vec<(&'static str, String)>,
}

#[tokio::test]
async fn a_call_naming_no_mailbox_at_all_is_still_settled_on_its_entries() {
    // The boundary of the rule above, and the counter-case that keeps the gates from
    // swallowing it: entries that NAME no mailbox — a destination addressing nobody, and one
    // whose recipient names no mailbox — ask SES to mail nobody, so the call is settled on
    // their results even from an identity the account has not verified.
    let rows: &[Settled] = &[
        Settled {
            case: "one entry addressing nobody",
            entries: || vec![json!({"Destination": {"ToAddresses": []}})],
            expected: || vec![("INVALID_PARAMETER", EMPTY_DESTINATION.to_string())],
        },
        Settled {
            case: "an entry addressing nobody beside one whose recipient names no mailbox",
            entries: || {
                vec![
                    json!({"Destination": {}}),
                    to_entry(vec!["not-an-address".to_string()]),
                ]
            },
            expected: || {
                vec![
                    ("INVALID_PARAMETER", EMPTY_DESTINATION.to_string()),
                    // `send_validation::address_defect`: a value carrying no `@` names no
                    // mailbox, so there is no identity for the check to weigh.
                    ("INVALID_PARAMETER", "Missing final '@domain'".to_string()),
                ]
            },
        },
    ];

    for Settled {
        case,
        entries,
        expected,
    } in rows
    {
        let ses = seeded().await;
        let reply = ses.send_bulk(STRANGER, entries()).await;
        assert_eq!(
            reply.status,
            200,
            "case {case:?}: expected the call to be settled on its entries, got {} {:?} ({})",
            reply.status,
            reply.body,
            reply.message()
        );
        let results = reply.results();
        let expected = expected();
        assert_eq!(
            results.len(),
            expected.len(),
            "case {case:?}: expected one result per entry, got {results:?}"
        );
        for (index, (status, error)) in expected.iter().enumerate() {
            assert_eq!(
                (results[index].0.as_str(), results[index].2.as_str()),
                (*status, error.as_str()),
                "case {case:?}: expected entry {index} to report ({status:?}, {error:?}), \
                 got {:?}",
                results[index]
            );
        }
        assert_eq!(
            ses.logged_messages(),
            0,
            "case {case:?}: a settled call appends no message to the outbound log, got {}",
            ses.logged_messages()
        );
    }
}
