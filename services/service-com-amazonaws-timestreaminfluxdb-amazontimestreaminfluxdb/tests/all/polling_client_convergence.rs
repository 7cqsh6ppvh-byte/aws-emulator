// SPDX-License-Identifier: CC0-1.0

//! How a POLLING CLIENT observes this service's asynchronous lifecycle.
//!
//! RULE: every status transition this service announces is DUE by the time the probe a
//! polling client issues once the announcing call answers arrives. The settle is dated from
//! that call and materialised by the first report of the record
//! (`influxdb::state::TRANSITION_SPAN`), so such a client pays NO poll interval of its own
//! per transition, and a workflow that CHAINS several of them — provision a DB instance and
//! wait for it, back it up and wait for the backup, restore the backup and wait for the
//! resource it mints — converges in the time the chain itself takes rather than in the sum
//! of the client's probe intervals.
//!
//! The rule is asserted the way a client observes it: by COUNTING the probes a poll loop
//! needs. One probe per leg is the rule; a leg that needs two has left the client sleeping
//! a whole interval of its own for a settle the announcing call already dated. The rows
//! span every leg of this service's lifecycle and all three record families it settles —
//! the DB-instance provision, each reconfiguration the modelled `Status` enum names
//! separately, a restart, the on-demand DB backup, a restore that mints a resource, a
//! restore in place, and the composite DB-cluster provision whose nodes settle before it
//! does — across two Regions and both single- and multi-AZ deployments.
//!
//! Nothing here sleeps or waits a span out: the poll loop looks again only while the
//! record still reports the transient status, and bounds itself by a deadline far above any
//! work an emulator does. Every status named is a member of the modelled `Status`,
//! `DbBackupStatus`, `ClusterStatus` and `RestoreStatus` enums (`smithy_query(query="shape",
//! shape="Status,DbBackupStatus,ClusterStatus,RestoreStatus")`), and the restore modes are
//! the members of `RestoreMode`.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_timestreaminfluxdb_amazontimestreaminfluxdb as influxdb;
use smithy_server_runtime::MultiServiceRouter;

use crate::db_instance_lifecycle::{call_in, ok, router, router_and_engine};

/// How long a polling client waits before looking again. Short, because the rule is that no
/// row ever waits at all: a row that sleeps even once has already failed its probe count.
const PROBE_INTERVAL: Duration = Duration::from_millis(50);

/// How long this suite waits for a terminal status before giving up — far above any work
/// this emulator does for one record, so a loaded host cannot fail a row that is about WHICH
/// probe observes the settle.
const SETTLE_DEADLINE: Duration = Duration::from_secs(30);

/// The probes a polling client needs per announced transition: the one it issues as soon as
/// the announcing call answers. More than that means it slept a probe interval of its own.
const PROBES_PER_TRANSITION: usize = 1;

/// One of the record families this service settles a transient status on: how a client
/// reads it back, and the status the clock owes it.
#[derive(Clone, Copy, Debug)]
enum Family {
    /// A DB instance, read with `GetDbInstance`.
    Instance,
    /// A DB backup, read with `GetDbBackup`.
    Backup,
    /// A DB cluster, read with `GetDbCluster`.
    Cluster,
}

impl Family {
    /// The reporting operation a client polls this family with.
    fn reader(self) -> &'static str {
        match self {
            Self::Instance => "GetDbInstance",
            Self::Backup => "GetDbBackup",
            Self::Cluster => "GetDbCluster",
        }
    }

    /// The input member that operation names the record with.
    fn identifier_member(self) -> &'static str {
        match self {
            Self::Instance | Self::Backup => "identifier",
            Self::Cluster => "dbClusterId",
        }
    }

    /// The settled status the clock owes a record of this family: `AVAILABLE` for the two
    /// compute families, `COMPLETED` for a backup being taken.
    fn terminal(self) -> &'static str {
        match self {
            Self::Instance | Self::Cluster => "AVAILABLE",
            Self::Backup => "COMPLETED",
        }
    }
}

