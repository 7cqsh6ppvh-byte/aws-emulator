// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for `AssumeQueueRoleForRead`.
//!
//! The rules under test:
//!
//! * what the call vends is a SESSION of the queue's own `roleArn`: the access key id it
//!   answers with names a session of that role in the account's session registry — the very
//!   record every service resolves a temporary credential's principal through — whose ARN is
//!   the assumed-role ARN of that role, so a call made with the credential speaks for the
//!   queue role and not for the account;
//! * that session is CAPPED to reads ("the IAM permissions of the credentials are scoped down
//!   to have read-only access", `smithy_query(query="doc", shape="AssumeQueueRoleForRead")`):
//!   the scope recorded on it admits a read of any service and admits no write, which is what
//!   a service serving a later call signed with the credential decides the call against;
//! * a queue created with no role has none to vend, and this response's `credentials` member
//!   is `@required`, so such a queue is refused the modelled 400 `ValidationException` and
//!   nothing is minted for it — with the sentence AWS words that refusal in, which names the
//!   missing request parameter and interpolates nothing, so every role-less queue reads the
//!   same;
//! * the queue is reached only through its farm, so each level the request names and this
//!   emulator does not hold is a 404 naming that level.
//!
//! Every call goes through the same front door a client uses — the shared [`Emulator`]
//! harness of this test target — so routing, deserialization, constraint validation, the
//! handler and serialization all run. The minted session is read back out of the account's
//! session registry in the emulator's own engine, which is the store a later signed request
//! is resolved against.

use serde_json::{json, Map, Value};
use service_com_amazonaws_deadline_deadline::state::QUEUE_ROLE_SESSION_SECONDS;
use service_com_amazonaws_sts_awssecuritytokenservicev20110615::state as sts_state;

use crate::farm_queue_job::{absent_id, error_code, string_at, Emulator};

fn read_roles_path(farm_id: &str, queue_id: &str) -> String {
    format!("/2023-10-12/farms/{farm_id}/queues/{queue_id}/read-roles")
}

/// Create a queue of `farm_id` carrying `role_arn`, plus whatever members `extra` names, and
/// return its id.
async fn create_queue(
    emulator: &Emulator,
    farm_id: &str,
    display_name: &str,
    role_arn: Option<&str>,
    extra: &[(&str, Value)],
) -> String {
    let mut body = Map::new();
    body.insert("displayName".to_string(), json!(display_name));
    if let Some(role_arn) = role_arn {
        body.insert("roleArn".to_string(), json!(role_arn));
    }
    for (member, value) in extra {
        body.insert((*member).to_string(), value.clone());
    }
    let (status, created) = emulator
        .post(&format!("/2023-10-12/farms/{farm_id}/queues"), Value::Object(body))
        .await;
    assert_eq!(
        status, 200,
        "CreateQueue {display_name}: expected 200, got {status} with {created}"
    );
    string_at(&created, "queueId")
}

/// The `credentials` member of a successful answer, held to carrying every member the
/// modelled `AwsCredentials` declares — each of which is `@required`
/// (`smithy_query(query="shape", shape="AwsCredentials")`).
fn credentials(case: &str, body: &Value) -> Value {
    let credentials = body
        .get("credentials")
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: expected credentials in {body}"));
    for member in ["accessKeyId", "secretAccessKey", "sessionToken", "expiration"] {
        assert!(
            credentials.get(member).is_some(),
            "case {case:?}: expected {member} in the vended credentials {credentials}"
        );
    }
    credentials
}

/// One session of the account's registry: the principal it speaks for, the role it is of, how
/// long it lasts and the scope that caps it.
struct Minted {
    identity_arn: String,
    role_arn: Option<String>,
    duration_seconds: i32,
    scope: Option<String>,
}

