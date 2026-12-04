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
//! > handshake presenting none at all is refused `403`
//! > `{"message":"Missing Authentication Token"}` — the gateway's own refusal of a request
//! > that carried nothing to authenticate, with nothing the route fronts reached — and one
//! > presenting a credential is past this step, verified wherever the emulator serving it
//! > verifies signatures, and refused `403` `{"message":"Forbidden"}` where that credential
//! > does not admit it. A `$connect` route declaring `NONE` is open access and is served with
//! > no credential at all, and an api holding no `$connect` route requires none either: the
//! > type the ROUTE declares is what decides.
//!
//! The same question the HTTP plane asks of an `AWS_IAM` route's caller
//! (`http_api_signed_invoke.rs`), asked at the handshake instead of at an invoke. Past it, a
//! credential that authenticated is AUTHORIZED — `execute-api:Invoke` on the `$connect` route's
//! own `execute-api` ARN, for the principal that credential speaks for — which is the second
//! decision AWS takes for such a route and the subject of the last table below; every row of
//! the first tables presents a credential this account holds no record of, which is the
//! account's own published credential and holds no IAM policies.
//!
//! And the rule for the OTHER addressing, the socket the api's `ApiEndpoint` announces, which
//! the core hands a byte stream rather than a request served under a context:
//!
//! > That surface asks the SAME question of the SAME credential: it holds the handle onto the
//! > emulator the operation that opened it was given, and that handle is what the accepted
//! > credentials and the credential store are reached through, so it builds the context the
//! > verification needs from the head it read off the wire. A handshake carrying NO credential
//! > is therefore refused there exactly as it is at the service endpoint, in the same class,
//! > and one carrying a credential is past this step wherever the emulator serving it verifies
//! > signatures — the two addressings of one api cannot answer a caller differently.
//!
//! What a handshake this step LETS THROUGH earns here is the answer of the connection request's
//! own integration, and the `MOCK` integration every row's `$connect` route fronts reaches no
//! backend that could decide the connection, so the gateway answers `500`
//! `{"message":"Internal server error"}` (`websocket_transport_data_plane.rs` owns that rule).
//! So a `500` below means "this step let the handshake through", and is asserted for exactly
//! that.
//!
//! That a correctly signed handshake is ADMITTED at the announced socket, and a forged one
//! refused there, is pinned with real signatures against an emulator whose authentication is
//! on by `websocket_connect_signed_handshake.rs`; what these rows span is WHICH credential the
//! route requires at all.
//!
//! The rows span what the rules generalise over: the `AuthorizationType` the `$connect` route
//! declares (`AWS_IAM`, `NONE`, and no `$connect` route at all), WHERE a credential travels
//! (the `Authorization` field an SDK signs, the `X-Amz-Credential` query parameter of a
//! presigned URL), what a request carrying no AWS credential looks like (nothing at all, a
//! bearer token, a query parameter that merely begins like the presigned one), and both
//! addressings of this plane.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_iam_awsidentitymanagementv20100508::state as iam;
use smithy_server_runtime::MultiServiceRouter;

use crate::api_lifecycle::{as_str, call, emulator, emulator_with_engine, mock_integration, REGION};
use crate::websocket_connect_identity_source_socket_answer::{
    answered_at, Answered, SWITCHING_PROTOCOLS,
};
use crate::websocket_handshake_data_plane::{message, send, Answer, CLIENT_KEY};
use crate::websocket_transport_data_plane::dial_loopback;

/// The status the gateway refuses a connection request whose credential did not admit it
/// with, and the sentence it words a request that presented NO credential at all in — its own
/// class, told apart from the `Forbidden` a credential that did not authenticate earns, which
/// `websocket_connect_signed_handshake.rs` drives against real signatures.
const FORBIDDEN: u16 = 403;
const MISSING_TOKEN_MESSAGE: &str = "Missing Authentication Token";

