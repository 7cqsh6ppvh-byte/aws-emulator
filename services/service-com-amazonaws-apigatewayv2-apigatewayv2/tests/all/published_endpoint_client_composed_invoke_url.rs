// SPDX-License-Identifier: CC0-1.0

//! The URL a client COMPOSES out of an HTTP api's published `ApiEndpoint` — the published value,
//! the stage name appended, the route path, then the query string the client wrote — and what
//! that URL is answered by.
//!
//! The rule, one level above the recorded cases (two checks that read `ApiEndpoint` off
//! `CreateApi`, appended the `$default` stage and a route path carrying a query parameter, and
//! could not dial the value at all):
//!
//! > `Api$ApiEndpoint` is "The URI of the API, of the form
//! > `{api-id}.execute-api.{region}.amazonaws.com`. The stage name is typically appended to this
//! > URI to form a complete path to a deployed API stage" — a value whose whole purpose is that a
//! > client DIALS it. So a value this emulator publishes as an api's invoke address is an address
//! > this emulator itself answers on, dialable exactly as it stands, and never a name this
//! > service synthesized in a zone of its own; and the URL a client composes from it resolves to
//! > the matched route's own integration, which states the request it received — the query string
//! > as the client wrote it and the parameters decoded out of it — to that integration, while an
//! > invocation the function's resource policy does not admit is answered by the gateway's own
//! > `500` `{"message":"Internal Server Error"}` with the function never running.
//!
//! The rows span what the rule generalises over: how the api came to be published (an emulator
//! served on a loopback ADDRESS and port, one served on a loopback NAME, one served on no port at
//! all), the stage the client appends (the reserved stage that serves the api's root, named ones),
//! and the query string the client writes after the route path (none at all, one parameter, one
//! name sent twice, a percent-encoded value beside a second parameter, a `+` written for a space
//! beside a name carrying no value). Each recorded case is ONE row.
//!
//! What the sibling suites own and this one does not restate: the FORM of the published value for
//! each address this emulator may publish and the refusal of a minted name
//! (`published_endpoint_is_dialable_as_given`, whose reading of that question this suite calls),
//! the classes of answer a Lambda-backed route owes at that address
//! (`published_endpoint_lambda_route_answers`), the full response-mapping table of each payload
//! format (`http_api_backend_dispatch`), the whole request-target grammar
//! (`http_api_request_target_decoding`), and which policy shapes admit a gateway's invocation
//! (`http_api_lambda_invoke_permission`, which also holds the stronger proof that an unadmitted
//! function never ran).

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::{EndpointUrl, MultiServiceRouter};

use crate::api_lifecycle::{as_str, call_at_host};
use crate::http_api_backend_dispatch::{
    emulator_with_lambda, given_function, given_ungranted_function, lambda_integration, ECHO_EVENT,
    INTEGRATION_FAULT, INTEGRATION_FAULT_MESSAGE,
};
use crate::published_endpoint_is_dialable_as_given::assert_dialable_as_given;
use crate::websocket_handshake_data_plane::{message, send, Answer};

/// The Region every request below is signed for: the Region the route's function lives in, so
/// the ARN an integration names and the Region an api's own documented host carries agree.
const REGION: &str = "us-east-1";

/// The reserved stage "that serves an api's root" (`$default`), reached with no stage segment in
/// the path at all.
const ROOT_STAGE: &str = "$default";

/// The route whose function ECHOES the event it was handed, and the path within the stage that
/// matches it.
const ECHO_ROUTE_KEY: &str = "GET /echo";
const ECHO_ROUTE_PATH: &str = "/echo";

/// The route whose function admits the gateway nothing, and the path within the stage that
/// matches it.
const UNADMITTED_ROUTE_KEY: &str = "GET /hit";
const UNADMITTED_ROUTE_PATH: &str = "/hit";

/// The payload format the echoed events are built in.
const PAYLOAD_FORMAT: &str = "2.0";

/// The error code this emulator's front door answers when NO service claims a request — what an
/// address nothing serves answers, which is the defect this suite drives through.
const UNKNOWN_SERVICE: &str = "UnknownService";

/// The status and error code the scaffold channel answers with. A data plane is no modelled
/// operation, so neither ever belongs on an invoke URL.
const SCAFFOLD_STATUS: u16 = 501;
const SCAFFOLD_ERROR_CODE: &str = "NotImplemented";

/// The transient status a route whose backend was still STARTING answers, which a row looks past
/// rather than asserts on.
const STARTING: u16 = 503;

