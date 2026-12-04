// SPDX-License-Identifier: CC0-1.0

//! An Aurora stack — an `AWS::RDS::DBCluster` plus the `AWS::RDS::DBInstance` that is its
//! writer — deploys through CloudFormation, is updated and is deleted, and every call the
//! deployment makes to Amazon RDS is the one that service takes.
//!
//! Two rules under test, one per suite below.
//!
//! **A stack deployment reports one event per transition it really made.** The old physical
//! resource of a replacement is taken down once, in the cleanup phase that follows the change
//! going through, so a client reading `DescribeStackEvents` sees exactly one
//! `DELETE_IN_PROGRESS`/`DELETE_COMPLETE` pair for it and nothing afterwards. A resource the
//! deployment WITHHELD for a later pass — its declaration reads a value a resource it depends
//! on has not published yet, which is where an Aurora writer stands when the cluster it names
//! is being replaced — has changed nothing yet, so whatever it would replace is still the
//! resource in force and the pass that carries the change out is the one that takes it down.
//! Why it matters: a client that drives a deployment off its event stream — a CDK or Terraform
//! convergence loop, a console poll, a deployment script that reconciles what the stack did —
//! reads a repeated removal as a second resource going away, and the removal reported first
//! takes the database down while the stack is still mid-update.
//!
//! **A declared property that is a member of the owning service's DELETE rather than of its
//! create or its modify is withheld from those two calls and carried on the delete.** A
//! declaration stating one is not a declaration CloudFormation cannot deploy: the property
//! says what becomes of the resource's data when the stack removes it. `DeleteDBCluster`
//! takes `DeleteAutomatedBackups` (`smithy_query(query="operation",
//! operation="DeleteDBCluster")`) and neither `CreateDBCluster` nor `ModifyDBCluster` has a
//! member for it, exactly as `DeleteDBInstance` takes the DB instance's own.
//!
//! The rows of the first suite differ along WHICH declaration the update changes, the class
//! that rule generalises over: the writer alone (its own identifier, which `ModifyDBInstance`
//! cannot change), the cluster — whose replacement carries the writer with it, since an
//! instance's `DBClusterIdentifier` is create-only — under an `UpdateReplacePolicy` that
//! RETAINS the superseded cluster, and the same change with the cluster's default policy,
//! which deletes it — and each of those two rows observes the superseded cluster's fate
//! through Amazon RDS's own read. The rows of the second differ along the FORM the declared value takes,
//! both of the two a template may write a Boolean property in, and each row's value is
//! observed in what the delete LEAVES BEHIND: the cluster's automated backup outlives the
//! stack only where the delete carried `false`. Every wait polls for the CONDITION under a
//! generous deadline.
//!
//! Two crates have to agree for either rule to hold (CloudFormation deploys the change and
//! makes the calls; Amazon RDS owns the cluster and the instance), so the suite lives here.

use std::time::Instant;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{block_of, elements, members_of, opt_element};
use crate::rds_cluster_lifecycle_calls::{build_router, query, rds, DEADLINE, LOOK};

/// The logical ids the templates below declare.
const CLUSTER_LOGICAL_ID: &str = "Cluster";
const WRITER_LOGICAL_ID: &str = "Writer";

/// The engine the cluster and its writer run, and the class an Aurora Serverless v2 writer
/// is provisioned with.
const ENGINE: &str = "aurora-postgresql";
const WRITER_CLASS: &str = "db.serverless";

/// The master user every declared cluster carries, and its password — test credentials, and
/// the only place in this suite they appear.
const MASTER_USER: &str = "emuadmin";
const MASTER_PASSWORD: &str = "emu-Secret-99";

/// The statuses a deployment settles in.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";
const UPDATE_COMPLETE: &str = "UPDATE_COMPLETE";
const DELETE_COMPLETE: &str = "DELETE_COMPLETE";

