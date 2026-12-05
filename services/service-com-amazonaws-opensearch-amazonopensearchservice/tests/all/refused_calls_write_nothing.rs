// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for what a REFUSED control-plane call leaves behind on a domain.
//!
//! Every case drives the real wire path — a `restJson1` HTTP request through the
//! multi-service router into the mounted service — so what is asserted is what a
//! client sees, not what a handler returns. The harness comes from
//! [`super::domain_lifecycle`] and the service-software precondition from
//! [`super::service_software_update`]; this suite adds no second copy of them.
//!
//! The rule under test: a call this service refuses is answered with a status, an
//! `x-amzn-errortype` and a message, and it changes NOTHING — every later read of the
//! domain reports exactly the state it reported before the refused call, so no record
//! the refused call would have minted (a started engine version upgrade and its history
//! entry, a dry-run analysis, a configuration revision, a cancelled change, a
//! maintenance action, a service software deployment) exists afterwards.
//!
//! Where [`super::domain_activity_gates`] pins WHICH refusal each call answers in each
//! state, this suite pins the other half: that the refusal is the whole of what
//! happened. The table is the product of the two things the rule generalises over — the
//! state the domain rests in (the four kinds of work
//! `DomainProcessingStatusType` has for a domain the service is working on, plus a
//! quiet domain) and the call refused in it (seven, each with its own modelled error) —
//! and the comparison is taken over seven reads of the domain at once, so a write
//! anywhere in the record is caught wherever it shows.
//!
//! Each case puts the domain into one state and then HOLDS it there, pushing the due
//! instants the clock would land out by an hour through
//! [`super::domain_lifecycle::hold_work`], so what is asserted is the state the domain
//! is in and not how fast the test machine ran.

use std::time::{Duration, SystemTime};

use serde_json::{json, Map, Value};
use service_com_amazonaws_opensearch_amazonopensearchservice::state::{
    ServiceSoftware, SoftwareDeployment, MAINTAINABLE_DATA_NODES, PROCESSING_STATUS_ACTIVE,
    PROCESSING_STATUS_CREATING, PROCESSING_STATUS_MODIFYING,
    PROCESSING_STATUS_UPDATING_SERVICE_SOFTWARE, PROCESSING_STATUS_UPGRADING_ENGINE_VERSION,
};

use super::domain_lifecycle::{hold_work, settled_domain, string_member, Answer, Emulator, PREFIX};
use super::service_software_update::{seed, with_update_available};

/// How far out a held record's due instants are pushed: long enough that no case below
/// can observe the clock landing the work it put in flight.
const HELD: Duration = Duration::from_secs(3600);

/// The engine version every domain here is created on, and one the catalog offers an
/// upgrade from (`GetCompatibleVersions`).
const ENGINE_VERSION: &str = "OpenSearch_2.11";

/// A version [`ENGINE_VERSION`] can be upgraded to, so an `UpgradeDomain` under test is
/// refused for the domain's state and not for its target.
const TARGET_VERSION: &str = "OpenSearch_2.17";

/// A `NodeId` no census publishes, inside `NodeId`'s `@length(min: 10, max: 40)`.
const ABSENT_NODE_ID: &str = "0123456789abcdef0123456789abcdef";

/// The release a domain of the deploying row runs, and the one waiting for it.
const CURRENT_RELEASE: &str = "R20250101";
const AVAILABLE_RELEASE: &str = "R20250601";

/// The state a row's domain rests in while the calls of that row are issued.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Resting {
    /// The provisioning a create starts.
    Creating,
    /// A configuration change `UpdateDomainConfig` started.
    Modifying,
    /// An engine version upgrade `UpgradeDomain` started.
    Upgrading,
    /// A service software deployment.
    Deploying,
    /// Nothing in flight at all.
    Quiet,
}

