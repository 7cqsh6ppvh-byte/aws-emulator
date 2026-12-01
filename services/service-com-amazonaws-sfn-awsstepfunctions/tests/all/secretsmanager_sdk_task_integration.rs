// SPDX-License-Identifier: CC0-1.0

//! A `Task` state's AWS SDK integration with AWS Secrets Manager: the workflow that reads
//! the secret it runs against, driven over both services' own wire protocols through the
//! production `MultiServiceRouter` with Step Functions, IAM and Secrets Manager mounted on
//! ONE engine — the shape `core/router/src/lib.rs` mounts them in — so the secret a task
//! reads is the one that service's own handlers stored and the documents the call is
//! judged against are the ones IAM's own handlers wrote.
//!
//! RULE: `arn:aws:states:::aws-sdk:<sdk name>:<action>` names ONE API operation of the
//! service whose SDK id is that token, and the task PERFORMS it as the state machine's
//! `roleArn` (`CreateStateMachine$roleArn`) — the document the state built IS that
//! operation's request and its response document IS the state's result — so the run
//! reaches a TERMINAL status either way: the operation's own answer where the documents in
//! force on the role allow the call, and that service's own authorization refusal where
//! they do not, taken before the request goes anywhere. A client is therefore never left
//! polling a run whose call nothing will answer.
//!
//! The rows differ along what the rule generalises over: the operation of that service the
//! `Resource` names, the form its request addresses the secret in (the ARN, the friendly
//! name, a staging label), whether the call reads or writes, what the documents in force
//! say about it (nothing of it, a grant of it, an explicit `Deny` beside a grant) and the
//! workflow type that ran it (`STANDARD`, read back through `DescribeExecution`, and
//! EXPRESS, answered by `StartSyncExecution` itself).
//!
//! The refusal metadata and the request-id masking are `tests/all/task_execution_role.rs`'s
//! and the session reader is `tests/all/task_refusal_session_principal.rs`'s;
//! `tests/all/main.rs` is this binary's crate root, so each is reached through
//! `crate::<suite>`.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_sfn_awsstepfunctions::EmulatedService;

use crate::execution_data_encryption::{form_encode, xml_element};
use crate::state_machine_lifecycle::{string, ACCOUNT, REGION};
use crate::task_execution_role::{masked, refusal_metadata, trust_document, ACCESS_DENIED_CODE};
use crate::task_refusal_session_principal::session_principal;

/// How long a test waits for a `STANDARD` execution to leave `RUNNING`, and how long it
/// waits between two looks: generous, so a loaded host cannot decide the outcome.
const PATIENCE: Duration = Duration::from_secs(60);
/// See [`PATIENCE`].
const POLL: Duration = Duration::from_millis(25);

/// The `Resource`s the AWS SDK integration family names the Secrets Manager operations
/// this suite drives by: that family's token for the service (its SDK id `Secrets Manager`
/// lower-cased with the space dropped) and the operation in lowerCamelCase.
pub(crate) const GET_SECRET_VALUE: &str = "arn:aws:states:::aws-sdk:secretsmanager:getSecretValue";
/// See [`GET_SECRET_VALUE`].
const DESCRIBE_SECRET: &str = "arn:aws:states:::aws-sdk:secretsmanager:describeSecret";
/// See [`GET_SECRET_VALUE`].
pub(crate) const PUT_SECRET_VALUE: &str = "arn:aws:states:::aws-sdk:secretsmanager:putSecretValue";
/// See [`GET_SECRET_VALUE`].
const LIST_SECRET_VERSION_IDS: &str =
    "arn:aws:states:::aws-sdk:secretsmanager:listSecretVersionIds";

/// The IAM actions those calls are taken under: each of these operations publishes its
/// permission under its own name, so the action is that service's namespace and the
/// operation's name.
pub(crate) const GET_SECRET_VALUE_ACTION: &str = "secretsmanager:GetSecretValue";
/// See [`GET_SECRET_VALUE_ACTION`].
const DESCRIBE_SECRET_ACTION: &str = "secretsmanager:DescribeSecret";
/// See [`GET_SECRET_VALUE_ACTION`].
pub(crate) const PUT_SECRET_VALUE_ACTION: &str = "secretsmanager:PutSecretValue";
/// See [`GET_SECRET_VALUE_ACTION`].
const LIST_VERSION_IDS_ACTION: &str = "secretsmanager:ListSecretVersionIds";

