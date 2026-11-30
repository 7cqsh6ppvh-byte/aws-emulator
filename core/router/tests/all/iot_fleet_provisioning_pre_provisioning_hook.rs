// SPDX-License-Identifier: CC0-1.0

//! The PRE-PROVISIONING HOOK of a fleet-provisioning template, followed over the real
//! `MultiServiceRouter` from the device's own MQTT session to the thing registry the run wrote.
//!
//! RULE: a provisioning template that carries a `preProvisioningHook` admits nothing on its
//! own. Every fleet-provisioning request made on
//! `$aws/provisioning-templates/{templateName}/provision/json` is handed to the hook's function
//! first — as the IoT service principal, so only the FUNCTION's own resource-based policy for
//! `lambda:InvokeFunction` narrowed by the invoking TEMPLATE's ARN admits the call — with the
//! certificate the request proved ownership of and the parameters it supplied, and the device
//! is provisioned ONLY when the function answers
//! `allowProvisioning` true. A request the hook did
//! not allow is answered on that topic's `rejected` child with the access denial AWS words for
//! it (403 / `AccessDenied` / `Access Denied`) and nothing is provisioned, so the thing the
//! template would have registered does not exist afterwards. An answer that DOES allow it
//! carries `parameterOverrides`, and those values join the parameter values the template is
//! rendered with: a `{"Ref": "<name>"}` to an override resolves exactly as one to a parameter
//! the device sent, and where both carry the same name the hook's value is the one that stands.
//! A hook that answered no verdict at all — the invocation its policy does not admit — allows
//! nothing either, so nothing is provisioned for it.
//!
//! Three crates have to agree for that to hold — the IoT control plane holds the template and
//! runs the provisioning walk, the broker below it carries the device's session, and Lambda
//! decides the invocation against the function's resource policy and RUNS its package — so the
//! suite lives here: a crate-local suite can only ever see one side of it. The verdict is a real
//! run of a real handler, and the attributes asserted below are read back through
//! `DescribeThing`, so what is judged is the registry's own state and not one answer's claim.
//!
//! A template appears here for one reason only: it is what archives inline handler source into a
//! deployment package this emulator can run, and it carries the two IAM roles the function and
//! the provisioning run need. Nothing under test is declared in it — every template, grant and
//! provisioning request below is made through the service APIs and the device's own wire.
//!
//! The rows differ along what the rule generalises over: whether the template carries a hook at
//! all, whether the hook's function admits the invocation, what verdict it answers, whether its
//! answer supplies overrides, whether the template references an override the hook computed from
//! the request it was handed, and whether an override's name is one the device also sent. Each
//! row provisions under its own template, with its own serial, so no row can pass by reading
//! another's state.
//!
//! The session is a real socket to the published address, with the packets laid out by the same
//! maintained MQTT codec a device library uses, and every wait is on a CONDITION (a packet the
//! broker writes, a status a service reports) under a generous deadline.

use std::sync::Arc;
use std::time::{Duration, Instant};

use aws_emulator_router::{build_router, InMemoryEngine};
use serde_json::{json, Map, Value};
use service_com_amazonaws_iotdataplane_iotmoonrakerservice::state::iot_mqtt_broker::mqttbytes::{
    v4, QoS,
};
use smithy_server_runtime::{EndpointUrl, MultiServiceRouter};

use crate::iot_shadow_reserved_topic_push::{discover, Device, SERVED_AT};
use crate::query_wire::{form_encode, opt_element, outputs_of};

/// Keep this at or above `boot_serve.rs`'s stack: the same assembly runs here.
const BOOT_STACK_SIZE: usize = 64 * 1024 * 1024;

/// The Region every request below is signed for — the one the shared endpoint discovery signs
/// for, so the broker's address, the template's ARN and the function's all belong to it.
const REGION: &str = "ap-south-1";

/// The account this emulator serves, which every ARN below carries.
const ACCOUNT: &str = ::engine::EMULATOR_ACCOUNT_ID;

