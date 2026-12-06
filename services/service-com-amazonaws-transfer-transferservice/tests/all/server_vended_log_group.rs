// SPDX-License-Identifier: CC0-1.0

//! The CloudWatch Logs log groups a logging configuration of this service names: the one a
//! server's `LoggingRole` makes this service PROVISION, and the one a structured logging
//! destination has to RESOLVE to.
//!
//! The first rule under test: a server whose configuration names a `LoggingRole` publishes to
//! the SERVICE-managed log group named after it — the service's logging prefix followed
//! by that server's own `ServerId` — so the write that configures the role creates that
//! group in CloudWatch Logs, and a client reading the group list finds exactly it. A
//! server configured with no logging role provisions none: there is nothing publishing
//! to a managed destination.
//!
//! What pins the NAME is the group it has to name: CloudWatch Logs' own `LogGroupName` is
//! 1..512 characters matching `^[\.\-_/#A-Za-z0-9]+$`
//! (`smithy_query(query="shape",shape="LogGroupName",model_path="services/service-com-\
//! amazonaws-cloudwatchlogs-logs-20140328/smithy-model/com-amazonaws-cloudwatchlogs-\
//! logs-20140328.json")`), and the server part of it is a `ServerId`, modelled
//! `len 19..19` with pattern `^s-([0-9a-f]{17})$`.
//!
//! The rows span what the rule generalises over: whether the role is configured by the
//! create or by a later update, the empty value that configures NO role, how many
//! servers an account holds at once (each gets its own group, and no two share one), and
//! a repeated write of the same configuration (which adopts the one group rather than
//! creating a second).
//!
//! The group is read back through CloudWatch Logs' own `DescribeLogGroups` — the service
//! that OWNS it, mounted beside this one by the shared [`crate::harness`] — so what is
//! asserted is a group that exists for a client, not a name this service remembers.
//!
//! The second rule, the other direction of the same relationship: a write that names a
//! `StructuredLogDestinations` entry resolves the log group that ARN names against
//! CloudWatch Logs before it mints or stores anything, because the member's documentation
//! requires "the ARN for an existing log group" — so the request is refused with the
//! modelled `InvalidRequestException` (HTTP 400) and leaves nothing behind while that
//! service holds no such group, and the byte-identical request succeeds, and reads back
//! unchanged, once the group exists. The rows span what that rule generalises over: the
//! log-group name (each form `LogGroupName` admits, including the shortest), whether the
//! destination ARN carries the documented trailing segment, and which write names it
//! (`CreateWorkflow`, `CreateServer`, `UpdateServer`).

use serde_json::{json, Value};

use crate::harness::{member_of, Answer, Emulator, ACCOUNT, REGION};

/// The prefix the service-managed log group of a server carries, as a client builds it.
const LOG_GROUP_PREFIX: &str = "/aws/transfer/";

/// The bound `LogGroupName` places on the name the group is created under.
const MAX_LOG_GROUP_NAME_LEN: usize = 512;

/// A logging role ARN satisfying `NullableRole`'s modelled pattern
/// `^(|arn:.*role/\S+)$`.
const LOGGING_ROLE: &str = "arn:aws:iam::000000000000:role/transfer-logs";

/// A second one, so a row that re-configures the role changes its value too.
const OTHER_LOGGING_ROLE: &str = "arn:aws:iam::000000000000:role/transfer-logs-2";

/// The service-managed group name a client expects for `server_id`.
fn expected_group(server_id: &str) -> String {
    format!("{LOG_GROUP_PREFIX}{server_id}")
}

/// Whether `character` may appear in a `LogGroupName`: its pattern is
/// `^[\.\-_/#A-Za-z0-9]+$`.
fn is_log_group_character(character: char) -> bool {
    character.is_ascii_alphanumeric() || matches!(character, '.' | '-' | '_' | '/' | '#')
}

/// The `logGroupName`s CloudWatch Logs reports under `prefix`, read through its own
/// `DescribeLogGroups`.
async fn log_groups_under(emulator: &Emulator, case: &str, prefix: &str) -> Vec<String> {
    let answer = emulator
        .call_service(
            REGION,
            "logs",
            "Logs_20140328.DescribeLogGroups",
            json!({"logGroupNamePrefix": prefix}),
        )
        .await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: expected DescribeLogGroups 200, got {} with body {}",
        answer.status, answer.body
    );
    answer
        .get("logGroups")
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|group| {
            group
                .get("logGroupName")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .collect()
}

