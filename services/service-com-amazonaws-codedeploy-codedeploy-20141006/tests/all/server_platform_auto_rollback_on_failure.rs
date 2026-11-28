// SPDX-License-Identifier: CC0-1.0

//! The AUTOMATIC ROLLBACK an EC2/on-premises (`Server`) deployment group performs when a
//! deployment of it FAILS, read the way a client reads it: the two deployment records, the
//! rollback's own instance target, and the bytes on the host through Systems Manager Run
//! Command.
//!
//! RULE under test: a deployment that fails on its host under an `AutoRollbackConfiguration`
//! that is enabled and names the `AutoRollbackEvent` for a deployment failure is followed by a
//! SEPARATE deployment the service creates — `creator` `codeDeployRollback`, not the client's
//! `user` — of the revision the group last deployed successfully; the two records are
//! cross-linked through `RollbackInfo` (the failed one names the rollback in
//! `rollbackDeploymentId`, the rollback names the failed one in
//! `rollbackTriggeringDeploymentId`), the rollback carries that revision's own `s3Location`,
//! and it is a deployment like any other — it reaches `Succeeded`, reports its own instance
//! target with a `Succeeded` `Install` event, and so the file that revision installs is the
//! one on the host again. A configuration that does NOT name that event leaves the failed
//! deployment with no rollback deployment at all, and the failed revision's bytes where they
//! are.
//!
//! The rows differ along what the rule generalises over: WHICH lifecycle event's hook fails
//! (any event after `Install`, so the failing revision's files are on the host when it does)
//! and WHETHER the group's rollback configuration names the deployment-failure event at all.
//! Each row is a test of its own, so none of them waits on another's host.
//!
//! A LAST test pins the other half of the rule: the rollback is the service's own deployment,
//! created when the failure is recorded and dispatched afterwards, so the state the failed
//! deployment left on the host outlasts the round trips a client needs to observe it and act
//! on it — reading a host means having a command delivered to the agent in its guest, and each
//! of those answers is owed a span of its own.
//!
//! The estate, the waits and the Run Command reader are
//! `server_platform_rollback_read_through_run_command.rs`'s: six services on ONE engine
//! (CodeDeploy, Amazon EC2, Amazon S3, Systems Manager, IAM and CloudWatch). That suite
//! asserts the ENDS of the sequence and the sibling
//! `server_platform_rollback_window_on_the_host.rs` the window in the middle of it; what this
//! one adds is the rollback RECORD a client reads the rollback from — its creator, both halves
//! of the cross-link, the revision it redeploys and its own instance target's lifecycle events
//! — beside the negative case no configuration asks a rollback of.
//!
//! Nothing here waits a fixed time: every span is a stored due instant — the launch reaching
//! `running`, the node registering, each deployment reaching its outcome, an invocation
//! finishing — so each step LOOKS AGAIN until the condition holds or a generous deadline
//! passes, and nothing asserts on elapsed time.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::server_platform_instance_deployments::{app_spec, bundle, element, events_of};
use crate::server_platform_rollback_read_through_run_command::{
    run_command, trust_policy, when_managed, when_running, when_terminal, Estate, AMI,
    EC2_API_VERSION, EC2_PRINCIPAL, IAM_API_VERSION, SSM_CORE_POLICY,
};

/// The service role every deployment group below carries; nothing here resolves it.
const SERVICE_ROLE: &str = "arn:aws:iam::123456789012:role/CodeDeployRole";

/// The program the host's guest runs when it comes up: the documented installation of the
/// CodeDeploy agent, which is what makes the readiness command below answer `active`.
const USER_DATA: &str = "#!/bin/bash\ndnf install -y codedeploy-agent\n\
                         systemctl enable --now codedeploy-agent\n";

/// The agent whose unit the gate in front of every EC2/on-premises deployment asks about.
const CODEDEPLOY_AGENT: &str = "codedeploy-agent";

/// Where both revisions of a row install their payload on the host.
const DESTINATION: &str = "/opt/auto-rollback";

