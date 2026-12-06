// SPDX-License-Identifier: CC0-1.0

//! What the OPERATOR ROLE of a capacity provider has to be ALLOWED to do, beside being
//! assumable: the permissions in force on it, judged against this account's IAM records.
//!
//! RULE: `CreateCapacityProvider` manages the provider's compute UNDER the role its
//! `PermissionsConfig` names, so every call it makes for the provider is authorized against
//! that ROLE's permissions rather than against the caller's. The create therefore reads the
//! VPC configuration it was handed as that role before it writes anything, and is refused with
//! the modelled `InvalidParameterValueException` (HTTP 400) — persisting nothing — when IAM
//! answers that the role's own policy set does not allow those reads. A role whose policy set
//! allows them is served, and the identical create then persists the provider.
//!
//! The reads proved are the ones the configuration names: `ec2:DescribeSubnets` and
//! `ec2:DescribeSecurityGroups`, on the account's own resources of each kind
//! (`state::capacity_provider::operator_role_withholds_vpc_reads`, which puts the question to
//! the service that HOLDS the policies through the shared
//! `service_common::iam_role::role_withholds_action`). Being assumable is the other half of
//! the same refusal and is pinned by `capacity_provider_operator_role.rs`; the two share one
//! sentence, because a caller that may not use the role is not told which half failed.
//!
//! The rows differ along what the rule generalises over: WHERE the grant comes from (the grant
//! AWS publishes for this very role, attached by its ARN, and an inline policy of the
//! account's own), how widely the grant is written (every resource, or the EC2 resources of
//! this account), and how a policy set falls short (no policy at all, a policy about other
//! actions, a policy granting only one of the two reads, and an explicit deny beside an allow
//! of both).
//!
//! Every role is created and provisioned through IAM's OWN API on the same engine that serves
//! Lambda, so what the create reads is the policy set IAM persisted and not a copy.

use serde_json::{json, Value};
use service_com_amazonaws_lambda_awsgirapiservice::state::capacity_provider::OPERATOR_ROLE_INVALID_MESSAGE;
use smithy_server_runtime::MultiServiceRouter;

use crate::capacity_provider_operator_role::{given_role, router_with_iam, trust};
use crate::event_source_mapping_role_access::form_encode;

/// Where `CreateCapacityProvider` and `GetCapacityProvider` are bound.
const CAPACITY_PROVIDERS_URI: &str = "/2025-11-30/capacity-providers";

/// A credential scope naming this service, which is what routes a request to it.
const AUTHORIZATION: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/us-east-1/lambda/aws4_request, SignedHeaders=host, \
     Signature=0000000000000000000000000000000000000000000000000000000000000000";

/// The service principal the operator role has to let assume it.
const LAMBDA_PRINCIPAL: &str = "lambda.amazonaws.com";

/// The subnet and the security group every row's provider is created with, in the published
/// id forms.
const SUBNET: &str = "subnet-0123456789abcdef0";
const SECURITY_GROUP: &str = "sg-0123456789abcdef0";

/// The grant AWS publishes for the role a client hands Lambda as a managed-EC2 capacity
/// provider's operator role, at the ARN a client attaches it by.
const PUBLISHED_OPERATOR_GRANT: &str =
    "arn:aws:iam::aws:policy/AWSLambdaManagedEC2ResourceOperator";

/// One awsQuery call to IAM on the shared engine, as its status and XML body.
async fn iam(router: &MultiServiceRouter, action: &str, params: &[(&str, &str)]) -> (u16, String) {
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
        .body(bytes::Bytes::from(body))
        .expect("the test request must build");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).to_string())
}

