// SPDX-License-Identifier: CC0-1.0

//! Whether the CALLER of a read of a durable execution's data may decrypt that data.
//!
//! THE RULE: an execution's input, result and error are encrypted under the customer managed
//! key the function's `DurableConfig` names, so reporting them to a caller decrypts them FOR
//! that caller — and the authorities over the key decide it, exactly as they would decide a
//! `Decrypt` the caller asked the key service for itself. A caller the key's authorities do
//! not grant `kms:Decrypt` is refused `KMSAccessDeniedException` (HTTP 502) and gets no
//! payload; the same read is served once the caller holds that permission. A read that asks
//! for no execution data decrypts nothing, so it is served whichever caller makes it.
//!
//! The decision is the real one: the principals below are made with IAM's and STS's OWN
//! operations over the same engine (`CreateRole` + `PutRolePolicy` + `AssumeRole`), the key
//! with the key service's own `CreateKey`, and the key policy a `CreateKey` writes is the one
//! the decision reads — so the only difference between the two callers is `kms:Decrypt`.
//!
//! The rows differ along what the rule generalises over: which READ of the execution's data is
//! made (`GetDurableExecution`, `GetDurableExecutionHistory`, `GetDurableExecutionState`) and
//! whether it asks for the data at all.

use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::durable_execution_checkpoints::{current_token, start_execution};
use crate::msk_event_source_mapping_delivery::pct;
use crate::synchronous_invoke_run::package;

/// The Region every call below is signed for.
const REGION: &str = "us-east-1";

/// The access-key id standing for the account's own published credential: neither STS nor IAM
/// holds a record for it, so it resolves to the account's own identity — the position AWS
/// account root credentials are in, which the function and the key are made from.
const ACCOUNT_KEY: &str = "EMULATORTESTKEY12345";

/// A well-formed execution role ARN, satisfying the model's `RoleArn` pattern.
const ROLE: &str = "arn:aws:iam::000000000000:role/service-role/lambda-exec";

/// The modelled 502 a read refused for the caller's own permission on the key answers with
/// (`smithy_query(query="operation",operation="GetDurableExecution")` binds
/// `KMSAccessDeniedException`, `@httpError(502)`).
const KMS_ACCESS_DENIED: &str = "KMSAccessDeniedException";

/// Lambda's own sentence for the execution data it could not access when the key withheld the
/// decrypt, written out here rather than read from the implementation.
const DATA_ACCESS_DENIED_SENTENCE: &str = "Lambda was unable to access your execution data \
                                           because KMS access was denied. Check the KMS key \
                                           configured in the function's durable config.";

/// The class the key service states a refusal of a caller it does not admit under.
const KMS_ACCESS_DENIED_CODE: &str = "AccessDeniedException";

/// The KMS action a read of an execution's data performs on the key.
const DECRYPT_ACTION: &str = "kms:Decrypt";

/// How long this suite waits for the invocation it makes to end. The run happens on the
/// runtime's own time, so the wait is a poll of the condition rather than a sleep on it.
const SETTLE_CEILING: Duration = Duration::from_secs(120);

/// How long one poll waits before asking again.
const POLL_INTERVAL: Duration = Duration::from_millis(100);

/// A durable handler that runs one step, so the execution carries a result a read has to
/// decrypt.
const DURABLE_HANDLER: &str = r#"
from aws_durable_execution_sdk_python import durable_execution, durable_step


@durable_step
def charge(context, amount):
    return {"charged": amount}


@durable_execution
def lambda_handler(event, context):
    return context.step(charge(event["amount"]))
"#;

/// What a dispatched request answered.
struct Answer {
    status: u16,
    headers: http::HeaderMap,
    body: bytes::Bytes,
}

