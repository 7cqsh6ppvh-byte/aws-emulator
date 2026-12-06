// SPDX-License-Identifier: CC0-1.0

//! WHAT a deployed REST stage answers when the `AWS` integration behind it names the
//! SYNCHRONOUS start of an EXPRESS workflow and the execution input its request template
//! renders is larger than that input may be — driven across the four services the question
//! spans, mounted on ONE engine the way `core/router/src/lib.rs` mounts them.
//!
//! RULE: an operation member whose own documentation states its `@length` bound as a payload
//! size — "Length constraints apply to the payload size, and are expressed as bytes in UTF-8
//! encoding" (`smithy_query(query="operation",operation="StartSyncExecution")`, whose `input`
//! is `@length` 0..262144) — is measured in UTF-8 BYTES, and a value past that bound is
//! REFUSED with the service's own `ValidationException` naming the member and the size it may
//! hold, before any of the work the call asks for is started; relayed through an `AWS`
//! integration, that refusal document is the backend answer the integration response the api
//! declares maps, so a stage whose only integration response carries no `selectionPattern` —
//! "the regular expression (regex) pattern used to choose an integration response based on the
//! response from the back end" (`IntegrationResponse$selectionPattern`), so the one declaring
//! none is the api's catch-all — hands the client that document under its own status.
//!
//! Only a cross-service suite can pin it: the api, the stage and the integration are API
//! Gateway's, the bound and the refusal are Step Functions', the role whose grant lets the
//! call be made is IAM's, and whether the work ran at all is the table service's fact, so the
//! rule is observable only where all four are mounted on one engine.
//!
//! The rows differ along what the rule generalises over — how the rendered execution input
//! sits against the modelled bound: well inside it, exactly ON it, one byte past it, far past
//! it, and the case a CHARACTER count cannot tell from an accepted one (a two-byte-character
//! document of half as many characters as bytes, inside the bound in characters and past it in
//! bytes). Each row asserts what the client was answered AND what the table then holds, which
//! is what says a refused call started nothing.
//!
//! The IAM caller, the Step Functions execution role and the statement builders are
//! `crate::sfn_task_target_authorization`'s; `tests/all/main.rs` is one crate root, so this
//! suite mounts the services the question needs and borrows the rest.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::sfn_task_target_authorization::{allow, iam, logs_only, role, string, REGION};

/// The modelled maximum of `StartSyncExecutionInput$input` (`@length` 0..262144), which that
/// member's own documentation states as a size in UTF-8 bytes.
const MAX_INPUT_BYTES: usize = 262_144;

/// The table both state machines write, and the only place the work a served call did shows.
const TABLE: &str = "sfn-relay-items";

/// The stage the api is deployed to.
const STAGE: &str = "live";

/// The item every row addresses.
const ITEM_ID: &str = "w-1";

/// What the positive control stores, and so what the table still holds after every call the
/// bound refuses.
const CREATED_NAME: &str = "Widget";

/// See [`CREATED_NAME`].
const CREATED_VALUE: &str = "blue";

/// What a served UPDATE writes as the item's `value`.
///
/// A fixed marker rather than the payload the caller sent, because the Amazon States Language
/// holds the document a state hands its work to the SAME 262144-byte quota the start's own
/// `input` is held to ([`MAX_INPUT_BYTES`]): an input exactly on that bound is one the start
/// admits, and a `Task` whose `Arguments` then carried it WHOLE — beside the table, the key and
/// the expression — would be a document past the bound, which is the language's business and
/// not this rule's. What the item records is therefore the `name` the served start carried.
const UPDATED_VALUE: &str = "stored";

/// The media type the methods here are invoked with, and the key their templates are stored
/// under.
const JSON: &str = "application/json";

/// How long to wait between polls of a clock-owed transition, and the generous budget one is
/// given before the suite calls it a failure. Nothing here asserts on how long a transition
/// took: the condition is polled for until it holds.
const POLL: Duration = Duration::from_millis(50);

/// See [`POLL`].
const BUDGET: Duration = Duration::from_secs(120);

/// A trust policy letting API Gateway assume the role it is attached to, which is what makes
/// the integration's `credentials` a role this api may act as.
fn apigateway_trust() -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": "apigateway.amazonaws.com" },
            "Action": "sts:AssumeRole",
        }],
    })
}

/// What one call answered.
struct Answer {
    status: u16,
    body: Bytes,
}

