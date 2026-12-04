// SPDX-License-Identifier: CC0-1.0

//! `SendCustomVerificationEmail`, end to end over HTTP.
//!
//! Every case drives the real wire path — `MultiServiceRouter::dispatch` with this
//! service registered — so routing, deserialization, the handler and serialization are
//! all exercised, and what each call left behind is read back through the implemented
//! readers of the account's identities (`GetEmailIdentity`, `ListEmailIdentities`).
//!
//! The rules these cases pin:
//!
//! * The message this operation sends IS a stored custom verification email template, and
//!   "to use this operation, you must first create a custom verification email template":
//!   a `TemplateName` the account holds nothing under is refused 400
//!   `BadRequestException`, and the refusal leaves NO trace — the address it named is
//!   still one `GetEmailIdentity` answers 404 `NotFoundException` for and
//!   `ListEmailIdentities` does not report, while an identity created beside it reads and
//!   lists normally.
//! * An accepted call "adds an email address to the list of identities for your Amazon SES
//!   account in the current Amazon Web Services Region and attempts to verify it": it
//!   answers a unique `MessageId` and the address reads back as an `EMAIL_ADDRESS`
//!   identity whose verification has only been started — not yet verified for sending,
//!   exactly as `CreateEmailIdentity` records one — and is listed.
//! * Every other gate on a message of this account applies to the verification message
//!   too, and each of those refusals adds no identity either: the account's sending
//!   switch, the configuration set the request names and that set's own sending switch,
//!   an `EmailAddress` naming no mailbox, and a template whose own sender is not a
//!   verified identity.
//!
//! The tables span what the rules generalise over: several recipient addresses (differing
//! in local part, domain and sub-domain), a stored template and names the account holds
//! nothing under (differing in length and form), calls with and without a configuration
//! set, and each way the call is refused.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use service_com_amazonaws_sesv2_simpleemailservice_v2::state::ComAmazonawsSesv2SimpleemailserviceV2State;
use service_com_amazonaws_sesv2_simpleemailservice_v2::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The Region every call below is signed for, which is the Region the identities are held
/// in.
const HOME: &str = "us-east-1";

/// The template's own sender, and the domain identity that authorises it.
const SENDER: &str = "verify@senders.example.com";
const SENDER_DOMAIN: &str = "senders.example.com";

/// The stored custom verification email template, and its parts.
const TEMPLATE: &str = "welcome-verification";
const TEMPLATE_SUBJECT: &str = "Please confirm your address";
const TEMPLATE_CONTENT: &str = "<html><body>Confirm your address.</body></html>";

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

    /// A string at `pointer`, or `""` when the body carries nothing there.
    fn text(&self, pointer: &str) -> String {
        self.body
            .pointer(pointer)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }

    /// The `MessageId` an accepted send answered with, or `""`.
    fn message_id(&self) -> String {
        self.text("/MessageId")
    }

    /// The identity names a listing reported, sorted so two snapshots compare.
    fn identity_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self
            .body
            .get("EmailIdentities")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|entry| {
                entry
                    .get("IdentityName")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .collect();
        names.sort();
        names
    }
}

/// The emulated service behind its router, plus the shared engine so a case can settle
/// the verification transition the clock owes an identity.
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

    /// `SendCustomVerificationEmail` for `address` through the template `template_name`,
    /// naming `configuration_set` when there is one.
    async fn send_verification(
        &self,
        address: &str,
        template_name: &str,
        configuration_set: Option<&str>,
    ) -> Reply {
        let mut body = json!({"EmailAddress": address, "TemplateName": template_name});
        if let Some(name) = configuration_set {
            body["ConfigurationSetName"] = json!(name);
        }
        self.call(
            "POST",
            "/v2/email/outbound-custom-verification-emails",
            Some(body),
        )
        .await
    }

    /// `GetEmailIdentity`.
    async fn identity(&self, identity: &str) -> Reply {
        self.call("GET", &format!("/v2/email/identities/{identity}"), None)
            .await
    }

    /// `ListEmailIdentities`.
    async fn identities(&self) -> Reply {
        self.call("POST", "/v2/email/list-identities", Some(json!({})))
            .await
    }

    /// `CreateEmailIdentity`.
    async fn create_identity(&self, identity: &str) -> Reply {
        self.call(
            "POST",
            "/v2/email/identities",
            Some(json!({"EmailIdentity": identity})),
        )
        .await
    }

    /// `CreateCustomVerificationEmailTemplate`, whose sender has to be a verified
    /// identity of the account.
    async fn create_template(&self, name: &str, from: &str) -> Reply {
        self.call(
            "POST",
            "/v2/email/custom-verification-email-templates",
            Some(json!({
                "TemplateName": name,
                "FromEmailAddress": from,
                "TemplateSubject": TEMPLATE_SUBJECT,
                "TemplateContent": TEMPLATE_CONTENT,
                "SuccessRedirectionURL": "https://example.com/verified",
                "FailureRedirectionURL": "https://example.com/failed",
            })),
        )
        .await
    }

    /// `CreateConfigurationSet`.
    async fn create_configuration_set(&self, name: &str) -> Reply {
        self.call(
            "POST",
            "/v2/email/configuration-sets",
            Some(json!({"ConfigurationSetName": name})),
        )
        .await
    }

    /// `PutConfigurationSetSendingOptions`.
    async fn set_configuration_set_sending(&self, name: &str, enabled: bool) -> Reply {
        self.call(
            "PUT",
            &format!("/v2/email/configuration-sets/{name}/sending"),
            Some(json!({"SendingEnabled": enabled})),
        )
        .await
    }

    /// `PutAccountSendingAttributes`.
    async fn set_account_sending(&self, enabled: bool) -> Reply {
        self.call(
            "PUT",
            "/v2/email/account/sending",
            Some(json!({"SendingEnabled": enabled})),
        )
        .await
    }

    /// `DeleteEmailIdentity`.
    async fn delete_identity(&self, identity: &str) -> Reply {
        self.call("DELETE", &format!("/v2/email/identities/{identity}"), None)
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

    /// How many messages the account's outbound log holds, so a refusal can be shown to
    /// have sent nothing.
    fn logged_messages(&self) -> usize {
        let state = self
            .engine
            .state::<ComAmazonawsSesv2SimpleemailserviceV2State>();
        let store = state.lock();
        store.sent_messages.len()
    }
}