/// An action an orchestration role may carry that says nothing about any secret, which is
/// what the role of the recorded lifecycle's first leg grants instead.
const UNRELATED_ACTION: &str = "logs:PutLogEvents";

/// The error a `Task` state reports for a Secrets Manager call the documents withheld:
/// the service as the AWS SDK names it, and that service's BASE SDK exception — the class
/// its client resolves the unmodelled code an unauthorized call is answered with into, no
/// operation of that model declaring an access error of its own.
const REFUSED_ERROR: &str = "SecretsManager.SecretsManagerException";

/// The name the AWS SDK's own client gives this service in the metadata of a refusal.
pub(crate) const REFUSAL_SERVICE: &str = "SecretsManager";

/// The status Secrets Manager answers an unauthorized call with: the client-error status
/// every error of that model carries.
pub(crate) const REFUSAL_STATUS: u16 = 400;

/// The terminal statuses a run reaches
/// (`smithy_query(query="shape",shape="ExecutionStatus")`: `RUNNING`, `SUCCEEDED`,
/// `FAILED`, `TIMED_OUT`, `ABORTED`, `PENDING_REDRIVE`).
pub(crate) const FAILED: &str = "FAILED";
/// See [`FAILED`].
pub(crate) const SUCCEEDED: &str = "SUCCEEDED";

/// The staging label a read that names no version answers from, which is also the one a
/// create stakes its first version under.
const CURRENT_STAGE: &str = "AWSCURRENT";

/// Which workflow type a row's definition is run as, and how its outcome is read: a
/// `STANDARD` execution is started and read back, while an EXPRESS one is answered by the
/// call that starts it ("StartSyncExecution is not available for STANDARD workflows").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Workflow {
    Standard,
    Express,
}

impl Workflow {
    /// The `StateMachineType` this workflow is created under; `None` leaves the default,
    /// which is the standard type.
    fn declared(self) -> Option<&'static str> {
        match self {
            Self::Standard => None,
            Self::Express => Some("EXPRESS"),
        }
    }

    /// How a case names this workflow.
    fn case(self) -> &'static str {
        match self {
            Self::Standard => "a STANDARD execution",
            Self::Express => "a synchronous EXPRESS run",
        }
    }
}

/// A version id inside the modelled `length 32..64` of a `ClientRequestToken`
/// (`smithy_query(query="operation",operation="CreateSecret,PutSecretValue")` on that
/// service's model), which a version-creating write names its new version by.
pub(crate) fn version_token(unique: &str) -> String {
    let token = format!("sfn-secret-task-version-token-{unique}");
    let mut token: String = token.chars().take(64).collect();
    while token.chars().count() < 32 {
        token.push('x');
    }
    token
}

/// Step Functions, IAM and Secrets Manager over ONE engine.
///
/// `pub(crate)` because `tests/all/secretsmanager_sdk_task_state_refusal.rs` asks a second
/// question of the same three services — what a call one of them REFUSES for the state of
/// the secret reaches a `Task` state as — and `tests/all/main.rs` is one crate root: one
/// wiring, reached through `crate::secretsmanager_sdk_task_integration`.
pub(crate) struct Chain {
    router: MultiServiceRouter,
}

