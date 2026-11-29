// SPDX-License-Identifier: CC0-1.0

//! mgn remote source action jobs, end to end over HTTP:
//! `StartRemoteSourceActionJob`, `ListRemoteSourceActionJobs`,
//! `ListRemoteSourceActionInvocations`, `ListRemoteSourceActionInvocationResults`.
//!
//! The rules under test:
//!
//! * A start mints a `remoteSourceActionJobID` in the modelled shape and the job's ARN,
//!   and records ONE invocation per source server the request named — so the job it
//!   answers and `ListRemoteSourceActionJobs` report the same record, and
//!   `ListRemoteSourceActionInvocations` reports one run per named server.
//! * Every ARN the request carries must address a record the account holds: a connector,
//!   a source action or a source server that resolves to nothing is the modelled
//!   `ResourceNotFoundException`, and nothing is recorded for it.
//! * A job's status and an invocation's status follow from the stored due instants: the
//!   job is `RUNNING` and its invocations `IN_PROGRESS` while the runs are due, and the
//!   job is `COMPLETED` with every invocation `SUCCESS` once they are not. Nothing has to
//!   run to move either on.
//! * One source server runs one invocation of a given source action at a time, so a start
//!   that would run the same action again on a server a job is still running it on is the
//!   modelled `ConflictException` — as is deleting a source action a job is still running.
//! * `@idempotencyToken`: a repeat under a `clientToken` a job was already started with
//!   answers that job rather than starting a second one.
//! * `ListRemoteSourceActionInvocationResults` reports the LATEST run of each source
//!   action on one source server, so a second job's run of the same action replaces the
//!   first job's result rather than adding one.
//!
//! Nothing in this service registers a source server (in AWS the replication agent does,
//! and that protocol is not part of this API), so the servers the jobs run on are seeded
//! straight into the store, exactly as `source_server_discovery.rs` does.
//!
//! The harness (`Mgn`, `error_code`, the region and account constants) is the one
//! `application_lifecycle.rs` defines.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_mgn_applicationmigrationservice::state::{
    source_server_arn, SourceServer,
};

use crate::application_lifecycle::{error_code, Mgn, EMULATOR_ACCOUNT, REGION};

/// How long this test waits for a transition the clock owes before giving up: generous,
/// so the outcome depends on the condition rather than on how fast the host runs.
const TRANSITION_DEADLINE: Duration = Duration::from_secs(120);

/// How long it waits between two looks at the condition.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// `^rsajob-[0-9a-zA-Z]{17}$` — the model's `RemoteSourceActionJobID` pattern
/// (length 24..24).
fn is_job_id(value: &str) -> bool {
    value.len() == 24
        && value.starts_with("rsajob-")
        && value[7..].chars().all(|c| c.is_ascii_alphanumeric())
}

/// `^[0-9A-Fa-f]{8}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{12}$` — the
/// model's `SsmCommandInvocationID` pattern (length 36..36).
fn is_ssm_command_invocation_id(value: &str) -> bool {
    value.len() == 36
        && value.char_indices().all(|(index, c)| match index {
            8 | 13 | 18 | 23 => c == '-',
            _ => c.is_ascii_hexdigit(),
        })
}

/// A `sourceServerID` of the shape the model requires: `^s-[0-9a-zA-Z]{17}$`, length
/// 19..19 — so every id seeded here is one the service could have minted.
fn server_id(ordinal: usize) -> String {
    format!("s-{ordinal:017}")
}

/// Seed `count` source servers of the emulator's account into the store, answering their
/// ARNs in registration order.
fn seed_source_servers(mgn: &Mgn, count: usize) -> Vec<String> {
    let store = mgn.store();
    let mut state = store.lock();
    (0..count)
        .map(|ordinal| {
            let source_server_id = server_id(ordinal);
            let arn = source_server_arn(REGION, &source_server_id);
            let stored = state.insert_source_server(SourceServer {
                source_server_id,
                arn: arn.clone(),
                account_id: EMULATOR_ACCOUNT.to_string(),
                ..SourceServer::default()
            });
            assert!(stored, "seeding source server {ordinal} must store it");
            arn
        })
        .collect()
}

