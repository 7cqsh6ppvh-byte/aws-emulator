Issue-Source: trace-sweep-divergence
Issue-Trace: kafka-catalog-get-compatible-kafka-versions
Issue-Step: task#1
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: kafka-catalog-get-compatible-kafka-versions kafka-cluster-mutations-notfound-2 kafka-replicator-not-found-and-validation-errors kafka-replicator-notfound-errors kafka-replicator-notfound-paths
Issue-Shape-Id: com.amazonaws.kafka#Kafka
Issue-Key: kafka|GetCompatibleKafkaVersions|2xx->2xx|$.compatibleKafkaVersions[*]
Issue-Key: kafka|UpdateConnectivity|4xx->4xx|$.message
Issue-Key: kafka|UpdateConnectivity|4xx->4xx|$headers.x-amzn-errortype
Issue-Key: kafka|UpdateConnectivity|4xx->4xx|status
Issue-Key: kafka|DescribeReplicator|4xx->4xx|$.message
Issue-Commit: 18f018bf807f17649f45a74dcf25656bf8145704

# MSK wire answers diverge: compatibility-matrix rows, UpdateConnectivity absent-cluster refusal class, replicator not-found message (3 causes)

> _Note: this issue was identified against the code base at commit `18f018bf807f17649f45a74dcf25656bf8145704`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetCompatibleKafkaVersions

## Description
THREE net-new root causes on the kafka (Amazon MSK) surface, found by replaying wire fixture corpus simparity-wire-aws-v1 against the emulator built from this checkout. All three are kafka, none was reported as blocked by a stub or OWNED by an open issue. Each cause below must be closed before this issue is submitted.

Cause 1 of 3 - GetCompatibleKafkaVersions with no ClusterArn publishes a matrix the emulator derives itself instead of the rows MSK publishes.
AWS: Smithy com.amazonaws.kafka#GetCompatibleKafkaVersions (services/service-com-amazonaws-kafka-kafka/smithy-model/com-amazonaws-kafka-kafka.json) - GET /v1/compatible-kafka-versions, success 200, input ClusterArn OPTIONAL @httpQuery(clusterArn), output CompatibleKafkaVersions (jsonName compatibleKafkaVersions) a list of CompatibleKafkaVersion{sourceVersion, targetVersions}. The model does not fix the CONTENT of the table, so the published rows are recorded behavior only. The recording for the no-cluster form is HTTP 200 whose compatibleKafkaVersions carries the KRaft upgrade ladder as distinct rows, each with its OWN target list - e.g. sourceVersion '3.9.x.kraft' -> ['4.1.x.kraft','4.0.x.kraft'], a second '3.9.x.kraft' row -> ['4.2.x.kraft'], '3.7.x.kraft' -> ['4.1.x.kraft','3.8.x.kraft','3.9.x.kraft','4.0.x.kraft'], '3.8.x.kraft' -> ['4.1.x.kraft','3.9.x.kraft','4.0.x.kraft'], '3.6.0' -> ['3.9.x','3.8.x'], '3.8.x' -> ['3.9.x'] - and places the legacy 2.x rows at positions the emulator fills with other sources. The requirement is the published row SET and its published ORDER, one target list per source; no single version number in this paragraph is itself the requirement.
Emulator: serves a synthetic ladder computed from its own catalog, so the list diverges at ten positions in one response: six recorded rows are absent (the '3.9.x.kraft', '3.7.x.kraft', '3.8.x.kraft', '3.6.0' and '3.8.x' rows above) and the positions instead hold rows MSK does not publish there - legacy sources ('2.1.0', '2.4.1', '2.8.2.tiered', '3.6.0.1', '3.7.x.kraft', '3.8.x.kraft') carrying one blanket target list ['3.6.0','3.7.x','3.8.x','3.9.x'] shared by every legacy source, and terminal KRaft sources ('4.1.x.kraft', '4.2.x.kraft') carrying an EMPTY targetVersions. So the emulator both offers upgrade paths MSK does not publish and withholds every KRaft-to-KRaft path it does. Status is 200 on both sides; only the body diverges.
Why: this table IS the upgrade-planning contract. A console, an upgrade planner, a Terraform-style provider or an operator script reads compatibleKafkaVersions to choose the version it then passes to UpdateClusterKafkaVersion. Against the emulator it never sees the KRaft targets AWS offers (so KRaft migrations look impossible), and it does see blanket legacy targets AWS does not offer (so the UpdateClusterKafkaVersion it derives would be refused by AWS). Code that matches a specific (source -> targets) row takes the wrong branch.
Fix: the published version catalog in the kafka crate's state that this read projects - crate::state::KAFKA_VERSION_CATALOG with crate::state::published_kafka_versions / crate::state::compatible_target_versions, consumed by the handler services/service-com-amazonaws-kafka-kafka/src/ops/get_compatible_kafka_versions.rs (its module doc, lines 3-27, describes the derivation). The catalog must publish the recorded rows in the recorded order with each source's own target list, rather than computing targets from a build-line rule; ListKafkaVersions reads the same catalog and must stay in agreement with it.
Traces: kafka-catalog-get-compatible-kafka-versions#task#1.

