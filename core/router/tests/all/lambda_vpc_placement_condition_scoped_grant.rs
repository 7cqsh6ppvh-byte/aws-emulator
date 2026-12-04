// SPDX-License-Identifier: CC0-1.0

//! The IAM CONDITION a client confines Lambda's network placement with, across the four
//! services that decision spans.
//!
//! RULE: a Lambda control-plane call whose own input binds the VPC configuration a function is
//! attached to — `CreateFunction` and `UpdateFunctionConfiguration`, the two operations that
//! bind `VpcConfig`
//! (`smithy_query(query="operation",operation="CreateFunction,UpdateFunctionConfiguration",model_path="services/service-com-amazonaws-lambda-awsgirapiservice/smithy-model/com-amazonaws-lambda-awsgirapiservice.json")`)
//! — is authorized with the placement that configuration asks for published as this service's
//! own request condition keys, `lambda:SecurityGroupIds` and `lambda:SubnetIds` for the ids its
//! two lists name. Each key is multi-valued, one value per id, and modelled whether or not the
//! request asked for an attachment at all. So an identity-based `Allow` whose `Condition` is
//! written over one of those keys AUTHORIZES every call whose placement satisfies the
//! condition — the call is served and the placement reads back — and only a call that does not
//! satisfy it falls to IAM's default deny: `AccessDeniedException` (HTTP 403) carrying the one
//! sentence IAM words an authorization failure with, before anything is written.
//!
//! The decision spans four services, which is why this suite lives here: the caller's role,
//! its inline policy and its session are made with IAM's and STS's OWN operations on the one
//! engine that serves Lambda (`CreateRole`, `PutRolePolicy`, `AssumeRole`), so the documents
//! the gate reads are the ones those calls persisted and the credential presented is the one
//! `AssumeRole` minted; and every VPC, subnet and security group a row names was minted by
//! Amazon EC2 itself on that same engine, so the placement Lambda resolves is the account's own
//! inventory. Every outcome is read back through `GetFunctionConfiguration`, so a refusal that
//! still wrote, or an answer that was never persisted, fails here.
//!
//! The rows differ along what the rule generalises over: WHICH operation writes the placement
//! (the create and the configuration update), WHICH key the grant is conditioned on (the groups
//! and the subnets), the condition OPERATOR it is written under (IAM's two set qualifiers, an
//! unqualified equality, and no condition at all), how many ids the request names under a key
//! (two, one, none), and whether the ids it names are the approved ones.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_lambda_awsgirapiservice::state::ComAmazonawsLambdaAwsgirapiserviceState;
use smithy_server_runtime::MultiServiceRouter;

// The IAM/STS fixtures this suite judges a caller by, and the account's own credential they
// are made with, are the ones `bcm_dashboards_identity_authorization.rs` already owns; the
// network every placement names is minted by the EC2 reading
// `efs_access_point_mounted_by_lambda.rs` owns. Shared rather than copied, so what this suite
// asserts about a document or an id is what those calls really persisted.
use crate::bcm_dashboards_identity_authorization::{assumed_role, query, Principal, ACCOUNT_KEY};
use crate::efs_access_point_mounted_by_lambda::{vpc_network, Network};
use crate::lambda_signing_name_routing::{ACCOUNT, REGION, ZIP_FILE};

/// Where `CreateFunction` is bound (`POST /2015-03-31/functions`), the collection the
/// configuration of one function hangs under.
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// The two actions a row's grant is written for, as the IAM Service Authorization Reference
/// publishes them for those operations.
const CREATE_ACTION: &str = "lambda:CreateFunction";
const UPDATE_ACTION: &str = "lambda:UpdateFunctionConfiguration";

/// The condition keys a call that names a VPC configuration publishes values for, as this
/// service's own keys are spelled (`lambda:<MemberName>`). Written out here rather than taken
/// from the crate, so the assertions are independent of the constants the implementation
/// carries.
const SECURITY_GROUP_IDS_KEY: &str = "lambda:SecurityGroupIds";
const SUBNET_IDS_KEY: &str = "lambda:SubnetIds";

