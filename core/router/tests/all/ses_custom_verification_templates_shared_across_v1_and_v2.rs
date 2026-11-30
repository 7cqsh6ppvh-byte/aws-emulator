// SPDX-License-Identifier: CC0-1.0

//! ONE set of custom verification email templates behind the account's email APIs.
//!
//! The rule under test: **a custom verification email template belongs to the ACCOUNT, not to
//! the API that recorded it.** Amazon SES publishes two APIs over one such collection — the
//! classic `awsQuery` surface (`CreateCustomVerificationEmailTemplate`,
//! `GetCustomVerificationEmailTemplate`, `UpdateCustomVerificationEmailTemplate`,
//! `ListCustomVerificationEmailTemplates`, `DeleteCustomVerificationEmailTemplate`) and the v2
//! REST surface, whose operations carry those same names — so a template recorded through
//! either one is read and listed by BOTH, a second create of its name on the other surface is
//! the naming conflict it is, members replaced through one surface are reported by the other in
//! that API's own spelling of them, and a delete served on either surface removes the template
//! from both.
//!
//! The rows differ along what the rule generalises over: which surface RECORDED the template,
//! which surface REPLACED its members (and whether any did), which surface READ it back, and
//! which surface DELETED it. Every expected value is computed from what the row declares.
//!
//! Two crates have to agree for the rule to hold, so the suite lives here: a crate-local test
//! only ever sees one side of it. It needs the two services over ONE engine, with the other
//! members of the `ses` signing-name family mounted beside them — the same assembly
//! `core/router/src/lib.rs` performs — because the hand-off being asserted exists only when one
//! engine is shared, and the claim that resolves each request to one service exists only when
//! the peers are there to compete for it.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{elements, form_encode, members_of, opt_element};

/// The Region every row signs for and addresses.
const REGION: &str = "us-east-1";

/// SES v1's API version, which an `awsQuery` body carries beside its `Action`
/// (`smithy_query(query="service_info")`: version 2010-12-01).
const SES_V1_API_VERSION: &str = "2010-12-01";

/// The two routing refusals the router answers itself, which no row here may provoke:
/// `AmbiguousService` (several services claimed one request) and `UnknownService` (none did).
const ROUTER_REFUSALS: &[&str] = &["AmbiguousService", "UnknownService"];

/// The sender every row's template is written for: one mailbox identity of the account, which
/// both surfaces gate a custom verification email template's creation on.
const SENDER: &str = "verify@example.com";

/// How long the wait for the account's identity to read verified lasts, and how often it looks.
///
/// The identity's pending -> verified move is owed on the emulator's own accelerated schedule,
/// so what is waited for takes a few seconds; the deadline is only here so a failure is a
/// failure rather than a hang.
const DEADLINE: Duration = Duration::from_secs(60);
const POLL: Duration = Duration::from_millis(100);

/// Which API a call is made on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Surface {
    /// The classic `awsQuery` API.
    V1,
    /// The v2 REST API.
    V2,
}

impl Surface {
    /// The other one, which is the surface a row's hand-off is asserted through.
    fn other(self) -> Self {
        match self {
            Self::V1 => Self::V2,
            Self::V2 => Self::V1,
        }
    }

    /// Both of them, for an assertion that must hold on either API.
    fn both() -> [Self; 2] {
        [Self::V1, Self::V2]
    }
}

/// The members a create or a replacement writes, as both models carry them.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Members {
    subject: String,
    content: String,
    success_url: String,
    failure_url: String,
}

impl Members {
    /// Members derived from `mark`, so each row's values are ones no other row carries.
    fn new(mark: &str) -> Self {
        Self {
            subject: format!("Please confirm your address ({mark})"),
            content: format!("<html><body>Confirm your address, {mark}.</body></html>"),
            success_url: format!("https://example.com/ok/{mark}"),
            failure_url: format!("https://example.com/no/{mark}"),
        }
    }
}

/// One row of the shared-template table.
struct Row {
    case: &'static str,
    /// The template's name, which both APIs address it by.
    template: &'static str,
    /// The surface the create is made on.
    created_on: Surface,
    /// The surface the replacement is made on, when the row makes one.
    replaced_on: Option<Surface>,
    /// The surface the delete is served on.
    deleted_on: Surface,
}

/// The rows: every combination of recording surface and deleting surface, two of them with a
/// replacement served on one surface and two with none.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "recorded with the classic API, deleted with it",
            template: "shared-v1-v1",
            created_on: Surface::V1,
            replaced_on: None,
            deleted_on: Surface::V1,
        },
        Row {
            case: "recorded with the classic API, replaced and deleted with the v2 API",
            template: "shared-v1-v2",
            created_on: Surface::V1,
            replaced_on: Some(Surface::V2),
            deleted_on: Surface::V2,
        },
        Row {
            case: "recorded with the v2 API, replaced with it, deleted with the classic API",
            template: "shared-v2-v1",
            created_on: Surface::V2,
            replaced_on: Some(Surface::V2),
            deleted_on: Surface::V1,
        },
        Row {
            case: "recorded with the v2 API, replaced and deleted with the classic API",
            template: "shared-v2-v2",
            created_on: Surface::V2,
            replaced_on: Some(Surface::V1),
            deleted_on: Surface::V2,
        },
    ]
}