Cause 2 of 3 - UpdateConnectivity on a well-formed cluster ARN that names no cluster answers the not-found class where MSK answers the authorization class.
AWS: Smithy com.amazonaws.kafka#UpdateConnectivity - PUT /v1/clusters/{ClusterArn}/connectivity, ClusterArn @required @httpLabel, CurrentVersion @required (jsonName currentVersion), ConnectivityInfo (jsonName connectivityInfo); modeled errors are BadRequestException 400, ForbiddenException 403, InternalServerErrorException 500, NotFoundException 404, ServiceUnavailableException 503, UnauthorizedException 401. Which refusal an absent cluster draws is NOT modeled, so it is recorded behavior only: the recording is HTTP 403 with header x-amzn-errortype: AccessDeniedException and message of the form 'User: <caller principal ARN> is not authorized to perform: kafka:UpdateConnectivity on resource: <the cluster ARN exactly as submitted> because no resource-based policy allows the kafka:UpdateConnectivity action'. Fixed text of that message: 'User: ', ' is not authorized to perform: kafka:UpdateConnectivity on resource: ', ' because no resource-based policy allows the kafka:UpdateConnectivity action'. Variable parts: the caller's principal ARN (from the request's credentials and the emulator's own account/user) and the submitted cluster ARN (from the request). The recorded instance's account 000000000000, user 'emulator' and cluster name/uuid are per-run values and are NOT part of the requirement. The behavior being recorded is that the resource-scoped authorization decision is taken on the ARN AS SUBMITTED, before existence is resolved.
Emulator: HTTP 404 with x-amzn-errortype: NotFoundException and message 'The requested resource doesn’t exist.' - i.e. existence is resolved first and the request is refused as a missing resource.
Why: the status class and the error code are what clients branch on. Against AWS a reconciler, IaC provider or retry loop gets a 403 AccessDeniedException and escalates it as a permissions/resource-policy problem; against the emulator the same call gets a 404 and is handled as 'this cluster is gone, stop polling / recreate'. Permission-remediation and drift-detection paths therefore take the opposite branch, and error-text matching on the IAM denial sentence finds nothing.
NOTE for the fixer - this cause CONTRADICTS open issue 20261124T122109Z-kafka-updateconnectivity-on-a-well-formed-cluster-arn-this.md, which was filed from a behavioral check asserting the reverse (404 NotFoundException for the ghost ARN) and whose fix is what the emulator now does. The wire recording replayed here shows MSK answering 403 AccessDeniedException on this operation, and this step was reported with no owner. Reconcile the two sources of truth before flipping the ordering again; do not simply re-apply either one.
Fix: the refusal ordering/class in the operation's handler, services/service-com-amazonaws-kafka-kafka/src/ops/update_connectivity.rs, together with the shared helpers crate::state::authorization::authorize_registered_cluster / crate::state::authorization::no_resource_policy_for_cluster that it calls - the resource-scoped authorization decision must precede registry resolution for this operation, so an unregistered but well-formed cluster ARN takes the 403 AccessDeniedException class with the IAM-denial message template above.
Traces: kafka-cluster-mutations-notfound-2#task#2.