/// `CreateCapacityProvider` naming `role_arn`: the status, the wire error code and the body.
async fn create_provider(
    router: &MultiServiceRouter,
    name: &str,
    role_arn: &str,
) -> (u16, String, Value) {
    let body = json!({
        "CapacityProviderName": name,
        "VpcConfig": { "SubnetIds": [SUBNET], "SecurityGroupIds": [SECURITY_GROUP] },
        "PermissionsConfig": { "CapacityProviderOperatorRoleArn": role_arn },
        "InstanceRequirements": { "Architectures": ["x86_64"] },
    });
    lambda(router, "POST", CAPACITY_PROVIDERS_URI, Some(&body)).await
}

/// One Lambda `restJson1` call, as its status, wire error code (`""` on a success) and body.
async fn lambda(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<&Value>,
) -> (u16, String, Value) {
    let payload = body
        .map(|value| {
            bytes::Bytes::from(serde_json::to_vec(value).expect("the request body serializes"))
        })
        .unwrap_or_default();
    let request = http::Request::builder()
        .method(method)
        .uri(format!("http://lambda.us-east-1.amazonaws.com{uri}"))
        .header("host", "lambda.us-east-1.amazonaws.com")
        .header("authorization", AUTHORIZATION)
        .header("content-type", "application/json")
        .body(payload)
        .expect("the test request must build");
    let response = router.dispatch(request).await;
    let (parts, answered) = response.into_parts();
    let parsed: Value = if answered.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&answered).unwrap_or(Value::Null)
    };
    let code = parsed
        .get("__type")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| {
            parts
                .headers
                .get("x-amzn-errortype")
                .and_then(|value| value.to_str().ok())
                .map(str::to_string)
        })
        .unwrap_or_default();
    (parts.status.as_u16(), code, parsed)
}

/// How a row provisions the permissions of the role the create names.
enum Permissions {
    /// Nothing at all: the role carries no permissions policy.
    None,
    /// The grant AWS publishes for this role, attached by its ARN.
    PublishedGrant,
    /// An inline policy of the account's own, with this document.
    Inline(Value),
}

/// One row: how the role is provisioned, and whether the create is served.
struct Row {
    case: &'static str,
    permissions: Permissions,
    /// `true` when the create must be served, `false` when it must be refused.
    served: bool,
}

/// An inline policy document with one statement.
fn statement(effect: &str, actions: Value, resource: &str) -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": [{ "Effect": effect, "Action": actions, "Resource": resource }],
    })
}

/// The table the rule is asserted over.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the grant AWS publishes for this very role",
            permissions: Permissions::PublishedGrant,
            served: true,
        },
        Row {
            case: "an inline policy granting both reads on every resource",
            permissions: Permissions::Inline(statement(
                "Allow",
                json!(["ec2:DescribeSubnets", "ec2:DescribeSecurityGroups"]),
                "*",
            )),
            served: true,
        },
        Row {
            case: "an inline policy granting the reads on this account's EC2 resources",
            permissions: Permissions::Inline(statement(
                "Allow",
                json!("ec2:Describe*"),
                "arn:aws:ec2:*:*:*",
            )),
            served: true,
        },
        Row {
            case: "a role carrying no permissions policy at all",
            permissions: Permissions::None,
            served: false,
        },
        Row {
            case: "an inline policy about other actions entirely",
            permissions: Permissions::Inline(statement(
                "Allow",
                json!(["logs:CreateLogStream", "logs:PutLogEvents"]),
                "*",
            )),
            served: false,
        },
        Row {
            case: "an inline policy granting only one of the two reads",
            permissions: Permissions::Inline(statement("Allow", json!("ec2:DescribeSubnets"), "*")),
            served: false,
        },
        Row {
            case: "an inline policy denying one read beside an allow of both",
            permissions: Permissions::Inline(json!({
                "Version": "2012-10-17",
                "Statement": [
                    {
                        "Effect": "Allow",
                        "Action": ["ec2:DescribeSubnets", "ec2:DescribeSecurityGroups"],
                        "Resource": "*",
                    },
                    {
                        "Effect": "Deny",
                        "Action": "ec2:DescribeSecurityGroups",
                        "Resource": "*",
                    },
                ],
            })),
            served: false,
        },
    ]
}