impl Chain {
    pub(crate) fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(Arc::clone(&engine)));
        router.register_service(
            service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(
                Arc::clone(&engine),
            ),
        );
        router.register_service(
            service_com_amazonaws_secretsmanager_secretsmanager::EmulatedService::new(engine),
        );
        Self { router }
    }

    /// One `awsJson` RPC call against the service whose signing name is `signing_name`.
    async fn rpc(
        &self,
        signing_name: &str,
        target_prefix: &str,
        json_version: &str,
        operation: &str,
        body: &Value,
    ) -> (u16, Value) {
        let host = format!("{signing_name}.{REGION}.amazonaws.com");
        let authorization = format!(
            "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}/\
             aws4_request, SignedHeaders=host;x-amz-target, Signature=0123456789abcdef"
        );
        let request = http::Request::builder()
            .method("POST")
            .uri(format!("https://{host}/"))
            .header("host", &host)
            .header(
                "content-type",
                format!("application/x-amz-json-{json_version}"),
            )
            .header("x-amz-target", format!("{target_prefix}.{operation}"))
            .header("authorization", authorization)
            .body(Bytes::from(
                serde_json::to_vec(body).expect("the request body serializes"),
            ))
            .expect("a well-formed request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let bytes = response.into_body();
        let parsed = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap_or(Value::Null)
        };
        (status, parsed)
    }

    /// Call one Step Functions operation, requiring a 200.
    pub(crate) async fn sfn(&self, operation: &str, body: &Value) -> Value {
        let (status, parsed) = self
            .rpc("states", "AWSStepFunctions", "1.0", operation, body)
            .await;
        assert_eq!(
            status, 200,
            "case {operation:?}: expected 200, got {status} with body {parsed}"
        );
        parsed
    }

    /// Call one Secrets Manager operation through its own API, requiring a 200: the
    /// service shape its `X-Amz-Target` names is `secretsmanager` and its protocol is
    /// `awsJson1_1`.
    pub(crate) async fn secrets(&self, operation: &str, body: &Value) -> Value {
        let (status, parsed) = self
            .rpc("secretsmanager", "secretsmanager", "1.1", operation, body)
            .await;
        assert_eq!(
            status, 200,
            "case {operation:?}: expected 200 from Secrets Manager, got {status} with body \
             {parsed}"
        );
        parsed
    }

    /// One awsQuery call to IAM, requiring a 200.
    async fn iam(&self, action: &str, params: &[(&str, String)]) -> String {
        let mut body = format!("Action={action}&Version=2010-05-08");
        for (name, value) in params {
            body.push('&');
            body.push_str(name);
            body.push('=');
            body.push_str(&form_encode(value));
        }
        let request = http::Request::builder()
            .method("POST")
            .uri("/")
            .header("host", "iam.amazonaws.com")
            .header("content-type", "application/x-www-form-urlencoded")
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/iam/aws4_request, \
                     SignedHeaders=host, Signature=0123456789abcdef"
                ),
            )
            .body(Bytes::from(body))
            .expect("a well-formed awsQuery request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let text = String::from_utf8_lossy(&response.into_body()).to_string();
        assert_eq!(
            status, 200,
            "case {action:?}: expected 200 from IAM, got {status} with {text}"
        );
        text
    }

    /// A role trusted by this service, carrying `policy` as its baseline inline document,
    /// by the ARN IAM minted for it.
    pub(crate) async fn role(&self, name: &str, policy: &Value) -> String {
        let created = self
            .iam(
                "CreateRole",
                &[
                    ("RoleName", name.to_string()),
                    ("AssumeRolePolicyDocument", trust_document().to_string()),
                ],
            )
            .await;
        let arn = xml_element(&created, "Arn")
            .unwrap_or_else(|| panic!("CreateRole answers the role Arn, got {created}"));
        self.grant(name, "baseline", policy).await;
        arn
    }

    /// Put one inline policy on the role `name`, which is how a grant is ADDED to a role
    /// that already carries documents.
    async fn grant(&self, name: &str, policy_name: &str, policy: &Value) {
        self.iam(
            "PutRolePolicy",
            &[
                ("RoleName", name.to_string()),
                ("PolicyName", policy_name.to_string()),
                ("PolicyDocument", policy.to_string()),
            ],
        )
        .await;
    }

    /// A secret holding `value` under the friendly name `name`, created through Secrets
    /// Manager's own `CreateSecret`; answers the ARN that service minted for it.
    pub(crate) async fn secret(&self, name: &str, value: &str) -> String {
        let created = self
            .secrets(
                "CreateSecret",
                &json!({
                    "Name": name,
                    "SecretString": value,
                    "ClientRequestToken": version_token(name),
                }),
            )
            .await;
        string(&created, "ARN")
    }

    /// A state machine of `workflow`'s type under `role_arn`, whose one `Task` state calls
    /// `resource` with `parameters` and has no `Retry` and no `Catch`, so the task's
    /// outcome is the run's; answers its ARN.
    pub(crate) async fn created(
        &self,
        name: &str,
        workflow: Workflow,
        role_arn: &str,
        resource: &str,
        parameters: &Value,
    ) -> String {
        let definition = json!({
            "StartAt": "Work",
            "States": {
                "Work": {
                    "Type": "Task",
                    "Resource": resource,
                    "Parameters": parameters,
                    "End": true,
                }
            }
        })
        .to_string();
        let mut request = json!({
            "name": name,
            "definition": definition,
            "roleArn": role_arn,
        });
        if let Some(declared) = workflow.declared() {
            request["type"] = json!(declared);
        }
        let created = self.sfn("CreateStateMachine", &request).await;
        string(&created, "stateMachineArn")
    }

    /// Run one execution of `machine_arn` and answer what it ENDED as: the synchronous
    /// answer for an EXPRESS workflow, and the `DescribeExecution` of a settled `STANDARD`
    /// one — looked at again until it has left `RUNNING` rather than waited a fixed time
    /// for.
    pub(crate) async fn ran(
        &self,
        machine_arn: &str,
        workflow: Workflow,
        execution: &str,
        case: &str,
    ) -> Value {
        let request = json!({ "stateMachineArn": machine_arn, "name": execution });
        if workflow == Workflow::Express {
            return self.sfn("StartSyncExecution", &request).await;
        }
        let started = self.sfn("StartExecution", &request).await;
        let execution_arn = string(&started, "executionArn");
        let began = Instant::now();
        loop {
            let described = self
                .sfn(
                    "DescribeExecution",
                    &json!({ "executionArn": &execution_arn }),
                )
                .await;
            if described.get("status").and_then(Value::as_str) != Some("RUNNING") {
                return described;
            }
            assert!(
                began.elapsed() < PATIENCE,
                "case {case:?}: expected a terminal status within {PATIENCE:?}, got {described}"
            );
            ::tokio::time::sleep(POLL).await;
        }
    }
}

