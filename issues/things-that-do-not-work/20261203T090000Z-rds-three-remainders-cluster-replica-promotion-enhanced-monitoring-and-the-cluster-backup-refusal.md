Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: rds.cluster-read-replica-promotion rds.enhanced-monitoring-publishes-os-metric-documents-at-its-interval rds.delete-cluster-automated-backup-boundary
Issue-Shape-Id: com.amazonaws.rds#AmazonRDSv19
Issue-Key: rds.cluster-read-replica-promotion|_poll_until#23|Timeout|last = probe()
Issue-Key: rds.enhanced-monitoring-publishes-os-metric-documents-at-its-interval|_poll_until#43|Timeout|time.sleep(interval_s)
Issue-Key: rds.delete-cluster-automated-backup-boundary|run#20|AssertionError|assert err_replay.get("Message") == (
Issue-Commit: 4f0f9182a8baea27d19c832c9e9b2793f7d56274

# rds: the cluster read-replica promotion flow still stops at a later wait, Enhanced Monitoring stops at a later poll, and the repeat DeleteDBClusterAutomatedBackup refusal is worded from a template rather than from the recorded sentence

> _Split out of `issues/things-that-now-work/20261111T084329Z-rds-ten-more-control-plane-and-data-plane.md`, whose causes 2, 4, 6, 7, 8 and 9 are fixed and whose cause 10 is the already-open endpoint blocker `issues/things-that-do-not-work/20261118T181500Z-rds-the-published-endpoint-of-a-served-engine-is-the-core-listeners.md` (its cause 4 names the same trace). This report carries the three replay keys of that bundle that do NOT pass, re-filed here so they are not recorded as working. Everything below is what that fix established about them; a later fixer starts from here rather than from scratch._

## Operation
DescribeDBInstances

## Description
Three remainders, each the step AFTER the one the parent bundle fixed.

=== Cause 1 of 3: the Aurora cluster read-replica promotion flow stops at a later wait ===
AWS: a secondary cluster created with `ReplicationSourceIdentifier` converges to `available` with that member reported; `PromoteReadReplicaDBCluster` then clears it and the cluster is `available` as a standalone cluster, while the same call on a cluster that is not a read replica is refused `InvalidDBClusterStateFault` with the fixed sentence `You cannot promote a DB cluster that is not a read replica.`
Emulator: the chain gets further than it did — the parent bundle's key was the wait at `_poll_until#20` and the check now reaches `_poll_until#23` before its 60 s budget — so one of the waits in `primary cluster -> writer member -> secondary cluster -> promotion -> promoted/available` is still never satisfied. WHICH value that later wait polls for was not established: the parent fix changed nothing in this flow, and the replay reports only the step and its timeout.
What is already served, so a fixer does not redo it: `PromoteReadReplicaDBCluster` is implemented (`src/ops/promote_read_replica_db_cluster.rs`) — it refuses a non-replica with the sentence above, clears `ReplicationSourceIdentifier` and installs the `available` transition — and `CreateDBCluster` stores `ReplicationSourceIdentifier` as the source cluster's ARN (`src/ops/create_db_cluster.rs`).
Still to find: the condition `_poll_until#23` waits for. Candidates to read first, in the order the flow reaches them: the SECONDARY cluster's own members (`DBClusterMembers` of a cluster created from a replication source), `ReadReplicaIdentifiers` on the PRIMARY (which this service reads off the clusters that name it), and the status the promotion passes through before `available`.
Traces: rds.cluster-read-replica-promotion.