Cause 3 of 3 - the replicator not-found refusal message carries an 'Invalid parameter replicatorArn: ' qualifier MSK does not send.
AWS: Smithy com.amazonaws.kafka#DescribeReplicator - GET /replication/v1/replicators/{ReplicatorArn}, ReplicatorArn @required @httpLabel, modeled error NotFoundException (client, httpError 404). The message text is not modeled, so it is recorded behavior only: the recording is HTTP 404, x-amzn-errortype NotFoundException, message exactly 'The requested resource doesn’t exist.' (U+2019 right single quotation mark in 'doesn’t', not an ASCII apostrophe). Every character of that message is FIXED text - it carries no member name, ARN, id or value from the request or from state, and in particular no 'Invalid parameter <member>: ' qualifier.
Emulator: same 404 and same NotFoundException code, but the message is 'Invalid parameter replicatorArn: The requested resource doesn’t exist.' - the emulator prepends a parameter qualifier to the fixed sentence.
Why: the message is part of the refusal contract. Replicator reconcilers, providers and support tooling that match MSK's refusal text (or assert it in tests that pass against AWS) see a different sentence, so an exact-match branch misses and a logged/surfaced error does not read as AWS's.
NOTE for the fixer - this cause CONTRADICTS open issue 20261129T234049Z-kafka-msk-replicator-not-found-refusals-omit-the-invalid.md, which was filed from behavioral checks requiring exactly that qualifier and whose fix produced the current wording. Three independent wire fixtures record the UNQUALIFIED sentence for DescribeReplicator. Reconcile the two before changing the wording again; the replay reported these steps with no owner.
Fix: the not-found error construction behind the replicator read/delete paths in the kafka crate (the shared replicator-lookup helper used by DescribeReplicator and the sibling replicator operations) - it must emit the service's single fixed sentence with no parameter qualifier, and keep the U+2019 apostrophe.
Traces: kafka-replicator-not-found-and-validation-errors#task#1, kafka-replicator-notfound-errors#task#1, kafka-replicator-notfound-paths#task#1.

## Evidence
Wire corpus simparity-wire-aws-v1 replayed against the emulator built from this checkout (branch issues/finder-wi-05408eddd2de4dd38118d2780ff898eb-1796171981775): 51 fixtures replayed, 186 steps, 181 passed, 5 mismatched, 0 errored, 0 blocked, score 97.3%, emulator_up=true (/__admin/health 200). 3 divergence clusters, all kafka, none carrying a stub_path and none carrying an owned_by.

