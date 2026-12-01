// SPDX-License-Identifier: CC0-1.0

//! The whole visitor-capture lifecycle of a serverless HTTP api, driven at the address that api
//! PUBLISHED, on an emulator a client STARTED — over a real socket, with no credential, with the
//! route's function actually running and with the record it writes read back through the service
//! that owns it.
//!
//! RULE: **the value `Api$ApiEndpoint` carries is an address a client DIALS — "The URI of the
//! API, of the form `{api-id}.execute-api.{region}.amazonaws.com`. The stage name is typically
//! appended to this URI to form a complete path to a deployed API stage" — so this emulator fills
//! it with an address it ANSWERS on (the `host:port` of the listener serving that plane, with the
//! api named in the reserved data-plane path a shared address carries it in), and the invoke URL a
//! client builds from the published value is resolved all the way to the matched route's own
//! `AWS_PROXY` integration: the function RUNS, the event states the api and stage that resolved
//! the request and the address of the CONNECTION it came from, and a write that run makes is held
//! by the service that owns it and reported by that service's own reader.**
//!
//! Three crates have to agree for that to hold — CloudFormation archives the inline handler into
//! a deployment package this emulator can run and declares the table, AWS Lambda holds the
//! function with its resource policy and RUNS it, Amazon DynamoDB holds what the run wrote, and
//! API Gateway v2 mints the api, publishes the address and resolves a request on it to the stage,
//! the route and its integration — so the suite lives here rather than in any one crate. Running
//! it on a STARTED emulator is the point: each request crosses a real connection to the address
//! the control plane published, so an address nothing answers on fails here where an in-process
//! dispatch cannot see it.
//!
//! Nothing here reads whether the function ran off an emulator internal: what a row asserts is the
//! object the handler itself returned AND the item DynamoDB reports for the key it wrote, neither
//! of which the gateway can produce without invoking it.
//!
//! The rows span what the rule generalises over: which of two apis of one account the published
//! address resolves the request onto, the stage serving it and how the client addresses it (the
//! reserved stage that serves an api's root, reached with no stage segment at all, and a named
//! stage appended to the published value), the request method (`GET`, `POST`), the route key the
//! path matches (one carrying a `{name}` path parameter and one carrying none) and where the
//! visitor the handler records comes from (the path parameter, the query string). The recorded
//! case — a visitor captured through the published endpoint of an api whose `$default` stage
//! serves its root — is the first row.
//!
//! What the owning crate's own suites pin and this one does not restate: that every announced
//! address names a host a client of this machine dials and accepts a connection there
//! (`services/service-com-amazonaws-apigatewayv2-apigatewayv2/tests/all/announced_addresses_are_dialable.rs`),
//! and the authority half of the published address against an `HTTP_PROXY` upstream
//! (`.../tests/all/http_api_published_invoke_address.rs`). What is added here is the whole capture
//! lifecycle behind that address: the dial, the function's run, and the item another service holds
//! because of it.

use std::net::IpAddr;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::cfn_deployed_pipeline_on_a_started_emulator::{Started, REGION};
use crate::query_wire::opt_element;

/// The account this emulator serves, which the invocation grant's `SourceArn` carries.
const ACCOUNT: &str = ::engine::EMULATOR_ACCOUNT_ID;

/// The stack this suite deploys, the status it waits for, and the names the template gives the
/// function and the table — so nothing has to be read back out of the stack to address them.
const STACK: &str = "apigwv2-visitor-capture";
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";
const FUNCTION: &str = "apigwv2-visitor-capture-fn";
const TABLE: &str = "apigwv2-visitor-capture-visits";

/// The table's hash key, which is also the attribute the handler records the visitor under.
const KEY: &str = "visitor";

/// The reserved stage "that serves an api's root" (`$default`), reached with no stage segment in
/// the path at all, and the named stage the other api is deployed to, whose name a client appends
/// to the published value.
const ROOT_STAGE: &str = "$default";
const NAMED_STAGE: &str = "prod";