/// The `status` and `error` of one answer beside its `cause` with the refused request's id
/// masked, which is the triple a refused row is held to.
fn answered(answer: &Value) -> (Option<&str>, Option<&str>, String) {
    (
        answer.get("status").and_then(Value::as_str),
        answer.get("error").and_then(Value::as_str),
        masked(answer.get("cause").and_then(Value::as_str).unwrap_or_default()),
    )
}

/// The result document a SUCCEEDED run reports, which for an AWS SDK integration is the
/// invoked operation's own output document.
pub(crate) fn result(answer: &Value, case: &str) -> Value {
    assert_eq!(
        answer.get("status").and_then(Value::as_str),
        Some(SUCCEEDED),
        "case {case:?}: expected {SUCCEEDED}, got {answer}"
    );
    answer
        .get("output")
        .and_then(Value::as_str)
        .map(|text| serde_json::from_str(text).expect("the output is JSON"))
        .unwrap_or_else(|| panic!("case {case:?}: expected an output in {answer}"))
}

/// The whole sentence a refused call's `cause` carries: IAM's own not-authorized sentence
/// over the session the call was attempted as, the action the invoked operation publishes
/// and the ARN of the secret the request addressed, closed by the metadata the AWS SDK's
/// own client renders.
fn expected_cause(
    session: &str,
    resource: &str,
    action: &str,
    secret_arn: &str,
    because: &str,
) -> String {
    format!(
        "User: {session} is not authorized to perform: {action} on resource: {secret_arn} \
         {because}{}",
        refusal_metadata(resource, REFUSAL_SERVICE, ACCESS_DENIED_CODE, REFUSAL_STATUS)
    )
}

/// The clause IAM's own sentence ends with where no document in force allows `action`.
fn no_policy_allows(action: &str) -> String {
    format!("because no identity-based policy allows the {action} action")
}

/// A policy granting `actions` over `resource`.
fn grant_of(actions: &[&str], resource: &str) -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": [{ "Effect": "Allow", "Action": actions, "Resource": resource }],
    })
}