/// The session the account's registry holds for `access_key_id` — the record a later request
/// signed with the credential is resolved against.
fn minted(case: &str, emulator: &Emulator, access_key_id: &str) -> Minted {
    let registry = sts_state::service_state(emulator.engine())
        .expect("the account's session registry lives in this emulator's engine");
    let held = registry.lock();
    let session = held
        .session(access_key_id)
        .unwrap_or_else(|| panic!("case {case:?}: no session is held for {access_key_id}"));
    Minted {
        identity_arn: session.identity.arn.clone(),
        role_arn: session.role_arn.clone(),
        duration_seconds: session.duration_seconds,
        scope: session.policies.inline.clone(),
    }
}

/// How many sessions the account's registry holds, so a refusal can be held to minting none.
fn held_sessions(emulator: &Emulator) -> usize {
    let registry = sts_state::service_state(emulator.engine())
        .expect("the account's session registry lives in this emulator's engine");
    let held = registry.lock();
    held.sessions.len()
}

/// What `scope` says about `action`, read through the shared evaluator every service decides a
/// request against (`service_common::iam_authorization`).
fn scope_allows(scope: &str, action: &str) -> bool {
    use service_common::iam_authorization::{identity_decision, Decision, Request};
    identity_decision(
        std::slice::from_ref(&scope.to_string()),
        &Request::new(action, "*", &[]),
    ) == Decision::Allowed
}

/// The sentence AWS refuses a request for a role-less queue's role with: FIXED text naming
/// the parameter the queue does not carry, which interpolates nothing of the request or of
/// the service's state. Spelled here independently of the crate under test, so one sentence
/// stands for every row.
const NO_QUEUE_ROLE_MESSAGE: &str = "Required parameter Queue.queueRoleArn is not provided.";

#[tokio::test]
async fn a_vended_credential_is_a_session_of_the_queues_own_role() {
    // The rule: the credentials are a session of the queue's `roleArn`, so the access key id
    // they carry names a session of THAT role whose ARN is the assumed-role ARN of it. The
    // rows differ along the form of the role ARN the queue carries — the account it names,
    // whether the role sits under an IAM path, and the symbols its name uses — each of which
    // the modelled `IamRoleArn` pattern admits (`smithy_query(query="shape",
    // shape="IamRoleArn")`: `^arn:(aws[a-zA-Z-]*):iam::\d{12}:role(/[!-.0-~]+)*/[\w+=,.@-]+$`).
    let cases = [
        (
            "a role at the account root",
            "arn:aws:iam::111122223333:role/DeadlineQueue",
            "DeadlineQueue",
        ),
        (
            "a role under a path",
            "arn:aws:iam::444455556666:role/service-role/deadline/QueueRole",
            "QueueRole",
        ),
        (
            "a role name using the symbols the pattern admits",
            "arn:aws-us-gov:iam::777788889999:role/queue+role=1.2@render-eu",
            "queue+role=1.2@render-eu",
        ),
    ];

    for (case, role_arn, role_name) in cases {
        let emulator = Emulator::new();
        let farm_id = emulator.farm(case).await;
        let queue_id = create_queue(&emulator, &farm_id, case, Some(role_arn), &[]).await;

        // The role the queue was created with is the role it reports, so the credential below
        // is a session of a role a client can read off the queue itself.
        let (status, queue) = emulator
            .get(&format!("/2023-10-12/farms/{farm_id}/queues/{queue_id}"))
            .await;
        assert_eq!(
            (status, queue.get("roleArn").and_then(Value::as_str)),
            (200, Some(role_arn)),
            "case {case:?}: expected GetQueue to report {role_arn}, got {status} with {queue}"
        );

        let (status, body) = emulator.get(&read_roles_path(&farm_id, &queue_id)).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the queue role to be vended, got {status} with {body}"
        );
        let vended = credentials(case, &body);
        let access_key_id = string_at(&vended, "accessKeyId");
        assert_ne!(
            access_key_id,
            string_at(&vended, "secretAccessKey"),
            "case {case:?}: expected the vended secret to differ from the access key id, got \
             {vended}"
        );

        let session = minted(case, &emulator, &access_key_id);
        let expected_arn = format!(
            "arn:aws:sts::{}:assumed-role/{role_name}/{queue_id}",
            role_arn
                .split(':')
                .nth(4)
                .expect("an IAM role ARN carries an account field")
        );
        assert_eq!(
            session.identity_arn, expected_arn,
            "case {case:?}: expected the credential to speak for {expected_arn}, got {}",
            session.identity_arn
        );
        assert_eq!(
            session.role_arn.as_deref(),
            Some(role_arn),
            "case {case:?}: expected the session to be recorded for {role_arn}, got {:?}",
            session.role_arn
        );
        assert_eq!(
            session.duration_seconds, QUEUE_ROLE_SESSION_SECONDS,
            "case {case:?}: expected a session lasting {QUEUE_ROLE_SESSION_SECONDS} seconds, \
             got {}",
            session.duration_seconds
        );

        // Two calls are two sessions: a vend mints its own credential rather than handing
        // back one it minted before.
        let (status, again) = emulator.get(&read_roles_path(&farm_id, &queue_id)).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected a second vend to succeed, got {status} with {again}"
        );
        let second = string_at(&credentials(case, &again), "accessKeyId");
        assert_ne!(
            second, access_key_id,
            "case {case:?}: expected a credential of its own per vend, got {access_key_id} \
             twice"
        );
    }
}