/// Poll `id` the way a client drives an asynchronous lifecycle: look, and only while the
/// record still reports `transient` wait one probe interval and look again, until the
/// generous deadline passes. Hands back the terminal answer and HOW MANY probes it took.
async fn probes_to_terminal(
    router: &MultiServiceRouter,
    region: &str,
    family: Family,
    id: &str,
    transient: &str,
    case: &str,
) -> (Value, usize) {
    let started = Instant::now();
    let mut probes = 0;
    loop {
        probes += 1;
        let body = ok(
            case,
            call_in(
                router,
                region,
                family.reader(),
                json!({ family.identifier_member(): id }),
            )
            .await,
        );
        let status = body["status"].as_str().unwrap_or_default();
        if status == family.terminal() {
            return (body, probes);
        }
        assert_eq!(
            status,
            transient,
            "case {case:?}: a record the clock owes {} must report {transient} until it \
             does, got {body}",
            family.terminal()
        );
        assert!(
            started.elapsed() < SETTLE_DEADLINE,
            "case {case:?}: the clock-owed settle to {} never happened, last answer {body}",
            family.terminal()
        );
        tokio::time::sleep(PROBE_INTERVAL).await;
    }
}

/// Drive one leg as a polling client drives it, and assert the probe count the rule allows.
///
/// `announced` is what the announcing call reported, which must be the transient status —
/// the record is in flight when that call answers — and the answer the client's FIRST probe
/// gets back must be the settled one.
async fn poll_one_leg(
    router: &MultiServiceRouter,
    region: &str,
    family: Family,
    id: &str,
    announced: &str,
    transient: &str,
    case: &str,
) -> Value {
    assert_eq!(
        announced, transient,
        "case {case:?}: the call that announced this transition must report {transient}, \
         got {announced:?}"
    );
    let (settled, probes) =
        probes_to_terminal(router, region, family, id, transient, case).await;
    assert_eq!(
        probes, PROBES_PER_TRANSITION,
        "case {case:?}: a polling client needed {probes} probes to observe {}, expected \
         {PROBES_PER_TRANSITION} — every probe past the first is a poll interval of the \
         client's own, paid for a settle the announcing call already dated",
        family.terminal()
    );
    settled
}

/// One row of the table: the Region a whole lifecycle is driven in, and the create the
/// source DB instance is provisioned by.
struct Row {
    label: &'static str,
    region: &'static str,
    /// The name every record of this row is derived from; `DbResourceName` is 3..40
    /// characters of `^[a-zA-Z][a-zA-Z0-9]*(-[a-zA-Z0-9]+)*$`.
    name: &'static str,
    /// The `CreateDbInstance` body, built from the row's name.
    create: fn(&str) -> Value,
    /// A member of the modelled `DeploymentType` enum that is NOT the one [`Self::create`]
    /// asks for, so the reconfiguration leg that moves it really moves it.
    other_deployment_type: &'static str,
}

/// A create carrying only the model's `@required` members.
fn minimal_create(name: &str) -> Value {
    json!({
        "name": name,
        "password": "supersecret1",
        "dbInstanceType": "db.influx.medium",
        "allocatedStorage": 20,
        "vpcSubnetIds": ["subnet-aaa"],
        "vpcSecurityGroupIds": ["sg-aaa"],
    })
}

/// A create of a Multi-AZ standby pair, at the storage and port the row varies.
fn multi_az_create(name: &str) -> Value {
    json!({
        "name": name,
        "password": "supersecret2",
        "dbInstanceType": "db.influx.large",
        "allocatedStorage": 400,
        "dbStorageType": "InfluxIOIncludedT3",
        "deploymentType": "WITH_MULTIAZ_STANDBY",
        "vpcSubnetIds": ["subnet-aaa", "subnet-bbb"],
        "vpcSecurityGroupIds": ["sg-aaa", "sg-bbb"],
        "port": 1024,
        "networkType": "DUAL",
    })
}

/// Rows spanning what the rule generalises over: the Region, the deployment type, the
/// storage and port, and how many optional members the record carries.
fn rows() -> Vec<Row> {
    vec![
        Row {
            label: "a single-AZ instance in us-west-2",
            region: "us-west-2",
            name: "polling-source",
            create: minimal_create,
            other_deployment_type: "WITH_MULTIAZ_STANDBY",
        },
        Row {
            label: "a Multi-AZ pair in eu-central-1",
            region: "eu-central-1",
            name: "Polling-Source-2",
            create: multi_az_create,
            other_deployment_type: "SINGLE_AZ",
        },
    ]
}

