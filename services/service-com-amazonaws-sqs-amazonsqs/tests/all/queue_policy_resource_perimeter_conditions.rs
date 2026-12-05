// SPDX-License-Identifier: CC0-1.0

//! What a queue policy conditioned on the OWNER of the queue it is attached to decides — end
//! to end, through the same gate every queue operation runs.
//!
//! The rule under test: **the gate answers the condition keys that name the account and the
//! organization owning the resource a call acts on (`aws:ResourceAccount`,
//! `aws:ResourceOrgID`) from that resource's own owner, in either operand position — the
//! value a clause names or the `${…}` policy variable it is written with** — so a statement
//! comparing a principal-side key with a resource-side one reaches a definite outcome instead
//! of the fail-closed "undecided" an unanswered key leaves, which withholds a grant and
//! refuses on evidence nothing established.
//!
//! What follows from it, and is what the rows check:
//!
//! * the data-perimeter shape — `Deny` unless the calling principal's organization is the
//!   organization of the resource being acted on — is INERT for a principal of the account
//!   that owns the queue, because both sides resolve to that account's organization, so such
//!   a principal's call goes through and its body is in the queue afterwards;
//! * the same document naming ANOTHER organization, or another owning account, DOES cover the
//!   call and refuses it with the explicit-deny sentence IAM words such a refusal in;
//! * a GRANT scoped to the owning account or organization grants, and one scoped to another
//!   account or organization grants nothing, so the key separates a perimeter that works from
//!   one that admits or denies blindly.
//!
//! The table spans what the rule generalises over: which key is compared, which side of the
//! comparison carries the policy variable, whether the value named is the resource's own or
//! another's, the operator family (string equality, a wildcard pattern, the existence
//! operator), its polarity, and the effect the conditioned statement states. The second test
//! drives one such document through every operation it names rather than only the send.
//!
//! The principals are made through IAM's and STS's own operations and the calls carry the
//! credential's access key id the way a client does; the harness is
//! [`super::queue_policy_authorization`]'s, shared rather than re-derived.

use serde_json::{json, Value};

use super::queue_policy_authorization::{
    denial, implicit_denial, policy, Emulator, OWNER_KEY, SESSION_NAME,
};
use super::support::{account, expected_arn, OTHER_ACCOUNT};

/// An organization id that is not the one the account belongs to: the shape AWS Organizations
/// publishes for the member (`Organization$Id`, pattern `^o-[a-z0-9]{10,32}$`), so a row about
/// another organization names a well-formed id of one.
const ANOTHER_ORGANIZATION: &str = "o-someotherorg";

/// The ARN STS reports for a session of the role called `role_name`, which is what a refusal
/// names the caller by.
fn session_arn(role_name: &str) -> String {
    format!(
        "arn:aws:sts::{}:assumed-role/{role_name}/{SESSION_NAME}",
        account()
    )
}

/// One row: the case, the statements the queue policy carries — built from the role the send
/// is made by, the id of the organization the account belongs to and the queue's ARN — and
/// whether that send is allowed.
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

/// The `Allow` every deny row carries beside its `Deny`, so the only thing that can refuse the
/// send is the conditioned `Deny` itself.
fn grant(role: &str, arn: &str) -> Value {
    json!({
        "Effect": "Allow",
        "Principal": {"AWS": role},
        "Action": "sqs:SendMessage",
        "Resource": arn,
    })
}

/// The `Deny` of every principal whose `condition` holds, on the send alone — the
/// data-perimeter shape, whose whole question is which principals the condition covers.
fn perimeter(arn: &str, condition: Value) -> Value {
    json!({
        "Effect": "Deny",
        "Principal": "*",
        "Action": "sqs:SendMessage",
        "Resource": arn,
        "Condition": condition,
    })
}

/// One `Allow` of the role's send, conditioned on `condition`.
fn conditional_grant(role: &str, arn: &str, condition: Value) -> Value {
    json!({
        "Effect": "Allow",
        "Principal": {"AWS": role},
        "Action": "sqs:SendMessage",
        "Resource": arn,
        "Condition": condition,
    })
}

