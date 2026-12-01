// SPDX-License-Identifier: CC0-1.0

//! What a client that composes its invoke URL out of the PUBLISHED `ApiEndpoint` alone is
//! served, when the route behind it is run by a Lambda function.
//!
//! The rule, one level above the recorded cases (nine HTTP apis whose published endpoint a
//! client could not even dial, so none of the answers their Lambda routes owe could be seen):
//!
//! > `Api$ApiEndpoint` is "The URI of the API, of the form
//! > `{api-id}.execute-api.{region}.amazonaws.com`. The stage name is typically appended to
//! > this URI to form a complete path to a deployed API stage" — a value whose whole purpose
//! > is that a client DIALS it. So the address an api publishes is one THIS emulator answers
//! > on, dialable exactly as it stands (an address literal of a socket this process holds, the
//! > endpoint the caller itself is configured with, or the api's own documented `execute-api`
//! > host, which this emulator's front door claims as well) and never a name this emulator
//! > minted in a zone of its own; and the invoke URL built from it — that value, the stage name
//! > appended, then the route path — is resolved all the way to the route's own integration, so
//! > an `AWS_PROXY` route's function RUNS and the answer the client reads is the proxy response
//! > that function returned, while an integration that produced no response the payload format
//! > can map is the gateway's own `500` `{"message":"Internal Server Error"}`.
//!
//! The classes of answer that address owes are driven THROUGH it here, because an address that
//! resolves to nothing makes every one of them unobservable: a handler whose proxy response
//! shapes the answer (`statusCode`, `headers`, `body`, `isBase64Encoded`), a handler that
//! raises, a response whose members are not the types the format documents, a response naming
//! no `statusCode` where the format requires one, and a function whose resource policy admits
//! the gateway nothing. `Integration$IntegrationType` gives `AWS_PROXY` as "for integrating the
//! route or method request with the Lambda function-invoking action", and
//! `Integration$PayloadFormatVersion` as what "specifies … how API Gateway interprets the
//! response from Lambda".
//!
//! Nothing here reads whether the function ran off an emulator internal: a served row asserts
//! the status, the header and the BYTES the handler itself returned, which the gateway has no
//! way to produce without invoking it. AWS Lambda is mounted beside this service on one engine
//! for that reason, as `http_api_backend_dispatch` does.
//!
//! The rows span what the rule generalises over: how the api came to be published (an emulator
//! served on a port, which opens the socket this service publishes an HTTP api's data plane on;
//! one served on no port at all, where the api is named on the endpoint the minting request
//! reached; and a minting request from a client that resolves AWS's own hosts, which is
//! announced the documented `execute-api` host), the form the caller's own endpoint is written
//! in (an IPv4 loopback literal, a loopback NAME), the stage the api is deployed to (the
//! reserved stage that serves the api's root, and named ones), the payload format version, and
//! which class of answer the route owes.
//!
//! What the sibling suites own and this one does not restate: the FORM of the published value
//! for each address (`http_api_published_invoke_address`,
//! `published_endpoint_is_dialable_as_given`), the full response-mapping table of each payload
//! format and the deadline class (`http_api_backend_dispatch`), and which policy shapes admit a
//! gateway's invocation (`http_api_lambda_invoke_permission`).

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::{EndpointUrl, MultiServiceRouter};

use crate::api_lifecycle::{as_str, call_at_host};
use crate::http_api_backend_dispatch::{
    emulator_with_lambda, given_function, given_ungranted_function, INTEGRATION_FAULT,
    INTEGRATION_FAULT_MESSAGE,
};
use crate::http_api_published_invoke_address::announced_parts;
use crate::published_endpoint_is_dialable_as_given::assert_dialable_as_given;
use crate::websocket_handshake_data_plane::{message, send};

/// The Region every request below is signed for: the Region the route's function lives in, so
/// the ARN an integration names and the Region the api's own documented host carries agree.
const REGION: &str = "us-east-1";

/// The reserved stage "that serves an api's root" (`$default`), reached with no stage segment in
/// the path at all.
const ROOT_STAGE: &str = "$default";

/// The status the REST data plane answers for a malformed Lambda proxy response. An HTTP api
/// maps every integration fault to [`INTEGRATION_FAULT`] — the status and sentence the crate
/// states once, beside the backend dispatch suite's own table — so this is never a legitimate
/// answer here, and the assertion below says so in its own message.
const BAD_GATEWAY: u16 = 502;

/// The status and error code the scaffold channel answers with. A data plane is no modelled
/// operation, so neither ever belongs on an invoke URL.
const SCAFFOLD_STATUS: u16 = 501;
const SCAFFOLD_ERROR_CODE: &str = "NotImplemented";

