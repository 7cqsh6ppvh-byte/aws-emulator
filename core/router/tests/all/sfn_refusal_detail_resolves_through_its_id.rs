// SPDX-License-Identifier: CC0-1.0

//! The authorization id a STEP FUNCTIONS refusal points at RESOLVES — in the service that
//! owns the authorization details of a refused request.
//!
//! The rule under test: Step Functions refuses a call its caller's documents do not allow
//! with `AccessDeniedException` whose message closes with a pointer naming an authorization id
//! minted for that one refused request, and that id names a record IAM Toolbox's
//! `GetRequestAuthorizationDetails` serves: the evaluation of the `(action, resource)` pair
//! the decision was made on with the effect that decided it, and the policies that were
//! evaluated. The pointer is only worth having if what it names is really there, which is what
//! this suite pins: a refusal hands out an id, and the API the refusal names answers the
//! detail of THAT decision under it.
//!
//! Only a cross-service suite can pin it. The refusal is Step Functions'
//! (`service-com-amazonaws-sfn-awsstepfunctions`, awsJson1_0), the documents it is decided
//! from are IAM's (`service-com-amazonaws-iam-awsidentitymanagementv20100508`, awsQuery), the
//! caller is a session the token service minted
//! (`service-com-amazonaws-sts-awssecuritytokenservicev20110615`), and the record the pointer
//! names belongs to IAM Toolbox (`service-com-amazonaws-iamtoolbox-authrequestservice`,
//! restJson1, `GET /authorization-details/{authorizationId}`) — four services, meeting only
//! over the one engine the assembled emulator mounts them on.
//!
//! The WORDING of such a refusal is pinned beside the service that answers it
//! (`services/service-com-amazonaws-sfn-awsstepfunctions/tests/all/refusal_points_at_its_authorization_detail.rs`);
//! this file is about what the id in it resolves to.
//!
//! The rows vary what the rule generalises over: which operation is refused, the resource the
//! decision is made against (a state machine, one of its executions), and which grant about
//! the action did not cover it — one naming another state machine, one naming that machine's
//! executions. Only a refusal whose decision turned on the resources a grant about the action
//! names, taken on a WORKFLOW of the account, hands a caller an authorization id at all (the
//! class rule lives beside the service that words it), so only such a refusal has something to
//! resolve here; the row decided on one RUN of a workflow is here as the one that states its
//! decision and hands out nothing.

use std::collections::BTreeSet;
use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{element, form_encode};

/// The Region every call below is signed for, which is also the Region the console address in
/// a refusal's pointer names: the endpoint that decided the call.
const REGION: &str = "us-west-2";

/// The access-key id standing for the account's own published credential, which no
/// identity-based policy governs: what the fixture calls are signed as.
const ACCOUNT_KEY: &str = "EMULATORTESTKEY12345";

/// The signing names of the three endpoints these rows call.
const SFN_SIGNING_NAME: &str = "states";
const IAM_SIGNING_NAME: &str = "iam";
const STS_SIGNING_NAME: &str = "sts";

/// The target prefix Step Functions' awsJson1_0 requests name their operation under.
const SFN_TARGET_PREFIX: &str = "AWSStepFunctions";

/// IAM's and the token service's own API versions on the awsQuery wire.
const IAM_VERSION: &str = "2010-05-08";
const STS_VERSION: &str = "2011-06-15";

/// What the pointer clause names before the authorization id, and after it. Written out here
/// rather than taken from the service under test, so this suite asserts AWS's text.
const POINTER_PREFIX: &str = ". Go to https://us-west-2.console.aws.amazon.com/iam/home\
                              ?region=us-west-2#/authorization-details/";
const POINTER_API: &str = " for complete details, or call the GetRequestAuthorizationDetails \
                           API with the following authorization id: ";

/// The `EvaluatedEffect` the record of a call nothing allowed carries.
const IMPLICIT_DENY: &str = "IMPLICIT_DENY";

/// The code and status Step Functions refuses an unauthorized call with.
const ACCESS_DENIED: &str = "AccessDeniedException";
const ACCESS_DENIED_STATUS: u16 = 400;

/// The role a state machine of this suite runs as, recorded on the machine and never on the
/// caller.
const MACHINE_ROLE: &str = "arn:aws:iam::000000000000:role/StepFunctionsRole";

/// One `Pass` state that ends the execution: the definition every machine here carries.
const DEFINITION: &str = r#"{"StartAt":"Done","States":{"Done":{"Type":"Pass","End":true}}}"#;

/// The inline policy name every document below is written under.
const POLICY_NAME: &str = "in-force";