impl Answer {
    /// The body as text.
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).to_string()
    }

    /// The body as text, CLIPPED: a synchronous start echoes the execution `input` back, so a
    /// failure message quoting a whole answer would quote the payload the row is about.
    fn clipped(&self) -> String {
        let text = self.text();
        match text.char_indices().nth(512) {
            Some((at, _)) => format!("{}\u{2026}", &text[..at]),
            None => text,
        }
    }

    /// The body as JSON, `Null` when it is neither JSON nor present.
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }
}

/// The four services this rule spans, over ONE engine.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(service_com_amazonaws_sfn_awsstepfunctions::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_dynamodb_dynamodb_20120810::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(
        service_com_amazonaws_apigateway_backplanecontrolservice::EmulatedService::new(engine),
    );
    router
}

/// A SigV4 `Authorization` header whose credential scope names `signing_name`, which is what
/// routes the request. The signature is never checked: this router runs with request
/// authentication off.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}/aws4_request, \
         SignedHeaders=host, Signature=0000"
    )
}

/// Dispatch one request as it arrives on the wire.
async fn dispatch(
    router: &MultiServiceRouter,
    method: &str,
    host: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Bytes,
) -> Answer {
    let mut builder = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{path}"))
        .header("host", host);
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    let response = router
        .dispatch(builder.body(body).expect("a well-formed request"))
        .await;
    let (parts, body) = response.into_parts();
    Answer {
        status: parts.status.as_u16(),
        body,
    }
}

/// One API Gateway control-plane call that has to answer `expected`.
async fn apigw_ok(
    router: &MultiServiceRouter,
    case: &str,
    method: &str,
    path: &str,
    body: Value,
    expected: u16,
) -> Value {
    let answer = dispatch(
        router,
        method,
        &format!("apigateway.{REGION}.amazonaws.com"),
        path,
        &[
            ("content-type", JSON),
            ("authorization", &authorization("apigateway")),
        ],
        Bytes::from(body.to_string()),
    )
    .await;
    assert_eq!(
        answer.status,
        expected,
        "setup {case:?}: expected HTTP {expected} from {method} {path}, got {} with {:?}",
        answer.status,
        answer.text()
    );
    answer.json()
}

/// One Amazon DynamoDB call over its own `awsJson1_0` wire that has to answer 200.
async fn ddb_ok(router: &MultiServiceRouter, case: &str, operation: &str, body: Value) -> Value {
    let answer = dispatch(
        router,
        "POST",
        &format!("dynamodb.{REGION}.amazonaws.com"),
        "/",
        &[
            ("content-type", "application/x-amz-json-1.0"),
            ("authorization", &authorization("dynamodb")),
            ("x-amz-target", &format!("DynamoDB_20120810.{operation}")),
        ],
        Bytes::from(body.to_string()),
    )
    .await;
    assert_eq!(
        answer.status,
        200,
        "setup {case:?}: expected HTTP 200 from DynamoDB {operation}, got {} with {:?}",
        answer.status,
        answer.text()
    );
    answer.json()
}

/// One Step Functions control-plane call that has to answer 200, over its own `awsJson1_0`
/// wire.
async fn sfn_ok(router: &MultiServiceRouter, case: &str, operation: &str, body: Value) -> Value {
    let answer = dispatch(
        router,
        "POST",
        &format!("states.{REGION}.amazonaws.com"),
        "/",
        &[
            ("content-type", "application/x-amz-json-1.0"),
            ("authorization", &authorization("states")),
            ("x-amz-target", &format!("AWSStepFunctions.{operation}")),
        ],
        Bytes::from(body.to_string()),
    )
    .await;
    assert_eq!(
        answer.status,
        200,
        "setup {case:?}: expected HTTP 200 from Step Functions {operation}, got {} with {:?}",
        answer.status,
        answer.text()
    );
    answer.json()
}

/// One request to the api's own invoke endpoint — the host
/// `{rest-api-id}.execute-api.{region}.amazonaws.com` — carrying no credential at all, as a
/// client of a method whose `authorizationType` is `NONE` sends it.
async fn invoke(
    router: &MultiServiceRouter,
    api: &str,
    verb: &str,
    path: &str,
    body: String,
) -> Answer {
    dispatch(
        router,
        verb,
        &format!("{api}.execute-api.{REGION}.amazonaws.com"),
        &format!("/{STAGE}{path}"),
        &[("content-type", JSON)],
        Bytes::from(body),
    )
    .await
}

