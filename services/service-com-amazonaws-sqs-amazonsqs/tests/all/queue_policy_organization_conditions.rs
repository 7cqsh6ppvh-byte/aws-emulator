// SPDX-License-Identifier: CC0-1.0

//! What a queue policy conditioned on the ORGANIZATION the caller belongs to, and on whether
//! an AWS service made the call, decides — end to end, through the same gate every queue
//! operation runs.
//!
//! The rule under test: **the gate answers every condition key it publishes from the state
//! that owns it, so a statement conditioned on one of them reaches a definite outcome** —
//! never the fail-closed "undecided" an unmodelled key leaves, which withholds a grant the
//! policy states.
//!
//! * `aws:PrincipalOrgID` carries the id of the organization the calling account belongs to,
//!   which is AWS Organizations' own answer (`organizations:DescribeOrganization`), so a
//!   data-perimeter statement denying every principal outside that organization lets the
//!   account's own principals through and refuses the same call once the id it names is
//!   another organization's.
//! * `aws:PrincipalOrgPaths` carries the path through that organization's hierarchy to the
//!   account, which only an organization's management account can read — so for the member
//!   account this emulator presents the key carries no value, and a clause over it is decided
//!   from that absence.
//! * `aws:PrincipalIsAWSService` says whether the call was made directly by an AWS service
//!   principal, and `aws:ViaAWSService` whether one made it on the principal's behalf: a
//!   client's own request to this API is neither, so both keys carry `false`.
//! * `aws:RequestedRegion` carries the region the call addressed, and the keys describing a
//!   VPC endpoint carry no value, because nothing reaches this emulator through one.
//!
//! The table spans what the rule generalises over: the key, the operator family (string
//! equality, a wildcard pattern, the existence operator, a boolean), whether the operator is
//! negated or carries IAM's `IfExists` suffix, the effect the conditioned statement states,
//! and whether the value the clause names is the one the request carries.
//!
//! The principals are made through IAM's and STS's own operations and the calls carry the
//! credential's access key id the way a client does; the harness is
//! [`super::queue_policy_authorization`]'s, shared rather than re-derived.

use serde_json::{json, Value};

use super::queue_policy_authorization::{denial, implicit_denial, policy, Emulator, SESSION_NAME};
use super::support::{account, expected_arn, REGION};

/// An organization id that is not the one the account belongs to: the shape AWS Organizations
/// publishes for the member (`Organization$Id`, pattern `^o-[a-z0-9]{10,32}$`), so a row about
/// another organization names a well-formed id of one.
const ANOTHER_ORGANIZATION: &str = "o-notthisaccount";

/// The ARN STS reports for a session of the role called `role_name`, which is what a refusal
/// names the caller by.
fn session_arn(role_name: &str) -> String {
    format!(
        "arn:aws:sts::{}:assumed-role/{role_name}/{SESSION_NAME}",
        account()
    )
}

/// One row: the case, the statements the queue policy carries — built from the role the send
/// is made by and the id of the organization the account belongs to — and whether that send
/// is allowed.
type Row = (&'static str, fn(&str, &str, &str) -> Value, Outcome);

/// What the send a row makes must answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    /// The policy allows it.
    Allowed,
    /// An explicit `Deny` of the queue's policy covers it.
    ExplicitlyDenied,
    /// No statement allows it, so nothing in force grants the action.
    NotAllowed,
}

