// SPDX-License-Identifier: CC0-1.0

//! What Run Command and Session Manager SETTLE with nothing but the clock running, and what
//! they say when they refuse — over tables rather than over the one request a recording
//! happened to make.
//!
//! Eight rules, each driven over a table whose rows differ along what the rule generalises
//! over://!
//! 1. A command whose criteria selected NO managed node has no invocation to wait on, so the
//!    clock settles it: a span after the send it reports the terminal `Success` with the
//!    detailed status that says no node was selected, while a command that DID resolve a node
//!    is left waiting on that node's agent.
//! 2. A refusal naming the same managed node twice states WHICH id was repeated, in every
//!    operation that resolves a list of node ids.
//! 3. A send that cannot be served for its CONFIGURATION is refused for that configuration
//!    whatever state the nodes it was addressed to are in: a notification block that asks for
//!    notifications without naming the topic to publish them to names the member it needs.
//! 4. A refusal quotes the value the caller submitted WHOLE, however long that value was.
//! 5. The per-node read holds `PluginName` to the band the service publishes for it BEFORE it
//!    resolves the command and the node, and states every constraint of that band the value
//!    broke.
//! 6. A session start holds its `Parameters` KEYS to the key shape before it reads anything
//!    about the target's connectivity, and states the whole set a key has to satisfy.
//! 7. The `Status` values a filter may name belong to the LISTING being narrowed — the states
//!    a whole command reaches for the history read, the states one node's copy of a command
//!    reaches for the invocation listing — so a value of one set is refused by the other.
//! 8. A `Filters` list narrows by at most ONE filter per key, so the same key twice is
//!    refused, naming the key that was repeated.
//!
//! Every call goes through the front door a client uses — `POST /` with
//! `X-Amz-Target: AmazonSSM.<Operation>` and an `awsJson1_1` body, dispatched by the
//! multi-service router (`OPERATIONS.md`, "Wire protocol").
//!
//! The node inventory is seeded through the service's own state, because a node enters it
//! only by REGISTERING and no public API of this service registers one (the sibling
//! `run_command`, `command_history` and `command_cancellation` suites seed it the same way).
//!
//! Nothing here waits a fixed time or asserts on the wall clock: the case that waits for a
//! command to settle LOOKS AGAIN until the status it waits for is there or a deadline far
//! longer than the span passes.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_ssm_amazonssm::state::{
    commands, duplicate_filter_key_rejection, sessions, ComAmazonawsSsmAmazonssmState,
    ManagedNodeRecord, RESOURCE_TYPE_EC2_INSTANCE,
};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request signs for, deliberately not the emulator's default so a call
/// served here proves the Region came from the request's SigV4 credential scope.
const REGION: &str = "us-west-2";

/// The `X-Amz-Target` prefix from the crate's `OPERATIONS.md` wire-protocol section.
const TARGET_PREFIX: &str = "AmazonSSM";

/// A registered, online EC2 node running Linux.
const LINUX: &str = "i-0abc1234";

/// A second registered, online EC2 node running Linux.
const OTHER: &str = "i-0abc5678";

/// A well-formed node id no node is registered under.
const UNREGISTERED: &str = "i-0dead999";

/// A command document Systems Manager publishes whose steps are restricted to Linux and
/// macOS, and which declares one parameter with no default.
const SHELL: &str = "AWS-RunShellScript";

/// A command document Systems Manager publishes that declares no step precondition, so it
/// runs on every platform, and whose every parameter has a default.
const AGENT: &str = "AWS-UpdateSSMAgent";

/// A `CommandId` of the modelled shape (the hyphenated UUID, exactly 36 characters) that no
/// send below minted.
const UNKNOWN_COMMAND: &str = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";

/// How long a case looks for a command to settle, far longer than the span the clock owes
/// that move after — so the case does not depend on how fast the host runs.
const SETTLE_DEADLINE: Duration = Duration::from_secs(60);

/// How often it looks again.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// A router with just this service mounted, and the engine it was mounted on — the handle a
/// case seeds the node inventory through.
fn service() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // Signatures are not what these tests are about; the router still reads the SigV4
    // credential scope below, which is where the Region comes from.
    router.set_request_authentication(false);
    router.register_service(service_com_amazonaws_ssm_amazonssm::EmulatedService::new(
        Arc::clone(&engine),
    ));
    (router, engine)
}