/// How long a row keeps looking for an answer the starting runtime no longer decides, and how
/// often it looks: generous, and bounding no behaviour any row asserts on.
const ANSWER_DEADLINE: Duration = Duration::from_secs(120);
const LOOK_INTERVAL: Duration = Duration::from_millis(100);

/// The body the UNADMITTED route's handler would answer, and the marker it carries: an answer
/// carrying it is proof that deployment package RAN.
const RAN_MARKER: &str = "the-unadmitted-function-ran";
const MARKED_HANDLER: &str = "def lambda_handler(event, context):\n\
                              \x20   return {'statusCode': 200,\n\
                              \x20           'body': 'the-unadmitted-function-ran'}\n";

/// One way an api comes to be published: whether this emulator is served on a port (which is what
/// makes it open the socket an HTTP api's data plane is published on) and in what form, the
/// endpoint the control-plane client is configured with, and the stage the api is deployed to.
struct Publication {
    case: &'static str,
    served_base: Option<&'static str>,
    host: &'static str,
    stage_name: &'static str,
}

fn publications() -> &'static [Publication] {
    &[
        Publication {
            case: "the recorded case: an emulator served on a loopback ADDRESS and port, a client \
                   configured with it, the stage that serves the api's root",
            served_base: Some("https://127.0.0.1:9297"),
            host: "127.0.0.1:9297",
            stage_name: ROOT_STAGE,
        },
        Publication {
            case: "an emulator served on a loopback NAME and port, a client configured with it, a \
                   named stage",
            served_base: Some("https://localhost:34181"),
            host: "localhost:34181",
            stage_name: "prod",
        },
        Publication {
            case: "an emulator served on no port at all, a client of its own endpoint, a named \
                   stage",
            served_base: None,
            host: "127.0.0.1:40705",
            stage_name: "live",
        },
    ]
}

/// One query string a client writes after the route path, and what the integration must then be
/// told about it.
struct Query {
    case: &'static str,
    /// The query AS THE CLIENT WRITES IT, `?` included — empty for a URL carrying none.
    written: &'static str,
    /// The `rawQueryString` the event must carry: the query as it arrived, without the `?`.
    raw: &'static str,
    /// The `queryStringParameters` the event must carry, or `Value::Null` for a request whose
    /// query names nothing, where the member is left off altogether.
    parameters: Value,
}

/// The query rows. The decodings are the `application/x-www-form-urlencoded` grammar a URI's
/// query carries (`%XX` is its byte, `+` is a space, a pair with no `=` is the empty value), and
/// the single-valued map of a `2.0` event joins a name's occurrences with the comma RFC 9110 §5.3
/// combines field lines by.
fn queries() -> Vec<Query> {
    vec![
        Query {
            case: "no query at all",
            written: "",
            raw: "",
            parameters: Value::Null,
        },
        Query {
            case: "the recorded case: one parameter",
            written: "?msg=hello123",
            raw: "msg=hello123",
            parameters: json!({ "msg": "hello123" }),
        },
        Query {
            case: "one name sent twice",
            written: "?msg=first&msg=second",
            raw: "msg=first&msg=second",
            parameters: json!({ "msg": "first,second" }),
        },
        Query {
            case: "a percent-encoded value beside a second parameter",
            written: "?msg=hello%20there&n=2",
            raw: "msg=hello%20there&n=2",
            parameters: json!({ "msg": "hello there", "n": "2" }),
        },
        Query {
            case: "a plus written for a space, beside a name carrying no value",
            written: "?msg=hello+there&flag",
            raw: "msg=hello+there&flag",
            parameters: json!({ "msg": "hello there", "flag": "" }),
        },
    ]
}

/// The api of one publication: its id, the authority a client dials, the path the published value
/// carries ahead of the stage, and the stage name the client appends.
struct Published {
    api_id: String,
    authority: String,
    base_path: String,
    stage_name: String,
}

impl Published {
    /// The path a client builds for `route_path` and `query`: the published base path, the stage
    /// name where the stage is a named one, the route path, then the query the client wrote —
    /// "the stage name is typically appended to this URI to form a complete path to a deployed
    /// API stage".
    fn invoke_path(&self, route_path: &str, query: &str) -> String {
        format!(
            "{}{}{query}",
            self.base_path,
            within_the_stage(&self.stage_name, route_path)
        )
    }
}