#[tokio::test]
async fn a_vended_credential_is_capped_to_reads() {
    // The rule: the permissions of these credentials are scoped down to read-only access, so
    // the scope recorded on the session admits an action that READS and admits none that
    // writes. The rows differ along the action asked about: the service it belongs to and the
    // verb its name begins with, which is what a read-only cap is written over.
    let reads = [
        "logs:GetLogEvents",
        "logs:DescribeLogStreams",
        "logs:FilterLogEvents",
        "s3:ListBucket",
        "s3:GetObject",
        "deadline:GetJob",
        "deadline:BatchGetJobEntity",
        "deadline:SearchJobs",
    ];
    let writes = [
        "logs:PutLogEvents",
        "logs:CreateLogStream",
        "logs:DeleteLogGroup",
        "s3:PutObject",
        "s3:DeleteObject",
        "deadline:CreateJob",
        "deadline:UpdateQueue",
        "iam:PassRole",
        "sts:AssumeRole",
    ];

    let emulator = Emulator::new();
    let farm_id = emulator.farm("read-only").await;
    let queue_id = create_queue(
        &emulator,
        &farm_id,
        "read-only",
        Some("arn:aws:iam::111122223333:role/DeadlineQueue"),
        &[],
    )
    .await;
    let (status, body) = emulator.get(&read_roles_path(&farm_id, &queue_id)).await;
    assert_eq!(
        status, 200,
        "expected the queue role to be vended, got {status} with {body}"
    );
    let access_key_id = string_at(&credentials("read-only", &body), "accessKeyId");
    let session = minted("read-only", &emulator, &access_key_id);
    let scope = session
        .scope
        .unwrap_or_else(|| panic!("expected the vended session to carry a scope, got none"));

    for action in reads {
        assert!(
            scope_allows(&scope, action),
            "case {action:?}: expected the read-only scope to admit it, scope {scope}"
        );
    }
    for action in writes {
        assert!(
            !scope_allows(&scope, action),
            "case {action:?}: expected the read-only scope to admit no write, scope {scope}"
        );
    }
}

