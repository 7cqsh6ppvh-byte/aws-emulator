// SPDX-License-Identifier: CC0-1.0

//! The invoke address a CloudFormation stack publishes for the HTTP api it deployed, DIALLED
//! over a real socket on an emulator a client STARTED.
//!
//! RULE: **the value a stack publishes through `Fn::GetAtt <api>.ApiEndpoint` is an address THIS
//! emulator ACCEPTS CONNECTIONS on — "The URI of the API … The stage name is typically appended
//! to this URI to form a complete path to a deployed API stage" (`Api$ApiEndpoint`), which
//! `AWS::ApiGatewayV2::Api` republishes as its `ApiEndpoint` attribute — so a client that holds
//! nothing but that value resolves nothing, dials it AS GIVEN and is answered from the api's own
//! records: the route the stack declared for an api whose default endpoint is on, and the
//! gateway's own `404` `{"message":"Not Found"}` for one whose `DisableExecuteApiEndpoint` is
//! set. The authority is therefore an address of this process, never a NAME this emulator minted
//! in a zone of its own, because no resolver on the machine it runs on answers for one.**
//!
//! Two crates have to agree for that to hold — CloudFormation makes the create and surfaces the
//! attribute, API Gateway v2 mints the api, settles the address, opens the socket and serves the
//! requests — so the suite lives here rather than in either of them; and it is driven on a
//! STARTED emulator because the position under test is a client that was HANDED the stack's
//! output and has to make a CONNECTION to it. The in-process sibling
//! ([`super::cloudformation_published_http_api_endpoint`]) holds the same published value to the
//! form and to what a router dispatches for it, which is what a router in the test's own process
//! can see; whether anything accepts a connection there it cannot.
//!
//! The rows span what the rule generalises over: how the api is declared (imported from an inline
//! OpenAPI definition, declared with its integration, route, named stage and deployment one by
//! one, and quick-created from a `Target`), the stage the published value is completed with (the
//! reserved stage that serves the api's root, reached with no stage segment at all, and a named
//! stage appended to the value), and whether the api's default endpoint is turned off. The
//! recorded case is ONE row: an inline-definition api reached on the stage that serves its root.

use std::net::IpAddr;
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};

use crate::cfn_deployed_pipeline_on_a_started_emulator::{
    deployed, output, trusting_tls, Started,
};

/// The front door's envelope for a request NO service claimed. A published address nothing
/// answers is the defect this suite pins, so this is never a legitimate answer here.
const UNKNOWN_SERVICE: &str = "UnknownService";

/// The route every api of the stack carries, and the path within the stage that matches it.
const ROUTE_KEY: &str = "GET /items";
const ROUTE_PATH: &str = "/items";

/// The reserved stage "that serves an api's root", reached with no stage segment at all, and the
/// named stage the explicitly declared api is deployed to, which is reached by appending its name
/// to the published value.
const ROOT_STAGE: &str = "$default";
const NAMED_STAGE: &str = "prod";

/// What a SERVED request is answered with: each route fronts an `HTTP_PROXY` upstream, which
/// names an endpoint over the network this emulator opens no connection to, so the caller is sent
/// there with the redirect that preserves its method and body — and reaching it is what proves
/// the request resolved all the way to the route's own integration.
const TEMPORARY_REDIRECT: u16 = 307;

/// The gateway's own answer for an address an HTTP api serves nothing at, which every request to
/// an api whose default endpoint is turned off earns.
const NOT_FOUND: u16 = 404;
const NOT_FOUND_MESSAGE: &str = "Not Found";

/// The upstream each api's route fronts — one per api, so a served answer names WHICH api
/// answered it.
const IMPORTED_UPSTREAM: &str = "https://upstream.example.test/imported";
const STAGED_UPSTREAM: &str = "https://upstream.example.test/staged";
const DISABLED_UPSTREAM: &str = "https://upstream.example.test/disabled";

/// The zone RFC 6761 reserves for the loopback interface. A NAME under it is what this emulator
/// must never publish for an api: nothing on the machine it runs on resolves one, so a client
/// honouring such a value reaches nothing at all.
const RESERVED_ZONE_SUFFIX: &str = ".localhost";

/// How long a dial of a published address waits for its answer, how long an address is given to
/// settle on what it serves, and how long between two looks. Generous on purpose, so a loaded
/// host never decides the outcome; nothing here asserts on elapsed time.
const DIAL_DEADLINE: Duration = Duration::from_secs(60);
const BUDGET: Duration = Duration::from_secs(120);
const LOOK_AGAIN: Duration = Duration::from_millis(200);

