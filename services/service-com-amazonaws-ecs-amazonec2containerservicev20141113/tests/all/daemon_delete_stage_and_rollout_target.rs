// SPDX-License-Identifier: CC0-1.0

//! What a client reads back about a daemon the DELETE has acted on, and about the revision
//! any one rollout of a daemon is working on.
//!
//! The rules under test, each asserted over a table that spans its class rather than over
//! the one request that exposed it:
//!
//! * `UpdateDaemon` on a daemon whose delete this account asked for is refused
//!   `InvalidParameterException`, and the MESSAGE states the STAGE the delete has reached:
//!   the `daemonArn` the request carried followed by the fixed text saying the deletion is in
//!   progress while the record is still there, and one fixed sentence naming nothing once the
//!   record is gone — which is the condition `DescribeDaemon` answers
//!   `DaemonNotFoundException` for. The model gives `UpdateDaemon`'s refusals one HTTP status
//!   between them (`smithy_query(query="operation", operation="UpdateDaemon")`: every modelled
//!   error at `httpError` 400), so the message is what tells a client whether to keep polling
//!   the cleanup or to stop and create the daemon again;
//! * every daemon deployment this store holds reports the revision it is WORKING ON in
//!   `DaemonDeployment$targetDaemonRevision` ("The daemon revision being deployed", whose
//!   `totalDrainingInstanceCount` is "the total number of instances being drained for this
//!   revision during the deployment") with the instance counts that revision's tasks add up
//!   to, and reports in `sourceDaemonRevisions` ("The currently deployed daemon revisions
//!   that are being replaced") exactly the revisions it supersedes — so the revision ARN is
//!   there to chain into `DescribeDaemonRevisions` for the rollout a create started, the
//!   rollout an update started, a rollout a later one replaced, and the drain `DeleteDaemon`
//!   starts.
//!
//! Every case drives the emulator through the shared wire harness in [`crate::ecs_wire`], the
//! same front door a client uses, so nothing reaches into the state struct and a response
//! that is not computed from persisted state cannot pass.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::daemon_scheduling::{
    create_daemon, create_managed_provider, deleted_daemon_update_refusal, describe_daemon,
    describe_deployment, describe_revision, list_deployments_page, register_daemon_definition,
    IMAGE,
};
use crate::ecs_wire::{
    answered, count, create_cluster, list, ok, poll_until, refusal, register_instance, service,
    string, with_members, ACCOUNT, SIGNED_REGION,
};

/// A second image, so two revisions of one daemon task-definition family are told apart by
/// what they run rather than by their ARNs alone.
const NEXT_IMAGE: &str = "public.ecr.aws/aws-observability/aws-otel-collector:v0.32.0";

/// One daemon as `DescribeDaemon` reports it — the crate's own single-daemon reader
/// ([`describe_daemon`]), so no suite keeps a second copy of it.
async fn daemon_detail(router: &MultiServiceRouter, daemon_arn: &str, case: &str) -> Value {
    describe_daemon(router, daemon_arn, case).await
}

/// The revision the daemon is deploying now, as `DaemonDetail$currentRevisions` reports it
/// ("The current daemon revision details"): the revision a rollout of this daemon is working
/// on, read through a DIFFERENT operation than the one under test.
async fn current_revision(router: &MultiServiceRouter, daemon_arn: &str, case: &str) -> String {
    let daemon = daemon_detail(router, daemon_arn, case).await;
    let revisions = list(&daemon, "currentRevisions", case);
    string(
        revisions.first().unwrap_or_else(|| {
            panic!("case {case:?}: expected the daemon's current revision, got {daemon}")
        }),
        "arn",
        case,
    )
}

/// One rollout as `DescribeDaemonDeployments` reports it ([`describe_deployment`]).
async fn deployment_detail(
    router: &MultiServiceRouter,
    deployment_arn: &str,
    case: &str,
) -> Value {
    describe_deployment(router, deployment_arn, case).await
}

/// One revision as `DescribeDaemonRevisions` reports it ([`describe_revision`]) — the read a
/// client CHAINS to from the revision ARN a rollout names.
async fn revision_detail(router: &MultiServiceRouter, revision_arn: &str, case: &str) -> Value {
    describe_revision(router, revision_arn, case).await
}

