// SPDX-License-Identifier: CC0-1.0

//! WHAT a constraint clause of this service QUOTES when the clause is about a LIST member,
//! on the wire.
//!
//! The rule under test: a list outside the `@length` its member declares is refused
//! `400 ValidationException` whose one clause names the member, the bound and the value that
//! member HELD — the list the request carried, rendered as a list renders (`[<element>, …]`),
//! with a structure element written the way this service writes a modelled structure inside a
//! message: the shape's name over EVERY member the shape declares, in declaration order, one
//! the request left unset as `null` (`<ShapeName>(<member>=<value>, …)`, the form this
//! service's destination-config refusal is recorded carrying,
//! `crate::state::event_invoke_config`). A clause about a list of SCALARS quotes the same
//! way, which is what makes the value half a property of the MEMBER rather than of what its
//! elements happen to be.
//!
//! The rows differ along what the rule generalises over: what the list's elements are
//! (structures of several members, enum scalars, string scalars), how many elements past the
//! bound the request carried, which members of a structure element the request stated, and
//! which operation carries the member (`CreateFunction` and
//! `UpdateFunctionConfiguration`, which declare the same `FileSystemConfigs`).
//!
//! The harness (`router_on`, `call`, `Answer`) is this file's own, built the way every other
//! refusal suite of this crate builds one; `tests/all/main.rs` picks the file up.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_lambda_awsgirapiservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// Where `CreateFunction` is bound
/// (`smithy_query(query="operation", operation="CreateFunction")`).
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// A SigV4 credential scope naming this service's signing name in `us-east-1`. Nothing in it
/// is verified: the harness turns request authentication off.
const AUTHORIZATION: &str = "AWS4-HMAC-SHA256 \
     Credential=emulator-test-key/20260101/us-east-1/lambda/aws4_request, \
     SignedHeaders=host, Signature=not-verified";

/// A well-formed execution role ARN, satisfying the model's `RoleArn` pattern.
const ROLE: &str = "arn:aws:iam::000000000000:role/service-role/lambda-exec";

/// The error code the framework answers a broken input constraint with on this `restJson1`
/// service.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// The modelled maximum of `FileSystemConfigs`
/// (`smithy_query(query="shape", shape="FileSystemConfigList")`: `@length` 0..1).
const MAX_FILE_SYSTEM_CONFIGS: usize = 1;

/// The modelled maximum of `Architectures`
/// (`smithy_query(query="shape", shape="ArchitecturesList")`: `@length` 1..1).
const MAX_ARCHITECTURES: usize = 1;

/// The modelled maximum of `VpcConfig$SubnetIds`
/// (`smithy_query(query="shape", shape="SubnetIds")`: `@length` 0..16).
const MAX_SUBNET_IDS: usize = 16;

/// The modelled MINIMUM of `Architectures`, which an empty list breaks.
const MIN_ARCHITECTURES: usize = 1;

/// An Amazon EFS access-point ARN of the form `FileSystemConfig$Arn` admits
/// (`access-point/fsap-` and seventeen hexadecimal digits), keyed by `digit` so each row can
/// name as many distinct access points as it needs.
fn access_point(digit: u8) -> String {
    format!(
        "arn:aws:elasticfilesystem:us-east-1:000000000000:access-point/fsap-{}",
        std::iter::repeat_n(char::from(b'0' + digit), 17).collect::<String>()
    )
}

/// One `FileSystemConfigs` entry, as a request writes it.
fn file_system_config(digit: u8, mount: &str) -> Value {
    json!({ "Arn": access_point(digit), "LocalMountPath": mount })
}

/// That entry as a clause quotes it: `FileSystemConfig` over every member its shape declares
/// — `Arn`, `LocalMountPath` and the `S3FilesConfig` the rows leave unset
/// (`smithy_query(query="shape", shape="FileSystemConfig")`), each spelled as a clause spells
/// a member.
fn rendered_file_system_config(digit: u8, mount: &str) -> String {
    format!(
        "FileSystemConfig(arn={}, localMountPath={mount}, s3FilesConfig=null)",
        access_point(digit)
    )
}