/// The two route keys both apis front with one `AWS_PROXY` integration: one carrying a `{name}`
/// path parameter, one carrying none.
const PARAMETER_ROUTE: &str = "GET /visits/{visitor}";
const COLLECTION_ROUTE: &str = "POST /visits";

/// The status a served request carries, which is the one the handler returns.
const SERVED: u16 = 200;

/// How long one invocation of the function is given, as its own `Timeout`.
const FUNCTION_TIMEOUT: u64 = 120;

/// How long to wait for work the emulator owes — a stack settling, a function reaching `Active`, a
/// table reaching `ACTIVE`, an auto-deployed stage coming to serve a route — and how long between
/// two looks. Generous on purpose, so a loaded host never decides the outcome; nothing here
/// asserts on elapsed time.
const BUDGET: Duration = Duration::from_secs(120);
const LOOK_AGAIN: Duration = Duration::from_millis(100);

/// The handler both apis front: it records the visitor the request names, the address the
/// connection came from and the api and stage that resolved the request, and answers the same four
/// values to the client — so what a row reads back is what the run itself stated.
const HANDLER: &str = r#"
import json
import os

import boto3


def handler(event, context):
    context_of = event["requestContext"]
    http = context_of["http"]
    parameters = event.get("pathParameters") or {}
    query = event.get("queryStringParameters") or {}
    captured = {
        "visitor": parameters.get("visitor") or query.get("visitor") or "anonymous",
        "sourceIp": http["sourceIp"],
        "apiId": context_of["apiId"],
        "stage": context_of["stage"],
    }
    boto3.client("dynamodb").put_item(
        TableName=os.environ["TABLE"],
        Item={name: {"S": value} for name, value in captured.items()},
    )
    return {
        "statusCode": 200,
        "headers": {"content-type": "application/json"},
        "body": json.dumps(captured),
    }
"#;

/// The template the suite deploys: the handler, archived into a deployment package by
/// CloudFormation, and the table it writes.
fn template() -> String {
    json!({
        "Transform": "AWS::Serverless-2016-10-31",
        "Resources": {
            "Capture": {
                "Type": "AWS::Serverless::Function",
                "Properties": {
                    "FunctionName": FUNCTION,
                    "Runtime": "python3.12",
                    "Handler": "index.handler",
                    "Timeout": FUNCTION_TIMEOUT,
                    "InlineCode": HANDLER,
                    "Environment": { "Variables": { "TABLE": TABLE } },
                    "Policies": [{ "DynamoDBCrudPolicy": { "TableName": TABLE } }],
                },
            },
            "Visits": {
                "Type": "AWS::Serverless::SimpleTable",
                "Properties": {
                    "TableName": TABLE,
                    "PrimaryKey": { "Name": KEY, "Type": "String" },
                },
            },
        },
    })
    .to_string()
}

/// A required string member of an answer.
fn member(what: &str, body: &Value, name: &str) -> String {
    body.get(name)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| panic!("setup {what:?}: must carry a non-empty {name:?}, got {body}"))
}

/// One signed API Gateway v2 control-plane call that has to answer `expected`, parsed.
fn apigatewayv2(
    emulator: &Started,
    what: &str,
    method: &str,
    path: &str,
    body: Option<Value>,
    expected: u16,
) -> Value {
    let payload = body.map(|value| value.to_string()).unwrap_or_default();
    let (status, text) = emulator.call(
        "apigateway",
        method,
        path,
        &[("content-type", "application/json")],
        payload.into_bytes(),
    );
    assert_eq!(
        status, expected,
        "setup {what:?}: must answer HTTP {expected}, got {status} with {text}; the log:\n{}",
        emulator.log()
    );
    serde_json::from_str(&text).unwrap_or(Value::Null)
}