/// The error code this emulator's front door answers when NO service claims a request — what an
/// address nothing serves answers, which is the defect this suite drives through.
const UNKNOWN_SERVICE: &str = "UnknownService";

/// The status, the header and the body bytes the one handler that answers a proxy response
/// returns: an answer carrying them is the FUNCTION's, not one the gateway decided.
const SERVED: u16 = 201;
const SERVED_HEADER: &str = "x-shaped-by";
const SERVED_HEADER_VALUE: &str = "the-function";
const SERVED_BODY: &str = "shaped-by-the-function";

/// A handler whose `2.0` proxy response shapes the whole answer: its own status, its own header
/// and a body it states base64-encoded ("isBase64Encoded: set to true if the body is
/// base64-encoded"), so what the client must read is the DECODED bytes.
const SHAPING_HANDLER: &str = "import base64\n\
                              def lambda_handler(event, context):\n\
                              \x20   return {'statusCode': 201,\n\
                              \x20           'headers': {'x-shaped-by': 'the-function'},\n\
                              \x20           'isBase64Encoded': True,\n\
                              \x20           'body': base64.b64encode(\n\
                              \x20               b'shaped-by-the-function').decode()}\n";

/// A handler that RAISES: the invocation produced no response at all.
const RAISING_HANDLER: &str = "def lambda_handler(event, context):\n\
                               \x20   raise RuntimeError('the handler failed')\n";

/// A handler whose response names `body` as an object: `body` is a string member of the
/// structured proxy response, so this is no proxy response the format can map.
const MISTYPED_HANDLER: &str = "def lambda_handler(event, context):\n\
                                \x20   return {'statusCode': 200,\n\
                                \x20           'body': {'not': 'a string'}}\n";

/// A handler whose response names no `statusCode`, which payload format `1.0` requires of
/// every response and infers nothing for.
const STATUSLESS_HANDLER: &str = "def lambda_handler(event, context):\n\
                                  \x20   return {'body': 'no status named'}\n";

/// What the client must read back for one class: the function's own answer, or the gateway's own
/// status for an integration that produced no response.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Expected {
    FunctionsOwnAnswer,
    GatewaysIntegrationFault,
}

/// One class of answer the published address owes: the route that asks for it, the handler
/// behind it, how the gateway is told to interpret that handler's response, whether the
/// function admits the gateway's invocation at all, and what the client must read.
struct Class {
    case: &'static str,
    route_path: &'static str,
    handler: &'static str,
    payload_format: &'static str,
    granted: bool,
    expected: Expected,
}

fn classes() -> &'static [Class] {
    &[
        Class {
            case: "a handler whose proxy response shapes the answer",
            route_path: "/shaped",
            handler: SHAPING_HANDLER,
            payload_format: "2.0",
            granted: true,
            expected: Expected::FunctionsOwnAnswer,
        },
        Class {
            case: "a handler that raises",
            route_path: "/raises",
            handler: RAISING_HANDLER,
            payload_format: "2.0",
            granted: true,
            expected: Expected::GatewaysIntegrationFault,
        },
        Class {
            case: "a 2.0 response naming body as something other than a string",
            route_path: "/mistyped",
            handler: MISTYPED_HANDLER,
            payload_format: "2.0",
            granted: true,
            expected: Expected::GatewaysIntegrationFault,
        },
        Class {
            case: "a 1.0 response naming no statusCode",
            route_path: "/statusless",
            handler: STATUSLESS_HANDLER,
            payload_format: "1.0",
            granted: true,
            expected: Expected::GatewaysIntegrationFault,
        },
        Class {
            case: "a function whose resource policy admits the gateway nothing",
            route_path: "/ungranted",
            handler: SHAPING_HANDLER,
            payload_format: "2.0",
            granted: false,
            expected: Expected::GatewaysIntegrationFault,
        },
    ]
}

/// One way an api comes to be published: whether this emulator is served on a port (which is
/// what makes it open the socket an HTTP api's data plane is published on), the endpoint the
/// control-plane client is configured with, whether that client resolves nothing but this
/// emulator's own endpoint, and the stage the api is deployed to.
struct Publication {
    case: &'static str,
    served_base: Option<&'static str>,
    host: &'static str,
    /// Whether the minting client resolves nothing but the emulator's own endpoint. A client
    /// that resolves AWS's own hostnames is announced the api's own documented `execute-api`
    /// host instead, which is the only address admitted for such a row.
    reaches_only_the_emulator: bool,
    stage_name: &'static str,
}