/// The services sharing the SigV4 signing name `ses`, over ONE shared engine, as
/// `core/router/src/lib.rs` mounts them.
fn router() -> MultiServiceRouter {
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

/// A SigV4 `Authorization` header whose credential scope names `ses` — the signal the router
/// resolves a routing key from. The signature itself is never checked.
fn authorization() -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/ses/aws4_request, \
         SignedHeaders=host;x-amz-date, Signature=deadbeef"
    )
}

/// One answered request: its status and its body, as text and as JSON.
struct Answer {
    status: u16,
    text: String,
    json: Value,
    /// The `x-amzn-errortype` header a restJson1 refusal names its shape in.
    error_type: String,
}

impl Answer {
    /// The modelled error code the answer names, whichever protocol carried it: the classic
    /// surface's `<Code>` element, or the v2 surface's error-type header or `__type` member.
    fn error_code(&self) -> String {
        if let Some(code) = opt_element(&self.text, "Code") {
            return code;
        }
        let raw = if self.error_type.is_empty() {
            self.json
                .get("__type")
                .and_then(Value::as_str)
                .unwrap_or_default()
        } else {
            self.error_type.as_str()
        };
        let name = raw.split('#').next_back().unwrap_or(raw);
        name.split(':').next().unwrap_or(name).to_string()
    }
}

/// Send one request, refusing at the door the two answers the ROUTER itself produces: a request
/// that reached nobody, or one several services claimed.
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
            "case {case:?}: {leg} must be served by exactly one service, got HTTP {status}: {text}"
        );
    }
    let json = serde_json::from_str(&text).unwrap_or(Value::Null);
    Answer {
        status,
        text,
        json,
        error_type,
    }
}