/// THE recorded lifecycle: a `Task` state whose AWS SDK integration reads a secret is
/// REFUSED while the execution role carries no `secretsmanager:GetSecretValue` grant —
/// settling the run with Secrets Manager's own authorization error — and the identical
/// start SUCCEEDS once that grant is added to the role, carrying the secret in the task's
/// output.
///
/// Run for both workflow types, because the rule is about the call rather than about the
/// API that reports it: the refusal and the success reach the caller through
/// `DescribeExecution` for a `STANDARD` execution and through `StartSyncExecution`'s own
/// answer for an EXPRESS one.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_denied_secret_read_settles_until_the_grant_is_added() {
    let chain = Chain::new();

    for (index, workflow) in [Workflow::Standard, Workflow::Express]
        .into_iter()
        .enumerate()
    {
        // A secret of this row's own, so what the row asserts about the secret having been
        // retrieved is about its own run.
        let value = format!("the-stored-credential-{index}");
        let secret_arn = chain
            .secret(&format!("workflow/db-credentials-{index}"), &value)
            .await;
        // A role this service can act as whose documents say nothing about reading a
        // secret: a grant has to come from a document, so the call is withheld.
        let role_name = format!("SecretReadRole{index}");
        let role_arn = chain
            .role(&role_name, &grant_of(&[UNRELATED_ACTION], "*"))
            .await;
        let machine = chain
            .created(
                &format!("secret-read-{index}"),
                workflow,
                &role_arn,
                GET_SECRET_VALUE,
                &json!({ "SecretId": &secret_arn }),
            )
            .await;

        let case = format!("{} with no GetSecretValue grant", workflow.case());
        let answer = chain.ran(&machine, workflow, "denied", &case).await;
        let (status, error, cause) = answered(&answer);
        let session = session_principal(&role_arn, &cause);
        let expected = expected_cause(
            &session,
            GET_SECRET_VALUE,
            GET_SECRET_VALUE_ACTION,
            &secret_arn,
            &no_policy_allows(GET_SECRET_VALUE_ACTION),
        );
        assert_eq!(
            (status, error, cause.as_str()),
            (Some(FAILED), Some(REFUSED_ERROR), expected.as_str()),
            "case {case:?}: expected {FAILED}/{REFUSED_ERROR} with {expected:?}, got {answer}"
        );
        // The refusal is taken BEFORE the request goes anywhere, so the secret was never
        // retrieved: "this field is omitted if the secret has never been retrieved in the
        // Region" (`DescribeSecretResponse$LastAccessedDate`).
        let described = chain
            .secrets("DescribeSecret", &json!({ "SecretId": &secret_arn }))
            .await;
        assert!(
            described.get("LastAccessedDate").is_none(),
            "case {case:?}: a refused read must not have retrieved the secret, got {described}"
        );

        // The grant an operator adds to the role, which is the only thing that changes.
        chain
            .grant(
                &role_name,
                "workflow-secret-access",
                &grant_of(&[GET_SECRET_VALUE_ACTION], &secret_arn),
            )
            .await;

        let case = format!("{} once the grant is added", workflow.case());
        let answer = chain.ran(&machine, workflow, "granted", &case).await;
        let output = result(&answer, &case);
        assert_eq!(
            output.get("SecretString").and_then(Value::as_str),
            Some(value.as_str()),
            "case {case:?}: expected the stored secret in the task output, got {output}"
        );
        assert_eq!(
            output.get("ARN").and_then(Value::as_str),
            Some(secret_arn.as_str()),
            "case {case:?}: expected the secret's own ARN in the task output, got {output}"
        );
        assert_eq!(
            output
                .get("VersionStages")
                .and_then(Value::as_array)
                .map(Vec::as_slice),
            Some([json!(CURRENT_STAGE)].as_slice()),
            "case {case:?}: expected the staged version to be the one answered, got {output}"
        );
        // And the read really happened in the service that OWNS the secret, which is what
        // its own record of the retrieval says.
        let described = chain
            .secrets("DescribeSecret", &json!({ "SecretId": &secret_arn }))
            .await;
        assert!(
            described.get("LastAccessedDate").is_some(),
            "case {case:?}: expected Secrets Manager to have recorded the retrieval, got \
             {described}"
        );
    }
}

/// One served row: the operation, the request the state builds, and what the task's result
/// must carry.
struct Served {
    case: &'static str,
    machine: &'static str,
    resource: &'static str,
    parameters: Value,
    /// The member of the operation's output the row asserts, and the value it must carry
    /// (`None` where the row asserts only that the member carries entries).
    member: &'static str,
    expected: Option<String>,
}

