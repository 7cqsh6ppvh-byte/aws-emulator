// SPDX-License-Identifier: CC0-1.0

//! What the END of an `AccessDeniedException` of this service is: the POINTER at the
//! authorization detail of the decision that refused the call.
//!
//! The rule under test: a call this service refuses by evaluating the policies in force is
//! answered HTTP 400 `AccessDeniedException` whose message is IAM's own sentence — the
//! principal that signed, the action it asked for, the resource it asked for it on and the
//! clause saying which of IAM's rules withheld the grant — and ONE class of such a refusal
//! CLOSES that sentence with
//! `. Go to https://<region>.console.aws.amazon.com/iam/home?region=<region>#/authorization-details/<id>
//! for complete details, or call the GetRequestAuthorizationDetails API with the following
//! authorization id: <id>`: the console address of that decision's record and the API to read
//! it from, naming one authorization id twice. The id is minted per refused request, so it is
//! the one part of the message two refusals of the same call differ in; every other character
//! is a fact of the request and of the documents in force. The Region in the address is the
//! Region the refused request was made for, because that is the endpoint that decided it.
//!
//! What selects that class is what the identity's own documents say about the ACTION the call
//! asked for, what the decision turned on, and WHICH RESOURCE it was taken on: the pointer
//! closes the refusal of a caller holding a grant that SPELLS that action, no statement of
//! whose documents is about this request, the decision being taken on a WORKFLOW resource the
//! account HOLDS — because the sentence's reason, that no identity-based policy allows the
//! action, is then not the whole story and the record of the decision is what says which
//! resources the grant did cover. A refusal no document in force says anything about the
//! action states that reason and STOPS there, and so do one a statement ABOUT the request
//! withheld — explicitly denying it, or granting it only under a `Condition` the request's own
//! values do not satisfy — one a permissions boundary withheld, whose sentence already names
//! the kind of statement that refused the call, one decided against the ARN the call would
//! MINT rather than a resource the account holds, and one decided against ONE RUN of a
//! workflow — an execution, a synchronous Express execution, a Map Run — rather than against a
//! workflow itself. The line itself is pinned in `refusal_detail_pointer_denial_class.rs` and
//! `refusal_detail_pointer_resource_scope_line.rs`.
//!
//! Nothing else selects the pointer: not which action was asked for, not whether the call
//! reads or writes, not whether the caller is a role SESSION or an identity holding a
//! long-term key, and not which Region the call was made for.
//!
//! This file is where that tail is pinned for this service, and it owns the ONE reader of
//! such a refusal in this crate's suites ([`assert_points_at_its_detail`] for the class that
//! points at its detail, [`assert_states_the_decision_alone`] for every other): a suite about
//! something else — which resource a refusal names, which document decided it — states the
//! sentence it set up and calls that reader, rather than writing the pointer out again. That
//! the id a refusal hands out RESOLVES through the operation the message names is a question
//! about two services, so it is pinned where both are mounted:
//! `core/router/tests/all/sfn_refusal_detail_resolves_through_its_id.rs`.

use std::collections::BTreeSet;
use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_sfn_awsstepfunctions::EmulatedService;

use crate::execution_data_encryption::{form_encode, xml_element};
use crate::state_machine_lifecycle::{error_code, string, ACCOUNT, HELLO_DEFINITION, REGION};

/// The code AWS's authorization layer refuses a call with, and the status this endpoint
/// answers every refusal of a caller under.
const ACCESS_DENIED: &str = "AccessDeniedException";
const ACCESS_DENIED_STATUS: u16 = 400;

/// The access-key id standing for the account's own published credential, which no
/// identity-based policy governs: what the fixtures are created with.
const ACCOUNT_KEY: &str = "AKIDEXAMPLE";

/// The role a state machine of this suite runs as — recorded on the machine, never the
/// caller: what the rows decide is what the CALLER may do.
const MACHINE_ROLE: &str = "arn:aws:iam::000000000000:role/StepFunctionsRole";