/// The stack that archives the hook's handler into a deployment package, and the status it has
/// to reach.
const STACK: &str = "iot-pre-provisioning-hook";
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";

/// The function every hooked template below names, and the runtime it runs.
const HOOK_FUNCTION: &str = "iot-pph-gate";
const RUNTIME: &str = "python3.12";

/// How long one invocation of the hook is given. Well past what a run needs on any host:
/// what is under test is the hook's wiring, not how fast an interpreter gets through it.
const FUNCTION_TIMEOUT: u64 = 120;

/// Where Lambda binds the collection the function is read and permissioned under.
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// The `State` the function has to report before an invocation of it is accepted.
const ACTIVE: &str = "Active";

/// The IAM action an invocation performs, the principal AWS IoT invokes a hook as, the principal
/// Lambda runs a function as, and the principal a provisioning template provisions as.
const INVOKE_ACTION: &str = "lambda:InvokeFunction";
const IOT_PRINCIPAL: &str = "iot.amazonaws.com";
const LAMBDA_PRINCIPAL: &str = "lambda.amazonaws.com";

/// How long an observation of work the CLOCK owes — the stack settling, the function going
/// `Active` — waits before calling it a hang, and how long between two looks. Generous: a row
/// fails only when the work did not happen at all, so a loaded host cannot decide the outcome.
const DEADLINE: Duration = Duration::from_secs(120);
/// See [`DEADLINE`].
const LOOK_AGAIN: Duration = Duration::from_millis(100);

/// The reserved topic a device asks for a certificate of its own on.
const CREATE_CERTIFICATE_TOPIC: &str = "$aws/certificates/create/json";

/// The `Site` value the hook admits, and the one it refuses: the hook decides on the parameters
/// the request supplied, which is the whole point of handing them to it.
const APPROVED_SITE: &str = "approved";
const REFUSED_SITE: &str = "quarantine";

/// The value the hook's answer supplies for `Site`, which is a name the device sends too.
const OVERRIDDEN_SITE: &str = "overridden";

/// The value the hook's answer supplies for the `Gate` parameter no device sends.
const GATE_VALUE: &str = "passed";

/// The hook's handler: it answers the verdict the request's own parameters decide, and shapes
/// what is provisioned with values computed from the event it was handed — the parameter names,
/// the serial reversed, and the certificate the request proved ownership of.
const HOOK_HANDLER: &str = r#"
def handler(event, context):
    parameters = event.get("parameters", {})
    if parameters.get("Site") != "approved":
        return {"allowProvisioning": False}
    serial = parameters.get("SerialNumber", "")
    return {
        "allowProvisioning": True,
        "parameterOverrides": {
            "Gate": "passed",
            "HookKeys": ",".join(sorted(parameters.keys())),
            "HookSerial": serial[::-1],
            "HookCertificate": event.get("certificateId", ""),
            "Site": "overridden",
        },
    }
"#;

/// The ARN of the hook's function, which is what a template's `preProvisioningHook` names.
fn function_arn() -> String {
    format!("arn:aws:lambda:{REGION}:{ACCOUNT}:function:{HOOK_FUNCTION}")
}

/// The ARN of one provisioning template, which is the `aws:SourceArn` a grant for its hook
/// invocations is narrowed by.
fn template_arn(template_name: &str) -> String {
    format!("arn:aws:iot:{REGION}:{ACCOUNT}:provisioningtemplate/{template_name}")
}

