// SPDX-License-Identifier: CC0-1.0

//! Handing CloudFormation the ROLE IT IS TO ACT AS: the `iam:PassRole` the calling principal
//! needs for the role its REQUEST names, end to end over the awsQuery wire.
//!
//! RULE: "to pass a role (and its permissions) to an AWS service, a user must have permissions
//! to pass the role to the service" (IAM, *Granting a user permissions to pass a role to an AWS
//! service*) — the permission is `iam:PassRole` on the role's OWN ARN, so a request that names
//! the role CloudFormation is to carry the work out as is refused unless the documents in force
//! on the calling principal allow that action on that role: HTTP 403 with the code
//! CloudFormation publishes for an unauthorized call and IAM's own sentence, and nothing
//! created. A request that names NO role hands none over and is not gated by it at all —
//! "CloudFormation always uses this role for all future operations on the stack. Provided that
//! users have permission to operate on the stack, CloudFormation uses this role even if the
//! users don't have permission to pass it" (`CreateStackInput$RoleARN`).
//!
//! That is what makes a least-privilege delegation chain mean anything: a deploying principal
//! whose `iam:PassRole` names the ONE execution role it may delegate to cannot hand
//! CloudFormation any other role, however broad its `cloudformation:*` grant is.
//!
//! The rows differ along what the rule generalises over: what the caller's policy says about
//! `iam:PassRole` (nothing at all, a grant on the role the request names, a grant scoped to
//! ANOTHER role, a wildcard grant, a wildcard grant with an explicit deny over the role),
//! whether the request names a role at all, and WHICH member hands it over — the service role a
//! stack operation names (`RoleARN`, over two different operations) and the administration role
//! a stack set names (`AdministrationRoleARN`).
//!
//! The `iam:PassRole` a RESOURCE of a template earns is the other half of the same rule and is
//! `pass_role_authorization.rs`'s table.
//!
//! Nothing here sleeps for a span the emulator owes: a stack is polled for the CONDITION (a
//! status no operation is still in flight in) under the shared waiter's generous deadline.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{call, call_as, member, router_with_engine, xml_text};
use crate::stack_lifecycle::{iam, settled_stack, user_with_inline_policy, ACCOUNT_ID};

/// The action handing a role to a service asks for.
const PASS_ROLE: &str = "iam:PassRole";

/// The code CloudFormation answers an unauthorized call with, at HTTP 403.
const ACCESS_DENIED: &str = "AccessDenied";

/// The role every row hands CloudFormation: created in IAM, trusting the service, and granted
/// everything the deployments below need — what the rows decide is the CALLER's `iam:PassRole`,
/// not what the role itself may do.
const SERVICE_ROLE: &str = "cfn-handed-role";

/// A second role no request names, which the scoped-grant row's permission is about.
const OTHER_ROLE: &str = "cfn-handed-other";

/// The template every stack row deploys: one topic, since what the rows decide is the role the
/// request hands over rather than anything the template declares.
fn template(stack: &str) -> String {
    json!({
        "Resources": {
            "Signals": {
                "Type": "AWS::SNS::Topic",
                "Properties": {"TopicName": stack},
            },
        },
    })
    .to_string()
}

/// The ARN of the role `name`, as IAM mints it for this account.
fn role_arn(name: &str) -> String {
    format!("arn:aws:iam::{ACCOUNT_ID}:role/{name}")
}

/// The trust policy a role handed to CloudFormation carries.
fn trust_policy() -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Action": "sts:AssumeRole",
            "Principal": {"Service": ["cloudformation.amazonaws.com"]},
        }],
    })
    .to_string()
}

/// No statement about `iam:PassRole` at all.
fn no_statement() -> Value {
    json!([])
}

/// A grant of `iam:PassRole` on the role the requests name.
fn granted_on_the_handed_role() -> Value {
    json!([{"Effect": "Allow", "Action": PASS_ROLE, "Resource": role_arn(SERVICE_ROLE)}])
}

/// A grant of `iam:PassRole` on ANOTHER role, which says nothing about the one handed over.
fn granted_on_another_role() -> Value {
    json!([{"Effect": "Allow", "Action": PASS_ROLE, "Resource": role_arn(OTHER_ROLE)}])
}