/// What the revision that SUCCEEDS carries, and so what the rollback has to put back.
const MARKER_A: &str = "revision-a-payload";

/// What the revision that FAILS carries.
const MARKER_B: &str = "revision-b-payload";

/// The `DeploymentCreator` of a deployment the SERVICE created to roll another one back
/// (`smithy_query(query="shape",shape="DeploymentCreator")`: user | autoscaling |
/// codeDeployRollback | CodeDeploy | CodeDeployAutoUpdate | CloudFormation |
/// CloudFormationRollback).
const CREATOR_ROLLBACK: &str = "codeDeployRollback";

/// The `DeploymentCreator` of a deployment a CLIENT created, which is what each row's own two
/// deployments carry and what the rollback must NOT.
const CREATOR_USER: &str = "user";

/// The `AutoRollbackEvent` that asks for a rollback of a deployment that FAILED
/// (`smithy_query(query="shape",shape="AutoRollbackEvent")`: DEPLOYMENT_FAILURE |
/// DEPLOYMENT_STOP_ON_ALARM | DEPLOYMENT_STOP_ON_REQUEST).
const ON_DEPLOYMENT_FAILURE: &str = "DEPLOYMENT_FAILURE";

/// See [`ON_DEPLOYMENT_FAILURE`]: the event that asks for one when a CALLER stops the
/// deployment, which is not the event a deployment that failed on its own reaches.
const ON_STOP_ON_REQUEST: &str = "DEPLOYMENT_STOP_ON_REQUEST";

/// The lifecycle event at which the agent copies the revision's files to their destinations,
/// which both revisions of every row declare `files` for.
const INSTALL_EVENT: &str = "Install";

/// A `LifecycleEventStatus` (`smithy_query(query="shape",shape="LifecycleEventStatus")`:
/// Pending | InProgress | Succeeded | Failed | Skipped | Unknown).
const SUCCEEDED: &str = "Succeeded";
/// See [`SUCCEEDED`].
const FAILED: &str = "Failed";

/// How long any one condition is given. Generous by design: it is a deadline, not a
/// measurement.
const BUDGET: Duration = Duration::from_secs(120);

/// How long one look-again cycle pauses before asking again.
const POLL: Duration = Duration::from_millis(25);

/// One row: the hook that fails the second deployment, and what the group's rollback
/// configuration names.
struct Row {
    /// What the row is about.
    case: &'static str,
    /// The prefix this row's resource names are built from, so a row's estate names collide
    /// with nothing.
    name: &'static str,
    /// The lifecycle event whose hook exits non-zero. Every one of these runs AFTER `Install`,
    /// so the failing revision's files are on the host by the time the deployment fails.
    event: &'static str,
    /// The `AutoRollbackEvent` values the deployment group's configuration names.
    events: &'static [&'static str],
    /// Whether that configuration is enabled.
    enabled: bool,
}

impl Row {
    /// Whether this row's failed deployment is one the configuration asks a rollback of.
    fn rolls_back(&self) -> bool {
        self.enabled && self.events.contains(&ON_DEPLOYMENT_FAILURE)
    }
}

/// The revision bundle of one leg: a `files` section copying its payload to [`DESTINATION`],
/// plus — for the leg that must FAIL — a hook for the row's event that exits non-zero.
fn revision(marker: &str, failing_event: Option<&str>) -> Vec<u8> {
    let hooks: Vec<(&str, &str)> = match failing_event {
        Some(event) => vec![(event, "scripts/hook.sh")],
        None => Vec::new(),
    };
    let document = app_spec(&[("payload.txt", DESTINATION)], &hooks);
    let mut entries: Vec<(&str, &str)> =
        vec![("appspec.yml", document.as_str()), ("payload.txt", marker)];
    if failing_event.is_some() {
        entries.push(("scripts/hook.sh", "#!/bin/bash\nexit 7\n"));
    }
    bundle(&entries)
}