/// The wire name and status of the refusal: the AWS common `AccessDeniedException` at HTTP 403,
/// which no operation of this service models a shape for.
const ACCESS_DENIED: &str = "AccessDeniedException";
const ACCESS_DENIED_STATUS: u16 = 403;

/// The wire name of the modelled 404 a read of a function this account does not hold answers.
const NOT_FOUND: &str = "ResourceNotFoundException";

/// The role every function below runs as, and the name of the one inline policy it carries.
const EXECUTION_ROLE: &str = "lambda-vpc-exec";
const EXECUTION_POLICY: &str = "vpc-access";

/// The name of the inline policy the CALLER's role carries. `iam:PutRolePolicy` REPLACES the
/// policy of that name, so one role is re-judged row by row.
const CALLER_POLICY: &str = "inline";

/// The service principal a function's execution role is assumed by.
const LAMBDA_PRINCIPAL: &str = "lambda.amazonaws.com";

/// The EC2 calls Lambda makes AS the function's own role to attach it to a VPC. Source: the
/// actions AWS's managed execution-role policy for VPC access
/// (`AWSLambdaVPCAccessExecutionRole`) grants.
const ENI_CALLS: [&str; 3] = [
    "ec2:CreateNetworkInterface",
    "ec2:DescribeNetworkInterfaces",
    "ec2:DeleteNetworkInterface",
];

/// The ARN this account holds the execution role under.
fn execution_role_arn() -> String {
    format!("arn:aws:iam::{ACCOUNT}:role/{EXECUTION_ROLE}")
}

/// The ARN of the function `name`, as the model's `FunctionArn` spells an unqualified one — the
/// resource a call addressed at that function is judged against.
fn function_arn(name: &str) -> String {
    format!("arn:aws:lambda:{REGION}:{ACCOUNT}:function:{name}")
}

/// One Lambda answer, reduced to what a client branches on.
struct Answer {
    status: u16,
    code: String,
    body: Value,
}

impl Answer {
    /// The `Message` an error body carries — this service spells the member with a capital, as
    /// every error structure it models does.
    fn message(&self) -> String {
        self.body
            .get("Message")
            .or_else(|| self.body.get("message"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }
}

/// One restJson1 call to the Lambda control plane, presented as signed with `access_key_id`:
/// the key id is what resolves the caller's identity, and the signature itself is the front
/// door's concern (request authentication is off on this router).
async fn lambda(
    router: &MultiServiceRouter,
    access_key_id: &str,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> Answer {
    let payload = body
        .map(|value| Bytes::from(serde_json::to_vec(&value).expect("the test body serializes")))
        .unwrap_or_default();
    let host = format!("lambda.{REGION}.amazonaws.com");
    let request = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{uri}"))
        .header("host", &host)
        .header("content-type", "application/json")
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential={access_key_id}/20260101/{REGION}/lambda/\
                 aws4_request, SignedHeaders=host, Signature=0000"
            ),
        )
        .body(payload)
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let headers = response.headers().clone();
    let bytes = response.into_body();
    let parsed: Value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    let code = headers
        .get("x-amzn-errortype")
        .and_then(|value| value.to_str().ok())
        .map(str::to_string)
        .or_else(|| {
            parsed
                .get("__type")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_default()
        // Either rendering may qualify the name with the model's namespace or trail it with a
        // URL; the error CODE is the last name in it.
        .rsplit('#')
        .next()
        .unwrap_or_default()
        .split(':')
        .next()
        .unwrap_or_default()
        .to_string();
    Answer {
        status,
        code,
        body: parsed,
    }
}

/// The emulator these rows drive: Lambda, the Amazon EC2 that owns VPCs, subnets and security
/// groups, and the IAM and STS that hold the caller's role and mint its session — all on ONE
/// engine, as `core/router/src/lib.rs` mounts them. The engine is handed back so a row can
/// bring a function's clock-owed moves forward instead of sleeping for them.
fn emulator() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // The decision under test is IAM's, not the front door's SigV4 check.
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_lambda_awsgirapiservice::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(service_com_amazonaws_ec2_amazonec2::EmulatedService::new(
        Arc::clone(&engine),
    ));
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
    (router, engine)
}

/// Create the execution role every function below runs as: it admits the Lambda service
/// principal, and it carries the network-interface grant an attachment takes — the calls
/// Lambda makes AS that role, which a role short of them would have the write refused for.
async fn given_execution_role(router: &MultiServiceRouter) {
    let trust = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": LAMBDA_PRINCIPAL },
            "Action": "sts:AssumeRole",
        }],
    })
    .to_string();
    query(
        router,
        "iam",
        "2010-05-08",
        "CreateRole",
        &[
            ("RoleName", EXECUTION_ROLE.to_string()),
            ("AssumeRolePolicyDocument", trust),
        ],
    )
    .await;
    let document = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Action": ENI_CALLS.to_vec(),
            "Resource": "*",
        }],
    })
    .to_string();
    query(
        router,
        "iam",
        "2010-05-08",
        "PutRolePolicy",
        &[
            ("RoleName", EXECUTION_ROLE.to_string()),
            ("PolicyName", EXECUTION_POLICY.to_string()),
            ("PolicyDocument", document),
        ],
    )
    .await;
}