/// Assert `name` is a name CloudWatch Logs admits for a log group.
fn assert_admissible_name(case: &str, name: &str) {
    assert!(
        !name.is_empty() && name.chars().count() <= MAX_LOG_GROUP_NAME_LEN,
        "case {case:?}: the group name must be 1..{MAX_LOG_GROUP_NAME_LEN} characters, \
         got {} in {name:?}",
        name.chars().count()
    );
    assert!(
        name.chars().all(is_log_group_character),
        "case {case:?}: the group name must match LogGroupName's pattern, got {name:?}"
    );
}

/// RULE: the group named after a server exists exactly when that server has a logging
/// role configured, whichever write configured it.
#[tokio::test]
async fn a_logging_role_provisions_the_group_named_after_the_server() {
    let emulator = Emulator::with_logs();

    // The group the structured-destination row below declares its logs go to. A
    // structured destination has to name a group CloudWatch Logs holds (the second rule
    // this suite asserts), so the account creates it before the row names it.
    let declared_group = "declared";
    create_log_group(
        &emulator,
        "the group a structured destination declares",
        declared_group,
    )
    .await;

    // (case, CreateServer request, UpdateServer requests applied in order, whether the
    // server ends up with a logging role configured)
    let cases: Vec<(&str, Value, Vec<Value>, bool)> = vec![
        (
            "no logging member at all: nothing publishes to a managed group",
            json!({}),
            vec![],
            false,
        ),
        (
            // `NullableRole`'s pattern admits the empty string for exactly this purpose.
            "an empty LoggingRole configures no role",
            json!({"LoggingRole": ""}),
            vec![],
            false,
        ),
        (
            "a structured destination alone: the server declares its own group",
            json!({
                "StructuredLogDestinations": [destination_arn(declared_group)],
            }),
            vec![],
            false,
        ),
        (
            "the create configures the role",
            json!({"LoggingRole": LOGGING_ROLE}),
            vec![],
            true,
        ),
        (
            "an update configures the role on a server created without one",
            json!({}),
            vec![json!({"LoggingRole": LOGGING_ROLE})],
            true,
        ),
        (
            "an update replaces the role the create configured",
            json!({"LoggingRole": LOGGING_ROLE}),
            vec![json!({"LoggingRole": OTHER_LOGGING_ROLE})],
            true,
        ),
        (
            "an update that configures the same role again adopts the one group",
            json!({"LoggingRole": LOGGING_ROLE}),
            vec![
                json!({"LoggingRole": LOGGING_ROLE}),
                json!({"LoggingRole": LOGGING_ROLE}),
            ],
            true,
        ),
        (
            // Clearing the role leaves the logs already in the group where they are.
            "an update clears the role the create configured",
            json!({"LoggingRole": LOGGING_ROLE}),
            vec![json!({"LoggingRole": ""})],
            true,
        ),
        (
            "an update that names no logging member provisions nothing",
            json!({}),
            vec![json!({"PreAuthenticationLoginBanner": "unrelated"})],
            false,
        ),
    ];

    for (case, create, updates, expects_group) in cases {
        let server_id = emulator.create_server(create).await;
        for update in updates {
            let mut request = update;
            request
                .as_object_mut()
                .expect("an update request object")
                .insert("ServerId".to_string(), json!(&server_id));
            let answer = emulator.call("UpdateServer", request).await;
            assert_eq!(
                answer.status, 200,
                "case {case:?}: expected UpdateServer 200, got {} with body {}",
                answer.status, answer.body
            );
        }

        let group = expected_group(&server_id);
        assert_admissible_name(case, &group);
        let reported = log_groups_under(&emulator, case, &group).await;
        let expected: Vec<String> = if expects_group {
            vec![group.clone()]
        } else {
            Vec::new()
        };
        assert_eq!(
            reported, expected,
            "case {case:?}: expected DescribeLogGroups to report {expected:?} for \
             {server_id}, got {reported:?}"
        );
    }
}