/// The sentence it words a refusal of a credential that WAS presented and did not admit the
/// call — the class the authorization table below earns, told apart from the one above.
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
        expected: (FORBIDDEN, MISSING_TOKEN_MESSAGE),
    },
    Row {
        case: "an AWS_IAM $connect route reached with a bearer token, which is no AWS \
               credential",
        connect: Connect::Declaring("AWS_IAM"),
        fields: &[("authorization", BEARER_FIELD)],
        query: "",
        expected: (FORBIDDEN, MISSING_TOKEN_MESSAGE),
    },
    Row {
        case: "an AWS_IAM $connect route reached with a query parameter that only begins like \
               the presigned one",
        connect: Connect::Declaring("AWS_IAM"),
        fields: &[],
        query: "X-Amz-Credentials=1",
        expected: (FORBIDDEN, MISSING_TOKEN_MESSAGE),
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
async fn the_apis_own_socket_asks_the_same_credential_question_the_service_endpoint_does() {
    // The api's OWN socket is handed a byte stream by the core rather than a request served
    // under a context — but it holds the handle onto the emulator it was opened by, which is
    // what the accepted credentials are reached through, so it asks the credential question the
    // route declares exactly as the service endpoint does. Every row of the table above is
    // therefore answered at this addressing with the status and sentence it owes at the other.
    let emulator = emulator();
    for row in ROWS {
        let (status, sentence) = row.expected;
        let case = row.case;
        let served = deploy(&emulator, case, row.connect).await;
        let answered = at_the_socket(case, &served, row.fields, row.query).await;
        assert_eq!(
            answered.status, status,
            "case {case:?}: expected the announced socket to answer {status}, as the service \
             endpoint does, got {} with head {:?} and body {:?}",
            answered.status, answered.head, answered.body
        );
        assert_eq!(
            answered.message().as_deref(),
            Some(sentence),
            "case {case:?}: expected the body to word the answer {sentence:?}, got {:?}",
            answered.body
        );
    }
}

#[tokio::test]
async fn a_surface_that_cannot_verify_a_credential_reads_none_off_the_handshake() {
    // What a surface that can verify NOTHING must not do is admit because a credential is
    // merely PRESENT, which checks nothing. On an emulator that verifies no signature anywhere
    // — one that vends no access key, which is this emulator — there is no check for such a
    // surface to be the exception to, so a handshake PRESENTING a credential is past the step
    // whatever it presents: every row below carries one, in each place one travels, and all of
    // them are answered the same way. A handshake carrying NONE is a different omission, which
    // the table above spans.
    let carried: &[Carried] = &[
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
            case: "a credential in the Authorization field beside a query string of the \
                   client's own",
            fields: &[("authorization", SIGNED_FIELD)],
            query: "agent=one",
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
    // The point of the table: nothing about the credential PRESENTED decided what this surface
    // answered, since it could verify none of them.
    let (first_case, first) = answers[0];
    for (case, status) in &answers[1..] {
        assert_eq!(
            *status, first,
            "case {case:?}: this surface verifies no credential, so it must answer as it did \
             for {first_case:?} ({first}), got {status}"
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

/// The IAM action an invoke of a route asks for, and another action of the same service, which
/// a statement naming it grants no invoke of.
const INVOKE_ACTION: &str = "execute-api:Invoke";
const MANAGE_CONNECTIONS_ACTION: &str = "execute-api:ManageConnections";

/// The `Authorization` field a handshake presenting `access_key_id` carries, in the shape
/// [`SIGNED_FIELD`] has: what differs between the rows below is WHO the credential names.
fn presenting(access_key_id: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential={access_key_id}/20261021/{REGION}/execute-api/\
         aws4_request, SignedHeaders=host, Signature=00"
    )
}

/// The api an addressing of this plane serves, read off the `execute-api` host its own endpoint
/// announces (`{api-id}.execute-api.{region}.amazonaws.com`).
fn api_id_of(served: &Served) -> String {
    served
        .endpoint_host
        .split('.')
        .next()
        .unwrap_or_default()
        .to_string()
}

/// The `execute-api` resource ARN of one route of `api_id`: a WebSocket route is named by its
/// `RouteKey`, so the form is `{api-id}/{stage}/{route-key}` after the account field.
fn route_arn(api_id: &str, route_key: &str) -> String {
    format!(
        "arn:aws:execute-api:{REGION}:{}:{api_id}/{STAGE}/{route_key}",
        ::engine::emulator_account_id()
    )
}

/// One IAM user of this account carrying `statements` as its inline identity policy (or none
/// at all), with one long-term access key `access_key_id` \u2014 the records `iam:CreateUser`,
/// `iam:PutUserPolicy` and `iam:CreateAccessKey` write, planted through IAM's OWN state type
/// and key rule because this emulator mounts that service's store without its operations.
///
/// It is what makes the decision below one about a principal this account HOLDS: every other
/// row of this suite presents a key id neither store holds, which is the account's own
/// published credential.
fn given_principal(
    engine: &Arc<engine::InMemoryEngine>,
    user_name: &str,
    access_key_id: &str,
    statements: Option<Value>,
) {
    let minted = ::aws_smithy_types::DateTime::from_secs(0);
    let store = iam::service_state(&**engine).expect("the engine carries an IAM store");
    let mut store = store.lock();
    store.users.insert(
        iam::name_key(user_name),
        service_com_amazonaws_iam_awsidentitymanagementv20100508::ops::types::User {
            path: "/".to_string(),
            user_name: user_name.to_string(),
            user_id: format!("AIDA{}", user_name.to_uppercase()),
            arn: format!(
                "arn:aws:iam::{}:user/{user_name}",
                ::engine::emulator_account_id()
            ),
            create_date: minted,
            password_last_used: None,
            permissions_boundary: None,
            tags: None,
        },
    );
    store.access_keys.insert(
        access_key_id.to_string(),
        iam::AccessKeyRecord {
            user_key: iam::name_key(user_name),
            status: iam::ACCESS_KEY_ACTIVE_STATUS.to_string(),
            create_date: minted,
        },
    );
    if let Some(statements) = statements {
        store.user_inline_policies.insert(
            iam::name_key(user_name),
            [(
                iam::name_key("may-connect"),
                iam::InlinePolicy {
                    policy_name: "may-connect".to_string(),
                    policy_document: json!({
                        "Version": "2012-10-17",
                        "Statement": statements,
                    })
                    .to_string(),
                },
            )]
            .into_iter()
            .collect(),
        );
    }
}

/// RULE: a credential the `$connect` route's caller presented that AUTHENTICATED is then
/// AUTHORIZED — `execute-api:Invoke` on that route's own `execute-api` ARN, for the principal
/// it speaks for — so a principal this account holds whose policies do not reach this route is
/// refused `403` `{"message":"Forbidden"}`, with nothing the route fronts reached, while one
/// whose policies do reach it is past this step. Both addressings of the api answer alike.
#[tokio::test]
async fn an_aws_iam_connect_route_authorizes_the_principal_its_credential_speaks_for() {
    /// One row: the identity policy the handshake's principal carries, and the answer the
    /// `$connect` route then owes it.
    struct Row {
        case: &'static str,
        user: &'static str,
        access_key_id: &'static str,
        /// The statements of its inline policy as a function of the api the row deployed, and
        /// `None` for a principal carrying no policy at all.
        statements: Option<fn(&str) -> Value>,
        expected: (u16, &'static str),
    }
    // The rows differ along what the rule generalises over: WHICH resource form the grant names
    // (this route's own ARN, every route of the api through a wildcard, another route of the
    // same api), WHICH action it names, and a principal carrying no policy at all.
    let rows: &[Row] = &[
        Row {
            case: "an Allow naming the $connect route's own ARN",
            user: "connect-allowed",
            access_key_id: "AKIAEXAMPLECONNECTYES",
            statements: Some(|api_id| {
                json!([{
                    "Effect": "Allow",
                    "Action": INVOKE_ACTION,
                    "Resource": route_arn(api_id, "$connect"),
                }])
            }),
            expected: (LET_THROUGH, LET_THROUGH_MESSAGE),
        },
        Row {
            case: "an Allow naming every route of the api",
            user: "connect-allowed-everything",
            access_key_id: "AKIAEXAMPLECONNECTALL",
            statements: Some(|api_id| {
                json!([{
                    "Effect": "Allow",
                    "Action": INVOKE_ACTION,
                    "Resource": format!(
                        "arn:aws:execute-api:{REGION}:{}:{api_id}/*",
                        ::engine::emulator_account_id()
                    ),
                }])
            }),
            expected: (LET_THROUGH, LET_THROUGH_MESSAGE),
        },
        Row {
            case: "an Allow naming another route of the same api",
            user: "connect-allowed-elsewhere",
            access_key_id: "AKIAEXAMPLECONNECTELS",
            statements: Some(|api_id| {
                json!([{
                    "Effect": "Allow",
                    "Action": INVOKE_ACTION,
                    "Resource": route_arn(api_id, "$default"),
                }])
            }),
            expected: (FORBIDDEN, FORBIDDEN_MESSAGE),
        },
        Row {
            case: "an Allow of another action of this service on this route",
            user: "connect-allowed-another-action",
            access_key_id: "AKIAEXAMPLECONNECTACT",
            statements: Some(|api_id| {
                json!([{
                    "Effect": "Allow",
                    "Action": MANAGE_CONNECTIONS_ACTION,
                    "Resource": route_arn(api_id, "$connect"),
                }])
            }),
            expected: (FORBIDDEN, FORBIDDEN_MESSAGE),
        },
        Row {
            case: "a principal carrying no policy at all",
            user: "connect-allowed-nothing",
            access_key_id: "AKIAEXAMPLECONNECTNON",
            statements: None,
            expected: (FORBIDDEN, FORBIDDEN_MESSAGE),
        },
    ];

    for row in rows {
        let (status, sentence) = row.expected;
        let case = row.case;
        let (emulator, engine) = emulator_with_engine();
        let served = deploy(&emulator, case, Connect::Declaring("AWS_IAM")).await;
        let api_id = api_id_of(&served);
        given_principal(
            &engine,
            row.user,
            row.access_key_id,
            row.statements.map(|statements| statements(&api_id)),
        );
        let credential = presenting(row.access_key_id);
        let fields: &[(&str, &str)] = &[("authorization", credential.as_str())];

        // This emulator's SERVICE endpoint, which serves a handshake under a request context.
        let answer = at_the_service_endpoint(&emulator, &served, fields, "").await;
        assert_eq!(
            (answer.status, message(&answer).as_str()),
            (status, sentence),
            "case {case:?}: expected the service endpoint to answer {status} {sentence:?}, got {}",
            answer.summary()
        );
        // And the api's OWN announced socket, which reaches the same records through the stores
        // it was opened with, so one credential decides the same thing at either address.
        let answered = at_the_socket(case, &served, fields, "").await;
        assert_eq!(
            (answered.status, answered.message().as_deref()),
            (status, Some(sentence)),
            "case {case:?}: expected the announced socket to answer {status} {sentence:?} as the \
             service endpoint does, got {} with body {:?}",
            answered.status,
            answered.body
        );
    }
}
