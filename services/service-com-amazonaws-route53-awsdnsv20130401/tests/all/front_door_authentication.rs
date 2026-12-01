// SPDX-License-Identifier: CC0-1.0

//! The FRONT DOOR of this endpoint: which requests it is the service of, and how it answers
//! a caller the emulator's one authentication layer refused — driven end to end over the
//! router with request authentication ON, the configuration the emulator serves traffic in.
//!
//! RULE: a `restXml` endpoint attributes a request to its service from the request's own
//! method and URI — the only thing that names an operation in this protocol — before anything
//! about a credential is read, and then answers a caller it could not authenticate in ITS OWN
//! error envelope, with the class AWS names for THAT failure:
//!
//! * a request that presented NO credential — neither of SigV4's two presentations — never
//!   named a caller to look up, and is `MissingAuthenticationToken`, the one class that sends
//!   a client to credential DISCOVERY rather than to key validity;
//! * a credential the emulator will not resolve is `InvalidClientTokenId`, the class an SDK's
//!   credential-refresh path keys on;
//! * only a credential that DOES resolve, whose signature does not verify under its secret, is
//!   `SignatureDoesNotMatch`.
//!
//! Each is HTTP 403 in this service's `<ErrorResponse>` envelope — `Type`, `Code`, `Message`
//! and the `RequestId` beside them — labelled with the media type this service states its XML
//! documents as. The sentences are read from the modules that own them
//! (`service_common::authentication_refusal`, `service_common::sigv4_presentation`): the
//! wording belongs to the whole tree and only the codes are this endpoint's.
//!
//! Attributing a request is not a door and opens no surface: a request claimed by its route is
//! still refused unless its signature verifies, and a valid credential presented in EITHER
//! SigV4 scheme — the `Authorization` header a signing client writes, and the query string a
//! presigned URL carries — is served.
//!
//! The rows differ along what the rule generalises over: the OPERATION and the method addressed
//! (a zone read, its `rrset` sub-resource, two collection reads, a create), whether the
//! addressed resource exists at all, HOW the request is addressed (this service's endpoint
//! host, and the emulator's own loopback address, which names no service), and WHAT it
//! presented (nothing, another `Authorization` scheme, a key that was never issued, a key
//! signed under the wrong secret, the account's own credential in each presentation).

use std::sync::Arc;
use std::time::SystemTime;

use emulator_server::request_authentication::{presign_url, PresignTarget, SigV4Authenticator};
use service_common::authentication_refusal::{
    SIGNATURE_MISMATCH_MESSAGE, UNRESOLVED_CREDENTIAL_MESSAGE,
};
use service_common::sigv4_presentation::MISSING_CREDENTIAL_MESSAGE;
use smithy_server_runtime::MultiServiceRouter;

use super::hosted_zone_records::create_zone_body;

/// The signing name this endpoint verifies a signature for, and the Region a Route 53 call is
/// signed in — the one its endpoint rules resolve for this global service.
const SIGNING_NAME: &str = "route53";
const REGION: &str = "us-east-1";

/// This service's endpoint host, which names the service a request is for, and the emulator's
/// own address, which names no service at all: the two ways a client reaches this endpoint.
const SERVICE_HOST: &str = "route53.amazonaws.com";
const LOOPBACK_HOST: &str = "127.0.0.1:9297";

/// The three codes this endpoint answers the three authentication failures with
/// (`crate::service::authentication_refusal`).
const MISSING_CREDENTIAL_CODE: &str = "MissingAuthenticationToken";
const UNRESOLVED_CREDENTIAL_CODE: &str = "InvalidClientTokenId";
const SIGNATURE_MISMATCH_CODE: &str = "SignatureDoesNotMatch";

/// The authorization denial, which no row below may be answered with: it is what a RESOLVED
/// principal gets for an action its policies do not permit, and none of these requests ever
/// named a principal whose policies could be read.
const AUTHORIZATION_DENIAL: &str = "AccessDenied";