/// RULE: a create is served only where IAM answers that the operator role's own permissions
/// let this service read the VPC configuration the request handed it; a role whose policy set
/// does not is refused the modelled 400 and leaves no provider behind.
#[tokio::test]
async fn create_capacity_provider_proves_the_operator_roles_own_permissions() {
    for (index, row) in rows().into_iter().enumerate() {
        // One emulator per row, so what a row observes is its own role and its own store.
        let (router, _engine) = router_with_iam();
        let role_name = format!("capacity-operator-permissions-{index}");
        let role_arn = given_role(
            &router,
            row.case,
            &role_name,
            &trust("Allow", LAMBDA_PRINCIPAL),
        )
        .await;
        match &row.permissions {
            Permissions::None => {}
            Permissions::PublishedGrant => {
                let (status, body) = iam(
                    &router,
                    "AttachRolePolicy",
                    &[
                        ("RoleName", role_name.as_str()),
                        ("PolicyArn", PUBLISHED_OPERATOR_GRANT),
                    ],
                )
                .await;
                assert_eq!(
                    status, 200,
                    "case {:?}: attaching the published grant must succeed, got {status} {body}",
                    row.case
                );
            }
            Permissions::Inline(document) => {
                let (status, body) = iam(
                    &router,
                    "PutRolePolicy",
                    &[
                        ("RoleName", role_name.as_str()),
                        ("PolicyName", "operator"),
                        ("PolicyDocument", &document.to_string()),
                    ],
                )
                .await;
                assert_eq!(
                    status, 200,
                    "case {:?}: the inline policy must be stored, got {status} {body}",
                    row.case
                );
            }
        }

        let name = format!("permissions-probe-{index}");
        let (status, code, answered) = create_provider(&router, &name, &role_arn).await;
        if row.served {
            assert_eq!(
                (status, code.as_str()),
                (202, ""),
                "case {:?}: expected HTTP 202 from the create, got {status} {code:?}: \
                 {answered}",
                row.case
            );
            // The provider the create answered is the record it persisted: it reads back
            // through `GetCapacityProvider` with the role the request named.
            let (status, code, read) = lambda(
                &router,
                "GET",
                &format!("{CAPACITY_PROVIDERS_URI}/{name}"),
                None,
            )
            .await;
            assert_eq!(
                (status, code.as_str()),
                (200, ""),
                "case {:?}: a served create must read back, got {status} {code:?}: {read}",
                row.case
            );
            assert_eq!(
                read["CapacityProvider"]["PermissionsConfig"]["CapacityProviderOperatorRoleArn"]
                    .as_str(),
                Some(role_arn.as_str()),
                "case {:?}: the stored provider is managed with the role the request named, \
                 got {read}",
                row.case
            );
        } else {
            assert_eq!(
                (status, code.as_str()),
                (400, "InvalidParameterValueException"),
                "case {:?}: expected the modelled 400 from the create, got {status} {code:?}: \
                 {answered}",
                row.case
            );
            assert_eq!(
                answered["message"].as_str(),
                Some(OPERATOR_ROLE_INVALID_MESSAGE),
                "case {:?}: the refusal carries this surface's own sentence, got {answered}",
                row.case
            );
            assert!(
                !answered.to_string().contains(&role_arn),
                "case {:?}: the refusal must name no role, got {answered}",
                row.case
            );
            let (status, code, read) = lambda(
                &router,
                "GET",
                &format!("{CAPACITY_PROVIDERS_URI}/{name}"),
                None,
            )
            .await;
            assert_eq!(
                (status, code.as_str()),
                (404, "ResourceNotFoundException"),
                "case {:?}: a refused create must persist nothing, got {status} {code:?}: \
                 {read}",
                row.case
            );
        }
    }
}