/// Call `operation` signed for [`REGION`], returning `(status, body)`.
async fn call(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("{TARGET_PREFIX}.{operation}"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDTEST/20240101/{REGION}/ssm/aws4_request, \
                 SignedHeaders=host;x-amz-target, Signature=0000"
            ),
        )
        .body(Bytes::from(
            serde_json::to_vec(body).expect("the request body serializes"),
        ))
        .expect("a valid test request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let error_type = response
        .headers()
        .get("x-amzn-errortype")
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let raw = response.into_body();
    let mut parsed: Value = if raw.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&raw)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&raw).to_string()))
    };
    // The error shape travels in `__type`; fold in the header the framework also sets so one
    // accessor reads either.
    if let (Some(error_type), Value::Object(map)) = (error_type, &mut parsed) {
        map.entry("__type")
            .or_insert_with(|| Value::String(error_type));
    }
    (status, parsed)
}

/// The wire error code of a failure body (`__type`, without its namespace).
fn error_code(body: &Value) -> String {
    let rendered = body["__type"].as_str().unwrap_or("<no __type>");
    rendered
        .split('#')
        .next_back()
        .unwrap_or(rendered)
        .to_string()
}

/// The refusal message of a failure body, under either casing this service words one in.
fn error_message(body: &Value) -> String {
    body["message"]
        .as_str()
        .or_else(|| body["Message"].as_str())
        .unwrap_or("<no message>")
        .to_string()
}

/// One registered, online node of [`REGION`], with `tags`.
fn register(engine: &Arc<engine::InMemoryEngine>, id: &str, tags: &[(&str, &str)]) {
    let at = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let mut record = ManagedNodeRecord::registering(id, RESOURCE_TYPE_EC2_INSTANCE, at);
    record.properties.platform_type = Some("Linux".to_string());
    record.properties.ping_status = Some("Online".to_string());
    record.properties.computer_name = Some(format!("{id}.compute.internal"));
    record.tags = tags
        .iter()
        .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
        .collect::<BTreeMap<String, String>>();
    assert!(
        engine
            .state::<ComAmazonawsSsmAmazonssmState>()
            .lock()
            .insert_managed_node(REGION, record),
        "a seeded node must carry the node id it is stored under"
    );
}

/// The inventory every suite below sends against: two online Linux nodes, one of them tagged.
fn seed_inventory(engine: &Arc<engine::InMemoryEngine>) {
    register(engine, LINUX, &[("env", "dev")]);
    register(engine, OTHER, &[]);
}

/// Send one command that must be served, and answer the command it reports.
async fn sent(router: &MultiServiceRouter, case: &str, body: &Value) -> Value {
    let (status, parsed) = call(router, "SendCommand", body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the send to be served with HTTP 200, got {status} with \
         {parsed:?}"
    );
    parsed["Command"].clone()
}

/// A member of a reported command, as text.
fn text(command: &Value, member: &str) -> String {
    command[member].as_str().unwrap_or("<unset>").to_string()
}

/// A `SessionManagerParameters` map as a request body carries one: each entry a key and the
/// one value under it. Built as a map rather than written inline, because the keys the rows
/// below need are computed rather than literal.
fn parameters(entries: &[(&str, &str)]) -> Value {
    let mut map = serde_json::Map::new();
    for (key, value) in entries {
        map.insert((*key).to_string(), json!([value]));
    }
    Value::Object(map)
}

/// The command `command_id` as `ListCommands` reports it — the read a client polls, and the
/// read the status under test is published through.
async fn listed(router: &MultiServiceRouter, case: &str, command_id: &str) -> Value {
    let (status, parsed) = call(router, "ListCommands", &json!({"CommandId": command_id})).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the listing to be served with HTTP 200, got {status} with \
         {parsed:?}"
    );
    parsed["Commands"][0].clone()
}