/// The `Type` every refusal of this REST-XML envelope states for a client fault.
const SENDER: &str = "Sender";

/// The ROUTER's own refusal of a request no service claimed, which it answers in its own
/// envelope — the answer a route this model does not bind still gets.
const ROUTER_REFUSAL: &str = "UnknownService";

/// The media type this service states its XML documents as.
const STATED_MEDIA_TYPE: &str = "text/xml";

/// An access key id of the issued form that this emulator never minted.
const NEVER_ISSUED_KEY_ID: &str = "AKIAIOSFODNN7EXAMPLE";

/// A zone id of the right form that names no zone this emulator holds, so a row can show that
/// the gate decides on the credential before the resource is looked up.
const ABSENT_ZONE_ID: &str = "Z0000000000000000000";

/// The credential one request presents.
#[derive(Clone, Debug)]
struct Presented {
    access_key_id: String,
    secret_access_key: String,
}

/// A router with just this service mounted on a fresh shared engine and request authentication
/// ON, beside the account's own published credential — the one credential every row that must
/// be SERVED presents.
fn authenticating_emulator() -> (MultiServiceRouter, Presented) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(true);
    router.register_service(
        service_com_amazonaws_route53_awsdnsv20130401::EmulatedService::new(engine),
    );
    let published = SigV4Authenticator::minted_credentials()
        .expect("turning request authentication on publishes this process's keys");
    let account = Presented {
        access_key_id: published.access_key_id.clone(),
        secret_access_key: published.secret_access_key.clone(),
    };
    (router, account)
}

/// One character of `value` replaced, which is a value of exactly the issued FORM that names
/// nothing this emulator holds.
fn one_character_off(value: &str) -> String {
    let mut characters: Vec<char> = value.chars().collect();
    let middle = characters.len() / 2;
    let held = characters[middle];
    characters[middle] = if held == 'A' { 'B' } else { 'A' };
    characters.into_iter().collect()
}

/// What one exchange answered.
struct Answer {
    status: u16,
    media_type: String,
    body: String,
}

/// The text of the first `<name>…</name>` element of a document.
fn element(body: &str, name: &str) -> Option<String> {
    let open = format!("<{name}>");
    let close = format!("</{name}>");
    let start = body.find(&open)? + open.len();
    let end = body[start..].find(&close)? + start;
    Some(body[start..end].to_string())
}