=== Cause 2 of 3: Enhanced Monitoring publishes, and the check then stops at a later poll ===
AWS: with `MonitoringInterval` other than 0 and a `MonitoringRoleArn`, RDS publishes a JSON OS metric document per collection into the `RDSOSMetrics` CloudWatch Logs group, in a stream named after the instance's `DbiResourceId`, about one interval apart; setting the interval to 0 stops them, restoring it resumes them, and an interval outside `0 | 1 | 5 | 10 | 15 | 30 | 60` is refused.
Emulator: the documents now arrive and the refusal now matches (the parent bundle's key was `_poll_until#19`, the poll for the first documents; the check now gets past the refusal at `run#29` and stops at `_poll_until#43` inside its 600 s budget), so what is missing is one property of the STOP or the RESUME leg that comes after it.
What is already served, so a fixer does not redo it: the publisher itself (`src/state/enhanced_monitoring.rs`) — the schedule per monitored instance, the one bounded in-process clock, the document (engine family in upper case, `instanceID`, `instanceResourceID`, `timestamp`, `uptime`, `numVCPUs`, `memory.total`, `version`), delivery through CloudWatch Logs' own ingest path, the stop at interval 0 and the resume on restore — pinned end to end by `core/router/tests/all/rds_enhanced_monitoring_os_metrics.rs`, and the interval rule (`crate::state::check_monitoring_interval`, message `Invalid monitoring interval, please enter a value in [0, 1, 5, 10, 15, 30, 60]`) applied at every operation that takes the member.
Still to find: what `_poll_until#43` polls for. The two legs it can be are the STOP (a poll that establishes no document arrived after `MonitoringInterval=0`) and the RESUME (a poll for a document after the interval is restored); a fixer should look first at whether a property of the document STREAM — the gap between consecutive `timestamp` values against the interval the instance carries, or a member the check reads out of the document that this publisher leaves out because this service holds no state for it — is what that poll waits on.
Traces: rds.enhanced-monitoring-publishes-os-metric-documents-at-its-interval.

=== Cause 3 of 3: the repeat DeleteDBClusterAutomatedBackup refusal is worded from the model's own statement, not from the recorded sentence ===
AWS: a second `DeleteDBClusterAutomatedBackup` for a `DbClusterResourceId` whose backup has already been removed — and one naming an id no cluster of the Region ever had — is refused `DBClusterAutomatedBackupNotFoundFault`, HTTP 404, with a sentence the recording holds and the replay does not disclose.
Emulator: the whole boundary now works — the retained backup appears after the cluster is deleted with `DeleteAutomatedBackups=false`, `DeleteDBClusterAutomatedBackup` removes it by either spelling the operation documents (the source cluster's resource id or the backup's own ARN) and answers it, and a repeat delete is refused with that fault code and status (`src/ops/delete_db_cluster_automated_backup.rs`, `src/state/cluster_automated_backups.rs`, `tests/all/db_cluster_automated_backup_boundary.rs`). The check (`run#20`) asserts the MESSAGE, and it still differs: the model carries no message TEMPLATE for the fault, so the delete answers what the model states for that error class — `No automated backup for this DB cluster was found.` — fixed text with no variable part.
Four wordings were tried against the replay and all four were rejected, so the recorded sentence is none of: the model's statement above; `DBClusterAutomatedBackup for DBCluster <id> not found.` (what this crate's REPORT of the same fault answers, pinned by `tests/all/source_lookup_and_filter_refusal_sentences.rs` and `tests/all/instance_placement_and_backup_not_found_sentences.rs`); `Automated backups could not be found for: <id>` (the sentence this corpus records for the DB INSTANCE delete of an automated backup); and `DBClusterAutomatedBackup not found: <id>`.
Still to find: the recorded sentence. The check prints only the answer it received, so it cannot be read out of a replay the way the Enhanced Monitoring interval message could; a fixer with access to the recorded response for `DeleteDBClusterAutomatedBackup` should take the fixed text from it, and any variable part from the request.
Traces: rds.delete-cluster-automated-backup-boundary.

## Evidence
Replay of the parent bundle's ten units against the emulator built from this checkout: six pass, one is the open endpoint blocker, and these three report

  rds.cluster-read-replica-promotion                                      Error: Check timed out after 60.0s   (_poll_until#23)
  rds.enhanced-monitoring-publishes-os-metric-documents-at-its-interval   Error: Check timed out after 600.0s  (_poll_until#43)
  rds.delete-cluster-automated-backup-boundary                            AssertionError: {'Type': 'Sender', 'Code': 'DBClusterAutomatedBackupNotFoundFault', 'Message': 'No automated backup for this DB cluster was found.'}

The sentence above is the one the model states for that error class; what the recording holds is a different one, and the check prints only what it received.

## Steps to Reproduce
1. rds.cluster-read-replica-promotion — `CreateDBCluster(aurora-mysql)` -> `available` -> `PromoteReadReplicaDBCluster` on the non-replica (the refusal is served) -> `CreateDBInstance` writer -> `CreateDBCluster(ReplicationSourceIdentifier=<primary ARN>)` -> poll the secondary -> `PromoteReadReplicaDBCluster` -> poll until `ReplicationSourceIdentifier` is cleared and `Status` is `available`. Work from the value the second poll waits on.
2. rds.enhanced-monitoring-publishes-os-metric-documents-at-its-interval — `CreateDBInstance(postgres)` with `MonitoringInterval` and `MonitoringRoleArn` -> `available` -> read the `RDSOSMetrics` group (documents arrive) -> `ModifyDBInstance(MonitoringInterval=0)` -> confirm they stop -> restore the interval -> confirm they resume -> `ModifyDBInstance(MonitoringInterval=7)` (refused). Work from the poll that follows the refusal.
3. rds.delete-cluster-automated-backup-boundary — cluster `available` -> `DeleteDBCluster(DeleteAutomatedBackups=false)` -> `DescribeDBClusterAutomatedBackups` reports the `retained` backup -> `DeleteDBClusterAutomatedBackup` -> it reads as gone -> repeat the delete and compare the `Message` with the recorded one.