/// Look at the command until it reports `status` and `status_details`, or the deadline
/// passes.
async fn command_reaches(
    router: &MultiServiceRouter,
    case: &str,
    command_id: &str,
    status: &str,
    status_details: &str,
) {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let command = listed(router, case, command_id).await;
        let held = (text(&command, "Status"), text(&command, "StatusDetails"));
        if held == (status.to_string(), status_details.to_string()) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected command {command_id} to reach {status:?}/\
             {status_details:?} with nothing but the clock running, got {held:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// RULE 1: a command whose criteria selected no managed node is finished with nothing run, so
/// the clock settles it at the terminal `Success` with the detailed status that says no node
/// was selected — whichever way the request selected nothing. A command that DID resolve a
/// node is not settled by that rule: it waits on that node's agent.
#[tokio::test]
async fn a_command_that_resolved_no_node_settles_with_nothing_but_the_clock_running() {
    let (router, engine) = service();
    seed_inventory(&engine);

    // One row per way a send selects no node at all: a tag value no node holds, a tag key no
    // node holds, a tag-key criterion no node holds, and a resource group this account holds
    // none of.
    let rows: Vec<(&str, Value)> = vec![
        (
            "a tag value no node holds",
            json!([{"Key": "tag:env", "Values": ["nothing-is-tagged-this"]}]),
        ),
        (
            "a tag key no node holds",
            json!([{"Key": "tag:absent", "Values": ["dev"]}]),
        ),
        (
            "a tag-key criterion no node holds",
            json!([{"Key": "tag-key", "Values": ["absent"]}]),
        ),
        (
            "a resource group this account holds none of",
            json!([{"Key": "resource-groups:Name", "Values": ["fleet"]}]),
        ),
    ];

    for (case, targets) in rows {
        let command = sent(
            &router,
            case,
            &json!({"DocumentName": AGENT, "Targets": targets}),
        )
        .await;
        let command_id = text(&command, "CommandId");
        // The span is never zero: the send itself still answers the status Run Command
        // accepts a command in.
        assert_eq!(
            text(&command, "Status"),
            commands::COMMAND_STATUS_PENDING,
            "case {case:?}: expected the send itself to answer Pending, got {command:?}"
        );
        assert_eq!(
            command["TargetCount"].as_i64(),
            Some(0),
            "case {case:?}: expected no target, got {command:?}"
        );
        command_reaches(
            &router,
            case,
            &command_id,
            commands::INVOCATION_STATUS_SUCCESS,
            commands::COMMAND_STATUS_DETAILS_NO_INSTANCES_IN_TAG,
        )
        .await;
        // A CANCEL of such a command stops nothing — there is no work of it anywhere — so the
        // attempt is answered and the command keeps the status the clock settled it at.
        let (status, parsed) = call(
            &router,
            "CancelCommand",
            &json!({"CommandId": command_id}),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the cancel attempt to be answered, got {status} with \
             {parsed:?}"
        );
        let settled = listed(&router, case, &command_id).await;
        assert_eq!(
            (text(&settled, "Status"), text(&settled, "StatusDetails")),
            (
                commands::INVOCATION_STATUS_SUCCESS.to_string(),
                commands::COMMAND_STATUS_DETAILS_NO_INSTANCES_IN_TAG.to_string()
            ),
            "case {case:?}: expected the cancel to leave the settled command as it was, got \
             {settled:?}"
        );
    }

    // The other direction, read AFTER the rows above have waited out that span: a command
    // that resolved a node is waiting on that node's agent, which nothing here is, so it is
    // still the status the send answered with.
    let case = "a command that resolved a node";
    let command = sent(
        &router,
        case,
        &json!({
            "DocumentName": SHELL,
            "InstanceIds": [LINUX],
            "Parameters": {"commands": ["echo settles"]},
        }),
    )
    .await;
    let command_id = text(&command, "CommandId");
    command_reaches(
        &router,
        case,
        &command_id,
        commands::COMMAND_STATUS_PENDING,
        commands::COMMAND_STATUS_PENDING,
    )
    .await;
    let still = listed(&router, case, &command_id).await;
    assert_eq!(
        (text(&still, "Status"), text(&still, "StatusDetails")),
        (
            commands::COMMAND_STATUS_PENDING.to_string(),
            commands::COMMAND_STATUS_PENDING.to_string()
        ),
        "case {case:?}: expected a command with an invocation to wait on its node's agent, \
         got {still:?}"
    );
}

/// RULE 2: a refusal naming the same managed node twice states which id was repeated — the
/// same sentence in every operation that resolves a list of node ids, whatever the shape of
/// the repetition.
#[tokio::test]
async fn a_repeated_node_id_is_refused_naming_the_id_that_was_repeated() {
    let (router, engine) = service();
    seed_inventory(&engine);

    let command = sent(
        &router,
        "a command to cancel",
        &json!({
            "DocumentName": SHELL,
            "InstanceIds": [LINUX],
            "Parameters": {"commands": ["echo duplicate"]},
        }),
    )
    .await;
    let command_id = text(&command, "CommandId");

    // (case, operation, the request, the id the refusal must name)
    let rows: Vec<(&str, &str, Value, &str)> = vec![
        (
            "a cancel naming one node twice",
            "CancelCommand",
            json!({"CommandId": command_id, "InstanceIds": [LINUX, LINUX]}),
            LINUX,
        ),
        (
            "a cancel whose repeat sits beside another node",
            "CancelCommand",
            json!({"CommandId": command_id, "InstanceIds": [LINUX, OTHER, LINUX]}),
            LINUX,
        ),
        (
            "a cancel naming the second node three times",
            "CancelCommand",
            json!({"CommandId": command_id, "InstanceIds": [OTHER, OTHER, OTHER]}),
            OTHER,
        ),
        (
            "a cancel whose repeated id is of an unregistered node",
            "CancelCommand",
            json!({"CommandId": command_id, "InstanceIds": [UNREGISTERED, UNREGISTERED]}),
            UNREGISTERED,
        ),
        (
            "a send naming one node twice",
            "SendCommand",
            json!({"DocumentName": AGENT, "InstanceIds": [LINUX, LINUX]}),
            LINUX,
        ),
        (
            "a send whose repeat sits beside another node",
            "SendCommand",
            json!({"DocumentName": AGENT, "InstanceIds": [OTHER, LINUX, OTHER]}),
            OTHER,
        ),
    ];

    for (case, operation, body, repeated) in rows {
        let (status, parsed) = call(&router, operation, &body).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with {parsed:?}"
        );
        assert_eq!(
            error_code(&parsed),
            "DuplicateInstanceId",
            "case {case:?}: expected DuplicateInstanceId, got {parsed:?}"
        );
        let expected = commands::duplicate_instance_id(repeated);
        let message = error_message(&parsed);
        assert_eq!(
            message, expected,
            "case {case:?}: expected {expected:?}, got {message:?}"
        );
    }
}

/// RULE 3: a send is refused for the CONFIGURATION it carries before anything about the nodes
/// it was addressed to is resolved, and a notification block that asks for notifications
/// without naming the topic to publish them to is refused for the member it needs.
#[tokio::test]
async fn a_send_is_refused_for_its_notification_configuration_before_its_nodes() {
    let (router, engine) = service();
    seed_inventory(&engine);

    /// What the service answers a block that enables notifications without a topic.
    const REQUIRED: &str = "NotificationArn is a required parameter to enable notification.";

    // One row per way a block asks for notifications without naming a topic, each addressed
    // to a node this endpoint cannot act on at all — so the refusal can only be the
    // configuration's if the configuration is decided first.
    let rows: Vec<(&str, Value)> = vec![
        (
            "the events to be notified of, with no topic",
            json!({"NotificationEvents": ["All"]}),
        ),
        (
            "the type of notification, with no topic",
            json!({"NotificationType": "Command"}),
        ),
        (
            "both halves, with no topic",
            json!({"NotificationEvents": ["Success", "Failed"], "NotificationType": "Invocation"}),
        ),
        (
            "a topic member set to nothing at all",
            json!({"NotificationArn": "", "NotificationEvents": ["All"]}),
        ),
    ];

    for (case, config) in rows {
        let (status, parsed) = call(
            &router,
            "SendCommand",
            &json!({
                "DocumentName": AGENT,
                "InstanceIds": [UNREGISTERED],
                "NotificationConfig": config,
            }),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with {parsed:?}"
        );
        assert_eq!(
            error_code(&parsed),
            "InvalidNotificationConfig",
            "case {case:?}: expected the refusal to be about the notification block, got \
             {parsed:?}"
        );
        let message = error_message(&parsed);
        assert_eq!(
            message, REQUIRED,
            "case {case:?}: expected {REQUIRED:?}, got {message:?}"
        );
    }

    // The other direction: a block this service can serve leaves the refusal to the nodes,
    // which is what the request is wrong about then.
    let case = "a topic beside the events, addressed to a node nothing registered";
    let (status, parsed) = call(
        &router,
        "SendCommand",
        &json!({
            "DocumentName": AGENT,
            "InstanceIds": [UNREGISTERED],
            "NotificationConfig": {
                "NotificationArn": "arn:aws:sns:us-west-2:123456789012:run-command",
                "NotificationEvents": ["All"],
            },
        }),
    )
    .await;
    assert_eq!(
        status, 400,
        "case {case:?}: expected HTTP 400, got {status} with {parsed:?}"
    );
    assert_eq!(
        error_code(&parsed),
        "InvalidInstanceId",
        "case {case:?}: expected the refusal to be about the node, got {parsed:?}"
    );

    // And a configuration served whole: the same block addressed to a node this endpoint
    // holds is accepted and echoed back on the command.
    let case = "a topic beside the events, addressed to a registered node";
    let command = sent(
        &router,
        case,
        &json!({
            "DocumentName": AGENT,
            "InstanceIds": [LINUX],
            "NotificationConfig": {
                "NotificationArn": "arn:aws:sns:us-west-2:123456789012:run-command",
                "NotificationEvents": ["All"],
                "NotificationType": "Command",
            },
        }),
    )
    .await;
    assert_eq!(
        command["NotificationConfig"]["NotificationArn"].as_str(),
        Some("arn:aws:sns:us-west-2:123456789012:run-command"),
        "case {case:?}: expected the topic the send configured, got {command:?}"
    );
}

/// RULE 3, continued: a send whose `DocumentHash` is not the hash of the document it resolved
/// is refused with the fixed sentence for that class, which names neither the document nor the
/// hash — and before any node is resolved, so it is the same refusal whatever the targets are.
#[tokio::test]
async fn a_document_hash_that_matches_nothing_is_refused_in_fixed_words() {
    let (router, engine) = service();
    seed_inventory(&engine);

    /// A Sha256 the published document's content does not hash to (64 hexadecimal
    /// characters, the form a Sha256 is spelled in).
    const OTHER_HASH: &str = "0000000000000000000000000000000000000000000000000000000000000000";

    // One row per way a send can carry such a hash: with the type named and left to the
    // default, over two documents, and addressed to a node this endpoint holds and one it
    // does not.
    let rows: Vec<(&str, Value)> = vec![
        (
            "a hash of the right form, with the type named",
            json!({
                "DocumentName": SHELL,
                "InstanceIds": [LINUX],
                "Parameters": {"commands": ["echo hash"]},
                "DocumentHash": OTHER_HASH,
                "DocumentHashType": "Sha256",
            }),
        ),
        (
            "the same hash with the type left to the default",
            json!({
                "DocumentName": SHELL,
                "InstanceIds": [LINUX],
                "Parameters": {"commands": ["echo hash"]},
                "DocumentHash": OTHER_HASH,
            }),
        ),
        (
            "a hash shorter than a Sha256, on another document",
            json!({
                "DocumentName": AGENT,
                "InstanceIds": [LINUX],
                "DocumentHash": "not-a-hash-of-anything",
            }),
        ),
        (
            "the same hash addressed to a node nothing registered",
            json!({
                "DocumentName": AGENT,
                "InstanceIds": [UNREGISTERED],
                "DocumentHash": OTHER_HASH,
            }),
        ),
    ];

    for (case, body) in rows {
        let (status, parsed) = call(&router, "SendCommand", &body).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with {parsed:?}"
        );
        assert_eq!(
            error_code(&parsed),
            "InvalidDocument",
            "case {case:?}: expected InvalidDocument, got {parsed:?}"
        );
        let message = error_message(&parsed);
        assert_eq!(
            message, "Document hash does not match",
            "case {case:?}: expected the fixed sentence for this class, got {message:?}"
        );
    }
}