/// The text of the first `<name>…</name>` element of an XML body.
fn xml_element(body: &str, name: &str) -> String {
    let open = format!("<{name}>");
    let close = format!("</{name}>");
    let start = body
        .find(&open)
        .unwrap_or_else(|| panic!("setup: no <{name}> in {body}"))
        + open.len();
    let end = body[start..]
        .find(&close)
        .unwrap_or_else(|| panic!("setup: no </{name}> in {body}"))
        + start;
    body[start..end].to_string()
}

/// The table every row's state machine writes, created through DynamoDB's own API and waited
/// for until that service first reports it `ACTIVE` — a table that is not is one no call lands
/// on.
async fn table(router: &MultiServiceRouter) {
    ddb_ok(
        router,
        "CreateTable",
        "CreateTable",
        json!({
            "TableName": TABLE,
            "KeySchema": [{ "AttributeName": "id", "KeyType": "HASH" }],
            "AttributeDefinitions": [{ "AttributeName": "id", "AttributeType": "S" }],
            "BillingMode": "PAY_PER_REQUEST",
        }),
    )
    .await;
    let deadline = Instant::now() + BUDGET;
    loop {
        let described = ddb_ok(
            router,
            "DescribeTable",
            "DescribeTable",
            json!({ "TableName": TABLE }),
        )
        .await;
        if described["Table"]["TableStatus"].as_str() == Some("ACTIVE") {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "setup: the table never reported ACTIVE, last {described}"
        );
        tokio::time::sleep(POLL).await;
    }
}

/// What the table holds for [`ITEM_ID`] as `(name, value)`, read through DynamoDB's OWN api so
/// it says what that service holds rather than what the stage answered. `None` for a key
/// holding no item.
async fn held(router: &MultiServiceRouter) -> Option<(String, String)> {
    let read = ddb_ok(
        router,
        "GetItem",
        "GetItem",
        json!({ "TableName": TABLE, "Key": { "id": { "S": ITEM_ID } } }),
    )
    .await;
    let item = read.get("Item")?;
    Some((
        item["name"]["S"].as_str().unwrap_or_default().to_string(),
        item["value"]["S"].as_str().unwrap_or_default().to_string(),
    ))
}

/// A JSONata-mode EXPRESS definition of one `Task` state whose `Resource` names the table
/// action `action` through the AWS SDK integration family and whose `Arguments` are `arguments`
/// — the shape the recording's relay fronts.
fn definition(action: &str, arguments: Value) -> String {
    json!({
        "QueryLanguage": "JSONata",
        "StartAt": "Write",
        "States": {
            "Write": {
                "Type": "Task",
                "Resource": format!("arn:aws:states:::aws-sdk:dynamodb:{action}"),
                "Arguments": arguments,
                "End": true,
            },
        },
    })
    .to_string()
}

/// The definition the positive control runs: the item the execution input names, stored whole.
fn put_definition() -> String {
    definition(
        "putItem",
        json!({
            "TableName": TABLE,
            "Item": {
                "id": { "S": "{% $states.input.id %}" },
                "name": { "S": "{% $states.input.name %}" },
                "value": { "S": "{% $states.input.value %}" },
            },
        }),
    )
}

/// The definition every sized row's method starts: the item the execution input names, its
/// `name` replaced with the one that input carried and its `value` with [`UPDATED_VALUE`].
fn update_definition() -> String {
    definition(
        "updateItem",
        json!({
            "TableName": TABLE,
            "Key": { "id": { "S": "{% $states.input.id %}" } },
            "UpdateExpression": "SET #n = :n, #v = :v",
            "ExpressionAttributeNames": { "#n": "name", "#v": "value" },
            "ExpressionAttributeValues": {
                ":n": { "S": "{% $states.input.name %}" },
                ":v": { "S": UPDATED_VALUE },
            },
        }),
    )
}