/// One signed Amazon DynamoDB call over its `awsJson1_0` wire, parsed.
fn dynamodb(emulator: &Started, operation: &str, body: &Value) -> Value {
    let (status, text) = emulator.rpc(
        "dynamodb",
        &format!("DynamoDB_20120810.{operation}"),
        "application/x-amz-json-1.0",
        body,
    );
    assert_eq!(
        status, 200,
        "DynamoDB {operation} must answer 200, got {status} with {text}"
    );
    serde_json::from_str(&text).unwrap_or(Value::Null)
}

/// Create the stack and wait until it reports `CREATE_COMPLETE`.
fn deploy(emulator: &Started) {
    let body = template();
    let (status, text) = emulator.cloudformation(
        "CreateStack",
        &[
            ("StackName", STACK),
            ("TemplateBody", &body),
            // A template declaring a macro is acknowledged with CAPABILITY_AUTO_EXPAND, and the
            // role the transform synthesizes for the function with CAPABILITY_IAM.
            ("Capabilities.member.1", "CAPABILITY_IAM"),
            ("Capabilities.member.2", "CAPABILITY_AUTO_EXPAND"),
        ],
    );
    assert_eq!(
        status, 200,
        "setup: CreateStack must be accepted, got {status} with {text}; the log:\n{}",
        emulator.log()
    );
    let deadline = Instant::now() + BUDGET;
    let mut reported = String::new();
    let mut described = String::new();
    while Instant::now() < deadline {
        let (status, body) = emulator.cloudformation("DescribeStacks", &[("StackName", STACK)]);
        assert_eq!(
            status, 200,
            "setup: DescribeStacks must answer 200, got {status} with {body}"
        );
        reported = opt_element(&body, "StackStatus").unwrap_or_default();
        described = body;
        if reported == CREATE_COMPLETE
            || reported.ends_with("_FAILED")
            || reported.contains("ROLLBACK")
        {
            break;
        }
        std::thread::sleep(LOOK_AGAIN);
    }
    assert_eq!(
        reported, CREATE_COMPLETE,
        "setup: the stack must reach {CREATE_COMPLETE}, got {reported:?} with {described}; the \
         log:\n{}",
        emulator.log()
    );
}

/// The ARN Lambda reports for the function, once it reports it `Active` — "the function is ready
/// to be invoked" (`FunctionConfiguration$State`), which is the condition this waits on.
fn active_function_arn(emulator: &Started) -> String {
    let deadline = Instant::now() + BUDGET;
    let configuration = loop {
        let (status, text) = emulator.call(
            "lambda",
            "GET",
            &format!("/2015-03-31/functions/{FUNCTION}/configuration"),
            &[],
            Vec::new(),
        );
        assert_eq!(
            status, 200,
            "setup: GetFunctionConfiguration({FUNCTION:?}) must answer 200, got {status} {text}"
        );
        let reported: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        if reported.get("State").and_then(Value::as_str) == Some("Active")
            || Instant::now() >= deadline
        {
            break reported;
        }
        std::thread::sleep(LOOK_AGAIN);
    };
    assert_eq!(
        configuration.get("State").and_then(Value::as_str),
        Some("Active"),
        "setup: Lambda must report {FUNCTION:?} Active, got {configuration}"
    );
    member("GetFunctionConfiguration", &configuration, "FunctionArn")
}

/// Look until DynamoDB first reports the table `ACTIVE` — "you can perform read and write
/// operations only on an ACTIVE table" (`TableDescription$TableStatus`).
fn wait_until_table_active(emulator: &Started) {
    let deadline = Instant::now() + BUDGET;
    loop {
        let described = dynamodb(emulator, "DescribeTable", &json!({ "TableName": TABLE }));
        let status = described
            .get("Table")
            .and_then(|table| table.get("TableStatus"))
            .and_then(Value::as_str);
        if status == Some("ACTIVE") {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "setup: DynamoDB must report {TABLE:?} ACTIVE, got {described}"
        );
        std::thread::sleep(LOOK_AGAIN);
    }
}