impl Resting {
    /// The `DomainProcessingStatus` a domain resting in this state reports.
    fn processing_status(self) -> &'static str {
        match self {
            Self::Creating => PROCESSING_STATUS_CREATING,
            Self::Modifying => PROCESSING_STATUS_MODIFYING,
            Self::Upgrading => PROCESSING_STATUS_UPGRADING_ENGINE_VERSION,
            Self::Deploying => PROCESSING_STATUS_UPDATING_SERVICE_SOFTWARE,
            Self::Quiet => PROCESSING_STATUS_ACTIVE,
        }
    }

    /// The domain name this row uses.
    fn domain(self) -> &'static str {
        match self {
            Self::Creating => "no-trace-creating",
            Self::Modifying => "no-trace-modifying",
            Self::Upgrading => "no-trace-upgrading",
            Self::Deploying => "no-trace-deploying",
            Self::Quiet => "no-trace-quiet",
        }
    }

    /// The calls this service REFUSES a domain resting in this state, each for its own
    /// modelled reason. A call a domain in this state can be served is left out: this
    /// suite is about what a refusal leaves behind, and a served call is expected to
    /// write.
    fn refused(self) -> Vec<Call> {
        match self {
            // A domain with work in flight refuses every call that would read its
            // nodes or start further work on it.
            Self::Creating | Self::Upgrading | Self::Deploying => vec![
                Call::VerboseDryRun,
                Call::AppliedChange,
                Call::Upgrade,
                Call::StartUpdate,
                Call::Rollback,
                Call::Cancel,
                Call::StartMaintenance,
            ],
            // The one state that holds a configuration change to cancel: the cancel is
            // SERVED there, so it is not a row of this table.
            Self::Modifying => vec![
                Call::VerboseDryRun,
                Call::AppliedChange,
                Call::Upgrade,
                Call::StartUpdate,
                Call::Rollback,
                Call::StartMaintenance,
            ],
            // A quiet domain takes every change asked of it; what it still refuses is a
            // call with nothing to act on — no change to cancel, no release to deploy,
            // no such node to maintain — and those refusals must write nothing either.
            Self::Quiet => vec![Call::Cancel, Call::StartUpdate, Call::StartMaintenance],
        }
    }
}

/// One call under test, as the request it is on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Call {
    /// `UpdateDomainConfig` as a VERBOSE dry run — the one that "runs an additional
    /// check to validate the changes you're making".
    VerboseDryRun,
    /// `UpdateDomainConfig` applying the change for real.
    AppliedChange,
    /// `UpgradeDomain`.
    Upgrade,
    /// `StartServiceSoftwareUpdate`.
    StartUpdate,
    /// `RollbackServiceSoftwareUpdate`.
    Rollback,
    /// `CancelDomainConfigChange`.
    Cancel,
    /// `StartDomainMaintenance` naming a node no census publishes.
    StartMaintenance,
}

impl Call {
    /// Issue this call against `name`.
    async fn issue(self, emulator: &Emulator, name: &str) -> Answer {
        // The same change in both update rows, so the two differ only in whether the
        // request asks for a dry run — which is what the rule separates them by.
        let change = json!({
            "ClusterConfig": {
                "InstanceType": "r6g.xlarge.search",
                "InstanceCount": MAINTAINABLE_DATA_NODES,
            },
        });
        match self {
            Self::VerboseDryRun => {
                let mut body = change;
                body["DryRun"] = json!(true);
                body["DryRunMode"] = json!("Verbose");
                emulator.update_config(name, body).await
            }
            Self::AppliedChange => emulator.update_config(name, change).await,
            Self::Upgrade => {
                emulator
                    .call(
                        "POST",
                        &format!("{PREFIX}/opensearch/upgradeDomain"),
                        Some(json!({ "DomainName": name, "TargetVersion": TARGET_VERSION })),
                    )
                    .await
            }
            Self::StartUpdate => {
                emulator
                    .call(
                        "POST",
                        &format!("{PREFIX}/opensearch/serviceSoftwareUpdate/start"),
                        Some(json!({ "DomainName": name })),
                    )
                    .await
            }
            Self::Rollback => {
                emulator
                    .call(
                        "POST",
                        &format!("{PREFIX}/opensearch/serviceSoftwareUpdate/rollback"),
                        Some(json!({ "DomainName": name })),
                    )
                    .await
            }
            Self::Cancel => {
                emulator
                    .call(
                        "POST",
                        &format!("{PREFIX}/opensearch/domain/{name}/config/cancel"),
                        Some(json!({})),
                    )
                    .await
            }
            Self::StartMaintenance => {
                emulator
                    .call(
                        "POST",
                        &format!("{PREFIX}/opensearch/domain/{name}/domainMaintenance"),
                        Some(json!({
                            "Action": "RESTART_SEARCH_PROCESS",
                            "NodeId": ABSENT_NODE_ID,
                        })),
                    )
                    .await
            }
        }
    }
}

