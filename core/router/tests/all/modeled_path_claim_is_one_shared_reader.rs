// SPDX-License-Identifier: CC0-1.0

//! The ONE reading of "does this request's first URI path segment belong to my model",
//! driven through an operation of each service that used to carry its own copy of it.
//!
//! The rule both copies implemented, and which `service_common::claims_modeled_path` is
//! now the single home of: a service claims a request whose FIRST URI path segment is one
//! of the segments its own model publishes, compared as exact segment equality — with the
//! framework's root sentinel standing for the root path a protocol posts every operation
//! to, so a service whose published segments do not include it does not claim `/`.
//!
//! Two services exercise the two branches of that one reading over one router:
//!
//! * the AWS Signer DATA plane (`restJson1`, endpoint `data-signer`), whose model
//!   publishes the LITERAL segment of its one route, `GET /revocations`
//!   (`smithy_query(query="operation", operation="GetRevocationStatus",
//!   model_path="services/service-com-amazonaws-signerdata-signerdataplane/smithy-model/com-amazonaws-signerdata-signerdataplane.json")`);
//! * the classic email API (`awsQuery`, endpoint `email`), which publishes the ROOT
//!   sentinel instead, because every one of its operations is a `POST /` naming itself in
//!   the `Action` form field.
//!
//! So each row is the same question asked of a different published segment list: a request
//! on a segment the service's own model publishes is SERVED by it, and one that names the
//! service's endpoint on a segment it does not publish is claimed by nobody and reaches
//! the router's own `404 UnknownService` — never a peer's answer for an endpoint it does
//! not serve.
//!
//! Only these three services are mounted: the question is which segments each one
//! publishes, and a peer sharing either ROUTE KEY would answer for its own path space
//! instead of leaving the unpublished rows unclaimed. The AWS Signer CONTROL plane is
//! mounted beside them because it OWNS the revocation records the data plane's one route
//! reports — the data plane holds none of its own, so a `/revocations` read on an engine
//! that service is not mounted on cannot report those records at all and answers the
//! modelled server error instead of being served. It is mounted on the same engine, the
//! way `core/router/src/lib.rs` mounts the pair, and it claims only the route key of its
//! own endpoint (`signer`), so every row below is signed for an endpoint it does not
//! claim and the claims the rows assert are untouched. What either endpoint ANSWERS
//! beyond being served is its own suite's subject
//! (`all/signer_data_plane_endpoint_claim.rs`, `all/ses_family_signing_name_routing.rs`).
//!
//! The request builders here are this suite's own rather than the Signer claim suite's:
//! that suite's helpers are private to it, and this change — a refactor that must leave
//! every response and every existing test byte-identical — edits no existing suite to
//! widen them.

use std::sync::Arc;

use smithy_server_runtime::MultiServiceRouter;

/// The Region every row signs for and addresses.
const REGION: &str = "us-east-1";

/// The data plane's own endpoint prefix, as its model gives it (`endpointPrefix:
/// data-signer`).
const DATA_SIGNER_KEY: &str = "data-signer";

/// The classic email API's SigV4 signing name (`sigv4Name: ses`).
const EMAIL_SIGNING_NAME: &str = "ses";

/// That API's version, which an `awsQuery` body carries beside its `Action`
/// (`smithy_query(query="service_info")`: version 2010-12-01).
const EMAIL_API_VERSION: &str = "2010-12-01";

/// The two answers the ROUTER itself produces, neither of them in any AWS model: no
/// service claimed the request, or several did.
const UNKNOWN_SERVICE: &str = "UnknownService";
const AMBIGUOUS_SERVICE: &str = "AmbiguousService";

/// A platform id inside `PlatformId`'s own pattern (`^[a-zA-Z0-9_-]+$`).
const PLATFORM_ID: &str = "Notation-OCI-SHA384-ECDSA";

/// The instant the revocation read's `signatureTimestamp` names, in the RFC 3339 form an
/// `@httpQuery`-bound timestamp travels in.
const SIGNATURE_TIMESTAMP: &str = "2023-11-14T22:13:20Z";