fn publications() -> &'static [Publication] {
    &[
        Publication {
            case: "the recorded case: an emulator served on a port, a client configured with \
                   its loopback endpoint, the stage that serves the api's root",
            served_base: Some("https://127.0.0.1:9297"),
            host: "127.0.0.1:9297",
            reaches_only_the_emulator: true,
            stage_name: ROOT_STAGE,
        },
        Publication {
            case: "an emulator served on no port, a client configured with its loopback NAME \
                   endpoint, a named stage",
            served_base: None,
            host: "localhost:9297",
            reaches_only_the_emulator: true,
            stage_name: "prod",
        },
        Publication {
            case: "a minting client that resolves AWS's own hosts, on an emulator served on no \
                   port",
            served_base: None,
            host: "apigateway.us-east-1.amazonaws.com",
            reaches_only_the_emulator: false,
            stage_name: "live",
        },
    ]
}

/// The api of one publication: the authority a client dials, the path the published value
/// carries ahead of the stage, and the stage name it appends.
struct Published {
    api_id: String,
    authority: String,
    base_path: String,
    stage_name: String,
}

impl Published {
    /// The invoke path a client builds for `route_path`: the published base path, the stage name
    /// where the stage is a named one, then the route path — "the stage name is typically
    /// appended to this URI to form a complete path to a deployed API stage".
    fn invoke_path(&self, route_path: &str) -> String {
        if self.stage_name == ROOT_STAGE {
            format!("{}{route_path}", self.base_path)
        } else {
            format!("{}/{}{route_path}", self.base_path, self.stage_name)
        }
    }
}

/// This emulator with AWS Lambda beside it, served at the publication's base URL when it names
/// one.
fn emulator_for(publication: &Publication) -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let (mut router, engine) = emulator_with_lambda();
    if let Some(base) = publication.served_base {
        router.set_url_base(EndpointUrl::parse(base).unwrap_or_else(|| {
            panic!("setup: {base:?} must be a base URL this emulator can be served at")
        }));
    }
    (router, engine)
}