/// The statements each row writes. `role` is the principal the send speaks for, `organization`
/// the id of the organization the account belongs to and `arn` the queue's ARN.
fn rows() -> Vec<Row> {
    vec![
        (
            // The data perimeter: every principal outside the account's own organization is
            // denied, and a call an AWS service makes for one of its resources is let
            // through. The caller IS in that organization, so the deny does not cover it and
            // the grant stands.
            "a perimeter deny naming the account's own organization",
            |role, organization, arn| {
                json!([
                    {
                        "Sid": "AllowTheRole",
                        "Effect": "Allow",
                        "Principal": {"AWS": role},
                        "Action": "sqs:SendMessage",
                        "Resource": arn,
                    },
                    {
                        "Sid": "EnforceTheOrganizationPerimeter",
                        "Effect": "Deny",
                        "Principal": "*",
                        // The whole-SERVICE wildcard, which is the pattern an SQS queue
                        // policy may name: the bare `*` of IAM's grammar is no published
                        // action name, so the write refuses it.
                        "Action": "sqs:*",
                        "Resource": arn,
                        "Condition": {
                            "StringNotEqualsIfExists": {"aws:PrincipalOrgID": organization},
                            "BoolIfExists": {"aws:PrincipalIsAWSService": "false"},
                        },
                    },
                ])
            },
            Outcome::Allowed,
        ),
        (
            // The same document naming ANOTHER organization: the caller is outside it, so
            // the perimeter covers the call. The deny is scoped to the send, so the read
            // that checks nothing was enqueued is not itself covered by it.
            "a perimeter deny naming another organization",
            |role, _organization, arn| {
                json!([
                    {
                        "Effect": "Allow",
                        "Principal": {"AWS": role},
                        "Action": "sqs:SendMessage",
                        "Resource": arn,
                    },
                    {
                        "Effect": "Deny",
                        "Principal": "*",
                        "Action": "sqs:SendMessage",
                        "Resource": arn,
                        "Condition": {
                            "StringNotEqualsIfExists": {
                                "aws:PrincipalOrgID": ANOTHER_ORGANIZATION,
                            },
                            "BoolIfExists": {"aws:PrincipalIsAWSService": "false"},
                        },
                    },
                ])
            },
            Outcome::ExplicitlyDenied,
        ),
        (
            "a grant scoped to the account's own organization",
            |role, organization, arn| {
                json!([{
                    "Effect": "Allow",
                    "Principal": {"AWS": role},
                    "Action": "sqs:SendMessage",
                    "Resource": arn,
                    "Condition": {"StringEquals": {"aws:PrincipalOrgID": organization}},
                }])
            },
            Outcome::Allowed,
        ),
        (
            "a grant scoped to another organization",
            |role, _organization, arn| {
                json!([{
                    "Effect": "Allow",
                    "Principal": {"AWS": role},
                    "Action": "sqs:SendMessage",
                    "Resource": arn,
                    "Condition": {
                        "StringEquals": {"aws:PrincipalOrgID": ANOTHER_ORGANIZATION},
                    },
                }])
            },
            Outcome::NotAllowed,
        ),
        (
            "a grant scoped to every organization id by pattern",
            |role, _organization, arn| {
                json!([{
                    "Effect": "Allow",
                    "Principal": {"AWS": role},
                    "Action": "sqs:SendMessage",
                    "Resource": arn,
                    "Condition": {"StringLike": {"aws:PrincipalOrgID": "o-*"}},
                }])
            },
            Outcome::Allowed,
        ),
        (
            // The existence operator asks whether the request CARRIES the key, which a
            // principal of an account that belongs to an organization does.
            "a grant that asks the organization key to be carried",
            |role, _organization, arn| {
                json!([{
                    "Effect": "Allow",
                    "Principal": {"AWS": role},
                    "Action": "sqs:SendMessage",
                    "Resource": arn,
                    "Condition": {"Null": {"aws:PrincipalOrgID": "false"}},
                }])
            },
            Outcome::Allowed,
        ),
        (
            "a grant that asks the organization key to be absent",
            |role, _organization, arn| {
                json!([{
                    "Effect": "Allow",
                    "Principal": {"AWS": role},
                    "Action": "sqs:SendMessage",
                    "Resource": arn,
                    "Condition": {"Null": {"aws:PrincipalOrgID": "true"}},
                }])
            },
            Outcome::NotAllowed,
        ),
        (
            // The hierarchy above a member account is not that account's to read, so the
            // path key carries no value and a clause asking for one of its values holds for
            // nothing.
            "a grant over the organization paths of a member account",
            |role, organization, arn| {
                json!([{
                    "Effect": "Allow",
                    "Principal": {"AWS": role},
                    "Action": "sqs:SendMessage",
                    "Resource": arn,
                    "Condition": {
                        "ForAnyValue:StringLike": {
                            "aws:PrincipalOrgPaths": format!("{organization}/*"),
                        },
                    },
                }])
            },
            Outcome::NotAllowed,
        ),
        (
            "a grant to every principal that is not an AWS service",
            |role, _organization, arn| {
                json!([{
                    "Effect": "Allow",
                    "Principal": {"AWS": role},
                    "Action": "sqs:SendMessage",
                    "Resource": arn,
                    "Condition": {"Bool": {"aws:PrincipalIsAWSService": "false"}},
                }])
            },
            Outcome::Allowed,
        ),
        (
            "a grant to a call no AWS service made on the principal's behalf",
            |role, _organization, arn| {
                json!([{
                    "Effect": "Allow",
                    "Principal": {"AWS": role},
                    "Action": "sqs:SendMessage",
                    "Resource": arn,
                    "Condition": {"BoolIfExists": {"aws:ViaAWSService": "false"}},
                }])
            },
            Outcome::Allowed,
        ),
        (
            "a grant scoped to the region the call addressed",
            |role, _organization, arn| {
                json!([{
                    "Effect": "Allow",
                    "Principal": {"AWS": role},
                    "Action": "sqs:SendMessage",
                    "Resource": arn,
                    "Condition": {"StringEquals": {"aws:RequestedRegion": REGION}},
                }])
            },
            Outcome::Allowed,
        ),
        (
            "a grant scoped to another region",
            |role, _organization, arn| {
                json!([{
                    "Effect": "Allow",
                    "Principal": {"AWS": role},
                    "Action": "sqs:SendMessage",
                    "Resource": arn,
                    "Condition": {"StringEquals": {"aws:RequestedRegion": "eu-west-3"}},
                }])
            },
            Outcome::NotAllowed,
        ),
        (
            // Nothing reaches this emulator through a VPC endpoint, so the key naming one
            // carries no value and a grant asking for its absence holds.
            "a grant to a call that came through no VPC endpoint",
            |role, _organization, arn| {
                json!([{
                    "Effect": "Allow",
                    "Principal": {"AWS": role},
                    "Action": "sqs:SendMessage",
                    "Resource": arn,
                    "Condition": {"Null": {"aws:SourceVpce": "true"}},
                }])
            },
            Outcome::Allowed,
        ),
        (
            "a grant to AWS services alone, which a client's own request is not",
            |role, _organization, arn| {
                json!([{
                    "Effect": "Allow",
                    "Principal": {"AWS": role},
                    "Action": "sqs:SendMessage",
                    "Resource": arn,
                    "Condition": {"Bool": {"aws:PrincipalIsAWSService": "true"}},
                }])
            },
            Outcome::NotAllowed,
        ),
        (
            // The service-principal name is carried only where a service made the call, so
            // for a client's own request the key is absent and the negated comparison holds.
            "a grant written as a comparison no service principal name satisfies",
            |role, _organization, arn| {
                json!([{
                    "Effect": "Allow",
                    "Principal": {"AWS": role},
                    "Action": "sqs:SendMessage",
                    "Resource": arn,
                    "Condition": {
                        "StringNotEquals": {"aws:PrincipalServiceName": "sns.amazonaws.com"},
                    },
                }])
            },
            Outcome::Allowed,
        ),
        (
            "a deny of every principal that is not an AWS service",
            |role, _organization, arn| {
                json!([
                    {
                        "Effect": "Allow",
                        "Principal": {"AWS": role},
                        "Action": "sqs:SendMessage",
                        "Resource": arn,
                    },
                    {
                        "Effect": "Deny",
                        "Principal": "*",
                        "Action": "sqs:SendMessage",
                        "Resource": arn,
                        "Condition": {"Bool": {"aws:PrincipalIsAWSService": "false"}},
                    },
                ])
            },
            Outcome::ExplicitlyDenied,
        ),
    ]
}