#[tokio::test]
async fn a_queue_with_no_queue_role_is_refused_and_nothing_is_minted() {
    // The rule: a credential this call vends is a session of the queue's role, and the
    // response's `credentials` member is `@required`, so a queue carrying no role is refused
    // rather than answered with nothing. The rows differ along what ELSE the role-less queue
    // carries and which farm holds it, so the refusal rests on the absent role alone.
    let emulator = Emulator::new();
    let farm_id = emulator.farm("roleless").await;
    let other_farm_id = emulator.farm("roleless-second").await;

    let bare = create_queue(&emulator, &farm_id, "bare", None, &[]).await;
    let furnished = create_queue(
        &emulator,
        &farm_id,
        "furnished",
        None,
        &[
            ("description", json!("a queue with every member but a role")),
            ("defaultBudgetAction", json!("STOP_SCHEDULING_AND_CANCEL_TASKS")),
        ],
    )
    .await;
    let elsewhere = create_queue(&emulator, &other_farm_id, "elsewhere", None, &[]).await;

    let cases = [
        ("a queue created with no role", farm_id.clone(), bare),
        (
            "a role-less queue carrying every other member",
            farm_id.clone(),
            furnished,
        ),
        (
            "a role-less queue of another farm",
            other_farm_id.clone(),
            elsewhere,
        ),
    ];

    for (case, farm, queue_id) in cases {
        let before = held_sessions(&emulator);
        let (status, body) = emulator.get(&read_roles_path(&farm, &queue_id)).await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, "ValidationException"),
            "case {case:?}: expected a 400 ValidationException, got {status} with {body}"
        );
        assert_eq!(
            body.get("message").and_then(Value::as_str),
            Some(NO_QUEUE_ROLE_MESSAGE),
            "case {case:?}: expected the refusal to read {NO_QUEUE_ROLE_MESSAGE:?}, got {body}"
        );
        assert_eq!(
            body.get("reason").and_then(Value::as_str),
            Some("OTHER"),
            "case {case:?}: expected the refusal to carry reason OTHER, got {body}"
        );
        assert_eq!(
            held_sessions(&emulator),
            before,
            "case {case:?}: expected a refused vend to mint no session, got {body}"
        );
    }
}

#[tokio::test]
async fn a_level_this_emulator_does_not_hold_is_a_404_naming_that_level() {
    // The rule: the queue is reached only through its farm, so each level the request names
    // and this emulator does not hold is a 404 naming that level. The rows differ along WHICH
    // level is absent, including a queue that EXISTS under another farm — which this farm
    // does not hold.
    let emulator = Emulator::new();
    let farm_id = emulator.farm("absent").await;
    let other_farm_id = emulator.farm("absent-second").await;
    let role_arn = "arn:aws:iam::111122223333:role/DeadlineQueue";
    let queue_id = create_queue(&emulator, &farm_id, "present", Some(role_arn), &[]).await;
    let other_queue_id =
        create_queue(&emulator, &other_farm_id, "elsewhere", Some(role_arn), &[]).await;
    let absent_farm = absent_id("farm", &"a".repeat(32));
    let absent_queue = absent_id("queue", &"d".repeat(32));
    // Each row carries the id it expects the refusal to name, because the ids of the
    // resources this suite CREATED are minted per run: which level a row made absent is the
    // row's own fact, not something to recover from the text of a generated id.
    let cases = [
        (
            "an absent farm",
            absent_farm.clone(),
            queue_id.clone(),
            absent_farm.clone(),
            "farm",
        ),
        (
            "an absent queue",
            farm_id.clone(),
            absent_queue.clone(),
            absent_queue.clone(),
            "queue",
        ),
        (
            "a queue of another farm",
            farm_id.clone(),
            other_queue_id.clone(),
            other_queue_id.clone(),
            "queue",
        ),
    ];

    for (case, farm, queue, absent, resource_type) in cases {
        let (status, body) = emulator.get(&read_roles_path(&farm, &queue)).await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (404, "ResourceNotFoundException"),
            "case {case:?}: expected a 404 naming the absent level, got {status} with {body}"
        );
        assert_eq!(
            (
                body.get("resourceId").and_then(Value::as_str),
                body.get("resourceType").and_then(Value::as_str),
            ),
            (Some(absent.as_str()), Some(resource_type)),
            "case {case:?}: expected the refusal to name {absent} as a {resource_type}, got \
             {body}"
        );
    }
}