/// The statements each row writes. `role` is the principal the send speaks for, `organization`
/// the id of the organization the account belongs to and `arn` the queue's ARN.
fn rows() -> Vec<Row> {
    vec![
        (
            // The organization perimeter as it is written: deny every principal whose
            // organization is not the organization of the resource being acted on. The caller
            // is a principal of the account that OWNS the queue, so both sides resolve to
            // that account's organization and the deny covers nothing.
            "a perimeter deny comparing the principal's organization with the resource's",
            |role, _organization, arn| {
                json!([
                    grant(role, arn),
                    perimeter(
                        arn,
                        json!({
                            "StringNotEquals": {
                                "aws:PrincipalOrgID": "${aws:ResourceOrgID}",
                            },
                        }),
                    ),
                ])
            },
            Outcome::Allowed,
        ),
        (
            // The same comparison written the other way round: the key compared is the
            // resource's and the variable the principal's, which must decide alike.
            "a perimeter deny comparing the resource's organization with the principal's",
            |role, _organization, arn| {
                json!([
                    grant(role, arn),
                    perimeter(
                        arn,
                        json!({
                            "StringNotEquals": {
                                "aws:ResourceOrgID": "${aws:PrincipalOrgID}",
                            },
                        }),
                    ),
                ])
            },
            Outcome::Allowed,
        ),
        (
            // The perimeter of ANOTHER organization: the caller is outside it, so the deny
            // covers the call.
            "a perimeter deny naming another organization as the principal's",
            |role, _organization, arn| {
                json!([
                    grant(role, arn),
                    perimeter(
                        arn,
                        json!({
                            "StringNotEquals": {"aws:PrincipalOrgID": ANOTHER_ORGANIZATION},
                        }),
                    ),
                ])
            },
            Outcome::ExplicitlyDenied,
        ),
        (
            // The resource-side key against another organization: the queue's owner is not in
            // that organization either, so this deny covers the call too.
            "a perimeter deny naming another organization as the resource's",
            |role, _organization, arn| {
                json!([
                    grant(role, arn),
                    perimeter(
                        arn,
                        json!({
                            "StringNotEquals": {"aws:ResourceOrgID": ANOTHER_ORGANIZATION},
                        }),
                    ),
                ])
            },
            Outcome::ExplicitlyDenied,
        ),
        (
            // The account perimeter: deny every call on a resource of an account other than
            // the caller's own. The queue is the caller's account's, so it covers nothing.
            "a perimeter deny comparing the resource's account with the principal's",
            |role, _organization, arn| {
                json!([
                    grant(role, arn),
                    perimeter(
                        arn,
                        json!({
                            "StringNotEquals": {
                                "aws:ResourceAccount": "${aws:PrincipalAccount}",
                            },
                        }),
                    ),
                ])
            },
            Outcome::Allowed,
        ),
        (
            "a perimeter deny naming another account as the resource's owner",
            |role, _organization, arn| {
                json!([
                    grant(role, arn),
                    perimeter(
                        arn,
                        json!({"StringNotEquals": {"aws:ResourceAccount": OTHER_ACCOUNT}}),
                    ),
                ])
            },
            Outcome::ExplicitlyDenied,
        ),
        (
            "a grant scoped to the organization that owns the queue",
            |role, organization, arn| {
                json!([conditional_grant(
                    role,
                    arn,
                    json!({"StringEquals": {"aws:ResourceOrgID": organization}}),
                )])
            },
            Outcome::Allowed,
        ),
        (
            "a grant scoped to another organization owning the queue",
            |role, _organization, arn| {
                json!([conditional_grant(
                    role,
                    arn,
                    json!({"StringEquals": {"aws:ResourceOrgID": ANOTHER_ORGANIZATION}}),
                )])
            },
            Outcome::NotAllowed,
        ),
        (
            "a grant scoped to the organization of the queue by pattern",
            |role, _organization, arn| {
                json!([conditional_grant(
                    role,
                    arn,
                    json!({"StringLike": {"aws:ResourceOrgID": "o-*"}}),
                )])
            },
            Outcome::Allowed,
        ),
        (
            "a grant scoped to the account that owns the queue",
            |role, _organization, arn| {
                json!([conditional_grant(
                    role,
                    arn,
                    json!({"StringEquals": {"aws:ResourceAccount": account()}}),
                )])
            },
            Outcome::Allowed,
        ),
        (
            "a grant comparing the owning account with the principal's own",
            |role, _organization, arn| {
                json!([conditional_grant(
                    role,
                    arn,
                    json!({
                        "StringEquals": {"aws:ResourceAccount": "${aws:PrincipalAccount}"},
                    }),
                )])
            },
            Outcome::Allowed,
        ),
        (
            "a grant scoped to another account owning the queue",
            |role, _organization, arn| {
                json!([conditional_grant(
                    role,
                    arn,
                    json!({"StringEquals": {"aws:ResourceAccount": OTHER_ACCOUNT}}),
                )])
            },
            Outcome::NotAllowed,
        ),
        (
            // The existence operator asks whether the request CARRIES the key, which a call on
            // a queue of an account that belongs to an organization does.
            "a grant that asks the resource organization key to be carried",
            |role, _organization, arn| {
                json!([conditional_grant(
                    role,
                    arn,
                    json!({"Null": {"aws:ResourceOrgID": "false"}}),
                )])
            },
            Outcome::Allowed,
        ),
        (
            // Every queue this emulator serves is owned by an account it knows, so the key
            // naming that account is never absent and a grant asking for its absence holds for
            // nothing.
            "a grant that asks the owning account key to be absent",
            |role, _organization, arn| {
                json!([conditional_grant(
                    role,
                    arn,
                    json!({"Null": {"aws:ResourceAccount": "true"}}),
                )])
            },
            Outcome::NotAllowed,
        ),
    ]
}