/// Every row of [`rows`], each on its own queue and its own role, driven through the send the
/// statement is about.
#[tokio::test]
async fn an_organization_or_service_principal_condition_decides_the_send() {
    for (index, (case, statements, expected)) in rows().into_iter().enumerate() {
        let emulator = Emulator::new();
        let organization = emulator.organization_id(case).await;
        assert!(
            organization.starts_with("o-"),
            "case {case:?}: the account's organization id must be one Organizations \
             publishes, got {organization:?}"
        );
        assert_ne!(
            organization, ANOTHER_ORGANIZATION,
            "case {case:?}: the row about another organization needs an id the account is \
             not in"
        );

        let name = format!("org-condition-{index}");
        let url = emulator.queue(case, &name).await;
        let arn = expected_arn(&name);
        let role_name = format!("org-condition-role-{index}");
        let (role_arn, key) = emulator.assumed_role(case, &role_name, &[]).await;
        emulator
            .set_policy(
                case,
                &url,
                &policy(statements(&role_arn, &organization, &arn)),
            )
            .await;

        let reply = emulator
            .sqs(
                &key,
                "SendMessage",
                &json!({"QueueUrl": url, "MessageBody": format!("body of {case}")}),
            )
            .await;

        if expected == Outcome::Allowed {
            assert_eq!(
                reply.0, 200,
                "case {case:?}: the conditioned statement must authorize the send, got {} \
                 with {}",
                reply.0, reply.1
            );
            assert!(
                reply.1["MessageId"].is_string(),
                "case {case:?}: an allowed send must answer a MessageId, got {}",
                reply.1
            );
            continue;
        }

        let session = session_arn(&role_name);
        let message = denial(case, reply);
        let wanted = match expected {
            Outcome::ExplicitlyDenied => format!(
                "User: {session} is not authorized to perform: sqs:sendmessage on resource: \
                 {arn} with an explicit deny in a resource-based policy"
            ),
            _ => implicit_denial(&session, "sqs:sendmessage", &arn),
        };
        assert_eq!(
            message, wanted,
            "case {case:?}: expected {wanted:?}, got {message:?}"
        );
        let attributes = emulator.attributes(case, &url).await;
        assert_eq!(
            attributes
                .get("ApproximateNumberOfMessages")
                .map(String::as_str),
            Some("0"),
            "case {case:?}: a refused send must enqueue nothing, got {attributes:?}"
        );
    }
}
