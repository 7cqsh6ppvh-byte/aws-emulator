Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: kafka.update-connectivity-server-enforced kafka.delete-nonexistent-resources-should-fail kafka.replicator-delete-transition kafka.replicator-read-paths-report-clean-miss kafka.update-replication-info-nonexistent-replicator-rejected
Issue-Shape-Id: com.amazonaws.kafka#Kafka
Issue-Key: kafka.update-connectivity-server-enforced|run#4|AssertionError|assert err == _NOT_FOUND, f"expected {_NOT_FOUND!r}, got {err!r}"
Issue-Key: kafka.delete-nonexistent-resources-should-fail|run#9|AssertionError|assert observed[label] == expected, f"{label}: expected {expected!r}, got {observed[label]!r}"
Issue-Key: kafka.replicator-delete-transition|run#14|AssertionError|assert redelete_message == "Invalid parameter replicatorArn: The requested resource doesn\u2019t exist.", (
Issue-Key: kafka.replicator-read-paths-report-clean-miss|run#8|AssertionError|assert describe_err == expected, f"describe: expected {expected!r}, got {describe_err!r}"
Issue-Key: kafka.update-replication-info-nonexistent-replicator-rejected|run#13|AssertionError|assert code_describe == expected_describe, f"expected {expected_describe!r}, got {code_describe!r}"
Issue-Commit: 8b2f7ebb84f08826f350678fc74ceb455ec554d5

# MSK absent-resource refusals diverge again: UpdateConnectivity on a ghost cluster answers 403 AccessDeniedException instead of NotFoundException, and the replicator not-found message drops AWS's "Invalid parameter replicatorArn: " qualifier (2 causes)

> _Note: this issue was identified against the code base at commit `8b2f7ebb84f08826f350678fc74ceb455ec554d5`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateConnectivity

## Description
REOPENS 20261124T122109Z-kafka-updateconnectivity-on-a-well-formed-cluster-arn-this.md: its fix left the call refused — UpdateConnectivity on a well-formed cluster ARN this region holds no cluster for is again refused with 403 AccessDeniedException instead of the NotFoundException the behavioral recording shows, so Cause 1 is that refusal recurring, not a new defect.

TWO root causes on the emulated kafka (MSK) control plane, both grounded in failing behavioral checks that the report marks neither ALREADY FILED nor OWNED. Each must be closed before this issue is submitted.

IMPORTANT, read before changing either: both of these answers were deliberately set to their current form by fixed WIRE issue 20261202T010141Z-kafka-msk-wire-answers-diverge-compatibility-matrix-rows-updateconnectivity.md (its Cause 2 and Cause 3), whose recordings assert the OPPOSITE of the behavioral recordings replayed here, and the handler doc comments now encode that choice (services/service-com-amazonaws-kafka-kafka/src/ops/update_connectivity.rs lines 30-50; services/service-com-amazonaws-kafka-kafka/src/ops/describe_replicator.rs lines 3-7). The two corpora have been flipping these answers back and forth across runs (20261122T185638Z -> 20261124T122109Z -> 20261202T010141Z for Cause 1; 20261129T234049Z -> 20261202T010141Z for Cause 2). A fixer must RECONCILE the two sources of truth — find the request-shape distinction that makes both recordings true (e.g. which ARN forms / which operations each corpus exercises), not re-apply one direction and re-open the other. A resolved issue does not cover a live failure, which is why both are filed here with the current behavioral observation.