/// EVERY operation of this service the family names and this emulator calls is performed
/// as the execution role and reports that operation's OWN output document — whichever form
/// its request addresses the secret in.
///
/// The rows differ in the operation, in how the request names the secret (its ARN, its
/// friendly name, a staging label beside the ARN) and in whether the call READS or WRITES:
/// the write is read back through Secrets Manager's own API afterwards, because a task's
/// write counts only if the owning service answers with it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_named_secret_operation_is_performed_as_the_execution_role() {
    let chain = Chain::new();
    let name = "workflow/served-secret";
    let value = "the-served-credential";
    let secret_arn = chain.secret(name, value).await;
    // A role granting every action the rows' calls are taken under, over that secret.
    let role_arn = chain
        .role(
            "SecretOperationsRole",
            &grant_of(
                &[
                    GET_SECRET_VALUE_ACTION,
                    DESCRIBE_SECRET_ACTION,
                    PUT_SECRET_VALUE_ACTION,
                    LIST_VERSION_IDS_ACTION,
                ],
                &secret_arn,
            ),
        )
        .await;
    let written = "the-rotated-credential";
    let rows = vec![
        Served {
            case: "the value read by the secret's ARN",
            machine: "served-get-by-arn",
            resource: GET_SECRET_VALUE,
            parameters: json!({ "SecretId": &secret_arn }),
            member: "SecretString",
            expected: Some(value.to_string()),
        },
        Served {
            case: "the same read addressing the secret by its friendly name",
            machine: "served-get-by-name",
            resource: GET_SECRET_VALUE,
            parameters: json!({ "SecretId": name }),
            member: "SecretString",
            expected: Some(value.to_string()),
        },
        Served {
            case: "the same read naming the staging label it answers from",
            machine: "served-get-by-stage",
            resource: GET_SECRET_VALUE,
            parameters: json!({ "SecretId": &secret_arn, "VersionStage": CURRENT_STAGE }),
            member: "SecretString",
            expected: Some(value.to_string()),
        },
        Served {
            case: "the metadata read, which carries no secret value at all",
            machine: "served-describe",
            resource: DESCRIBE_SECRET,
            parameters: json!({ "SecretId": &secret_arn }),
            member: "Name",
            expected: Some(name.to_string()),
        },
        Served {
            case: "the listing of the secret's versions",
            machine: "served-list-versions",
            resource: LIST_SECRET_VERSION_IDS,
            parameters: json!({ "SecretId": &secret_arn }),
            member: "Versions",
            expected: None,
        },
        Served {
            case: "the WRITE of a new version, whose value the owning service then holds",
            machine: "served-put-value",
            resource: PUT_SECRET_VALUE,
            parameters: json!({
                "SecretId": &secret_arn,
                "SecretString": written,
                "ClientRequestToken": version_token("rotated"),
            }),
            member: "VersionId",
            expected: Some(version_token("rotated")),
        },
    ];

    for row in rows {
        let Served {
            case,
            machine,
            resource,
            parameters,
            member,
            expected,
        } = row;
        let machine_arn = chain
            .created(machine, Workflow::Express, &role_arn, resource, &parameters)
            .await;
        let answer = chain
            .ran(&machine_arn, Workflow::Express, "only", case)
            .await;
        let output = result(&answer, case);
        let carried = output.get(member).unwrap_or_else(|| {
            panic!("case {case:?}: expected the member {member:?} in {output}")
        });
        match expected {
            Some(expected) => assert_eq!(
                carried.as_str(),
                Some(expected.as_str()),
                "case {case:?}: expected {member} to be {expected:?}, got {output}"
            ),
            None => assert!(
                carried.as_array().is_some_and(|entries| !entries.is_empty()),
                "case {case:?}: expected {member} to carry what the operation answered, got \
                 {output}"
            ),
        }
    }

    // The task's WRITE is the owning service's own record of it: the value a later read
    // through that service's API answers is the one the task stored.
    let case = "the value Secrets Manager holds after the task wrote it";
    let read = chain
        .secrets("GetSecretValue", &json!({ "SecretId": &secret_arn }))
        .await;
    assert_eq!(
        read.get("SecretString").and_then(Value::as_str),
        Some(written),
        "case {case:?}: expected the version the task wrote, got {read}"
    );
}

/// One refused row: the operation, the action its call is taken under, and the shape of
/// the documents in force on the role that runs it.
struct Refused {
    case: &'static str,
    machine: &'static str,
    resource: &'static str,
    action: &'static str,
    /// Whether the role's document DENIES the action explicitly beside a grant of it,
    /// rather than saying nothing that allows it.
    denied_explicitly: bool,
}