/// The `id` of a record in a response body.
fn id_of(case: &str, body: &Value) -> String {
    body["id"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a string `id`, got {body}"))
        .to_string()
}

/// The status a response reports, as a `&str`.
fn status_of(case: &str, body: &Value) -> String {
    body["status"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a `status`, got {body}"))
        .to_string()
}

#[tokio::test]
async fn every_db_instance_transition_costs_a_polling_client_one_probe() {
    for row in rows() {
        // One router per row, so what the row asserts is about its own state alone.
        let router = router();
        let region = row.region;

        // The provision.
        let created = ok(
            row.label,
            call_in(&router, region, "CreateDbInstance", (row.create)(row.name)).await,
        );
        let id = id_of(row.label, &created);
        let case = format!("{}: the provision", row.label);
        poll_one_leg(
            &router,
            region,
            Family::Instance,
            &id,
            &status_of(&case, &created),
            "CREATING",
            &case,
        )
        .await;

        // Each reconfiguration the modelled `Status` enum names separately, then a restart:
        // one announcing call per leg, each judged by the probe that follows it.
        for (leg, operation, body, transient) in [
            (
                "a plain reconfiguration",
                "UpdateDbInstance",
                json!({ "identifier": &id, "allocatedStorage": 500 }),
                "UPDATING",
            ),
            (
                "an instance-type change",
                "UpdateDbInstance",
                json!({ "identifier": &id, "dbInstanceType": "db.influx.xlarge" }),
                "UPDATING_INSTANCE_TYPE",
            ),
            (
                "a deployment-type change",
                "UpdateDbInstance",
                json!({ "identifier": &id, "deploymentType": row.other_deployment_type }),
                "UPDATING_DEPLOYMENT_TYPE",
            ),
            (
                "a restart",
                "RebootDbInstance",
                json!({ "identifier": &id }),
                "REBOOTING",
            ),
        ] {
            let case = format!("{}: {leg}", row.label);
            let announced = ok(&case, call_in(&router, region, operation, body).await);
            poll_one_leg(
                &router,
                region,
                Family::Instance,
                &id,
                &status_of(&case, &announced),
                transient,
                &case,
            )
            .await;
        }
    }
}

#[tokio::test]
async fn a_chained_backup_and_restore_workflow_costs_one_probe_per_link() {
    for row in rows() {
        // One router per row, so what the row asserts is about its own state alone.
        let router = router();
        let region = row.region;

        // 1. Provision the source instance and wait for it.
        let case = format!("{}: the chain's provision", row.label);
        let created = ok(
            &case,
            call_in(&router, region, "CreateDbInstance", (row.create)(row.name)).await,
        );
        let source_id = id_of(&case, &created);
        poll_one_leg(
            &router,
            region,
            Family::Instance,
            &source_id,
            &status_of(&case, &created),
            "CREATING",
            &case,
        )
        .await;

        // 2. Take an on-demand backup of it and wait for the backup.
        let case = format!("{}: the chain's backup", row.label);
        let taken = ok(
            &case,
            call_in(
                &router,
                region,
                "CreateDbBackup",
                json!({
                    "name": format!("{}-backup", row.name),
                    "dbResourceId": &source_id,
                    "retentionDays": 1,
                }),
            )
            .await,
        );
        let backup_id = id_of(&case, &taken);
        let completed = poll_one_leg(
            &router,
            region,
            Family::Backup,
            &backup_id,
            &status_of(&case, &taken),
            "IN_PROGRESS",
            &case,
        )
        .await;
        assert_eq!(
            completed["dbResourceId"].as_str(),
            Some(source_id.as_str()),
            "case {case:?}: the backup must name the resource it was taken from, got \
             {completed}"
        );

        // 3. Restore the backup into a resource of its own and wait for THAT resource. The
        //    restore reports a status of its own (`RestoreStatus` has the one member
        //    RESTORING) and the id of what it minted, which is the record the client polls.
        let case = format!("{}: the chain's restore", row.label);
        let restored_name = format!("{}-restored", row.name);
        let restored = ok(
            &case,
            call_in(
                &router,
                region,
                "RestoreFromDbBackup",
                json!({
                    "name": &restored_name,
                    "dbBackupId": &backup_id,
                    "restoreMode": "NEW_RESOURCE",
                }),
            )
            .await,
        );
        let restored_id = restored["restoredDbResourceId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: expected a `restoredDbResourceId`, got {restored}"))
            .to_string();
        assert_ne!(
            restored_id, source_id,
            "case {case:?}: a restore to a new resource mints an id of its own"
        );
        let settled = poll_one_leg(
            &router,
            region,
            Family::Instance,
            &restored_id,
            restored["restoreStatus"].as_str().unwrap_or_default(),
            "RESTORING",
            &case,
        )
        .await;
        // The chain converged on the resource the restore asked for.
        assert_eq!(
            settled["name"].as_str(),
            Some(restored_name.as_str()),
            "case {case:?}: the restored instance carries the restore's name, got {settled}"
        );
        assert_eq!(
            settled["id"].as_str(),
            Some(restored_id.as_str()),
            "case {case:?}: the restored instance reads back under the id the restore \
             reported, got {settled}"
        );

        // 4. And a restore IN PLACE of that resource — the other member of `RestoreMode` —
        //    settles on the probe that follows it too, on the record it restored into.
        let case = format!("{}: the chain's restore in place", row.label);
        let in_place = ok(
            &case,
            call_in(
                &router,
                region,
                "RestoreFromDbBackup",
                json!({
                    "name": &restored_name,
                    "dbBackupId": &backup_id,
                    "restoreMode": "REPLACE_EXISTING",
                }),
            )
            .await,
        );
        assert_eq!(
            in_place["restoredDbResourceId"].as_str(),
            Some(restored_id.as_str()),
            "case {case:?}: a restore in place keeps the resource's id, got {in_place}"
        );
        poll_one_leg(
            &router,
            region,
            Family::Instance,
            &restored_id,
            in_place["restoreStatus"].as_str().unwrap_or_default(),
            "RESTORING",
            &case,
        )
        .await;

        // The source instance is still its own settled record: a chain that converged on
        // the restored resource left the one it started from alone.
        let source = ok(
            &case,
            call_in(
                &router,
                region,
                "GetDbInstance",
                json!({ "identifier": &source_id }),
            )
            .await,
        );
        assert_eq!(
            source["status"].as_str(),
            Some("AVAILABLE"),
            "case {case:?}: the source instance must still be available, got {source}"
        );
        assert_eq!(
            source["name"].as_str(),
            Some(row.name),
            "case {case:?}: the source instance keeps its own name, got {source}"
        );
    }
}

#[tokio::test]
async fn a_cluster_and_the_nodes_it_provisions_cost_a_polling_client_one_probe() {
    for row in rows() {
        // A cluster's only deployment type is gated behind an AWS Marketplace
        // subscription, granted through the store seam the way a buyer grants it out of
        // band of this API.
        let (router, engine) = router_and_engine();
        influxdb::state::subscribe_account_to_marketplace_offering(
            &*engine,
            influxdb::state::READ_REPLICAS_OFFERING,
        )
        .expect("the shared engine holds this service's store");
        let region = row.region;
        let case = format!("{}: the cluster provision", row.label);

        let created = ok(
            &case,
            call_in(
                &router,
                region,
                "CreateDbCluster",
                json!({
                    "name": format!("{}-cluster", row.name),
                    "dbInstanceType": "db.influx.medium",
                    "vpcSubnetIds": ["subnet-aaa", "subnet-bbb"],
                    "vpcSecurityGroupIds": ["sg-aaa"],
                }),
            )
            .await,
        );
        let cluster_id = created["dbClusterId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: expected a `dbClusterId`, got {created}"))
            .to_string();
        let announced = created["dbClusterStatus"].as_str().unwrap_or_default();
        poll_one_leg(
            &router,
            region,
            Family::Cluster,
            &cluster_id,
            announced,
            "CREATING",
            &case,
        )
        .await;

        // A composite is ready only once what it provisions is, so the same probe that
        // reported the cluster settled must find every node it provisioned settled too.
        let listed = ok(
            &case,
            call_in(&router, region, "ListDbInstances", json!({})).await,
        );
        let nodes = listed["items"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: expected an `items` list, got {listed}"));
        assert!(
            !nodes.is_empty(),
            "case {case:?}: a cluster provisions at least one DB instance, got {listed}"
        );
        for node in nodes {
            assert_eq!(
                node["status"].as_str(),
                Some("AVAILABLE"),
                "case {case:?}: a node of a settled cluster must be settled too, got {node}"
            );
        }
    }
}

/// How many create → wait → delete → identical re-create rounds the round-trip rows below
/// walk: more than one, so the cost of the SECOND provision of a name is counted too — one
/// leg that converges says nothing about a workflow that chains them.
const ROUND_TRIP_ROUNDS: usize = 3;

/// RULE, for the create-if-absent / re-provision pattern: every round of create → wait for
/// AVAILABLE → delete (which frees the name) → identical create → wait again costs the
/// polling client [`PROBES_PER_TRANSITION`] probe per provision, so the whole chain
/// converges in the probes the client issues rather than in one poll interval per round.
///
/// The duplicate name is refused while the instance that owns it is live — a STATE, not an
/// always-invalid input (`crate::db_instance_lifecycle` asserts that refusal's wording) —
/// and the re-create after the delete mints an id of its own. The rows are the suite's own:
/// two Regions, single- and multi-AZ, the minimal create and the one carrying every optional
/// member.
#[tokio::test]
async fn a_delete_and_identical_recreate_round_trip_costs_one_probe_per_round() {
    for row in rows() {
        // One router per row, so what the row asserts is about its own state alone.
        let router = router();
        let region = row.region;
        let mut minted: Vec<String> = Vec::new();

        for round in 1..=ROUND_TRIP_ROUNDS {
            let case = format!("{}: round {round} of the re-provision", row.label);

            // 1. The provision, which the client waits for.
            let created = ok(
                &case,
                call_in(&router, region, "CreateDbInstance", (row.create)(row.name)).await,
            );
            let id = id_of(&case, &created);
            assert!(
                !minted.contains(&id),
                "case {case:?}: a re-created instance mints an id of its own, got {id}, \
                 already used by {minted:?}"
            );

            // 2. While it is live the identical create is refused for the name it holds.
            let (status, conflict) =
                call_in(&router, region, "CreateDbInstance", (row.create)(row.name)).await;
            assert_eq!(
                status, 409,
                "case {case:?}: the name a live instance holds must be refused with the \
                 modelled conflict, got {status} with {conflict}"
            );

            // 3. The wait: one probe, counted.
            let settled = poll_one_leg(
                &router,
                region,
                Family::Instance,
                &id,
                &status_of(&case, &created),
                "CREATING",
                &case,
            )
            .await;
            assert_eq!(
                settled["id"].as_str(),
                Some(id.as_str()),
                "case {case:?}: the settled record is the one the create minted, got \
                 {settled}"
            );

            // 4. Exactly one live instance owns the name, and it is that one.
            let listed = ok(
                &case,
                call_in(&router, region, "ListDbInstances", json!({})).await,
            );
            let owners: Vec<&Value> = listed["items"]
                .as_array()
                .unwrap_or_else(|| panic!("case {case:?}: expected an `items` list, got {listed}"))
                .iter()
                .filter(|item| item["name"].as_str() == Some(row.name))
                .collect();
            assert_eq!(
                owners.len(),
                1,
                "case {case:?}: exactly one live instance owns the name, got {listed}"
            );
            assert_eq!(
                owners[0]["id"].as_str(),
                Some(id.as_str()),
                "case {case:?}: the instance owning the name is the one just created, got \
                 {listed}"
            );

            // 5. The delete frees the name and stops the id resolving, so the next round's
            //    identical create is accepted.
            let deleted = ok(
                &case,
                call_in(
                    &router,
                    region,
                    "DeleteDbInstance",
                    json!({ "identifier": &id }),
                )
                .await,
            );
            assert_eq!(
                status_of(&case, &deleted),
                "DELETING",
                "case {case:?}: the delete must report the record it removed as deleting, \
                 got {deleted}"
            );
            let (status, gone) = call_in(
                &router,
                region,
                "GetDbInstance",
                json!({ "identifier": &id }),
            )
            .await;
            assert_eq!(
                status, 404,
                "case {case:?}: the deleted id must stop resolving, got {status} with {gone}"
            );
            minted.push(id);
        }
    }
}