/// One row of the replacement suite: the stack, what the update changes, and what becomes of
/// a superseded cluster.
struct Row {
    case: &'static str,
    stack: &'static str,
    /// Whether the update re-declares the CLUSTER's identifier, which is create-only — so the
    /// cluster is replaced and the writer, whose `DBClusterIdentifier` is create-only too, is
    /// replaced with it. A row that does not re-declares only the writer's own identifier.
    replaces_the_cluster: bool,
    /// The `UpdateReplacePolicy` the cluster declaration carries, or none at all — whose
    /// documented default is to delete the superseded resource.
    cluster_update_replace_policy: Option<&'static str>,
}

/// The `UpdateReplacePolicy` that "keeps the resource without deleting" the one an update
/// replaced, which is what a row declaring it asserts of the superseded cluster.
const RETAIN: &str = "Retain";

const ROWS: &[Row] = &[
    Row {
        case: "the writer alone is replaced",
        stack: "xsvc-aurora-writer-replaced",
        replaces_the_cluster: false,
        cluster_update_replace_policy: None,
    },
    Row {
        // The recorded case: the cluster is replaced and the old one retained, which carries
        // the writer's replacement with it.
        case: "the retained cluster and its writer are both replaced",
        stack: "xsvc-aurora-retained-cluster",
        replaces_the_cluster: true,
        cluster_update_replace_policy: Some(RETAIN),
    },
    Row {
        case: "the cluster and its writer are both replaced and the old cluster deleted",
        stack: "xsvc-aurora-deleted-cluster",
        replaces_the_cluster: true,
        cluster_update_replace_policy: None,
    },
];

/// One CloudFormation call over its awsQuery wire.
async fn cloudformation(
    router: &MultiServiceRouter,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
    query(router, "cloudformation", "2010-05-15", action, members).await
}

/// The template of one replacement row's revision: the cluster under `cluster`, and the
/// writer in it under `writer`.
fn template(row: &Row, cluster: &str, writer: &str) -> String {
    let mut declared_cluster = serde_json::Map::new();
    declared_cluster.insert("Type".to_string(), json!("AWS::RDS::DBCluster"));
    if let Some(policy) = row.cluster_update_replace_policy {
        declared_cluster.insert("UpdateReplacePolicy".to_string(), json!(policy));
    }
    declared_cluster.insert(
        "Properties".to_string(),
        json!({
            "DBClusterIdentifier": cluster,
            "Engine": ENGINE,
            "MasterUsername": MASTER_USER,
            "MasterUserPassword": MASTER_PASSWORD,
            "DatabaseName": "appdb",
            // A member of the DELETE rather than of the create, carried so the delete the
            // stack makes can state what becomes of the cluster's automated backups.
            "DeleteAutomatedBackups": true,
            "Tags": [{ "Key": "owner", "Value": "emu" }],
        }),
    );
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Description": "an Aurora DB cluster and the DB instance that is its writer",
        "Resources": {
            CLUSTER_LOGICAL_ID: Value::Object(declared_cluster),
            WRITER_LOGICAL_ID: {
                "Type": "AWS::RDS::DBInstance",
                "Properties": {
                    "DBInstanceIdentifier": writer,
                    "DBClusterIdentifier": { "Ref": CLUSTER_LOGICAL_ID },
                    "Engine": ENGINE,
                    "DBInstanceClass": WRITER_CLASS,
                },
            },
        },
        "Outputs": {
            "WriterId": { "Value": { "Ref": WRITER_LOGICAL_ID } },
            "ClusterId": { "Value": { "Ref": CLUSTER_LOGICAL_ID } },
        },
    })
    .to_string()
}

/// Poll the stack addressed by `name` until it reports a status that is not in progress.
async fn settled_stack(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let deadline = Instant::now() + DEADLINE;
    let mut last = String::new();
    while Instant::now() < deadline {
        let (status, body) = cloudformation(router, "DescribeStacks", &[("StackName", name)]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: DescribeStacks answered {status} with {body}"
        );
        let reported = opt_element(&body, "StackStatus").unwrap_or_default();
        if !reported.ends_with("_IN_PROGRESS") {
            return reported;
        }
        last = body;
        tokio::time::sleep(LOOK).await;
    }
    panic!("case {case:?}: the stack {name} never settled; last answer: {last}")
}

