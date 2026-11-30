// SPDX-License-Identifier: CC0-1.0

//! What a `$connect` route whose `AuthorizationType` is `AWS_IAM` asks of the client opening the
//! connection, and what the one addressing of this plane that can VERIFY a credential does with
//! it.
//!
//! The rule these rows assert:
//!
//! > `Route$AuthorizationType` is "NONE for open access … AWS_IAM for using AWS IAM
//! > permissions", so the connection request of a `$connect` route that declares `AWS_IAM` is
//! > admitted only for a caller whose credential this emulator accepts: an RFC 6455 opening
//! > handshake presenting none at all is refused `403` `{"message":"Forbidden"}` — the
//! > gateway's own refusal, with nothing the route fronts reached — and one presenting a
//! > credential is past this step, verified wherever the emulator serving it verifies
//! > signatures. A `$connect` route declaring `NONE` is open access and is served with no
//! > credential at all, and an api holding no `$connect` route requires none either: the type
//! > the ROUTE declares is what decides.
//!
//! The same question the HTTP plane asks of an `AWS_IAM` route's caller
//! (`http_api_signed_invoke.rs`), asked at the handshake instead of at an invoke. What this is
//! NOT is an IAM authorization DECISION: AWS evaluates `execute-api:Invoke` for the principal
//! the credential speaks for, and this emulator evaluates no policy.
//!
//! And the rule for the OTHER addressing, the socket the api's `ApiEndpoint` announces, which
//! the core hands a byte stream rather than a request served under a context:
//!
//! > A surface this service can verify no credential at does not read one off the request:
//! > admitting because a credential is merely PRESENT would check nothing, so an unsigned
//! > handshake and one carrying a credential are answered the same way there, and which way
//! > that is follows what the emulator AS A WHOLE verifies — refused where it verifies
//! > signatures, since a surface that cannot check must not be the one that admits, and served
//! > where it verifies none, where there is no check for this surface to be the exception to.
//!
//! What a handshake this step LETS THROUGH earns here is the answer of the connection request's
//! own integration, and the `MOCK` integration every row's `$connect` route fronts reaches no
//! backend that could decide the connection, so the gateway answers `500`
//! `{"message":"Internal server error"}` (`websocket_transport_data_plane.rs` owns that rule).
//! So a `500` below means "this step let the handshake through", and is asserted for exactly
//! that.
//!
//! The rows span what the rules generalise over: the `AuthorizationType` the `$connect` route
//! declares (`AWS_IAM`, `NONE`, and no `$connect` route at all), WHERE a credential travels
//! (the `Authorization` field an SDK signs, the `X-Amz-Credential` query parameter of a
//! presigned URL), what a request carrying no AWS credential looks like (nothing at all, a
//! bearer token, a query parameter that merely begins like the presigned one), and both
//! addressings of this plane.

use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

use crate::api_lifecycle::{as_str, call, emulator, mock_integration, REGION};
use crate::websocket_connect_identity_source_socket_answer::{
    answered_at, Answered, SWITCHING_PROTOCOLS,
};
use crate::websocket_handshake_data_plane::{message, send, Answer, CLIENT_KEY};
use crate::websocket_transport_data_plane::dial_loopback;

/// The status and sentence the gateway refuses a connection request whose credential did not
/// admit it with — one class for a credential absent and one that did not authenticate, so a
/// client cannot tell which it was.
const FORBIDDEN: u16 = 403;
const FORBIDDEN_MESSAGE: &str = "Forbidden";

/// The status and sentence a handshake this step LET THROUGH earns: see the module docs.
const LET_THROUGH: u16 = 500;
const LET_THROUGH_MESSAGE: &str = "Internal server error";

/// The status this emulator's SERVICE endpoint answers a handshake every step let through,
/// which is the one answer that addressing owes an admitted upgrade: the ADDRESS of the
/// socket that completes it (`src/service/websocket.rs`).
const SWITCH_ADDRESS: u16 = 307;

/// The stage every row deploys.
const STAGE: &str = "live";

/// A SigV4 `Authorization` field, in the shape the emulator's own authenticator reads one: the
/// algorithm, a credential scope naming this plane's signing name, and a signature. The access
/// key id is this file's own and names no credential of any emulator — what these rows assert is
/// the credential the route REQUIRES, not whether a particular one verifies, which
/// `http_api_signed_invoke.rs` owns against an emulator whose authentication is on.
const SIGNED_FIELD: &str = "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20261021/eu-west-1/\
                            execute-api/aws4_request, SignedHeaders=host, Signature=00";

