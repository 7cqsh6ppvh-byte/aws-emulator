// SPDX-License-Identifier: CC0-1.0

//! What a DAEMON read whose required member is a LIST OF DAEMON-SCOPED ARNS has to be given
//! before any resource is looked up, and which answer an entry earns.
//!
//! The rule under test, asserted over a table that spans its class rather than over the one
//! request that exposed it:
//!
//! * such a member carries the resources to describe and nothing else, so an entry that could
//!   name no resource of THIS endpoint asks about nothing and the request is refused as the
//!   unusable parameter it is (`InvalidParameterException`, with the sentence the member's own
//!   read words) — an entry that is not shaped like that resource's ARN, one whose Region is
//!   not the Region the request was addressed to or whose account is not the caller's, and one
//!   under which this endpoint holds neither the cluster its path carries nor a daemon of the
//!   name it carries, since a daemon-scoped ARN identifies a resource OF a daemon OF a cluster
//!   and a path naming neither could name no resource of this account whatever id it carries;
//! * an entry that DOES name a cluster or a daemon this endpoint holds a record of is a usable
//!   identifier, so what this store holds under the rest of it is answered on the modelled
//!   per-entry `failures` channel: HTTP 200 with one `MISSING` report naming the ARN the caller
//!   sent, beside the resources the request did resolve.
//!
//! Every case drives the emulator through the shared wire harness in [`crate::ecs_wire`], the
//! same front door a client uses.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::daemon_scheduling::{
    create_daemon, create_managed_provider, register_daemon_definition, IMAGE,
};
use crate::ecs_wire::{
    create_cluster, list, ok, poll_until, refusal, service, string, ACCOUNT, SIGNED_REGION,
};

/// The error code every refusal below that is about a PARAMETER carries.
const INVALID_PARAMETER: &str = "InvalidParameterException";

/// `DescribeDaemonDeployments`' sentence for a `daemonDeploymentArns` entry that could name no
/// rollout of this endpoint.
const DEPLOYMENT_ARNS_INVALID: &str = "Request parameter(s) are invalid.";

/// `DescribeDaemonRevisions`' sentence for a `daemonRevisionArns` entry that could name no
/// revision of this endpoint.
const REVISION_ARN_INVALID: &str = "The Daemon Revision ARN is invalid.";

/// The name of the daemon every case here reads around.
const DAEMON: &str = "agents";

/// A Region this endpoint is not the endpoint of, so an ARN carrying it names a resource of
/// another Region. Any Region other than [`SIGNED_REGION`] does; one value is enough.
const ANOTHER_REGION: &str = "eu-central-1";

/// An account this emulator does not serve ([`ACCOUNT`] is the one it does), so an ARN carrying
/// it names another account's resource.
const ANOTHER_ACCOUNT: &str = "210987654321";

/// An id of the form a daemon's deployments and revisions are numbered by — the UUID (five
/// hyphen-separated groups of 8, 4, 4, 4 and 12 hexadecimal digits) this service's own
/// `daemon-deployment`/`daemon-revision` ARNs carry — with `value` spelled into it, so two rows
/// of a table below differ along the id while both are of that form.
fn minted_id(value: u64) -> String {
    format!("{value:08x}-0000-0000-0000-{value:012x}")
}

/// A daemon-scoped ARN as this service writes one, with every field a row may vary stated:
/// `arn:aws:ecs:<region>:<account>:<type>/<cluster>/<daemon>/<id>`.
fn scoped_arn(
    region: &str,
    account: &str,
    resource_type: &str,
    cluster: &str,
    daemon: &str,
    id: &str,
) -> String {
    format!("arn:aws:ecs:{region}:{account}:{resource_type}/{cluster}/{daemon}/{id}")
}

/// One daemon read whose required member is a list of ARNs: the operation, that member, the
/// resource type its entries name, the output member it reports the resources on, the ARN
/// member of one reported resource, and the sentence it words for an entry that could name no
/// resource of this endpoint.
type ArnListRead = (
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
);

