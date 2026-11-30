Issue-Source: trace-sweep-divergence
Issue-Trace: ecs-service-binpack-placement-field-must-be-cpu-or-memory
Issue-Step: task#5
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: ecs-service-binpack-placement-field-must-be-cpu-or-memory ecs-service-lifecycle-on-cluster ecs-service-zero-desired-explicit-deployment-defaults-and-empty-lists-tag-change-then-inactive ecs-run-task-started-by-accepts-long-and-mixed-charset-values
Issue-Shape-Id: com.amazonaws.ecs#AmazonEC2ContainerServiceV20141113
Issue-Key: ecs|DescribeServices|2xx->2xx|$.services[*].availabilityZoneRebalancing
Issue-Key: ecs|UpdateService|2xx->2xx|$.service.availabilityZoneRebalancing
Issue-Key: ecs|DeleteService|2xx->2xx|$.service.availabilityZoneRebalancing
Issue-Key: ecs|DescribeServices|2xx->2xx|$.services[*]
Issue-Key: ecs|DescribeTasks|2xx->2xx|$.tasks[*].containers[*].imageDigest
Issue-Related: 20261127T233730Z-ecs-task-exec-and-cluster-calls-answer-with.md
Issue-Commit: 05a97803afd4949feb84d976e2dc33f06f4c4f1d

# ECS service and task records render wrong field values (5 causes)