/// Every read the snapshot below is taken over: the domain itself, its configuration,
/// the change it is applying, the dry-run analysis a verbose dry run would have
/// recorded, the maintenance actions running on it, and the engine version upgrade it
/// is running with that upgrade's history.
///
/// Between them they report every record the calls under test would have written, so a
/// refused call that wrote one shows up here whichever record it touched.
fn reads(name: &str) -> Vec<(&'static str, String)> {
    vec![
        ("DescribeDomain", format!("{PREFIX}/opensearch/domain/{name}")),
        (
            "DescribeDomainConfig",
            format!("{PREFIX}/opensearch/domain/{name}/config"),
        ),
        (
            "DescribeDomainChangeProgress",
            format!("{PREFIX}/opensearch/domain/{name}/progress"),
        ),
        (
            "DescribeDryRunProgress",
            format!("{PREFIX}/opensearch/domain/{name}/dryRun"),
        ),
        (
            "ListDomainMaintenances",
            format!("{PREFIX}/opensearch/domain/{name}/domainMaintenances"),
        ),
        (
            "GetUpgradeStatus",
            format!("{PREFIX}/opensearch/upgradeDomain/{name}/status"),
        ),
        (
            "GetUpgradeHistory",
            format!("{PREFIX}/opensearch/upgradeDomain/{name}/history"),
        ),
    ]
}

/// What every read of `name` answers right now: each read's status and body, keyed by
/// the operation that served it. A refusal is part of the snapshot too — a read that
/// refuses has to go on refusing the same way.
async fn snapshot(emulator: &Emulator, name: &str) -> Value {
    let mut taken = Map::new();
    for (operation, uri) in reads(name) {
        let answer = emulator.call("GET", &uri, None).await;
        taken.insert(
            operation.to_string(),
            json!({ "status": answer.status, "body": settled(&answer.body) }),
        );
    }
    Value::Object(taken)
}

/// `value` with every `ProgressPercent` member dropped, wherever it sits.
///
/// How far through a step the work in flight is is the one member of these answers a
/// read derives from the clock rather than from the record, so comparing it would
/// compare how fast the host ran rather than what a refused call wrote. Everything
/// else a read answers — which records exist, their identities, their statuses and
/// their counts — stays in the comparison.
fn settled(value: &Value) -> Value {
    match value {
        Value::Object(members) => Value::Object(
            members
                .iter()
                .filter(|(member, _)| member.as_str() != "ProgressPercent")
                .map(|(member, held)| (member.clone(), settled(held)))
                .collect::<Map<String, Value>>(),
        ),
        Value::Array(elements) => Value::Array(elements.iter().map(settled).collect()),
        other => other.clone(),
    }
}

/// `CreateDomain` for `name`, with enough data nodes that one of them could be taken
/// out for maintenance — so every call under test is one a QUIET domain of this shape
/// can serve, and a refusal is about the state and nothing else.
async fn create(emulator: &Emulator, name: &str) {
    let answer = emulator
        .create(json!({
            "DomainName": name,
            "EngineVersion": ENGINE_VERSION,
            "ClusterConfig": {
                "InstanceType": "r6g.large.search",
                "InstanceCount": MAINTAINABLE_DATA_NODES,
            },
        }))
        .await;
    assert_eq!(
        answer.status, 200,
        "case CreateDomain({name:?}): expected 200, got {} with {:?}",
        answer.status, answer.body
    );
}