/// One classic-API call: `awsQuery` under the `ses` credential scope, `POST /` with the
/// operation in the `Action` form field.
async fn v1(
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

/// One v2-API call: `restJson1` under the `ses` credential scope, in the `/v2/email/…` path
/// space.
async fn v2(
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

/// Assert a call succeeded, quoting the whole answer when it did not.
fn succeeded(case: &str, leg: &str, answered: &Answer) {
    assert_eq!(
        answered.status, 200,
        "case {case:?}: {leg} expected HTTP 200, got {}: {}",
        answered.status, answered.text
    );
}

/// Record the account's one sending identity and wait until the verification the clock owes it
/// has fallen due, so both surfaces admit a template written for that sender.
///
/// The identity is a MAILBOX, which SES verifies by the recipient of the message it sends to
/// that address rather than by a record in DNS, so nothing but the clock is waited on. The wait
/// looks again until the v2 plane reports it usable as a sender; the deadline is what turns "it
/// never verifies" into a failure rather than a hang.
async fn given_a_verified_sender(router: &MultiServiceRouter) {
    let created = v2(
        router,
        "the account's sender",
        "POST",
        "/v2/email/identities",
        Some(json!({"EmailIdentity": SENDER})),
    )
    .await;
    succeeded("the account's sender", "SESv2 CreateEmailIdentity", &created);

    let deadline = Instant::now() + DEADLINE;
    loop {
        let read = v2(
            router,
            "the account's sender",
            "GET",
            &format!("/v2/email/identities/{SENDER}"),
            None,
        )
        .await;
        succeeded("the account's sender", "SESv2 GetEmailIdentity", &read);
        if read.json["VerifiedForSendingStatus"] == json!(true) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case the account's sender: {SENDER} must reach VerifiedForSendingStatus true, last \
             read {}",
            read.text
        );
        tokio::time::sleep(POLL).await;
    }
}

/// Create the template `name` with `members` on `surface`.
async fn create(
    router: &MultiServiceRouter,
    case: &str,
    surface: Surface,
    name: &str,
    members: &Members,
) -> Answer {
    match surface {
        Surface::V1 => {
            v1(
                router,
                case,
                "CreateCustomVerificationEmailTemplate",
                &[
                    ("TemplateName", name.to_string()),
                    ("FromEmailAddress", SENDER.to_string()),
                    ("TemplateSubject", members.subject.clone()),
                    ("TemplateContent", members.content.clone()),
                    ("SuccessRedirectionURL", members.success_url.clone()),
                    ("FailureRedirectionURL", members.failure_url.clone()),
                ],
            )
            .await
        }
        Surface::V2 => {
            v2(
                router,
                case,
                "POST",
                "/v2/email/custom-verification-email-templates",
                Some(json!({
                    "TemplateName": name,
                    "FromEmailAddress": SENDER,
                    "TemplateSubject": members.subject,
                    "TemplateContent": members.content,
                    "SuccessRedirectionURL": members.success_url,
                    "FailureRedirectionURL": members.failure_url,
                })),
            )
            .await
        }
    }
}

/// Replace every member of the template `name` with `members`, on `surface`.
async fn replace(
    router: &MultiServiceRouter,
    case: &str,
    surface: Surface,
    name: &str,
    members: &Members,
) -> Answer {
    match surface {
        Surface::V1 => {
            v1(
                router,
                case,
                "UpdateCustomVerificationEmailTemplate",
                &[
                    ("TemplateName", name.to_string()),
                    ("FromEmailAddress", SENDER.to_string()),
                    ("TemplateSubject", members.subject.clone()),
                    ("TemplateContent", members.content.clone()),
                    ("SuccessRedirectionURL", members.success_url.clone()),
                    ("FailureRedirectionURL", members.failure_url.clone()),
                ],
            )
            .await
        }
        Surface::V2 => {
            v2(
                router,
                case,
                "PUT",
                &format!("/v2/email/custom-verification-email-templates/{name}"),
                Some(json!({
                    "TemplateName": name,
                    "FromEmailAddress": SENDER,
                    "TemplateSubject": members.subject,
                    "TemplateContent": members.content,
                    "SuccessRedirectionURL": members.success_url,
                    "FailureRedirectionURL": members.failure_url,
                })),
            )
            .await
        }
    }
}

/// Read the template `name` on `surface`.
async fn read(
    router: &MultiServiceRouter,
    case: &str,
    surface: Surface,
    name: &str,
) -> Answer {
    match surface {
        Surface::V1 => {
            v1(
                router,
                case,
                "GetCustomVerificationEmailTemplate",
                &[("TemplateName", name.to_string())],
            )
            .await
        }
        Surface::V2 => {
            v2(
                router,
                case,
                "GET",
                &format!("/v2/email/custom-verification-email-templates/{name}"),
                None,
            )
            .await
        }
    }
}

/// Delete the template `name` on `surface`.
async fn delete(
    router: &MultiServiceRouter,
    case: &str,
    surface: Surface,
    name: &str,
) -> Answer {
    match surface {
        Surface::V1 => {
            v1(
                router,
                case,
                "DeleteCustomVerificationEmailTemplate",
                &[("TemplateName", name.to_string())],
            )
            .await
        }
        Surface::V2 => {
            v2(
                router,
                case,
                "DELETE",
                &format!("/v2/email/custom-verification-email-templates/{name}"),
                None,
            )
            .await
        }
    }
}

/// The members `surface` reports for the template `name`, read off a successful answer in that
/// API's own spelling of them. Both models spell them the same way, so the members a row wrote
/// are compared against both answers.
async fn reported(
    router: &MultiServiceRouter,
    case: &str,
    surface: Surface,
    name: &str,
) -> (String, Members) {
    let answered = read(router, case, surface, name).await;
    succeeded(case, &format!("{surface:?} GetCustomVerificationEmailTemplate"), &answered);
    match surface {
        Surface::V1 => {
            // The classic answer is XML, so a member whose value carries markup arrives
            // ESCAPED: `elements` decodes the five entities the serializer writes, which is
            // what makes the two surfaces' answers comparable at all.
            let member = |name: &str| {
                elements(&answered.text, name)
                    .into_iter()
                    .next()
                    .unwrap_or_default()
            };
            (
                member("FromEmailAddress"),
                Members {
                    subject: member("TemplateSubject"),
                    content: member("TemplateContent"),
                    success_url: member("SuccessRedirectionURL"),
                    failure_url: member("FailureRedirectionURL"),
                },
            )
        }
        Surface::V2 => {
            let member = |name: &str| {
                answered.json[name]
                    .as_str()
                    .unwrap_or_default()
                    .to_string()
            };
            (
                member("FromEmailAddress"),
                Members {
                    subject: member("TemplateSubject"),
                    content: member("TemplateContent"),
                    success_url: member("SuccessRedirectionURL"),
                    failure_url: member("FailureRedirectionURL"),
                },
            )
        }
    }
}

/// Every template name `surface` lists, in the order it reports them.
async fn listing(router: &MultiServiceRouter, case: &str, surface: Surface) -> Vec<String> {
    match surface {
        Surface::V1 => {
            let answered = v1(
                router,
                case,
                "ListCustomVerificationEmailTemplates",
                &[("MaxResults", "50".to_string())],
            )
            .await;
            succeeded(case, "SES v1 ListCustomVerificationEmailTemplates", &answered);
            let block = opt_element(&answered.text, "CustomVerificationEmailTemplates")
                .unwrap_or_default();
            members_of(&block)
                .into_iter()
                .filter_map(|member| opt_element(member, "TemplateName"))
                .collect()
        }
        Surface::V2 => {
            let answered = v2(
                router,
                case,
                "GET",
                "/v2/email/custom-verification-email-templates?PageSize=50",
                None,
            )
            .await;
            succeeded(
                case,
                "SESv2 ListCustomVerificationEmailTemplates",
                &answered,
            );
            answered.json["CustomVerificationEmailTemplates"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .iter()
                .filter_map(|entry| {
                    entry
                        .get("TemplateName")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                })
                .collect()
        }
    }
}

/// The error code `surface` names for a custom verification email template the account holds
/// nothing under.
fn absent_code(surface: Surface) -> &'static str {
    match surface {
        Surface::V1 => "CustomVerificationEmailTemplateDoesNotExist",
        Surface::V2 => "NotFoundException",
    }
}

/// The error code `surface` names for a name the account already holds a template under.
fn taken_code(surface: Surface) -> &'static str {
    match surface {
        Surface::V1 => "CustomVerificationEmailTemplateAlreadyExists",
        Surface::V2 => "AlreadyExistsException",
    }
}