/// A wildcard grant of every IAM action on every resource.
fn granted_on_everything() -> Value {
    json!([{"Effect": "Allow", "Action": "iam:*", "Resource": "*"}])
}

/// A wildcard grant with an explicit deny over the role the requests name: "an explicit deny in
/// any policy overrides any allows".
fn denied_over_the_handed_role() -> Value {
    json!([
        {"Effect": "Allow", "Action": "iam:*", "Resource": "*"},
        {"Effect": "Deny", "Action": PASS_ROLE, "Resource": role_arn(SERVICE_ROLE)},
    ])
}

/// The document a row's caller carries: its `iam:PassRole` statements beside the
/// CloudFormation grant every row needs, so a refusal below is about the role handed over and
/// about nothing else.
fn caller_document(pass_role: fn() -> Value) -> String {
    let mut statements = vec![
        json!({
            "Effect": "Allow",
            "Action": "cloudformation:*",
            "Resource": "*",
        }),
        // A stack that names NO role is carried out with the CALLER's credentials, so the
        // template's own topic create is decided against this same principal: granted here, so
        // a row that deploys cannot fail for a reason the rule is not about.
        json!({
            "Effect": "Allow",
            "Action": "sns:*",
            "Resource": "*",
        }),
    ];
    if let Value::Array(stated) = pass_role() {
        statements.extend(stated);
    }
    json!({"Version": "2012-10-17", "Statement": statements}).to_string()
}

/// Create the two roles the rows name, and grant the handed one what the deployments need.
async fn create_the_roles(router: &MultiServiceRouter) {
    for name in [SERVICE_ROLE, OTHER_ROLE] {
        let (code, body) = iam(
            router,
            "CreateRole",
            &[
                ("RoleName", name),
                ("AssumeRolePolicyDocument", &trust_policy()),
            ],
        )
        .await;
        assert_eq!(
            code, 200,
            "setup: CreateRole({name}) must answer, got {code} {body}"
        );
    }
    // A stack carried out as this role makes its calls with the role's permissions, so the
    // role holds what the templates below need; the rows are about the CALLER.
    let (code, body) = iam(
        router,
        "PutRolePolicy",
        &[
            ("RoleName", SERVICE_ROLE),
            ("PolicyName", "deploys-everything"),
            (
                "PolicyDocument",
                &json!({
                    "Version": "2012-10-17",
                    "Statement": [{"Effect": "Allow", "Action": "*", "Resource": "*"}],
                })
                .to_string(),
            ),
        ],
    )
    .await;
    assert_eq!(
        code, 200,
        "setup: PutRolePolicy({SERVICE_ROLE}) must answer, got {code} {body}"
    );
}

/// The refusal the gate words for a role this principal may not hand over.
fn expected_refusal(user: &str, reason: &str) -> String {
    format!(
        "User: arn:aws:iam::{ACCOUNT_ID}:user/{user} is not authorized to perform: {PASS_ROLE} \
         on resource: {} {reason}",
        role_arn(SERVICE_ROLE)
    )
}

/// What a row expects of its request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Expect {
    /// The documents in force let the caller hand the role over, so the request is served.
    Served,
    /// Nothing in them allows it, so the request falls to IAM's implicit deny.
    NoPolicyAllows,
    /// A statement of them explicitly denies it.
    Denied,
}

impl Expect {
    /// The clause the refusal closes with, for a row that is refused.
    fn reason(self) -> Option<String> {
        match self {
            Self::Served => None,
            Self::NoPolicyAllows => Some(format!(
                "because no identity-based policy allows the {PASS_ROLE} action"
            )),
            Self::Denied => Some("with an explicit deny in an identity-based policy".to_string()),
        }
    }
}

/// One row of the create table: what the caller holds, whether its request names the role, and
/// what the request answers.
struct Row {
    case: &'static str,
    user: &'static str,
    stack: &'static str,
    pass_role: fn() -> Value,
    /// Whether the request names the role CloudFormation is to act as.
    hands_the_role_over: bool,
    expected: Expect,
}