Cause 1 of 2: UpdateConnectivity on a well-formed cluster ARN of the caller's own account and region that names no cluster is refused as an authorization denial instead of as the absent resource.
AWS: Smithy (services/service-com-amazonaws-kafka-kafka/smithy-model/com-amazonaws-kafka-kafka.json) UpdateConnectivity = PUT /v1/clusters/{ClusterArn}/connectivity, code 200; input ClusterArn (@httpLabel, @required), CurrentVersion (jsonName currentVersion, @required), ConnectivityInfo (jsonName connectivityInfo); modeled errors BadRequestException 400, ForbiddenException 403, InternalServerErrorException 500, NotFoundException 404, ServiceUnavailableException 503, UnauthorizedException 401 (AccessDeniedException is NOT in the modeled set). Which refusal an absent cluster draws is not modeled, so it is recorded behavior only: the behavioral recording for a never-created cluster ARN is the not-found class — error code NotFoundException with message exactly 'The requested resource doesn\u2019t exist.' (U+2019 right single quotation mark in 'doesn\u2019t', never an ASCII apostrophe). Every character of that message is FIXED text: it carries no member name, ARN, id or value from the request or from state.
Emulator: the call is refused with error code AccessDeniedException and the IAM-denial sentence 'User: <caller principal ARN> is not authorized to perform: kafka:UpdateConnectivity on resource: <the submitted cluster ARN> because no resource-based policy allows the kafka:UpdateConnectivity action' — i.e. the resource-scoped authorization decision is taken on the ARN as submitted, before existence is resolved. In that sentence the fixed text is 'User: ' / ' is not authorized to perform: kafka:UpdateConnectivity on resource: ' / ' because no resource-based policy allows the kafka:UpdateConnectivity action' and the variable parts are the caller principal ARN and the submitted cluster ARN; the recorded account 000000000000, user 'emulator', region and generated cluster name/uuid are per-run values, not requirements.
Why: the error code and status class are exactly what clients branch on. Against the recorded behavior a reconciler, IaC provider or retry loop sees NotFoundException and stops polling / recreates the cluster; against the emulator the same call looks like a permissions or resource-policy problem, so it escalates to an operator, retries forever, or fails a deployment that should simply have recreated a deleted cluster. Error-text matching on the not-found sentence finds nothing.
Fix: the refusal ordering and class in the operation's handler, services/service-com-amazonaws-kafka-kafka/src/ops/update_connectivity.rs, together with the shared helpers it calls in crate::state::authorization (authorize_registered_cluster / no_resource_policy_for_cluster) and crate::state::resource_not_found — reconciled with the wire corpus as noted above.
Failing check ids for Cause 1: kafka.update-connectivity-server-enforced.