/// A service holding the verified sender's domain identity and the stored custom
/// verification email template.
async fn seeded() -> Ses {
    let ses = Ses::new();
    let identity = ses.create_identity(SENDER_DOMAIN).await;
    assert_eq!(
        identity.status, 200,
        "the sender's domain identity must be created, got {} {:?}",
        identity.status, identity.body
    );
    ses.settle_identities();
    let template = ses.create_template(TEMPLATE, SENDER).await;
    assert_eq!(
        template.status, 200,
        "the custom verification email template must be created, got {} {:?}",
        template.status, template.body
    );
    ses
}

/// The sentence this service answers for an email identity the account does not hold, on
/// the reads that quote the identity
/// (`service_com_amazonaws_sesv2_simpleemailservice_v2::state::email_identity_not_found`).
fn identity_not_found(identity: &str) -> String {
    format!("Email identity <{identity}> does not exist.")
}

/// The sentence this service states the absence of a custom verification email template
/// with
/// (`service_com_amazonaws_sesv2_simpleemailservice_v2::state::custom_verification_email_template_not_found`).
fn template_not_found(name: &str) -> String {
    format!("Custom verification email template <{name}> does not exist")
}

/// The recipients the cases verify: they differ in local part, in domain and in
/// sub-domain, so the rule is exercised over addresses rather than over one.
const RECIPIENTS: &[&str] = &[
    "new.reader@example.net",
    "someone.tagged@mail.example.org",
    "a@deep.sub.domain.example.com",
];