/// How many messages the queue at `url` holds, as `GetQueueAttributes` reports it.
async fn depth(emulator: &Emulator, case: &str, url: &str) -> String {
    emulator
        .attributes(case, url)
        .await
        .get("ApproximateNumberOfMessages")
        .cloned()
        .unwrap_or_default()
}

/// Every row of [`rows`], each on its own queue and its own role, driven through the send the
/// statement is about.
#[tokio::test]
async fn a_resource_owner_condition_decides_the_send() {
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
        assert_ne!(
            account(),
            OTHER_ACCOUNT,
            "case {case:?}: the row about another owning account needs an id that is not \
             this emulator's"
        );

        let name = format!("resource-perimeter-{index}");
        let url = emulator.queue(case, &name).await;
        let arn = expected_arn(&name);
        let role_name = format!("resource-perimeter-role-{index}");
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
            let held = depth(&emulator, case, &url).await;
            assert_eq!(
                held, "1",
                "case {case:?}: an allowed send must leave its message in the queue, got \
                 {held:?} messages"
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
        let held = depth(&emulator, case, &url).await;
        assert_eq!(
            held, "0",
            "case {case:?}: a refused send must enqueue nothing, got {held:?} messages"
        );
    }
}

/// The perimeter document is inert for the account's own principal whatever operation it
/// gates, not only the send: one document denying every principal outside the organization of
/// the resource, and every operation it names answered for a principal of that organization —
/// with the body the send delivered read back off the queue.
#[tokio::test]
async fn a_resource_organization_perimeter_admits_every_operation_of_the_owning_organization() {
    let case = "a perimeter deny over every action of this service";
    let emulator = Emulator::new();
    // The perimeter compares the calling principal's organization with the one owning the
    // queue, so the account has to belong to an organization for either side to resolve:
    // that membership is what this request establishes (see [`Emulator::organization_id`]),
    // and both keys then answer with it.
    let organization = emulator.organization_id(case).await;
    assert!(
        organization.starts_with("o-"),
        "case {case:?}: the account must belong to an organization for this perimeter to \
         compare one, got {organization:?}"
    );
    let name = "resource-perimeter-operations";
    let url = emulator.queue(case, name).await;
    let arn = expected_arn(name);
    let (role_arn, key) = emulator
        .assumed_role(case, "resource-perimeter-operations-role", &[])
        .await;
    let body = "a send admitted by the organization perimeter";
    emulator
        .set_policy(
            case,
            &url,
            &policy(json!([
                {
                    "Effect": "Allow",
                    "Principal": {"AWS": role_arn},
                    "Action": ["sqs:SendMessage", "sqs:GetQueueAttributes", "sqs:ListQueueTags"],
                    "Resource": arn,
                },
                {
                    "Effect": "Deny",
                    "Principal": "*",
                    // The whole-service wildcard, which is the pattern an SQS queue policy
                    // may name: the bare `*` of IAM's grammar is no published action name.
                    "Action": "sqs:*",
                    "Resource": arn,
                    "Condition": {
                        "StringNotEquals": {"aws:PrincipalOrgID": "${aws:ResourceOrgID}"},
                    },
                },
            ])),
        )
        .await;

    for (operation, request) in [
        (
            "SendMessage",
            json!({"QueueUrl": url, "MessageBody": body}),
        ),
        (
            "GetQueueAttributes",
            json!({"QueueUrl": url, "AttributeNames": ["QueueArn"]}),
        ),
        ("ListQueueTags", json!({"QueueUrl": url})),
    ] {
        let (status, answered) = emulator.sqs(&key, operation, &request).await;
        assert_eq!(
            status, 200,
            "case {case:?} on {operation}: the perimeter must not cover a principal of \
             organization {organization}, which owns the queue, got {status} with {answered}"
        );
    }

    let received = emulator
        .sqs_ok(case, OWNER_KEY, "ReceiveMessage", json!({"QueueUrl": url}))
        .await;
    let delivered = received["Messages"][0]["Body"].as_str();
    assert_eq!(
        delivered,
        Some(body),
        "case {case:?}: the admitted send's body must be in the queue, got {received}"
    );
}