/// The instance profile a host runs as — a managed node registers as the role IAM holds for
/// it, which is why a command can be delivered to the agent in its guest — created under
/// `name`'s own role and profile names.
async fn host_profile(estate: &Estate, case: &str, name: &str) -> String {
    let role = format!("{name}-host-role");
    let profile = format!("{name}-host-profile");
    let trust = trust_policy(EC2_PRINCIPAL);
    for (action, params) in [
        (
            "CreateRole",
            vec![
                ("RoleName", role.as_str()),
                ("AssumeRolePolicyDocument", &trust[..]),
            ],
        ),
        (
            "AttachRolePolicy",
            vec![("RoleName", role.as_str()), ("PolicyArn", SSM_CORE_POLICY)],
        ),
        (
            "CreateInstanceProfile",
            vec![("InstanceProfileName", profile.as_str())],
        ),
        (
            "AddRoleToInstanceProfile",
            vec![
                ("InstanceProfileName", profile.as_str()),
                ("RoleName", role.as_str()),
            ],
        ),
    ] {
        estate
            .form(case, "iam", action, IAM_API_VERSION, &params)
            .await;
    }
    profile
}

/// One tagged host running as `profile`, waited on until it is a managed node whose guest the
/// agent's unit is active in — the gate a client puts in front of every `Server` deployment.
async fn ready_host(estate: &Estate, case: &str, profile: &str, tag: &str) -> String {
    // "The user data to make available to the instance" travels base64 encoded on the wire, so
    // the launch carries the program that way.
    let user_data = ::aws_smithy_types::base64::encode(USER_DATA);
    let launched = estate
        .form(
            case,
            "ec2",
            "RunInstances",
            EC2_API_VERSION,
            &[
                ("ImageId", AMI),
                ("InstanceType", "t3.micro"),
                ("MinCount", "1"),
                ("MaxCount", "1"),
                ("IamInstanceProfile.Name", profile),
                ("UserData", &user_data),
                ("TagSpecification.1.ResourceType", "instance"),
                ("TagSpecification.1.Tag.1.Key", "Name"),
                ("TagSpecification.1.Tag.1.Value", tag),
            ],
        )
        .await;
    let host = element(&launched, "instanceId")
        .unwrap_or_else(|| panic!("case {case:?}: RunInstances reports an id: {launched}"));
    when_running(estate, case, &host).await;
    when_managed(estate, case, &host).await;
    let readiness = run_command(
        estate,
        case,
        &host,
        &format!("systemctl is-active {CODEDEPLOY_AGENT}"),
    )
    .await;
    assert_eq!(
        readiness["StandardOutputContent"]
            .as_str()
            .unwrap_or_default()
            .trim(),
        "active",
        "case {case:?}: the agent's unit must be active before anything is deployed, got \
         {readiness:?}"
    );
    host
}

/// What `cat` of the installed payload reports on the host, with the lines stripped; `None`
/// when the read itself did not succeed, which is what a path the host holds nothing at
/// answers.
async fn payload_on_the_host(estate: &Estate, case: &str, instance: &str) -> Option<String> {
    let invocation = run_command(
        estate,
        case,
        instance,
        &format!("cat {DESTINATION}/payload.txt"),
    )
    .await;
    (invocation["Status"].as_str() == Some("Success")).then(|| {
        invocation["StandardOutputContent"]
            .as_str()
            .unwrap_or_default()
            .trim()
            .to_string()
    })
}

/// Look again until the payload on the host reads `expected`, answering what every read
/// reported on the way there.
async fn when_payload_is(
    estate: &Estate,
    case: &str,
    instance: &str,
    expected: &str,
) -> Vec<String> {
    let deadline = Instant::now() + BUDGET;
    let mut read: Vec<String> = Vec::new();
    loop {
        let answered = payload_on_the_host(estate, case, instance).await;
        read.push(answered.clone().unwrap_or_else(|| "<nothing>".to_string()));
        if answered.as_deref() == Some(expected) {
            return read;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {expected:?} to be readable on {instance}, read {read:?}"
        );
        tokio::time::sleep(POLL).await;
    }
}