Cause 2 of 2: the replicator not-found refusal message omits the 'Invalid parameter replicatorArn: ' qualifier the behavioral recordings carry, on every replicator path that resolves a ReplicatorArn (DescribeReplicator, DeleteReplicator, UpdateReplicationInfo).
AWS: Smithy DescribeReplicator = GET /replication/v1/replicators/{ReplicatorArn}; DeleteReplicator = DELETE /replication/v1/replicators/{ReplicatorArn}; UpdateReplicationInfo = PUT /replication/v1/replicators/{ReplicatorArn}/replication-info; all three model NotFoundException (client, httpError 404) and ReplicatorArn @httpLabel @required. The message text is not modeled, so it is recorded behavior only: the behavioral recordings show, for a never-issued replicator ARN, error code NotFoundException with message 'Invalid parameter replicatorArn: The requested resource doesn\u2019t exist.' — fixed text 'Invalid parameter replicatorArn: ' + the service's fixed sentence 'The requested resource doesn\u2019t exist.' with the U+2019 apostrophe. The member name in the qualifier is the input member that could not be resolved (replicatorArn); no ARN, id or other request value appears in the message. The sibling cluster/topic/configuration/channel/VPC-connection/cluster-policy deletes in the same check keep the UNQUALIFIED sentence (and the configuration path its own BadRequestException 'Configuration ARN does not exist.'), so the qualifier is specific to the replicator ARN member, not a blanket prefix.
Emulator: same NotFoundException code, but the message is the bare 'The requested resource doesn\u2019t exist.' with no parameter qualifier, on DescribeReplicator, DeleteReplicator (including the second delete of an already-deleted replicator) and UpdateReplicationInfo.
Why: the message is part of the refusal contract. Replicator reconcilers, providers and support tooling that match MSK's refusal text — or assert it in tests written against AWS — cannot tell WHICH parameter of a multi-ARN replicator request was unresolvable, so an exact-match branch misses and a surfaced error reads differently from AWS's.
Fix: the not-found error construction behind the replicator lookup shared by the replicator read/delete/update handlers in the kafka crate (services/service-com-amazonaws-kafka-kafka/src/ops/describe_replicator.rs, delete_replicator.rs, update_replication_info.rs and the shared replicator-resolution helper in that crate's state layer) — it must attach the 'Invalid parameter <member>: ' qualifier for the unresolved replicatorArn member while leaving the other resources' unqualified sentence alone, and keep the U+2019 apostrophe.
Failing check ids for Cause 2: kafka.delete-nonexistent-resources-should-fail, kafka.replicator-delete-transition, kafka.replicator-read-paths-report-clean-miss, kafka.update-replication-info-nonexistent-replicator-rejected.

Traces: kafka.update-connectivity-server-enforced (Cause 1); kafka.delete-nonexistent-resources-should-fail, kafka.replicator-delete-transition, kafka.replicator-read-paths-report-clean-miss, kafka.update-replication-info-nonexistent-replicator-rejected (Cause 2).

## Evidence
Suite simparity-behavioral-aws-v1: 189/239 passed (79.1%), 47 mismatched, 3 errored, 0 skipped, 0 unloadable. Service heading `### kafka`: 186/229 (81%), 43 failed.

Cause 1 — [mismatch] kafka.update-connectivity-server-enforced, detail verbatim (tail):
  File "check_kafka_update_connectivity_server_enforced.py", line 57, in run
    assert err == _NOT_FOUND, f"expected {_NOT_FOUND!r}, got {err!r}"
  AssertionError: expected ('NotFoundException', 'The requested resource doesn\u2019t exist.'), got ('AccessDeniedException', 'User: arn:aws:iam::000000000000:user/emulator is not authorized to perform: kafka:UpdateConnectivity on resource: arn:aws:kafka:us-west-2:000000000000:cluster/sim2real-behav-nonexistent-972bc36bf3fc/00000000-0000-0000-0000-000000000000-1 because no resource-based policy allows the kafka:UpdateConnectivity action')
  Expected: error code NotFoundException, message 'The requested resource doesn\u2019t exist.' (all fixed text, U+2019 apostrophe).
  Actual: error code AccessDeniedException with the IAM-denial sentence. Fixed text of the actual message: 'User: ', ' is not authorized to perform: kafka:UpdateConnectivity on resource: ', ' because no resource-based policy allows the kafka:UpdateConnectivity action'; variable parts: caller principal ARN, submitted cluster ARN. Per-run values that are NOT requirements: account 000000000000, user 'emulator', region us-west-2, the generated cluster name and the zero uuid.

Cause 2 — four checks, same divergence, status and error code (NotFoundException) match and only the message differs, by a fixed qualifier:
  [mismatch] kafka.delete-nonexistent-resources-should-fail
    File "check_kafka_delete_nonexistent_resources_should_fail.py", line 95, in run
    AssertionError: DeleteReplicator: expected ('NotFoundException', 'Invalid parameter replicatorArn: The requested resource doesn\u2019t exist.'), got ('NotFoundException', 'The requested resource doesn\u2019t exist.')
    (the check's own constants show the contrast: _MISSING = unqualified sentence for cluster/topic/channel/VPC-connection/cluster-policy, _MISSING_REPLICATOR = the replicatorArn-qualified sentence, _MISSING_CONFIGURATION = BadRequestException 'Configuration ARN does not exist.')
  [mismatch] kafka.replicator-delete-transition
    File "check_kafka_replicator_delete_transition.py", line 423, in run
    AssertionError: delete on an already-deleted replicator: message 'The requested resource doesn\u2019t exist.'
  [mismatch] kafka.replicator-read-paths-report-clean-miss
    File "check_kafka_replicator_read_paths_report_clean_miss.py", line 47, in run
    AssertionError: describe: expected ('NotFoundException', 'Invalid parameter replicatorArn: The requested resource doesn\u2019t exist.'), got ('NotFoundException', 'The requested resource doesn\u2019t exist.')
  [mismatch] kafka.update-replication-info-nonexistent-replicator-rejected
    File "check_kafka_update_replication_info_nonexistent_replicator_rejected.py", line 59, in run
    AssertionError: expected ('NotFoundException', 'Invalid parameter replicatorArn: The requested resource doesn\u2019t exist.'), got ('NotFoundException', 'The requested resource doesn\u2019t exist.')
  Per-run values that are NOT requirements: the generated replicator/cluster names and uuids in the ARNs, request ids, timestamps.

Model evidence (services/service-com-amazonaws-kafka-kafka/smithy-model/com-amazonaws-kafka-kafka.json): UpdateConnectivity PUT /v1/clusters/{ClusterArn}/connectivity code 200, ClusterArn @httpLabel @required, CurrentVersion @required jsonName currentVersion, ConnectivityInfo jsonName connectivityInfo, errors BadRequestException 400 / ForbiddenException 403 / InternalServerErrorException 500 / NotFoundException 404 / ServiceUnavailableException 503 / UnauthorizedException 401 (no AccessDeniedException modeled). DescribeReplicator GET /replication/v1/replicators/{ReplicatorArn} code 200, DeleteReplicator DELETE /replication/v1/replicators/{ReplicatorArn} code 200, UpdateReplicationInfo PUT /replication/v1/replicators/{ReplicatorArn}/replication-info code 200 — each with ReplicatorArn @httpLabel @required and NotFoundException (client, 404) among its errors; none models the message text.

Code the current answers come from: services/service-com-amazonaws-kafka-kafka/src/ops/update_connectivity.rs lines 30-50 (module doc states the 403 AccessDeniedException ordering as recorded behavior) and services/service-com-amazonaws-kafka-kafka/src/ops/describe_replicator.rs lines 3-7 (states the plain NotFoundException for a well-formed ARN).

## Steps to Reproduce
Cause 1 (UpdateConnectivity):
1. Boot the emulator from this checkout with kafka mounted; confirm the kafka service answers, and read the caller identity (sts get-caller-identity).
2. Build a well-formed MSK cluster ARN in that account and the endpoint's region for a cluster that was never created: arn:aws:kafka:<region>:<account>:cluster/<never-created-name>/<uuid>-1.
3. Call UpdateConnectivity on it: PUT /v1/clusters/{ClusterArn}/connectivity with CurrentVersion '1' and a ConnectivityInfo body (e.g. {"PublicAccess":{"Type":"SERVICE_PROVIDED_EIPS"}}).
4. Expect the not-found class: error code NotFoundException, message exactly 'The requested resource doesn\u2019t exist.' (U+2019 apostrophe, no qualifier, no ARN).
5. Observe instead AccessDeniedException with 'User: <principal> is not authorized to perform: kafka:UpdateConnectivity on resource: <submitted ARN> because no resource-based policy allows the kafka:UpdateConnectivity action'.
6. Before changing the ordering, reconcile with fixed wire issue 20261202T010141Z (fixture kafka-cluster-mutations-notfound-2#task#2 records the 403 AccessDeniedException for this operation) so the fix does not simply re-open that step.

Cause 2 (replicator not-found message):
7. Build a replicator ARN that was never issued: arn:aws:kafka:<region>:<account>:replicator/<unused-name>/<uuid>.
8. Call DescribeReplicator, DeleteReplicator and UpdateReplicationInfo on it, and also create a replicator, delete it, and delete it a second time.
9. Expect each refusal to be NotFoundException with message 'Invalid parameter replicatorArn: The requested resource doesn\u2019t exist.' — the member-name qualifier plus the fixed sentence with the U+2019 apostrophe — while DeleteCluster / DeleteTopic / DeleteChannel / DeleteVpcConnection / DeleteClusterPolicy on never-issued ARNs keep the unqualified 'The requested resource doesn\u2019t exist.' and DeleteConfiguration keeps BadRequestException 'Configuration ARN does not exist.'
10. Observe instead the unqualified sentence on all the replicator paths.
11. Reconcile with fixed wire issue 20261202T010141Z Cause 3 (fixtures kafka-replicator-not-found-and-validation-errors / kafka-replicator-notfound-errors / kafka-replicator-notfound-paths record the UNQUALIFIED sentence for DescribeReplicator) before changing the wording, then re-replay these five behavioral checks: kafka.update-connectivity-server-enforced, kafka.delete-nonexistent-resources-should-fail, kafka.replicator-delete-transition, kafka.replicator-read-paths-report-clean-miss, kafka.update-replication-info-nonexistent-replicator-rejected.