/// One control-plane request of this service, addressed at the publication's own endpoint.
async fn control(
    emulator: &MultiServiceRouter,
    publication: &Publication,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (u16, Value) {
    call_at_host(emulator, publication.host, REGION, method, uri, body).await
}

/// Assert `published` is an address the client that was handed it can dial AS GIVEN, and answer
/// the authority and the base path an invoke URL is built from.
///
/// The crate's ONE reading of that question
/// ([`crate::published_endpoint_is_dialable_as_given::assert_dialable_as_given`], which owns the
/// whole address half of the rule: the scheme, the three addresses a published value may carry,
/// the refusal of a name under the zone reserved for the loopback interface, and the api being
/// named in the value), narrowed to the documented host alone for a client whose own endpoint is
/// no address of this emulator.
fn assert_dialable(publication: &Publication, api_id: &str, published: &str) -> (String, String) {
    assert_dialable_as_given(
        publication.case,
        publication.host,
        REGION,
        api_id,
        published,
        !publication.reaches_only_the_emulator,
    )
}

/// Mint the publication's api, give it one `AWS_PROXY` route per class over that class's own
/// function, release its stage, and answer the address it published — asserted to be one a
/// client can dial and to be reported unchanged by `GetApi`.
async fn given_published_api(
    emulator: &MultiServiceRouter,
    engine: &Arc<engine::InMemoryEngine>,
    publication: &Publication,
    index: usize,
) -> Published {
    let case = publication.case;
    let (status, api) = control(
        emulator,
        publication,
        "POST",
        "/v2/apis",
        Some(json!({ "name": format!("published-lambda-{index}"), "protocolType": "HTTP" })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateApi must answer 201, got {status} {api}"
    );
    let api_id = as_str(&api, "apiId");
    let published = as_str(&api, "apiEndpoint");

    for class in classes() {
        let name = format!("published-lambda-{index}{}", class.route_path.replace('/', "-"));
        let function = if class.granted {
            given_function(emulator, engine, case, &name, class.handler).await
        } else {
            given_ungranted_function(emulator, engine, case, &name, class.handler).await
        };
        let (status, integration) = control(
            emulator,
            publication,
            "POST",
            &format!("/v2/apis/{api_id}/integrations"),
            Some(json!({
                "integrationType": "AWS_PROXY",
                "integrationUri": function,
                "payloadFormatVersion": class.payload_format
            })),
        )
        .await;
        assert_eq!(
            status, 201,
            "case {case:?}/{:?}: CreateIntegration must answer 201, got {status} {integration}",
            class.case
        );
        let integration_id = as_str(&integration, "integrationId");
        let (status, route) = control(
            emulator,
            publication,
            "POST",
            &format!("/v2/apis/{api_id}/routes"),
            Some(json!({
                "routeKey": format!("GET {}", class.route_path),
                "target": format!("integrations/{integration_id}")
            })),
        )
        .await;
        assert_eq!(
            status, 201,
            "case {case:?}/{:?}: CreateRoute must answer 201, got {status} {route}",
            class.case
        );
    }

    let (status, stage) = control(
        emulator,
        publication,
        "POST",
        &format!("/v2/apis/{api_id}/stages"),
        Some(json!({ "stageName": publication.stage_name, "autoDeploy": true })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateStage must answer 201, got {status} {stage}"
    );
    assert!(
        stage.get("deploymentId").and_then(Value::as_str).is_some(),
        "case {case:?}: an auto-deploying stage must carry a deployment, got {stage}"
    );

    // The published value is the api's own, settled when it was minted, so the reader reports it
    // unchanged — which is what makes the value a client holds the value that is served.
    let (status, fetched) = control(
        emulator,
        publication,
        "GET",
        &format!("/v2/apis/{api_id}"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetApi must answer 200, got {status} {fetched}"
    );
    assert_eq!(
        as_str(&fetched, "apiEndpoint"),
        published,
        "case {case:?}: GetApi must report the published ApiEndpoint, got {fetched}"
    );

    let (authority, base_path) = assert_dialable(publication, &api_id, &published);
    Published {
        api_id,
        authority,
        base_path,
        stage_name: publication.stage_name.to_string(),
    }
}

/// RULE: the invoke URL a client composes out of the published `ApiEndpoint` reaches the route's
/// own integration — the function RUNS and its proxy response shapes the answer, and an
/// integration that produced no response the format can map is the gateway's own `500`
/// `{"message":"Internal Server Error"}`.
#[tokio::test]
async fn the_published_endpoint_serves_every_answer_its_lambda_routes_owe() {
    for (index, publication) in publications().iter().enumerate() {
        let (emulator, engine) = emulator_for(publication);
        let api = given_published_api(&emulator, &engine, publication, index).await;

        for class in classes() {
            let case = format!("{} — {}", publication.case, class.case);
            let path = api.invoke_path(class.route_path);
            let answer = send(&emulator, &api.authority, "GET", &path, &[]).await;

            // An address nothing serves is the defect this suite drives through, and the
            // scaffold channel answers no data plane, so neither is ever a legitimate answer at
            // the published address.
            assert_ne!(
                answer.error_type.as_deref(),
                Some(UNKNOWN_SERVICE),
                "case {case:?}: the published address must be one this emulator serves, but \
                 {}{path} is claimed by no service: {}",
                api.authority,
                answer.summary()
            );
            assert!(
                answer.status != SCAFFOLD_STATUS
                    && answer.error_type.as_deref() != Some(SCAFFOLD_ERROR_CODE),
                "case {case:?}: an invoke is never answered from the scaffold channel, got {}",
                answer.summary()
            );

            match class.expected {
                Expected::FunctionsOwnAnswer => {
                    assert_eq!(
                        answer.status,
                        SERVED,
                        "case {case:?}: expected the function's own {SERVED}, got {}",
                        answer.summary()
                    );
                    assert_eq!(
                        answer.header(SERVED_HEADER).as_deref(),
                        Some(SERVED_HEADER_VALUE),
                        "case {case:?}: expected the header the function set, got {}",
                        answer.summary()
                    );
                    assert_eq!(
                        answer.bytes.to_vec(),
                        SERVED_BODY.as_bytes().to_vec(),
                        "case {case:?}: expected the bytes the function returned, got {:?}",
                        answer.text
                    );
                }
                Expected::GatewaysIntegrationFault => {
                    assert_eq!(
                        answer.status,
                        INTEGRATION_FAULT,
                        "case {case:?}: expected the gateway's {INTEGRATION_FAULT} — an HTTP api \
                         maps an integration fault to it and never to the REST data plane's \
                         {BAD_GATEWAY} — got {}",
                        answer.summary()
                    );
                    assert_eq!(
                        message(&answer),
                        INTEGRATION_FAULT_MESSAGE,
                        "case {case:?}: expected the {INTEGRATION_FAULT_MESSAGE:?} body, got {}",
                        answer.summary()
                    );
                }
            }
        }

        // The invoke is a READ of the api's records: the api still reports the same published
        // address after every class above was driven through it.
        let (status, fetched) = control(
            &emulator,
            publication,
            "GET",
            &format!("/v2/apis/{}", api.api_id),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {:?}: GetApi must answer 200 after the invokes, got {status} {fetched}",
            publication.case
        );
        let (authority, base_path) =
            announced_parts(&as_str(&fetched, "apiEndpoint"));
        assert_eq!(
            (authority.as_str(), base_path.as_str()),
            (api.authority.as_str(), api.base_path.as_str()),
            "case {:?}: the published address must not move under a client, got {fetched}",
            publication.case
        );
    }
}