/// RULE 4: a clause quotes the value the caller submitted WHOLE — a long value is not
/// shortened, and nothing stands in for the part a shorter clause would have dropped.
#[tokio::test]
async fn a_refusal_quotes_the_whole_submitted_value() {
    let (router, engine) = service();
    seed_inventory(&engine);

    /// The ceiling the model declares for `DocumentHash`
    /// (`smithy_query(query="operation",operation="SendCommand")`: `len 0..256`).
    const MAX_HASH_CHARS: usize = 256;

    // One row per size past that ceiling: one character past it, and far past it.
    for (case, size) in [
        ("one character past the ceiling", MAX_HASH_CHARS + 1),
        ("far past the ceiling", 4 * MAX_HASH_CHARS),
    ] {
        let hash = "a".repeat(size);
        let (status, parsed) = call(
            &router,
            "SendCommand",
            &json!({
                "DocumentName": AGENT,
                "InstanceIds": [LINUX],
                "DocumentHash": hash,
            }),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with {parsed:?}"
        );
        let message = error_message(&parsed);
        let expected = format!(
            "1 validation error detected: Value '{hash}' at 'documentHash' failed to satisfy \
             constraint: Member must have length less than or equal to {MAX_HASH_CHARS}"
        );
        assert_eq!(
            message, expected,
            "case {case:?}: expected the whole value quoted, got {message:?}"
        );
    }
}