const ROWS: &[Row] = &[
    Row {
        case: "a caller holding no iam:PassRole, naming the role on the create",
        user: "cfn-handed-nogrant",
        stack: "cfnhanded-nogrant",
        pass_role: no_statement,
        hands_the_role_over: true,
        expected: Expect::NoPolicyAllows,
    },
    Row {
        case: "the same caller, naming no role at all",
        user: "cfn-handed-norole",
        stack: "cfnhanded-norole",
        pass_role: no_statement,
        hands_the_role_over: false,
        expected: Expect::Served,
    },
    Row {
        case: "a grant of iam:PassRole on the role the create names",
        user: "cfn-handed-granted",
        stack: "cfnhanded-granted",
        pass_role: granted_on_the_handed_role,
        hands_the_role_over: true,
        expected: Expect::Served,
    },
    Row {
        case: "a grant of iam:PassRole scoped to another role",
        user: "cfn-handed-otherrole",
        stack: "cfnhanded-otherrole",
        pass_role: granted_on_another_role,
        hands_the_role_over: true,
        expected: Expect::NoPolicyAllows,
    },
    Row {
        case: "a wildcard grant of every IAM action",
        user: "cfn-handed-wildcard",
        stack: "cfnhanded-wildcard",
        pass_role: granted_on_everything,
        hands_the_role_over: true,
        expected: Expect::Served,
    },
    Row {
        case: "a wildcard grant with an explicit deny over the role",
        user: "cfn-handed-denied",
        stack: "cfnhanded-denied",
        pass_role: denied_over_the_handed_role,
        hands_the_role_over: true,
        expected: Expect::Denied,
    },
];

/// RULE: a request that names the role CloudFormation is to act as is served only if the
/// documents in force on the calling principal allow `iam:PassRole` on THAT role; one they do
/// not is refused 403 `AccessDenied` in IAM's sentence and creates no stack, and a request that
/// names no role is not gated by it at all.
#[tokio::test]
async fn a_request_naming_the_role_cloudformation_acts_as_needs_pass_role_on_it() {
    let (router, _engine) = router_with_engine();
    create_the_roles(&router).await;
    for row in ROWS {
        let case = row.case;
        let access_key_id = user_with_inline_policy(
            &router,
            case,
            row.user,
            "deploys",
            &caller_document(row.pass_role),
        )
        .await;
        let mut members = vec![
            member("StackName", row.stack),
            member("TemplateBody", &template(row.stack)),
        ];
        if row.hands_the_role_over {
            members.push(member("RoleARN", &role_arn(SERVICE_ROLE)));
        }
        let (code, body) = call_as(&router, &access_key_id, "CreateStack", &members).await;

        let Some(reason) = row.expected.reason() else {
            assert_eq!(
                code, 200,
                "case {case:?}: the caller may hand the role over, so the create must be \
                 accepted, got {code} {body}"
            );
            // The create really went through: the stack settles, and the role it reports is
            // the one the request named (or none, for the row that named none).
            let settled = settled_stack(&router, case, row.stack).await;
            let status = xml_text(&settled, "StackStatus").unwrap_or_default();
            assert_eq!(
                status, "CREATE_COMPLETE",
                "case {case:?}: expected the stack to reach CREATE_COMPLETE, got {status:?} \
                 with {settled}"
            );
            let reported = xml_text(&settled, "RoleARN");
            let expected = row
                .hands_the_role_over
                .then(|| role_arn(SERVICE_ROLE));
            assert_eq!(
                reported, expected,
                "case {case:?}: expected the stack to report {expected:?} as its service role, \
                 got {reported:?}"
            );
            continue;
        };

        assert_eq!(
            code, 403,
            "case {case:?}: expected HTTP 403, got {code} {body}"
        );
        let reported = xml_text(&body, "Code").unwrap_or_default();
        assert_eq!(
            reported, ACCESS_DENIED,
            "case {case:?}: expected code {ACCESS_DENIED}, got {reported:?} with {body}"
        );
        let message = xml_text(&body, "Message").unwrap_or_default();
        assert_eq!(
            message,
            expected_refusal(row.user, &reason),
            "case {case:?}: the refusal must name the principal, the action and the role, got \
             {message:?}"
        );
        // A refused request writes nothing: no stack of that name came into being.
        let (code, body) = call(&router, "DescribeStacks", &[member("StackName", row.stack)]).await;
        assert_eq!(
            code, 400,
            "case {case:?}: a refused create must leave no stack behind, got {code} {body}"
        );
    }
}

