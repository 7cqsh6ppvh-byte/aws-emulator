// SPDX-License-Identifier: CC0-1.0

//! What a deployed method whose `AWS` integration names an AWS STEP FUNCTIONS action answers,
//! end to end over the wire.
//!
//! RULE: an `AWS` integration "integrat[es] the API method request with an AWS service action"
//! (`IntegrationType`) named by its `uri`
//! (`arn:aws:apigateway:{region}:{subdomain}:action/{service_api}`, `Integration$uri`), and a
//! JSON-RPC api names its operation in `X-Amz-Target` and carries every input of it in a JSON
//! document body — so a method whose `uri` names an action of the workflow api is served by
//! MAKING that operation against the service that owns the state machine, with the rendered
//! request template as its input document, authorized as `states:{Action}` on the resource that
//! document names in the ARN form that service publishes, and the method response carries what
//! that service answered, mapped by the integration response its status selects. Nothing of the
//! answer is invented: a start is visible as an execution of that state machine afterwards, and
//! a refusal is the service's own.
//!
//! The rows differ along what the rule generalises over: WHICH action of the api the `uri` names
//! (an asynchronous start, the synchronous start of an Express workflow, a listing that names no
//! resource of its own), whether the document the template renders names a name the service
//! accepts (a fresh execution name, one already taken by a run with another input, one carrying
//! a character the name rule forbids), and whether the role the integration is made under holds
//! the grant for the call.
//!
//! A second test pins the other half of the stage's order: the method's own REQUEST VALIDATOR
//! decides the call BEFORE the integration is reached, so a request missing a parameter the
//! method declares required is refused by the gateway and NO call is made — the state machine
//! holds no execution for it.

use bytes::Bytes;
use serde_json::{json, Value};

use crate::dynamodb_service_integration::given_role;
use crate::execute_api_data_plane::{
    deploy, integration_response, method_response, put_integration, put_method,
};
use crate::rest_api_lifecycle::{
    create_api, gateway_with_sfn_and_iam, resource_under, string_member, Gateway,
};
use crate::stage_request_validation::create_validator;

/// The region every request of this suite is addressed in.
const REGION: &str = "us-east-1";

/// The account this emulator serves, which is the account every ARN below is scoped to.
const ACCOUNT: &str = "000000000000";

/// The stage the api is deployed to.
const STAGE: &str = "live";

/// The STANDARD state machine the asynchronous starts address.
const MACHINE: &str = "orders";

/// The EXPRESS state machine the synchronous start addresses: `StartSyncExecution` "is not
/// available for STANDARD workflows"
/// (`smithy_query(query="operation",operation="StartSyncExecution")`).
const EXPRESS_MACHINE: &str = "orders-express";

/// An Amazon States Language definition that succeeds at once with a static result: one `Pass`
/// state, which is the smallest definition that runs to a terminal outcome.
const DEFINITION: &str =
    r#"{"StartAt":"Done","States":{"Done":{"Type":"Pass","Result":{"ok":true},"End":true}}}"#;

/// A role the integrations name as their `credentials`, which API Gateway may assume and whose
/// policies allow the calls the granted rows make.
const ROLE: &str = "apigateway-states";

/// A role that may be assumed but holds no grant for the call, so the service refuses it.
const UNGRANTED_ROLE: &str = "apigateway-states-ungranted";

/// The role the validated suite's integrations are made under.
const VALIDATED_ROLE: &str = "apigateway-states-validated";

/// The media type the workflow api's `awsJson1_0` wire form carries.
const JSON_RPC: &str = "application/x-amz-json-1.0";

/// The media type the method requests and the templates below are written for.
const JSON: &str = "application/json";

/// The ARN of the state machine `name`, in the form this api publishes one in:
/// `arn:partition:states:region:account-id:stateMachine:myStateMachine`
/// (`smithy_query(query="doc",shape="StartExecution")`) — the resource field separated from its
/// type by a COLON, which is also the form an identity-based policy for one is written on.
fn machine_arn(name: &str) -> String {
    format!("arn:aws:states:{REGION}:{ACCOUNT}:stateMachine:{name}")
}