Cause 1 - [mismatch] kafka / GetCompatibleKafkaVersions, fixture kafka-catalog-get-compatible-kafka-versions step task#1, status 200 -> 200, body diverges at ten positions of $.compatibleKafkaVersions:
  [1]  expected {'sourceVersion': '3.9.x.kraft', 'targetVersions': ['4.1.x.kraft','4.0.x.kraft']}        got {'sourceVersion': '2.1.0', 'targetVersions': ['3.6.0','3.7.x','3.8.x','3.9.x']}
  [4]  expected {'sourceVersion': '3.7.x.kraft', 'targetVersions': ['4.1.x.kraft','3.8.x.kraft','3.9.x.kraft','4.0.x.kraft']}  got {'sourceVersion': '2.4.1', 'targetVersions': ['3.6.0','3.7.x','3.8.x','3.9.x']}
  [16] expected {'sourceVersion': '3.9.x.kraft', 'targetVersions': ['4.2.x.kraft']}                      got {'sourceVersion': '2.8.2.tiered', 'targetVersions': ['3.6.0','3.7.x','3.8.x','3.9.x']}
  [27] expected {'sourceVersion': '3.6.0', 'targetVersions': ['3.9.x','3.8.x']}                          got {'sourceVersion': '3.8.x', 'targetVersions': ['3.9.x']}
  [34] expected {'sourceVersion': '3.8.x.kraft', 'targetVersions': ['4.1.x.kraft','3.9.x.kraft','4.0.x.kraft']}  got {'sourceVersion': '4.1.x.kraft', 'targetVersions': []}
  [36] expected {'sourceVersion': '3.8.x', 'targetVersions': ['3.9.x']}                                   got {'sourceVersion': '4.2.x.kraft', 'targetVersions': []}
  [24] expected {'sourceVersion': '2.6.0', 'targetVersions': ['3.6.0','3.7.x','3.8.x','3.9.x']}           got {'sourceVersion': '3.6.0.1', 'targetVersions': ['3.7.x','3.8.x','3.9.x']}
  [26] expected {'sourceVersion': '2.7.0', 'targetVersions': ['3.6.0','3.7.x','3.8.x','3.9.x']}           got {'sourceVersion': '3.7.x.kraft', 'targetVersions': ['3.8.x.kraft','3.9.x.kraft','4.0.x.kraft','4.1.x.kraft']}
  [28] expected {'sourceVersion': '2.3.1', 'targetVersions': ['3.6.0','3.7.x','3.8.x','3.9.x']}           got {'sourceVersion': '3.8.x.kraft', 'targetVersions': ['3.9.x.kraft','4.0.x.kraft','4.1.x.kraft']}
  [32] expected {'sourceVersion': '4.0.x.kraft', ...} (cluster detail truncated at this entry)
The pattern, not the individual numbers: the emulator publishes one blanket target list for every legacy source, an empty target list for every terminal KRaft source, and no row at all for the recorded KRaft-to-KRaft upgrade paths; its row order also differs from the published order.

Cause 2 - [mismatch] kafka / UpdateConnectivity, fixture kafka-cluster-mutations-notfound-2 step task#2:
  status:                     expected 403, got 404
  $headers.x-amzn-errortype:  expected 'AccessDeniedException', got 'NotFoundException'
  $.message:                  expected 'User: arn:aws:iam::000000000000:user/emulator is not authorized to perform: kafka:UpdateConnectivity on resource: arn:aws:kafka:us-west-2:000000000000:cluster/sim2real-probe-kafka-missing-connectivity-90c735fd/aaaaaaaa-bbbb-cccc-dddd-aaaabbbbcccc-1 because no resource-based policy allows the kafka:UpdateConnectivity action', got 'The requested resource doesn’t exist.'
In the expected message the fixed text is 'User: ' / ' is not authorized to perform: kafka:UpdateConnectivity on resource: ' / ' because no resource-based policy allows the kafka:UpdateConnectivity action'; the principal ARN (account, user) and the cluster ARN (name, uuid) are values taken from the request and the emulator's own identity, and the literal account 000000000000, user 'emulator', region us-west-2 and the generated cluster name/uuid in the recording are per-run values, not requirements.

Cause 3 - [mismatch] kafka / DescribeReplicator, fixture kafka-replicator-not-found-and-validation-errors step task#1 (same cluster: kafka-replicator-notfound-errors#task#1, kafka-replicator-notfound-paths#task#1), status 404 -> 404:
  $.message: expected 'The requested resource doesn’t exist.', got 'Invalid parameter replicatorArn: The requested resource doesn’t exist.'
Status and x-amzn-errortype (NotFoundException) match; only the message diverges, and it diverges by a fixed prefix the recording does not contain - no per-run value is involved.

Smithy consulted (services/service-com-amazonaws-kafka-kafka/smithy-model/com-amazonaws-kafka-kafka.json): GetCompatibleKafkaVersions GET /v1/compatible-kafka-versions, ClusterArn optional @httpQuery, output CompatibleKafkaVersions/compatibleKafkaVersions (content unmodeled); UpdateConnectivity PUT /v1/clusters/{ClusterArn}/connectivity, errors BadRequestException 400 / ForbiddenException 403 / NotFoundException 404 / UnauthorizedException 401 / InternalServerErrorException 500 / ServiceUnavailableException 503 (AccessDeniedException is not in the modeled set, so the recorded 403 code is recorded behavior); DescribeReplicator GET /replication/v1/replicators/{ReplicatorArn}, NotFoundException client 404 (message unmodeled).