/// One api the stack declares: the logical id it is declared under, the upstream its route
/// fronts, the stage path a client appends to the published endpoint to reach that route, and
/// whether its default endpoint is turned off.
struct DeclaredApi {
    case: &'static str,
    logical: &'static str,
    upstream: &'static str,
    /// Empty for the stage that serves the api's root, which is reached with no stage segment.
    stage_path: &'static str,
    disabled: bool,
}

const DECLARED: &[DeclaredApi] = &[
    DeclaredApi {
        case: "the recorded case: an api imported from an inline OpenAPI definition, reached on \
               the stage that serves its root",
        logical: "ImportedApi",
        upstream: IMPORTED_UPSTREAM,
        stage_path: "",
        disabled: false,
    },
    DeclaredApi {
        case: "an api whose integration, route, named stage and deployment the template declares \
               one by one, reached on that named stage",
        logical: "StagedApi",
        upstream: STAGED_UPSTREAM,
        stage_path: "/prod",
        disabled: false,
    },
    DeclaredApi {
        case: "an api quick-created from a Target with DisableExecuteApiEndpoint set",
        logical: "DisabledApi",
        upstream: DISABLED_UPSTREAM,
        stage_path: "",
        disabled: true,
    },
];

/// The OpenAPI definition the imported api is declared with: one path, fronted by the
/// `http_proxy` integration that names its own upstream.
fn inline_definition() -> Value {
    json!({
        "openapi": "3.0.1",
        "info": { "title": "cfn-dialled-endpoint-imported", "version": "1.0" },
        "paths": {
            ROUTE_PATH: {
                "get": {
                    "x-amazon-apigateway-integration": {
                        "type": "http_proxy",
                        "httpMethod": "GET",
                        "uri": IMPORTED_UPSTREAM,
                        "payloadFormatVersion": "1.0"
                    }
                }
            }
        }
    })
}

/// The template the stack deploys: the three apis of [`DECLARED`], and an output per api carrying
/// its `Ref` and its `ApiEndpoint` attribute.
fn template() -> String {
    let resources = json!({
        // "To import an HTTP API, you must specify a Body or BodyS3Location", and such a
        // declaration states none of the members only `CreateApi` takes — so neither a `Name` nor
        // a `ProtocolType`: the definition carries both.
        "ImportedApi": {
            "Type": "AWS::ApiGatewayV2::Api",
            "Properties": { "Body": inline_definition() }
        },
        "ImportedStage": {
            "Type": "AWS::ApiGatewayV2::Stage",
            "Properties": {
                "ApiId": { "Ref": "ImportedApi" },
                "StageName": ROOT_STAGE,
                "AutoDeploy": true
            }
        },
        "StagedApi": {
            "Type": "AWS::ApiGatewayV2::Api",
            "Properties": {
                "Name": "cfn-dialled-endpoint-staged",
                "ProtocolType": "HTTP"
            }
        },
        "StagedIntegration": {
            "Type": "AWS::ApiGatewayV2::Integration",
            "Properties": {
                "ApiId": { "Ref": "StagedApi" },
                "IntegrationType": "HTTP_PROXY",
                "IntegrationMethod": "GET",
                "IntegrationUri": STAGED_UPSTREAM,
                "PayloadFormatVersion": "1.0"
            }
        },
        "StagedRoute": {
            "Type": "AWS::ApiGatewayV2::Route",
            "Properties": {
                "ApiId": { "Ref": "StagedApi" },
                "RouteKey": ROUTE_KEY,
                "Target": {
                    "Fn::Join": ["/", ["integrations", { "Ref": "StagedIntegration" }]]
                }
            }
        },
        "StagedStage": {
            "Type": "AWS::ApiGatewayV2::Stage",
            "Properties": {
                "ApiId": { "Ref": "StagedApi" },
                "StageName": NAMED_STAGE,
                "AutoDeploy": true
            }
        },
        "StagedDeployment": {
            "Type": "AWS::ApiGatewayV2::Deployment",
            "DependsOn": ["StagedRoute", "StagedStage"],
            "Properties": {
                "ApiId": { "Ref": "StagedApi" },
                "StageName": { "Ref": "StagedStage" }
            }
        },
        "DisabledApi": {
            "Type": "AWS::ApiGatewayV2::Api",
            "Properties": {
                "Name": "cfn-dialled-endpoint-disabled",
                "ProtocolType": "HTTP",
                "RouteKey": ROUTE_KEY,
                "Target": DISABLED_UPSTREAM,
                "DisableExecuteApiEndpoint": true
            }
        }
    });

    let mut outputs = Map::new();
    for api in DECLARED {
        assert!(
            resources.get(api.logical).is_some(),
            "setup: every declared api of the table must be a resource of the template, {:?} is \
             not",
            api.logical
        );
        outputs.insert(id_output(api), json!({ "Value": { "Ref": api.logical } }));
        outputs.insert(
            endpoint_output(api),
            json!({ "Value": { "Fn::GetAtt": [api.logical, "ApiEndpoint"] } }),
        );
    }

    json!({ "Resources": resources, "Outputs": Value::Object(outputs) }).to_string()
}