/// Both such reads of the daemon surface, so every table below spans the two of them.
const ARN_LIST_READS: [ArnListRead; 2] = [
    (
        "DescribeDaemonDeployments",
        "daemonDeploymentArns",
        "daemon-deployment",
        "daemonDeployments",
        "daemonDeploymentArn",
        DEPLOYMENT_ARNS_INVALID,
    ),
    (
        "DescribeDaemonRevisions",
        "daemonRevisionArns",
        "daemon-revision",
        "daemonRevisions",
        "daemonRevisionArn",
        REVISION_ARN_INVALID,
    ),
];

/// The daemon one cluster of this account holds, with the ARNs of the rollout its create
/// started and of the revision that rollout deploys — the two entries the reads below resolve.
struct Held {
    router: MultiServiceRouter,
    cluster: String,
    deployment: String,
    revision: String,
    daemon: String,
}

impl Held {
    /// The ARN this read resolves: the daemon's own rollout for the deployments read, and the
    /// revision that rollout deploys for the revisions read.
    fn resource(&self, resource_type: &str) -> &str {
        if resource_type == "daemon-deployment" {
            &self.deployment
        } else {
            &self.revision
        }
    }
}

/// One cluster holding one daemon, read back through the reads under test so the ARNs the
/// cases vary are the ones this service really minted.
async fn held_daemon(cluster: &str, provider: &str, family: &str) -> Held {
    const CASE: &str = "setup";
    let router = service();
    create_cluster(&router, cluster, CASE).await;
    let providers = [create_managed_provider(&router, cluster, provider, CASE).await];
    let definition = register_daemon_definition(&router, family, IMAGE, CASE).await;
    let (daemon, deployment) =
        create_daemon(&router, cluster, DAEMON, &providers, &definition, CASE).await;
    let body = ok(
        &router,
        "DescribeDaemonDeployments",
        json!({ "daemonDeploymentArns": [deployment.clone()] }),
        CASE,
    )
    .await;
    let reported = list(&body, "daemonDeployments", CASE);
    let revision = string(
        &reported
            .first()
            .unwrap_or_else(|| panic!("case {CASE:?}: expected the rollout, got {body}"))
            ["targetDaemonRevision"],
        "arn",
        CASE,
    );
    assert!(
        deployment.starts_with(&scoped_arn(
            SIGNED_REGION,
            ACCOUNT,
            "daemon-deployment",
            cluster,
            DAEMON,
            "",
        )) && revision.starts_with(&scoped_arn(
            SIGNED_REGION,
            ACCOUNT,
            "daemon-revision",
            cluster,
            DAEMON,
            "",
        )),
        "case {CASE:?}: expected the rollout and revision of this daemon, got \
         {deployment:?} and {revision:?}"
    );
    Held {
        router,
        cluster: cluster.to_string(),
        deployment,
        revision,
        daemon,
    }
}

/// The `(arn, reason)` pair of every entry a read reported on the `failures` channel.
fn reported_failures(body: &Value, case: &str) -> Vec<(String, String)> {
    list(body, "failures", case)
        .iter()
        .map(|failure| (string(failure, "arn", case), string(failure, "reason", case)))
        .collect()
}