/// Replace the caller role's inline policy with one allowing both write actions on every
/// resource under the `Condition` block `condition` (no block at all for `Value::Null`), so the
/// next call judged on that role sees exactly this document.
async fn given_caller_policy(router: &MultiServiceRouter, role: &str, condition: &Value) {
    let mut statement = json!({
        "Effect": "Allow",
        "Action": [CREATE_ACTION, UPDATE_ACTION],
        "Resource": "*",
    });
    if !condition.is_null() {
        statement["Condition"] = condition.clone();
    }
    let document = json!({ "Version": "2012-10-17", "Statement": [statement] }).to_string();
    query(
        router,
        "iam",
        "2010-05-08",
        "PutRolePolicy",
        &[
            ("RoleName", role.to_string()),
            ("PolicyName", CALLER_POLICY.to_string()),
            ("PolicyDocument", document),
        ],
    )
    .await;
}

/// The `VpcConfig` member a request carries: the subnets and the groups it names.
fn vpc_config(subnet_ids: &[String], security_group_ids: &[String]) -> Value {
    json!({ "SubnetIds": subnet_ids, "SecurityGroupIds": security_group_ids })
}

/// The `CreateFunction` body for `name`, carrying the placement `attachment` asks for and no
/// such member at all when it asks for none.
fn create_body(name: &str, attachment: Option<&Value>) -> Value {
    let mut body = json!({
        "FunctionName": name,
        "Role": execution_role_arn(),
        "Runtime": "python3.12",
        "Handler": "index.handler",
        "Code": { "ZipFile": ZIP_FILE },
    });
    if let Some(attachment) = attachment {
        body["VpcConfig"] = attachment.clone();
    }
    body
}

/// The sentence IAM refuses a call no readable identity-based document allows with: the
/// principal that signed, the action it performed, the resource it addressed, and IAM's
/// default-deny clause.
fn default_deny_message(principal: &str, action: &str, resource: &str) -> String {
    format!(
        "User: {principal} is not authorized to perform: {action} on resource: {resource} \
         because no identity-based policy allows the {action} action"
    )
}

/// `GetFunctionConfiguration` on `name`, read with the account's own credential — which holds
/// no IAM policies, so what it reports is what the store holds rather than what the row's grant
/// allows.
async fn stored_configuration(router: &MultiServiceRouter, name: &str) -> Answer {
    lambda(
        router,
        ACCOUNT_KEY,
        "GET",
        &format!("{FUNCTIONS_URI}/{name}/configuration"),
        None,
    )
    .await
}