/// IAM's and the token service's own API versions, as their awsQuery requests carry them.
const IAM_VERSION: &str = "2010-05-08";
const STS_VERSION: &str = "2011-06-15";

/// A SECOND Region the rows sign for: the console the pointer names is the one of the Region
/// the refused request was made for, so one row of every refused class is made here.
const OTHER_REGION: &str = "eu-west-1";

/// The inline policy name every document below is written under.
const POLICY_NAME: &str = "inline";

/// What a refusal of this service closes with, up to the authorization id: the opening of the
/// pointer clause, which no sentence of a refusal contains, so it is where a message is cut
/// into its sentence and its pointer.
const POINTER_OPENING: &str = ". Go to https://";

/// What separates the console address in that clause from the authorization id given a second
/// time.
const POINTER_API: &str = " for complete details, or call the GetRequestAuthorizationDetails \
                           API with the following authorization id: ";

/// The console address of an authorization detail, for a decision taken in `region`: written
/// out here rather than taken from the service under test, so the suites assert AWS's text.
fn pointer_prefix(region: &str) -> String {
    format!(
        "{POINTER_OPENING}{region}.console.aws.amazon.com/iam/home?region=\
         {region}#/authorization-details/"
    )
}

/// Assert that `message` is the refusal this service answers a decision with: `sentence`,
/// closed by the pointer at that decision's authorization details in the console of
/// `region` — and answer the authorization id the pointer names.
///
/// The id is minted per refused request, so it is read out of the message rather than
/// predicted; it is asserted to be spelled in the alphabet the authorization-details read
/// admits and to be the SAME id in the console address and in the API pointer. Every other
/// character of the message is asserted.
pub(crate) fn assert_points_at_its_detail(
    case: &str,
    message: &str,
    sentence: &str,
    region: &str,
) -> String {
    let (before, id) = message.split_once(POINTER_API).unwrap_or_else(|| {
        panic!(
            "case {case:?}: expected the refusal to point at its authorization details, got \
             {message:?}"
        )
    });
    assert!(
        !id.is_empty()
            && id
                .chars()
                .all(|character| character.is_ascii_lowercase() || character.is_ascii_digit()),
        "case {case:?}: expected the authorization id to be spelled in lowercase \
         alphanumerics, got {id:?} in {message:?}"
    );
    assert_eq!(
        before,
        format!("{sentence}{}{id}", pointer_prefix(region)),
        "case {case:?}: expected the refusal to be worded {sentence:?} and to close with the \
         pointer at its authorization details, got {message:?}"
    );
    id.to_string()
}

/// Assert that `message` is the refusal this service answers a decision of every OTHER class
/// with: `sentence` and nothing after it — no pointer, and so no authorization id handed to a
/// caller.
///
/// The pointer's opening is looked for on its own, so a message that carries one is reported
/// as the class error it is rather than as a long string mismatch.
pub(crate) fn assert_states_the_decision_alone(case: &str, message: &str, sentence: &str) {
    assert!(
        !message.contains(POINTER_OPENING),
        "case {case:?}: expected the refusal to state its decision alone, got the pointer at an \
         authorization detail in {message:?}"
    );
    assert_eq!(
        message, sentence,
        "case {case:?}: expected the refusal to be worded {sentence:?} and to end there, got \
         {message:?}"
    );
}

/// Step Functions, IAM and the token service over ONE engine, the shape
/// `core/router/src/lib.rs` mounts them in: the policies the decision reads are the documents
/// IAM's own handlers wrote, and the session a request speaks for is the one the token service
/// minted.
struct Deployment {
    router: MultiServiceRouter,
}