/// RULE (the same one, over the group SET): every server with a logging role has a group
/// of its OWN, and the groups under the prefix are exactly those servers' — no server
/// without a role contributes one, and no two servers share a group.
#[tokio::test]
async fn each_logging_server_gets_its_own_group_and_no_other_group_appears() {
    let emulator = Emulator::with_logs();
    let case = "four servers, three of which log to the managed destination";

    let mut expected: Vec<String> = Vec::new();
    for request in [
        json!({"LoggingRole": LOGGING_ROLE}),
        json!({"LoggingRole": OTHER_LOGGING_ROLE}),
        json!({}),
        json!({"LoggingRole": LOGGING_ROLE, "Protocols": ["SFTP"]}),
    ] {
        let logs = request.get("LoggingRole").is_some();
        let server_id = emulator.create_server(request).await;
        if logs {
            expected.push(expected_group(&server_id));
        }
    }
    expected.sort();

    let mut reported = log_groups_under(&emulator, case, LOG_GROUP_PREFIX).await;
    reported.sort();
    assert_eq!(
        reported, expected,
        "case {case:?}: expected the groups under {LOG_GROUP_PREFIX:?} to be exactly \
         {expected:?}, got {reported:?}"
    );
    for group in &reported {
        assert_admissible_name(case, group);
    }
}

// ---------------------------------------------------------------------------
// The other direction: the group a STRUCTURED LOG DESTINATION names has to exist
// ---------------------------------------------------------------------------

/// The log-group names a destination may name, from CloudWatch Logs' own `LogGroupName`
/// (`len 1..512`, pattern `^[\.\-_/#A-Za-z0-9]+$`, cited in this suite's header): a plain
/// name, the path form the groups AWS services vend carry, one carrying every other
/// character the pattern admits, and the SHORTEST name it admits.
const DESTINATION_GROUPS: [(&str, &str); 4] = [
    ("a plain name", "transfer-structured-logs"),
    ("the path form", "/aws/transfer/structured"),
    ("the other characters the pattern admits", "logs.group_1#name"),
    ("the shortest name the pattern admits", "w"),
];

/// A destination ARN naming `group` in the form `StructuredLogDestinations`' model doc
/// states: `arn:partition:logs:region-name:amazon-account-id:log-group:log-group-name:*`.
fn destination_arn(group: &str) -> String {
    format!("arn:aws:logs:{REGION}:{ACCOUNT}:log-group:{group}:*")
}

/// The same ARN without the trailing segment: it names the same log group, so the same
/// resolution has to reach it.
fn destination_arn_without_suffix(group: &str) -> String {
    format!("arn:aws:logs:{REGION}:{ACCOUNT}:log-group:{group}")
}

/// The refusal text for a structured logging destination CloudWatch Logs holds no log
/// group for: the fixed sentence, with the destination the REQUEST carried as its one
/// variable part.
fn destination_not_found_message(destination: &str) -> String {
    format!("Unable to create logging. Log destination resource {destination} was not found")
}

/// Create the log group a destination names, through CloudWatch Logs' own
/// `CreateLogGroup` — the call the account makes before pointing a workflow or a server
/// at it.
async fn create_log_group(emulator: &Emulator, case: &str, name: &str) {
    let answer = emulator
        .call_service(
            REGION,
            "logs",
            "Logs_20140328.CreateLogGroup",
            json!({"logGroupName": name}),
        )
        .await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: expected CreateLogGroup 200 for {name:?}, got {} with body {}",
        answer.status, answer.body
    );
}

/// Assert `answer` is the refusal a write naming an unresolvable destination gets: HTTP
/// 400, the modelled `InvalidRequestException`, and the service's own text for the
/// condition naming the destination the request carried.
fn assert_destination_refused(case: &str, op: &str, answer: &Answer, destination: &str) {
    assert_eq!(
        (answer.status, answer.error_code().as_str()),
        (400, "InvalidRequestException"),
        "case {case:?}: expected {op} to answer 400 InvalidRequestException, got {} with \
         body {}",
        answer.status,
        answer.body
    );
    let expected = destination_not_found_message(destination);
    let actual = member_of(&answer.body, "Message")
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert_eq!(
        actual, expected,
        "case {case:?}: expected {op} to answer the Message {expected:?}, got {actual:?}"
    );
}