/// The path WITHIN an api's endpoint for `route_path` of `stage`: a named stage's name ahead of
/// the route path, and nothing ahead of it for the stage that serves the api's root.
fn within_the_stage(stage: &str, route_path: &str) -> String {
    if stage == ROOT_STAGE {
        route_path.to_string()
    } else {
        format!("/{stage}{route_path}")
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

/// One control-plane request of this service, addressed at the publication's own endpoint — which
/// is what decides the address the api is announced on.
async fn control(
    emulator: &MultiServiceRouter,
    publication: &Publication,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (u16, Value) {
    call_at_host(emulator, publication.host, REGION, method, uri, body).await
}

/// Mint the publication's api, give it one `AWS_PROXY` route per `(route key, function)` pair,
/// release its stage, and answer the address it published — asserted to be one the client that
/// was handed it can dial as given.
async fn given_published_api(
    emulator: &MultiServiceRouter,
    publication: &Publication,
    name: &str,
    routes: &[(&str, String)],
) -> Published {
    let case = publication.case;
    let (status, api) = control(
        emulator,
        publication,
        "POST",
        "/v2/apis",
        Some(json!({ "name": name, "protocolType": "HTTP" })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateApi must answer 201, got {status} {api}"
    );
    let api_id = as_str(&api, "apiId");
    let published = as_str(&api, "apiEndpoint");

    for (route_key, function) in routes {
        let (status, integration) = control(
            emulator,
            publication,
            "POST",
            &format!("/v2/apis/{api_id}/integrations"),
            Some(lambda_integration(function, PAYLOAD_FORMAT)),
        )
        .await;
        assert_eq!(
            status, 201,
            "case {case:?}/{route_key:?}: CreateIntegration must answer 201, got {status} \
             {integration}"
        );
        let integration_id = as_str(&integration, "integrationId");
        let (status, route) = control(
            emulator,
            publication,
            "POST",
            &format!("/v2/apis/{api_id}/routes"),
            Some(json!({
                "routeKey": route_key,
                "target": format!("integrations/{integration_id}")
            })),
        )
        .await;
        assert_eq!(
            status, 201,
            "case {case:?}/{route_key:?}: CreateRoute must answer 201, got {status} {route}"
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

    let (authority, base_path) =
        assert_dialable_as_given(case, publication.host, REGION, &api_id, &published, false);
    Published {
        api_id,
        authority,
        base_path,
        stage_name: publication.stage_name.to_string(),
    }
}

/// Send one `GET` to `path` at the published authority, looking past the transient status a
/// backend whose runtime is still starting answers: the CONDITION decides the outcome, and
/// nothing here asserts on the clock.
async fn answered(emulator: &MultiServiceRouter, authority: &str, path: &str) -> Answer {
    let deadline = Instant::now() + ANSWER_DEADLINE;
    loop {
        let answer = send(emulator, authority, "GET", path, &[]).await;
        if answer.status != STARTING || Instant::now() >= deadline {
            return answer;
        }
        tokio::time::sleep(LOOK_INTERVAL).await;
    }
}

/// Assert the answer came from the api's data plane at all: an address nothing serves is the
/// defect this suite drives through, and the scaffold channel answers no data plane.
fn assert_served_by_the_plane(case: &str, authority: &str, path: &str, answer: &Answer) {
    assert_ne!(
        answer.error_type.as_deref(),
        Some(UNKNOWN_SERVICE),
        "case {case:?}: the published address must be one this emulator serves, but \
         {authority}{path} is claimed by no service: {}",
        answer.summary()
    );
    assert!(
        answer.status != SCAFFOLD_STATUS
            && answer.error_type.as_deref() != Some(SCAFFOLD_ERROR_CODE),
        "case {case:?}: an invoke is never answered from the scaffold channel, got {}",
        answer.summary()
    );
}

/// The member `pointer` of the event the echoing function answered with.
fn reported(answer: &Answer, pointer: &str) -> Value {
    let event: Value = serde_json::from_str(&answer.text).unwrap_or(Value::Null);
    event.pointer(pointer).cloned().unwrap_or(Value::Null)
}

/// RULE: the URL a client composes out of the published `ApiEndpoint` — that value, the stage
/// name, the route path and the query string the client wrote — reaches the matched route's own
/// integration, which is told the query as it arrived and the parameters decoded out of it.
#[tokio::test]
async fn the_url_a_client_composes_from_the_published_endpoint_reaches_the_routes_integration() {
    for (index, publication) in publications().iter().enumerate() {
        let (emulator, engine) = emulator_for(publication);
        let function = given_function(
            &emulator,
            &engine,
            publication.case,
            &format!("composed-invoke-echo-{index}"),
            ECHO_EVENT,
        )
        .await;
        let api = given_published_api(
            &emulator,
            publication,
            &format!("composed-invoke-{index}"),
            &[(ECHO_ROUTE_KEY, function)],
        )
        .await;

        for query in queries() {
            let case = format!("{} — {}", publication.case, query.case);
            let path = api.invoke_path(ECHO_ROUTE_PATH, query.written);
            let answer = answered(&emulator, &api.authority, &path).await;
            assert_served_by_the_plane(&case, &api.authority, &path, &answer);
            assert_eq!(
                answer.status, 200,
                "case {case:?}: {}{path} must be answered by the route's function, got {}",
                api.authority,
                answer.summary()
            );

            // What the integration was told about the request it is serving: the api it was
            // placed on, the stage the client appended, the path within that stage, and the
            // query — as it arrived, and decoded.
            for (member, pointer, expected) in [
                ("the api", "/requestContext/apiId", json!(api.api_id)),
                (
                    "the stage",
                    "/requestContext/stage",
                    json!(publication.stage_name),
                ),
                (
                    "the path",
                    "/rawPath",
                    json!(within_the_stage(&api.stage_name, ECHO_ROUTE_PATH)),
                ),
                ("the query as it arrived", "/rawQueryString", json!(query.raw)),
            ] {
                let actual = reported(&answer, pointer);
                assert_eq!(
                    actual, expected,
                    "case {case:?}: expected {member} ({pointer}) to be {expected}, got {actual}"
                );
            }
            let parameters = reported(&answer, "/queryStringParameters");
            assert_eq!(
                parameters, query.parameters,
                "case {case:?}: expected the decoded query parameters {} — a request whose query \
                 names nothing carries the member not at all — got {parameters}",
                query.parameters
            );
        }

        // The invokes are READS of the api's records: the api still reports the same published
        // address, so the value a client is holding keeps naming the address that serves it.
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
        let reported_endpoint = as_str(&fetched, "apiEndpoint");
        assert!(
            reported_endpoint.contains(&api.authority)
                && reported_endpoint.ends_with(&api.base_path),
            "case {:?}: the published address must not move under a client that is holding it, \
             expected the authority {:?} and the path {:?}, got {reported_endpoint:?}",
            publication.case,
            api.authority,
            api.base_path
        );
    }
}

/// RULE: at that same composed URL, a route whose function admits the gateway nothing is answered
/// by the GATEWAY's own envelope — `500` `{"message":"Internal Server Error"}` — and the function
/// does not run.
#[tokio::test]
async fn the_composed_url_answers_the_gateways_own_envelope_for_an_unadmitted_invocation() {
    for (index, publication) in publications().iter().enumerate() {
        let (emulator, engine) = emulator_for(publication);
        let function = given_ungranted_function(
            &emulator,
            &engine,
            publication.case,
            &format!("composed-invoke-unadmitted-{index}"),
            MARKED_HANDLER,
        )
        .await;
        let api = given_published_api(
            &emulator,
            publication,
            &format!("composed-invoke-unadmitted-{index}"),
            &[(UNADMITTED_ROUTE_KEY, function)],
        )
        .await;

        // The same composition the admitted leg uses, carrying the recorded query: what differs
        // between the two legs is the function's resource policy and nothing about the address.
        let path = api.invoke_path(UNADMITTED_ROUTE_PATH, "?msg=hello123");
        let answer = answered(&emulator, &api.authority, &path).await;
        let case = publication.case;
        assert_served_by_the_plane(case, &api.authority, &path, &answer);
        assert_eq!(
            answer.status,
            INTEGRATION_FAULT,
            "case {case:?}: expected the gateway's own {INTEGRATION_FAULT} for an invocation the \
             function's policy does not admit, got {}",
            answer.summary()
        );
        assert_eq!(
            message(&answer),
            INTEGRATION_FAULT_MESSAGE,
            "case {case:?}: expected the {INTEGRATION_FAULT_MESSAGE:?} body, got {}",
            answer.summary()
        );
        assert!(
            !answer.text.contains(RAN_MARKER),
            "case {case:?}: an invocation the function's policy does not admit is never made, but \
             the answer carries the handler's own marker: {}",
            answer.summary()
        );
    }
}
