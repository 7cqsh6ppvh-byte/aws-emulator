Issue-Source: trace-sweep-divergence
Issue-Trace: rds-db-cluster-automated-backups
Issue-Step: task#2
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: rds-db-cluster-automated-backups rds-db-cluster-state-roles-and-capacity-operations
Issue-Shape-Id: com.amazonaws.rds#AmazonRDSv19
Issue-Key: rds|DeleteDBClusterAutomatedBackup|4xx->4xx|$.ErrorResponse.Error.Message
Issue-Commit: 2bbf1fb136fec4ac804b7813562218acfff8a6f9

# rds DeleteDBClusterAutomatedBackup not-found message is the model's doc sentence instead of AWS's resource-id-naming sentence

> _Note: this issue was identified against the code base at commit `2bbf1fb136fec4ac804b7813562218acfff8a6f9`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DeleteDBClusterAutomatedBackup

## Description
One cause.

Cause 1 of 1: the DBClusterAutomatedBackupNotFoundFault message does not name the DbClusterResourceId that was not found.

AWS: DeleteDBClusterAutomatedBackup resolves its required DbClusterResourceId member (Smithy: DeleteDBClusterAutomatedBackup.DbClusterResourceId, String, required; errors DBClusterAutomatedBackupNotFoundFault @httpError 404 / awsQueryError code DBClusterAutomatedBackupNotFoundFault, InvalidDBClusterAutomatedBackupStateFault @httpError 400). When the value names no automated backup in the Region — because the backup was already reclaimed by an earlier call, or because no cluster of the Region ever had that resource id — AWS refuses with HTTP 404, Code DBClusterAutomatedBackupNotFoundFault, and a message that NAMES the value it could not resolve. From the recorded response, the message template is:

  "The DB cluster automated backups weren't found for the following DB cluster resource id: <DbClusterResourceId>."

Fixed text (a requirement, verbatim): "The DB cluster automated backups weren't found for the following DB cluster resource id: " and the terminating ".". Variable part (never a requirement in its recorded spelling): <DbClusterResourceId>, taken from the request's DbClusterResourceId member — in the recorded step it happens to be the cluster resource id the fixture asks for, but the template is what must be reproduced, not that one value. The Smithy model carries no message template for the fault; its shape documentation is only the error-class statement "No automated backup for this DB cluster was found." (smithy_query doc DBClusterAutomatedBackupNotFoundFault), so the sentence above is recorded behavior for the message, while the 404 and the Code are modeled.

Emulator: the status and the error Code are right (404 / DBClusterAutomatedBackupNotFoundFault) but the message is the model's error-class statement, fixed text naming no value: "No automated backup for this DB cluster was found." services/service-com-amazonaws-rds-amazonrdsv19/src/ops/delete_db_cluster_automated_backup.rs builds the fault from crate::state::delete_cluster_automated_backup_not_found_message(), whose own comment states it is "worded as the model states that error class — fixed text, naming no value".

Why: a client that reads the refusal to find out WHICH resource id failed gets nothing back. The call is the one place a caller passes either spelling the operation accepts (the source cluster's DbClusterResourceId or the automated backup's ARN), and callers that reclaim several retained backups in a loop, or that log/dedupe refusals per resource id, cannot attribute the 404 to a request at all. Any assertion or log scrape keyed on AWS's sentence — which names the id — fails against the emulator's constant sentence.

Fix: the message constructor in this service's state, crate::state::delete_cluster_automated_backup_not_found_message(), must take the requested value and format AWS's template around it; the two callers in the operation's handler then pass the resolved request value. This is a refusal-message defect, not a status or classification one: do not change the 404 or the fault code.

Note on an adjacent open issue: issues/things-that-do-not-work/20261203T090000Z-rds-three-remainders-cluster-replica-promotion-enhanced-monitoring-and-the-cluster-backup-refusal.md reports the same wording gap from the BEHAVIORAL corpus (its cause 3, key rds.delete-cluster-automated-backup-boundary|run#20) and records that four candidate wordings were tried and rejected and that "the recorded sentence" could not be read out of that replay. That issue does not carry this wire replay key and names no sentence, so it does not cover this finding; the wire recording above discloses the sentence it was missing, and closing this one should also close that cause.

Traces: rds-db-cluster-automated-backups#task#2 (representative), rds-db-cluster-state-roles-and-capacity-operations#task#12 (same cluster, repeat-delete leg).

## Evidence
Replay of the wire corpus (trace set simparity-wire-aws-v1) against the emulator built from this checkout — 1 cluster, 2 affected steps, verdict mismatch:

  divergence_key: service=rds|DeleteDBClusterAutomatedBackup|status=404->404|keys=$.ErrorResponse.Error.Message
  expected_status: 404   actual_status: 404
  detail: $.ErrorResponse.Error.Message: value_mismatch
      expected "The DB cluster automated backups weren't found for the following DB cluster resource id: cluster-NONEXISTENTRESOURCEID00000000."
      got      'No automated backup for this DB cluster was found.'

  affected: rds-db-cluster-automated-backups#task#2, rds-db-cluster-state-roles-and-capacity-operations#task#12

The HTTP status (404) and the fault Code (DBClusterAutomatedBackupNotFoundFault) agree; only $.ErrorResponse.Error.Message diverges. The expected fixed text is "The DB cluster automated backups weren't found for the following DB cluster resource id: <id>."; 'cluster-NONEXISTENTRESOURCEID00000000' in the recording is the request's DbClusterResourceId and is a value, not part of the template.

Source of the emulator's sentence: services/service-com-amazonaws-rds-amazonrdsv19/src/ops/delete_db_cluster_automated_backup.rs lines 195-213 (crate::state::delete_cluster_automated_backup_not_found_message()). Modeled contract: smithy_query(query="operation", operation="DeleteDBClusterAutomatedBackup") -> DBClusterAutomatedBackupNotFoundFault httpError 404; smithy_query(query="doc", shape="DBClusterAutomatedBackupNotFoundFault") -> "No automated backup for this DB cluster was found." (error-class statement only, no message template).

## Steps to Reproduce
1. Replay fixture rds-db-cluster-automated-backups, step task#2: create an Aurora DB cluster, let it reach available, DeleteDBCluster with DeleteAutomatedBackups=false, confirm DescribeDBClusterAutomatedBackups reports the retained backup, DeleteDBClusterAutomatedBackup to reclaim it, then call DeleteDBClusterAutomatedBackup again for a DbClusterResourceId that resolves to no backup (the fixture uses a never-allocated id).
2. Read $.ErrorResponse.Error.Message off the 404 response.
3. Expected: "The DB cluster automated backups weren't found for the following DB cluster resource id: " + the DbClusterResourceId sent in the request + "."  Actual: the constant "No automated backup for this DB cluster was found."
4. The same divergence reproduces at fixture rds-db-cluster-state-roles-and-capacity-operations, step task#12.
5. After the fix, re-replay both steps and confirm the message names the requested resource id while the status stays 404 and the Code stays DBClusterAutomatedBackupNotFoundFault.