/// Every `ResourceStatusReason` the stack recorded, so a deployment that settled elsewhere
/// reports WHY.
async fn reasons(router: &MultiServiceRouter, name: &str) -> Vec<String> {
    let (_, events) = cloudformation(router, "DescribeStackEvents", &[("StackName", name)]).await;
    elements(&events, "ResourceStatusReason")
}

/// Deploy `body` on `stack` with `action`, which must be accepted, and answer the stack's own
/// id together with the status it settled in.
async fn deploy(
    router: &MultiServiceRouter,
    case: &str,
    stack: &str,
    action: &str,
    body: &str,
) -> (String, String) {
    let (status, answered) = cloudformation(
        router,
        action,
        &[("StackName", stack), ("TemplateBody", body)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: {action} answered {status} with {answered}"
    );
    let stack_id = opt_element(&answered, "StackId").unwrap_or_default();
    (stack_id, settled_stack(router, case, stack).await)
}

/// Every `(ResourceStatus, PhysicalResourceId)` the stack recorded for `logical`, oldest
/// first.
async fn resource_events(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    logical: &str,
) -> Vec<(String, String)> {
    let (status, body) = cloudformation(router, "DescribeStackEvents", &[("StackName", name)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeStackEvents answered {status} with {body}"
    );
    let mut found: Vec<(String, String)> = members_of(&body)
        .into_iter()
        .filter(|member| opt_element(member, "LogicalResourceId").as_deref() == Some(logical))
        .map(|member| {
            (
                opt_element(member, "ResourceStatus").unwrap_or_default(),
                opt_element(member, "PhysicalResourceId").unwrap_or_default(),
            )
        })
        .collect();
    // `DescribeStackEvents` reports the most recent event first.
    found.reverse();
    found
}

/// The removal statuses the stack recorded for the physical resource `physical`.
fn removals_of(events: &[(String, String)], physical: &str) -> Vec<String> {
    events
        .iter()
        .filter(|(_, reported)| reported == physical)
        .filter(|(status, _)| status.starts_with("DELETE_"))
        .map(|(status, _)| status.clone())
        .collect()
}

/// The one removal a replaced physical resource is reported with.
fn one_removal() -> Vec<String> {
    vec![
        "DELETE_IN_PROGRESS".to_string(),
        "DELETE_COMPLETE".to_string(),
    ]
}

/// Whether Amazon RDS still holds the DB instance `identifier`.
async fn instance_is_held(router: &MultiServiceRouter, case: &str, identifier: &str) -> bool {
    let (status, body) = rds(
        router,
        "DescribeDBInstances",
        &[("DBInstanceIdentifier", identifier)],
    )
    .await;
    assert!(
        status == 200 || status == 404,
        "case {case:?}: DescribeDBInstances answered {status} with {body}"
    );
    status == 200
}

/// Poll Amazon RDS until it no longer holds the DB instance `identifier`.
async fn awaited_instance_removal(router: &MultiServiceRouter, case: &str, identifier: &str) {
    let deadline = Instant::now() + DEADLINE;
    while Instant::now() < deadline {
        if !instance_is_held(router, case, identifier).await {
            return;
        }
        tokio::time::sleep(LOOK).await;
    }
    panic!("case {case:?}: Amazon RDS still holds the DB instance {identifier}")
}

/// Rule: the stack deploys the cluster and its writer, the update's replacement removes the
/// superseded writer exactly once, and the stack's own deletion adds no second removal of it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_aurora_writer_replacement_is_removed_exactly_once() {
    for row in ROWS {
        let case = row.case;
        let router = build_router();
        let cluster_one = format!("{}-c1", row.stack);
        let cluster_two = format!("{}-c2", row.stack);
        let writer_one = format!("{}-w1", row.stack);
        let writer_two = format!("{}-w2", row.stack);

        // ---- The deployment the update is made against. ----
        let (stack_id, settled) = deploy(
            &router,
            case,
            row.stack,
            "CreateStack",
            &template(row, &cluster_one, &writer_one),
        )
        .await;
        assert_eq!(
            settled,
            CREATE_COMPLETE,
            "case {case:?}: expected {CREATE_COMPLETE}, got {settled:?} with resource failures \
             {:?}",
            reasons(&router, row.stack).await
        );
        // The stack's id, which is how a DELETED stack is still addressed.
        assert!(
            !stack_id.is_empty(),
            "case {case:?}: expected CreateStack to answer a stack id"
        );
        assert!(
            instance_is_held(&router, case, &writer_one).await,
            "case {case:?}: expected Amazon RDS to hold the writer the stack created"
        );

        // ---- The update, which replaces the writer. ----
        let updated_cluster = if row.replaces_the_cluster {
            cluster_two.clone()
        } else {
            cluster_one.clone()
        };
        let (_, settled) = deploy(
            &router,
            case,
            row.stack,
            "UpdateStack",
            &template(row, &updated_cluster, &writer_two),
        )
        .await;
        assert_eq!(
            settled,
            UPDATE_COMPLETE,
            "case {case:?}: expected {UPDATE_COMPLETE}, got {settled:?} with resource failures \
             {:?}",
            reasons(&router, row.stack).await
        );

        // The superseded writer is gone from Amazon RDS, and the one the update created is
        // there: the replacement really happened.
        awaited_instance_removal(&router, case, &writer_one).await;
        assert!(
            instance_is_held(&router, case, &writer_two).await,
            "case {case:?}: expected Amazon RDS to hold the writer the update created"
        );

        // ...and the stack reported that removal ONCE.
        let events = resource_events(&router, case, row.stack, WRITER_LOGICAL_ID).await;
        let removals = removals_of(&events, &writer_one);
        assert_eq!(
            removals,
            one_removal(),
            "case {case:?}: expected one removal of the replaced writer {writer_one}, got \
             {removals:?}; every event of {WRITER_LOGICAL_ID} was {events:?}"
        );

        // A row whose update replaced the CLUSTER too: the one the update created is there,
        // and what became of the one it replaced is that declaration's own
        // `UpdateReplacePolicy` — `Retain` "keeps the resource without deleting" it, so the
        // superseded cluster is still Amazon RDS's to serve, while the documented default
        // takes it down. Either way it happens AFTER the superseded writer that sat in it is
        // gone, which is the order the cleanup phase owes.
        if row.replaces_the_cluster {
            assert!(
                described_cluster(&router, case, &cluster_two).await.is_some(),
                "case {case:?}: expected Amazon RDS to hold the cluster the update created"
            );
            match row.cluster_update_replace_policy {
                Some(RETAIN) => assert!(
                    described_cluster(&router, case, &cluster_one).await.is_some(),
                    "case {case:?}: expected {RETAIN} to keep the superseded cluster \
                     {cluster_one}"
                ),
                _ => awaited_cluster_removal(&router, case, &cluster_one).await,
            }
        }

        // ---- The stack's own deletion, which takes down what it still holds. ----
        let (status, answered) =
            cloudformation(&router, "DeleteStack", &[("StackName", row.stack)]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: DeleteStack answered {status} with {answered}"
        );
        let settled = settled_stack(&router, case, &stack_id).await;
        assert_eq!(
            settled, DELETE_COMPLETE,
            "case {case:?}: expected {DELETE_COMPLETE}, got {settled:?} with resource failures \
             {:?}",
            reasons(&router, &stack_id).await
        );

        // The resource the stack held is gone, and the superseded writer is STILL reported
        // removed exactly once: the deletion owes no call about a resource the update's
        // cleanup already took down.
        awaited_instance_removal(&router, case, &writer_two).await;
        let events = resource_events(&router, case, &stack_id, WRITER_LOGICAL_ID).await;
        let removals = removals_of(&events, &writer_one);
        assert_eq!(
            removals,
            one_removal(),
            "case {case:?}: expected the replaced writer {writer_one} to be removed once over \
             the stack's whole life, got {removals:?}; every event of {WRITER_LOGICAL_ID} was \
             {events:?}"
        );
    }
}

/// One row of the delete-member suite: the form the declared value takes, and what the
/// delete the stack makes therefore leaves behind.
struct DeclaredValue {
    case: &'static str,
    stack: &'static str,
    /// What the template states for `DeleteAutomatedBackups` — both forms a template may
    /// write a Boolean property in, and both values it takes.
    declared: fn() -> Value,
    /// Whether the cluster's automated backup OUTLIVES the stack's delete, which is what the
    /// value the delete carries decides: `DeleteAutomatedBackups` "specifies whether to
    /// remove automated backups immediately after the DB cluster is deleted… the default is
    /// to remove automated backups immediately", so only a delete sending it FALSE leaves a
    /// retained backup behind — which is how a client observes that the member reached
    /// `DeleteDBCluster` at all.
    retains_the_backup: bool,
}

const DECLARED_VALUES: &[DeclaredValue] = &[
    DeclaredValue {
        case: "declared as the JSON boolean true",
        stack: "xsvc-aurora-delete-backups-bool",
        declared: || json!(true),
        retains_the_backup: false,
    },
    DeclaredValue {
        case: "declared as the string a template may write a boolean in",
        stack: "xsvc-aurora-delete-backups-text",
        declared: || json!("false"),
        retains_the_backup: true,
    },
];

/// `DBClusterAutomatedBackup$Status` of a backup that outlived the cluster it was taken of —
/// "automated backups for deleted clusters", as that member's own `status` filter documents
/// it.
const BACKUP_RETAINED: &str = "retained";

/// The error code Amazon RDS answers when no automated backup resolves
/// (`smithy_query(query="operation", operation="DescribeDBClusterAutomatedBackups")`).
const BACKUP_NOT_FOUND: &str = "DBClusterAutomatedBackupNotFoundFault";

/// The backup retention the cluster is declared with, and the one the in-place update moves
/// it to: `BackupRetentionPeriod` is a member of the create AND of `ModifyDBCluster`, so a
/// changed declaration of it is applied to the cluster the stack has.
const RETENTION_DECLARED: &str = "1";
const RETENTION_UPDATED: &str = "3";

/// The template of one delete-member row: the cluster alone, with the delete's own member
/// declared and the retention `retention` states.
fn cluster_template(row: &DeclaredValue, cluster: &str, retention: &str) -> String {
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Description": "a DB cluster whose declaration states what its delete carries",
        "Resources": {
            CLUSTER_LOGICAL_ID: {
                "Type": "AWS::RDS::DBCluster",
                "Properties": {
                    "DBClusterIdentifier": cluster,
                    "Engine": ENGINE,
                    "MasterUsername": MASTER_USER,
                    "MasterUserPassword": MASTER_PASSWORD,
                    "BackupRetentionPeriod": retention,
                    "DeleteAutomatedBackups": (row.declared)(),
                },
            },
        },
    })
    .to_string()
}