/// Grant `apigateway.amazonaws.com` the invocation of the function, narrowed to every stage, method
/// and path of `api_id` — the grant a client makes beside each api it fronts a route with.
fn grant(emulator: &Started, api_id: &str) {
    let source_arn = format!("arn:aws:execute-api:{REGION}:{ACCOUNT}:{api_id}/*/*");
    let (status, text) = emulator.call(
        "lambda",
        "POST",
        &format!("/2015-03-31/functions/{FUNCTION}/policy"),
        &[("content-type", "application/json")],
        json!({
            "StatementId": format!("may-invoke-{api_id}"),
            "Action": "lambda:InvokeFunction",
            "Principal": "apigateway.amazonaws.com",
            "SourceArn": source_arn,
        })
        .to_string()
        .into_bytes(),
    );
    assert_eq!(
        status, 201,
        "setup: AddPermission({FUNCTION:?}, {source_arn:?}) must answer 201, got {status} {text}"
    );
}

/// One api of this suite: its id, the address it PUBLISHED split into the authority a client dials
/// and the path that address carries ahead of the stage, and the stage serving it.
struct Published {
    api_id: String,
    announced: String,
    authority: String,
    path: String,
    stage: &'static str,
}

impl Published {
    /// The invoke URL a client builds from the published value for `within`: the value itself with
    /// the stage name appended, which is the composition `Api$ApiEndpoint` documents — and nothing
    /// appended for the reserved stage that serves the api's root, which is that member's
    /// "typically".
    fn url(&self, within: &str) -> String {
        let stage = match self.stage == ROOT_STAGE {
            true => String::new(),
            false => format!("/{}", self.stage),
        };
        format!("https://{}{}{stage}{within}", self.authority, self.path)
    }
}

/// The authority a client dials and the path ahead of the stage, out of a published endpoint.
fn published_parts(announced: &str) -> (String, String) {
    let rest = announced
        .split_once("://")
        .map_or(announced, |(_scheme, rest)| rest);
    match rest.find('/') {
        Some(at) => (rest[..at].to_string(), rest[at..].to_string()),
        None => (rest.to_string(), String::new()),
    }
}

/// Create an api whose two routes both front one `AWS_PROXY` integration over `function_arn`,
/// deployed to `stage`, grant the gateway the invocation of the function for this api alone, and
/// answer the address the api published.
fn given_api(
    emulator: &Started,
    name: &str,
    function_arn: &str,
    stage: &'static str,
) -> Published {
    let api = apigatewayv2(
        emulator,
        "CreateApi",
        "POST",
        "/v2/apis",
        Some(json!({ "name": name, "protocolType": "HTTP" })),
        201,
    );
    let api_id = member("CreateApi", &api, "apiId");
    let announced = member("CreateApi", &api, "apiEndpoint");
    grant(emulator, &api_id);

    let integration = apigatewayv2(
        emulator,
        "CreateIntegration",
        "POST",
        &format!("/v2/apis/{api_id}/integrations"),
        Some(json!({
            "integrationType": "AWS_PROXY",
            "integrationUri": function_arn,
            "integrationMethod": "POST",
            "payloadFormatVersion": "2.0",
        })),
        201,
    );
    let integration_id = member("CreateIntegration", &integration, "integrationId");
    for route_key in [PARAMETER_ROUTE, COLLECTION_ROUTE] {
        apigatewayv2(
            emulator,
            "CreateRoute",
            "POST",
            &format!("/v2/apis/{api_id}/routes"),
            Some(json!({
                "routeKey": route_key,
                "target": format!("integrations/{integration_id}"),
            })),
            201,
        );
    }
    apigatewayv2(
        emulator,
        "CreateStage",
        "POST",
        &format!("/v2/apis/{api_id}/stages"),
        Some(json!({ "stageName": stage, "autoDeploy": true })),
        201,
    );

    let (authority, path) = published_parts(&announced);
    Published {
        api_id,
        announced,
        authority,
        path,
        stage,
    }
}