impl Deployment {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // The signatures below are not real ones; what names the caller is the access key id
        // in the credential scope, which is what these rows vary.
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(Arc::clone(&engine)));
        router.register_service(
            service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(
                Arc::clone(&engine),
            ),
        );
        router.register_service(
            service_com_amazonaws_sts_awssecuritytokenservicev20110615::EmulatedService::new(
                engine,
            ),
        );
        Self { router }
    }

    /// One Step Functions call, signed with `access_key_id` in a credential scope naming
    /// `region` — which is the Region this endpoint answers it in.
    async fn sfn_as(
        &self,
        access_key_id: &str,
        region: &str,
        operation: &str,
        body: &Value,
    ) -> (u16, Value) {
        let request = http::Request::builder()
            .method("POST")
            .uri("/")
            .header("host", format!("states.{region}.amazonaws.com"))
            .header("content-type", "application/x-amz-json-1.0")
            .header("x-amz-target", format!("AWSStepFunctions.{operation}"))
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential={access_key_id}/20260101/{region}/states/\
                     aws4_request, SignedHeaders=host;x-amz-target, Signature=0123456789abcdef"
                ),
            )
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
            serde_json::from_slice(&bytes).unwrap_or_else(|error| {
                panic!(
                    "case {operation}: expected a JSON body, got {error} for {:?}",
                    String::from_utf8_lossy(&bytes)
                )
            })
        };
        (status, parsed)
    }

    /// One Step Functions call signed with the account's own credential in the harness
    /// Region, requiring 200: the fixtures.
    async fn sfn(&self, operation: &str, body: &Value) -> Value {
        let (status, parsed) = self.sfn_as(ACCOUNT_KEY, REGION, operation, body).await;
        assert_eq!(
            status, 200,
            "case {operation}: expected 200 from Step Functions, got {status} with {parsed:?}"
        );
        parsed
    }

    /// One awsQuery call to `signing_name`, signed with the account's own credential.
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
            .uri("/")
            .header("host", format!("{signing_name}.amazonaws.com"))
            .header("content-type", "application/x-www-form-urlencoded")
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 \
                     Credential={ACCOUNT_KEY}/20260101/{REGION}/{signing_name}/aws4_request, \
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
            "case {action}: expected 200 from {signing_name}, got {status} with {text}"
        );
        text
    }

    /// An IAM role this account may assume, as its ARN.
    async fn role(&self, role_name: &str) -> String {
        let trust = json!({
            "Version": "2012-10-17",
            "Statement": [{
                "Effect": "Allow",
                "Principal": { "AWS": format!("arn:aws:iam::{ACCOUNT}:root") },
                "Action": "sts:AssumeRole",
            }]
        });
        let created = self
            .query(
                "iam",
                IAM_VERSION,
                "CreateRole",
                &[
                    ("RoleName", role_name.to_string()),
                    ("AssumeRolePolicyDocument", trust.to_string()),
                ],
            )
            .await;
        xml_element(&created, "Arn")
            .unwrap_or_else(|| panic!("CreateRole answers the role Arn, got {created}"))
    }

    /// An IAM user, as the access key id a request speaks for it with and its ARN.
    async fn user(&self, user_name: &str) -> (String, String) {
        let created = self
            .query(
                "iam",
                IAM_VERSION,
                "CreateUser",
                &[("UserName", user_name.to_string())],
            )
            .await;
        let arn = xml_element(&created, "Arn")
            .unwrap_or_else(|| panic!("CreateUser answers the user Arn, got {created}"));
        let minted = self
            .query(
                "iam",
                IAM_VERSION,
                "CreateAccessKey",
                &[("UserName", user_name.to_string())],
            )
            .await;
        let key = xml_element(&minted, "AccessKeyId")
            .unwrap_or_else(|| panic!("CreateAccessKey answers an AccessKeyId, got {minted}"));
        (key, arn)
    }

    /// A session of the role `role_arn`, as the key it signs with and the assumed-role ARN
    /// `sts:GetCallerIdentity` reports for it — what a call made by an execution role, or by
    /// a client that assumed a least-privilege role, presents.
    async fn session(&self, role_arn: &str, session_name: &str) -> (String, String) {
        let assumed = self
            .query(
                "sts",
                STS_VERSION,
                "AssumeRole",
                &[
                    ("RoleArn", role_arn.to_string()),
                    ("RoleSessionName", session_name.to_string()),
                ],
            )
            .await;
        let key = xml_element(&assumed, "AccessKeyId")
            .unwrap_or_else(|| panic!("AssumeRole answers an AccessKeyId, got {assumed}"));
        let arn = xml_element(&assumed, "Arn")
            .unwrap_or_else(|| panic!("AssumeRole answers the assumed-role Arn, got {assumed}"));
        (key, arn)
    }

    /// Replace the inline document in force on an identity, which is what granting, revoking
    /// and re-scoping a permission does.
    async fn set_policy(&self, caller: &Caller, document: &Value) {
        let (action, named_by, name) = match caller {
            Caller::Session { role_name, .. } => ("PutRolePolicy", "RoleName", *role_name),
            Caller::User { user_name, .. } => ("PutUserPolicy", "UserName", *user_name),
        };
        self.query(
            "iam",
            IAM_VERSION,
            action,
            &[
                (named_by, name.to_string()),
                ("PolicyName", POLICY_NAME.to_string()),
                ("PolicyDocument", document.to_string()),
            ],
        )
        .await;
    }
}