Open issues that do NOT cover these steps: 20261124T122109Z-kafka-updateconnectivity-on-a-well-formed-cluster-arn-this.md and 20261129T234049Z-kafka-msk-replicator-not-found-refusals-omit-the-invalid.md assert the OPPOSITE of causes 2 and 3 from behavioral checks and carry no wire replay key (the replay reported both steps unowned); 20261102T083811Z-kafka-createconfiguration-s-unsupported-kafkaversions-refusal-message-is-the.md covers a CreateConfiguration refusal message, not the published matrix.

## Steps to Reproduce
Boot the emulator built from this checkout and replay wire corpus simparity-wire-aws-v1 (fixtures kafka-catalog-get-compatible-kafka-versions step task#1, kafka-cluster-mutations-notfound-2 step task#2, kafka-replicator-not-found-and-validation-errors step task#1, plus kafka-replicator-notfound-errors#task#1 and kafka-replicator-notfound-paths#task#1), or reproduce each cause directly with an AWS SDK/CLI pointed at the emulator's kafka endpoint:

Cause 1 (GetCompatibleKafkaVersions):
1. Call GetCompatibleKafkaVersions with NO cluster ARN: `aws kafka get-compatible-kafka-versions` (GET /v1/compatible-kafka-versions).
2. Expect HTTP 200 whose compatibleKafkaVersions is the published matrix in published order, every row carrying that source's own target list, including the KRaft-to-KRaft rows (e.g. a '3.9.x.kraft' row offering 4.1.x.kraft/4.0.x.kraft, another offering 4.2.x.kraft, a '3.7.x.kraft' and a '3.8.x.kraft' row offering their KRaft targets, '3.6.0' -> 3.9.x/3.8.x, '3.8.x' -> 3.9.x).
3. Observe instead a derived ladder: every legacy source carries the same blanket list ['3.6.0','3.7.x','3.8.x','3.9.x'], terminal KRaft sources carry an empty targetVersions, the recorded KRaft upgrade rows are missing, and the row order differs.
4. Cross-check `aws kafka list-kafka-versions` - it projects the same catalog and must agree with the fixed matrix.

Cause 2 (UpdateConnectivity):
5. Read the caller identity (`aws sts get-caller-identity`) and build a well-formed MSK cluster ARN in that account and the endpoint's region that no cluster exists for: arn:aws:kafka:<region>:<account>:cluster/<never-created-name>/<uuid>-1.
6. `aws kafka update-connectivity --cluster-arn <that ARN> --current-version 1 --connectivity-info '{"PublicAccess":{"Type":"SERVICE_PROVIDED_EIPS"}}'` (PUT /v1/clusters/{ClusterArn}/connectivity).
7. Expect HTTP 403, x-amzn-errortype: AccessDeniedException, message 'User: <caller principal ARN> is not authorized to perform: kafka:UpdateConnectivity on resource: <the submitted cluster ARN> because no resource-based policy allows the kafka:UpdateConnectivity action'.
8. Observe instead HTTP 404, x-amzn-errortype: NotFoundException, message 'The requested resource doesn’t exist.'.

Cause 3 (DescribeReplicator):
9. Build a replicator ARN that was never issued: arn:aws:kafka:<region>:<account>:replicator/<unused-name>/<uuid>.
10. `aws kafka describe-replicator --replicator-arn <that ARN>` (GET /replication/v1/replicators/{ReplicatorArn}).
11. Expect HTTP 404, NotFoundException, message exactly 'The requested resource doesn’t exist.' (U+2019 apostrophe, no qualifier).
12. Observe instead the same 404/NotFoundException with 'Invalid parameter replicatorArn: ' prefixed to that sentence. The sibling replicator not-found paths exercised by kafka-replicator-notfound-errors and kafka-replicator-notfound-paths must land on the unqualified sentence too.

13. Re-replay all five steps listed above to confirm every cause is closed.