/// One request a CLIENT of a published stage makes: dialled at the address the api published,
/// carrying that authority as its `Host` and no credential at all.
fn requested(emulator: &Started, api: &Published, method: &str, within: &str) -> (u16, String) {
    let url = api.url(within);
    let response = emulator
        .client()
        .request(
            reqwest::Method::from_bytes(method.as_bytes()).expect("a usable method"),
            &url,
        )
        .header("host", &api.authority)
        .send()
        .unwrap_or_else(|error| {
            panic!(
                "nothing answered at {url}: {error}; the log:\n{}",
                emulator.log()
            )
        });
    let status = response.status().as_u16();
    (status, response.text().unwrap_or_default())
}

/// Look until the row's request is SERVED, and answer the last exchange seen: an auto-deployed
/// stage comes to serve its routes at an instant the emulator owes, so the condition is waited on
/// rather than a span slept.
fn served(emulator: &Started, api: &Published, method: &str, within: &str) -> (u16, String) {
    let deadline = Instant::now() + BUDGET;
    loop {
        let answered = requested(emulator, api, method, within);
        if answered.0 == SERVED || Instant::now() >= deadline {
            return answered;
        }
        std::thread::sleep(LOOK_AGAIN);
    }
}

/// The item the table holds under `visitor`, read through DynamoDB's own strongly consistent
/// `GetItem`, or `None` when it holds none.
fn item_under(emulator: &Started, visitor: &str) -> Option<Value> {
    dynamodb(
        emulator,
        "GetItem",
        &json!({
            "TableName": TABLE,
            "Key": { KEY: { "S": visitor } },
            "ConsistentRead": true,
        }),
    )
    .get("Item")
    .cloned()
}

/// One row: which api the client dials, the request it makes at the published address, and the
/// visitor the run must capture.
struct Row {
    case: &'static str,
    /// Whether the row dials the api deployed to a NAMED stage, whose name the client appends to
    /// the published value, rather than the one whose `$default` stage serves the api's root.
    named_stage: bool,
    method: &'static str,
    /// The path within the stage the client requests.
    within: &'static str,
    visitor: &'static str,
}

const ROWS: &[Row] = &[
    Row {
        case: "the recorded case: the $default stage reached with no stage segment, a GET whose \
               path parameter names the visitor",
        named_stage: false,
        method: "GET",
        within: "/visits/ada",
        visitor: "ada",
    },
    Row {
        case: "a named stage appended to the published value, the same parameterised route",
        named_stage: true,
        method: "GET",
        within: "/visits/grace",
        visitor: "grace",
    },
    Row {
        case: "a POST on the named stage's unparameterised route, the visitor named by the query \
               string",
        named_stage: true,
        method: "POST",
        within: "/visits?visitor=linus",
        visitor: "linus",
    },
    Row {
        case: "a POST on the root stage's unparameterised route, reached with no stage segment",
        named_stage: false,
        method: "POST",
        within: "/visits?visitor=edsger",
        visitor: "edsger",
    },
];

/// Whether `host` is one a client running on this machine DIALS as it stands: an address literal of
/// this machine's own interfaces, or the one name RFC 6761 reserves for the loopback interface. A
/// name in any other zone is one such a client resolves nowhere, which is what makes publishing it
/// publishing nothing.
fn dialable_on_this_machine(host: &str) -> bool {
    let bare = host.trim_matches(|character| character == '[' || character == ']');
    bare.parse::<IpAddr>().is_ok() || bare.eq_ignore_ascii_case("localhost")
}