/// The template the stack is deployed with: the function whose inline source it archives into a
/// deployment package, its execution role, and the role a provisioning template provisions
/// under. Nothing under test is declared here.
fn stack_template() -> String {
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": {
            "HookRole": {
                "Type": "AWS::IAM::Role",
                "Properties": {
                    "AssumeRolePolicyDocument": {
                        "Version": "2012-10-17",
                        "Statement": [{
                            "Effect": "Allow",
                            "Principal": { "Service": LAMBDA_PRINCIPAL },
                            "Action": "sts:AssumeRole",
                        }],
                    },
                },
            },
            // A provisioning template provisions under a role AWS IoT assumes, so the template
            // create is refused outright unless the role TRUSTS that service principal.
            "ProvisioningRole": {
                "Type": "AWS::IAM::Role",
                "Properties": {
                    "AssumeRolePolicyDocument": {
                        "Version": "2012-10-17",
                        "Statement": [{
                            "Effect": "Allow",
                            "Principal": { "Service": IOT_PRINCIPAL },
                            "Action": "sts:AssumeRole",
                        }],
                    },
                    "Policies": [{
                        "PolicyName": "provision-things",
                        "PolicyDocument": {
                            "Version": "2012-10-17",
                            "Statement": [{
                                "Effect": "Allow",
                                "Action": [
                                    "iot:CreateThing",
                                    "iot:UpdateCertificate",
                                    "iot:AttachThingPrincipal",
                                ],
                                "Resource": "*",
                            }],
                        },
                    }],
                },
            },
            "Hook": {
                "Type": "AWS::Lambda::Function",
                "Properties": {
                    "FunctionName": HOOK_FUNCTION,
                    "Runtime": RUNTIME,
                    "Handler": "index.handler",
                    "Timeout": FUNCTION_TIMEOUT,
                    "Role": { "Fn::GetAtt": ["HookRole", "Arn"] },
                    "Code": { "ZipFile": HOOK_HANDLER },
                },
            },
        },
        "Outputs": {
            "ProvisioningRoleArn": { "Value": { "Fn::GetAtt": ["ProvisioningRole", "Arn"] } },
        },
    })
    .to_string()
}

/// What one row's request must come to.
enum Outcome {
    /// The device was provisioned, and the thing the registry then holds carries these
    /// attributes — built from the row's serial and the id of the certificate the device created,
    /// because an override the hook computed from the event is a value no row can write down.
    Registered(fn(&str, &str) -> Value),
    /// The request was refused, with this `statusCode` and `errorCode`, and the `errorMessage`
    /// where the refusal class fixes one; nothing was provisioned.
    Refused {
        status: i64,
        code: &'static str,
        message: Option<&'static str>,
    },
}

/// One device provisioned, or refused, under its own template.
struct Row {
    case: &'static str,
    /// The template the device provisions with, and the client id its session carries.
    /// `TemplateName`'s pattern is `^[0-9A-Za-z_-]+$`.
    template_name: &'static str,
    client_id: &'static str,
    /// Whether the template carries the hook at all.
    hooked: bool,
    /// Whether the hook's function is permissioned for THIS template's invocations.
    granted: bool,
    /// The `Site` the device's request supplies, which is what the hook decides on.
    site: &'static str,
    /// The serial the device's request supplies, which is the thing's name.
    serial: &'static str,
    /// The `AttributePayload` the template's thing resource declares.
    attribute_payload: Value,
    outcome: Outcome,
}