impl Answer {
    fn json(&self) -> Value {
        if self.body.is_empty() {
            return Value::Null;
        }
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).to_string()
    }

    fn error_code(&self) -> String {
        self.headers
            .get("x-amzn-errortype")
            .and_then(|value| value.to_str().ok())
            .map(|value| value.split('/').next().unwrap_or(value).to_string())
            .unwrap_or_default()
    }

    fn message(&self) -> String {
        let document = self.json();
        document
            .get("Message")
            .or_else(|| document.get("message"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }

    fn header(&self, name: &str) -> Option<String> {
        self.headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .map(str::to_string)
    }
}

/// The emulator this suite drives: Lambda beside the key service and the IAM and STS services
/// the principals and their policies are made with, all on ONE engine.
struct Emulator {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // The suite signs nothing: the `Authorization` header carries only the credential
        // scope, which is where a service reads the caller's access key id from.
        router.set_request_authentication(false);
        router.register_service(
            service_com_amazonaws_lambda_awsgirapiservice::EmulatedService::new(Arc::clone(
                &engine,
            )),
        );
        router.register_service(service_com_amazonaws_kms_trentservice::EmulatedService::new(
            Arc::clone(&engine),
        ));
        router.register_service(
            service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(
                Arc::clone(&engine),
            ),
        );
        router.register_service(
            service_com_amazonaws_sts_awssecuritytokenservicev20110615::EmulatedService::new(
                Arc::clone(&engine),
            ),
        );
        Self { router, engine }
    }

    /// One call to Lambda, with `access_key_id` in the SigV4 credential scope.
    async fn call(
        &self,
        access_key_id: &str,
        method: &str,
        uri: &str,
        body: &[u8],
        headers: &[(&str, &str)],
    ) -> Answer {
        let mut builder = http::Request::builder()
            .method(method)
            .uri(format!("https://lambda.{REGION}.amazonaws.com{uri}"))
            .header("host", format!("lambda.{REGION}.amazonaws.com"))
            .header("content-type", "application/json")
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential={access_key_id}/20260101/{REGION}/lambda/\
                     aws4_request, SignedHeaders=host, Signature=0"
                ),
            );
        for (name, value) in headers {
            builder = builder.header(*name, *value);
        }
        let request = builder
            .body(bytes::Bytes::from(body.to_vec()))
            .expect("the test request must build");
        let response = self.router.dispatch(request).await;
        let (parts, body) = response.into_parts();
        Answer {
            status: parts.status.as_u16(),
            headers: parts.headers,
            body,
        }
    }

    /// One awsQuery call to IAM or STS, signed with the account's own credential.
    async fn query(
        &self,
        signing_name: &str,
        version: &str,
        action: &str,
        params: &[(&str, String)],
    ) -> String {
        let mut body = format!("Action={action}&Version={version}");
        for (name, value) in params {
            body.push('&');
            body.push_str(name);
            body.push('=');
            body.push_str(&form_encode(value));
        }
        let request = http::Request::builder()
            .method("POST")
            .uri(format!("https://{signing_name}.amazonaws.com/"))
            .header("content-type", "application/x-www-form-urlencoded")
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential={ACCOUNT_KEY}/20260101/{REGION}/{signing_name}/\
                     aws4_request, SignedHeaders=host, Signature=0"
                ),
            )
            .body(bytes::Bytes::from(body))
            .expect("a well-formed awsQuery request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let text = String::from_utf8_lossy(response.body()).to_string();
        assert_eq!(
            status, 200,
            "setup {action:?}: the call must succeed, got {status} with {text}"
        );
        text
    }

    /// One JSON call to the key service (`awsJson1_1`), signed with the account's own
    /// credential.
    async fn kms(&self, operation: &str, body: &Value) -> Value {
        let request = http::Request::builder()
            .method("POST")
            .uri(format!("https://kms.{REGION}.amazonaws.com/"))
            .header("host", format!("kms.{REGION}.amazonaws.com"))
            .header("content-type", "application/x-amz-json-1.1")
            .header("x-amz-target", format!("TrentService.{operation}"))
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential={ACCOUNT_KEY}/20260101/{REGION}/kms/\
                     aws4_request, SignedHeaders=host, Signature=0"
                ),
            )
            .body(bytes::Bytes::from(body.to_string()))
            .expect("a well-formed key-service request");
        let response = self.router.dispatch(request).await;
        let (parts, body) = response.into_parts();
        assert_eq!(
            parts.status.as_u16(),
            200,
            "setup {operation:?}: the key-service call must succeed, got {} {}",
            parts.status.as_u16(),
            String::from_utf8_lossy(&body)
        );
        serde_json::from_slice(&body).expect("the key service answers JSON")
    }

    /// A symmetric encryption key this account holds, answered by its ARN.
    async fn created_key(&self) -> String {
        let created = self.kms("CreateKey", &json!({})).await;
        created
            .pointer("/KeyMetadata/Arn")
            .and_then(Value::as_str)
            .unwrap_or_else(|| panic!("setup: CreateKey must answer a key ARN, got {created}"))
            .to_string()
    }

    /// Create an IAM role carrying `policy`, assume it through STS, and answer the session's
    /// access key id.
    async fn assumed_role(&self, role_name: &str, policy: &str) -> String {
        let account = ::engine::emulator_account_id();
        let trust = format!(
            "{{\"Version\":\"2012-10-17\",\"Statement\":[{{\"Effect\":\"Allow\",\
             \"Principal\":{{\"AWS\":\"arn:aws:iam::{account}:root\"}},\
             \"Action\":\"sts:AssumeRole\"}}]}}"
        );
        self.query(
            "iam",
            "2010-05-08",
            "CreateRole",
            &[
                ("RoleName", role_name.to_string()),
                ("AssumeRolePolicyDocument", trust),
            ],
        )
        .await;
        self.query(
            "iam",
            "2010-05-08",
            "PutRolePolicy",
            &[
                ("RoleName", role_name.to_string()),
                ("PolicyName", "inline".to_string()),
                ("PolicyDocument", policy.to_string()),
            ],
        )
        .await;
        let assumed = self
            .query(
                "sts",
                "2011-06-15",
                "AssumeRole",
                &[
                    ("RoleArn", format!("arn:aws:iam::{account}:role/{role_name}")),
                    ("RoleSessionName", "probe".to_string()),
                ],
            )
            .await;
        xml_element(&assumed, "AccessKeyId")
            .unwrap_or_else(|| panic!("setup: AssumeRole must answer an AccessKeyId, got {assumed}"))
    }
}