/// A `Task` state whose Secrets Manager call the execution role may not make fails with
/// THAT service's own access-denied refusal, over the secret the request named — and the
/// clause the sentence ends with names the document that withheld it.
///
/// The rows differ in the operation refused and in what the documents in force say: a role
/// that grants the OTHER actions of the same service but not this one, and a role whose
/// grant of this very action is overruled by an explicit `Deny` beside it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_call_the_role_may_not_make_is_refused_with_that_services_own_error() {
    let chain = Chain::new();
    let created_with = "unread";
    let secret_arn = chain.secret("workflow/refused-secret", created_with).await;
    let every_action = [
        GET_SECRET_VALUE_ACTION,
        DESCRIBE_SECRET_ACTION,
        PUT_SECRET_VALUE_ACTION,
    ];
    let rows = vec![
        Refused {
            case: "the value read, under a role granting the other actions only",
            machine: "refused-get-value",
            resource: GET_SECRET_VALUE,
            action: GET_SECRET_VALUE_ACTION,
            denied_explicitly: false,
        },
        Refused {
            case: "the metadata read, under a role granting the other actions only",
            machine: "refused-describe",
            resource: DESCRIBE_SECRET,
            action: DESCRIBE_SECRET_ACTION,
            denied_explicitly: false,
        },
        Refused {
            case: "the value WRITE, under a role granting the other actions only",
            machine: "refused-put-value",
            resource: PUT_SECRET_VALUE,
            action: PUT_SECRET_VALUE_ACTION,
            denied_explicitly: false,
        },
        Refused {
            case: "the value read, whose grant an explicit deny overrules",
            machine: "refused-explicit-deny",
            resource: GET_SECRET_VALUE,
            action: GET_SECRET_VALUE_ACTION,
            denied_explicitly: true,
        },
    ];

    for (index, row) in rows.into_iter().enumerate() {
        let Refused {
            case,
            machine,
            resource,
            action,
            denied_explicitly,
        } = row;
        let policy = if denied_explicitly {
            json!({
                "Version": "2012-10-17",
                "Statement": [
                    { "Effect": "Allow", "Action": action, "Resource": &secret_arn },
                    { "Effect": "Deny", "Action": action, "Resource": &secret_arn },
                ],
            })
        } else {
            // Every action of this service the rows use EXCEPT this row's, so the only
            // thing the row varies is that one grant.
            let granted: Vec<&str> = every_action
                .into_iter()
                .filter(|granted| *granted != action)
                .collect();
            grant_of(&granted, &secret_arn)
        };
        let role_arn = chain
            .role(&format!("RefusedSecretRole{index}"), &policy)
            .await;
        let machine_arn = chain
            .created(
                machine,
                Workflow::Express,
                &role_arn,
                resource,
                &json!({
                    "SecretId": &secret_arn,
                    "SecretString": "never-written",
                    "ClientRequestToken": version_token(machine),
                }),
            )
            .await;
        let answer = chain
            .ran(&machine_arn, Workflow::Express, "only", case)
            .await;
        let (status, error, cause) = answered(&answer);
        let session = session_principal(&role_arn, &cause);
        let because = match denied_explicitly {
            true => "with an explicit deny in an identity-based policy".to_string(),
            false => no_policy_allows(action),
        };
        let expected = expected_cause(&session, resource, action, &secret_arn, &because);
        assert_eq!(
            (status, error, cause.as_str()),
            (Some(FAILED), Some(REFUSED_ERROR), expected.as_str()),
            "case {case:?}: expected {FAILED}/{REFUSED_ERROR} with {expected:?}, got {answer}"
        );
        // The session the refusal blames is a session of THIS role, in the calling account.
        assert!(
            cause.contains(ACCOUNT),
            "case {case:?}: expected the cause to name the calling account {ACCOUNT}, got \
             {cause:?}"
        );
    }

    // Nothing any of those rows asked for happened: the secret still holds the value it
    // was created with, so no refused write wrote anything.
    let read = chain
        .secrets("GetSecretValue", &json!({ "SecretId": &secret_arn }))
        .await;
    assert_eq!(
        read.get("SecretString").and_then(Value::as_str),
        Some(created_with),
        "expected the refused writes to have written nothing, got {read}"
    );
}