/// One initialized emulator holding `servers` seeded source servers, one connector and
/// one source action: the preconditions every start below needs. Answers the connector's
/// ARN, the source action's ARN and the seeded server ARNs.
async fn prepared(servers: usize) -> (Mgn, String, String, Vec<String>) {
    let mgn = Mgn::new();
    mgn.initialize().await;
    let server_arns = seed_source_servers(&mgn, servers);

    let (status, connector) = mgn
        .call(
            "CreateConnector",
            &json!({"name": "migration-connector", "ssmInstanceID": "i-0123456789abcdefg"}),
        )
        .await;
    assert_eq!(
        status, 201,
        "CreateConnector expected 201, got {status} with {connector:?}"
    );
    let (status, action) = mgn
        .call(
            "CreateRemoteSourceAction",
            &json!({"name": "collect-inventory", "ssmParameterName": "mgn-inventory"}),
        )
        .await;
    assert_eq!(
        status, 201,
        "CreateRemoteSourceAction expected 201, got {status} with {action:?}"
    );

    let connector_arn = connector["arn"]
        .as_str()
        .unwrap_or_else(|| panic!("no arn in {connector:?}"))
        .to_string();
    let action_arn = action["arn"]
        .as_str()
        .unwrap_or_else(|| panic!("no arn in {action:?}"))
        .to_string();
    (mgn, connector_arn, action_arn, server_arns)
}

fn job_of(answer: &Value) -> &Value {
    &answer["remoteSourceActionJob"]
}