> _Note: this issue was identified against the code base at commit `05a97803afd4949feb84d976e2dc33f06f4c4f1d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeServices

## Description
Five net-new root causes in the ECS service and task RECORDS the emulator serves: the per-service availabilityZoneRebalancing value is not carried from the request into the record (and the write-path and read-path responses disagree about it in opposite directions), the service record a DescribeServices after an UpdateService returns does not match the recorded one, and the task record a DescribeTasks returns omits two members, names the wrong ENI attachment detail and over-counts the task version. Each is a separate work item; all five must be closed before submitting.

Related but NOT covering: issues 20261116T130854Z-ecs-service-records-drop-configuration-the-emulator-was.md and 20261120T005727Z-ecs-service-records-report-the-wrong-availabilityzonerebalancing-default.md are RESOLVED and therefore cover none of the failures below (causes 1-4 are the same family resurfacing); open issues 20261129T051107Z-ecs-describeservices-reports-daemon-scheduling-strategy-and-daemon.md and 20261126T050759Z-ecs-2-net-new-causes-describeservices-never-reports.md touch DescribeServices but carry none of these replay keys; open issue 20261127T233730Z-ecs-task-exec-and-cluster-calls-answer-with.md describes the same three task members as cause 5 but the replay does not mark this cluster owned by it (the cluster's key now also carries containers[].imageDigest), so cause 5 is filed here and can be closed together with it if the root cause is shared.

Cause 1 of 5: DescribeServices reports availabilityZoneRebalancing ENABLED for a service whose effective value is DISABLED (fixture ecs-service-binpack-placement-field-must-be-cpu-or-memory, step task#5).
AWS: Smithy (com.amazonaws.ecs) CreateServiceRequest$availabilityZoneRebalancing and UpdateServiceRequest$availabilityZoneRebalancing both target the enum AvailabilityZoneRebalancing (values ENABLED, DISABLED), and the member documentation states the defaulting rule exactly: "For create service requests, when no value is specified for AvailabilityZoneRebalancing, Amazon ECS defaults the value to ENABLED"; "For update service requests, when no value is specified ... Amazon ECS defaults to the existing service's AvailabilityZoneRebalancing value. If the service never had an AvailabilityZoneRebalancing value set, Amazon ECS treats this as DISABLED." The default therefore applies only where the caller supplied nothing: the effective value is a per-service property, and every view of the service (Service$availabilityZoneRebalancing) reports that stored value. The recorded DescribeServices for this service reports DISABLED.
Emulator: DescribeServices answers 200 but reports services[0].availabilityZoneRebalancing = 'ENABLED'.
Why: a client that reads the service back to confirm the rebalancing setting it asked for is told the opposite of what is in force, and any read-after-write reconciliation (CloudFormation-style drift detection, an operator console, a compliance sweep that requires AZ rebalancing off) reports a service configuration the caller never requested and can never make converge.
Fix: the service state record and the CreateService/UpdateService handlers that populate it must store the caller's availabilityZoneRebalancing (applying the documented create-vs-update default only when the member is absent), and the DescribeServices serializer must report that stored value instead of a constant.
Traces: ecs-service-binpack-placement-field-must-be-cpu-or-memory#task#5 (cluster also covers ecs-service-lifecycle-on-cluster#task#12, ecs-service-zero-desired-explicit-deployment-defaults-and-empty-lists-tag-change-then-inactive#task#12 and #task#14).

Cause 2 of 5: the UpdateService response reports availabilityZoneRebalancing DISABLED where the effective value is ENABLED (fixture ecs-service-lifecycle-on-cluster, step task#5).
AWS: Smithy UpdateService returns UpdateServiceResponse$service -> Service, i.e. the service record as it stands after the update, so Service$availabilityZoneRebalancing echoes the effective value — ENABLED here (the value the update request carries, or the existing one it preserves per the member documentation quoted in cause 1).
Emulator: 200 with service.availabilityZoneRebalancing = 'DISABLED'.
Why: the write response is the only confirmation a caller gets that the update took effect; reporting the opposite value makes a successful UpdateService look like a no-op (or like a silent downgrade), so callers re-issue the update in a loop or abort a rollout that in fact succeeded.
Fix: the UpdateService handler/serializer — apply the requested availabilityZoneRebalancing to the stored service and render the stored value in the returned Service, rather than emitting a default.
Hypothesis: causes 1 and 2 are the two halves of one defect — the value is not kept per service, and the read path and the write path each substitute a different constant (ENABLED on reads, DISABLED on writes).
Traces: ecs-service-lifecycle-on-cluster#task#5 (cluster also covers ecs-service-zero-desired-explicit-deployment-defaults-and-empty-lists-tag-change-then-inactive#task#11).

Cause 3 of 5: the DeleteService response reports availabilityZoneRebalancing DISABLED where the effective value is ENABLED (fixture ecs-service-lifecycle-on-cluster, step task#11).
AWS: Smithy DeleteService returns the deleted service's record (DeleteServiceResponse$service -> Service), so the record it carries holds the same effective availabilityZoneRebalancing the service had — ENABLED here.
Emulator: 200 with service.availabilityZoneRebalancing = 'DISABLED'.
Why: the delete response is what teardown and audit tooling records as the final state of the resource; the configuration it archives is not the configuration the service ran with.
Fix: the DeleteService serializer must render the stored service record (same stored-value path as cause 2).
Traces: ecs-service-lifecycle-on-cluster#task#11 (cluster also covers ecs-service-zero-desired-explicit-deployment-defaults-and-empty-lists-tag-change-then-inactive#task#13).

Cause 4 of 5: DescribeServices after an UpdateService returns a service record that does not match the recorded one (fixture ecs-service-lifecycle-on-cluster, step task#6).
AWS: Smithy DescribeServices returns services -> Service records; the recorded record for this service after the preceding UpdateService carries availabilityZoneRebalancing 'ENABLED' together with its deployment/revision/event members.
Emulator: 200, but the services[0] item does not match the recorded record at all (the replay reports the divergence at whole-item granularity, 'missing'/'extra' for services[0], because no field-by-field match could be established). The emulator's service record carries availabilityZoneRebalancing DISABLED at this point in the fixture, as the preceding UpdateService response in cause 2 shows, which is sufficient on its own to fail the record comparison.
Why: a client reading the service back after an update cannot confirm any part of the new state; a whole-record mismatch also means drift/diff tooling reports the service as entirely unrecognised rather than as one field off.
Fix: the DescribeServices serializer and the service state record it renders. Because the diff is reported at whole-item granularity, re-replay this step after causes 1-3 land to see whether any residual member (currentServiceDeployment, deployments, events) still differs, and close those with it.
Traces: ecs-service-lifecycle-on-cluster#task#6.

Cause 5 of 5: DescribeTasks omits taskComputeId, emits the wrong ENI attachment detail and over-counts Task$version (fixture ecs-run-task-started-by-accepts-long-and-mixed-charset-values, step task#7).
AWS: Smithy Task$attachments -> Attachment$details is documented "For elastic network interfaces, this includes the network interface ID, the MAC address, the subnet ID, and the private IPv4 address", and the recorded awsvpc attachment carries a 'privateDnsName' detail in the position the emulator fills with 'privateIPv4Address' — so the recorded detail set is strictly larger than what the emulator builds. Task$version is documented as a counter incremented once per task change that starts a CloudWatch event, for clients to compare against the version in their event stream; the recording shows 3 for this task at this point in its lifecycle. taskComputeId is recorded behavior only — the recording shows DescribeTasks returning a taskComputeId per task, and this repo's on-disk ECS model does not declare the member, so the recording is the authority.
Emulator: taskComputeId is absent; attachments[0].details[3] is {'name': 'privateIPv4Address', ...} where the recorded entry is {'name': 'privateDnsName', ...}; tasks[0].version is 6 where the recording has 3.
Why: a client that resolves a task's ENI by DNS name finds no privateDnsName detail to resolve, a client that keys a task to its compute allocation has no taskComputeId to key on, and a version counter that advances twice as fast as AWS's breaks every optimistic-concurrency / change-detection loop built on Task$version (it concludes it has missed events that never happened).
Fix: the DescribeTasks serializer and the ENI attachment-detail construction in task state, plus the version accounting in the task state machine (one increment per externally visible transition).
Not filed as a requirement: the same cluster reports containers[0].imageDigest differing in VALUE ('sha256:a46257…' recorded vs 'sha256:70de3a…' served). A recorded image digest is the digest of the image the recording's registry actually held; it is not reproducible from the request or from emulator state, so it is NOT part of this cause and must not be closed by hard-coding the recorded digest.
Traces: ecs-run-task-started-by-accepts-long-and-mixed-charset-values#task#7 (cluster also covers #task#9).

## Evidence
Replay of trace set simparity-wire-aws-v1 against the booted emulator (emulator_up=true, 1661 steps, 1544 passed, score 93%). All five clusters are reported with stub_path empty and owned_by empty.

Cause 1 — fixture ecs-service-binpack-placement-field-must-be-cpu-or-memory, step task#5, DescribeServices, 200 vs 200:
  $.services[0].availabilityZoneRebalancing: expected 'DISABLED', got 'ENABLED'
  (4 affected steps: + ecs-service-lifecycle-on-cluster#task#12, ecs-service-zero-desired-explicit-deployment-defaults-and-empty-lists-tag-change-then-inactive#task#12, #task#14)

Cause 2 — fixture ecs-service-lifecycle-on-cluster, step task#5, UpdateService, 200 vs 200:
  $.service.availabilityZoneRebalancing: expected 'ENABLED', got 'DISABLED'
  (2 affected steps: + ecs-service-zero-desired-explicit-deployment-defaults-and-empty-lists-tag-change-then-inactive#task#11)

Cause 3 — fixture ecs-service-lifecycle-on-cluster, step task#11, DeleteService, 200 vs 200:
  $.service.availabilityZoneRebalancing: expected 'ENABLED', got 'DISABLED'
  (2 affected steps: + ecs-service-zero-desired-explicit-deployment-defaults-and-empty-lists-tag-change-then-inactive#task#13)

Cause 4 — fixture ecs-service-lifecycle-on-cluster, step task#6, DescribeServices, 200 vs 200:
  $.services[0]: missing / extra — the whole recorded service record failed to match. The recorded record carries availabilityZoneRebalancing 'ENABLED', currentServiceDeployment, one currentServiceRevisions entry, deploymentConfiguration {maximumPercent 200, minimumHealthyPercent 100, strategy ROLLING}, one deployments entry with rolloutState 'COMPLETED', and events including '(service <name>) has reached a steady state.'

Cause 5 — fixture ecs-run-task-started-by-accepts-long-and-mixed-charset-values, step task#7, DescribeTasks, 200 vs 200:
  $.tasks[0].taskComputeId: expected present, got None
  $.tasks[0].attachments[0].details[3]: expected {'name': 'privateDnsName', 'value': <shaped-not-asserted>}, got {'name': 'privateIPv4Address', 'value': '172.31.0.4'}
  $.tasks[0].version: expected 3, got 6
  $.tasks[0].containers[0].imageDigest: expected 'sha256:a46257e06c82ad85242d0d38077d0a52d9896389ca60a1a59d3463db586e5fa4', got 'sha256:70de3af0e1849182b820aa52a10e3351b049aad7e61d97d2cf27fee3a59c382f' — reported for completeness only; a recorded registry digest is not a requirement (see Description).
  (2 affected steps: + #task#9)

Smithy consulted (services/service-com-amazonaws-ecs-amazonec2containerservicev20141113/smithy-model/com-amazonaws-ecs-amazonec2containerservicev20141113.json): AvailabilityZoneRebalancing enum = [ENABLED, DISABLED]; CreateServiceRequest$availabilityZoneRebalancing / UpdateServiceRequest$availabilityZoneRebalancing member documentation (create defaults to ENABLED, update preserves the existing value, DISABLED if never set); CreateService/UpdateService/DeleteService all return Service; DescribeServices -> services: Tasks/Service records; Task$version, Task$attachments -> Attachment$details.

## Steps to Reproduce
1. git_clone, then replay_wire_corpus (trace set simparity-wire-aws-v1).
2. Cause 1 — ecs-service-binpack-placement-field-must-be-cpu-or-memory#task#5: create the fixture's service, then DescribeServices it. Expect services[0].availabilityZoneRebalancing 'DISABLED'; the emulator reports 'ENABLED'.
3. Cause 2 — ecs-service-lifecycle-on-cluster#task#5: UpdateService on the fixture's service and read the response's service.availabilityZoneRebalancing. Expect 'ENABLED'; the emulator reports 'DISABLED'.
4. Cause 3 — ecs-service-lifecycle-on-cluster#task#11: DeleteService the same service and read service.availabilityZoneRebalancing in the response. Expect 'ENABLED'; the emulator reports 'DISABLED'.
5. Cause 4 — ecs-service-lifecycle-on-cluster#task#6: DescribeServices immediately after the UpdateService of step 3 and compare the whole services[0] record against the recording.
6. Cause 5 — ecs-run-task-started-by-accepts-long-and-mixed-charset-values#task#7 (and #task#9): RunTask with an awsvpc task definition, then DescribeTasks on the task; inspect tasks[0].taskComputeId, tasks[0].attachments[0].details (look for the privateDnsName entry) and tasks[0].version.
7. Re-replay the fixture/step pairs in Issue-Trace / Issue-Trace-Ids to confirm every cause is closed.