/// What the one service that owns a row's path space must answer, or that nobody owns it.
enum Expected {
    /// Served, 200, carrying the operation's OWN answer — so the row proves the claim
    /// reached a handler and not just a seam.
    Served {
        /// Substrings of that answer (an XML element the `awsQuery` envelope carries).
        contains: &'static [&'static str],
        /// A member of a JSON answer that must be a LIST, read structurally rather than
        /// as text so an error body echoing the member name cannot satisfy the row.
        list_member: Option<&'static str>,
    },
    /// Claimed by nobody: the router's own `404 UnknownService`.
    Unclaimed,
}

/// One row: the case, the endpoint host, the method, the path (and query), the
/// `Content-Type`, the body, the signing name the credential scope names, and what must
/// come back.
struct Row {
    case: &'static str,
    endpoint_prefix: &'static str,
    method: &'static str,
    path_and_query: String,
    content_type: Option<&'static str>,
    body: String,
    signing_name: &'static str,
    expected: Expected,
}

/// The endpoint host of the service `endpoint_prefix` names.
fn host(endpoint_prefix: &str) -> String {
    format!("{endpoint_prefix}.{REGION}.amazonaws.com")
}

/// A SigV4 `Authorization` header whose credential scope names `signing_name` — the
/// signal the router resolves a routing key from. The signature verifies against nothing
/// and nothing checks it: this router runs with request authentication off.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}/aws4_request, \
         SignedHeaders=host, Signature=not-verified"
    )
}

/// The `GET /revocations` query string: every one of the five `@required` `@httpQuery`
/// members of `GetRevocationStatus`. The ARNs are this emulator's own account's and name
/// no stored resource — nothing of a claim decision, and nothing of an empty revocation
/// registry's answer, reads one back.
fn revocations_query() -> String {
    format!(
        "/revocations?signatureTimestamp={SIGNATURE_TIMESTAMP}&platformId={PLATFORM_ID}\
         &profileVersionArn={}&jobArn={}&certificateHashes={}",
        engine::emulator_arn(
            "signer",
            REGION,
            "/signing-profiles/Shared_Reader_Probe/v1"
        ),
        engine::emulator_arn("signer", REGION, "/signing-jobs/shared-reader-probe"),
        "ab".repeat(96),
    )
}

/// An `awsQuery` request body: the `Action` form field that protocol routes on, and the
/// API version beside it.
fn query_body(action: &str) -> String {
    format!("Action={action}&Version={EMAIL_API_VERSION}")
}

/// The rows, spanning what the rule generalises over: which published segment list decides
/// the claim (a literal segment, the root sentinel), which service's operation is reached,
/// and whether the request's first segment is one that list carries — including each
/// service's request on the OTHER one's kind of segment.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the data plane on the literal segment its model publishes",
            endpoint_prefix: DATA_SIGNER_KEY,
            method: "GET",
            path_and_query: revocations_query(),
            content_type: None,
            body: String::new(),
            signing_name: DATA_SIGNER_KEY,
            // Nothing is revoked in these records, and the model documents the list as
            // "Empty if no revocations found" — the member is there either way.
            expected: Expected::Served {
                contains: &[],
                list_member: Some("revokedEntities"),
            },
        },
        Row {
            case: "the data plane's endpoint on a segment its model does not publish",
            endpoint_prefix: DATA_SIGNER_KEY,
            method: "GET",
            path_and_query: "/signing-profiles/Shared_Reader_Probe".to_string(),
            content_type: None,
            body: String::new(),
            signing_name: DATA_SIGNER_KEY,
            expected: Expected::Unclaimed,
        },
        Row {
            // The root sentinel is NOT among the data plane's published segments, so the
            // root path is not its either.
            case: "the data plane's endpoint on the root path",
            endpoint_prefix: DATA_SIGNER_KEY,
            method: "POST",
            path_and_query: "/".to_string(),
            content_type: Some("application/x-www-form-urlencoded"),
            body: query_body("GetRevocationStatus"),
            signing_name: DATA_SIGNER_KEY,
            expected: Expected::Unclaimed,
        },
        Row {
            // The other branch of the same reading: this service publishes the root
            // sentinel, and a path with no non-empty first segment is what it stands for.
            case: "the classic email API on the root path its wire form posts to",
            endpoint_prefix: "email",
            method: "POST",
            path_and_query: "/".to_string(),
            content_type: Some("application/x-www-form-urlencoded"),
            body: query_body("GetSendQuota"),
            signing_name: EMAIL_SIGNING_NAME,
            expected: Expected::Served {
                contains: &["<GetSendQuotaResult>", "MaxSendRate"],
                list_member: None,
            },
        },
        Row {
            case: "the classic email API's endpoint on a segment it does not publish",
            endpoint_prefix: "email",
            method: "POST",
            path_and_query: "/v1/email/identities".to_string(),
            content_type: Some("application/json"),
            body: "{}".to_string(),
            signing_name: EMAIL_SIGNING_NAME,
            expected: Expected::Unclaimed,
        },
    ]
}