/// The `Outputs` keys one api's `Ref` and its `ApiEndpoint` attribute are published under.
fn id_output(api: &DeclaredApi) -> String {
    format!("{}Id", api.logical)
}
fn endpoint_output(api: &DeclaredApi) -> String {
    format!("{}Endpoint", api.logical)
}

/// One answer a dial of a published address was given.
#[derive(Debug)]
struct Answered {
    status: u16,
    location: Option<String>,
    body: String,
}

impl Answered {
    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or(Value::Null)
    }
}

/// The client a leg DIALS a published address with: it trusts the certificate this start
/// published — the certificate every listener of that process presents — and follows no redirect,
/// because a redirect to the upstream an `HTTP_PROXY` route names IS the answer under test rather
/// than a hop to make.
fn dialling_client(emulator: &Started) -> reqwest::blocking::Client {
    reqwest::blocking::Client::builder()
        .use_preconfigured_tls(trusting_tls(&emulator.certificate()))
        .redirect(reqwest::redirect::Policy::none())
        .timeout(DIAL_DEADLINE)
        .build()
        .expect("build the client that dials a published address")
}

/// One unsigned `GET` at `url`, which is the published value with the stage and route path
/// appended — every step a client that holds nothing but `ApiEndpoint` takes.
///
/// `Err` carries the transport's own diagnosis, so an address nothing accepts a connection on is
/// something a leg reports rather than a panic from inside the client.
fn dialled(client: &reqwest::blocking::Client, url: &str) -> Result<Answered, String> {
    let response = client
        .get(url)
        .send()
        .map_err(|error| format!("{error}"))?;
    let status = response.status().as_u16();
    let location = response
        .headers()
        .get(::http::header::LOCATION)
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    Ok(Answered {
        status,
        location,
        body: response.text().unwrap_or_default(),
    })
}

/// Look at `url` until it answers `status`, and answer the last reading — so a leg waits on the
/// CONDITION an api's stage reaching its serving state is, rather than on how fast this host runs.
fn settled(
    client: &reqwest::blocking::Client,
    url: &str,
    status: u16,
) -> Result<Answered, String> {
    let deadline = Instant::now() + BUDGET;
    loop {
        let read = dialled(client, url);
        let matched = read.as_ref().is_ok_and(|answered| answered.status == status);
        if matched || Instant::now() >= deadline {
            return read;
        }
        std::thread::sleep(LOOK_AGAIN);
    }
}

/// Assert `published` is an address a client that was handed it can DIAL as given, and answer the
/// authority it names: an address of THIS process carrying the port the core assigned the socket
/// that serves the api's plane — never a name this emulator minted, which no resolver on this
/// machine answers for.
fn assert_dialable_authority(case: &str, published: &str) -> String {
    assert!(
        published.starts_with("https://"),
        "case {case:?}: an HTTP api is invoked over https, got {published:?}"
    );
    let rest = published
        .split_once("://")
        .map_or(published, |(_scheme, rest)| rest);
    let authority = rest.split('/').next().unwrap_or_default().to_string();
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) => (host, port),
        None => panic!("case {case:?}: expected a published host:port, got {published:?}"),
    };
    assert!(
        port.parse::<u16>().is_ok_and(|port| port > 0),
        "case {case:?}: expected a port a client can dial, got {published:?}"
    );
    assert!(
        !host.to_ascii_lowercase().ends_with(RESERVED_ZONE_SUFFIX),
        "case {case:?}: no published authority may be a name this emulator minted under the zone \
         reserved for the loopback interface, which nothing on this machine resolves, got \
         {published:?}"
    );
    let address: IpAddr = host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .parse()
        .unwrap_or_else(|_| {
            panic!(
                "case {case:?}: expected the address the api's data-plane socket landed on, got \
                 {published:?}"
            )
        });
    assert!(
        address.is_loopback(),
        "case {case:?}: expected the interface the core binds its listeners on, got {published:?}"
    );
    authority
}

