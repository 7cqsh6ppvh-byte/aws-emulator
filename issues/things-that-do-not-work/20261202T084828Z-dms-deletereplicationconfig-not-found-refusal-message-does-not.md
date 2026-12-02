Issue-Source: trace-sweep-divergence
Issue-Trace: assessment-run-and-replication-config-unknown-arns
Issue-Step: task#11
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: assessment-run-and-replication-config-unknown-arns replication-config-unknown-arn-rejected
Issue-Shape-Id: com.amazonaws.databasemigrationservice#AmazonDMSv20160101
Issue-Key: dms|DeleteReplicationConfig|4xx->4xx|$.message
Issue-Commit: 568702a1f994e8748677513d4ac660d0635c677c

# dms DeleteReplicationConfig not-found refusal message does not match AWS

> _Note: this issue was identified against the code base at commit `568702a1f994e8748677513d4ac660d0635c677c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DeleteReplicationConfig

## Description
Cause 1 of 1: DeleteReplicationConfig correctly refuses a well-formed replication-configuration ARN that names no configuration of the account, with the right HTTP status and the right error code, but words the refusal with its own sentence instead of AWS's.

AWS: Smithy (services/service-com-amazonaws-databasemigrationservice-amazondmsv20160101/smithy-model/com-amazonaws-databasemigrationservice-amazondmsv20160101.json) models DeleteReplicationConfig with required input member ReplicationConfigArn (String) and errors AccessDeniedFault, InvalidResourceStateFault and ResourceNotFoundFault (all HTTP 400, defaulted); ResourceNotFoundFault is documented only as "The resource could not be found." and its `message` member carries no doc, so the message text itself is recorded behavior only. The recording shows HTTP 400 with __type `ResourceNotFoundFault` and the message `Replication Config with ARN '<ReplicationConfigArn>' does not exist`. The FIXED text is `Replication Config with ARN '` ... `' does not exist`; the only VARIABLE part is the single-quoted value of the request's ReplicationConfigArn member, reproduced exactly as the request carried it. (The ARN shown in the Evidence section is a per-run probe value that fills that slot; it is not part of the requirement.)

Emulator: the same request is refused with the correct status (400) and the correct code (`ResourceNotFoundFault`), but with the message `Replication Config ARN:<ReplicationConfigArn> does not exist`. The emulator drops AWS's `with ARN` wording, drops the single quotes around the ARN, and jams the ARN against a colon — it reuses this service's shared "<Resource> ARN:<arn> does not exist" template (the one written for replication TASKS) for the replication-configuration resource, which AWS words differently.

Why: a client that matches on, logs or surfaces the refusal text sees a sentence AWS never emits. Tooling and tests that assert on AWS's not-found wording for a serverless replication configuration — or that parse the quoted ARN out of the message to report which configuration was missing — fail or mis-parse against the emulator even though the status and the error code are right. Because the same template is shared, the defect is systematic for this resource rather than specific to one ARN.

Fix: the not-found message builder for the replication-configuration resource in this service's state module — the per-resource message function that DeleteReplicationConfig's handler calls when the store holds no record for the requested ARN must emit AWS's fixed `Replication Config with ARN '<arn>' does not exist` sentence with the request's ReplicationConfigArn single-quoted as its only variable part, instead of inheriting the replication-task "ARN:<arn>" template. The handler's status (400), error selection (ResourceNotFoundFault) and ARN-form pre-check are already correct and must not change.

Traces: fixture `assessment-run-and-replication-config-unknown-arns` step `task#11` (representative) and fixture `replication-config-unknown-arn-rejected` step `task#3` — both reach DeleteReplicationConfig with a syntactically valid replication-config ARN that was never created. Emulator source: services/service-com-amazonaws-databasemigrationservice-amazondmsv20160101/src/state/replication_configs.rs lines 57-59 (`replication_config_not_found_message`, the format! producing the wrong sentence) and services/service-com-amazonaws-databasemigrationservice-amazondmsv20160101/src/ops/delete_replication_config.rs lines 165-174 (the store-miss branch that calls it).

Not covered by any open issue: the open dms issues concern CreateReplicationSubnetGroup's response ARN, instance-profile responses/errors, the DeleteEndpoint in-use refusal message, and the StartReplicationTaskAssessmentRun / CreateDataProvider stubs — none of them touches DeleteReplicationConfig or the replication-config not-found message.

## Evidence
Replay divergence (service=dms, operation=DeleteReplicationConfig, verdict=mismatch, cluster key `service=dms|DeleteReplicationConfig|status=400->400|keys=$.message`), representative fixture `assessment-run-and-replication-config-unknown-arns` step `task#11`, also affecting `replication-config-unknown-arn-rejected#task#3`.

Status: expected 400, got 400 (matches). Error code `$.__type`: `ResourceNotFoundFault` (matches).

Diverging field `$.message`:
  Expected (AWS, recorded): "Replication Config with ARN 'arn:aws:dms:us-west-2:000000000000:replication-config:SIM2REALPROBENOSUCHTASK00000000000000000' does not exist"
  Actual (emulator):        "Replication Config ARN:arn:aws:dms:us-west-2:000000000000:replication-config:SIM2REALPROBENOSUCHTASK00000000000000000 does not exist"

Fixed text vs variable parts: fixed = `Replication Config with ARN '` and `' does not exist`; variable = the single-quoted ReplicationConfigArn taken verbatim from the request. The ARN value above is the probe's per-run value and is NOT part of the requirement.

Emulator source, services/service-com-amazonaws-databasemigrationservice-amazondmsv20160101/src/state/replication_configs.rs:57-59:
    pub fn replication_config_not_found_message(arn: &str) -> String {
        format!("Replication Config ARN:{arn} does not exist")
    }
Its doc comment states the intent explicitly: "The same sentence this service publishes for every other ARN that names no record ... with the resource this ARN addresses in place of the task" — i.e. the replication-task template was reused, but AWS words the replication-config case differently.

## Steps to Reproduce
1. Boot the emulator and point a DMS client at it.
2. Call DeleteReplicationConfig with a ReplicationConfigArn that is a well-formed DMS replication-config ARN for the account/region but was never created, e.g. arn:aws:dms:us-west-2:000000000000:replication-config:<40-char resource id that does not exist>.
3. Observe the error response: HTTP 400 and __type ResourceNotFoundFault are correct, but Message is "Replication Config ARN:<arn> does not exist" instead of AWS's "Replication Config with ARN '<arn>' does not exist".
4. Replay fixture `assessment-run-and-replication-config-unknown-arns` step `task#11` (and `replication-config-unknown-arn-rejected` step `task#3`) to confirm the fix.