/// The smallest `UpdateDaemon` request the model accepts for one daemon, with whatever
/// optional members the row states written onto it — so what a refusal is about is the
/// daemon the ARN names and not another member.
fn update_request(daemon_arn: &str, definition: &str, provider: &str, extra: Value) -> Value {
    let mut request = json!({
        "daemonArn": daemon_arn,
        "daemonTaskDefinitionArn": definition,
        "capacityProviderArns": [provider],
    });
    with_members(&mut request, extra);
    request
}

/// Look for `DescribeDaemon` of `daemon_arn` to report the daemon as GONE, which is where
/// the delete leaves it on the CLOCK with no further call, and answer once it does.
async fn wait_for_the_record_to_go(
    router: &MultiServiceRouter,
    daemon_arn: &str,
    case: &str,
) {
    let gone = poll_until(
        case,
        "the delete to take the daemon's record away",
        || async move {
            let (status, answer) = answered(
                router,
                "DescribeDaemon",
                json!({ "daemonArn": daemon_arn }),
            )
            .await;
            json!({ "status": status, "answer": answer })
        },
        |reading| reading["status"] != json!(200),
    )
    .await;
    assert!(
        gone["answer"]["__type"]
            .as_str()
            .unwrap_or_default()
            .contains("DaemonNotFoundException"),
        "case {case:?}: expected the daemon the delete took away to be answered about the \
         daemon, got {gone}"
    );
}

/// The capacity one row of a table runs its daemon on: a cluster of its own, the Managed
/// Instances capacity provider the daemon deploys through, two daemon task-definition
/// revisions to point it at, and how many container instances the cluster holds.
struct Capacity {
    cluster: String,
    provider: String,
    definitions: [String; 2],
    instances: i64,
}

/// Build one such capacity: `instances` container instances registered into a cluster named
/// after them, with a provider and two revisions of one family. Each instance is registered
/// under an EC2 instance id of the published form — `i-` and 17 hexadecimal digits — numbered
/// from `id_base` so no two of them collide.
async fn set_up_capacity(
    router: &MultiServiceRouter,
    prefix: &str,
    instances: i64,
    id_base: u64,
    case: &str,
) -> Capacity {
    let cluster = format!("{prefix}-{instances}");
    create_cluster(router, &cluster, case).await;
    for index in 0..instances {
        register_instance(
            router,
            &cluster,
            &format!("i-{:017x}", id_base + index as u64),
            case,
        )
        .await;
    }
    let provider = create_managed_provider(router, &cluster, &format!("mi-{cluster}"), case).await;
    let family = prefix.replace('-', "");
    Capacity {
        definitions: [
            register_daemon_definition(router, &family, IMAGE, case).await,
            register_daemon_definition(router, &family, NEXT_IMAGE, case).await,
        ],
        cluster,
        provider,
        instances,
    }
}

/// Look for the daemon to be RUNNING its current revision on every container instance its
/// cluster holds, so a delete that arrives next has that much to drain.
async fn wait_for_the_daemon_to_converge(
    router: &MultiServiceRouter,
    daemon_arn: &str,
    instances: i64,
    case: &str,
) {
    poll_until(
        case,
        "the daemon's task to be running on every container instance of its cluster",
        || daemon_detail(router, daemon_arn, case),
        |daemon| {
            list(daemon, "currentRevisions", case)
                .first()
                .map(|revision| count(revision, "totalRunningCount", case))
                == Some(instances)
        },
    )
    .await;
}