/// The whole validation message one broken list `@length` states: the member, the list as the
/// clause quotes it, and the bound.
fn length_refusal(member: &str, elements: &[String], max: usize) -> String {
    format!(
        "1 validation error detected: Value '[{}]' at '{member}' failed to satisfy constraint: \
         Member must have length less than or equal to {max}",
        elements.join(", ")
    )
}

/// The whole validation message one list SHORTER than its member's `@length` minimum states.
fn minimum_refusal(member: &str, elements: &[String], min: usize) -> String {
    format!(
        "1 validation error detected: Value '[{}]' at '{member}' failed to satisfy constraint: \
         Member must have length greater than or equal to {min}",
        elements.join(", ")
    )
}

/// What a dispatched request answered.
struct Answer {
    status: u16,
    body: bytes::Bytes,
}

impl Answer {
    /// The body as JSON, or `Value::Null` for an empty body.
    fn json(&self) -> Value {
        if self.body.is_empty() {
            return Value::Null;
        }
        serde_json::from_slice(&self.body).unwrap_or_else(|error| {
            panic!("expected a JSON body, got {error}: {}", self.text())
        })
    }

    /// The wire error code the body names, or the empty string for a success.
    fn error_code(&self) -> String {
        self.json()
            .get("__type")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }

    /// The `message` the refusal carries, or the empty string when it carries none.
    fn message(&self) -> String {
        let body = self.json();
        body.get("message")
            .or_else(|| body.get("Message"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).to_string()
    }
}

/// One service mounted on its own engine, reached the way the production router reaches it.
fn router_on(engine: &Arc<engine::InMemoryEngine>) -> MultiServiceRouter {
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(Arc::clone(engine)));
    router
}

/// Dispatch one JSON request.
async fn call(router: &MultiServiceRouter, method: &str, uri: &str, body: &Value) -> Answer {
    let payload = if body.is_null() {
        Vec::new()
    } else {
        serde_json::to_vec(body).expect("the test request body must serialize")
    };
    let request = http::Request::builder()
        .method(method)
        .uri(format!("http://lambda.us-east-1.amazonaws.com{uri}"))
        .header("host", "lambda.us-east-1.amazonaws.com")
        .header("authorization", AUTHORIZATION)
        .header("content-type", "application/json")
        .body(bytes::Bytes::from(payload))
        .expect("the test request must build");
    let response = router.dispatch(request).await;
    let (parts, body) = response.into_parts();
    Answer {
        status: parts.status.as_u16(),
        body,
    }
}

/// A `CreateFunction` body carrying every required member, with `patch`'s members written
/// over it — so a row states only the list it is about.
fn create_request(name: &str, patch: Value) -> Value {
    let mut request = json!({
        "FunctionName": name,
        "Role": ROLE,
        "Runtime": "python3.12",
        "Handler": "index.handler",
        "Code": { "ZipFile": "UEsDBAoAAAAAAA==" },
    });
    if let (Value::Object(target), Value::Object(members)) = (&mut request, &patch) {
        for (member, value) in members {
            target.insert(member.clone(), value.clone());
        }
    }
    request
}

/// One row: a request whose list breaks its member's `@length`, and the message it is refused
/// with.
struct Case {
    label: &'static str,
    uri: String,
    method: &'static str,
    body: Value,
    expected: String,
}