/// The `VpcConfig` a configuration answer reports, or `Value::Null` when it reports none.
fn reported_placement(answer: &Answer) -> Value {
    answer
        .body
        .get("VpcConfig")
        .cloned()
        .unwrap_or(Value::Null)
}

/// Bring every stored function's clock-owed instants forward, so the next call sees the settled
/// record a caller that waited would see: "During this time, you can't modify the function"
/// (`CreateFunction`). This is what waiting would do, without waiting.
fn make_modifiable(engine: &Arc<engine::InMemoryEngine>) {
    let state = engine.state::<ComAmazonawsLambdaAwsgirapiserviceState>();
    let mut store = state.lock();
    let past = SystemTime::now() - Duration::from_secs(1);
    for function in store.functions.values_mut() {
        function.active_due = past;
        if function.last_update_due.is_some() {
            function.last_update_due = Some(past);
        }
    }
}

/// Assert that `answered` is IAM's default deny of `action` on the function `name` by `caller`,
/// in full: the status, the wire code and the sentence.
fn assert_default_deny(case: &str, answered: &Answer, caller: &str, action: &str, name: &str) {
    assert_eq!(
        answered.status, ACCESS_DENIED_STATUS,
        "case {case:?}: the grant does not cover this call, so it must be refused, got {} {}",
        answered.status, answered.body
    );
    assert_eq!(
        answered.code, ACCESS_DENIED,
        "case {case:?}: expected the error code {ACCESS_DENIED}, got {} in {}",
        answered.code, answered.body
    );
    let expected = default_deny_message(caller, action, &function_arn(name));
    assert_eq!(
        answered.message(),
        expected,
        "case {case:?}: expected the sentence {expected:?}, got {:?}",
        answered.message()
    );
}

/// Assert that `held` reports the placement `asked` named, member by member — the round trip a
/// served write has to leave behind.
fn assert_placement_held(case: &str, held: &Value, asked: Option<&Value>, text: &Value) {
    match asked {
        None => assert!(
            held.get("SecurityGroupIds").is_none_or(|ids| *ids == json!([]))
                && held.get("SubnetIds").is_none_or(|ids| *ids == json!([])),
            "case {case:?}: a call that asked for no attachment must leave none, got {held}"
        ),
        Some(asked) => {
            for member in ["SubnetIds", "SecurityGroupIds"] {
                let wanted = asked.get(member).cloned().unwrap_or(json!([]));
                let reported = held.get(member).cloned().unwrap_or(json!([]));
                assert_eq!(
                    reported, wanted,
                    "case {case:?}: expected {member} to read back as {wanted}, got {reported} \
                     in {text}"
                );
            }
        }
    }
}

/// One row: what the caller's grant is conditioned on, the placement the call asks for, and
/// whether that grant covers it.
struct Row {
    case: &'static str,
    condition: Value,
    attachment: Option<Value>,
    served: bool,
}