/// RULE: `UpdateDaemon` on a daemon whose delete this account asked for is refused
/// `InvalidParameterException`, in the message the STAGE of that delete states — the
/// identifier the request carried with the fixed in-flight text while the record is still
/// there, and the one fixed sentence that names nothing once the record is gone. An ARN that
/// named no daemon of this account at all is not that condition and keeps the daemon-not-found
/// refusal a read of one daemon answers.
#[tokio::test]
async fn an_update_of_a_deleted_daemon_states_the_stage_the_delete_has_reached() {
    let router = service();
    const CASE: &str = "setup";
    // The rows run over capacity the delete has nothing to drain on and over capacity it
    // does, because the stage — not the work the delete has — is what the message states.
    let empty = set_up_capacity(&router, "daemon-delete-stage", 0, 0x57a_9e00, CASE).await;
    let held = set_up_capacity(&router, "daemon-delete-stage", 1, 0x57a_9e10, CASE).await;

    // The rows differ along what the rule generalises over: the STAGE the delete has reached
    // when the update arrives, how much capacity the daemon was holding, WHICH revision the
    // update points at, and which optional members the update states.
    let rows: [(&str, bool, &Capacity, usize, Value); 4] = [
        (
            "the delete still being carried out, over a daemon with no container instance",
            false,
            &empty,
            0,
            json!({}),
        ),
        (
            "the delete still being carried out, over a daemon whose task was running",
            false,
            &held,
            1,
            json!({
                "critical": false,
                "propagateTags": "DAEMON",
                "enableECSManagedTags": true,
                "enableExecuteCommand": true,
                "deploymentConfiguration": { "drainPercent": 50.0 },
            }),
        ),
        (
            "the delete carried out, over a daemon with no container instance",
            true,
            &empty,
            1,
            json!({ "propagateTags": "NONE", "deploymentConfiguration": { "bakeTimeInMinutes": 1 } }),
        ),
        (
            "the delete carried out, over a daemon whose task was running",
            true,
            &held,
            0,
            json!({}),
        ),
    ];

    for (case, carried_out, deploys_on, definition, stated) in rows {
        let name = format!(
            "agents-{}-{definition}",
            if carried_out { "gone" } else { "going" }
        );
        let (daemon_arn, _) = create_daemon(
            &router,
            &deploys_on.cluster,
            &name,
            std::slice::from_ref(&deploys_on.provider),
            &deploys_on.definitions[0],
            case,
        )
        .await;
        if deploys_on.instances > 0 {
            wait_for_the_daemon_to_converge(&router, &daemon_arn, deploys_on.instances, case).await;
        }
        let deleted = ok(
            &router,
            "DeleteDaemon",
            json!({ "daemonArn": daemon_arn }),
            case,
        )
        .await;
        assert_eq!(
            string(&deleted, "status", case),
            "DELETE_IN_PROGRESS",
            "case {case:?}: expected the delete to be answered with the daemon on its way out, \
             got {deleted}"
        );
        if carried_out {
            wait_for_the_record_to_go(&router, &daemon_arn, case).await;
        }

        let (code, message) = refusal(
            &router,
            "UpdateDaemon",
            update_request(
                &daemon_arn,
                &deploys_on.definitions[definition],
                &deploys_on.provider,
                stated,
            ),
            case,
        )
        .await;
        let (expected_code, expected_message) =
            deleted_daemon_update_refusal(&daemon_arn, carried_out);
        assert_eq!(
            (code.as_str(), message.as_str()),
            (expected_code.as_str(), expected_message.as_str()),
            "case {case:?}: expected the refusal the stage of the delete states"
        );

        // The two stages are told apart by what the READ of the same daemon answers, so the
        // refusal and the read cannot contradict each other.
        let (status, answer) = answered(
            &router,
            "DescribeDaemon",
            json!({ "daemonArn": daemon_arn }),
        )
        .await;
        if carried_out {
            assert!(
                status == 400
                    && answer["__type"]
                        .as_str()
                        .unwrap_or_default()
                        .contains("DaemonNotFoundException"),
                "case {case:?}: expected the read of the daemon the delete took away to answer \
                 that it is not found, got {status} with {answer}"
            );
        } else {
            assert_eq!(
                (status, answer["daemon"]["status"].as_str()),
                (200, Some("DELETE_IN_PROGRESS")),
                "case {case:?}: expected the read to report the delete still being carried out, \
                 got {answer}"
            );
        }
    }

    // The bound of the rule: an ARN under a cluster this account DOES hold that never named a
    // daemon of it is not a deleted daemon — it is a daemon that is not there, which every
    // read of one daemon answers in its own words.
    let case = "an ARN that never named a daemon of this account";
    let never = format!(
        "arn:aws:ecs:{SIGNED_REGION}:{ACCOUNT}:daemon/{}/nosuchdaemon",
        empty.cluster
    );
    let (code, message) = refusal(
        &router,
        "UpdateDaemon",
        update_request(&never, &empty.definitions[0], &empty.provider, json!({})),
        case,
    )
    .await;
    assert_eq!(
        (code.as_str(), message.as_str()),
        (
            "DaemonNotFoundException",
            format!("Daemon not found: {never}").as_str()
        ),
        "case {case:?}: expected the refusal a daemon that is not there earns"
    );
}