/// The execution input the request templates below render: the one document shape both legs
/// hand the workflow, written HERE too so a row can state its size in bytes exactly.
fn execution_input(id: &str, name: &str, value: &str) -> String {
    format!(r#"{{"id":"{id}","name":"{name}","value":"{value}"}}"#)
}

/// The bytes [`execution_input`] costs before any `value` is placed in it.
fn input_overhead(id: &str, name: &str) -> usize {
    execution_input(id, name, "").len()
}

/// An ASCII `value` that makes [`execution_input`] exactly `bytes` UTF-8 bytes long.
fn ascii_value(bytes: usize, id: &str, name: &str) -> String {
    "x".repeat(bytes - input_overhead(id, name))
}

/// A `value` of two-byte characters making [`execution_input`] exactly `bytes` UTF-8 bytes
/// long, and so about half as many CHARACTERS: the document a character count cannot tell from
/// an accepted one.
fn multi_byte_value(bytes: usize, id: &str, name: &str) -> String {
    let padding = bytes - input_overhead(id, name);
    // `ä` is one character and two bytes in UTF-8, which is what makes a document of this
    // shape pass a character count and fail a byte count.
    let mut value = "ä".repeat(padding / 2);
    if padding % 2 == 1 {
        value.push('x');
    }
    value
}

/// The request template of a method whose integration starts `machine`: a
/// `StartSyncExecution` input document whose execution `input` is [`execution_input`] built
/// from the call — the id from the path where there is one, the two attributes from the
/// request payload.
fn request_template(machine: &str, id: &str) -> String {
    // The execution input is itself a JSON STRING carrying a JSON document ("The string that
    // contains the JSON input data for the execution", `StartSyncExecutionInput$input`), so its
    // quotes are escaped inside the document the template renders.
    let document =
        execution_input(id, "$input.path('$.name')", "$input.path('$.value')").replace('"', r#"\""#);
    format!(r#"{{"stateMachineArn":"{machine}","input":"{document}"}}"#)
}

/// One method of the api: `PUT`/`POST` on `resource_id`, an `AWS` integration naming the
/// synchronous start of `machine` under `credentials`, and the ONE integration response the
/// api declares — no `selectionPattern`, so it is the catch-all every backend answer is mapped
/// through, passing the backend document out verbatim.
async fn given_method(
    router: &MultiServiceRouter,
    api: &str,
    resource_id: &str,
    verb: &str,
    machine: &str,
    credentials: &str,
    path_id: Option<&str>,
) {
    let case = format!("{verb} StartSyncExecution");
    let mut method = json!({ "authorizationType": "NONE" });
    if path_id.is_some() {
        method["requestParameters"] = json!({ "method.request.path.id": true });
    }
    apigw_ok(
        router,
        &case,
        "PUT",
        &format!("/restapis/{api}/resources/{resource_id}/methods/{verb}"),
        method,
        201,
    )
    .await;
    let id = path_id.unwrap_or("$input.path('$.id')");
    apigw_ok(
        router,
        &case,
        "PUT",
        &format!("/restapis/{api}/resources/{resource_id}/methods/{verb}/integration"),
        json!({
            "type": "AWS",
            // `integrationHttpMethod` travels under its `jsonName`, which is what
            // `smithy_query(query="operation",operation="PutIntegration")` reports for it.
            "httpMethod": "POST",
            "uri": format!("arn:aws:apigateway:{REGION}:states:action/StartSyncExecution"),
            "credentials": credentials,
            "passthroughBehavior": "NEVER",
            "requestTemplates": { JSON: request_template(machine, id) },
        }),
        201,
    )
    .await;
    apigw_ok(
        router,
        &case,
        "PUT",
        &format!("/restapis/{api}/resources/{resource_id}/methods/{verb}/responses/200"),
        json!({}),
        201,
    )
    .await;
    apigw_ok(
        router,
        &case,
        "PUT",
        &format!(
            "/restapis/{api}/resources/{resource_id}/methods/{verb}/integration/responses/200"
        ),
        json!({
            "statusCode": "200",
            "responseTemplates": { JSON: "$input.json('$')" },
        }),
        201,
    )
    .await;
}

/// One resource of the api under `parent`, answering its id.
async fn resource(router: &MultiServiceRouter, api: &str, parent: &str, part: &str) -> String {
    let created = apigw_ok(
        router,
        &format!("CreateResource({part})"),
        "POST",
        &format!("/restapis/{api}/resources/{parent}"),
        json!({ "pathPart": part }),
        201,
    )
    .await;
    string(&created, "id")
}

/// One sized row: how its rendered execution input sits against the modelled bound, and what
/// the stage must answer for it.
struct Row {
    case: &'static str,
    /// The `name` this row's update writes, which is also what distinguishes a served row's
    /// item from the one before it.
    name: &'static str,
    /// The `value` this row's update writes.
    value: String,
    /// The size in UTF-8 bytes of the execution input the template renders from this row.
    rendered_bytes: usize,
    /// Whether that input is inside the bound, and so whether the call is made at all.
    served: bool,
}

/// The rows, in the order they run: every refusal first, while the table still holds exactly
/// what the positive control wrote, then the two sizes the bound admits.
fn rows() -> Vec<Row> {
    let sized = |case: &'static str, name: &'static str, bytes: usize, served: bool, wide: bool| {
        let value = if wide {
            multi_byte_value(bytes, ITEM_ID, name)
        } else {
            ascii_value(bytes, ITEM_ID, name)
        };
        let rendered = execution_input(ITEM_ID, name, &value);
        assert_eq!(
            rendered.len(),
            bytes,
            "case {case:?}: the row's execution input is {bytes} bytes, got {}",
            rendered.len()
        );
        Row {
            case,
            name,
            value,
            rendered_bytes: bytes,
            served,
        }
    };
    vec![
        sized(
            "an execution input one byte past the bound",
            "Widget Over",
            MAX_INPUT_BYTES + 1,
            false,
            false,
        ),
        sized(
            // Fewer CHARACTERS than the bound, more BYTES: the case a character count cannot
            // tell from an accepted input.
            "an execution input past the bound in bytes alone",
            "Widget Wide",
            MAX_INPUT_BYTES + 56,
            false,
            true,
        ),
        sized(
            "an execution input far past the bound",
            "Widget Pro",
            300_000,
            false,
            false,
        ),
        sized(
            "an execution input well inside the bound",
            "Widget Lite",
            1_024,
            true,
            false,
        ),
        sized(
            "an execution input exactly on the bound",
            "Widget Max",
            MAX_INPUT_BYTES,
            true,
            false,
        ),
    ]
}

/// The `__type` discriminator of an awsJson error document, without its namespace.
fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or("<no __type>")
        .rsplit(['#', ':'])
        .next()
        .unwrap_or("<no __type>")
        .to_string()
}

/// Assert that the table holds `expected` as the item's `(name, value)` — what the last call
/// that reached the workflow left there.
async fn holds(router: &MultiServiceRouter, case: &str, expected: &(String, String)) {
    let stored = held(router).await;
    assert_eq!(
        stored.as_ref(),
        Some(expected),
        "case {case:?}: expected the table to hold {expected:?}, got {stored:?}"
    );
}

/// The members a failure message needs out of a relayed document, which are the small ones:
/// the run's outcome and the refusal's own envelope.
fn outcome(body: &Value) -> Value {
    let mut carried = ::serde_json::Map::new();
    for member in [
        "status",
        "error",
        "cause",
        "__type",
        "message",
        "executionArn",
    ] {
        if let Some(value) = body.get(member) {
            carried.insert(member.to_string(), value.clone());
        }
    }
    Value::Object(carried)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stage_relaying_a_sync_execution_start_answers_the_input_size_refusal() {
    let router = emulator();
    table(&router).await;

    let account = engine::emulator_account_id();
    let table_arn = format!("arn:aws:dynamodb:{REGION}:{account}:table/{TABLE}");

    // The role the state machines run as, trusted by Step Functions and granted the two table
    // writes their `Task` states make.
    let execution_role = role(
        &router,
        "SfnRelayExecutionRole",
        &json!({
            "Version": "2012-10-17",
            "Statement": [
                logs_only(),
                allow("dynamodb:PutItem", &table_arn),
                allow("dynamodb:UpdateItem", &table_arn),
            ],
        }),
    )
    .await;

    let created = sfn_ok(
        &router,
        "CreateStateMachine(create)",
        "CreateStateMachine",
        json!({
            "name": "relay-create",
            "definition": put_definition(),
            "roleArn": execution_role,
            "type": "EXPRESS",
        }),
    )
    .await;
    let create_machine = string(&created, "stateMachineArn");
    let created = sfn_ok(
        &router,
        "CreateStateMachine(update)",
        "CreateStateMachine",
        json!({
            "name": "relay-update",
            "definition": update_definition(),
            "roleArn": execution_role,
            "type": "EXPRESS",
        }),
    )
    .await;
    let update_machine = string(&created, "stateMachineArn");

    // The role the integrations are made under: trusted by API Gateway and granted the
    // synchronous start on both state machines by the ARNs Step Functions published for them.
    let integration_role = xml_element(
        &iam(
            &router,
            "CreateRole",
            &[
                ("RoleName", "ApiGatewayRelayRole".to_string()),
                (
                    "AssumeRolePolicyDocument",
                    apigateway_trust().to_string(),
                ),
            ],
        )
        .await,
        "Arn",
    );
    iam(
        &router,
        "PutRolePolicy",
        &[
            ("RoleName", "ApiGatewayRelayRole".to_string()),
            ("PolicyName", "inline".to_string()),
            (
                "PolicyDocument",
                json!({
                    "Version": "2012-10-17",
                    "Statement": [{
                        "Effect": "Allow",
                        "Action": "states:StartSyncExecution",
                        "Resource": [create_machine.clone(), update_machine.clone()],
                    }],
                })
                .to_string(),
            ),
        ],
    )
    .await;

    let api = apigw_ok(
        &router,
        "CreateRestApi",
        "POST",
        "/restapis",
        json!({ "name": "sfn-relay", "endpointConfiguration": { "types": ["REGIONAL"] } }),
        201,
    )
    .await;
    let api_id = string(&api, "id");
    let root = string(&api, "rootResourceId");
    let items = resource(&router, &api_id, &root, "items").await;
    let item = resource(&router, &api_id, &items, "{id}").await;
    given_method(
        &router,
        &api_id,
        &items,
        "POST",
        &create_machine,
        &integration_role,
        None,
    )
    .await;
    given_method(
        &router,
        &api_id,
        &item,
        "PUT",
        &update_machine,
        &integration_role,
        Some("$input.params('id')"),
    )
    .await;
    apigw_ok(
        &router,
        "CreateDeployment",
        "POST",
        &format!("/restapis/{api_id}/deployments"),
        json!({ "stageName": STAGE }),
        201,
    )
    .await;

    // The positive control: an input well inside the bound runs the workflow, and the stage
    // answers the synchronous start's own terminal document.
    let case = "the positive control, which stores the item";
    let answered = invoke(
        &router,
        &api_id,
        "POST",
        "/items",
        json!({ "id": ITEM_ID, "name": CREATED_NAME, "value": CREATED_VALUE }).to_string(),
    )
    .await;
    assert_eq!(
        answered.status,
        200,
        "case {case:?}: expected HTTP 200, got {} with {:?}",
        answered.status,
        answered.clipped()
    );
    let body = answered.json();
    assert_eq!(
        body.get("status").and_then(Value::as_str),
        Some("SUCCEEDED"),
        "case {case:?}: expected the run's terminal status, got {}",
        outcome(&body)
    );
    assert!(
        body.get("executionArn").and_then(Value::as_str).is_some(),
        "case {case:?}: expected the execution the start began, got {}",
        outcome(&body)
    );
    let mut expected = (CREATED_NAME.to_string(), CREATED_VALUE.to_string());
    holds(&router, case, &expected).await;

    for row in rows() {
        let case = row.case;
        let bytes = row.rendered_bytes;
        let answered = invoke(
            &router,
            &api_id,
            "PUT",
            &format!("/items/{ITEM_ID}"),
            json!({ "name": row.name, "value": row.value }).to_string(),
        )
        .await;
        // Every backend answer is mapped through the ONE integration response the api
        // declares, which carries no `selectionPattern` and so is the catch-all: the client
        // is answered under that response's status whichever way the start went.
        assert_eq!(
            answered.status,
            200,
            "case {case:?}: expected HTTP 200 for a {bytes}-byte execution input, got {} with \
             {:?}",
            answered.status,
            answered.clipped()
        );
        let body = answered.json();
        if row.served {
            assert_eq!(
                body.get("status").and_then(Value::as_str),
                Some("SUCCEEDED"),
                "case {case:?}: expected a {bytes}-byte execution input to run, got {}",
                outcome(&body)
            );
            expected = (row.name.to_string(), UPDATED_VALUE.to_string());
        } else {
            assert_eq!(
                error_code(&body),
                "ValidationException",
                "case {case:?}: expected the backend's own refusal of a {bytes}-byte execution \
                 input, got {}",
                outcome(&body)
            );
            let message = body
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or_default();
            assert!(
                message.contains(&MAX_INPUT_BYTES.to_string()),
                "case {case:?}: expected the refusal to state the {MAX_INPUT_BYTES}-byte limit, \
                 got {message:?}"
            );
            assert!(
                message.contains("'input'"),
                "case {case:?}: expected the refusal to name the member it bounds, got \
                 {message:?}"
            );
            assert!(
                body.get("executionArn").is_none(),
                "case {case:?}: expected no execution for a refused start, got {}",
                outcome(&body)
            );
        }
        // And what the TABLE holds says whether the workflow ran: a refused start wrote
        // nothing, so the item is still what the call before it left.
        holds(&router, case, &expected).await;
    }
}