/// Every row, in the order they provision.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a hook that does not allow the request",
            template_name: "pph-denied",
            client_id: "pph-device-denied",
            hooked: true,
            granted: true,
            site: REFUSED_SITE,
            serial: "pph-denied-1",
            attribute_payload: json!({"gate": {"Ref": "Gate"}}),
            outcome: Outcome::Refused {
                status: 403,
                code: "AccessDenied",
                message: Some("Access Denied"),
            },
        },
        Row {
            case: "a hook that allows it and supplies the override the template references",
            template_name: "pph-override",
            client_id: "pph-device-override",
            hooked: true,
            granted: true,
            site: APPROVED_SITE,
            serial: "pph-allowed-1",
            attribute_payload: json!({"gate": {"Ref": "Gate"}}),
            outcome: Outcome::Registered(|_serial, _certificate_id| json!({"gate": GATE_VALUE})),
        },
        Row {
            case: "overrides the hook computed from the request it was handed — its parameters \
                   and the certificate it proved — beside a device-sent parameter",
            template_name: "pph-computed",
            client_id: "pph-device-computed",
            hooked: true,
            granted: true,
            site: APPROVED_SITE,
            serial: "pph-allowed-2",
            attribute_payload: json!({
                "hookKeys": {"Ref": "HookKeys"},
                "hookSerial": {"Ref": "HookSerial"},
                "hookCertificate": {"Ref": "HookCertificate"},
            }),
            outcome: Outcome::Registered(|serial, certificate_id| {
                json!({
                    "hookKeys": "SerialNumber,Site",
                    "hookSerial": serial.chars().rev().collect::<String>(),
                    "hookCertificate": certificate_id,
                })
            }),
        },
        Row {
            case: "an override whose name the device sent a value for too",
            template_name: "pph-shadowed",
            client_id: "pph-device-shadowed",
            hooked: true,
            granted: true,
            site: APPROVED_SITE,
            serial: "pph-allowed-3",
            attribute_payload: json!({"site": {"Ref": "Site"}}),
            outcome: Outcome::Registered(|_serial, _certificate_id| {
                json!({"site": OVERRIDDEN_SITE})
            }),
        },
        Row {
            case: "a template that carries no hook at all",
            template_name: "pph-unhooked",
            client_id: "pph-device-unhooked",
            hooked: false,
            granted: false,
            site: APPROVED_SITE,
            serial: "pph-unhooked-1",
            attribute_payload: json!({"site": {"Ref": "Site"}}),
            outcome: Outcome::Registered(|_serial, _certificate_id| json!({"site": APPROVED_SITE})),
        },
        Row {
            case: "a hook whose function admits no invocation for this template",
            template_name: "pph-ungranted",
            client_id: "pph-device-ungranted",
            hooked: true,
            granted: false,
            site: APPROVED_SITE,
            serial: "pph-ungranted-1",
            attribute_payload: json!({"site": {"Ref": "Site"}}),
            outcome: Outcome::Refused {
                status: 500,
                code: "InternalFailureException",
                message: None,
            },
        },
    ]
}

/// One row's provisioning template body: the thing it registers under the serial the request
/// supplies, with the attributes the row declares, and the device's own certificate activated
/// beside it.
///
/// Every name the attributes reference is declared under `Parameters`, exactly as a template
/// that uses a hook's `parameterOverrides` declares them.
fn template_body(row: &Row) -> String {
    let mut parameters = Map::new();
    for name in [
        "SerialNumber",
        "Site",
        "Gate",
        "HookKeys",
        "HookSerial",
        "HookCertificate",
    ] {
        parameters.insert(name.to_string(), json!({"Type": "String"}));
    }
    json!({
        "Parameters": Value::Object(parameters),
        "Resources": {
            "thing": {
                "Type": "AWS::IoT::Thing",
                "Properties": {
                    "ThingName": {"Ref": "SerialNumber"},
                    "AttributePayload": row.attribute_payload.clone(),
                },
            },
            "certificate": {
                "Type": "AWS::IoT::Certificate",
                "Properties": {
                    "CertificateId": {"Ref": "AWS::IoT::Certificate::Id"},
                    "Status": "Active",
                },
            },
        },
    })
    .to_string()
}

/// A SigV4 `Authorization` whose credential scope names `signing_name`, which is what routes the
/// request. The signature is never checked here.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}/aws4_request, \
         SignedHeaders=host, Signature=0000"
    )
}

/// One HTTP call into the emulator: the status and the body.
async fn call(
    router: &MultiServiceRouter,
    method: &str,
    signing_name: &str,
    uri: &str,
    content_type: &str,
    body: Vec<u8>,
) -> (u16, Vec<u8>) {
    let request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
        .header("authorization", authorization(signing_name))
        .header("content-type", content_type);
    let response = router
        .dispatch(
            request
                .body(bytes::Bytes::from(body))
                .expect("the test request is well formed"),
        )
        .await;
    let status = response.status().as_u16();
    (status, response.into_body().to_vec())
}