/// What one rollout has to report about the revision it is working on.
struct WorkingOn<'a> {
    /// The daemon the rollout belongs to.
    daemon_arn: &'a str,
    /// The rollout being read.
    deployment_arn: &'a str,
    /// The revision it is working on, read off the daemon through `DescribeDaemon`.
    revision_arn: &'a str,
    /// The daemon task definition that revision captured.
    definition: &'a str,
    /// The capacity provider the daemon deploys through.
    provider: &'a str,
    /// How many container instances the daemon's cluster holds, which bounds every count the
    /// revision detail reports.
    instances: i64,
    /// The revisions this rollout is REPLACING, if any.
    replaces: &'a [String],
}

/// Assert that `rollout` reports the revision it is working on: the member is there, it names
/// the revision the daemon itself reports, `DescribeDaemonRevisions` resolves that ARN to a
/// revision of this daemon over the task definition it captured, the counts beside it are
/// computed off the capacity the cluster holds, the listing of the daemon's rollouts names the
/// same revision, and the revisions it is replacing are exactly the ones expected.
async fn assert_reports_the_revision_it_works_on(
    router: &MultiServiceRouter,
    rollout: WorkingOn<'_>,
    case: &str,
) {
    let reported = deployment_detail(router, rollout.deployment_arn, case).await;
    let target = &reported["targetDaemonRevision"];
    assert!(
        target.is_object(),
        "case {case:?}: expected the rollout to report the revision it is working on, got \
         {reported}"
    );
    assert_eq!(
        string(target, "arn", case),
        rollout.revision_arn,
        "case {case:?}: expected the revision the daemon reports, got {reported}"
    );

    // The counts beside it are read off the tasks and container instances that exist, so no
    // more of them than the cluster holds can be counted.
    let totals = [
        "totalRunningInstanceCount",
        "totalWithoutDaemonInstanceCount",
        "totalDrainingInstanceCount",
    ];
    let counted: i64 = totals
        .iter()
        .map(|member| {
            let value = count(target, member, case);
            assert!(
                (0..=rollout.instances).contains(&value),
                "case {case:?}: expected a {member} within the {} instances the cluster holds, \
                 got {value}",
                rollout.instances
            );
            value
        })
        .sum();
    assert!(
        counted <= rollout.instances,
        "case {case:?}: expected the counts to add up to no more than the {} instances the \
         cluster holds, got {counted} from {target}",
        rollout.instances
    );
    let providers = list(target, "capacityProviders", case);
    assert_eq!(
        providers
            .iter()
            .map(|entry| string(entry, "arn", case))
            .collect::<Vec<String>>(),
        vec![rollout.provider.to_string()],
        "case {case:?}: expected the provider the daemon deploys through, got {target}"
    );

    // The chain a client makes from it: the ARN resolves to a revision of THIS daemon, over
    // the daemon task definition the revision captured.
    let revision = revision_detail(router, rollout.revision_arn, case).await;
    assert_eq!(
        (
            string(&revision, "daemonRevisionArn", case).as_str(),
            string(&revision, "daemonArn", case).as_str(),
            string(&revision, "daemonTaskDefinitionArn", case).as_str(),
        ),
        (rollout.revision_arn, rollout.daemon_arn, rollout.definition),
        "case {case:?}: expected the revision the rollout names to be a revision of this daemon \
         over the task definition it captured, got {revision}"
    );

    // "The currently deployed daemon revisions that are being replaced": exactly the ones
    // this rollout supersedes.
    assert_eq!(
        list(&reported, "sourceDaemonRevisions", case)
            .iter()
            .map(|source| string(source, "arn", case))
            .collect::<Vec<String>>(),
        rollout.replaces.to_vec(),
        "case {case:?}: expected the revisions this rollout replaces, got {reported}"
    );

    // And the LISTING of the daemon's rollouts names the same revision for it, so the two
    // reads of one rollout cannot disagree about what it is working on.
    let (summaries, _) = list_deployments_page(
        router,
        json!({ "daemonArn": rollout.daemon_arn }),
        case,
    )
    .await;
    let summary = summaries
        .iter()
        .find(|summary| summary["daemonDeploymentArn"] == json!(rollout.deployment_arn))
        .unwrap_or_else(|| {
            panic!("case {case:?}: expected the rollout in its daemon's listing, got {summaries:?}")
        });
    assert_eq!(
        summary["targetDaemonRevisionArn"],
        json!(rollout.revision_arn),
        "case {case:?}: expected the listing to name the revision the read reports, got {summary}"
    );
}