/// The endpoint API Gateway v2 itself reports for the api, read with a signed control-plane call
/// — so the value the stack published is held against the one the owning service holds.
fn reported_endpoint(emulator: &Started, case: &str, api_id: &str) -> String {
    let (status, text) = emulator.call(
        "apigateway",
        "GET",
        &format!("/v2/apis/{api_id}"),
        &[("content-type", "application/json")],
        Vec::new(),
    );
    assert_eq!(
        status, 200,
        "case {case:?}: GetApi({api_id:?}) must answer 200, got {status} with {text}; the log:\n{}",
        emulator.log()
    );
    let read: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    read.get("apiEndpoint")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// RULE: every address a stack publishes for an HTTP api it deployed is one this emulator accepts
/// connections on, and a client that dials exactly that value — with the stage name appended, the
/// reserved stage that serves the api's root being reached with no stage segment at all — reaches
/// the route the stack declared, or, for the api whose default endpoint is turned off, nothing of
/// the api at all.
#[test]
fn a_stack_publishes_an_api_endpoint_a_started_emulator_answers_on() {
    // The staged api's invoke path is the stage the template declares, so the table and the
    // template are held to each other: reordering the table cannot quietly check another row.
    let staged = DECLARED
        .iter()
        .find(|api| api.logical == "StagedApi")
        .expect("setup: the table must hold the api the template declares a named stage for");
    assert_eq!(
        staged.stage_path,
        format!("/{NAMED_STAGE}"),
        "setup: the staged api's stage path must be the stage the template declares"
    );

    let emulator = Started::start();
    let client = dialling_client(&emulator);
    let stack = "cfn-dialled-published-api-endpoint";
    let body = template();
    let outputs = deployed(&emulator, "the stack of three apis", stack, &body);

    for api in DECLARED {
        let case = api.case;
        let api_id = output(&outputs, case, &id_output(api));
        let published = output(&outputs, case, &endpoint_output(api));

        // 1. The address the stack published is one a client that holds nothing else can dial.
        let authority = assert_dialable_authority(case, &published);

        // 2. It is the api's own, settled when API Gateway v2 minted it: that service reports the
        // same value for its own read, so the stack published no address of its own invention.
        let reported = reported_endpoint(&emulator, case, &api_id);
        assert_eq!(
            reported, published,
            "case {case:?}: the stack must publish the endpoint API Gateway v2 reports for \
             {api_id:?}, got {reported:?}"
        );

        // 3. And the invoke URL a client builds from it — the value itself, the stage name, the
        // route path — is answered over a real connection to that address: by the route's own
        // integration, or by the gateway's refusal for the api that turned its default endpoint
        // off.
        let url = format!("{published}{}{ROUTE_PATH}", api.stage_path);
        let expected = if api.disabled {
            NOT_FOUND
        } else {
            TEMPORARY_REDIRECT
        };
        let answered = settled(&client, &url, expected).unwrap_or_else(|error| {
            panic!(
                "case {case:?}: the address the stack published must be one this emulator accepts \
                 connections on, but dialling {url:?} failed: {error}; the log:\n{}",
                emulator.log()
            )
        });
        assert_ne!(
            answered.json().get("__type").and_then(Value::as_str),
            Some(UNKNOWN_SERVICE),
            "case {case:?}: {authority} answered, but no service claimed the published address: \
             {answered:?}"
        );
        assert_eq!(
            answered.status, expected,
            "case {case:?}: expected HTTP {expected} from {url:?}, got {answered:?}; the log:\n{}",
            emulator.log()
        );
        if api.disabled {
            assert_eq!(
                answered.json(),
                json!({ "message": NOT_FOUND_MESSAGE }),
                "case {case:?}: expected the gateway's own {{\"message\": \
                 {NOT_FOUND_MESSAGE:?}}} body on a disabled default endpoint, got {answered:?}"
            );
            assert_eq!(
                answered.location, None,
                "case {case:?}: a disabled default endpoint reaches no integration, got \
                 {answered:?}"
            );
        } else {
            assert_eq!(
                answered.location.as_deref(),
                Some(api.upstream),
                "case {case:?}: expected the upstream {:?} the route's integration names, got \
                 {answered:?}",
                api.upstream
            );
        }
    }
}