/// The table both tests are driven over: one row per (key, operator, placement) the rule
/// generalises over, written against the network `network` holds.
fn rows(network: &Network) -> Vec<Row> {
    let approved_group = network.group_ids[0].clone();
    let other_group = network.group_ids[1].clone();
    let subnets = network.subnet_ids.clone();
    let first_subnet = vec![subnets[0].clone()];
    let approved_groups = vec![approved_group.clone()];
    let other_groups = vec![other_group.clone()];
    let both_groups = vec![approved_group.clone(), other_group.clone()];
    let only_approved_group =
        json!({ "ForAllValues:StringEquals": { SECURITY_GROUP_IDS_KEY: [&approved_group] } });
    vec![
        Row {
            // The recorded allowed call: the placement the condition permits, exactly.
            case: "every group must be the approved one, and it is",
            condition: only_approved_group.clone(),
            attachment: Some(vpc_config(&subnets, &approved_groups)),
            served: true,
        },
        Row {
            // The recorded refusal: a placement naming a group the grant does not approve.
            case: "every group must be the approved one, and another one is named",
            condition: only_approved_group.clone(),
            attachment: Some(vpc_config(&subnets, &other_groups)),
            served: false,
        },
        Row {
            case: "every group must be the approved one, and it is named beside another",
            condition: only_approved_group.clone(),
            attachment: Some(vpc_config(&subnets, &both_groups)),
            served: false,
        },
        Row {
            // IAM's empty-set rule: `ForAllValues:` "returns true if there are no request
            // values", decidable only because the call MODELS the key either way.
            case: "every group must be the approved one, and the call asks for no attachment",
            condition: only_approved_group,
            attachment: None,
            served: true,
        },
        Row {
            case: "one group must be the approved one, which is named beside another",
            condition: json!({
                "ForAnyValue:StringEquals": { SECURITY_GROUP_IDS_KEY: [&approved_group] }
            }),
            attachment: Some(vpc_config(&subnets, &both_groups)),
            served: true,
        },
        Row {
            case: "one group must be the approved one, and only another is named",
            condition: json!({
                "ForAnyValue:StringEquals": { SECURITY_GROUP_IDS_KEY: [&approved_group] }
            }),
            attachment: Some(vpc_config(&subnets, &other_groups)),
            served: false,
        },
        Row {
            case: "an unqualified equality over the approved group, that one group named",
            condition: json!({ "StringEquals": { SECURITY_GROUP_IDS_KEY: &approved_group } }),
            attachment: Some(vpc_config(&first_subnet, &approved_groups)),
            served: true,
        },
        Row {
            case: "every subnet must be one of the approved ones, and both are",
            condition: json!({ "ForAllValues:StringEquals": { SUBNET_IDS_KEY: &subnets } }),
            attachment: Some(vpc_config(&subnets, &approved_groups)),
            served: true,
        },
        Row {
            case: "every subnet must be the first approved one, and a second is named",
            condition: json!({ "ForAllValues:StringEquals": { SUBNET_IDS_KEY: &first_subnet } }),
            attachment: Some(vpc_config(&subnets, &approved_groups)),
            served: false,
        },
        Row {
            // The control: with nothing conditioned, the same placement the rows above refuse
            // is served — so what refuses them is the condition and not the gate itself.
            case: "no condition at all, an unapproved group named",
            condition: Value::Null,
            attachment: Some(vpc_config(&subnets, &other_groups)),
            served: true,
        },
    ]
}

/// RULE, on the create: `CreateFunction` publishes the placement its own `VpcConfig` asks for
/// as this service's `lambda:SecurityGroupIds` and `lambda:SubnetIds` request condition keys, so
/// a grant conditioned on either SERVES the creates whose placement satisfies the condition —
/// each one readable afterwards with the placement it asked for — and refuses every other one
/// with IAM's default deny, before anything is created.
#[tokio::test]
async fn a_create_is_decided_by_the_placement_its_vpc_config_names() {
    let (router, _engine) = emulator();
    let network = vpc_network(&router, 64, 2, 2).await;
    given_execution_role(&router).await;
    let caller: Principal = assumed_role(&router, "vpc-scoped-creator", None).await;

    for (index, row) in rows(&network).iter().enumerate() {
        given_caller_policy(&router, "vpc-scoped-creator", &row.condition).await;
        let name = format!("created-{index:02}");
        let answered = lambda(
            &router,
            &caller.access_key_id,
            "POST",
            FUNCTIONS_URI,
            Some(create_body(&name, row.attachment.as_ref())),
        )
        .await;

        if !row.served {
            assert_default_deny(row.case, &answered, &caller.arn, CREATE_ACTION, &name);
            // The refusal is instead of the create, not beside it: nothing a later caller can
            // read was written.
            let held = stored_configuration(&router, &name).await;
            assert_eq!(
                (held.status, held.code.as_str()),
                (404, NOT_FOUND),
                "case {:?}: a refused create must store no function, got {} {}",
                row.case,
                held.status,
                held.body
            );
            continue;
        }

        assert_eq!(
            answered.status, 201,
            "case {:?}: the grant covers this create, so it must be served, got {} {}",
            row.case, answered.status, answered.body
        );
        assert_eq!(
            answered.body.get("FunctionArn").and_then(Value::as_str),
            Some(function_arn(&name).as_str()),
            "case {:?}: the create must answer the function's own ARN, got {}",
            row.case,
            answered.body
        );
        let held = stored_configuration(&router, &name).await;
        assert_eq!(
            held.status, 200,
            "case {:?}: the created function must be readable, got {} {}",
            row.case, held.status, held.body
        );
        assert_placement_held(
            row.case,
            &reported_placement(&held),
            row.attachment.as_ref(),
            &held.body,
        );
    }
}

