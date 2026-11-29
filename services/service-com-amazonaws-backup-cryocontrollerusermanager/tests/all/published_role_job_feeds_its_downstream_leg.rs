// SPDX-License-Identifier: CC0-1.0

//! What a backup performed under the role AWS's own instructions provision LEAVES BEHIND for
//! the legs a client builds on top of it — a copy of the recovery point, and a restore of the
//! protected resource — and what each of those legs publishes.
//!
//! The RULE under test: the backup is performed under the `IamRoleArn` the request named, and
//! the documents in force on that role include the ones an ATTACHED AWS-managed policy
//! publishes, so a role carrying the policy AWS publishes for the backup half of its service
//! role may create the recovery point and its job COMPLETES carrying a point the vault really
//! holds; that point is then the INPUT the downstream legs work from, so a copy job started
//! from it writes a point into the destination vault and a restore started from it re-creates
//! the protected resource in the service that OWNS it — and every state each of those jobs
//! moves into is published on the account's default bus as `source` `aws.backup` under the
//! `detail-type` of the KIND of job that moved, carrying that job's own stored members, so one
//! rule whose pattern names those detail-types hands every leg's envelope to its target.
//!
//! The rows differ along what the rule generalises over: WHICH downstream leg the recovery
//! point drives — a copy job into a second vault, and a restore of the table the backup was
//! taken of — and therefore which `detail-type` the rule has to be handed beside the backup
//! job's own. Each leg is asserted on the control plane's own read of its job, on the state the
//! leg really left in the component that OWNS it (the destination vault's recovery-point
//! listing, DynamoDB's own table read), and on the envelope the rule's target received.
//!
//! Sources. The envelope is in no Smithy model — AWS Backup's EventBridge notifications carry
//! `"source": "aws.backup"` with `"detail-type": "Backup Job State Change"`, `"Copy Job State
//! Change"` and `"Restore Job State Change"` — so every `detail` member asserted here is
//! compared against what the SAME job's control-plane read reports
//! (`smithy_query(query="operation", operation="DescribeBackupJob,DescribeCopyJob,DescribeRestoreJob",
//! model_path="services/service-com-amazonaws-backup-cryocontrollerusermanager/smithy-model/com-amazonaws-backup-cryocontrollerusermanager.json")`).
//! The per-resource-type grants come from the policy AWS publishes for the backup role (AWS
//! Backup, *Managed policies*, `AWSBackupServiceRolePolicyForBackup`), which is the policy AWS's
//! own instructions have a client attach; the restores half of that pair is what the restore's
//! own role carries. That a queue target's delivery is decided by the queue's own resource
//! policy is what `PutTargets` documents ("for Lambda functions, Amazon SNS topics and Amazon
//! SQS queues, EventBridge relies on resource-based policies").
//!
//! What is NOT asserted here, because it is asserted elsewhere:
//! `tests/all/backup_job_under_the_published_service_role.rs` owns the table over the documents
//! in force on a backup job's role, `tests/all/job_state_change_events.rs` owns the table over
//! which rule PATTERNS are owed which envelopes, and
//! `tests/all/restore_table_shape_and_contents.rs` owns what a restored table reproduces. What
//! only this suite reaches is the CHAIN: a job performed under the published role, the point it
//! left, the legs that work from that point, and the envelopes all three publish together.
//!
//! Every case drives real HTTP through the router. Backup, Amazon DynamoDB (which holds the
//! protected table and the table a restore re-creates), IAM (which holds the roles and the
//! attachments that decide what they may do), EventBridge and Amazon SQS are mounted beside one
//! another on ONE shared engine, because each of those decisions is put over the emulator's own
//! in-process callback.