/// The query string of a PRESIGNED request, which carries its credential where the field above
/// would be ("X-Amz-Credential", the parameter a presigned URL names it in).
const PRESIGNED_QUERY: &str = "X-Amz-Credential=AKIDEXAMPLE%2F20261021%2Feu-west-1%2F\
                               execute-api%2Faws4_request";

/// A bearer token, which is no AWS credential however it is spelled.
const BEARER_FIELD: &str = "Bearer abc.def.ghi";

/// One api of a row: the socket its `ApiEndpoint` announces, and the host of its own default
/// `execute-api` endpoint, which is the addressing this emulator's service endpoint claims.
struct Served {
    /// `host:port` of the api's own socket.
    authority: String,
    /// `{api-id}.execute-api.{region}.amazonaws.com`.
    endpoint_host: String,
}

/// What a row's `$connect` route declares.
#[derive(Debug, Clone, Copy)]
enum Connect {
    /// A `$connect` route carrying this `AuthorizationType`.
    Declaring(&'static str),
    /// No `$connect` route at all, so nothing of the api requires a credential.
    Absent,
}

/// Create a WEBSOCKET api whose `$connect` route is as `connect` says, over a `MOCK`
/// integration, with [`STAGE`] and a deployment released to it.
///
/// Every row also carries a `$default` route, so a deployment of the api is accepted whether or
/// not it holds a `$connect` one.
async fn deploy(emulator: &MultiServiceRouter, case: &str, connect: Connect) -> Served {
    let (status, created) = call(
        emulator,
        "POST",
        "/v2/apis",
        Some(json!({
            "name": "connect-credential",
            "protocolType": "WEBSOCKET",
            "routeSelectionExpression": "$request.body.action"
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateApi must answer 201, got {created}"
    );
    let api_id = as_str(&created, "apiId");
    let announced = as_str(&created, "apiEndpoint");
    let authority = announced
        .strip_prefix("wss://")
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: a WEBSOCKET api must announce a wss:// socket, got \
                 {announced:?}"
            )
        })
        .to_string();
    let integration_id = mock_integration(emulator, case, &api_id).await;

    let mut routes = vec![json!({
        "routeKey": "$default",
        "target": format!("integrations/{integration_id}")
    })];
    if let Connect::Declaring(authorization_type) = connect {
        routes.push(json!({
            "routeKey": "$connect",
            "authorizationType": authorization_type,
            "target": format!("integrations/{integration_id}")
        }));
    }
    for body in routes {
        let (status, route) = call(
            emulator,
            "POST",
            &format!("/v2/apis/{api_id}/routes"),
            Some(body.clone()),
        )
        .await;
        assert_eq!(
            status, 201,
            "case {case:?}: CreateRoute {body} must answer 201, got {route}"
        );
        // Read back, so what the data plane decides from is the record a later caller reads.
        let route_id = as_str(&route, "routeId");
        let (status, fetched) = call(
            emulator,
            "GET",
            &format!("/v2/apis/{api_id}/routes/{route_id}"),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: GetRoute must answer 200, got {fetched}"
        );
        assert_eq!(
            fetched.get("routeKey"),
            body.get("routeKey"),
            "case {case:?}: the stored route must carry the key it was created with, got \
             {fetched}"
        );
    }

    let (status, stage) = call(
        emulator,
        "POST",
        &format!("/v2/apis/{api_id}/stages"),
        Some(json!({ "stageName": STAGE })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateStage must answer 201, got {stage}"
    );
    let (status, deployment) = call(
        emulator,
        "POST",
        &format!("/v2/apis/{api_id}/deployments"),
        Some(json!({ "stageName": STAGE })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateDeployment must answer 201, got {deployment}"
    );

    Served {
        authority,
        endpoint_host: format!("{api_id}.execute-api.{REGION}.amazonaws.com"),
    }
}

/// The RFC 6455 fields every handshake below carries, beside whatever a row adds.
fn handshake_fields() -> Vec<(&'static str, &'static str)> {
    vec![
        ("connection", "Upgrade"),
        ("upgrade", "websocket"),
        ("sec-websocket-key", CLIENT_KEY),
        ("sec-websocket-version", "13"),
    ]
}

/// The request target a handshake addresses: the stage, and the row's own query string.
fn path_of(query: &str) -> String {
    if query.is_empty() {
        format!("/{STAGE}")
    } else {
        format!("/{STAGE}?{query}")
    }
}

/// Write one opening handshake to the api's own announced socket, with the row's own fields and
/// query string, and read what it was answered with off the wire.
async fn at_the_socket(
    case: &str,
    served: &Served,
    fields: &[(&str, &str)],
    query: &str,
) -> Answered {
    let stream = dial_loopback(case, &served.authority)
        .await
        .unwrap_or_else(|error| {
            panic!(
                "case {case:?}: the announced socket {:?} must accept a connection, got {error}",
                served.authority
            )
        });
    let mut carried = handshake_fields();
    carried.extend_from_slice(fields);
    answered_at(case, stream, &served.authority, &path_of(query), &carried).await
}

/// Make the same handshake at this emulator's SERVICE endpoint, under the api's own
/// `execute-api` host, which that endpoint claims.
async fn at_the_service_endpoint(
    emulator: &MultiServiceRouter,
    served: &Served,
    fields: &[(&str, &str)],
    query: &str,
) -> Answer {
    let mut carried = handshake_fields();
    carried.extend_from_slice(fields);
    send(
        emulator,
        &served.endpoint_host,
        "GET",
        &path_of(query),
        &carried,
    )
    .await
}

/// One row: what the `$connect` route declares, what the handshake carries, and the answer the
/// credential step owes it at the addressing that can verify one.
struct Row {
    case: &'static str,
    connect: Connect,
    /// The header fields the handshake carries beyond the RFC 6455 ones.
    fields: &'static [(&'static str, &'static str)],
    /// The raw query string it carries.
    query: &'static str,
    /// The status and sentence this step owes the handshake.
    expected: (u16, &'static str),
}

const ROWS: &[Row] = &[
    Row {
        case: "an AWS_IAM $connect route reached with no credential at all",
        connect: Connect::Declaring("AWS_IAM"),
        fields: &[],
        query: "",
        expected: (FORBIDDEN, FORBIDDEN_MESSAGE),
    },
    Row {
        case: "an AWS_IAM $connect route reached with a bearer token, which is no AWS \
               credential",
        connect: Connect::Declaring("AWS_IAM"),
        fields: &[("authorization", BEARER_FIELD)],
        query: "",
        expected: (FORBIDDEN, FORBIDDEN_MESSAGE),
    },
    Row {
        case: "an AWS_IAM $connect route reached with a query parameter that only begins like \
               the presigned one",
        connect: Connect::Declaring("AWS_IAM"),
        fields: &[],
        query: "X-Amz-Credentials=1",
        expected: (FORBIDDEN, FORBIDDEN_MESSAGE),
    },
    Row {
        case: "an AWS_IAM $connect route reached with a credential in the Authorization field",
        connect: Connect::Declaring("AWS_IAM"),
        fields: &[("authorization", SIGNED_FIELD)],
        query: "",
        expected: (LET_THROUGH, LET_THROUGH_MESSAGE),
    },
    Row {
        case: "an AWS_IAM $connect route reached as a presigned URL carrying its credential in \
               the query string",
        connect: Connect::Declaring("AWS_IAM"),
        fields: &[],
        query: PRESIGNED_QUERY,
        expected: (LET_THROUGH, LET_THROUGH_MESSAGE),
    },
    Row {
        case: "a NONE $connect route, which is open access, reached with no credential",
        connect: Connect::Declaring("NONE"),
        fields: &[],
        query: "",
        expected: (LET_THROUGH, LET_THROUGH_MESSAGE),
    },
];

#[tokio::test]
async fn an_iam_connect_route_requires_a_credential_at_the_endpoint_that_can_verify_one() {
    for row in ROWS {
        let (status, sentence) = row.expected;
        let emulator = emulator();
        let served = deploy(&emulator, row.case, row.connect).await;

        // This emulator's SERVICE endpoint, which serves a handshake under a request context:
        // the credential an `AWS_IAM` route requires is asked for there, and verified through
        // that context wherever the emulator serving it verifies signatures at all.
        let answer = at_the_service_endpoint(&emulator, &served, row.fields, row.query).await;
        assert_eq!(
            answer.status, status,
            "case {:?}: expected the handshake answered {status}, got {}",
            row.case,
            answer.summary()
        );
        assert_eq!(
            message(&answer),
            sentence,
            "case {:?}: expected the {sentence:?} body, got {}",
            row.case,
            answer.summary()
        );
        assert_eq!(
            answer.accept, None,
            "case {:?}: no row here is upgraded, so the accept field is absent, got {:?}",
            row.case, answer.accept
        );
    }
}

/// One row of the unverifiable-surface table: what the handshake carries, which is what that
/// surface must NOT read a verdict off.
struct Carried {
    case: &'static str,
    fields: &'static [(&'static str, &'static str)],
    query: &'static str,
}

#[tokio::test]
async fn a_surface_that_cannot_verify_a_credential_reads_none_off_the_handshake() {
    // The api's OWN socket is handed a byte stream by the core rather than a request served
    // under a context, so no authenticator is reachable from it. What it must NOT do is admit
    // because a credential is merely PRESENT — that checks nothing — so the verdict it takes
    // for a route requiring one does not read the request at all: every row below is answered
    // the SAME way, and which way that is follows what this emulator verifies as a whole (no
    // signature anywhere: it vends no access key, so the handshake is past the step).
    let carried: &[Carried] = &[
        Carried {
            case: "no credential at all",
            fields: &[],
            query: "",
        },
        Carried {
            case: "a credential in the Authorization field",
            fields: &[("authorization", SIGNED_FIELD)],
            query: "",
        },
        Carried {
            case: "a credential in the presigned query string",
            fields: &[],
            query: PRESIGNED_QUERY,
        },
        Carried {
            case: "a bearer token, which is no AWS credential",
            fields: &[("authorization", BEARER_FIELD)],
            query: "",
        },
    ];

    let emulator = emulator();
    let mut answers: Vec<(&str, u16)> = Vec::new();
    for row in carried {
        let case = row.case;
        let served = deploy(&emulator, case, Connect::Declaring("AWS_IAM")).await;
        let answered = at_the_socket(case, &served, row.fields, row.query).await;
        assert_eq!(
            answered.status, LET_THROUGH,
            "case {case:?}: expected {LET_THROUGH} on an emulator that verifies no signature \
             anywhere, got {} with head {:?} and body {:?}",
            answered.status, answered.head, answered.body
        );
        assert_eq!(
            answered.message().as_deref(),
            Some(LET_THROUGH_MESSAGE),
            "case {case:?}: expected the body to word the answer {LET_THROUGH_MESSAGE:?}, got \
             {:?}",
            answered.body
        );
        answers.push((case, answered.status));
    }
    // The point of the table: nothing the handshake carried decided what this surface answered.
    let (first_case, first) = answers[0];
    for (case, status) in &answers[1..] {
        assert_eq!(
            *status, first,
            "case {case:?}: this surface reads no credential off the handshake, so it must \
             answer as it did for {first_case:?} ({first}), got {status}"
        );
    }
}

#[tokio::test]
async fn an_api_holding_no_connect_route_requires_no_credential() {
    // The type the ROUTE declares is what decides: with no `$connect` route the connection
    // request has nothing to refuse it, so an unsigned handshake completes on the api's own
    // socket and is answered at the service endpoint with the one answer that addressing owes
    // an admitted upgrade.
    let case = "an api with no $connect route, reached with no credential";
    let emulator = emulator();
    let served = deploy(&emulator, case, Connect::Absent).await;

    let answered = at_the_socket(case, &served, &[], "").await;
    assert_eq!(
        answered.status, SWITCHING_PROTOCOLS,
        "case {case:?}: expected the handshake completed, got {} with head {:?} and body {:?}",
        answered.status, answered.head, answered.body
    );

    let answer = at_the_service_endpoint(&emulator, &served, &[], "").await;
    assert_eq!(
        answer.status, SWITCH_ADDRESS,
        "case {case:?}: expected {SWITCH_ADDRESS} for an admitted handshake the service \
         endpoint cannot upgrade itself, got {}",
        answer.summary()
    );
    assert_ne!(
        answer.status, FORBIDDEN,
        "case {case:?}: an api holding no $connect route requires no credential, got {}",
        answer.summary()
    );
}