/// `WorkflowId` is modelled `len 19..19`, pattern `^w-([a-z0-9]{17})$`.
fn is_modelled_workflow_id(id: &str) -> bool {
    id.len() == 19
        && id.starts_with("w-")
        && id[2..].chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
}

/// A `CreateWorkflow` request whose one step satisfies every documented requirement, so
/// the only thing that can refuse it is the destination it logs to.
fn workflow_request(description: &str, destination: &str) -> Value {
    json!({
        "Description": description,
        "Steps": [{
            "Type": "TAG",
            "TagStepDetails": {
                "Name": "mark-upload",
                "SourceFileLocation": "${original.file}",
                "Tags": [{"Key": "stage", "Value": "received"}],
            },
        }],
        "StructuredLogDestinations": [destination],
    })
}

/// The `Description`s `ListWorkflows` reports for the workflows the store holds.
async fn listed_descriptions(emulator: &Emulator, case: &str) -> Vec<String> {
    let answer = emulator.call("ListWorkflows", json!({})).await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: expected ListWorkflows 200, got {} with body {}",
        answer.status, answer.body
    );
    answer
        .get("Workflows")
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|workflow| {
            member_of(workflow, "Description")
                .as_str()
                .unwrap_or_default()
                .to_string()
        })
        .collect()
}

/// The `StructuredLogDestinations` a described server reports, or `None` when the server
/// carries no structured logging configuration at all.
async fn described_server_destinations(
    emulator: &Emulator,
    case: &str,
    server_id: &str,
) -> Option<Vec<String>> {
    let answer = emulator
        .call("DescribeServer", json!({"ServerId": server_id}))
        .await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: expected DescribeServer 200, got {} with body {}",
        answer.status, answer.body
    );
    let server = answer.get("Server").clone();
    member_of(&server, "StructuredLogDestinations")
        .as_array()
        .map(|destinations| {
            destinations
                .iter()
                .map(|entry| entry.as_str().unwrap_or_default().to_string())
                .collect()
        })
}

/// RULE: `CreateWorkflow` resolves the log group each `StructuredLogDestinations` entry
/// names against CloudWatch Logs before it mints anything — so while that service holds
/// no such group the request is refused with the modelled `InvalidRequestException` and
/// NO workflow is created, and the byte-identical request succeeds once the group exists,
/// answering a modelled `WorkflowId` and reading the destination back unchanged.
///
/// Each row gets an emulator of its own, so the "before the group exists" half of every
/// row is asked of an account that really holds no such group.
#[tokio::test]
async fn a_workflow_destination_has_to_name_a_log_group_cloudwatch_logs_holds() {
    let description = "structured destination resolution";

    for (group_case, group) in DESTINATION_GROUPS {
        for (form, destination) in [
            ("the documented ARN form", destination_arn(group)),
            (
                "the ARN without the trailing segment",
                destination_arn_without_suffix(group),
            ),
        ] {
            let case = format!("{group_case}, {form}");
            let emulator = Emulator::with_logs();
            let request = workflow_request(description, &destination);

            let refused = emulator.call("CreateWorkflow", request.clone()).await;
            assert_destination_refused(&case, "CreateWorkflow", &refused, &destination);
            let listed = listed_descriptions(&emulator, &case).await;
            assert!(
                listed.is_empty(),
                "case {case:?}: expected the refused CreateWorkflow to leave no workflow \
                 behind, got the descriptions {listed:?}"
            );

            create_log_group(&emulator, &case, group).await;

            let created = emulator.call("CreateWorkflow", request.clone()).await;
            assert_eq!(
                created.status, 200,
                "case {case:?}: expected the identical CreateWorkflow to be served once \
                 the group exists, got {} with body {}",
                created.status, created.body
            );
            let workflow_id = created
                .get("WorkflowId")
                .as_str()
                .unwrap_or_default()
                .to_string();
            assert!(
                is_modelled_workflow_id(&workflow_id),
                "case {case:?}: expected a modelled WorkflowId, got {workflow_id:?}"
            );

            let described = emulator
                .call("DescribeWorkflow", json!({"WorkflowId": &workflow_id}))
                .await;
            assert_eq!(
                described.status, 200,
                "case {case:?}: expected DescribeWorkflow 200, got {} with body {}",
                described.status, described.body
            );
            let workflow = described.get("Workflow").clone();
            let read_back = member_of(&workflow, "StructuredLogDestinations").clone();
            assert_eq!(
                read_back,
                json!([&destination]),
                "case {case:?}: expected the destination read back unchanged, got \
                 {read_back}"
            );
        }
    }
}