/// The instance target `deployment` reports for `instance`, as `instanceTarget`.
async fn instance_target(estate: &Estate, case: &str, deployment: &str, instance: &str) -> Value {
    let listed = estate
        .codedeploy(
            case,
            "ListDeploymentTargets",
            json!({"deploymentId": deployment}),
        )
        .await;
    let ids: Vec<String> = listed["targetIds"]
        .as_array()
        .map(|ids| {
            ids.iter()
                .filter_map(|id| id.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    assert_eq!(
        ids,
        vec![instance.to_string()],
        "case {case:?}: expected {deployment} to report the one host its group selects, got \
         {ids:?}"
    );
    estate
        .codedeploy(
            case,
            "GetDeploymentTarget",
            json!({"deploymentId": deployment, "targetId": instance}),
        )
        .await["deploymentTarget"]["instanceTarget"]
        .clone()
}

/// Create a deployment of `key` on `application`/`group`, answering its minted id.
async fn deploy(
    estate: &Estate,
    case: &str,
    application: &str,
    group: &str,
    bucket: &str,
    key: &str,
) -> String {
    estate
        .codedeploy(
            case,
            "CreateDeployment",
            json!({
                "applicationName": application,
                "deploymentGroupName": group,
                "revision": {
                    "revisionType": "S3",
                    "s3Location": {"bucket": bucket, "key": key, "bundleType": "zip"},
                },
                "fileExistsBehavior": "OVERWRITE",
            }),
        )
        .await["deploymentId"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// Drive one row: the estate, the host, the two deployments and what the rollback (or its
/// absence) has to report.
async fn run_row(row: &Row) {
    let case = row.case;
    let estate = Estate::new();
    let application = format!("{}-app", row.name);
    let bucket = format!("{}-revisions", row.name);
    let group = "fleet";
    let tag = format!("{}-host", row.name);

    let profile = host_profile(&estate, case, row.name).await;
    let host = ready_host(&estate, case, &profile, &tag).await;

    // The two revisions, each under its own key: the rollback redeploys the first one's
    // object, so the second one cannot be allowed to replace it.
    estate
        .upload(case, &bucket, "revision-a.zip", &revision(MARKER_A, None))
        .await;
    estate
        .upload(
            case,
            &bucket,
            "revision-b.zip",
            &revision(MARKER_B, Some(row.event)),
        )
        .await;

    estate
        .codedeploy(
            case,
            "CreateApplication",
            json!({"applicationName": application, "computePlatform": "Server"}),
        )
        .await;
    estate
        .codedeploy(
            case,
            "CreateDeploymentGroup",
            json!({
                "applicationName": application,
                "deploymentGroupName": group,
                "serviceRoleArn": SERVICE_ROLE,
                "deploymentConfigName": "CodeDeployDefault.AllAtOnce",
                "ec2TagFilters": [{"Key": "Name", "Value": tag, "Type": "KEY_AND_VALUE"}],
                "autoRollbackConfiguration": {
                    "enabled": row.enabled,
                    "events": row.events,
                },
            }),
        )
        .await;

    // The revision the group ends up on: it succeeds, and its payload is the one on the host.
    let first = deploy(&estate, case, &application, group, &bucket, "revision-a.zip").await;
    let good = when_terminal(&estate, case, &first).await;
    assert_eq!(
        good["status"].as_str(),
        Some(SUCCEEDED),
        "case {case:?}: the first deployment must succeed, got {good:?}"
    );
    let read = when_payload_is(&estate, case, &host, MARKER_A).await;
    assert_eq!(
        read.last().map(String::as_str),
        Some(MARKER_A),
        "case {case:?}: expected the first revision's payload on the host, read {read:?}"
    );

    // ... and the revision that fails on the host, after its files are installed there.
    let second = deploy(&estate, case, &application, group, &bucket, "revision-b.zip").await;
    let bad = when_terminal(&estate, case, &second).await;
    assert_eq!(
        bad["status"].as_str(),
        Some(FAILED),
        "case {case:?}: the second deployment must fail on its host, got {bad:?}"
    );
    let failed_target = instance_target(&estate, case, &second, &host).await;
    let failed_events = events_of(&failed_target);
    assert!(
        failed_events
            .iter()
            .any(|(name, status)| name == INSTALL_EVENT && status == SUCCEEDED),
        "case {case:?}: the failing revision's files are installed before its hook runs, so \
         {INSTALL_EVENT} must be {SUCCEEDED}, got {failed_events:?}"
    );
    assert!(
        failed_events
            .iter()
            .any(|(name, status)| name == row.event && status == FAILED),
        "case {case:?}: expected {} to be reported {FAILED}, got {failed_events:?}",
        row.event
    );

    let rollback_info = bad["rollbackInfo"].clone();
    if !row.rolls_back() {
        // A configuration that does not ask for a rollback of a failed deployment creates no
        // rollback deployment, so nothing puts the previous revision back: the failed
        // revision's own bytes are what the host holds.
        assert!(
            rollback_info["rollbackDeploymentId"].as_str().is_none(),
            "case {case:?}: no rollback deployment may be created for a configuration that \
             does not name {ON_DEPLOYMENT_FAILURE}, got {bad:?}"
        );
        let read = when_payload_is(&estate, case, &host, MARKER_B).await;
        assert_eq!(
            read.last().map(String::as_str),
            Some(MARKER_B),
            "case {case:?}: expected the failed revision's payload to stay on the host, read \
             {read:?}"
        );
        return;
    }

    // The rollback is a DEPLOYMENT of its own, and the two records name each other.
    let rollback = rollback_info["rollbackDeploymentId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: a rollback deployment must be reported: {bad:?}"))
        .to_string();
    assert_ne!(
        rollback, second,
        "case {case:?}: the rollback is a deployment of its own, got {bad:?}"
    );
    assert_eq!(
        bad["creator"].as_str(),
        Some(CREATOR_USER),
        "case {case:?}: the deployment the client created is the client's own, got {bad:?}"
    );
    let rolled_back = when_terminal(&estate, case, &rollback).await;
    assert_eq!(
        rolled_back["status"].as_str(),
        Some(SUCCEEDED),
        "case {case:?}: the rollback deployment must succeed, got {rolled_back:?}"
    );
    assert_eq!(
        rolled_back["creator"].as_str(),
        Some(CREATOR_ROLLBACK),
        "case {case:?}: the rollback is the service's own deployment, got {rolled_back:?}"
    );
    assert_eq!(
        rolled_back["rollbackInfo"]["rollbackTriggeringDeploymentId"].as_str(),
        Some(second.as_str()),
        "case {case:?}: the rollback names the deployment that triggered it, got {rolled_back:?}"
    );
    assert_eq!(
        rolled_back["rollbackInfo"]["rollbackDeploymentId"].as_str(),
        Some(rollback.as_str()),
        "case {case:?}: both records carry the same rollback information, got {rolled_back:?}"
    );

    // ... of the revision the group last deployed successfully, which is that revision's own
    // object: the same location, down to the identity the object store reports for it.
    let good_location = good["revision"]["s3Location"].clone();
    let rolled_back_location = rolled_back["revision"]["s3Location"].clone();
    assert_eq!(
        rolled_back_location["key"], good_location["key"],
        "case {case:?}: the rollback redeploys the last successful revision, got \
         {rolled_back_location:?} for {good_location:?}"
    );
    assert_eq!(
        rolled_back_location["eTag"], good_location["eTag"],
        "case {case:?}: the rollback carries that revision's own identity, got \
         {rolled_back_location:?} for {good_location:?}"
    );

    // ... and it is a deployment like any other: it reports its own instance target, whose
    // Install put that revision's files back, which is what the host then holds.
    let target = instance_target(&estate, case, &rollback, &host).await;
    assert_eq!(
        target["status"].as_str(),
        Some(SUCCEEDED),
        "case {case:?}: the rollback's instance target must succeed, got {target:?}"
    );
    let events = events_of(&target);
    assert!(
        events
            .iter()
            .any(|(name, status)| name == INSTALL_EVENT && status == SUCCEEDED),
        "case {case:?}: the rollback reinstalls the revision it redeploys, so its \
         {INSTALL_EVENT} must be {SUCCEEDED}, got {events:?}"
    );
    let read = when_payload_is(&estate, case, &host, MARKER_A).await;
    assert_eq!(
        read.last().map(String::as_str),
        Some(MARKER_A),
        "case {case:?}: expected the rollback to put the previous revision's payload back on \
         the host, read {read:?}"
    );
}

/// RULE: see the module docs — a deployment whose `ValidateService` hook fails is rolled back
/// by a `codeDeployRollback` deployment of the last successful revision.
#[tokio::test]
async fn a_failed_validate_service_hook_is_rolled_back_by_the_services_own_deployment() {
    run_row(&Row {
        case: "a ValidateService hook that exits non-zero, with a rollback on a deployment \
               failure",
        name: "rollback-validate",
        event: "ValidateService",
        events: &[ON_DEPLOYMENT_FAILURE],
        enabled: true,
    })
    .await;
}

/// RULE: see the module docs — the event whose hook failed does not change the rollback, so an
/// `AfterInstall` failure is rolled back the same way.
#[tokio::test]
async fn a_failed_after_install_hook_is_rolled_back_the_same_way() {
    run_row(&Row {
        case: "an AfterInstall hook that exits non-zero, with a rollback on a deployment \
               failure",
        name: "rollback-after-install",
        event: "AfterInstall",
        events: &[ON_DEPLOYMENT_FAILURE],
        enabled: true,
    })
    .await;
}

/// RULE: see the module docs — a configuration that names another event asks for no rollback
/// of a deployment that failed.
#[tokio::test]
async fn a_configuration_naming_another_event_rolls_nothing_back() {
    run_row(&Row {
        case: "a failing hook in a group whose rollback configuration names only the stop \
               event",
        name: "rollback-unnamed",
        event: "ValidateService",
        events: &[ON_STOP_ON_REQUEST],
        enabled: true,
    })
    .await;
}

/// RULE: see the module docs — a configuration that names the event but is DISABLED asks for
/// no rollback either.
#[tokio::test]
async fn a_disabled_configuration_rolls_nothing_back() {
    run_row(&Row {
        case: "a failing hook in a group whose rollback configuration is disabled",
        name: "rollback-disabled",
        event: "ApplicationStart",
        events: &[ON_DEPLOYMENT_FAILURE],
        enabled: false,
    })
    .await;
}

/// RULE: the state a failed deployment left on its host OUTLASTS the round trips a client
/// needs to observe it and act on it.
///
/// A client has no shell on the host: it reads one by having a command delivered to the agent
/// in that guest, and each of those answers is owed a span by the service that serves it. So a
/// client that reads the installed file, acts on what it read (here: takes a copy of it, which
/// is what a client does with the artifact of a deployment that failed) and reads it again
/// spends several of those spans — and all three have to land BEFORE the rollback's own
/// Install replaces the file, or the failed deployment is indistinguishable to that client
/// from one that installed nothing. Only after that does the rollback put the previous
/// revision back.
///
/// Nothing here asserts on elapsed time: every step is a condition looked at again until it
/// holds, and what is asserted is what each command found.
#[tokio::test]
async fn the_failed_revision_outlasts_a_clients_read_act_read_on_the_host() {
    let case = "a client reading, copying and re-reading the failed revision on the host";
    let estate = Estate::new();
    let application = "rollback-window-app";
    let bucket = "rollback-window-revisions";
    let group = "fleet";
    let tag = "rollback-window-host";
    /// Where the client keeps the copy it takes of what the failed deployment installed.
    const KEPT: &str = "/tmp/kept-payload.txt";

    let profile = host_profile(&estate, case, "rollback-window").await;
    let host = ready_host(&estate, case, &profile, tag).await;
    estate
        .upload(case, bucket, "revision-a.zip", &revision(MARKER_A, None))
        .await;
    estate
        .upload(
            case,
            bucket,
            "revision-b.zip",
            &revision(MARKER_B, Some("ValidateService")),
        )
        .await;
    estate
        .codedeploy(
            case,
            "CreateApplication",
            json!({"applicationName": application, "computePlatform": "Server"}),
        )
        .await;
    estate
        .codedeploy(
            case,
            "CreateDeploymentGroup",
            json!({
                "applicationName": application,
                "deploymentGroupName": group,
                "serviceRoleArn": SERVICE_ROLE,
                "ec2TagFilters": [{"Key": "Name", "Value": tag, "Type": "KEY_AND_VALUE"}],
                "autoRollbackConfiguration": {
                    "enabled": true,
                    "events": [ON_DEPLOYMENT_FAILURE],
                },
            }),
        )
        .await;

    let first = deploy(&estate, case, application, group, bucket, "revision-a.zip").await;
    let good = when_terminal(&estate, case, &first).await;
    assert_eq!(
        good["status"].as_str(),
        Some(SUCCEEDED),
        "case {case:?}: the first deployment must succeed, got {good:?}"
    );
    when_payload_is(&estate, case, &host, MARKER_A).await;

    // The deployment that fails on its host, and the three round trips a client makes about
    // what it left there.
    let second = deploy(&estate, case, application, group, bucket, "revision-b.zip").await;
    let read = when_payload_is(&estate, case, &host, MARKER_B).await;
    assert_eq!(
        read.last().map(String::as_str),
        Some(MARKER_B),
        "case {case:?}: expected the failing revision's payload to be readable on the host, \
         read {read:?}"
    );
    let copied = run_command(
        &estate,
        case,
        &host,
        &format!("cp {DESTINATION}/payload.txt {KEPT}"),
    )
    .await;
    assert_eq!(
        copied["Status"].as_str(),
        Some("Success"),
        "case {case:?}: the client must be able to act on what it read, got {copied:?}"
    );
    let again = payload_on_the_host(&estate, case, &host).await;
    assert_eq!(
        again.as_deref(),
        Some(MARKER_B),
        "case {case:?}: the failed revision must still be on the host after the client has \
         acted on what it read, got {again:?}"
    );
    let kept = run_command(&estate, case, &host, &format!("cat {KEPT}")).await;
    assert_eq!(
        kept["StandardOutputContent"]
            .as_str()
            .unwrap_or_default()
            .trim(),
        MARKER_B,
        "case {case:?}: the copy the client took is the failed revision's own, got {kept:?}"
    );

    // ... and only then does the rollback put the previous revision back.
    let bad = when_terminal(&estate, case, &second).await;
    let rollback = bad["rollbackInfo"]["rollbackDeploymentId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: a rollback deployment must be reported: {bad:?}"))
        .to_string();
    let rolled_back = when_terminal(&estate, case, &rollback).await;
    assert_eq!(
        rolled_back["status"].as_str(),
        Some(SUCCEEDED),
        "case {case:?}: the rollback deployment must succeed, got {rolled_back:?}"
    );
    // The two instants the rollback REPORTS say the same thing as the host did: it was created
    // when the failure was recorded and dispatched later, by more than the window a client's
    // own deployment of the same group runs in — which is the room the reads above happened
    // in. Both instants come from the service's own records, so this says nothing about how
    // fast the host running the test is.
    let created_at = rolled_back["createTime"].as_f64().unwrap_or_default();
    let started_at = rolled_back["startTime"].as_f64().unwrap_or_default();
    let client_window = good["completeTime"].as_f64().unwrap_or_default()
        - good["createTime"].as_f64().unwrap_or_default();
    assert!(
        client_window > 0.0,
        "case {case:?}: a client's own deployment reports the window it ran in, got {good:?}"
    );
    assert!(
        started_at - created_at > client_window,
        "case {case:?}: expected the rollback's lead-in to outlast a client deployment's own \
         window of {client_window}, got createTime {created_at} and startTime {started_at}"
    );
    let read = when_payload_is(&estate, case, &host, MARKER_A).await;
    assert_eq!(
        read.last().map(String::as_str),
        Some(MARKER_A),
        "case {case:?}: expected the rollback to put the previous revision's payload back, \
         read {read:?}"
    );
}