/// RULE: every daemon deployment reports the revision it is working on — the one it is
/// deploying, and for the drain a delete starts the one whose tasks it takes off the container
/// instances — so a client can always read which revision a rollout is about and chain to
/// `DescribeDaemonRevisions`.
#[tokio::test]
async fn every_rollout_reports_the_daemon_revision_it_is_working_on() {
    let router = service();
    const CASE: &str = "setup";
    let capacity = set_up_capacity(&router, "daemon-rollout-target", 1, 0x70a_6e70, CASE).await;
    let (daemon_arn, created) = create_daemon(
        &router,
        &capacity.cluster,
        "agents",
        std::slice::from_ref(&capacity.provider),
        &capacity.definitions[0],
        CASE,
    )
    .await;
    wait_for_the_daemon_to_converge(&router, &daemon_arn, capacity.instances, CASE).await;
    let first_revision = current_revision(&router, &daemon_arn, CASE).await;

    // The rollout a CREATE started, deploying the revision it captured and replacing none.
    assert_reports_the_revision_it_works_on(
        &router,
        WorkingOn {
            daemon_arn: &daemon_arn,
            deployment_arn: &created,
            revision_arn: &first_revision,
            definition: &capacity.definitions[0],
            provider: &capacity.provider,
            instances: capacity.instances,
            replaces: &[],
        },
        "the rollout the create started",
    )
    .await;

    // The rollout an UPDATE started, deploying the revision IT captured and replacing the one
    // the daemon was running.
    let updated = ok(
        &router,
        "UpdateDaemon",
        update_request(
            &daemon_arn,
            &capacity.definitions[1],
            &capacity.provider,
            json!({}),
        ),
        CASE,
    )
    .await;
    let rollout = string(&updated, "deploymentArn", CASE);
    let second_revision = current_revision(&router, &daemon_arn, CASE).await;
    assert_ne!(
        second_revision, first_revision,
        "case {CASE:?}: an update captures a NEW revision, got {updated}"
    );
    assert_reports_the_revision_it_works_on(
        &router,
        WorkingOn {
            daemon_arn: &daemon_arn,
            deployment_arn: &rollout,
            revision_arn: &second_revision,
            definition: &capacity.definitions[1],
            provider: &capacity.provider,
            instances: capacity.instances,
            replaces: std::slice::from_ref(&first_revision),
        },
        "the rollout the update started",
    )
    .await;

    // The rollout the update REPLACED still reports the revision it was working on: a rollout
    // that has ended is still read back through the revision it was about.
    assert_reports_the_revision_it_works_on(
        &router,
        WorkingOn {
            daemon_arn: &daemon_arn,
            deployment_arn: &created,
            revision_arn: &first_revision,
            definition: &capacity.definitions[0],
            provider: &capacity.provider,
            instances: capacity.instances,
            replaces: &[],
        },
        "the rollout a later rollout replaced",
    )
    .await;

    // And the DRAIN a delete starts: "This deployment drains existing daemon tasks from the
    // container instances" (`DeleteDaemonResponse$deploymentArn`), so the revision it is
    // working on is the one the daemon was running, and it replaces nothing — the daemon is
    // going rather than moving onto another revision. Read while the delete is being carried
    // out, which is where the delete's own answer leaves it.
    let case = "the drain the delete started";
    let deleted = ok(
        &router,
        "DeleteDaemon",
        json!({ "daemonArn": daemon_arn }),
        case,
    )
    .await;
    let drain = string(&deleted, "deploymentArn", case);
    assert_eq!(
        daemon_detail(&router, &daemon_arn, case).await["deploymentArn"],
        json!(drain),
        "case {case:?}: expected the daemon to report the drain the delete started, got {deleted}"
    );
    assert_reports_the_revision_it_works_on(
        &router,
        WorkingOn {
            daemon_arn: &daemon_arn,
            deployment_arn: &drain,
            revision_arn: &second_revision,
            definition: &capacity.definitions[1],
            provider: &capacity.provider,
            instances: capacity.instances,
            replaces: &[],
        },
        case,
    )
    .await;
}