/// RULE (the same one, through `CreateServer`): a server's structured logging destination
/// is resolved against CloudWatch Logs before the server is minted, so a destination that
/// service holds no group for creates no server at all, and the identical request is
/// served — and reads the destination back — once the group exists.
#[tokio::test]
async fn a_server_destination_has_to_name_a_log_group_cloudwatch_logs_holds() {
    for (group_case, group) in DESTINATION_GROUPS {
        let case = format!("{group_case}, created with the destination");
        let emulator = Emulator::with_logs();
        let destination = destination_arn(group);
        let request = json!({"StructuredLogDestinations": [&destination]});

        let refused = emulator.call("CreateServer", request.clone()).await;
        assert_destination_refused(&case, "CreateServer", &refused, &destination);
        let listed = emulator.call("ListServers", json!({})).await;
        assert_eq!(
            listed.status, 200,
            "case {case:?}: expected ListServers 200, got {} with body {}",
            listed.status, listed.body
        );
        let servers = listed.get("Servers").as_array().cloned().unwrap_or_default();
        assert!(
            servers.is_empty(),
            "case {case:?}: expected the refused CreateServer to leave no server behind, \
             got {servers:?}"
        );

        create_log_group(&emulator, &case, group).await;

        let created = emulator.call("CreateServer", request.clone()).await;
        assert_eq!(
            created.status, 200,
            "case {case:?}: expected the identical CreateServer to be served once the \
             group exists, got {} with body {}",
            created.status, created.body
        );
        let server_id = created
            .get("ServerId")
            .as_str()
            .unwrap_or_default()
            .to_string();
        let reported = described_server_destinations(&emulator, &case, &server_id).await;
        assert_eq!(
            reported,
            Some(vec![destination.clone()]),
            "case {case:?}: expected the destination read back unchanged, got {reported:?}"
        );
    }
}

/// RULE (the same one, through `UpdateServer`): an update that points a server at a log
/// group CloudWatch Logs holds none of is refused and writes NOTHING — the server keeps
/// the logging configuration it had — and the identical update is applied once the group
/// exists.
#[tokio::test]
async fn an_update_to_an_unresolvable_destination_leaves_the_server_as_it_was() {
    for (group_case, group) in DESTINATION_GROUPS {
        let case = format!("{group_case}, configured by an update");
        let emulator = Emulator::with_logs();
        // The ARN form the create path does not take, so the two server rules together
        // span both forms.
        let destination = destination_arn_without_suffix(group);
        let server_id = emulator.create_server(json!({})).await;
        let request = json!({
            "ServerId": &server_id,
            "StructuredLogDestinations": [&destination],
        });

        let refused = emulator.call("UpdateServer", request.clone()).await;
        assert_destination_refused(&case, "UpdateServer", &refused, &destination);
        let unchanged = described_server_destinations(&emulator, &case, &server_id).await;
        assert_eq!(
            unchanged, None,
            "case {case:?}: expected the refused UpdateServer to leave the server with no \
             structured logging configuration, got {unchanged:?}"
        );

        create_log_group(&emulator, &case, group).await;

        let updated = emulator.call("UpdateServer", request.clone()).await;
        assert_eq!(
            updated.status, 200,
            "case {case:?}: expected the identical UpdateServer to be served once the \
             group exists, got {} with body {}",
            updated.status, updated.body
        );
        let reported = described_server_destinations(&emulator, &case, &server_id).await;
        assert_eq!(
            reported,
            Some(vec![destination.clone()]),
            "case {case:?}: expected the destination read back unchanged, got {reported:?}"
        );
    }
}