#[tokio::test]
async fn a_daemon_read_refuses_an_entry_that_could_name_no_resource_of_this_endpoint() {
    let held = held_daemon("daemon-scope-refused", "mi-scope", "daemonscoperefused").await;

    for (operation, member, resource_type, _, _, expected) in ARN_LIST_READS {
        let resolves = held.resource(resource_type).to_string();
        // The rows differ along WHY the entry could name no resource of this endpoint: the
        // value is no ARN at all, the member carries no entry, the ARN's Region is another
        // endpoint's, its account is another caller's, and this endpoint holds neither the
        // cluster nor a daemon of the name its path carries — the last of those with an id of
        // the form the service mints, with the id of a resource it really minted, and beside an
        // entry that DOES resolve, so what is refused is the request rather than that entry's
        // own report.
        let minted_tail = resolves
            .rsplit_once('/')
            .map(|(_, id)| id.to_string())
            .unwrap_or_else(|| panic!("case {operation}: a daemon-scoped ARN, got {resolves:?}"));
        let rows: [(&str, Value); 7] = [
            ("a value that is no ARN at all", json!(["agents"])),
            ("a member that holds no entry at all", json!([])),
            (
                "an ARN of another Region, under the cluster and daemon this endpoint holds",
                json!([scoped_arn(
                    ANOTHER_REGION,
                    ACCOUNT,
                    resource_type,
                    &held.cluster,
                    DAEMON,
                    &minted_id(1)
                )]),
            ),
            (
                "an ARN of another account, under the cluster and daemon this endpoint holds",
                json!([scoped_arn(
                    SIGNED_REGION,
                    ANOTHER_ACCOUNT,
                    resource_type,
                    &held.cluster,
                    DAEMON,
                    &minted_id(1)
                )]),
            ),
            (
                "a cluster and a daemon this endpoint holds no record of",
                json!([scoped_arn(
                    SIGNED_REGION,
                    ACCOUNT,
                    resource_type,
                    "scope-nowhere",
                    "nosuchdaemon",
                    &minted_id(7)
                )]),
            ),
            (
                "a cluster and a daemon it holds no record of, with the id of a resource it \
                 minted",
                json!([scoped_arn(
                    SIGNED_REGION,
                    ACCOUNT,
                    resource_type,
                    "scope-nowhere",
                    "nosuchdaemon",
                    &minted_tail
                )]),
            ),
            (
                "that entry beside one that resolves",
                json!([
                    resolves.clone(),
                    scoped_arn(
                        SIGNED_REGION,
                        ACCOUNT,
                        resource_type,
                        "scope-nowhere",
                        "nosuchdaemon",
                        &minted_id(7)
                    )
                ]),
            ),
        ];

        for (row, entries) in rows {
            let case = format!("{operation} given {row}");
            let (code, message) =
                refusal(&held.router, operation, json!({ member: entries }), &case).await;
            assert_eq!(
                (code.as_str(), message.as_str()),
                (INVALID_PARAMETER, expected),
                "case {case:?}: expected the sentence this read words for an unusable {member} \
                 entry, got {code:?} with {message:?}"
            );
        }
    }
}