/// RULE: a `TemplateName` the account holds no custom verification email template under
/// leaves this operation nothing to send, so the call is refused 400 `BadRequestException`
/// and adds no identity: the address it named is still unknown to every read of the
/// account's identities, and nothing is logged as sent.
#[tokio::test]
async fn an_unknown_template_is_refused_and_creates_no_identity() {
    // The names the account holds nothing under differ in form and length; the stored
    // template's own name is NOT among them, so a case cannot pass by refusing everything.
    let unknown: &[&str] = &[
        "x",
        "never-created",
        "welcome-verification-2",
        "A-Very-Long-Template-Name-That-Nothing-Created-0123456789",
    ];

    for recipient in RECIPIENTS {
        for name in unknown {
            for configuration_set in [None, Some("verification-set")] {
                let case = format!("{recipient} / {name} / set {configuration_set:?}");
                let ses = seeded().await;
                if let Some(set_name) = configuration_set {
                    let created = ses.create_configuration_set(set_name).await;
                    assert_eq!(
                        created.status, 200,
                        "case {case:?}: the set must be created, got {} {:?}",
                        created.status, created.body
                    );
                }
                // An identity created beside the refused one, which must read and list
                // normally afterwards: the refusal is about the address it named alone.
                let neighbour = "neighbour@example.net";
                let created = ses.create_identity(neighbour).await;
                assert_eq!(
                    created.status, 200,
                    "case {case:?}: the neighbouring identity must be created, got {} {:?}",
                    created.status, created.body
                );

                let reply = ses
                    .send_verification(recipient, name, configuration_set)
                    .await;
                assert_eq!(
                    (reply.status, reply.error_code().as_str()),
                    (400, "BadRequestException"),
                    "case {case:?}: expected the operation's input error, got {} {:?}",
                    reply.status,
                    reply.body
                );
                assert_eq!(
                    reply.message(),
                    template_not_found(name),
                    "case {case:?}: expected the sentence naming the absent template, got {:?}",
                    reply.message()
                );
                assert!(
                    reply.message_id().is_empty(),
                    "case {case:?}: a refused send answers no MessageId, got {:?}",
                    reply.message_id()
                );

                // The refused send left no trace: the recipient is not an identity.
                let read = ses.identity(recipient).await;
                assert_eq!(
                    (read.status, read.error_code().as_str()),
                    (404, "NotFoundException"),
                    "case {case:?}: expected the recipient to be unknown, got {} {:?}",
                    read.status,
                    read.body
                );
                assert_eq!(
                    read.message(),
                    identity_not_found(recipient),
                    "case {case:?}: expected the sentence naming the absent identity, got {:?}",
                    read.message()
                );
                let listed = ses.identities().await;
                assert_eq!(
                    listed.status, 200,
                    "case {case:?}: the listing must be served, got {} {:?}",
                    listed.status, listed.body
                );
                let names = listed.identity_names();
                assert_eq!(
                    names,
                    vec![neighbour.to_string(), SENDER_DOMAIN.to_string()],
                    "case {case:?}: expected only the identities that were created, got {names:?}"
                );
                // The identity created beside it reads normally.
                let neighbour_read = ses.identity(neighbour).await;
                assert_eq!(
                    neighbour_read.status, 200,
                    "case {case:?}: the neighbouring identity must read back, got {} {:?}",
                    neighbour_read.status, neighbour_read.body
                );
                let logged = ses.logged_messages();
                assert_eq!(
                    logged, 0,
                    "case {case:?}: a refused send logs no message, got {logged}"
                );
            }
        }
    }
}

/// RULE: an accepted call sends the stored template and adds the address to the account's
/// identities with its verification only started, so it answers a unique `MessageId` and
/// the address reads back as an unverified `EMAIL_ADDRESS` identity and is listed.
#[tokio::test]
async fn an_accepted_send_records_the_recipient_as_an_unverified_identity() {
    let ses = seeded().await;
    let set_name = "verification-set";
    let created = ses.create_configuration_set(set_name).await;
    assert_eq!(
        created.status, 200,
        "the set must be created, got {} {:?}",
        created.status, created.body
    );

    let mut minted: Vec<String> = Vec::new();
    for (index, recipient) in RECIPIENTS.iter().enumerate() {
        // Half the cases name a configuration set to send through and half name none:
        // both are served, and the identity is recorded either way.
        let configuration_set = (index % 2 == 0).then_some(set_name);
        let case = format!("{recipient} / set {configuration_set:?}");

        let reply = ses
            .send_verification(recipient, TEMPLATE, configuration_set)
            .await;
        assert_eq!(
            reply.status, 200,
            "case {case:?}: expected the send to be accepted, got {} {:?}",
            reply.status, reply.body
        );
        let message_id = reply.message_id();
        assert!(
            !message_id.is_empty(),
            "case {case:?}: expected a minted MessageId, got {:?}",
            reply.body
        );
        assert!(
            !minted.contains(&message_id),
            "case {case:?}: every accepted send answers its own MessageId, got {message_id:?} \
             again among {minted:?}"
        );
        minted.push(message_id);

        // The address is now an identity of the account, with its verification only
        // started: not a sender yet.
        let read = ses.identity(recipient).await;
        assert_eq!(
            read.status, 200,
            "case {case:?}: expected the recipient to read back as an identity, got {} {:?}",
            read.status, read.body
        );
        assert_eq!(
            read.text("/IdentityType"),
            "EMAIL_ADDRESS",
            "case {case:?}: expected an email-address identity, got {:?}",
            read.body.get("IdentityType")
        );
        assert_eq!(
            read.body.get("VerifiedForSendingStatus"),
            Some(&json!(false)),
            "case {case:?}: a verification only started is not verified for sending, got {:?}",
            read.body.get("VerifiedForSendingStatus")
        );
        assert_eq!(
            read.text("/VerificationStatus"),
            "PENDING",
            "case {case:?}: expected the verification to be pending, got {:?}",
            read.body.get("VerificationStatus")
        );

        let listed = ses.identities().await;
        let names = listed.identity_names();
        assert!(
            names.contains(&(*recipient).to_string()),
            "case {case:?}: expected the recipient to be listed, got {names:?}"
        );
    }

    // Every recipient the cases verified is an identity of the account, beside the
    // sender's domain.
    let mut expected: Vec<String> = RECIPIENTS.iter().map(|name| (*name).to_string()).collect();
    expected.push(SENDER_DOMAIN.to_string());
    expected.sort();
    let names = ses.identities().await.identity_names();
    assert_eq!(
        names, expected,
        "expected every verified address to be an identity, got {names:?}"
    );
    let logged = ses.logged_messages();
    assert_eq!(
        logged,
        RECIPIENTS.len(),
        "expected one logged message per accepted send, got {logged}"
    );
}