/// A SigV4 `Authorization` header whose credential scope names `signing_name` — the signature
/// itself is never checked here, and the access key id is what resolves the caller.
fn authorization(access_key_id: &str, signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential={access_key_id}/20260101/{REGION}/{signing_name}/\
         aws4_request, SignedHeaders=host, Signature=0"
    )
}

/// The emulator these rows drive: Step Functions, IAM, the token service and the service that
/// owns the authorization details of a refused request, on ONE engine, as
/// `core/router/src/lib.rs` mounts them.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_sfn_awsstepfunctions::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_sts_awssecuritytokenservicev20110615::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_iamtoolbox_authrequestservice::EmulatedService::new(engine),
    );
    router
}

/// One awsQuery call to `signing_name`, signed as the account itself, which must succeed.
async fn query(
    router: &MultiServiceRouter,
    case: &str,
    signing_name: &str,
    version: &str,
    action: &str,
    params: &[(&str, &str)],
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
        .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization(ACCOUNT_KEY, signing_name))
        .body(Bytes::from(body))
        .expect("a well-formed awsQuery request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let text = String::from_utf8_lossy(response.body()).to_string();
    assert_eq!(
        status, 200,
        "case {case:?}: the fixture {action} must succeed, got {status}: {text}"
    );
    text
}