/// WHO a row's call is made as.
enum Caller {
    /// A session of an IAM role: the caller the recorded refusal was answered to.
    Session {
        role_name: &'static str,
        key: String,
        arn: String,
    },
    /// An identity holding a long-term access key of its own.
    User {
        user_name: &'static str,
        key: String,
        arn: String,
    },
}

impl Caller {
    /// The access key id this caller's requests are signed with.
    fn key(&self) -> &str {
        match self {
            Self::Session { key, .. } | Self::User { key, .. } => key,
        }
    }

    /// The principal a refusal names, as `sts:GetCallerIdentity` reports it.
    fn principal(&self) -> &str {
        match self {
            Self::Session { arn, .. } | Self::User { arn, .. } => arn,
        }
    }

    fn case(&self) -> &'static str {
        match self {
            Self::Session { .. } => "a session of an IAM role",
            Self::User { .. } => "an identity holding a long-term key",
        }
    }
}

/// An identity document with the statements given, under the version IAM's documents declare.
fn policy(statements: Vec<Value>) -> Value {
    json!({ "Version": "2012-10-17", "Statement": statements })
}

/// One statement allowing `actions` on `resources`.
fn allowing(actions: &[&str], resources: &[&str]) -> Value {
    json!({ "Effect": "Allow", "Action": actions, "Resource": resources })
}

/// The clause a call no document in force allows is refused with.
fn no_grant(action: &str) -> String {
    format!("because no identity-based policy allows the {action} action")
}

/// The clause a call a statement about it explicitly denies is refused with.
const EXPLICIT_DENY: &str = "with an explicit deny in an identity-based policy";

/// IAM's own sentence for a refusal: who was refused, which action, on which resource, and
/// which of IAM's rules refused it.
fn not_authorized(principal: &str, action: &str, resource: &str, reason: &str) -> String {
    format!(
        "User: {principal} is not authorized to perform: {action} on resource: {resource} {reason}"
    )
}

/// One refused call: what the caller holds, what it asks for, where, the sentence that
/// refusal is worded in, and whether it closes with the pointer at its decision's detail.
struct Row {
    case: &'static str,
    /// The document put in force on the caller, built from the ARN of the state machine the
    /// fixtures hold.
    document: fn(&str) -> Value,
    /// The operation called, which is also the second half of the action it performs.
    operation: &'static str,
    /// The request, built from the ARNs the row addresses in the Region it signs for.
    request: fn(&Addressed) -> Value,
    /// The resource the refusal names, out of those same ARNs.
    resource: fn(&Addressed) -> String,
    /// The clause closing the sentence, for the action the call performs.
    reason: fn(&str) -> String,
    /// The Region the call is signed for.
    region: &'static str,
    /// Whether the document in force SPELLS the action this call asks for, which is what makes
    /// the refusal close with the pointer at the detail of its decision.
    points_at_its_detail: bool,
}

/// The ARNs one row addresses, in the Region it signs for.
struct Addressed {
    /// The state machine the request names, which is NOT the one the row's grant covers.
    machine: String,
    /// An execution of it, as a request addressed by execution ARN names one.
    execution: String,
}