use std::sync::Arc;
use std::time::Instant;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::backup_job_under_the_published_service_role::{attach_role_policy, BACKUP_POLICY_ARN};
use crate::job_state_change_events::{delivered_until, given_queue, given_rule, of_type};
use crate::plan_and_selection_refusals::create_role;
use crate::restore_job::{dynamodb, settled_restore, source_table};
use crate::vault_and_backup_job::{
    call, create_vault, settled_backup_job, start_job, string_at, vault_arn, POLL_DEADLINE, REGION,
};

/// The `source` and the three `detail-type` values this chain publishes under, spelled out here
/// rather than imported so a wrong constant in the implementation cannot make this suite pass.
const EVENT_SOURCE: &str = "aws.backup";
const BACKUP_JOB_STATE_CHANGE: &str = "Backup Job State Change";
const COPY_JOB_STATE_CHANGE: &str = "Copy Job State Change";
const RESTORE_JOB_STATE_CHANGE: &str = "Restore Job State Change";

/// The terminal state a performed job of each kind reports (model enums `BackupJobState`,
/// `CopyJobState`, `RestoreJobStatus`).
const COMPLETED: &str = "COMPLETED";

/// The `MessageCategory` a backup job that captured its resource reports (the example strings
/// the model's own documentation of `DescribeBackupJobOutput$MessageCategory` gives).
const SUCCESS_CATEGORY: &str = "SUCCESS";

/// The ARN of the policy AWS publishes for the RESTORES half of its service role, as the AWS
/// Managed Policy Reference spells it — what the restore's own role carries.
const RESTORES_POLICY_ARN: &str =
    "arn:aws:iam::aws:policy/service-role/AWSBackupServiceRolePolicyForRestores";

/// The service principal each role admits, as AWS Backup assumes it to perform the work.
const BACKUP_PRINCIPAL: &str = "backup.amazonaws.com";

/// The vault every row's backup is taken into, and the vault the copy row copies into.
const SOURCE_VAULT: &str = "leg-source";
const DESTINATION_VAULT: &str = "leg-destination";

/// The Backup resource type of the protected resource every row backs up, as a restore of it
/// has to name (`StartRestoreJobInput$ResourceType`).
const RESOURCE_TYPE: &str = "DynamoDB";

/// Backup, DynamoDB, IAM, EventBridge and Amazon SQS over ONE shared engine.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_backup_cryocontrollerusermanager::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_dynamodb_dynamodb_20120810::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_eventbridge_awsevents::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(service_com_amazonaws_sqs_amazonsqs::EmulatedService::new(
        engine,
    ));
    router
}

/// Which leg the recovery point the backup left drives.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Leg {
    /// A copy of the point into a second vault.
    Copy,
    /// A restore of the protected resource the point was taken of.
    Restore,
}

impl Leg {
    /// What the row is about, named in every assertion of it.
    fn case(self) -> &'static str {
        match self {
            Self::Copy => "the copy leg of a job performed under the published role",
            Self::Restore => "the restore leg of a job performed under the published role",
        }
    }

    /// A short, unique token for the resources this row creates.
    fn slug(self) -> &'static str {
        match self {
            Self::Copy => "copy",
            Self::Restore => "restore",
        }
    }

    /// The `detail-type` the leg's own move is published under.
    fn detail_type(self) -> &'static str {
        match self {
            Self::Copy => COPY_JOB_STATE_CHANGE,
            Self::Restore => RESTORE_JOB_STATE_CHANGE,
        }
    }
}

/// A trust document admitting [`BACKUP_PRINCIPAL`], so each role is one AWS Backup can assume
/// and only its PERMISSIONS decide what the work comes to.
fn backup_trust() -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": {"Service": BACKUP_PRINCIPAL},
            "Action": "sts:AssumeRole",
        }],
    })
    .to_string()
}

/// A role of this account under the service-role path, carrying `policy_arn` as an ATTACHED
/// AWS-managed policy — the role AWS's own instructions have a client provision. Answers the ARN
/// IAM minted for it, so what the request names is the value IAM holds.
async fn published_role(router: &MultiServiceRouter, name: &str, policy_arn: &str) -> String {
    let arn = create_role(router, "/service-role/", name, &backup_trust()).await;
    attach_role_policy(router, name, policy_arn).await;
    arn
}