/// One Step Functions call, signed with `access_key_id`.
async fn sfn(
    router: &MultiServiceRouter,
    access_key_id: &str,
    operation: &str,
    body: &Value,
) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{SFN_SIGNING_NAME}.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.0")
        .header("x-amz-target", format!("{SFN_TARGET_PREFIX}.{operation}"))
        .header(
            "authorization",
            authorization(access_key_id, SFN_SIGNING_NAME),
        )
        .body(Bytes::from(
            serde_json::to_vec(body).expect("the request body serializes"),
        ))
        .expect("a well-formed awsJson request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let parsed = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// `GET /authorization-details/{id}`: the read IAM Toolbox serves, signed as the account.
async fn authorization_details(router: &MultiServiceRouter, id: &str) -> (u16, Value) {
    let request = http::Request::builder()
        .method("GET")
        .uri(format!("/authorization-details/{id}"))
        .header("host", format!("{IAM_SIGNING_NAME}.amazonaws.com"))
        .header("authorization", authorization(ACCOUNT_KEY, IAM_SIGNING_NAME))
        .body(Bytes::new())
        .expect("a well-formed GetRequestAuthorizationDetails request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let parsed = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// A state machine of this account, as its ARN, created as the account itself.
async fn machine(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let (status, answer) = sfn(
        router,
        ACCOUNT_KEY,
        "CreateStateMachine",
        &json!({ "name": name, "definition": DEFINITION, "roleArn": MACHINE_ROLE }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the fixture CreateStateMachine must succeed, got {status}: {answer:?}"
    );
    answer["stateMachineArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the create answers the machine ARN, got {answer:?}"))
        .to_string()
}

/// An IAM role this account may assume, as its ARN.
async fn role(router: &MultiServiceRouter, case: &str, role_name: &str) -> String {
    let account = ::engine::emulator_account_id();
    let trust = format!(
        r#"{{"Version":"2012-10-17","Statement":[{{"Effect":"Allow","Principal":{{"AWS":"arn:aws:iam::{account}:root"}},"Action":"sts:AssumeRole"}}]}}"#
    );
    let created = query(
        router,
        case,
        IAM_SIGNING_NAME,
        IAM_VERSION,
        "CreateRole",
        &[
            ("RoleName", role_name),
            ("AssumeRolePolicyDocument", &trust),
        ],
    )
    .await;
    element(&created, "Arn")
}

/// Put `document` in force on the role as its one inline policy.
async fn put_role_policy(router: &MultiServiceRouter, case: &str, role_name: &str, document: &str) {
    query(
        router,
        case,
        IAM_SIGNING_NAME,
        IAM_VERSION,
        "PutRolePolicy",
        &[
            ("RoleName", role_name),
            ("PolicyName", POLICY_NAME),
            ("PolicyDocument", document),
        ],
    )
    .await;
}

/// A session of the role, as the key it signs with and the assumed-role ARN the token service
/// reports for it.
async fn session(
    router: &MultiServiceRouter,
    case: &str,
    role_arn: &str,
    session_name: &str,
) -> (String, String) {
    let assumed = query(
        router,
        case,
        STS_SIGNING_NAME,
        STS_VERSION,
        "AssumeRole",
        &[("RoleArn", role_arn), ("RoleSessionName", session_name)],
    )
    .await;
    (element(&assumed, "AccessKeyId"), element(&assumed, "Arn"))
}

/// The authorization id the pointer clause of `message` names, asserted to be there, to be
/// spelled in the alphabet the authorization-details read admits, and to be the SAME id in the
/// console address and in the API pointer.
fn pointed_at(case: &str, message: &str) -> String {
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
        "case {case:?}: expected the authorization id to be spelled in lowercase alphanumerics, \
         got {id:?} in {message:?}"
    );
    assert!(
        before.ends_with(&format!("{POINTER_PREFIX}{id}")),
        "case {case:?}: expected the console address of the detail to name the same id {id:?}, \
         got {message:?}"
    );
    id.to_string()
}

/// One refused call: the operation, the request it makes against the machine the fixtures
/// hold, the action its decision is made on, the resource it is made against, the document in
/// force on the caller and the effect the record must report.
struct Row {
    case: &'static str,
    operation: &'static str,
    /// Built from the ARN of the state machine the request addresses.
    request: fn(&str) -> Value,
    iam_action: &'static str,
    /// The resource the decision is made against, out of that same ARN.
    resource: fn(&str) -> String,
    /// Built from the ARN of the state machine the caller's grant is scoped to.
    document: fn(&str) -> String,
    effect: &'static str,
    /// Whether this refusal CLOSES with the pointer at its authorization detail, which is
    /// what there is an id to resolve for: a decision taken on one RUN of a workflow states
    /// itself and hands out no id
    /// (`services/service-com-amazonaws-sfn-awsstepfunctions/tests/all/refusal_points_at_its_authorization_detail.rs`
    /// is the table for that line).
    points_at_its_detail: bool,
}

/// A one-statement document over one action and one resource.
fn statement(effect: &str, action: &str, resource: &str) -> String {
    format!(
        r#"{{"Version":"2012-10-17","Statement":[{{"Effect":"{effect}","Action":"{action}","Resource":"{resource}"}}]}}"#
    )
}

/// The rows, each refused for a reason of its own.
fn rows() -> Vec<Row> {
    vec![
        // The recorded case: a grant naming the start action, scoped to ANOTHER state
        // machine, so nothing in force allows the start the caller asks for.
        Row {
            case: "a start the caller's grant on another state machine does not cover",
            operation: "StartExecution",
            request: |machine| json!({ "stateMachineArn": machine, "name": "refused" }),
            iam_action: "states:StartExecution",
            resource: |machine| machine.to_string(),
            document: |granted| statement("Allow", "states:StartExecution", granted),
            effect: IMPLICIT_DENY,
            points_at_its_detail: true,
        },
        // Another operation, addressed by EXECUTION ARN: a decision taken on one RUN of a
        // workflow states itself and points at nothing, so this refusal hands out no id even
        // though its grant SPELLS the read it asks for.
        Row {
            case: "a read of one execution the caller's grant elsewhere does not cover",
            operation: "DescribeExecution",
            request: |machine| {
                json!({ "executionArn": machine.replace(":stateMachine:", ":execution:") + ":one" })
            },
            iam_action: "states:DescribeExecution",
            resource: |machine| machine.replace(":stateMachine:", ":execution:") + ":one",
            document: |granted| {
                statement(
                    "Allow",
                    "states:DescribeExecution",
                    &(granted.replace(":stateMachine:", ":execution:") + ":*"),
                )
            },
            effect: IMPLICIT_DENY,
            points_at_its_detail: false,
        },
        // A THIRD operation, a read of the state machine itself: its grant SPELLS that read
        // and names the machine the fixtures granted, so it is about no resource this request
        // addresses.
        Row {
            case: "a read of the state machine the caller's grant elsewhere does not cover",
            operation: "DescribeStateMachine",
            request: |machine| json!({ "stateMachineArn": machine }),
            iam_action: "states:DescribeStateMachine",
            resource: |machine| machine.to_string(),
            document: |granted| statement("Allow", "states:DescribeStateMachine", granted),
            effect: IMPLICIT_DENY,
            points_at_its_detail: true,
        },
    ]
}

/// The whole sentence a refusal nothing in force allowed states: the opening naming the
/// decision, and the clause saying which of IAM's rules withheld the grant — with nothing
/// after it.
fn expected_sentence_with_reason(opening: &str, action: &str) -> String {
    format!("{opening} because no identity-based policy allows the {action} action")
}

/// RULE: the authorization id a Step Functions refusal points at names the authorization
/// details of THAT refused request, which the service owning them serves: the evaluation of
/// the action and the resource the decision was made on, with the effect that decided it, and
/// the policies in force on the caller.
#[tokio::test]
async fn a_step_functions_refusal_points_at_a_record_the_toolbox_service_serves() {
    let router = build_router();
    // The machine the rows ADDRESS, and the one their grants are scoped to: what a row asks
    // for is a call about the first, which the document in force is not about.
    let addressed = machine(&router, "the addressed machine", "addressed").await;
    let granted = machine(&router, "the granted machine", "granted").await;
    let role_name = "detail-pointer-runner";
    let role_arn = role(&router, "the caller's role", role_name).await;
    let (key, session_arn) = session(&router, "the caller's session", &role_arn, "starter").await;

    let mut minted: Vec<String> = Vec::new();
    for row in rows() {
        put_role_policy(&router, row.case, role_name, &(row.document)(&granted)).await;
        let (status, answer) = sfn(&router, &key, row.operation, &(row.request)(&addressed)).await;
        assert_eq!(
            status, ACCESS_DENIED_STATUS,
            "case {:?}: expected the refusal of an unauthorized call, got {status}: {answer:?}",
            row.case
        );
        assert_eq!(
            answer["__type"]
                .as_str()
                .and_then(|named| named.rsplit(['#', ':']).next())
                .unwrap_or_default(),
            ACCESS_DENIED,
            "case {:?}: expected the code {ACCESS_DENIED}, got {answer:?}",
            row.case
        );
        let message = answer
            .get("message")
            .or_else(|| answer.get("Message"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        // The sentence names the decision; what this suite is about is the id after it.
        let expected_sentence = format!(
            "User: {session_arn} is not authorized to perform: {} on resource: {}",
            row.iam_action,
            (row.resource)(&addressed)
        );
        assert!(
            message.starts_with(&expected_sentence),
            "case {:?}: expected the refusal to open {expected_sentence:?}, got {message:?}",
            row.case
        );
        // A refusal that points at no detail hands out no id, so there is nothing to
        // resolve: the sentence is the whole message.
        if !row.points_at_its_detail {
            assert_eq!(
                message, expected_sentence_with_reason(&expected_sentence, row.iam_action),
                "case {:?}: expected the refusal to state its decision alone, got {message:?}",
                row.case
            );
            continue;
        }
        let authorization_id = pointed_at(row.case, &message);
        minted.push(authorization_id.clone());

        // The id resolves — in the service that owns the record, over its own wire.
        let (detail_status, detail) = authorization_details(&router, &authorization_id).await;
        assert_eq!(
            detail_status, 200,
            "case {:?}: expected the authorization id {authorization_id:?} to resolve, got \
             {detail_status}: {detail:?}",
            row.case
        );

        // The record is about THIS request: the action and the resource the decision was made
        // on, and the effect that decided it.
        let evaluations = detail["evaluations"].as_array().cloned().unwrap_or_default();
        assert_eq!(
            evaluations.len(),
            1,
            "case {:?}: expected one evaluation, got {detail:?}",
            row.case
        );
        let evaluation = &evaluations[0];
        assert_eq!(
            (
                evaluation["action"].as_str(),
                evaluation["resource"].as_str(),
                evaluation["evaluatedEffect"].as_str(),
            ),
            (
                Some(row.iam_action),
                Some((row.resource)(&addressed).as_str()),
                Some(row.effect),
            ),
            "case {:?}: expected the evaluation of {} on {} to report {}, got {evaluation:?}",
            row.case,
            row.iam_action,
            (row.resource)(&addressed),
            row.effect
        );

        // The policies that were evaluated: the one document in force on the ROLE whose
        // permissions the session has, identified as the inline policy it is.
        let policies = detail["policies"].as_array().cloned().unwrap_or_default();
        assert!(
            policies.iter().any(|policy| {
                policy["type"].as_str() == Some("IDENTITY_BASED_POLICY")
                    && policy["inline"].as_bool() == Some(true)
                    && policy["uri"]
                        .as_str()
                        .is_some_and(|uri| uri.ends_with(POLICY_NAME))
                    && policy["attachedTo"][0]["arn"].as_str() == Some(role_arn.as_str())
            }),
            "case {:?}: expected the evaluated policies to carry the role's own document, got \
             {policies:?}",
            row.case
        );
    }

    // Each refusal is pointed at a record of its own.
    let distinct: BTreeSet<&String> = minted.iter().collect();
    assert_eq!(
        distinct.len(),
        minted.len(),
        "expected every refusal to mint its own authorization id, got {minted:?}"
    );

    // And the same call, once the grant is scoped to the machine it addresses, is SERVED: a
    // record is filed for a refusal and for nothing else.
    put_role_policy(
        &router,
        "the granted start",
        role_name,
        &statement("Allow", "states:StartExecution", &addressed),
    )
    .await;
    let (status, answer) = sfn(
        &router,
        &key,
        "StartExecution",
        &json!({ "stateMachineArn": addressed, "name": "served" }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"the granted start\": expected the start to be served, got {status}: {answer:?}"
    );
    assert!(
        answer["executionArn"].as_str().is_some_and(|arn| !arn.is_empty()),
        "case \"the granted start\": expected the started execution's ARN, got {answer:?}"
    );
}