/// The `<DBCluster>` Amazon RDS reports for `identifier`, or `None` where it holds none.
async fn described_cluster(
    router: &MultiServiceRouter,
    case: &str,
    identifier: &str,
) -> Option<String> {
    let (status, body) = rds(
        router,
        "DescribeDBClusters",
        &[("DBClusterIdentifier", identifier)],
    )
    .await;
    assert!(
        status == 200 || status == 404,
        "case {case:?}: DescribeDBClusters answered {status} with {body}"
    );
    (status == 200)
        .then(|| block_of(&body, "DBCluster").map(str::to_string))
        .flatten()
}

/// Poll Amazon RDS until it no longer holds the DB cluster `identifier`.
async fn awaited_cluster_removal(router: &MultiServiceRouter, case: &str, identifier: &str) {
    let deadline = Instant::now() + DEADLINE;
    while Instant::now() < deadline {
        if described_cluster(router, case, identifier).await.is_none() {
            return;
        }
        tokio::time::sleep(LOOK).await;
    }
    panic!("case {case:?}: Amazon RDS still holds the DB cluster {identifier}")
}

/// Poll Amazon RDS until the cluster reports `retention` as its `BackupRetentionPeriod`.
async fn awaited_retention(
    router: &MultiServiceRouter,
    case: &str,
    identifier: &str,
    retention: &str,
) {
    let deadline = Instant::now() + DEADLINE;
    let mut last = None;
    while Instant::now() < deadline {
        let reported = described_cluster(router, case, identifier).await;
        let held = reported
            .as_deref()
            .and_then(|cluster| opt_element(cluster, "BackupRetentionPeriod"));
        if held.as_deref() == Some(retention) {
            return;
        }
        last = held;
        tokio::time::sleep(LOOK).await;
    }
    panic!(
        "case {case:?}: Amazon RDS never reported {retention} as the backup retention of \
         {identifier}; last reported {last:?}"
    )
}