/// RULE: the address an HTTP api published is one this emulator answers on, and the invoke URL a
/// client builds from it runs the matched route's `AWS_PROXY` function, whose capture of the
/// caller's address is held by DynamoDB and reported by its own reader.
#[test]
fn the_published_api_endpoint_captures_each_visitor_in_dynamodb() {
    let emulator = Started::start();
    deploy(&emulator);
    let arn = active_function_arn(&emulator);
    wait_until_table_active(&emulator);

    let root = given_api(&emulator, "visitor-capture-root", &arn, ROOT_STAGE);
    let named = given_api(&emulator, "visitor-capture-named", &arn, NAMED_STAGE);
    assert_ne!(
        root.api_id, named.api_id,
        "setup: two creates must mint two apis, got {:?} twice",
        root.api_id
    );

    // The published value itself: an `https` address whose host a client of this machine dials,
    // carrying a port it answers on and naming the api it serves — never a name this emulator
    // minted, which no resolver here answers for.
    for api in [&root, &named] {
        let case = api.stage;
        let announced = &api.announced;
        assert!(
            announced.starts_with("https://"),
            "case {case:?}: an HTTP api is invoked over https, got {announced:?}"
        );
        let (host, port) = api
            .authority
            .rsplit_once(':')
            .unwrap_or((api.authority.as_str(), ""));
        assert!(
            dialable_on_this_machine(host),
            "case {case:?}: expected a host a client of this machine dials, got {host:?} in \
             {announced:?}"
        );
        assert!(
            port.parse::<u16>().is_ok_and(|port| port != 0),
            "case {case:?}: expected the port the plane answers on, got {port:?} in {announced:?}"
        );
        assert!(
            api.path.contains(&api.api_id),
            "case {case:?}: an address several apis share names the api it serves in its path, \
             got {announced:?} for {:?}",
            api.api_id
        );
    }

    for row in ROWS {
        let case = row.case;
        let api = match row.named_stage {
            true => &named,
            false => &root,
        };
        assert_eq!(
            item_under(&emulator, row.visitor),
            None,
            "case {case:?}: the table must hold nothing under {:?} before the request",
            row.visitor
        );

        let (status, text) = served(&emulator, api, row.method, row.within);
        assert_eq!(
            status, SERVED,
            "case {case:?}: expected HTTP {SERVED} at {}, got {status} with {text}; the log:\n{}",
            api.url(row.within),
            emulator.log()
        );
        let answered: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        assert_eq!(
            answered.get("visitor").and_then(Value::as_str),
            Some(row.visitor),
            "case {case:?}: expected the function's capture of {:?}, got {text}",
            row.visitor
        );
        assert_eq!(
            answered.get("apiId").and_then(Value::as_str),
            Some(api.api_id.as_str()),
            "case {case:?}: expected the request resolved onto api {:?}, got {text}",
            api.api_id
        );
        assert_eq!(
            answered.get("stage").and_then(Value::as_str),
            Some(api.stage),
            "case {case:?}: expected the stage {:?} to have served it, got {text}",
            api.stage
        );
        // The address the event reports is the one the CONNECTION came from — this client dialled
        // the loopback interface the emulator's listeners are bound on — and never a label.
        let reported = answered
            .get("sourceIp")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let address = reported.parse::<IpAddr>().unwrap_or_else(|_| {
            panic!("case {case:?}: sourceIp must be a caller address, got {reported:?} in {text}")
        });
        assert!(
            address.is_loopback(),
            "case {case:?}: expected the address this client dialled from, got {address} in {text}"
        );

        // And the capture is real: the service that OWNS the record reports it under the key the
        // run wrote, with every value the run stated.
        let held = item_under(&emulator, row.visitor);
        let expected = json!({
            KEY: { "S": row.visitor },
            "sourceIp": { "S": reported },
            "apiId": { "S": api.api_id },
            "stage": { "S": api.stage },
        });
        assert_eq!(
            held,
            Some(expected.clone()),
            "case {case:?}: expected DynamoDB to hold {expected} under {:?}, got {held:?}",
            row.visitor
        );
    }
}