/// How a request presents itself to the front door.
#[derive(Clone, Debug)]
enum Presentation {
    /// SigV4-signed in the `Authorization` header, the way a signing client writes it.
    Signed(Presented),
    /// SigV4-signed in the QUERY STRING, the way a presigned URL carries it.
    Presigned(Presented),
    /// No SigV4 presentation at all: no `Authorization` header, or one naming another
    /// authentication scheme.
    Unsigned(Option<&'static str>),
}

/// Dispatch one request to `host`, presented as `presentation` says.
async fn drive(
    router: &MultiServiceRouter,
    host: &str,
    method: &str,
    path: &str,
    body: &str,
    presentation: &Presentation,
) -> Answer {
    let uri = match presentation {
        Presentation::Presigned(credential) => presign_url(
            &PresignTarget {
                endpoint: &format!("https://{host}"),
                method,
                signing_name: SIGNING_NAME,
                region: REGION,
                path,
                query: &[],
                headers: &[],
            },
            &credential.access_key_id,
            &credential.secret_access_key,
            SystemTime::now(),
            300,
        )
        .expect("the presigned URL signs"),
        _ => format!("https://{host}{path}"),
    };
    let mut builder = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", host)
        .header("content-type", "application/xml");
    if let Presentation::Unsigned(Some(scheme)) = presentation {
        builder = builder.header("authorization", *scheme);
    }
    let mut request = builder
        .body(body.as_bytes().to_vec())
        .expect("a well-formed request");
    if let Presentation::Signed(credential) = presentation {
        service_common::in_process_sigv4::sign_in_process_request_as(
            &mut request,
            SIGNING_NAME,
            REGION,
            &credential.access_key_id,
            &credential.secret_access_key,
        )
        .await
        .expect("the request signs");
    }
    let (parts, payload) = request.into_parts();
    let response = router
        .dispatch(http::Request::from_parts(parts, bytes::Bytes::from(payload)))
        .await;
    Answer {
        status: response.status().as_u16(),
        media_type: response
            .headers()
            .get("content-type")
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_string(),
        body: String::from_utf8_lossy(response.body()).to_string(),
    }
}

/// Create one hosted zone with the account's own credential and answer the id it was given.
async fn given_zone(router: &MultiServiceRouter, account: &Presented, name: &str) -> String {
    let answer = drive(
        router,
        SERVICE_HOST,
        "POST",
        "/2013-04-01/hostedzone",
        &create_zone_body(name, "front-door-suite", ""),
        &Presentation::Signed(account.clone()),
    )
    .await;
    assert_eq!(
        answer.status, 201,
        "setup: CreateHostedZone must be served, got {} with {}",
        answer.status, answer.body
    );
    let id = element(&answer.body, "Id").expect("the created zone names its id");
    id.rsplit('/')
        .next()
        .expect("a zone id has a last segment")
        .to_string()
}

/// What one row owes.
#[derive(Clone, Copy)]
enum Owed {
    /// Refused by the front door with this class and AWS's fixed sentence for it.
    Refused(&'static str, &'static str),
    /// Served, reporting a value at this element.
    Served(&'static str),
    /// Claimed by nobody: no credential names a service and this model binds no route for the
    /// request, so the router's own "no such service" refusal is the honest answer.
    Unclaimed,
}

/// One row: what is addressed, how, and what it owes.
struct Row {
    case: &'static str,
    host: &'static str,
    method: &'static str,
    path: String,
    body: String,
    presentation: Presentation,
    owed: Owed,
}

/// RULE: every request this model binds a route for is attributed to this service before any
/// credential is read, and a caller the authentication layer refused is answered in this
/// service's own envelope with the class AWS names for that failure.
#[tokio::test]
async fn the_front_door_answers_each_authentication_failure_in_this_services_envelope() {
    let (router, account) = authenticating_emulator();
    let zone = given_zone(&router, &account, "front-door.example.com.").await;

    let rows = vec![
        Row {
            case: "an unsigned zone read on the emulator's own address",
            host: LOOPBACK_HOST,
            method: "GET",
            path: format!("/2013-04-01/hostedzone/{zone}"),
            body: String::new(),
            presentation: Presentation::Unsigned(None),
            owed: Owed::Refused(MISSING_CREDENTIAL_CODE, MISSING_CREDENTIAL_MESSAGE),
        },
        Row {
            // The sub-resource of the same zone: a path-based attribution that stopped at the
            // zone's own URI would leave this behind.
            case: "an unsigned record-set listing on the emulator's own address",
            host: LOOPBACK_HOST,
            method: "GET",
            path: format!("/2013-04-01/hostedzone/{zone}/rrset"),
            body: String::new(),
            presentation: Presentation::Unsigned(None),
            owed: Owed::Refused(MISSING_CREDENTIAL_CODE, MISSING_CREDENTIAL_MESSAGE),
        },
        Row {
            // A zone id of the right form that names nothing: the credential is decided
            // before the resource is looked up, so this is not the not-found answer.
            case: "an unsigned read of a zone id that names no zone",
            host: LOOPBACK_HOST,
            method: "GET",
            path: format!("/2013-04-01/hostedzone/{ABSENT_ZONE_ID}"),
            body: String::new(),
            presentation: Presentation::Unsigned(None),
            owed: Owed::Refused(MISSING_CREDENTIAL_CODE, MISSING_CREDENTIAL_MESSAGE),
        },
        Row {
            case: "an unsigned collection read",
            host: LOOPBACK_HOST,
            method: "GET",
            path: "/2013-04-01/hostedzone".to_string(),
            body: String::new(),
            presentation: Presentation::Unsigned(None),
            owed: Owed::Refused(MISSING_CREDENTIAL_CODE, MISSING_CREDENTIAL_MESSAGE),
        },
        Row {
            // Another resource family of the same URI space, so the rule is the endpoint's
            // and not one resource's.
            case: "an unsigned health-check listing",
            host: LOOPBACK_HOST,
            method: "GET",
            path: "/2013-04-01/healthcheck".to_string(),
            body: String::new(),
            presentation: Presentation::Unsigned(None),
            owed: Owed::Refused(MISSING_CREDENTIAL_CODE, MISSING_CREDENTIAL_MESSAGE),
        },
        Row {
            // A write, with a body: the method and the payload change nothing about the gate.
            case: "an unsigned create",
            host: LOOPBACK_HOST,
            method: "POST",
            path: "/2013-04-01/hostedzone".to_string(),
            body: create_zone_body("unsigned.example.com.", "front-door-unsigned", ""),
            presentation: Presentation::Unsigned(None),
            owed: Owed::Refused(MISSING_CREDENTIAL_CODE, MISSING_CREDENTIAL_MESSAGE),
        },
        Row {
            // The same request addressed to this service's own endpoint host, where the host
            // already names the service: the refusal is the same one.
            case: "an unsigned zone read on this service's endpoint host",
            host: SERVICE_HOST,
            method: "GET",
            path: format!("/2013-04-01/hostedzone/{zone}"),
            body: String::new(),
            presentation: Presentation::Unsigned(None),
            owed: Owed::Refused(MISSING_CREDENTIAL_CODE, MISSING_CREDENTIAL_MESSAGE),
        },
        Row {
            case: "an Authorization header naming another authentication scheme",
            host: LOOPBACK_HOST,
            method: "GET",
            path: format!("/2013-04-01/hostedzone/{zone}"),
            body: String::new(),
            presentation: Presentation::Unsigned(Some("Basic YWxpY2U6c2VjcmV0")),
            owed: Owed::Refused(MISSING_CREDENTIAL_CODE, MISSING_CREDENTIAL_MESSAGE),
        },
        Row {
            case: "a signature made with an access key id this emulator never issued",
            host: SERVICE_HOST,
            method: "GET",
            path: format!("/2013-04-01/hostedzone/{zone}"),
            body: String::new(),
            presentation: Presentation::Signed(Presented {
                access_key_id: NEVER_ISSUED_KEY_ID.to_string(),
                secret_access_key: account.secret_access_key.clone(),
            }),
            owed: Owed::Refused(UNRESOLVED_CREDENTIAL_CODE, UNRESOLVED_CREDENTIAL_MESSAGE),
        },
        Row {
            case: "the account's own key signed under a secret that is not its own",
            host: SERVICE_HOST,
            method: "GET",
            path: format!("/2013-04-01/hostedzone/{zone}"),
            body: String::new(),
            presentation: Presentation::Signed(Presented {
                access_key_id: account.access_key_id.clone(),
                secret_access_key: one_character_off(&account.secret_access_key),
            }),
            owed: Owed::Refused(SIGNATURE_MISMATCH_CODE, SIGNATURE_MISMATCH_MESSAGE),
        },
        Row {
            // Claiming a route is not a door: the account's own credential is served, in both
            // of SigV4's presentations and on both addresses.
            case: "the account's credential in the Authorization header",
            host: SERVICE_HOST,
            method: "GET",
            path: format!("/2013-04-01/hostedzone/{zone}"),
            body: String::new(),
            presentation: Presentation::Signed(account.clone()),
            owed: Owed::Served("Name"),
        },
        Row {
            case: "the account's credential presented in the query string",
            host: SERVICE_HOST,
            method: "GET",
            path: format!("/2013-04-01/hostedzone/{zone}"),
            body: String::new(),
            presentation: Presentation::Presigned(account.clone()),
            owed: Owed::Served("Name"),
        },
        Row {
            case: "a presigned record-set listing on the emulator's own address",
            host: LOOPBACK_HOST,
            method: "GET",
            path: format!("/2013-04-01/hostedzone/{zone}/rrset"),
            body: String::new(),
            presentation: Presentation::Presigned(account.clone()),
            owed: Owed::Served("ResourceRecordSets"),
        },
        Row {
            // As narrow as the model: a path this model binds no route for still reaches
            // nobody, so the claim cannot answer for an endpoint this service does not serve.
            case: "an unsigned request to a path this model binds no route for",
            host: LOOPBACK_HOST,
            method: "GET",
            path: "/2013-04-01/nosuchresource".to_string(),
            body: String::new(),
            presentation: Presentation::Unsigned(None),
            owed: Owed::Unclaimed,
        },
    ];

    for Row {
        case,
        host,
        method,
        path,
        body,
        presentation,
        owed,
    } in &rows
    {
        let answer = drive(&router, host, method, path, body, presentation).await;
        let (status, body) = (answer.status, answer.body.as_str());
        match owed {
            Owed::Refused(code, message) => {
                assert_eq!(
                    status, 403,
                    "case {case:?}: an authentication failure is HTTP 403, got {status} with \
                     {body:?}"
                );
                let answered = (
                    element(body, "Type").unwrap_or_default(),
                    element(body, "Code").unwrap_or_default(),
                    element(body, "Message").unwrap_or_default(),
                );
                assert_eq!(
                    (answered.0.as_str(), answered.1.as_str(), answered.2.as_str()),
                    (SENDER, *code, *message),
                    "case {case:?}: expected the REST-XML envelope to state {code} with AWS's \
                     own wording, got {body:?}"
                );
                assert_ne!(
                    answered.1.as_str(),
                    AUTHORIZATION_DENIAL,
                    "case {case:?}: an authentication failure must not be answered as an \
                     authorization denial, got {body:?}"
                );
                assert!(
                    element(body, "RequestId").is_some_and(|id| !id.is_empty()),
                    "case {case:?}: the envelope must name the request it answers, got {body:?}"
                );
                assert_eq!(
                    answer.media_type, STATED_MEDIA_TYPE,
                    "case {case:?}: expected the media type this service states its documents \
                     as, got {:?} with {body:?}",
                    answer.media_type
                );
            }
            Owed::Served(reported) => {
                assert_eq!(
                    status, 200,
                    "case {case:?}: a request carrying a credential this emulator issued must \
                     be served, got {status} with {body:?}"
                );
                assert!(
                    body.contains(&format!("<{reported}")),
                    "case {case:?}: expected the served document to report {reported}, got \
                     {body:?}"
                );
                assert_eq!(
                    answer.media_type, STATED_MEDIA_TYPE,
                    "case {case:?}: expected the media type this service states its documents \
                     as, got {:?} with {body:?}",
                    answer.media_type
                );
            }
            Owed::Unclaimed => {
                assert_eq!(
                    status, 404,
                    "case {case:?}: a request no model binds a route for reaches nobody, got \
                     {status} with {body:?}"
                );
                // The ROUTER's own refusal, in its own envelope: the positive signal that
                // nobody claimed the request, so this row cannot pass on a 404 this service
                // answered for a route it does not bind.
                assert!(
                    body.contains(ROUTER_REFUSAL),
                    "case {case:?}: expected the router's own {ROUTER_REFUSAL} refusal, got \
                     {body:?}"
                );
                assert!(
                    element(body, "Code").is_none(),
                    "case {case:?}: this service must not answer for a route it does not bind, \
                     got {body:?}"
                );
            }
        }
    }
}