/// One read of an execution's data: how it is addressed, and whether it asks for the data.
struct Read {
    /// What makes this row its own case.
    case: &'static str,
    /// The path, built from the percent-encoded execution ARN and the percent-encoded
    /// checkpoint token the runtime driving that execution holds (which only the state read is
    /// addressed with).
    path: fn(&str, &str) -> String,
    /// Whether this read asks for the execution's data at all.
    asks_for_data: bool,
    /// Whether the read is made against the execution that is still RUNNING — the only one a
    /// current checkpoint token addresses — rather than the one the run already ended.
    running: bool,
}

/// RULE: a read that reports an execution's data is served only to a caller the key's
/// authorities grant `kms:Decrypt`; a caller without it is refused the modelled 502 and gets no
/// payload, and a read that asks for no data is served either way.
#[tokio::test]
async fn execution_data_is_served_only_to_a_caller_that_may_decrypt_it() {
    let rows = [
        Read {
            case: "GetDurableExecution asking for the data",
            path: |arn, _| {
                format!("/2025-12-01/durable-executions/{arn}?IncludeExecutionData=true")
            },
            asks_for_data: true,
            running: false,
        },
        Read {
            case: "GetDurableExecutionHistory asking for the data",
            path: |arn, _| {
                format!(
                    "/2025-12-01/durable-executions/{arn}/history?IncludeExecutionData=true"
                )
            },
            asks_for_data: true,
            running: false,
        },
        Read {
            case: "GetDurableExecutionState",
            path: |arn, token| {
                // The token is standard base64, so the characters a query string reserves are
                // percent-encoded the way the sibling suites encode them — a raw `+` in a
                // query value decodes to a space, which the member's own pattern refuses.
                let token = token
                    .replace('+', "%2B")
                    .replace('/', "%2F")
                    .replace('=', "%3D");
                format!("/2025-12-01/durable-executions/{arn}/state?CheckpointToken={token}")
            },
            asks_for_data: true,
            running: true,
        },
        Read {
            case: "GetDurableExecution asking for no data",
            path: |arn, _| {
                format!("/2025-12-01/durable-executions/{arn}?IncludeExecutionData=false")
            },
            asks_for_data: false,
            running: false,
        },
        Read {
            case: "GetDurableExecutionHistory asking for no data",
            path: |arn, _| {
                format!(
                    "/2025-12-01/durable-executions/{arn}/history?IncludeExecutionData=false"
                )
            },
            asks_for_data: false,
            running: false,
        },
    ];

    let emulator = Emulator::new();
    let key_arn = emulator.created_key().await;
    let name = "durable-caller-decrypt";
    emulator.create_durable_function(name, &key_arn).await;
    let arn = emulator.started_execution(name).await;
    let encoded = arn.replace('/', "%2F");
    // `GetDurableExecutionState` is addressed by the CHECKPOINT TOKEN the runtime driving an
    // execution holds (`CheckpointToken` is required), and only an execution still running
    // holds one — so that row reads a second execution, registered in the store the way the
    // `Invoke` handler registers one, under the same function and therefore the same key.
    let running_name = "exec-caller-decrypt-running";
    let running_arn = start_execution(&emulator.engine, name, running_name, br#"{"amount":7}"#);
    let running_encoded = running_arn.replace('/', "%2F");
    // The token goes into a QUERY field, where `+` decodes as a space: the characters a
    // base64 token carries that a query field would read as something else are
    // percent-encoded, exactly as `super::durable_execution_nested_operations` and
    // `super::durable_execution_replay_state` encode the same token, and as the ARN's
    // slashes are encoded above. The encoding itself is the one percent-encoder this
    // crate's suites share.
    let minted = current_token(&emulator.engine, name, running_name).unwrap_or_else(|| {
        panic!("setup: a running execution must hold a current checkpoint token")
    });
    let token = pct(&minted);

    // Two callers differing in ONE permission: both may read durable executions through
    // Lambda, and only one may decrypt under the key.
    let may_decrypt = emulator
        .assumed_role(
            "durable-reader-with-decrypt",
            &allow(&["lambda:*", DECRYPT_ACTION]),
        )
        .await;
    let may_not_decrypt = emulator
        .assumed_role("durable-reader-without-decrypt", &allow(&["lambda:*"]))
        .await;

    for row in &rows {
        let addressed = if row.running {
            running_encoded.as_str()
        } else {
            encoded.as_str()
        };
        let path = (row.path)(addressed, &token);

        let served = emulator
            .call(&may_decrypt, "GET", &path, &[], &[])
            .await;
        assert_eq!(
            served.status,
            200,
            "case {:?} as the caller granted {DECRYPT_ACTION}: expected 200, got {} {}",
            row.case,
            served.status,
            served.text()
        );

        let answered = emulator
            .call(&may_not_decrypt, "GET", &path, &[], &[])
            .await;
        if !row.asks_for_data {
            assert_eq!(
                answered.status,
                200,
                "case {:?} as the caller without {DECRYPT_ACTION}: a read that decrypts \
                 nothing must be served, got {} {}",
                row.case,
                answered.status,
                answered.text()
            );
            continue;
        }
        assert_eq!(
            answered.status,
            502,
            "case {:?} as the caller without {DECRYPT_ACTION}: expected the modelled 502, got \
             {} {}",
            row.case,
            answered.status,
            answered.text()
        );
        assert_eq!(
            answered.error_code(),
            KMS_ACCESS_DENIED,
            "case {:?}: expected {KMS_ACCESS_DENIED}, got {}",
            row.case,
            answered.error_code()
        );
        let message = answered.message();
        let head = format!(
            "{DATA_ACCESS_DENIED_SENTENCE} KMS Exception: {KMS_ACCESS_DENIED_CODE} KMS \
             Message: "
        );
        assert!(
            message.starts_with(&head) && message.contains(&key_arn) && message.contains(
                DECRYPT_ACTION
            ),
            "case {:?}: expected the refusal to state the access it could not perform and relay \
             the key service's answer about {key_arn}, got {message:?}",
            row.case
        );
        // A refusal reports no payload at all: the body carries the refusal and nothing of the
        // execution.
        for member in ["InputPayload", "Result", "Events", "Operations"] {
            assert!(
                answered.json().get(member).is_none(),
                "case {:?}: expected no {member} on a refused read, got {}",
                row.case,
                answered.text()
            );
        }
    }
}

impl Emulator {
    /// Create the durable function `name`, its payload data encrypted under `key_arn`, and
    /// wait out the provisioning window the create documents.
    async fn create_durable_function(&self, name: &str, key_arn: &str) {
        // The create resolves the execution role against this account's IAM before it
        // stores anything, and IAM is mounted here, so the role is provisioned through its
        // own `CreateRole` first
        // (`crate::event_source_mapping_role_access::given_execution_role`).
        crate::event_source_mapping_role_access::given_execution_role(&self.router, name, ROLE)
            .await;
        let created = self
            .call(
                ACCOUNT_KEY,
                "POST",
                "/2015-03-31/functions",
                &serde_json::to_vec(&json!({
                    "FunctionName": name,
                    "Role": ROLE,
                    "Runtime": "python3.13",
                    "Handler": "lambda_function.lambda_handler",
                    "Timeout": 30,
                    "DurableConfig": { "KMSKeyArn": key_arn, "ExecutionTimeout": 900 },
                    "Code": {
                        "ZipFile": base64::engine::general_purpose::STANDARD
                            .encode(package(DURABLE_HANDLER)),
                    },
                }))
                .expect("the create body serializes"),
                &[],
            )
            .await;
        assert_eq!(
            created.status,
            201,
            "setup {name:?}: expected 201 from CreateFunction, got {} {}",
            created.status,
            created.text()
        );
        // The activation is owed by the CLOCK: this suite looks until Lambda reports the
        // function active, with a generous deadline, rather than assuming a span.
        let deadline = std::time::Instant::now() + SETTLE_CEILING;
        loop {
            let read = self
                .call(
                    ACCOUNT_KEY,
                    "GET",
                    &format!("/2015-03-31/functions/{name}/configuration"),
                    &[],
                    &[],
                )
                .await;
            if read.json().get("State").and_then(Value::as_str) == Some("Active") {
                return;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "setup {name:?}: expected the function to become active, last saw {}",
                read.text()
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }

    /// Invoke the durable function so one execution really runs, and answer that execution's
    /// ARN.
    async fn started_execution(&self, name: &str) -> String {
        let invoked = self
            .call(
                ACCOUNT_KEY,
                "POST",
                &format!("/2015-03-31/functions/{name}/invocations"),
                &serde_json::to_vec(&json!({ "amount": 7 })).expect("the event serializes"),
                &[
                    ("x-amz-invocation-type", "RequestResponse"),
                    ("x-amz-durable-execution-name", "exec-caller-decrypt"),
                ],
            )
            .await;
        assert_eq!(
            invoked.status,
            200,
            "setup: expected 200 from Invoke, got {} {}",
            invoked.status,
            invoked.text()
        );
        invoked
            .header("x-amz-durable-execution-arn")
            .unwrap_or_else(|| {
                panic!(
                    "setup: the invocation of a durable function must answer an execution ARN, \
                     got {}",
                    invoked.text()
                )
            })
    }
}

/// An identity policy allowing exactly `actions` on everything.
fn allow(actions: &[&str]) -> String {
    let listed = actions
        .iter()
        .map(|action| format!("\"{action}\""))
        .collect::<Vec<String>>()
        .join(",");
    format!(
        "{{\"Version\":\"2012-10-17\",\"Statement\":[{{\"Effect\":\"Allow\",\
         \"Action\":[{listed}],\"Resource\":\"*\"}}]}}"
    )
}

/// Percent-encode one `application/x-www-form-urlencoded` component, leaving only RFC 3986's
/// unreserved characters literal — so a policy document's braces and quotes survive the round
/// trip.
fn form_encode(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            encoded.push(char::from(byte));
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

/// The text of the first `<name>…</name>` element of an awsQuery response.
fn xml_element(body: &str, name: &str) -> Option<String> {
    let open = format!("<{name}>");
    let close = format!("</{name}>");
    let start = body.find(&open)? + open.len();
    let end = body[start..].find(&close)? + start;
    Some(body[start..end].to_string())
}