impl Addressed {
    fn in_region(region: &str) -> Self {
        Self {
            machine: format!("arn:aws:states:{region}:{ACCOUNT}:stateMachine:addressed"),
            execution: format!("arn:aws:states:{region}:{ACCOUNT}:execution:addressed:one"),
        }
    }
}

/// The rows: one refused call each, differing along what the rule generalises over — which
/// action is asked for, whether the request addresses a state machine or an execution,
/// whether the call reads or writes, which document decided the refusal, which Region the
/// call was made for, and what the document in force SAYS about the action asked for — the
/// last two of those, with the KIND of resource the decision is taken on, being what decides
/// whether the refusal closes with the pointer. The first two are the legs
/// the recorded check makes: a grant written on one state machine ARN, and a grant written on
/// EXECUTION ARNs, neither of which covers the start the caller asks for and both of which
/// spell the start action.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a start the caller's grant on another state machine does not cover",
            document: |granted| policy(vec![allowing(&["states:StartExecution"], &[granted])]),
            operation: "StartExecution",
            request: |addressed| json!({ "stateMachineArn": addressed.machine, "name": "run" }),
            resource: |addressed| addressed.machine.clone(),
            reason: no_grant,
            region: REGION,
            points_at_its_detail: true,
        },
        Row {
            case: "a start the caller's grant on execution ARNs does not cover",
            document: |granted| {
                // The grant the recorded check's second leg writes: the start action on the
                // EXECUTION ARNs of the state machine the account holds, which is not the
                // resource a start is taken on.
                let executions = granted.replace(":stateMachine:", ":execution:");
                policy(vec![allowing(
                    &["states:StartExecution"],
                    &[&format!("{executions}:*")],
                )])
            },
            operation: "StartExecution",
            request: |addressed| json!({ "stateMachineArn": addressed.machine, "name": "run" }),
            resource: |addressed| addressed.machine.clone(),
            reason: no_grant,
            region: REGION,
            points_at_its_detail: true,
        },
        Row {
            // The SAME document, asked about an action it does not spell: a grant of the
            // asynchronous start says nothing about the synchronous one, so this refusal has
            // no statement about the action asked for to point at.
            case: "a synchronous start nothing allows",
            document: |granted| policy(vec![allowing(&["states:StartExecution"], &[granted])]),
            operation: "StartSyncExecution",
            request: |addressed| json!({ "stateMachineArn": addressed.machine }),
            resource: |addressed| addressed.machine.clone(),
            reason: no_grant,
            region: REGION,
            points_at_its_detail: false,
        },
        Row {
            // An operation the recorded check did not make, addressed by EXECUTION ARN: a
            // read, which moves nothing, and which the document in force does not name.
            case: "a read of one execution nothing allows",
            document: |granted| policy(vec![allowing(&["states:StartExecution"], &[granted])]),
            operation: "DescribeExecution",
            request: |addressed| json!({ "executionArn": addressed.execution }),
            resource: |addressed| addressed.execution.clone(),
            reason: no_grant,
            region: REGION,
            points_at_its_detail: false,
        },
        Row {
            // The same read by a caller whose grant SPELLS it, scoped to the executions of
            // another machine: the decision that refuses it is taken on ONE RUN of a
            // workflow, which states its decision and stops there however the documents in
            // force are written.
            case: "a read the caller's grant on another machine's executions does not cover",
            document: |granted| {
                let executions = granted.replace(":stateMachine:", ":execution:");
                policy(vec![allowing(
                    &["states:DescribeExecution"],
                    &[&format!("{executions}:*")],
                )])
            },
            operation: "DescribeExecution",
            request: |addressed| json!({ "executionArn": addressed.execution }),
            resource: |addressed| addressed.execution.clone(),
            reason: no_grant,
            region: REGION,
            points_at_its_detail: false,
        },
        Row {
            // A caller holding no grant of this service at all, as against one holding a
            // grant that names the action and not the resource.
            case: "a start by a caller holding only another service's actions",
            document: |_| {
                policy(vec![allowing(
                    &["logs:CreateLogGroup", "logs:PutLogEvents"],
                    &["*"],
                )])
            },
            operation: "StartExecution",
            request: |addressed| json!({ "stateMachineArn": addressed.machine, "name": "run" }),
            resource: |addressed| addressed.machine.clone(),
            reason: no_grant,
            region: REGION,
            points_at_its_detail: false,
        },
        Row {
            // The OTHER decision: a statement about the request says `Deny` over a grant of
            // everything, so the clause is the explicit one — which names the kind of
            // statement that refused the call and points at nothing further.
            case: "a start a statement about it explicitly denies",
            document: |_| {
                policy(vec![
                    allowing(&["states:*"], &["*"]),
                    json!({
                        "Effect": "Deny",
                        "Action": "states:StartExecution",
                        "Resource": "*",
                    }),
                ])
            },
            operation: "StartExecution",
            request: |addressed| json!({ "stateMachineArn": addressed.machine, "name": "run" }),
            resource: |addressed| addressed.machine.clone(),
            reason: |_| EXPLICIT_DENY.to_string(),
            region: REGION,
            points_at_its_detail: false,
        },
        Row {
            // ANOTHER Region: the console the pointer names is the one of the Region the
            // request was made for, and the resource the refusal names is of that Region too.
            case: "a start made for another Region",
            document: |granted| policy(vec![allowing(&["states:StartExecution"], &[granted])]),
            operation: "StartExecution",
            request: |addressed| json!({ "stateMachineArn": addressed.machine, "name": "run" }),
            resource: |addressed| addressed.machine.clone(),
            reason: no_grant,
            region: OTHER_REGION,
            points_at_its_detail: true,
        },
    ]
}