/// One awsQuery call, answered with its status and its XML body.
async fn query(
    router: &MultiServiceRouter,
    signing_name: &str,
    version: &str,
    action: &str,
    params: &[(&str, &str)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version={version}");
    for (name, value) in params {
        body.push('&');
        body.push_str(&form_encode(name));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let (status, payload) = call(
        router,
        "POST",
        signing_name,
        &format!("{SERVED_AT}/"),
        "application/x-www-form-urlencoded",
        body.into_bytes(),
    )
    .await;
    (status, String::from_utf8_lossy(&payload).to_string())
}

/// One restJson1 call, answered with its status and its document: the IoT control plane and
/// Lambda both bind their operations that way.
async fn rest(
    router: &MultiServiceRouter,
    signing_name: &str,
    method: &str,
    path: &str,
    body: Option<Vec<u8>>,
) -> (u16, Value) {
    let (status, payload) = call(
        router,
        method,
        signing_name,
        &format!("{SERVED_AT}{path}"),
        "application/json",
        body.unwrap_or_default(),
    )
    .await;
    let parsed: Value = if payload.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&payload).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// Look again until the stack first reports `wanted`, answering the last status it reported and
/// the answer it was read from. Waits on that CONDITION rather than on a span.
async fn wait_for_stack(router: &MultiServiceRouter, wanted: &str) -> (String, String) {
    let giving_up_at = Instant::now() + DEADLINE;
    loop {
        let (status, body) = query(
            router,
            "cloudformation",
            "2010-05-15",
            "DescribeStacks",
            &[("StackName", STACK)],
        )
        .await;
        assert_eq!(
            status, 200,
            "setup: DescribeStacks({STACK}) must succeed, got {status} with {body}"
        );
        let reported = opt_element(&body, "StackStatus").unwrap_or_default();
        if reported == wanted || Instant::now() >= giving_up_at {
            return (reported, body);
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// Look again until the hook's function reports `Active`, which is the state "you can't invoke or
/// modify the function" before. Waits on the CONDITION, not on a span.
async fn wait_for_active(router: &MultiServiceRouter) {
    let giving_up_at = Instant::now() + DEADLINE;
    let mut last = Value::Null;
    while Instant::now() < giving_up_at {
        let (status, configuration) = rest(
            router,
            "lambda",
            "GET",
            &format!("{FUNCTIONS_URI}/{HOOK_FUNCTION}/configuration"),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "setup: GetFunctionConfiguration({HOOK_FUNCTION}) must succeed, got {status} with \
             {configuration}"
        );
        if configuration["State"] == json!(ACTIVE) {
            return;
        }
        last = configuration;
        tokio::time::sleep(LOOK_AGAIN).await;
    }
    panic!("setup: {HOOK_FUNCTION} never reported {ACTIVE}, last {last}");
}

/// Permission the hook's function for the invocations one template's provisioning makes, as
/// `AddPermission` writes the statement.
async fn add_permission(router: &MultiServiceRouter, case: &str, template_name: &str) {
    let (status, answered) = rest(
        router,
        "lambda",
        "POST",
        &format!("{FUNCTIONS_URI}/{HOOK_FUNCTION}/policy"),
        Some(
            json!({
                "StatementId": format!("iot-{template_name}"),
                "Action": INVOKE_ACTION,
                "Principal": IOT_PRINCIPAL,
                "SourceArn": template_arn(template_name),
            })
            .to_string()
            .into_bytes(),
        ),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: AddPermission({HOOK_FUNCTION}, {template_name}) must succeed, got \
         {status} with {answered}"
    );
}

/// `POST /provisioning-templates` — the template one row's device then provisions with, carrying
/// its hook where the row has one.
async fn create_template(
    router: &MultiServiceRouter,
    case: &str,
    row: &Row,
    provisioning_role_arn: &str,
) {
    let mut request = json!({
        "templateName": row.template_name,
        "templateBody": template_body(row),
        "provisioningRoleArn": provisioning_role_arn,
        "enabled": true,
    });
    if row.hooked {
        request["preProvisioningHook"] = json!({
            "targetArn": function_arn(),
            "payloadVersion": "2020-04-01",
        });
    }
    let (status, answered) = rest(
        router,
        "iot",
        "POST",
        "/provisioning-templates",
        Some(request.to_string().into_bytes()),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateProvisioningTemplate({}) must succeed, got {status} with {answered}",
        row.template_name
    );
}

/// `GET /things/{thingName}` — the thing the provisioning run registered, as its status and body.
async fn describe_thing(router: &MultiServiceRouter, thing_name: &str) -> (u16, Value) {
    rest(router, "iot", "GET", &format!("/things/{thing_name}"), None).await
}

/// The topic one template's provision requests are made on.
fn provision_topic(template_name: &str) -> String {
    format!("$aws/provisioning-templates/{template_name}/provision/json")
}

/// Publish one request on `topic` at QoS 0 — a device's own message to the service, which is
/// answered on that topic's `accepted` or `rejected` child rather than acknowledged.
async fn publish(device: &mut Device, topic: &str, payload: Vec<u8>) {
    let publish = v4::Publish::new(topic, QoS::AtMostOnce, payload);
    device.write(|buffer| publish.write(buffer)).await;
}

/// Create the device's own certificate on the reserved topic, answering its id and the ownership
/// token the provision request then proves it with.
async fn created_certificate(case: &str, device: &mut Device) -> (String, String) {
    publish(device, CREATE_CERTIFICATE_TOPIC, Vec::new()).await;
    let answered = device.read_announcements(1).await;
    let (topic, body) = &answered[0];
    assert_eq!(
        topic,
        &format!("{CREATE_CERTIFICATE_TOPIC}/accepted"),
        "case {case:?}: the certificate create must be accepted, got {topic} with {body}"
    );
    let certificate_id = body["certificateId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no certificateId in {body}"))
        .to_string();
    let token = body["certificateOwnershipToken"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no certificateOwnershipToken in {body}"))
        .to_string();
    (certificate_id, token)
}

/// The emulator: the whole router over one engine, exactly as the binary assembles it.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<InMemoryEngine> = Arc::new(InMemoryEngine::new());
    let mut router = build_router(engine);
    // Signature verification is the front door's concern, not this suite's: the credential scope
    // is what routes a request, and a handler's own calls are signed by the runtime.
    router.set_request_authentication(false);
    router
        .set_url_base(EndpointUrl::parse(SERVED_AT).expect("the served base is a usable endpoint"));
    router
}

#[test]
fn a_templates_pre_provisioning_hook_decides_and_shapes_every_device_it_provisions() {
    std::thread::Builder::new()
        .name("iot-pre-provisioning-hook".to_string())
        .stack_size(BOOT_STACK_SIZE)
        .spawn(|| {
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .worker_threads(4)
                .build()
                .expect("a multi-thread runtime with IO");
            let router = emulator();
            runtime.block_on(suite(router));
        })
        .expect("spawn the suite's thread")
        .join()
        .unwrap_or_else(|_| panic!("the pre-provisioning hook suite must hold"));
}

/// The suite itself: the stack that holds the hook, then every row's own device.
async fn suite(router: MultiServiceRouter) {
    // The roles and the FUNCTION, whose inline source a template is what archives into a
    // deployment package this emulator can run.
    let (status, answered) = query(
        &router,
        "cloudformation",
        "2010-05-15",
        "CreateStack",
        &[
            ("StackName", STACK),
            ("TemplateBody", &stack_template()),
            ("Capabilities.member.1", "CAPABILITY_IAM"),
            ("Capabilities.member.2", "CAPABILITY_NAMED_IAM"),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: CreateStack({STACK}) must succeed, got {status} with {answered}"
    );
    let (reached, described) = wait_for_stack(&router, CREATE_COMPLETE).await;
    assert_eq!(
        reached, CREATE_COMPLETE,
        "setup: expected the stack holding the hook to reach {CREATE_COMPLETE}, got {reached:?} \
         in {described}"
    );
    let outputs = outputs_of(&described);
    let provisioning_role_arn = outputs.get("ProvisioningRoleArn").cloned().unwrap_or_else(|| {
        panic!("setup: the stack must publish the provisioning role's ARN, got {outputs:?}")
    });
    wait_for_active(&router).await;

    // The address the control plane publishes for the account's data endpoint, which is also the
    // call that opens the broker's socket.
    let address = discover(&router).await;

    for row in rows() {
        let case = row.case;
        create_template(&router, case, &row, &provisioning_role_arn).await;
        if row.granted {
            add_permission(&router, case, row.template_name).await;
        }

        let provision = provision_topic(row.template_name);
        let mut device = Device::connect(case, &address, row.client_id).await;
        let filters = vec![
            format!("{CREATE_CERTIFICATE_TOPIC}/accepted"),
            format!("{CREATE_CERTIFICATE_TOPIC}/rejected"),
            format!("{provision}/accepted"),
            format!("{provision}/rejected"),
        ];
        let granted = device.subscribe(&filters).await;
        assert_eq!(
            granted,
            vec![v4::SubscribeReasonCode::Success(QoS::AtLeastOnce); filters.len()],
            "case {case:?}: expected QoS 1 granted for every reserved filter, got {granted:?}"
        );

        let (certificate_id, token) = created_certificate(case, &mut device).await;
        publish(
            &mut device,
            &provision,
            json!({
                "certificateOwnershipToken": token,
                "parameters": {"SerialNumber": row.serial, "Site": row.site},
            })
            .to_string()
            .into_bytes(),
        )
        .await;
        let answered = device.read_announcements(1).await;
        let (topic, body) = &answered[0];

        match row.outcome {
            Outcome::Registered(expected_attributes) => {
                assert_eq!(
                    topic,
                    &format!("{provision}/accepted"),
                    "case {case:?}: expected the request carried out, answered on {topic} with \
                     {body}"
                );
                assert_eq!(
                    body["thingName"],
                    json!(row.serial),
                    "case {case:?}: expected the thing the template named, got {body}"
                );
                let (status, described) = describe_thing(&router, row.serial).await;
                assert_eq!(
                    status, 200,
                    "case {case:?}: DescribeThing({}) must resolve the provisioned thing, got \
                     {status} with {described}",
                    row.serial
                );
                let expected = expected_attributes(row.serial, &certificate_id);
                assert_eq!(
                    described["attributes"], expected,
                    "case {case:?}: expected the attributes {expected}, got {described}"
                );
            }
            Outcome::Refused {
                status: expected_status,
                code,
                message,
            } => {
                assert_eq!(
                    topic,
                    &format!("{provision}/rejected"),
                    "case {case:?}: expected the request refused, answered on {topic} with {body}"
                );
                assert_eq!(
                    body["statusCode"],
                    json!(expected_status),
                    "case {case:?}: expected statusCode {expected_status}, got {body}"
                );
                assert_eq!(
                    body["errorCode"],
                    json!(code),
                    "case {case:?}: expected errorCode {code:?}, got {body}"
                );
                if let Some(message) = message {
                    assert_eq!(
                        body["errorMessage"],
                        json!(message),
                        "case {case:?}: expected errorMessage {message:?}, got {body}"
                    );
                }
                // Nothing is provisioned for a request no verdict allowed: the thing the
                // template would have registered does not exist.
                let (status, described) = describe_thing(&router, row.serial).await;
                assert_eq!(
                    status, 404,
                    "case {case:?}: expected no thing registered for a refused request, \
                     DescribeThing({}) answered {status} with {described}",
                    row.serial
                );
            }
        }
    }
}