#[tokio::test]
async fn a_custom_verification_email_template_belongs_to_the_account_not_to_one_api() {
    let router = router();
    given_a_verified_sender(&router).await;

    for row in rows() {
        let case = row.case;
        let written = Members::new(row.template);

        // Recorded on ONE surface…
        let created = create(&router, case, row.created_on, row.template, &written).await;
        succeeded(
            case,
            &format!("{:?} CreateCustomVerificationEmailTemplate", row.created_on),
            &created,
        );

        // …and read back on BOTH, each in its own API's spelling of the same members.
        for surface in Surface::both() {
            let (sender, members) = reported(&router, case, surface, row.template).await;
            assert_eq!(
                (sender.as_str(), &members),
                (SENDER, &written),
                "case {case:?}: expected {surface:?} to report the template as it was recorded"
            );
            let listed = listing(&router, case, surface).await;
            assert!(
                listed.iter().any(|name| name == row.template),
                "case {case:?}: expected {surface:?} to list {:?}, got {listed:?}",
                row.template
            );
        }

        // A second create of that name on the OTHER surface is the naming conflict it is, in
        // that API's own error shape, and it changes nothing.
        let other = row.created_on.other();
        let refused = create(&router, case, other, row.template, &Members::new("second")).await;
        assert_eq!(
            refused.error_code(),
            taken_code(other),
            "case {case:?}: expected {other:?} to refuse a second create of {:?}, got {}: {}",
            row.template,
            refused.status,
            refused.text
        );
        let (_, kept) = reported(&router, case, other, row.template).await;
        assert_eq!(
            kept, written,
            "case {case:?}: the refused create must leave the stored template alone"
        );

        // Members replaced through one surface are reported by both.
        let expected = match row.replaced_on {
            None => written.clone(),
            Some(surface) => {
                let replacement = Members::new(&format!("{}-replaced", row.template));
                let replaced =
                    replace(&router, case, surface, row.template, &replacement).await;
                succeeded(
                    case,
                    &format!("{surface:?} UpdateCustomVerificationEmailTemplate"),
                    &replaced,
                );
                replacement
            }
        };
        for surface in Surface::both() {
            let (_, members) = reported(&router, case, surface, row.template).await;
            assert_eq!(
                members, expected,
                "case {case:?}: expected {surface:?} to report the members the account holds"
            );
        }

        // A delete served on either surface removes the template from both: neither reads it,
        // neither lists it, and the name is free for a create again.
        let deleted = delete(&router, case, row.deleted_on, row.template).await;
        succeeded(
            case,
            &format!("{:?} DeleteCustomVerificationEmailTemplate", row.deleted_on),
            &deleted,
        );
        for surface in Surface::both() {
            let gone = read(&router, case, surface, row.template).await;
            assert_eq!(
                gone.error_code(),
                absent_code(surface),
                "case {case:?}: expected {surface:?} to report {:?} as absent, got {}: {}",
                row.template,
                gone.status,
                gone.text
            );
            let listed = listing(&router, case, surface).await;
            assert!(
                !listed.iter().any(|name| name == row.template),
                "case {case:?}: expected {surface:?} not to list the deleted {:?}, got {listed:?}",
                row.template
            );
        }
    }

    // Nothing of the four rows is left behind on either surface, which is what makes each row's
    // listing assertions about its own template.
    for surface in Surface::both() {
        let listed = listing(&router, "every row deleted", surface).await;
        assert!(
            listed.is_empty(),
            "case every row deleted: expected {surface:?} to list nothing, got {listed:?}"
        );
    }
}