/// The rows, each a real request this service refuses.
fn cases() -> Vec<Case> {
    let two_configs = vec![
        file_system_config(1, "/mnt/one"),
        file_system_config(2, "/mnt/two"),
    ];
    let three_configs = vec![
        file_system_config(1, "/mnt/one"),
        file_system_config(2, "/mnt/two"),
        file_system_config(3, "/mnt/three"),
    ];
    let seventeen_subnets: Vec<String> = (0..=MAX_SUBNET_IDS)
        .map(|at| format!("subnet-{at:017x}"))
        .collect();
    vec![
        Case {
            label: "two structure elements where one is admitted, on the create",
            uri: FUNCTIONS_URI.to_string(),
            method: "POST",
            body: create_request("fs-two-configs", json!({ "FileSystemConfigs": two_configs })),
            expected: length_refusal(
                "fileSystemConfigs",
                &[
                    rendered_file_system_config(1, "/mnt/one"),
                    rendered_file_system_config(2, "/mnt/two"),
                ],
                MAX_FILE_SYSTEM_CONFIGS,
            ),
        },
        Case {
            label: "three structure elements, two past the bound",
            uri: FUNCTIONS_URI.to_string(),
            method: "POST",
            body: create_request(
                "fs-three-configs",
                json!({ "FileSystemConfigs": three_configs }),
            ),
            expected: length_refusal(
                "fileSystemConfigs",
                &[
                    rendered_file_system_config(1, "/mnt/one"),
                    rendered_file_system_config(2, "/mnt/two"),
                    rendered_file_system_config(3, "/mnt/three"),
                ],
                MAX_FILE_SYSTEM_CONFIGS,
            ),
        },
        Case {
            label: "the same member on another operation that declares it",
            uri: format!("{FUNCTIONS_URI}/fs-update/configuration"),
            method: "PUT",
            body: json!({ "FileSystemConfigs": two_configs }),
            expected: length_refusal(
                "fileSystemConfigs",
                &[
                    rendered_file_system_config(1, "/mnt/one"),
                    rendered_file_system_config(2, "/mnt/two"),
                ],
                MAX_FILE_SYSTEM_CONFIGS,
            ),
        },
        Case {
            label: "a list of ENUM scalars past its own bound",
            uri: FUNCTIONS_URI.to_string(),
            method: "POST",
            body: create_request(
                "fs-two-architectures",
                json!({ "Architectures": ["x86_64", "arm64"] }),
            ),
            expected: length_refusal(
                "architectures",
                &["x86_64".to_string(), "arm64".to_string()],
                MAX_ARCHITECTURES,
            ),
        },
        Case {
            label: "a list of STRING scalars past its own bound, inside a structure",
            uri: FUNCTIONS_URI.to_string(),
            method: "POST",
            body: create_request(
                "fs-seventeen-subnets",
                json!({
                    "VpcConfig": {
                        "SubnetIds": seventeen_subnets.clone(),
                        "SecurityGroupIds": [],
                    },
                }),
            ),
            expected: length_refusal("vpcConfig.subnetIds", &seventeen_subnets, MAX_SUBNET_IDS),
        },
        Case {
            label: "an EMPTY list, which breaks the minimum its member declares",
            uri: FUNCTIONS_URI.to_string(),
            method: "POST",
            body: create_request("fs-no-architectures", json!({ "Architectures": [] })),
            expected: minimum_refusal("architectures", &[], MIN_ARCHITECTURES),
        },
    ]
}

/// RULE: a clause about a list member quotes the list the request carried, element by
/// element, whatever that list's elements are.
#[tokio::test]
async fn a_length_clause_about_a_list_quotes_the_list_the_request_carried() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);

    for case in cases() {
        let answered = call(&router, case.method, &case.uri, &case.body).await;
        assert_eq!(
            (answered.status, answered.error_code().as_str()),
            (400, VALIDATION_EXCEPTION),
            "case {:?}: expected the modelled refusal, got {} {}",
            case.label,
            answered.status,
            answered.text()
        );
        assert_eq!(
            answered.message(),
            case.expected,
            "case {:?}: expected {:?}, got {:?}",
            case.label,
            case.expected,
            answered.message()
        );
    }
}

/// RULE: a list WITHIN the bound its member declares earns no clause about that member at
/// all, so the clause above is earned by the list's SIZE and not by its elements being
/// structures.
#[tokio::test]
async fn one_file_system_config_earns_no_arity_clause() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);
    let answered = call(
        &router,
        "POST",
        FUNCTIONS_URI,
        &create_request(
            "fs-one-config",
            json!({ "FileSystemConfigs": [file_system_config(4, "/mnt/data")] }),
        ),
    )
    .await;
    assert!(
        !answered.message().contains("fileSystemConfigs"),
        "case \"one entry\": expected no clause about the member, got {} {}",
        answered.status,
        answered.text()
    );
}
