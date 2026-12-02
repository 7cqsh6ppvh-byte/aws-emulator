// SPDX-License-Identifier: CC0-1.0

//! Which RESOURCE a call of this service is authorized against when it addresses no existing
//! queue, and what the TAGS it writes contribute to that decision — end to end, over the
//! same gate every operation uses.
//!
//! The rules under test:
//!
//! 1. **A call that acts on the account's queue namespace rather than on a queue is
//!    authorized against the account-level resource `arn:aws:sqs:<region>:<account>:`, from
//!    the caller's identity-based policies alone.** The listing of the account's queues names
//!    no queue, so a grant naming a particular queue does not cover it, and no queue's own
//!    `Policy` can authorize it either — a resource-based document is attached to a queue,
//!    and this call is about none. A caller holding no such grant is refused `AccessDenied`
//!    at HTTP 403, naming the action no identity-based policy allows, and nothing of the
//!    account's queues is reported back.
//! 2. **A call that CREATES a queue is authorized against the ARN the queue would carry,
//!    from the caller's identity-based policies alone** — the queue does not exist yet, so
//!    there is no document of its own to read — **and the tags the request writes are
//!    published to that decision as `aws:TagKeys` and `aws:RequestTag/<key>`**, so a
//!    statement conditioned on them (IAM's set qualifiers `ForAllValues:`/`ForAnyValue:`
//!    included) is decided from the request's own tag member. A refused create stores
//!    nothing: the name it asked for is still unused afterwards.
//! 3. The same tag context decides every other call that WRITES tags — the tagging and the
//!    untagging of an existing queue — because the keys a statement is conditioned on are the
//!    ones the request carries, whichever operation carries them.
//!
//! The tables span what the rules generalise over: the resource pattern a grant names (the
//! account-level resource itself, the regional wildcard, the whole-ARN wildcard, one queue's
//! ARN, a name prefix, another region's namespace), where the grant comes from (an identity
//! policy or the queue's own `Policy`), the kind of credential (a user's long-term key and an
//! assumed-role session), the condition operator (`StringEquals`, `StringLike`, `Null`, each
//! unqualified or under either set qualifier), and the tag set the request carries (none, a
//! subset of what the policy admits, exactly it, and one key outside it).
//!
//! Nothing is planted in another service's store: the principals are made through IAM's own
//! operations and the session through STS's `AssumeRole`, with the harness
//! [`super::queue_policy_authorization`] shares.

use serde_json::{json, Value};
use service_com_amazonaws_sqs_amazonsqs::state::QUEUE_DOES_NOT_EXIST_MESSAGE;

use super::queue_policy_authorization::{
    denial, implicit_denial, policy, Emulator, OWNER_KEY, SESSION_NAME,
};
use super::support::{account, error_code, expected_arn};

/// The account-level resource of this service in the region the requests address:
/// `arn:aws:sqs:<region>:<account>:`, which is the queue ARN form with no queue named in it
/// — the resource `sqs:ListQueues` is taken on, since the call names no queue.
fn namespace() -> String {
    expected_arn("")
}

/// The ARN STS reports for a session of the role called `role_name`, which is what a refusal
/// of that session's call names the caller by.
fn session_arn(role_name: &str) -> String {
    format!(
        "arn:aws:sts::{}:assumed-role/{role_name}/{SESSION_NAME}",
        account()
    )
}

/// The message a `GetQueueUrl` for a name the account holds no queue under answers with,
/// read from either spelling of the member the wire renders it in.
fn message_of(body: &Value) -> String {
    body.get("message")
        .or_else(|| body.get("Message"))
        .and_then(Value::as_str)
        .unwrap_or("<no message>")
        .to_string()
}