/// Which member of a request hands the role over, and the operation that binds it.
struct Member {
    case: &'static str,
    operation: &'static str,
    member_name: &'static str,
    /// The members the operation needs beside the role, as a row supplies them.
    others: fn(&str) -> Vec<(String, String)>,
    /// The name the row addresses its own resource by, which `others` is built from.
    subject: &'static str,
}

/// RULE: every member the model has for the role CloudFormation is to act as is gated alike —
/// the service role a stack operation names and the administration role a stack set names — so
/// a caller holding no `iam:PassRole` is refused each of them in the same sentence, and the
/// same caller holding the grant is no longer refused by this gate.
#[tokio::test]
async fn every_member_that_hands_a_role_over_is_gated_by_the_same_rule() {
    let members: &[Member] = &[
        Member {
            case: "a stack create naming its service role",
            operation: "CreateStack",
            member_name: "RoleARN",
            others: |subject| {
                vec![
                    member("StackName", subject),
                    member("TemplateBody", &template(subject)),
                ]
            },
            subject: "cfnhandedmember-create",
        },
        Member {
            case: "a stack delete naming its service role",
            operation: "DeleteStack",
            member_name: "RoleARN",
            others: |subject| vec![member("StackName", subject)],
            subject: "cfnhandedmember-delete",
        },
        Member {
            case: "a stack set naming its administration role",
            operation: "CreateStackSet",
            member_name: "AdministrationRoleARN",
            others: |subject| {
                vec![
                    member("StackSetName", subject),
                    member("TemplateBody", &template(subject)),
                    member("ExecutionRoleName", SERVICE_ROLE),
                ]
            },
            subject: "cfnhandedmember-set",
        },
    ];

    for (index, gated) in members.iter().enumerate() {
        let (router, _engine) = router_with_engine();
        create_the_roles(&router).await;
        // The delete addresses a stack that exists, created by the account's own credential:
        // the gate is taken before anything is looked up, so a row must not be able to pass
        // on the resource being absent.
        if gated.operation == "DeleteStack" {
            let (code, body) = call(
                &router,
                "CreateStack",
                &[
                    member("StackName", gated.subject),
                    member("TemplateBody", &template(gated.subject)),
                ],
            )
            .await;
            assert_eq!(
                code, 200,
                "setup for {:?}: CreateStack must answer, got {code} {body}",
                gated.case
            );
            settled_stack(&router, gated.case, gated.subject).await;
        }

        for (granted, document) in [
            (false, no_statement as fn() -> Value),
            (true, granted_on_the_handed_role as fn() -> Value),
        ] {
            let case = format!(
                "{} {}",
                gated.case,
                match granted {
                    true => "under a grant on that role",
                    false => "under no iam:PassRole",
                }
            );
            let user = format!("cfn-handed-m{index}{}", u8::from(granted));
            let access_key_id =
                user_with_inline_policy(&router, &case, &user, "deploys", &caller_document(document))
                    .await;
            let mut request = (gated.others)(gated.subject);
            request.push(member(gated.member_name, &role_arn(SERVICE_ROLE)));
            let (code, body) = call_as(&router, &access_key_id, gated.operation, &request).await;
            let message = xml_text(&body, "Message").unwrap_or_default();
            let refused_the_pass = code == 403 && message.contains(PASS_ROLE);
            if granted {
                // What the operation then answers is its own business; what this row pins is
                // that the gate no longer withholds it.
                assert!(
                    !refused_the_pass,
                    "case {case:?}: the grant covers the role, so the gate must not refuse the \
                     request, got {code} {body}"
                );
                continue;
            }
            assert!(
                refused_the_pass,
                "case {case:?}: expected HTTP 403 naming {PASS_ROLE}, got {code} {body}"
            );
            assert_eq!(
                message,
                expected_refusal(
                    &user,
                    &format!("because no identity-based policy allows the {PASS_ROLE} action")
                ),
                "case {case:?}: the refusal must name the principal, the action and the role, \
                 got {body}"
            );
        }
    }
}