/// Rule: a property that is a member of the owning service's DELETE is deployed — the create
/// and the in-place update it is no member of are made without it, and the delete carries it
/// — so a stack declaring one creates, updates and deletes like any other.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_delete_only_cluster_property_is_deployed() {
    for row in DECLARED_VALUES {
        let case = row.case;
        let router = build_router();
        let identifier = format!("{}-c", row.stack);

        let (stack_id, settled) = deploy(
            &router,
            case,
            row.stack,
            "CreateStack",
            &cluster_template(row, &identifier, RETENTION_DECLARED),
        )
        .await;
        assert_eq!(
            settled,
            CREATE_COMPLETE,
            "case {case:?}: expected {CREATE_COMPLETE}, got {settled:?} with resource failures \
             {:?}",
            reasons(&router, row.stack).await
        );
        awaited_retention(&router, case, &identifier, RETENTION_DECLARED).await;

        // The IN-PLACE update: the same cluster, with the one declared member the modify takes
        // moved — while the delete's own member is still declared beside it.
        let (_, settled) = deploy(
            &router,
            case,
            row.stack,
            "UpdateStack",
            &cluster_template(row, &identifier, RETENTION_UPDATED),
        )
        .await;
        assert_eq!(
            settled,
            UPDATE_COMPLETE,
            "case {case:?}: expected {UPDATE_COMPLETE}, got {settled:?} with resource failures \
             {:?}",
            reasons(&router, row.stack).await
        );
        awaited_retention(&router, case, &identifier, RETENTION_UPDATED).await;

        // ...and the delete the stack makes is one Amazon RDS takes: the cluster is gone.
        let (status, answered) =
            cloudformation(&router, "DeleteStack", &[("StackName", row.stack)]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: DeleteStack answered {status} with {answered}"
        );
        let settled = settled_stack(&router, case, &stack_id).await;
        assert_eq!(
            settled, DELETE_COMPLETE,
            "case {case:?}: expected {DELETE_COMPLETE}, got {settled:?} with resource failures \
             {:?}",
            reasons(&router, &stack_id).await
        );
        let deadline = Instant::now() + DEADLINE;
        while described_cluster(&router, case, &identifier).await.is_some() {
            assert!(
                Instant::now() < deadline,
                "case {case:?}: Amazon RDS still holds the DB cluster {identifier}"
            );
            tokio::time::sleep(LOOK).await;
        }

        // ...and the VALUE the delete carried is what decides whether the cluster's automated
        // backup outlived it, which is how a client observes that the declared member reached
        // `DeleteDBCluster` rather than being dropped on the way.
        let (status, backups) = rds(
            &router,
            "DescribeDBClusterAutomatedBackups",
            &[("DBClusterIdentifier", &identifier)],
        )
        .await;
        if row.retains_the_backup {
            assert_eq!(
                status, 200,
                "case {case:?}: a delete sending DeleteAutomatedBackups false keeps the \
                 cluster's automated backup, got {status} with {backups}"
            );
            assert_eq!(
                opt_element(&backups, "Status").as_deref(),
                Some(BACKUP_RETAINED),
                "case {case:?}: expected the kept backup in {BACKUP_RETAINED}, got {backups}"
            );
        } else {
            assert_eq!(
                status, 404,
                "case {case:?}: a delete that takes the documented default leaves no automated \
                 backup, got {status} with {backups}"
            );
            assert_eq!(
                opt_element(&backups, "Code").as_deref(),
                Some(BACKUP_NOT_FOUND),
                "case {case:?}: expected {BACKUP_NOT_FOUND}, got {backups}"
            );
        }
    }
}