/// Every row of the table, in the order the case below walks them.
const ROWS: [Resting; 5] = [
    Resting::Creating,
    Resting::Modifying,
    Resting::Upgrading,
    Resting::Deploying,
    Resting::Quiet,
];

/// Create the domain of every row at once, and hold the one row whose domain is
/// supposed to rest in its own provisioning.
///
/// The provisioning of all of them is then owed at the same instant, so the rows that
/// need a created domain wait for ONE span between them rather than one each.
async fn create_all(emulator: &Emulator) {
    for resting in ROWS {
        create(emulator, resting.domain()).await;
    }
    hold_work(emulator, Resting::Creating.domain(), HELD);
}

/// Put the already-created domain of `resting` into that state and hold it there, and
/// answer its name.
async fn resting_domain(emulator: &Emulator, resting: Resting) -> &'static str {
    let name = resting.domain();
    if resting != Resting::Creating {
        // Wait for the CONDITION a client waits for — the domain reporting itself
        // created with nothing in flight — so the state a row then puts in flight is
        // the only thing in flight on it.
        settled_domain(emulator, name).await;
    }
    match resting {
        Resting::Creating | Resting::Quiet => {}
        Resting::Modifying => {
            let answer = emulator
                .update_config(
                    name,
                    json!({ "AccessPolicies": "{\"Version\":\"2012-10-17\"}" }),
                )
                .await;
            assert_eq!(
                answer.status, 200,
                "case UpdateDomainConfig({name:?}): expected the change to be accepted, got {} \
                 with {:?}",
                answer.status, answer.body
            );
        }
        Resting::Upgrading => {
            let answer = Call::Upgrade.issue(emulator, name).await;
            assert_eq!(
                answer.status, 200,
                "case UpgradeDomain({name:?}): expected the upgrade to start, got {} with {:?}",
                answer.status, answer.body
            );
        }
        Resting::Deploying => seed(
            emulator,
            name,
            ServiceSoftware {
                deployment: Some(SoftwareDeployment {
                    target_version: AVAILABLE_RELEASE.to_string(),
                    completes_at: SystemTime::now() + HELD,
                    rollback: false,
                }),
                ..with_update_available(CURRENT_RELEASE, AVAILABLE_RELEASE)
            },
        ),
    }
    hold_work(emulator, name, HELD);
    name
}

#[tokio::test]
async fn a_refused_call_leaves_the_domain_exactly_as_it_was() {
    let emulator = Emulator::new();
    create_all(&emulator).await;

    for resting in ROWS {
        let name = resting_domain(&emulator, resting).await;
        let described = emulator.describe(name).await;
        assert_eq!(
            string_member(
                &described.body["DomainStatus"],
                "DomainProcessingStatus",
                &format!("DescribeDomain({name:?})"),
            ),
            resting.processing_status(),
            "case {resting:?}: the domain must rest in the state the row is about, got {:?}",
            described.body
        );

        // The state before any call of this row: what every read answers while the
        // domain rests. Taken twice, because a comparison against it only means
        // anything if the reads do not move on their own — reading a domain is not
        // allowed to change what a later reader sees either.
        let before = snapshot(&emulator, name).await;
        let again = snapshot(&emulator, name).await;
        assert_eq!(
            again, before,
            "case {resting:?}: the reads this case compares must answer a resting domain the \
             same way twice"
        );

        for call in resting.refused() {
            let case = format!("{call:?}({resting:?})");
            let answer = call.issue(&emulator, name).await;
            // A refusal is a status, an error type and a message — all three, because a
            // client branches on the code and reports the sentence.
            assert!(
                answer.status >= 400,
                "case {case}: expected the call to be refused, got {} with {:?}",
                answer.status,
                answer.body
            );
            assert!(
                answer.error.is_some() && answer.body["message"].is_string(),
                "case {case}: expected the refusal to carry an error type and a message, got {:?} \
                 with {:?}",
                answer.error,
                answer.body
            );

            // ... and the refusal is the whole of what happened: nothing the call would
            // have written exists.
            let after = snapshot(&emulator, name).await;
            assert_eq!(
                after, before,
                "case {case}: a refused call must leave the domain exactly as it was"
            );
        }
    }
}