/// The message a refusal carries, whichever casing the envelope spells it in.
fn message(body: &Value) -> String {
    body.get("message")
        .or_else(|| body.get("Message"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// RULE: every refusal this service decides from the policies in force names the decision and
/// says which of IAM's rules withheld the grant, and the refusal of a caller holding a grant
/// that SPELLS the action asked for — and no other — then points at that decision's
/// authorization details, where that decision was taken on a WORKFLOW of the account:
/// whichever action was asked for, reading or writing, for whichever kind of caller, in
/// whichever Region. Every refusal that does point names an authorization id of its own.
#[tokio::test]
async fn the_refusal_of_a_grant_that_names_the_action_points_at_the_detail_of_its_decision() {
    let deployment = Deployment::new();
    // The one state machine the rows' grants are written on, and the one the account really
    // holds: what the rows address is a machine their documents do NOT cover, which the gate
    // decides without looking any of them up.
    let granted = string(
        &deployment
            .sfn(
                "CreateStateMachine",
                &json!({
                    "name": "granted",
                    "definition": HELLO_DEFINITION,
                    "roleArn": MACHINE_ROLE,
                }),
            )
            .await,
        "stateMachineArn",
    );

    let role_arn = deployment.role("detail-pointer-runner").await;
    let (session_key, session_arn) = deployment.session(&role_arn, "starter").await;
    let (user_key, user_arn) = deployment.user("detail-pointer-user").await;
    let callers = [
        Caller::Session {
            role_name: "detail-pointer-runner",
            key: session_key,
            arn: session_arn,
        },
        Caller::User {
            user_name: "detail-pointer-user",
            key: user_key,
            arn: user_arn,
        },
    ];

    let mut minted: Vec<String> = Vec::new();
    for caller in &callers {
        for row in rows() {
            let case = format!("{} refused {}", caller.case(), row.case);
            deployment
                .set_policy(caller, &(row.document)(&granted))
                .await;
            let addressed = Addressed::in_region(row.region);
            let (status, answer) = deployment
                .sfn_as(
                    caller.key(),
                    row.region,
                    row.operation,
                    &(row.request)(&addressed),
                )
                .await;
            assert_eq!(
                (status, error_code(&answer).as_str()),
                (ACCESS_DENIED_STATUS, ACCESS_DENIED),
                "case {case:?}: expected the refusal of an unauthorized call, got {status} with \
                 {answer:?}"
            );
            let action = format!("states:{}", row.operation);
            let sentence = not_authorized(
                caller.principal(),
                &action,
                &(row.resource)(&addressed),
                &(row.reason)(&action),
            );
            if row.points_at_its_detail {
                minted.push(assert_points_at_its_detail(
                    &case,
                    &message(&answer),
                    &sentence,
                    row.region,
                ));
            } else {
                assert_states_the_decision_alone(&case, &message(&answer), &sentence);
            }
        }
    }

    let distinct: BTreeSet<&String> = minted.iter().collect();
    assert_eq!(
        distinct.len(),
        minted.len(),
        "expected each refusal to point at an authorization detail of its own, got {minted:?}"
    );
}

/// RULE: the sentence and the pointer are facts of the request and of the documents in force
/// EXCEPT the authorization id, so the same refused call made again answers the identical
/// message up to a FRESH id — and a call the documents DO allow is served, with no pointer to
/// answer because there is no refusal.
#[tokio::test]
async fn the_same_refused_call_is_worded_identically_with_a_fresh_id_and_a_grant_serves_it() {
    let deployment = Deployment::new();
    let machine = string(
        &deployment
            .sfn(
                "CreateStateMachine",
                &json!({
                    "name": "repeated",
                    "definition": HELLO_DEFINITION,
                    "roleArn": MACHINE_ROLE,
                }),
            )
            .await,
        "stateMachineArn",
    );
    let elsewhere = format!("arn:aws:states:{REGION}:{ACCOUNT}:stateMachine:somewhere-else");
    let role_arn = deployment.role("repeated-runner").await;
    let (key, session_arn) = deployment.session(&role_arn, "repeated").await;
    let caller = Caller::Session {
        role_name: "repeated-runner",
        key,
        arn: session_arn.clone(),
    };

    // The grant the recorded check starts from: the action the call performs, scoped to a
    // state machine that is not the one addressed.
    deployment
        .set_policy(
            &caller,
            &policy(vec![allowing(&["states:StartExecution"], &[&elsewhere])]),
        )
        .await;
    let action = "states:StartExecution";
    let sentence = not_authorized(&session_arn, action, &machine, &no_grant(action));
    let mut minted: Vec<String> = Vec::new();
    for attempt in 0..3 {
        let case = format!("the repeated start, attempt {attempt}");
        let (status, answer) = deployment
            .sfn_as(
                caller.key(),
                REGION,
                "StartExecution",
                &json!({ "stateMachineArn": machine, "name": format!("repeated-{attempt}") }),
            )
            .await;
        assert_eq!(
            status, ACCESS_DENIED_STATUS,
            "case {case:?}: expected the start to be refused, got {status} with {answer:?}"
        );
        minted.push(assert_points_at_its_detail(
            &case,
            &message(&answer),
            &sentence,
            REGION,
        ));
    }
    let distinct: BTreeSet<&String> = minted.iter().collect();
    assert_eq!(
        distinct.len(),
        minted.len(),
        "expected every refusal of the same call to name its own authorization id, got \
         {minted:?}"
    );

    // Scoped to the state machine the request names, the identical call is SERVED: the
    // pointer closes a refusal, and there is nothing of it in an answer.
    deployment
        .set_policy(
            &caller,
            &policy(vec![allowing(&["states:StartExecution"], &[&machine])]),
        )
        .await;
    let (status, answer) = deployment
        .sfn_as(
            caller.key(),
            REGION,
            "StartExecution",
            &json!({ "stateMachineArn": machine, "name": "granted-run" }),
        )
        .await;
    assert_eq!(
        status, 200,
        "case the granted start: expected the start to be served, got {status} with {answer:?}"
    );
    assert!(
        !string(&answer, "executionArn").is_empty(),
        "case the granted start: expected the started execution's ARN, got {answer:?}"
    );
}