/// The services, over ONE engine, the way `core/router/src/lib.rs` mounts them.
fn router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // These rows exercise claiming and handler behaviour, not SigV4.
    router.set_request_authentication(false);
    // The owner of the revocation records the data plane's one route reports (see the
    // module docs): it claims only its own endpoint's route key, so it claims none of the
    // rows below, and with it on the engine the served row reaches the records it reports
    // rather than a store nobody wrote.
    router.register_service(
        service_com_amazonaws_signer_wallabyservice::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(
        service_com_amazonaws_signerdata_signerdataplane::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(
        service_com_amazonaws_ses_simpleemailservice::EmulatedService::new(engine),
    );
    router
}

/// RULE: one reading of the model-published first path segments decides every claim — a
/// request on a segment its service publishes is served by that service's own operation,
/// and a request naming that endpoint on a segment it does not publish is claimed by
/// nobody.
#[tokio::test]
async fn a_published_first_path_segment_is_what_a_service_claims() {
    let router = router();

    for row in rows() {
        let host = host(row.endpoint_prefix);
        let mut builder = http::Request::builder()
            .method(row.method)
            .uri(format!("https://{host}{}", row.path_and_query))
            .header("host", &host)
            .header("authorization", authorization(row.signing_name));
        if let Some(content_type) = row.content_type {
            builder = builder.header("content-type", content_type);
        }
        let request = builder
            .body(bytes::Bytes::from(row.body.clone()))
            .expect("a well-formed request");

        let response = router.dispatch(request).await;
        let status = response.status().as_u16();
        let text = String::from_utf8_lossy(response.body()).to_string();
        let case = row.case;

        assert!(
            !text.contains(AMBIGUOUS_SERVICE),
            "case {case:?}: at most one service may claim a request, got {status} with {text:?}"
        );

        match row.expected {
            Expected::Served {
                contains,
                list_member,
            } => {
                assert_eq!(
                    status, 200,
                    "case {case:?}: expected the owning service to serve it with HTTP 200, \
                     got {status} with {text:?}"
                );
                for fragment in contains {
                    assert!(
                        text.contains(fragment),
                        "case {case:?}: expected the operation's own answer to carry \
                         {fragment:?}, got {text:?}"
                    );
                }
                if let Some(member) = list_member {
                    let answer: serde_json::Value = serde_json::from_str(&text).unwrap_or_else(
                        |error| {
                            panic!(
                                "case {case:?}: expected a JSON answer ({error}), got {text:?}"
                            )
                        },
                    );
                    assert!(
                        answer.get(member).and_then(serde_json::Value::as_array).is_some(),
                        "case {case:?}: expected the operation's own answer to carry the list \
                         {member:?}, got {answer}"
                    );
                }
            }
            Expected::Unclaimed => {
                assert_eq!(
                    (status, text.contains(UNKNOWN_SERVICE)),
                    (404, true),
                    "case {case:?}: expected the router's own 404 {UNKNOWN_SERVICE}, \
                     got {status} with {text:?}"
                );
            }
        }
    }
}