/// The copy job `copy_job_id` once it reports the terminal state the clock owes it, looked for
/// again until it does or until [`POLL_DEADLINE`] passes: the wait is on the STATE, not on a
/// span.
async fn settled_copy_job(router: &MultiServiceRouter, case: &str, copy_job_id: &str) -> Value {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let (status, described) =
            call(router, "GET", &format!("/copy-jobs/{copy_job_id}"), None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected DescribeCopyJob 200, got {status} {described}"
        );
        let job = described.get("CopyJob").cloned().unwrap_or(Value::Null);
        if string_at(&job, "State") == COMPLETED {
            return job;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the copy job to settle within {POLL_DEADLINE:?}, got \
             {described}"
        );
        // Hand the runtime back, so the in-process clock pump is polled between attempts.
        ::tokio::task::yield_now().await;
    }
}

/// The `RecoveryPointArn`s the vault `vault` holds.
async fn points_in(router: &MultiServiceRouter, case: &str, vault: &str) -> Vec<String> {
    let (status, listed) = call(
        router,
        "GET",
        &format!("/backup-vaults/{vault}/recovery-points"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected ListRecoveryPointsByBackupVault 200 for {vault:?}, got \
         {status} {listed}"
    );
    listed["RecoveryPoints"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|point| string_at(point, "RecoveryPointArn"))
        .collect()
}

/// RULE: a job performed under the role carrying the published backup policy completes with a
/// recovery point the vault really holds; that point drives the downstream leg, which leaves its
/// own state in the component that owns it; and the backup job's move and the leg's move are
/// both published on the default bus and handed to the rule's target.
#[::tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_job_under_the_published_role_leaves_a_point_its_downstream_leg_works_from() {
    for leg in [Leg::Copy, Leg::Restore] {
        let case = leg.case();
        let router = emulator();

        // The role the backup is performed under: AWS Backup assumes it, and what it may do is
        // what the ATTACHED published policy says.
        let backup_role =
            published_role(&router, &format!("{}-backup-role", leg.slug()), BACKUP_POLICY_ARN)
                .await;

        // The protected resource, really held by the service that owns it.
        let table = format!("{}-orders", leg.slug());
        let table_arn = source_table(&router, &table, false).await;

        let (status, created) = create_vault(&router, SOURCE_VAULT, "{}").await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected CreateBackupVault {SOURCE_VAULT:?} 200, got {status} \
             {created}"
        );

        // The rule a client wires this automation to, installed BEFORE the backup so the job's
        // own move is delivered too, and the queue whose own policy admits the delivery.
        let (url, queue_arn) = given_queue(&router, case, &format!("{}-leg-queue", leg.slug())).await;
        given_rule(
            &router,
            case,
            &format!("{}-leg-rule", leg.slug()),
            &json!({
                "source": [EVENT_SOURCE],
                "detail-type": [BACKUP_JOB_STATE_CHANGE, leg.detail_type()],
            }),
            &[queue_arn],
        )
        .await;

        // The backup itself.
        let (status, started) = start_job(
            &router,
            &json!({
                "BackupVaultName": SOURCE_VAULT,
                "ResourceArn": &table_arn,
                "IamRoleArn": &backup_role,
            })
            .to_string(),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected StartBackupJob 200, got {status} {started}"
        );
        let backup_job_id = string_at(&started, "BackupJobId");
        let point = string_at(&started, "RecoveryPointArn");
        let backup_job = settled_backup_job(&router, case, &backup_job_id).await;
        let state = string_at(&backup_job, "State");
        assert_eq!(
            state, COMPLETED,
            "case {case:?}: a backup under the published policy is performed, got {state:?} in \
             {backup_job}"
        );
        let category = string_at(&backup_job, "MessageCategory");
        assert_eq!(
            category, SUCCESS_CATEGORY,
            "case {case:?}: a performed backup reports the success category, got {category:?} in \
             {backup_job}"
        );
        // The point is the vault's own: the leg below works from what the vault holds, not from
        // an ARN the start merely answered with.
        let held = points_in(&router, case, SOURCE_VAULT).await;
        assert_eq!(
            held,
            vec![point.clone()],
            "case {case:?}: the source vault holds exactly the point the job wrote, got {held:?}"
        );
        let (status, read_point) = call(
            &router,
            "GET",
            &format!("/backup-vaults/{SOURCE_VAULT}/recovery-points/{point}"),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected DescribeRecoveryPoint 200 for {point:?}, got {status} \
             {read_point}"
        );
        assert_eq!(
            string_at(&read_point, "ResourceArn"),
            table_arn,
            "case {case:?}: the point names the resource it was taken of, got {read_point}"
        );

        // The leg the point drives, and the state it leaves in the component that owns it.
        let (leg_job_id, leg_read) = match leg {
            Leg::Copy => {
                let (status, created) = create_vault(&router, DESTINATION_VAULT, "{}").await;
                assert_eq!(
                    status, 200,
                    "case {case:?}: expected CreateBackupVault {DESTINATION_VAULT:?} 200, got \
                     {status} {created}"
                );
                let destination_arn = vault_arn(REGION, DESTINATION_VAULT);
                let (status, copy_started) = call(
                    &router,
                    "PUT",
                    "/copy-jobs",
                    Some(
                        &json!({
                            "RecoveryPointArn": &point,
                            "SourceBackupVaultName": SOURCE_VAULT,
                            "DestinationBackupVaultArn": &destination_arn,
                            "IamRoleArn": &backup_role,
                        })
                        .to_string(),
                    ),
                )
                .await;
                assert_eq!(
                    status, 200,
                    "case {case:?}: expected StartCopyJob 200, got {status} {copy_started}"
                );
                let copy_job_id = string_at(&copy_started, "CopyJobId");
                let copy_job = settled_copy_job(&router, case, &copy_job_id).await;
                assert_eq!(
                    string_at(&copy_job, "SourceRecoveryPointArn"),
                    point,
                    "case {case:?}: the copy names the point it was made from, got {copy_job}"
                );
                // The copy's own point is one the DESTINATION vault holds.
                let copied = string_at(&copy_job, "DestinationRecoveryPointArn");
                let destination_points = points_in(&router, case, DESTINATION_VAULT).await;
                assert_eq!(
                    destination_points,
                    vec![copied.clone()],
                    "case {case:?}: the destination vault holds the point the copy wrote \
                     ({copied:?}), got {destination_points:?}"
                );
                (copy_job_id, copy_job)
            }
            Leg::Restore => {
                let restore_role = published_role(
                    &router,
                    &format!("{}-restore-role", leg.slug()),
                    RESTORES_POLICY_ARN,
                )
                .await;
                let restored_table = format!("{table}-restored");
                let (status, restore_started) = call(
                    &router,
                    "PUT",
                    "/restore-jobs",
                    Some(
                        &json!({
                            "RecoveryPointArn": &point,
                            "ResourceType": RESOURCE_TYPE,
                            "Metadata": {"targetTableName": &restored_table},
                            "IamRoleArn": &restore_role,
                        })
                        .to_string(),
                    ),
                )
                .await;
                assert_eq!(
                    status, 200,
                    "case {case:?}: expected StartRestoreJob 200, got {status} {restore_started}"
                );
                let restore_job_id = string_at(&restore_started, "RestoreJobId");
                let restore_job = settled_restore(&router, &restore_job_id).await;
                let status_reported = string_at(&restore_job, "Status");
                assert_eq!(
                    status_reported, COMPLETED,
                    "case {case:?}: a restore of a point the vault holds is performed, got \
                     {status_reported:?} in {restore_job}"
                );
                // The restored table is DynamoDB's own: the ARN the job reports is the one that
                // service answers for the table it now holds.
                let (status, described) = dynamodb(
                    &router,
                    "DescribeTable",
                    json!({"TableName": &restored_table}),
                )
                .await;
                assert_eq!(
                    status, 200,
                    "case {case:?}: expected DescribeTable 200 for {restored_table:?}, got \
                     {status} {described}"
                );
                let table_of_dynamodb = string_at(
                    described.get("Table").unwrap_or(&Value::Null),
                    "TableArn",
                );
                assert_eq!(
                    string_at(&restore_job, "CreatedResourceArn"),
                    table_of_dynamodb,
                    "case {case:?}: the job reports the resource DynamoDB holds, got \
                     {restore_job} against {described}"
                );
                (restore_job_id, restore_job)
            }
        };

        // What the rule's target received: the backup job's move and the leg's move, each
        // looked for again until it has been published rather than after a fixed span.
        let mut envelopes = Vec::new();
        delivered_until(
            &router,
            case,
            &url,
            &[(BACKUP_JOB_STATE_CHANGE, 1), (leg.detail_type(), 1)],
            &mut envelopes,
        )
        .await;
        for event in &envelopes {
            assert_eq!(
                event["source"],
                json!(EVENT_SOURCE),
                "case {case:?}: every envelope names AWS Backup as its source, got {event}"
            );
        }

        let backup_envelopes = of_type(&envelopes, BACKUP_JOB_STATE_CHANGE);
        assert_eq!(
            backup_envelopes.len(),
            1,
            "case {case:?}: the settle is the backup job's ONE published move, got \
             {backup_envelopes:?}"
        );
        let backup_detail = &backup_envelopes[0]["detail"];
        for (member, reported) in [
            ("backupJobId", "BackupJobId"),
            ("state", "State"),
            ("recoveryPointArn", "RecoveryPointArn"),
            ("resourceArn", "ResourceArn"),
            ("iamRoleArn", "IamRoleArn"),
        ] {
            assert_eq!(
                backup_detail[member], backup_job[reported],
                "case {case:?}: detail.{member} must be what DescribeBackupJob reports as \
                 {reported}, got {backup_detail} against {backup_job}"
            );
        }
        assert_eq!(
            backup_detail["state"],
            json!(COMPLETED),
            "case {case:?}: the published move is the state the clock owed, got {backup_detail}"
        );

        let leg_envelopes = of_type(&envelopes, leg.detail_type());
        assert_eq!(
            leg_envelopes.len(),
            1,
            "case {case:?}: the settle is the leg's ONE published move, got {leg_envelopes:?}"
        );
        let leg_detail = &leg_envelopes[0]["detail"];
        // The leg's envelope is that job's own stored state, and it names the point it worked
        // from — which is what a client chaining the next step reacts to.
        let (id_member, id_reported, state_member, point_member) = match leg {
            Leg::Copy => (
                "copyJobId",
                "CopyJobId",
                "state",
                "sourceRecoveryPointArn",
            ),
            Leg::Restore => (
                "restoreJobId",
                "RestoreJobId",
                "status",
                "recoveryPointArn",
            ),
        };
        assert_eq!(
            leg_detail[id_member], leg_read[id_reported],
            "case {case:?}: detail.{id_member} must be the job the start answered with \
             ({leg_job_id:?}), got {leg_detail}"
        );
        assert_eq!(
            leg_detail[state_member],
            json!(COMPLETED),
            "case {case:?}: the leg publishes the terminal state the clock owed it, got \
             {leg_detail}"
        );
        assert_eq!(
            leg_detail[point_member],
            json!(&point),
            "case {case:?}: the leg's envelope names the point it worked from, got {leg_detail}"
        );
    }
}