/// What a refusal case sets up before it calls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Refusal {
    /// The account's own sending switch is off.
    AccountSendingOff,
    /// The request names a configuration set nothing created.
    ConfigurationSetMissing,
    /// The request names a configuration set whose own sending switch is off.
    ConfigurationSetSendingOff,
    /// The `EmailAddress` names no mailbox at all.
    AddressNamesNoMailbox,
    /// The stored template's own sender is no longer a verified identity.
    TemplateSenderUnverified,
}

/// RULE: every gate on a message of this account applies to the verification message too,
/// and each of those refusals adds no identity and logs no message.
#[tokio::test]
async fn every_refusal_of_the_verification_message_leaves_no_identity_behind() {
    let recipient = RECIPIENTS[0];
    let cases: &[(Refusal, u16, &str, String)] = &[
        (
            Refusal::AccountSendingOff,
            400,
            "SendingPausedException",
            "The message can't be sent because the account's ability to send email is \
             currently paused."
                .to_string(),
        ),
        (
            Refusal::ConfigurationSetMissing,
            404,
            "NotFoundException",
            "Configuration set <no-such-set> does not exist.".to_string(),
        ),
        (
            Refusal::ConfigurationSetSendingOff,
            400,
            "SendingPausedException",
            "Sending is paused for configuration set stopped-set".to_string(),
        ),
        (
            Refusal::AddressNamesNoMailbox,
            400,
            "BadRequestException",
            // `send_validation::address_defect`: a value carrying no `@` has no domain
            // for the mailbox it names.
            "Missing final '@domain'".to_string(),
        ),
        (
            Refusal::TemplateSenderUnverified,
            400,
            "MessageRejected",
            format!(
                "Email address is not verified. The following identities failed the check in \
                 region {}: {SENDER}",
                HOME.to_uppercase()
            ),
        ),
    ];

    for (refusal, status, code, sentence) in cases {
        let case = format!("{refusal:?}");
        let ses = seeded().await;
        let mut address = recipient.to_string();
        let mut configuration_set: Option<&str> = None;
        match refusal {
            Refusal::AccountSendingOff => {
                let paused = ses.set_account_sending(false).await;
                assert_eq!(
                    paused.status, 200,
                    "case {case:?}: the account's sending must be switched off, got {} {:?}",
                    paused.status, paused.body
                );
            }
            Refusal::ConfigurationSetMissing => configuration_set = Some("no-such-set"),
            Refusal::ConfigurationSetSendingOff => {
                let created = ses.create_configuration_set("stopped-set").await;
                assert_eq!(
                    created.status, 200,
                    "case {case:?}: the set must be created, got {} {:?}",
                    created.status, created.body
                );
                let paused = ses
                    .set_configuration_set_sending("stopped-set", false)
                    .await;
                assert_eq!(
                    paused.status, 200,
                    "case {case:?}: the set's sending must be switched off, got {} {:?}",
                    paused.status, paused.body
                );
                configuration_set = Some("stopped-set");
            }
            Refusal::AddressNamesNoMailbox => address = "not-an-address".to_string(),
            Refusal::TemplateSenderUnverified => {
                // The identity that authorised the template's sender is deleted, so the
                // address the stored template sends FROM is no longer verified.
                let deleted = ses.delete_identity(SENDER_DOMAIN).await;
                assert_eq!(
                    deleted.status, 200,
                    "case {case:?}: the sender's identity must be deleted, got {} {:?}",
                    deleted.status, deleted.body
                );
            }
        }

        let reply = ses
            .send_verification(&address, TEMPLATE, configuration_set)
            .await;
        assert_eq!(
            (reply.status, reply.error_code().as_str()),
            (*status, *code),
            "case {case:?}: expected {status} {code}, got {} {:?}",
            reply.status,
            reply.body
        );
        assert_eq!(
            &reply.message(),
            sentence,
            "case {case:?}: expected the refusal naming what stopped the send, got {:?}",
            reply.message()
        );
        let read = ses.identity(&address).await;
        assert_eq!(
            (read.status, read.error_code().as_str()),
            (404, "NotFoundException"),
            "case {case:?}: a refused send records no identity, got {} {:?}",
            read.status,
            read.body
        );
        let logged = ses.logged_messages();
        assert_eq!(
            logged, 0,
            "case {case:?}: a refused send logs no message, got {logged}"
        );
    }
}