/// RULE, on the other write path: `UpdateFunctionConfiguration` binds the same `VpcConfig` and
/// so publishes the same keys, and is decided the same way — the update whose placement
/// satisfies the condition is served and reads back, and the one that does not is refused with
/// IAM's default deny naming THAT operation's action, leaving the stored configuration as it
/// was.
#[tokio::test]
async fn an_update_is_decided_by_the_placement_its_vpc_config_names() {
    let (router, engine) = emulator();
    let network = vpc_network(&router, 65, 2, 2).await;
    given_execution_role(&router).await;
    let caller: Principal = assumed_role(&router, "vpc-scoped-updater", None).await;

    for (index, row) in rows(&network).iter().enumerate() {
        // The function is created by the account's own credential, which no document bounds,
        // so each row judges the UPDATE alone. It starts attached to nothing.
        let name = format!("updated-{index:02}");
        let created = lambda(
            &router,
            ACCOUNT_KEY,
            "POST",
            FUNCTIONS_URI,
            Some(create_body(&name, None)),
        )
        .await;
        assert_eq!(
            created.status, 201,
            "case {:?}: the account's own create must be served, got {} {}",
            row.case, created.status, created.body
        );
        // "During this time, you can't modify the function": the row starts from the settled
        // record a caller that waited would see.
        make_modifiable(&engine);
        given_caller_policy(&router, "vpc-scoped-updater", &row.condition).await;

        let patch = match row.attachment.as_ref() {
            // An update that asks for no attachment still names a setting, so the call is a
            // real configuration write that simply publishes no value for the keys.
            None => json!({ "Description": "no attachment asked for" }),
            Some(attachment) => json!({ "VpcConfig": attachment.clone() }),
        };
        let answered = lambda(
            &router,
            &caller.access_key_id,
            "PUT",
            &format!("{FUNCTIONS_URI}/{name}/configuration"),
            Some(patch),
        )
        .await;

        if !row.served {
            assert_default_deny(row.case, &answered, &caller.arn, UPDATE_ACTION, &name);
            let held = stored_configuration(&router, &name).await;
            assert_eq!(
                (held.status, reported_placement(&held)),
                (200, Value::Null),
                "case {:?}: a refused update must leave the stored placement as it was, got {} \
                 {}",
                row.case,
                held.status,
                held.body
            );
            continue;
        }

        assert_eq!(
            answered.status, 200,
            "case {:?}: the grant covers this update, so it must be served, got {} {}",
            row.case, answered.status, answered.body
        );
        make_modifiable(&engine);
        let held = stored_configuration(&router, &name).await;
        assert_eq!(
            held.status, 200,
            "case {:?}: the updated function must be readable, got {} {}",
            row.case, held.status, held.body
        );
        assert_placement_held(
            row.case,
            &reported_placement(&held),
            row.attachment.as_ref(),
            &held.body,
        );
    }
}