/// How long this suite waits for a transition the CLOCK owes: the wait is for the CONDITION
/// and the deadline is generous, because a loaded host may take far longer than an idle one.
const CLOCK_BUDGET: std::time::Duration = std::time::Duration::from_secs(60);

/// How often the waits below look again.
const LOOK_AGAIN: std::time::Duration = std::time::Duration::from_millis(25);

/// RULE, the other way round: the SAME create that a role without the grant is refused is
/// served once the grant AWS publishes for the role is attached to it — so what decides the
/// create is the policy set in force on the role and nothing of the request. The provider that
/// create persisted then lives its whole lifecycle: the clock makes it `Active`, a delete puts
/// it on its way out, and the clock makes the removal due, after which no read reports it.
#[tokio::test]
async fn attaching_the_published_grant_serves_the_create_that_was_refused() {
    let (router, _engine) = router_with_iam();
    let role_name = "capacity-operator-grant-added";
    let role_arn = given_role(
        &router,
        "a role provisioned with its grant only later",
        role_name,
        &trust("Allow", LAMBDA_PRINCIPAL),
    )
    .await;

    let (status, code, refused) = create_provider(&router, "grant-added-probe", &role_arn).await;
    assert_eq!(
        (status, code.as_str()),
        (400, "InvalidParameterValueException"),
        "before the grant: expected the modelled 400, got {status} {code:?}: {refused}"
    );

    let (status, body) = iam(
        &router,
        "AttachRolePolicy",
        &[
            ("RoleName", role_name),
            ("PolicyArn", PUBLISHED_OPERATOR_GRANT),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "attaching the published grant must succeed, got {status} {body}"
    );

    let (status, code, served) = create_provider(&router, "grant-added-probe", &role_arn).await;
    assert_eq!(
        (status, code.as_str()),
        (202, ""),
        "after the grant: expected HTTP 202 from the identical create, got {status} {code:?}: \
         {served}"
    );
    assert!(
        served["CapacityProvider"]["CapacityProviderArn"].is_string(),
        "after the grant: the create answers the provider it persisted, got {served}"
    );

    // The provider stands its compute up on the clock, so the state the create answered
    // (`Pending`) gives way to `Active` without anything being asked for.
    let read = poll_until(&router, "grant-added-probe", |status, provider| {
        status == 200 && provider["CapacityProvider"]["State"].as_str() == Some("Active")
    })
    .await;
    assert_eq!(
        read["CapacityProvider"]["State"].as_str(),
        Some("Active"),
        "the provider the create persisted must reach Active, got {read}"
    );

    // And a delete of it takes effect on the same clock: the provider is on its way out at
    // once, and once the removal is due no read reports it at all.
    let (status, code, deleting) = lambda(
        &router,
        "DELETE",
        &format!("{CAPACITY_PROVIDERS_URI}/grant-added-probe"),
        None,
    )
    .await;
    assert_eq!(
        (status, code.as_str()),
        (202, ""),
        "expected HTTP 202 from the delete, got {status} {code:?}: {deleting}"
    );
    let gone = poll_until(&router, "grant-added-probe", |status, _| status == 404).await;
    assert!(
        gone["Message"].is_string() || gone["message"].is_string(),
        "a provider whose removal the clock made due is reported by nothing, got {gone}"
    );
}

/// Look again at `GetCapacityProvider` for `name` until `held` holds of its answer, or a
/// generous deadline passes — which is how a transition the CLOCK owes is waited for.
async fn poll_until(
    router: &MultiServiceRouter,
    name: &str,
    held: impl Fn(u16, &Value) -> bool,
) -> Value {
    let deadline = std::time::Instant::now() + CLOCK_BUDGET;
    loop {
        let (status, _code, read) = lambda(
            router,
            "GET",
            &format!("{CAPACITY_PROVIDERS_URI}/{name}"),
            None,
        )
        .await;
        if held(status, &read) {
            return read;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the provider {name:?} never reached the state this wait is for within \
             {CLOCK_BUDGET:?}, got {status} {read}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}