#[tokio::test]
async fn a_daemon_read_reports_an_entry_naming_a_cluster_or_daemon_it_holds_as_a_failure() {
    let held = held_daemon("daemon-scope-missing", "mi-missing", "daemonscopemissing").await;
    // A second cluster of this account that holds no daemon at all, so a row can name a
    // cluster this endpoint holds while the daemon under it is one it holds none of.
    const EMPTY_CLUSTER: &str = "daemon-scope-empty";
    create_cluster(&held.router, EMPTY_CLUSTER, "setup").await;

    for (operation, member, resource_type, reported, reported_arn, _) in ARN_LIST_READS {
        let resolves = held.resource(resource_type).to_string();
        // Each row names a cluster or a daemon this endpoint holds and resolves to no stored
        // resource all the same. They differ along HOW MUCH of the identifier this store holds
        // nothing under: only the id, the cluster segment swapped for one never created (the
        // daemon it names is still this account's), a daemon name this account holds none of
        // under a cluster it does hold, and a cluster of this account that holds no daemon at
        // all.
        let swapped = {
            let mut segments: Vec<&str> = resolves.split('/').collect();
            segments[1] = "scope-nowhere";
            segments.join("/")
        };
        let rows: [(&str, String); 4] = [
            (
                "an id this store holds nothing under",
                scoped_arn(
                    SIGNED_REGION,
                    ACCOUNT,
                    resource_type,
                    &held.cluster,
                    DAEMON,
                    &minted_id(999),
                ),
            ),
            (
                "a cluster this endpoint never held, under a daemon name it does hold",
                swapped,
            ),
            (
                "a daemon this endpoint holds none of, under a cluster it holds",
                scoped_arn(
                    SIGNED_REGION,
                    ACCOUNT,
                    resource_type,
                    &held.cluster,
                    "nosuchdaemon",
                    &minted_id(1),
                ),
            ),
            (
                "a cluster of this account that holds no daemon",
                scoped_arn(
                    SIGNED_REGION,
                    ACCOUNT,
                    resource_type,
                    EMPTY_CLUSTER,
                    DAEMON,
                    &minted_id(1),
                ),
            ),
        ];

        for (row, entry) in rows {
            let case = format!("{operation} given an entry under {row}");
            // Alone, and beside the entry that resolves: one unresolvable entry never costs
            // the caller the resources it could have had.
            let body = ok(
                &held.router,
                operation,
                json!({ member: [entry.clone()] }),
                &case,
            )
            .await;
            assert!(
                list(&body, reported, &case).is_empty(),
                "case {case:?}: expected no resource reported, got {body}"
            );
            assert_eq!(
                reported_failures(&body, &case),
                vec![(entry.clone(), "MISSING".to_string())],
                "case {case:?}: expected the entry echoed as MISSING, got {body}"
            );

            let case = format!("{case}, beside one that resolves");
            let body = ok(
                &held.router,
                operation,
                json!({ member: [resolves.clone(), entry.clone()] }),
                &case,
            )
            .await;
            assert_eq!(
                list(&body, reported, &case)
                    .iter()
                    .map(|resource| string(resource, reported_arn, &case))
                    .collect::<Vec<String>>(),
                vec![resolves.clone()],
                "case {case:?}: expected the resource that resolves, got {body}"
            );
            assert_eq!(
                reported_failures(&body, &case),
                vec![(entry.clone(), "MISSING".to_string())],
                "case {case:?}: expected the unresolvable entry echoed as MISSING, got {body}"
            );
        }
    }

    // The reads above only report: the daemon they read around is still the one the create
    // made, in the status it answered.
    const CASE: &str = "the daemon after the reads";
    let body = ok(
        &held.router,
        "DescribeDaemon",
        json!({ "daemonArn": held.daemon }),
        CASE,
    )
    .await;
    assert_eq!(
        string(&body["daemon"], "status", CASE),
        "ACTIVE",
        "case {CASE:?}: expected the reads to leave the daemon as it was, got {body}"
    );
}

#[tokio::test]
async fn a_daemon_read_reports_an_entry_under_a_daemon_whose_delete_was_carried_out() {
    let held = held_daemon("daemon-scope-deleted", "mi-deleted", "daemonscopedeleted").await;
    const CASE: &str = "a daemon whose delete was carried out";
    ok(
        &held.router,
        "DeleteDaemon",
        json!({ "daemonArn": held.daemon }),
        CASE,
    )
    .await;
    // The delete is a DRAIN the clock carries out, so the case waits for the CONDITION it is
    // about — the daemon having left its cluster's listing — rather than for a span.
    poll_until(
        CASE,
        "the deleted daemon to leave the listing",
        || {
            ok(
                &held.router,
                "ListDaemons",
                json!({ "clusterArn": held.cluster }),
                CASE,
            )
        },
        |body| match &body["daemonSummariesList"] {
            Value::Null => true,
            Value::Array(listed) => listed.is_empty(),
            _ => false,
        },
    )
    .await;

    // A daemon this account DELETED is a daemon it held a record of, so an entry under its
    // name is still a usable identifier: the read answers it on the `failures` channel rather
    // than refusing the request that carried it.
    for (operation, member, resource_type, reported, _, _) in ARN_LIST_READS {
        let entry = scoped_arn(
            SIGNED_REGION,
            ACCOUNT,
            resource_type,
            "scope-nowhere",
            DAEMON,
            &minted_id(5),
        );
        let case = format!("{operation} given an entry under {CASE}");
        let body = ok(
            &held.router,
            operation,
            json!({ member: [entry.clone()] }),
            &case,
        )
        .await;
        assert!(
            list(&body, reported, &case).is_empty(),
            "case {case:?}: expected no resource reported, got {body}"
        );
        assert_eq!(
            reported_failures(&body, &case),
            vec![(entry.clone(), "MISSING".to_string())],
            "case {case:?}: expected the entry echoed as MISSING, got {body}"
        );
    }
}