/// RULE 5: the per-node read holds `PluginName` to the band the service publishes for it
/// before it resolves the command and the node, and states every constraint of that band the
/// value broke — the expression first, then the bound.
#[tokio::test]
async fn a_plugin_name_outside_the_published_band_is_refused_before_the_invocation_is_read() {
    let (router, engine) = service();
    seed_inventory(&engine);

    let command = sent(
        &router,
        "a command whose invocation exists",
        &json!({
            "DocumentName": SHELL,
            "InstanceIds": [LINUX],
            "Parameters": {"commands": ["echo plugin"]},
        }),
    )
    .await;
    let command_id = text(&command, "CommandId");

    /// The expression the service publishes for `CommandPluginName`, written out here so the
    /// case pins the clause rather than echoing whatever the service holds.
    const PLUGIN_NAME_PATTERN: &str = "^.{4,128}$";

    /// The band that expression writes, which the clauses name as bounds.
    const MIN_PLUGIN_NAME_CHARS: usize = 4;
    const MAX_PLUGIN_NAME_CHARS: usize = 128;

    /// One clause about `pluginName`, quoting the value the request carried.
    fn clause(value: &str, requirement: &str) -> String {
        format!("Value '{value}' at 'pluginName' failed to satisfy constraint: {requirement}")
    }

    // One row per side of the band, over values of several sizes, and against a command this
    // endpoint holds and one it does not — the shape of the request is decided either way.
    let rows: Vec<(&str, String, String, Vec<String>)> = vec![
        (
            "one character short of the floor",
            command_id.clone(),
            "run".to_string(),
            vec![
                clause("run", &format!("Member must satisfy regular expression pattern: {PLUGIN_NAME_PATTERN}")),
                clause("run", &format!("Member must have length greater than or equal to {MIN_PLUGIN_NAME_CHARS}")),
            ],
        ),
        (
            "a single character",
            command_id.clone(),
            "x".to_string(),
            vec![
                clause("x", &format!("Member must satisfy regular expression pattern: {PLUGIN_NAME_PATTERN}")),
                clause("x", &format!("Member must have length greater than or equal to {MIN_PLUGIN_NAME_CHARS}")),
            ],
        ),
        (
            "one character past the ceiling",
            command_id.clone(),
            "s".repeat(MAX_PLUGIN_NAME_CHARS + 1),
            vec![
                clause(
                    &"s".repeat(MAX_PLUGIN_NAME_CHARS + 1),
                    &format!("Member must satisfy regular expression pattern: {PLUGIN_NAME_PATTERN}"),
                ),
                clause(
                    &"s".repeat(MAX_PLUGIN_NAME_CHARS + 1),
                    &format!("Member must have length less than or equal to {MAX_PLUGIN_NAME_CHARS}"),
                ),
            ],
        ),
        (
            "far past the ceiling, against a command nothing minted",
            UNKNOWN_COMMAND.to_string(),
            "s".repeat(4 * MAX_PLUGIN_NAME_CHARS),
            vec![
                clause(
                    &"s".repeat(4 * MAX_PLUGIN_NAME_CHARS),
                    &format!("Member must satisfy regular expression pattern: {PLUGIN_NAME_PATTERN}"),
                ),
                clause(
                    &"s".repeat(4 * MAX_PLUGIN_NAME_CHARS),
                    &format!("Member must have length less than or equal to {MAX_PLUGIN_NAME_CHARS}"),
                ),
            ],
        ),
    ];

    for (case, command, plugin, clauses) in rows {
        let (status, parsed) = call(
            &router,
            "GetCommandInvocation",
            &json!({
                "CommandId": command,
                "InstanceId": LINUX,
                "PluginName": plugin,
            }),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with {parsed:?}"
        );
        assert_eq!(
            error_code(&parsed),
            "ValidationException",
            "case {case:?}: expected the refusal to be about the input, got {parsed:?}"
        );
        let expected = format!(
            "{} validation errors detected: {}",
            clauses.len(),
            clauses.join("; ")
        );
        let message = error_message(&parsed);
        assert_eq!(
            message, expected,
            "case {case:?}: expected {expected:?}, got {message:?}"
        );
    }

    // Each published bound of that band, which the read serves: the value reaches the handler,
    // and what it answers is that operation's own business.
    for (case, plugin) in [
        ("a step name at the floor", "s".repeat(MIN_PLUGIN_NAME_CHARS)),
        (
            "a step name at the ceiling",
            "s".repeat(MAX_PLUGIN_NAME_CHARS),
        ),
    ] {
        let (status, parsed) = call(
            &router,
            "GetCommandInvocation",
            &json!({
                "CommandId": command_id,
                "InstanceId": LINUX,
                "PluginName": plugin,
            }),
        )
        .await;
        assert_eq!(
            error_code(&parsed),
            "InvalidPluginName",
            "case {case:?}: expected the value inside the band to reach the handler, got \
             {status} with {parsed:?}"
        );
    }
}