/// One row of the listing table: the case, the caller's inline identity policy (built from
/// the account-level resource and the queue's own ARN), and whether the listing is served.
type ListingRow = (&'static str, fn(&str, &str) -> Option<Value>, bool);

/// The resource patterns a grant may name, and whether each covers the account-level
/// resource the listing is taken on.
const LISTING_ROWS: &[ListingRow] = &[
    ("no identity policy at all", |_namespace, _queue| None, false),
    (
        "a grant scoped to one queue's own ARN",
        |_namespace, queue| {
            Some(policy(json!([{
                "Effect": "Allow",
                "Action": "sqs:ListQueues",
                "Resource": queue,
            }])))
        },
        false,
    ),
    (
        "a grant scoped to a name prefix of the account's queues",
        |namespace, _queue| {
            Some(policy(json!([{
                "Effect": "Allow",
                "Action": "sqs:ListQueues",
                "Resource": format!("{namespace}listing-*"),
            }])))
        },
        false,
    ),
    (
        "a grant on another region's namespace",
        |_namespace, _queue| {
            Some(policy(json!([{
                "Effect": "Allow",
                "Action": "sqs:ListQueues",
                "Resource": format!("arn:aws:sqs:eu-west-1:{}:*", account()),
            }])))
        },
        false,
    ),
    (
        "a grant on a different action over the namespace",
        |namespace, _queue| {
            Some(policy(json!([{
                "Effect": "Allow",
                "Action": "sqs:GetQueueUrl",
                "Resource": format!("{namespace}*"),
            }])))
        },
        false,
    ),
    (
        "a grant on the account-level resource itself",
        |namespace, _queue| {
            Some(policy(json!([{
                "Effect": "Allow",
                "Action": "sqs:ListQueues",
                "Resource": namespace,
            }])))
        },
        true,
    ),
    (
        "a grant on the regional wildcard",
        |namespace, _queue| {
            Some(policy(json!([{
                "Effect": "Allow",
                "Action": "sqs:ListQueues",
                "Resource": format!("{namespace}*"),
            }])))
        },
        true,
    ),
    (
        "a grant on every resource there is",
        |_namespace, _queue| {
            Some(policy(json!([{
                "Effect": "Allow",
                "Action": "sqs:ListQueues",
                "Resource": "*",
            }])))
        },
        true,
    ),
    (
        "a grant on every action of this service over the namespace",
        |namespace, _queue| {
            Some(policy(json!([{
                "Effect": "Allow",
                "Action": "sqs:*",
                "Resource": format!("{namespace}*"),
            }])))
        },
        true,
    ),
];

/// RULE 1: the listing is served only to a caller whose identity-based policies allow
/// `sqs:ListQueues` on the account-level resource, and refused `AccessDenied` 403 — naming
/// that resource and reporting no queue — otherwise.
#[tokio::test]
async fn a_listing_is_authorized_against_the_account_level_resource() {
    for (index, (case, identity_policy, allowed)) in LISTING_ROWS.iter().enumerate() {
        let emulator = Emulator::new();
        let name = format!("listing-{index}");
        let url = emulator.queue(case, &name).await;
        let queue_arn = expected_arn(&name);
        let namespace = namespace();
        let document = identity_policy(&namespace, &queue_arn);
        let (user_arn, key) = emulator
            .user(case, &format!("listing-caller-{index}"), document.as_ref(), &[])
            .await;

        let reply = emulator
            .sqs(&key, "ListQueues", &json!({"QueueNamePrefix": name}))
            .await;
        if *allowed {
            assert_eq!(
                reply.0, 200,
                "case {case:?}: the grant must authorize the listing, got {} with {}",
                reply.0, reply.1
            );
            assert_eq!(
                reply.1["QueueUrls"],
                json!([url]),
                "case {case:?}: expected the listing to report [{url:?}], got {}",
                reply.1
            );
            continue;
        }
        let message = denial(case, reply);
        assert_eq!(
            message,
            implicit_denial(&user_arn, "sqs:listqueues", &namespace),
            "case {case:?}: the refusal must name the account-level resource and the action"
        );
    }
}

/// RULE 1, from the other side: a grant in the QUEUE's own policy cannot authorize the
/// listing, because the call is about no queue — while the same document's grant of a
/// queue-scoped action IS honoured, so the policy is in force and only the listing is
/// withheld.
#[tokio::test]
async fn a_queue_policy_does_not_authorize_the_listing_it_names() {
    let emulator = Emulator::new();
    let case = "a queue policy granting the session the listing and a send";
    let name = "queue-policy-listing";
    let url = emulator.queue(case, name).await;
    let queue_arn = expected_arn(name);
    let role_name = "queue-policy-listing-role";
    let (role_arn, key) = emulator.assumed_role(case, role_name, &[]).await;
    emulator
        .set_policy(
            case,
            &url,
            &policy(json!([{
                "Effect": "Allow",
                "Principal": {"AWS": role_arn},
                "Action": ["sqs:SendMessage", "sqs:ListQueues"],
                "Resource": queue_arn,
            }])),
        )
        .await;

    // The positive control: the same document's queue-scoped grant is honoured, so what the
    // listing is refused for is the resource it is taken on and not the document.
    let sent = emulator
        .sqs_ok(
            case,
            &key,
            "SendMessage",
            json!({"QueueUrl": url, "MessageBody": "from the granted session"}),
        )
        .await;
    assert!(
        sent["MessageId"].is_string(),
        "case {case:?}: the queue policy's send grant must be honoured, got {sent}"
    );

    let reply = emulator
        .sqs(&key, "ListQueues", &json!({"QueueNamePrefix": name}))
        .await;
    let message = denial(case, reply);
    assert_eq!(
        message,
        implicit_denial(&session_arn(role_name), "sqs:listqueues", &namespace()),
        "case {case:?}: a resource-based grant must not authorize the listing"
    );
}

/// One row of the create table: the case, the `Condition` the grant carries, the tags the
/// create asks to attach, and whether the queue is created.
struct CreateRow {
    case: &'static str,
    condition: fn() -> Value,
    tags: &'static [(&'static str, &'static str)],
    allowed: bool,
}

/// The tag keys the conditioned grants below admit, which is the set a request's own keys are
/// compared against.
const ADMITTED_KEYS: [&str; 2] = ["project", "costcentre"];

/// RULE 2: a create is served only where the caller's identity-based policies allow
/// `sqs:CreateQueue` on the ARN the queue would carry — the condition over the tags the
/// request writes included — and a refused create leaves the name unused.
#[tokio::test]
async fn a_create_is_decided_on_the_tags_it_writes() {
    let rows: &[CreateRow] = &[
        CreateRow {
            case: "every key the policy admits, and no other",
            condition: || json!({"ForAllValues:StringEquals": {"aws:TagKeys": ADMITTED_KEYS}}),
            tags: &[("project", "atlas"), ("costcentre", "cc-1")],
            allowed: true,
        },
        CreateRow {
            case: "a subset of the keys the policy admits",
            condition: || json!({"ForAllValues:StringEquals": {"aws:TagKeys": ADMITTED_KEYS}}),
            tags: &[("project", "atlas")],
            allowed: true,
        },
        CreateRow {
            case: "no tag at all, which is the empty set every value of it is drawn from",
            condition: || json!({"ForAllValues:StringEquals": {"aws:TagKeys": ADMITTED_KEYS}}),
            tags: &[],
            allowed: true,
        },
        CreateRow {
            case: "one key outside the set the policy admits",
            condition: || json!({"ForAllValues:StringEquals": {"aws:TagKeys": ADMITTED_KEYS}}),
            tags: &[("project", "atlas"), ("owner", "ops")],
            allowed: false,
        },
        CreateRow {
            case: "only keys outside the set the policy admits",
            condition: || json!({"ForAllValues:StringEquals": {"aws:TagKeys": ADMITTED_KEYS}}),
            tags: &[("owner", "ops")],
            allowed: false,
        },
        CreateRow {
            case: "wildcards covering both keys the request writes",
            condition: || json!({"ForAllValues:StringLike": {"aws:TagKeys": ["proj*", "cost*"]}}),
            tags: &[("project", "atlas"), ("costcentre", "cc-1")],
            allowed: true,
        },
        CreateRow {
            case: "one of the keys the request writes satisfies ForAnyValue",
            condition: || json!({"ForAnyValue:StringEquals": {"aws:TagKeys": ["costcentre"]}}),
            tags: &[("project", "atlas"), ("costcentre", "cc-1")],
            allowed: true,
        },
        CreateRow {
            case: "none of the keys the request writes satisfies ForAnyValue",
            condition: || json!({"ForAnyValue:StringEquals": {"aws:TagKeys": ["costcentre"]}}),
            tags: &[("project", "atlas")],
            allowed: false,
        },
        CreateRow {
            case: "ForAnyValue over a request that writes no tag at all",
            condition: || json!({"ForAnyValue:StringEquals": {"aws:TagKeys": ["costcentre"]}}),
            tags: &[],
            allowed: false,
        },
        CreateRow {
            case: "the value written under one tag key, as the policy requires it",
            condition: || json!({"StringEquals": {"aws:RequestTag/costcentre": "cc-1"}}),
            tags: &[("costcentre", "cc-1")],
            allowed: true,
        },
        CreateRow {
            case: "another value written under that same tag key",
            condition: || json!({"StringEquals": {"aws:RequestTag/costcentre": "cc-1"}}),
            tags: &[("costcentre", "cc-2")],
            allowed: false,
        },
        CreateRow {
            case: "a grant admitting only an untagged create, with none written",
            condition: || json!({"Null": {"aws:TagKeys": "true"}}),
            tags: &[],
            allowed: true,
        },
        CreateRow {
            case: "a grant admitting only an untagged create, with one tag written",
            condition: || json!({"Null": {"aws:TagKeys": "true"}}),
            tags: &[("project", "atlas")],
            allowed: false,
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let emulator = Emulator::new();
        let name = format!("tagged-create-{index}");
        let queue_arn = expected_arn(&name);
        let document = policy(json!([{
            "Effect": "Allow",
            // Both permissions a tagged create needs, so what the rows differ over is the
            // condition and the tag set rather than which action is granted.
            "Action": ["sqs:CreateQueue", "sqs:TagQueue"],
            "Resource": format!("{}tagged-create-*", namespace()),
            "Condition": (row.condition)(),
        }]));
        let (user_arn, key) = emulator
            .user(
                case,
                &format!("tagged-create-caller-{index}"),
                Some(&document),
                &[],
            )
            .await;
        let tags: Value = row
            .tags
            .iter()
            .map(|(tag, value)| ((*tag).to_string(), json!(value)))
            .collect();
        let request = json!({"QueueName": name, "tags": tags.clone()});

        let reply = emulator.sqs(&key, "CreateQueue", &request).await;
        if row.allowed {
            assert_eq!(
                reply.0, 200,
                "case {case:?}: the conditioned grant must authorize the create, got {} with {}",
                reply.0, reply.1
            );
            // The create is read back through an implemented reader, with the owner's own
            // credential: the queue is really there, under the name and with the tags the
            // request asked for.
            let resolved = emulator
                .sqs_ok(case, OWNER_KEY, "GetQueueUrl", json!({"QueueName": name}))
                .await;
            assert_eq!(
                resolved["QueueUrl"], reply.1["QueueUrl"],
                "case {case:?}: the created queue must resolve to the url the create answered, \
                 got {resolved}"
            );
            let listed = emulator
                .sqs_ok(
                    case,
                    OWNER_KEY,
                    "ListQueueTags",
                    json!({"QueueUrl": reply.1["QueueUrl"]}),
                )
                .await;
            let expected = if row.tags.is_empty() {
                Value::Null
            } else {
                tags
            };
            assert_eq!(
                listed["Tags"], expected,
                "case {case:?}: expected the created queue to carry {expected}, got {listed}"
            );
            continue;
        }
        let message = denial(case, reply);
        assert_eq!(
            message,
            implicit_denial(&user_arn, "sqs:createqueue", &queue_arn),
            "case {case:?}: the refusal must name the ARN the queue would have carried"
        );
        // A refused create stores nothing, so the name is still unused: the owner's own
        // credential — which every policy here leaves in full control — resolves no queue.
        let (status, body) = emulator
            .sqs(OWNER_KEY, "GetQueueUrl", &json!({"QueueName": name}))
            .await;
        assert_eq!(
            (status, error_code(&body).as_str(), message_of(&body).as_str()),
            (400, "QueueDoesNotExist", QUEUE_DOES_NOT_EXIST_MESSAGE),
            "case {case:?}: a refused create must leave the name unused, got {status} with {body}"
        );
    }
}

/// One row of the tag-write table: the case, the operation, its request over the queue's url,
/// and whether the write is served.
struct TagWriteRow {
    case: &'static str,
    operation: &'static str,
    request: fn(&str) -> Value,
    /// The tag set the queue must carry afterwards.
    carries: fn() -> Value,
    allowed: bool,
}

/// RULE 3: the same tag context decides a tagging and an untagging call, so a grant
/// conditioned on `aws:TagKeys` admits exactly the keys it names there too — and a refused
/// write leaves the queue's tags as they were.
#[tokio::test]
async fn a_tag_write_is_decided_on_the_keys_it_writes() {
    let rows: &[TagWriteRow] = &[
        TagWriteRow {
            case: "a tagging that writes only the admitted key",
            operation: "TagQueue",
            request: |url| json!({"QueueUrl": url, "Tags": {"project": "beta"}}),
            carries: || json!({"project": "beta"}),
            allowed: true,
        },
        TagWriteRow {
            case: "a tagging that also writes a key outside the admitted set",
            operation: "TagQueue",
            request: |url| json!({"QueueUrl": url, "Tags": {"project": "beta", "owner": "ops"}}),
            carries: || json!({"project": "alpha"}),
            allowed: false,
        },
        TagWriteRow {
            case: "an untagging that removes only the admitted key",
            operation: "UntagQueue",
            request: |url| json!({"QueueUrl": url, "TagKeys": ["project"]}),
            carries: || Value::Null,
            allowed: true,
        },
        TagWriteRow {
            case: "an untagging that removes a key outside the admitted set",
            operation: "UntagQueue",
            request: |url| json!({"QueueUrl": url, "TagKeys": ["owner"]}),
            carries: || json!({"project": "alpha"}),
            allowed: false,
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let emulator = Emulator::new();
        let name = format!("tag-write-{index}");
        let url = emulator.queue(case, &name).await;
        // The tag the queue starts with, written by its owner: the state a refused write has
        // to leave untouched.
        emulator
            .sqs_ok(
                case,
                OWNER_KEY,
                "TagQueue",
                json!({"QueueUrl": url, "Tags": {"project": "alpha"}}),
            )
            .await;
        let document = policy(json!([{
            "Effect": "Allow",
            "Action": format!("sqs:{}", row.operation),
            "Resource": expected_arn(&name),
            "Condition": {"ForAllValues:StringEquals": {"aws:TagKeys": ["project"]}},
        }]));
        let (user_arn, key) = emulator
            .user(
                case,
                &format!("tag-write-caller-{index}"),
                Some(&document),
                &[],
            )
            .await;

        let reply = emulator.sqs(&key, row.operation, &(row.request)(&url)).await;
        if row.allowed {
            assert_eq!(
                reply.0, 200,
                "case {case:?}: the conditioned grant must authorize {}, got {} with {}",
                row.operation, reply.0, reply.1
            );
        } else {
            let message = denial(case, reply);
            assert_eq!(
                message,
                implicit_denial(
                    &user_arn,
                    &format!("sqs:{}", row.operation.to_lowercase()),
                    &expected_arn(&name)
                ),
                "case {case:?}: the refusal must name the action no policy allows"
            );
        }
        let listed = emulator
            .sqs_ok(case, OWNER_KEY, "ListQueueTags", json!({"QueueUrl": url}))
            .await;
        let expected = (row.carries)();
        assert_eq!(
            listed["Tags"], expected,
            "case {case:?}: expected the queue to carry {expected}, got {listed}"
        );
    }
}