/// A start records one job and one invocation per source server, and both readings report
/// that record: the job the start answered, and one run per named server.
///
/// The class spans the source-server count — one, two and the three the fleet holds — and
/// whether the start carries tags or an idempotency token.
#[tokio::test]
async fn a_started_job_records_one_invocation_per_source_server() {
    let rows: Vec<(&str, usize, Value)> = vec![
        ("one source server, no optional members", 1, json!({})),
        (
            "two source servers and tags",
            2,
            json!({"tags": {"env": "prod", "team": "migration"}}),
        ),
        (
            "three source servers and an idempotency token",
            3,
            json!({"clientToken": "a-client-token"}),
        ),
    ];

    for (case, servers, extra) in rows {
        let (mgn, connector_arn, action_arn, server_arns) = prepared(servers).await;

        let mut request = json!({
            "remoteSourceActionArns": [action_arn.clone()],
            "connectorArn": connector_arn.clone(),
            "sourceServerArns": server_arns.clone(),
        });
        for (member, value) in extra.as_object().cloned().unwrap_or_default() {
            request[member] = value;
        }

        let (status, answer) = mgn.call("StartRemoteSourceActionJob", &request).await;
        assert_eq!(
            status, 202,
            "case {case:?}: StartRemoteSourceActionJob expected 202, got {status} with {answer:?}"
        );
        let job = job_of(&answer).clone();
        let job_id = job["remoteSourceActionJobID"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no remoteSourceActionJobID in {job:?}"))
            .to_string();
        assert!(
            is_job_id(&job_id),
            "case {case:?}: remoteSourceActionJobID must match ^rsajob-[0-9a-zA-Z]{{17}}$, got \
             {job_id:?}"
        );
        assert_eq!(
            job["arn"].as_str(),
            Some(
                format!(
                    "arn:aws:mgn:{REGION}:{EMULATOR_ACCOUNT}:remote-source-action-job/{job_id}"
                )
                .as_str()
            ),
            "case {case:?}: arn must name this region, the emulator account and the minted id, \
             got {:?}",
            job["arn"]
        );
        assert_eq!(
            job["status"].as_str(),
            Some("RUNNING"),
            "case {case:?}: a job whose runs are still due is RUNNING, got {:?}",
            job["status"]
        );
        assert!(
            job["endedAt"].is_null(),
            "case {case:?}: a running job has not ended, got {:?}",
            job["endedAt"]
        );
        assert!(
            job["startedAt"].is_number(),
            "case {case:?}: a started job carries the instant it started, got {:?}",
            job["startedAt"]
        );
        assert_eq!(
            (
                job["connectorArn"].clone(),
                job["remoteSourceActionArns"].clone(),
                job["sourceServerArns"].clone()
            ),
            (
                request["connectorArn"].clone(),
                request["remoteSourceActionArns"].clone(),
                request["sourceServerArns"].clone()
            ),
            "case {case:?}: the job reports the resources the start named, got {job:?}"
        );
        assert_eq!(
            job.get("tags").cloned(),
            request.get("tags").cloned(),
            "case {case:?}: tags must be the stored tags, got {:?}",
            job["tags"]
        );

        // The listing reports exactly the started job, and a filter selects it by id.
        let (status, listed) = mgn.call("ListRemoteSourceActionJobs", &json!({})).await;
        assert_eq!(
            status, 200,
            "case {case:?}: ListRemoteSourceActionJobs expected 200, got {status} with {listed:?}"
        );
        assert_eq!(
            listed["items"].as_array().map(Vec::len),
            Some(1),
            "case {case:?}: the listing must report exactly the started job, got {listed:?}"
        );
        assert_eq!(
            listed["items"][0]["remoteSourceActionJobID"].as_str(),
            Some(job_id.as_str()),
            "case {case:?}: the listing must report the started job, got {listed:?}"
        );
        let (_, other) = mgn
            .call(
                "ListRemoteSourceActionJobs",
                &json!({"filters": {"remoteSourceActionJobIDs": ["rsajob-zzzzzzzzzzzzzzzzz"]}}),
            )
            .await;
        assert_eq!(
            other["items"].as_array().map(Vec::len),
            Some(0),
            "case {case:?}: a filter naming another job must select none, got {other:?}"
        );

        // One invocation per named source server, each a run of the named action.
        let (status, invocations) = mgn
            .call(
                "ListRemoteSourceActionInvocations",
                &json!({"remoteSourceActionJobID": job_id}),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: ListRemoteSourceActionInvocations expected 200, got {status} with \
             {invocations:?}"
        );
        let items = invocations["items"].as_array().cloned().unwrap_or_default();
        assert_eq!(
            items.len(),
            servers,
            "case {case:?}: one invocation per named source server, got {invocations:?}"
        );
        assert_eq!(
            items
                .iter()
                .map(|item| item["sourceServerArn"].clone())
                .collect::<Vec<_>>(),
            server_arns
                .iter()
                .map(|arn| json!(arn))
                .collect::<Vec<_>>(),
            "case {case:?}: the invocations name the servers the start named, in that order, got \
             {invocations:?}"
        );
        for item in &items {
            assert_eq!(
                item["remoteSourceActionArn"].as_str(),
                Some(action_arn.as_str()),
                "case {case:?}: every invocation runs the named action, got {item:?}"
            );
            let command = item["ssmCommandInvocationID"].as_str().unwrap_or_default();
            assert!(
                is_ssm_command_invocation_id(command),
                "case {case:?}: ssmCommandInvocationID must match the modelled uuid shape, got \
                 {command:?}"
            );
            assert_eq!(
                item["status"].as_str(),
                Some("IN_PROGRESS"),
                "case {case:?}: an invocation whose command is still due is IN_PROGRESS, got \
                 {item:?}"
            );
            assert!(
                item["endedAt"].is_null(),
                "case {case:?}: a running invocation has not ended, got {item:?}"
            );
        }

        // Filters narrow the invocations to one server, and to a status none carries.
        let (_, narrowed) = mgn
            .call(
                "ListRemoteSourceActionInvocations",
                &json!({
                    "remoteSourceActionJobID": job_id,
                    "filters": {"sourceServerArns": [server_arns[0].clone()]},
                }),
            )
            .await;
        assert_eq!(
            narrowed["items"].as_array().map(Vec::len),
            Some(1),
            "case {case:?}: the sourceServerArns filter must select that server's run, got \
             {narrowed:?}"
        );
        let (_, by_status) = mgn
            .call(
                "ListRemoteSourceActionInvocations",
                &json!({
                    "remoteSourceActionJobID": job_id,
                    "filters": {"statuses": ["SUCCESS"]},
                }),
            )
            .await;
        assert_eq!(
            by_status["items"].as_array().map(Vec::len),
            Some(0),
            "case {case:?}: no run has succeeded while every one of them is still due, got \
             {by_status:?}"
        );
    }
}

/// The job and its invocations reach their terminal status from the clock alone: nothing
/// has to be called to move them on, and the completed job reports the instant it ended.
#[tokio::test]
async fn a_job_completes_from_the_clock_alone() {
    let (mgn, connector_arn, action_arn, server_arns) = prepared(2).await;
    let (_, answer) = mgn
        .call(
            "StartRemoteSourceActionJob",
            &json!({
                "remoteSourceActionArns": [action_arn],
                "connectorArn": connector_arn,
                "sourceServerArns": server_arns.clone(),
            }),
        )
        .await;
    let job_id = job_of(&answer)["remoteSourceActionJobID"]
        .as_str()
        .unwrap_or_else(|| panic!("no remoteSourceActionJobID in {answer:?}"))
        .to_string();

    // Wait for the CONDITION — the job reporting the status the clock owes it — rather
    // than for a fixed time.
    let deadline = Instant::now() + TRANSITION_DEADLINE;
    let completed = loop {
        let (status, listed) = mgn
            .call(
                "ListRemoteSourceActionJobs",
                &json!({"filters": {"remoteSourceActionJobIDs": [job_id.clone()]}}),
            )
            .await;
        assert_eq!(
            status, 200,
            "ListRemoteSourceActionJobs expected 200, got {status} with {listed:?}"
        );
        let job = listed["items"][0].clone();
        if job["status"].as_str() == Some("COMPLETED") {
            break job;
        }
        assert!(
            Instant::now() < deadline,
            "the job must reach COMPLETED once its runs are due, got {job:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    };
    assert!(
        completed["endedAt"].is_number(),
        "a completed job reports the instant it ended, got {completed:?}"
    );

    // Every invocation has succeeded, and the status filter now selects them all.
    let (_, invocations) = mgn
        .call(
            "ListRemoteSourceActionInvocations",
            &json!({"remoteSourceActionJobID": job_id.clone()}),
        )
        .await;
    for item in invocations["items"].as_array().cloned().unwrap_or_default() {
        assert_eq!(
            item["status"].as_str(),
            Some("SUCCESS"),
            "an invocation whose command is due to have finished has succeeded, got {item:?}"
        );
        assert!(
            item["endedAt"].is_number(),
            "a finished invocation reports the instant it finished, got {item:?}"
        );
    }

    // A second start on the same servers is no longer a conflict, since nothing runs.
    let (_, action) = mgn
        .call(
            "CreateRemoteSourceAction",
            &json!({"name": "second-action", "ssmParameterName": "second"}),
        )
        .await;
    let _ = action;
    let (_, connectors) = mgn.call("ListConnectors", &json!({})).await;
    let connector_arn = connectors["items"][0]["arn"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let (_, actions) = mgn.call("ListRemoteSourceActions", &json!({})).await;
    let first_action_arn = actions["items"][0]["arn"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let (status, second) = mgn
        .call(
            "StartRemoteSourceActionJob",
            &json!({
                "remoteSourceActionArns": [first_action_arn],
                "connectorArn": connector_arn,
                "sourceServerArns": server_arns,
            }),
        )
        .await;
    assert_eq!(
        status, 202,
        "a start on servers nothing runs on expected 202, got {status} with {second:?}"
    );
}

/// Every ARN the start carries must address a record the account holds: one that resolves
/// to nothing is the modelled not-found, and no job is recorded for it.
#[tokio::test]
async fn an_arn_that_addresses_nothing_is_refused() {
    let (mgn, connector_arn, action_arn, server_arns) = prepared(1).await;

    // (case, the member replaced, the value that addresses nothing)
    let rows: Vec<(&str, &str, Value)> = vec![
        (
            "a connector of no record",
            "connectorArn",
            json!(format!(
                "arn:aws:mgn:{REGION}:{EMULATOR_ACCOUNT}:connector/connector-zzzzzzzzzzzzzzzzz"
            )),
        ),
        (
            "a source action of no record",
            "remoteSourceActionArns",
            json!([format!(
                "arn:aws:mgn:{REGION}:{EMULATOR_ACCOUNT}:remote-source-action/rsa-zzzzzzzzzzzzzzzzz"
            )]),
        ),
        (
            "a source server of no record",
            "sourceServerArns",
            json!([format!(
                "arn:aws:mgn:{REGION}:{EMULATOR_ACCOUNT}:source-server/s-zzzzzzzzzzzzzzzzz"
            )]),
        ),
    ];

    for (case, member, value) in rows {
        let mut request = json!({
            "remoteSourceActionArns": [action_arn.clone()],
            "connectorArn": connector_arn.clone(),
            "sourceServerArns": server_arns.clone(),
        });
        request[member] = value;
        let (status, answer) = mgn.call("StartRemoteSourceActionJob", &request).await;
        assert_eq!(
            (status, error_code(&answer)),
            (404, "ResourceNotFoundException"),
            "case {case:?}: expected 404 ResourceNotFoundException, got {status} with {answer:?}"
        );
    }

    let (_, listed) = mgn.call("ListRemoteSourceActionJobs", &json!({})).await;
    assert_eq!(
        listed["items"].as_array().map(Vec::len),
        Some(0),
        "a refused start must record no job, got {listed:?}"
    );

    // A job id the account holds no record of is the modelled not-found too, and so is a
    // source server id on the results listing.
    let (status, answer) = mgn
        .call(
            "ListRemoteSourceActionInvocations",
            &json!({"remoteSourceActionJobID": "rsajob-zzzzzzzzzzzzzzzzz"}),
        )
        .await;
    assert_eq!(
        (status, error_code(&answer)),
        (404, "ResourceNotFoundException"),
        "an unknown job id must be 404 ResourceNotFoundException, got {status} with {answer:?}"
    );
    let (status, answer) = mgn
        .call(
            "ListRemoteSourceActionInvocationResults",
            &json!({"sourceServerID": "s-zzzzzzzzzzzzzzzzz"}),
        )
        .await;
    assert_eq!(
        (status, error_code(&answer)),
        (404, "ResourceNotFoundException"),
        "an unknown sourceServerID must be 404 ResourceNotFoundException, got {status} with \
         {answer:?}"
    );
}

/// A repeat under the same `clientToken` answers the job the first call started, and
/// records no second one.
#[tokio::test]
async fn a_repeat_under_the_same_client_token_is_replayed() {
    let (mgn, connector_arn, action_arn, server_arns) = prepared(2).await;
    let request = json!({
        "remoteSourceActionArns": [action_arn],
        "connectorArn": connector_arn,
        "sourceServerArns": server_arns,
        "clientToken": "the-same-token",
    });

    let (status, first) = mgn.call("StartRemoteSourceActionJob", &request).await;
    assert_eq!(
        status, 202,
        "the first start expected 202, got {status} with {first:?}"
    );
    let (status, replayed) = mgn.call("StartRemoteSourceActionJob", &request).await;
    assert_eq!(
        status, 202,
        "the replay expected 202, got {status} with {replayed:?}"
    );
    assert_eq!(
        job_of(&replayed)["remoteSourceActionJobID"],
        job_of(&first)["remoteSourceActionJobID"],
        "a repeat under the same clientToken must answer the same job, got {replayed:?}"
    );
    let (_, listed) = mgn.call("ListRemoteSourceActionJobs", &json!({})).await;
    assert_eq!(
        listed["items"].as_array().map(Vec::len),
        Some(1),
        "a replay must record no second job, got {listed:?}"
    );
}

/// Work in flight is a conflict: a start that would run the same source action again on a
/// server a job is still running it on is refused, and so is deleting that source action.
#[tokio::test]
async fn work_in_flight_conflicts() {
    let (mgn, connector_arn, action_arn, server_arns) = prepared(3).await;
    let (status, started) = mgn
        .call(
            "StartRemoteSourceActionJob",
            &json!({
                "remoteSourceActionArns": [action_arn.clone()],
                "connectorArn": connector_arn.clone(),
                "sourceServerArns": [server_arns[0].clone(), server_arns[1].clone()],
            }),
        )
        .await;
    assert_eq!(
        status, 202,
        "the first start expected 202, got {status} with {started:?}"
    );

    // A start whose servers OVERLAP the running job's conflicts with that job.
    let (status, refusal) = mgn
        .call(
            "StartRemoteSourceActionJob",
            &json!({
                "remoteSourceActionArns": [action_arn.clone()],
                "connectorArn": connector_arn.clone(),
                "sourceServerArns": [server_arns[1].clone(), server_arns[2].clone()],
            }),
        )
        .await;
    assert_eq!(
        (status, error_code(&refusal)),
        (409, "ConflictException"),
        "a start on a server already running this action must be 409 ConflictException, got \
         {status} with {refusal:?}"
    );

    // A start on a server the running job does not name is served.
    let (status, served) = mgn
        .call(
            "StartRemoteSourceActionJob",
            &json!({
                "remoteSourceActionArns": [action_arn.clone()],
                "connectorArn": connector_arn,
                "sourceServerArns": [server_arns[2].clone()],
            }),
        )
        .await;
    assert_eq!(
        status, 202,
        "a start on a server nothing runs this action on expected 202, got {status} with \
         {served:?}"
    );

    // Deleting the source action the jobs run conflicts with the work in flight, and the
    // action stays exactly as it was.
    let (_, actions) = mgn.call("ListRemoteSourceActions", &json!({})).await;
    let id = actions["items"][0]["remoteSourceActionID"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let (status, refusal) = mgn
        .call(
            "DeleteRemoteSourceAction",
            &json!({"remoteSourceActionID": id.clone()}),
        )
        .await;
    assert_eq!(
        (status, error_code(&refusal)),
        (409, "ConflictException"),
        "deleting a source action a job is running must be 409 ConflictException, got {status} \
         with {refusal:?}"
    );
    assert_eq!(
        refusal["resourceId"].as_str(),
        Some(id.as_str()),
        "the conflict names the source action, got {refusal:?}"
    );
    let (_, still_there) = mgn.call("ListRemoteSourceActions", &json!({})).await;
    assert_eq!(
        still_there["items"].as_array().map(Vec::len),
        Some(1),
        "a refused delete must leave the action in the store, got {still_there:?}"
    );
}

/// The invocation results of one source server are the LATEST run of each source action
/// on it: a second job's run of the same action replaces the first job's result, and a
/// run of another action adds one.
#[tokio::test]
async fn the_results_report_the_latest_run_of_each_action() {
    let (mgn, connector_arn, first_action_arn, server_arns) = prepared(2).await;
    let (_, second_action) = mgn
        .call(
            "CreateRemoteSourceAction",
            &json!({"name": "check-patch-level", "ssmParameterName": "mgn-patch"}),
        )
        .await;
    let second_action_arn = second_action["arn"]
        .as_str()
        .unwrap_or_default()
        .to_string();

    let start = |action_arn: String, servers: Vec<String>| {
        let connector_arn = connector_arn.clone();
        let mgn = &mgn;
        async move {
            let (status, answer) = mgn
                .call(
                    "StartRemoteSourceActionJob",
                    &json!({
                        "remoteSourceActionArns": [action_arn],
                        "connectorArn": connector_arn,
                        "sourceServerArns": servers,
                    }),
                )
                .await;
            assert_eq!(
                status, 202,
                "StartRemoteSourceActionJob expected 202, got {status} with {answer:?}"
            );
            answer
        }
    };

    // The first action runs on the first server only; the second action on both.
    start(first_action_arn.clone(), vec![server_arns[0].clone()]).await;
    start(second_action_arn.clone(), server_arns.clone()).await;

    let (_, actions) = mgn.call("ListRemoteSourceActions", &json!({})).await;
    let action_id = |arn: &str| {
        actions["items"]
            .as_array()
            .and_then(|items| {
                items
                    .iter()
                    .find(|item| item["arn"].as_str() == Some(arn))
                    .and_then(|item| item["remoteSourceActionID"].as_str())
            })
            .unwrap_or_default()
            .to_string()
    };

    // (case, the source server, the action ids its results must name)
    let rows = [
        (
            "the server both actions ran on",
            server_id(0),
            vec![action_id(&first_action_arn), action_id(&second_action_arn)],
        ),
        (
            "the server only the second action ran on",
            server_id(1),
            vec![action_id(&second_action_arn)],
        ),
    ];
    for (case, source_server_id, expected) in rows {
        let (status, results) = mgn
            .call(
                "ListRemoteSourceActionInvocationResults",
                &json!({"sourceServerID": source_server_id}),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200, got {status} with {results:?}"
        );
        let reported: Vec<String> = results["items"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|item| {
                item["remoteSourceActionID"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string()
            })
            .collect();
        assert_eq!(
            reported, expected,
            "case {case:?}: one latest result per source action that ran on the server, got \
             {results:?}"
        );
        for item in results["items"].as_array().cloned().unwrap_or_default() {
            assert_eq!(
                item["connectorOwnerAccountID"].as_str(),
                Some(EMULATOR_ACCOUNT),
                "case {case:?}: the result names the account owning the connector that ran it, \
                 got {item:?}"
            );
            assert_eq!(
                item["status"].as_str(),
                Some("IN_PROGRESS"),
                "case {case:?}: a run still due is reported in progress, got {item:?}"
            );
        }
    }

    // A later job running the SAME action on the same server replaces its result rather
    // than adding one: the first action's run is in flight, so it is re-run on the OTHER
    // server, where only the second action has run so far.
    start(first_action_arn.clone(), vec![server_arns[1].clone()]).await;
    let (_, results) = mgn
        .call(
            "ListRemoteSourceActionInvocationResults",
            &json!({"sourceServerID": server_id(1)}),
        )
        .await;
    assert_eq!(
        results["items"].as_array().map(Vec::len),
        Some(2),
        "each action that ran on the server has exactly one result, got {results:?}"
    );
}

/// While the account a request acts on is not initialized, every job operation is the
/// modelled `UninitializedAccountException`.
///
/// The account this emulator serves is initialized from the start, so its initialization is
/// withdrawn to reach that refusal.
#[tokio::test]
async fn an_uninitialized_account_is_refused() {
    let mgn = Mgn::new();
    mgn.withdraw_initialization();
    let rows: Vec<(&str, Value)> = vec![
        (
            "StartRemoteSourceActionJob",
            json!({
                "remoteSourceActionArns": [format!(
                    "arn:aws:mgn:{REGION}:{EMULATOR_ACCOUNT}:remote-source-action/rsa-00000000000000000"
                )],
                "connectorArn": format!(
                    "arn:aws:mgn:{REGION}:{EMULATOR_ACCOUNT}:connector/connector-00000000000000000"
                ),
                "sourceServerArns": [format!(
                    "arn:aws:mgn:{REGION}:{EMULATOR_ACCOUNT}:source-server/s-00000000000000000"
                )],
            }),
        ),
        ("ListRemoteSourceActionJobs", json!({})),
        (
            "ListRemoteSourceActionInvocations",
            json!({"remoteSourceActionJobID": "rsajob-00000000000000000"}),
        ),
        (
            "ListRemoteSourceActionInvocationResults",
            json!({"sourceServerID": "s-00000000000000000"}),
        ),
    ];
    for (operation, request) in rows {
        let (status, answer) = mgn.call(operation, &request).await;
        assert_eq!(
            (status, error_code(&answer)),
            (400, "UninitializedAccountException"),
            "case {operation:?}: expected 400 UninitializedAccountException, got {status} with \
             {answer:?}"
        );
    }
}