/// RULE 6: a session start holds the KEYS of its `Parameters` to the key shape before it reads
/// anything about the target's connectivity, and states the whole set a key has to satisfy in
/// one clause at the map member.
#[tokio::test]
async fn a_session_start_validates_its_parameter_keys_before_it_reads_connectivity() {
    let (router, engine) = service();
    seed_inventory(&engine);

    /// The whole refusal such a start is answered with: the framework's envelope over one
    /// clause at the map member, naming the set a key has to satisfy.
    fn expected() -> String {
        "1 validation error detected: Value at 'parameters' failed to satisfy constraint: \
         Map keys must satisfy constraint: [Member must have length less than or equal to 255, \
         Member must have length greater than or equal to 1, Member must satisfy regular \
         expression pattern: ^.{1,255}$]"
            .to_string()
    }

    // One row per way a key is outside that shape — past the ceiling, far past it, empty, and
    // inside the band but outside the expression — each with a target this endpoint cannot
    // reach, so the refusal can only be the key's if the key is decided first. One row holds a
    // legal key BESIDE the offending one, to pin that one clause covers the member.
    let past_the_ceiling = "a".repeat(256);
    let far_past_the_ceiling = "a".repeat(1_000);
    let rows: Vec<(&str, Value, &str)> = vec![
        (
            "a key one character past the ceiling",
            parameters(&[(past_the_ceiling.as_str(), "22")]),
            UNREGISTERED,
        ),
        (
            "a key far past the ceiling",
            parameters(&[(far_past_the_ceiling.as_str(), "22")]),
            UNREGISTERED,
        ),
        ("an empty key", parameters(&[("", "22")]), UNREGISTERED),
        (
            "a key inside the band holding a line break",
            parameters(&[("port\nNumber", "22")]),
            UNREGISTERED,
        ),
        (
            "an offending key beside a legal one",
            parameters(&[("portNumber", "22"), (past_the_ceiling.as_str(), "1")]),
            UNREGISTERED,
        ),
        (
            "an offending key with a target this endpoint holds",
            parameters(&[("", "22")]),
            LINUX,
        ),
    ];

    for (case, parameters, target) in rows {
        let (status, parsed) = call(
            &router,
            "StartSession",
            &json!({"Target": target, "Parameters": parameters}),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with {parsed:?}"
        );
        assert_eq!(
            error_code(&parsed),
            "ValidationException",
            "case {case:?}: expected the refusal to be about the input, got {parsed:?}"
        );
        let message = error_message(&parsed);
        assert_eq!(
            message,
            expected(),
            "case {case:?}: expected {:?}, got {message:?}",
            expected()
        );
    }

    // The other direction: keys the shape admits leave the refusal to the target, which is
    // what the request is wrong about then — and at each published bound of the key's band.
    let at_the_ceiling = "a".repeat(255);
    let rows: Vec<(&str, Value)> = vec![
        ("one key of one character", parameters(&[("a", "22")])),
        (
            "one key at the ceiling of the band",
            parameters(&[(at_the_ceiling.as_str(), "22")]),
        ),
        (
            "the keys a port forwarding session names",
            parameters(&[("portNumber", "22"), ("localPortNumber", "8022")]),
        ),
        ("no parameters at all", parameters(&[])),
    ];
    for (case, parameters) in rows {
        let (status, parsed) = call(
            &router,
            "StartSession",
            &json!({"Target": UNREGISTERED, "Parameters": parameters}),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with {parsed:?}"
        );
        assert_eq!(
            error_code(&parsed),
            "TargetNotConnected",
            "case {case:?}: expected the refusal to be about the target, got {parsed:?}"
        );
    }

    // A start whose keys the shape admits and whose target this endpoint holds is SERVED, so
    // the check never refuses a key the service accepts.
    let case = "a served start carrying parameters";
    let (status, parsed) = call(
        &router,
        "StartSession",
        &json!({
            "Target": LINUX,
            "Parameters": {"portNumber": ["22"], "localPortNumber": ["8022"]},
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the start to be served, got {status} with {parsed:?}"
    );
    assert!(
        parsed["SessionId"].as_str().is_some_and(|id| !id.is_empty()),
        "case {case:?}: expected the session the start minted, got {parsed:?}"
    );
    // The published expression the clause names is this service's one statement of it, so the
    // clause above and the check cannot drift apart.
    assert_eq!(
        sessions::SESSION_PARAMETER_NAME_PATTERN, "^.{1,255}$",
        "the expression the service publishes for a session parameter key"
    );
}

/// RULE 7: "the status choices depend on the API you call" (`CommandFilter$value`), so a
/// `Status` filter value is held to the set the LISTING being narrowed documents: a state only
/// one node's copy of a command reaches is served by the invocation listing and refused by the
/// history read, and a state only a whole command reaches is refused the other way round.
#[tokio::test]
async fn a_status_filter_value_is_held_to_the_set_its_listing_documents() {
    let (router, engine) = service();
    seed_inventory(&engine);

    // (case, the status value, whether the history read serves it, whether the invocation
    // listing does) — one row per side of the difference, plus the values both sets hold and
    // a value neither does.
    let rows: Vec<(&str, &str, bool, bool)> = vec![
        (
            "a state a whole command reaches and an invocation does not",
            "NoInstancesInTag",
            true,
            false,
        ),
        (
            "another of the command-only states",
            "Incomplete",
            true,
            false,
        ),
        (
            "a transient state only an invocation reaches",
            "Delayed",
            false,
            true,
        ),
        (
            "a delivery outcome only an invocation reaches",
            "Undeliverable",
            false,
            true,
        ),
        ("a state both listings report", "Success", true, true),
        (
            "a detailed status both spell without its spaces",
            "DeliveryTimedOut",
            true,
            true,
        ),
        ("a state neither listing documents", "Sleeping", false, false),
    ];

    for (case, value, history_serves, invocations_serve) in rows {
        for (operation, serves) in [
            ("ListCommands", history_serves),
            ("ListCommandInvocations", invocations_serve),
        ] {
            let (status, parsed) = call(
                &router,
                operation,
                &json!({"Filters": [{"key": "Status", "value": value}]}),
            )
            .await;
            if serves {
                assert_eq!(
                    status, 200,
                    "case {case:?} on {operation}: expected the filter to be served, got \
                     {status} with {parsed:?}"
                );
            } else {
                assert_eq!(
                    status, 400,
                    "case {case:?} on {operation}: expected the filter to be refused, got \
                     {status} with {parsed:?}"
                );
                let message = error_message(&parsed);
                let expected = format!("Invalid filter value {value} for filter key Status");
                assert_eq!(
                    message, expected,
                    "case {case:?} on {operation}: expected {expected:?}, got {message:?}"
                );
            }
        }
    }
}

/// RULE 8: a `Filters` list narrows by at most ONE filter per key — two filters over the one
/// property are two answers to the same question rather than two criteria — so a repeated key
/// is refused naming the key that was repeated, in both listings. A list carrying one filter
/// per key the type declares is served.
#[tokio::test]
async fn a_filter_list_takes_each_key_once() {
    let (router, engine) = service();
    seed_inventory(&engine);

    /// One filter, as a request carries it.
    fn filter(key: &str, value: &str) -> Value {
        json!({"key": key, "value": value})
    }

    // (case, the filters, the key the refusal must name) — one row per shape of repetition:
    // a key twice over, a repeat beside another key, a repeat separated by another key, and
    // the same key three times, over three of the keys a listing takes.
    let rows: Vec<(&str, Value, &str)> = vec![
        (
            "the same status filter twice",
            json!([filter("Status", "Success"), filter("Status", "Pending")]),
            "Status",
        ),
        (
            "a repeat beside another key",
            json!([
                filter("DocumentName", AGENT),
                filter("Status", "Success"),
                filter("Status", "Success"),
            ]),
            "Status",
        ),
        (
            "a repeat separated by another key",
            json!([
                filter("DocumentName", AGENT),
                filter("Status", "Success"),
                filter("DocumentName", SHELL),
            ]),
            "DocumentName",
        ),
        (
            "the same key three times",
            json!([
                filter("InvokedAfter", "2024-01-01T00:00:00Z"),
                filter("InvokedAfter", "2024-01-02T00:00:00Z"),
                filter("InvokedAfter", "2024-01-03T00:00:00Z"),
            ]),
            "InvokedAfter",
        ),
    ];

    for (case, filters, repeated) in rows {
        for operation in ["ListCommands", "ListCommandInvocations"] {
            let (status, parsed) = call(&router, operation, &json!({"Filters": filters})).await;
            assert_eq!(
                status, 400,
                "case {case:?} on {operation}: expected HTTP 400, got {status} with {parsed:?}"
            );
            assert_eq!(
                error_code(&parsed),
                "ValidationException",
                "case {case:?} on {operation}: expected ValidationException, got {parsed:?}"
            );
            let message = error_message(&parsed);
            // The sentence is the service's one statement of this refusal, which the
            // managed-node describe is held to as well, so the case reads it from there
            // rather than spelling a second copy.
            let expected = duplicate_filter_key_rejection([repeated, repeated])
                .expect("a key named twice is refused");
            assert_eq!(
                message, expected,
                "case {case:?} on {operation}: expected {expected:?}, got {message:?}"
            );
        }
    }

    // One filter per key the type declares, which is the longest list a listing takes: served
    // by both reads.
    let every_key = json!([
        filter("InvokedAfter", "2024-01-01T00:00:00Z"),
        filter("InvokedBefore", "2034-01-01T00:00:00Z"),
        filter("Status", "Success"),
        filter("ExecutionStage", "Complete"),
        filter("DocumentName", AGENT),
        filter("CommandId", UNKNOWN_COMMAND),
        filter("InstanceId", LINUX),
    ]);
    for operation in ["ListCommands", "ListCommandInvocations"] {
        let (status, parsed) = call(&router, operation, &json!({"Filters": every_key})).await;
        assert_eq!(
            status, 200,
            "case \"one filter per key\" on {operation}: expected the listing to be served, \
             got {status} with {parsed:?}"
        );
    }
}