/// Call one AWS Step Functions operation on the same router, as a client's SDK sends it.
async fn states(gateway: &Gateway, operation: &str, body: Value) -> (u16, Value) {
    let host = format!("states.{REGION}.amazonaws.com");
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", &host)
        .header("content-type", JSON_RPC)
        .header("x-amz-target", format!("AWSStepFunctions.{operation}"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/states\
                 /aws4_request, SignedHeaders=host, Signature=0"
            ),
        )
        .body(Bytes::from(body.to_string()))
        .expect("a well-formed request");
    let response = gateway.send(request).await;
    let status = response.status().as_u16();
    let payload = response.into_body().to_vec();
    (status, serde_json::from_slice(&payload).unwrap_or(Value::Null))
}

/// Create one state machine of `kind` through the owning service's own API, answering its ARN.
async fn given_machine(gateway: &Gateway, name: &str, kind: &str) -> String {
    let (status, created) = states(
        gateway,
        "CreateStateMachine",
        json!({
            "name": name,
            "definition": DEFINITION,
            "roleArn": format!("arn:aws:iam::{ACCOUNT}:role/StatesExecution"),
            "type": kind,
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "setup CreateStateMachine({name}): expected 200, got {status} {created:?}"
    );
    string_member(&created, "stateMachineArn", "CreateStateMachine")
}

/// The names of the executions the owning service reports for the state machine `arn`.
async fn listed_executions(gateway: &Gateway, arn: &str, case: &str) -> Vec<String> {
    let (status, listed) =
        states(gateway, "ListExecutions", json!({ "stateMachineArn": arn })).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected ListExecutions to answer 200, got {status} {listed:?}"
    );
    listed["executions"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: executions is a required member, got {listed:?}"))
        .iter()
        .filter_map(|execution| execution["name"].as_str())
        .map(str::to_string)
        .collect()
}

/// What the integration request's template renders as the operation's input document.
#[derive(Clone, Copy)]
enum Document {
    /// A start of the state machine the entry names, with the execution name taken from the
    /// request path and an input carrying that ticket, the account id of the call and the
    /// ATTEMPT marker — which is what makes two starts of one name differ in their input.
    Start {
        machine: &'static str,
        attempt: &'static str,
    },
    /// The empty document, which names no resource of its own: a listing.
    Empty,
}

impl Document {
    /// The `requestTemplates` entry that renders it.
    fn template(self) -> String {
        match self {
            Self::Start { machine, attempt } => {
                // The execution input is itself a JSON STRING carrying a JSON document, which
                // is the member's own form ("The string that contains the JSON input data for
                // the execution", `StartExecutionInput$input`), so its braces and quotes are
                // escaped inside the document the template renders.
                let ticket = r#"\"ticket\":\"$input.params('ticket')\""#;
                let account = r#"\"account\":\"$context.accountId\""#;
                let attempt = format!(r#"\"attempt\":\"{attempt}\""#);
                format!(
                    r#"{{"stateMachineArn":"{arn}","name":"$input.params('ticket')","#,
                    arn = machine_arn(machine),
                ) + &format!(r#""input":"{{{ticket},{account},{attempt}}}"}}"#)
            }
            Self::Empty => "{}".to_string(),
        }
    }
}

/// One method of the api: the path it is reached by, the action its integration names, the
/// document its template renders, the role the call is made under, and what the row expects of
/// the answer.
struct Row {
    case: &'static str,
    path_part: &'static str,
    /// The operation the `action` form of the `uri` names.
    action: &'static str,
    document: Document,
    /// Whether the integration names the role that may make the call, or the one that may not.
    granted: bool,
    /// The last path segment the invoke addresses, which the template reads the execution name
    /// out of.
    ticket: &'static str,
    /// The status the caller is answered with.
    expected_status: u16,
    /// Fragments the answered body carries.
    expected_body: &'static [&'static str],
}

/// The methods this suite deploys, in the order the invokes below run them: the start that finds
/// the name taken follows the one that took it.
const ROWS: &[Row] = &[
    Row {
        case: "an asynchronous start whose document names the machine and a fresh name",
        path_part: "start",
        action: "StartExecution",
        document: Document::Start {
            machine: MACHINE,
            attempt: "first",
        },
        granted: true,
        ticket: "ticket-1",
        expected_status: 200,
        expected_body: &["executionArn", "ticket-1"],
    },
    Row {
        case: "the synchronous start of an Express workflow, another action of the same api",
        path_part: "sync",
        action: "StartSyncExecution",
        document: Document::Start {
            machine: EXPRESS_MACHINE,
            attempt: "first",
        },
        granted: true,
        ticket: "ticket-sync",
        expected_status: 200,
        expected_body: &[r#""status":"SUCCEEDED""#, r#"\"ok\":true"#],
    },
    Row {
        case: "a listing, whose document names no resource of its own and which is authorized \
               on every state machine of the Region",
        path_part: "machines",
        action: "ListStateMachines",
        document: Document::Empty,
        granted: true,
        ticket: "unused",
        expected_status: 200,
        expected_body: &["stateMachines", MACHINE],
    },
    Row {
        case: "a start re-using an execution name the machine holds for a run with another \
               input, which the service refuses and the api's 4xx mapping turns into a 409",
        path_part: "restart",
        action: "StartExecution",
        document: Document::Start {
            machine: MACHINE,
            attempt: "retry",
        },
        granted: true,
        ticket: "ticket-1",
        expected_status: 409,
        expected_body: &["ExecutionAlreadyExists"],
    },
    Row {
        case: "a start whose name carries a character the name rule forbids, which the service \
               refuses as an invalid name",
        path_part: "start",
        action: "StartExecution",
        document: Document::Start {
            machine: MACHINE,
            attempt: "first",
        },
        granted: true,
        ticket: "ticket~2",
        expected_status: 409,
        expected_body: &["InvalidName", "ticket~2"],
    },
    Row {
        case: "a start the integration's role may not make, refused on the state machine's own \
               ARN",
        path_part: "denied",
        action: "StartExecution",
        document: Document::Start {
            machine: MACHINE,
            attempt: "first",
        },
        granted: false,
        ticket: "ticket-3",
        expected_status: 409,
        expected_body: &[
            "AccessDeniedException",
            "states:StartExecution",
            // The resource is the one the OWNING service publishes, which is what a grant has
            // to cover.
            "arn:aws:states:us-east-1:000000000000:stateMachine:orders",
        ],
    },
];

/// Stand one method up on `{path_part}/{ticket}`: the method, its `AWS` integration to the
/// row's action, and the two integration responses that map what the service answers — the
/// success branch, passed through, and the 4xx branch, which carries the service's own refusal
/// under the 409 this api publishes for a start it could not make.
async fn given_method(gateway: &Gateway, api: &str, root: &str, row: &Row, role: &str) {
    let parent = resource_under(gateway, api, root, row.path_part).await;
    let resource = resource_under(gateway, api, &parent, "{ticket}").await;
    put_method(
        gateway,
        api,
        &resource,
        "POST",
        json!({
            "authorizationType": "NONE",
            "requestParameters": { "method.request.path.ticket": true },
        }),
    )
    .await;
    put_integration(
        gateway,
        api,
        &resource,
        "POST",
        json!({
            "type": "AWS",
            "httpMethod": "POST",
            "uri": format!("arn:aws:apigateway:{REGION}:states:action/{}", row.action),
            "credentials": role,
            "requestTemplates": { JSON: row.document.template() },
        }),
    )
    .await;
    for (status, pattern) in [("200", None), ("409", Some(r"4\d{2}"))] {
        method_response(gateway, api, &resource, "POST", status, json!({})).await;
        let mut response = json!({ "responseTemplates": { JSON: "$input.body" } });
        if let Some(pattern) = pattern {
            response["selectionPattern"] = json!(pattern);
        }
        integration_response(gateway, api, &resource, "POST", status, response).await;
    }
}

/// Issue one invoke of the api's deployed stage at `path`, carrying `query` and `headers`.
async fn invoke(
    gateway: &Gateway,
    api: &str,
    path: &str,
    query: &str,
    headers: &[(&str, &str)],
) -> (u16, String) {
    let host = format!("{api}.execute-api.{REGION}.amazonaws.com");
    let mut builder = http::Request::builder()
        .method("POST")
        .uri(format!("https://{host}/{STAGE}{path}{query}"))
        .header("host", &host)
        .header("content-type", JSON);
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    let request = builder
        .body(Bytes::from_static(b"{}"))
        .expect("the invoke request is well formed");
    let response = gateway.send(request).await;
    let status = response.status().as_u16();
    let body = String::from_utf8_lossy(&response.into_body()).into_owned();
    (status, body)
}

#[tokio::test]
async fn an_aws_integration_naming_a_workflow_action_makes_that_call_against_the_owning_service() {
    let gateway = gateway_with_sfn_and_iam();

    let machine = given_machine(&gateway, MACHINE, "STANDARD").await;
    given_machine(&gateway, EXPRESS_MACHINE, "EXPRESS").await;

    // The granted role holds the two start actions on the two state machines by their own ARNs,
    // and the listing on every state machine of the Region — the three grants the rows need,
    // each written the way this api publishes the resource.
    let granted = given_role(
        &gateway,
        ROLE,
        json!({
            "Version": "2012-10-17",
            "Statement": [
                {
                    "Effect": "Allow",
                    "Action": ["states:StartExecution", "states:StartSyncExecution"],
                    "Resource": [machine_arn(MACHINE), machine_arn(EXPRESS_MACHINE)],
                },
                {
                    "Effect": "Allow",
                    "Action": "states:ListStateMachines",
                    "Resource": machine_arn("*"),
                },
            ],
        }),
    )
    .await;
    let ungranted = given_role(
        &gateway,
        UNGRANTED_ROLE,
        json!({
            "Version": "2012-10-17",
            "Statement": [{
                "Effect": "Allow",
                "Action": "states:DescribeStateMachine",
                "Resource": "*",
            }],
        }),
    )
    .await;

    let (api, root) = create_api(&gateway, "states-integration").await;
    let mut stood_up: Vec<&str> = Vec::new();
    for row in ROWS {
        if stood_up.contains(&row.path_part) {
            continue;
        }
        stood_up.push(row.path_part);
        let role = if row.granted { &granted } else { &ungranted };
        given_method(&gateway, &api, &root, row, role).await;
    }
    deploy(&gateway, &api, STAGE).await;

    for row in ROWS {
        let case = row.case;
        let path = format!("/{}/{}", row.path_part, row.ticket);
        let (status, body) = invoke(&gateway, &api, &path, "", &[]).await;
        assert_eq!(
            status, row.expected_status,
            "case {case:?}: expected HTTP {}, got {status} with {body:?}",
            row.expected_status
        );
        for fragment in row.expected_body {
            assert!(
                body.contains(fragment),
                "case {case:?}: expected a body carrying {fragment:?}, got {body:?}"
            );
        }
    }

    // The starts reached the STATE MACHINE: the owning service reports exactly the executions
    // the served calls began — the one fresh name, and nothing for the three starts the service
    // refused — which is what makes the calls real rather than answers shaped like them.
    let listed = listed_executions(&gateway, &machine, "the served starts").await;
    assert_eq!(
        listed,
        vec!["ticket-1".to_string()],
        "expected the machine to hold exactly the execution the served start began, got {listed:?}"
    );

    // And that execution carries the document the template rendered, read back through the
    // owning service's own report of it.
    let started = listed_arns(&gateway, &machine).await;
    let (status, described) = states(
        &gateway,
        "DescribeExecution",
        json!({ "executionArn": started.first().expect("the served start's execution") }),
    )
    .await;
    assert_eq!(
        status, 200,
        "expected DescribeExecution to answer 200, got {status} {described:?}"
    );
    let input: Value = serde_json::from_str(described["input"].as_str().unwrap_or_default())
        .unwrap_or_else(|error| {
            panic!("the execution input must be JSON, got {described:?}: {error}")
        });
    assert_eq!(
        input,
        json!({ "ticket": "ticket-1", "account": ACCOUNT, "attempt": "first" }),
        "expected the execution input the template rendered, got {input:?}"
    );
}

/// The ARNs the owning service reports for the executions of the state machine `arn`.
async fn listed_arns(gateway: &Gateway, arn: &str) -> Vec<String> {
    let (_, listed) = states(gateway, "ListExecutions", json!({ "stateMachineArn": arn })).await;
    listed["executions"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|execution| execution["executionArn"].as_str())
        .map(str::to_string)
        .collect()
}

/// One validated method: the parameter it declares required, what the invoke sends, and what the
/// row expects of the answer and of the state machine afterwards.
struct ValidatedRow {
    case: &'static str,
    /// The path part of the method, which is also the name of the state machine it starts: one
    /// machine per row, so the executions one row's method began cannot be mistaken for
    /// another's.
    path_part: &'static str,
    /// The `requestParameters` expression the method declares required.
    expression: &'static str,
    /// The query string the invoke carries, including its leading `?`, or the empty string.
    query: &'static str,
    /// The headers the invoke carries.
    headers: &'static [(&'static str, &'static str)],
    /// The status the caller is answered with.
    expected_status: u16,
    /// A fragment the answered body carries.
    expected_body: &'static str,
    /// The execution name the state machine holds afterwards, or `None` where the validator
    /// refused the request and no call was made.
    started: Option<&'static str>,
}

const VALIDATED_ROWS: &[ValidatedRow] = &[
    ValidatedRow {
        case: "a required querystring the request does not carry",
        path_part: "q-missing",
        expression: "method.request.querystring.runId",
        query: "",
        headers: &[],
        expected_status: 400,
        expected_body: "Missing required request parameters: [runId]",
        started: None,
    },
    ValidatedRow {
        case: "the same declaration with the required querystring carried",
        path_part: "q-carried",
        expression: "method.request.querystring.runId",
        query: "?runId=r-1",
        headers: &[],
        expected_status: 200,
        expected_body: "executionArn",
        started: Some("q-carried-run"),
    },
    ValidatedRow {
        case: "a required header the request does not carry",
        path_part: "h-missing",
        expression: "method.request.header.X-Run",
        query: "",
        headers: &[],
        expected_status: 400,
        expected_body: "Missing required request parameters: [X-Run]",
        started: None,
    },
    ValidatedRow {
        case: "the same declaration with the required header carried",
        path_part: "h-carried",
        expression: "method.request.header.X-Run",
        query: "",
        headers: &[("x-run", "r-2")],
        expected_status: 200,
        expected_body: "executionArn",
        started: Some("h-carried-run"),
    },
];

#[tokio::test]
async fn the_methods_request_validator_decides_the_call_before_the_workflow_action_is_made() {
    let gateway = gateway_with_sfn_and_iam();

    // One grant per row's own state machine, so a served row's call is allowed and a refused
    // row's absence of an execution is the validator's doing rather than a missing grant.
    let role = given_role(
        &gateway,
        VALIDATED_ROLE,
        json!({
            "Version": "2012-10-17",
            "Statement": [{
                "Effect": "Allow",
                "Action": "states:StartExecution",
                "Resource": VALIDATED_ROWS
                    .iter()
                    .map(|row| machine_arn(row.path_part))
                    .collect::<Vec<_>>(),
            }],
        }),
    )
    .await;

    let (api, root) = create_api(&gateway, "states-validated").await;
    let validator = create_validator(&gateway, &api, "parameters", false, true).await;

    for row in VALIDATED_ROWS {
        given_machine(&gateway, row.path_part, "STANDARD").await;
        let parent = resource_under(&gateway, &api, &root, row.path_part).await;
        let resource = resource_under(&gateway, &api, &parent, "{ticket}").await;
        let mut request_parameters = serde_json::Map::new();
        request_parameters.insert("method.request.path.ticket".to_string(), json!(true));
        request_parameters.insert(row.expression.to_string(), json!(true));
        put_method(
            &gateway,
            &api,
            &resource,
            "POST",
            json!({
                "authorizationType": "NONE",
                "requestValidatorId": validator,
                "requestParameters": Value::Object(request_parameters),
            }),
        )
        .await;
        put_integration(
            &gateway,
            &api,
            &resource,
            "POST",
            json!({
                "type": "AWS",
                "httpMethod": "POST",
                "uri": format!("arn:aws:apigateway:{REGION}:states:action/StartExecution"),
                "credentials": role,
                "requestTemplates": {
                    JSON: Document::Start {
                        machine: row.path_part,
                        attempt: "first",
                    }
                    .template(),
                },
            }),
        )
        .await;
        method_response(&gateway, &api, &resource, "POST", "200", json!({})).await;
        integration_response(
            &gateway,
            &api,
            &resource,
            "POST",
            "200",
            json!({ "responseTemplates": { JSON: "$input.body" } }),
        )
        .await;
    }
    deploy(&gateway, &api, STAGE).await;

    for row in VALIDATED_ROWS {
        let case = row.case;
        let ticket = row.started.unwrap_or("not-started");
        let path = format!("/{}/{ticket}", row.path_part);
        let (status, body) = invoke(&gateway, &api, &path, row.query, row.headers).await;
        assert_eq!(
            status, row.expected_status,
            "case {case:?}: expected HTTP {}, got {status} with {body:?}",
            row.expected_status
        );
        assert!(
            body.contains(row.expected_body),
            "case {case:?}: expected a body carrying {:?}, got {body:?}",
            row.expected_body
        );
        let listed = listed_executions(&gateway, &machine_arn(row.path_part), case).await;
        let expected: Vec<String> = row.started.map(str::to_string).into_iter().collect();
        assert_eq!(
            listed, expected,
            "case {case:?}: expected the machine to hold {expected:?}, got {listed:?}"
        );
    }
}
