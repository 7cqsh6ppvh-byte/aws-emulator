Issue-Source: trace-sweep-divergence
Issue-Trace: ecs-register-task-definition-container-cpu-exceeds-task-cpu-rejected
Issue-Step: task#3
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: ecs-register-task-definition-container-cpu-exceeds-task-cpu-rejected ecs-register-task-definition-cpu-below-minimum-rejected ecs-register-task-definition-invalid-volume-name-rejected ecs-register-task-definition-container-memory-exceeds-task-memory-rejected ecs-register-task-definition-rejects-port-mapping-name-starting-with-hyphen ecs-fargate-linux-parameters-unsupported-fields ecs-fargate-task-definition-rejects-awslogs-without-stream-prefix ecs-register-task-definition-volumes-from-missing-source-container-rejected ecs-launch-and-exec-client-refusals ecs-register-task-definition-rejects-invalid-container-name ecs-register-task-definition-rejects-links-with-awsvpc-mode ecs-register-task-definition-rejects-no-essential-container ecs-register-task-definition-rejects-short-health-check-interval ecs-register-task-definition-rejects-undeclared-mount-point-volume
Issue-Shape-Id: com.amazonaws.ecs#AmazonEC2ContainerServiceV20141113
Issue-Key: ecs|RegisterTaskDefinition|2xx->2xx|$.taskDefinition.revision
Issue-Key: ecs|RegisterTaskDefinition|2xx->2xx|$.taskDefinition.taskDefinitionArn
Issue-Key: ecs|RegisterTaskDefinition|2xx->2xx|$.taskDefinition.compatibilities[*]
Issue-Key: ecs|RegisterTaskDefinition|2xx->2xx|$.taskDefinition.requiresAttributes[*]
Issue-Key: ecs|ListTaskDefinitions|2xx->2xx|$.taskDefinitionArns[*]
Issue-Related: 20261127T233730Z-ecs-registertaskdefinition-renders-task-definition-records-with-wrong.md
Issue-Commit: 10abd7223884c31e44635449bf9129fecbf2fd44

# ecs: 7 net-new task-definition registration and listing divergences

> _Note: this issue was identified against the code base at commit `10abd7223884c31e44635449bf9129fecbf2fd44`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
RegisterTaskDefinition

## Description
Seven net-new causes in the record ECS renders from RegisterTaskDefinition and in what ListTaskDefinitions enumerates for a family. Each is a separate work item; close all seven before submitting.

Pointer note (applies to causes 1-4): open issue 20261127T233730Z-ecs-registertaskdefinition-renders-task-definition-records-with-wrong.md discusses requiresAttributes, essential, compatibilities and the revision offset in prose, but its Issue-Trace-Ids line records only bare fixture ids with no '#step' half and it is bound to ecs-fargate-linux-parameters-unsupported-fields#task#7, so its replay pointer does not reach these steps and the replay reports them unowned. They are filed here so they are actually re-replayed; if the root cause turns out to be shared, close them together with that issue.

Cause 1 of 7: RegisterTaskDefinition drops the defaulted ContainerDefinition.essential and allocates the family's revision one too high.
AWS: Smithy ContainerDefinition.essential (target BoxedBoolean) documents 'If this parameter is omitted, a container is assumed to be essential', and the registered record returns the resolved value essential=true for every container that omitted it. Smithy TaskDefinition.revision / TaskDefinition.taskDefinitionArn: an invalid registration is refused (400, ClientException) and consumes no revision, so the first ACCEPTED registration of a family is revision 1 and its ARN ends ':1' — the ARN template is arn:aws:ecs:<region>:<account>:task-definition/<family>:<revision>, whose family and revision come from the request and from family state.
Emulator: containerDefinitions[0].essential is absent from the 200 response, and the revision is 2 with an ARN ending ':2', because the preceding invalid registration in the same fixture was accepted at 200 and already consumed revision 1.
Why: a client reading a revision back cannot tell which containers are essential, so stop-propagation and the 'at least one essential container' rule cannot be reasoned about from the API; and any client that pins, diffs or promotes '<family>:<revision>' addresses a revision AWS does not have, with the whole per-family sequence left permanently offset by one.
Fix: default resolution for ContainerDefinition.essential in the RegisterTaskDefinition handler and the TaskDefinition serializer; and the handler must complete request validation before allocating a revision from family state.
Traces: ecs-register-task-definition-container-cpu-exceeds-task-cpu-rejected#task#3 (same cluster: ecs-register-task-definition-cpu-below-minimum-rejected#task#3, ecs-register-task-definition-invalid-volume-name-rejected#task#3).

Cause 2 of 7: the same omission for a multi-container revision — essential is dropped for every container, not just the first.
AWS: each of the two container definitions that omit essential is returned with essential=true; the accepted revision is 1 and its ARN ends ':1'.
Emulator: containerDefinitions[0].essential and containerDefinitions[1].essential are both absent, and revision is 2 with an ARN ending ':2'.
Why: the defaulting is missing per-container rather than only for a single-container shortcut, so no multi-container revision can be read back correctly.
Fix: same as cause 1, applied over the whole containerDefinitions list.
Traces: ecs-register-task-definition-container-memory-exceeds-task-memory-rejected#task#3.

Cause 3 of 7: compatibilities is rendered with the wrong leading member for an EC2-only revision.
AWS: an EC2-only revision reports compatibilities[0] = 'EC2' and no second entry (Smithy: TaskDefinition.compatibilities -> list of Compatibility enum). essential is likewise returned as true, and the accepted revision is 1.
Emulator: compatibilities[0] = 'EXTERNAL' with an extra compatibilities[1] = 'EC2'; containerDefinitions[0].essential absent; revision 2 and ARN ending ':2'.
Why: compatibilities is read positionally by generated clients and by humans diffing definitions; advertising EXTERNAL first claims a launch mode the revision was never registered for, and placement is evaluated against the wrong candidate set.
Fix: the compatibilities derivation and ordering in the task-definition serializer.
Traces: ecs-register-task-definition-rejects-port-mapping-name-starting-with-hyphen#task#3.

Cause 4 of 7: the derived requiresAttributes entry names the wrong Docker remote-API version.
AWS: ECS derives the attributes a revision needs from its container definitions and returns them in the registered record (Smithy: TaskDefinition.requiresAttributes -> RequiresAttributes/Attribute; the specific derived capability set is recorded behavior only). For this revision the single derived attribute is the Docker remote-API capability at version 1.22 — the name is the fixed prefix 'com.amazonaws.ecs.capability.docker-remote-api.' plus the version the container definition's features actually require.
Emulator: derives the same prefix at version 1.18, i.e. requiresAttributes[0].name = 'com.amazonaws.ecs.capability.docker-remote-api.1.18'.
Why: the ECS agent and placement use requiresAttributes to decide which container instances can run a revision; advertising a lower Docker-API floor than the definition needs lets the revision be placed onto instances that cannot run it.
Fix: the requiresAttributes derivation in the RegisterTaskDefinition handler (the feature-to-minimum-API-version mapping), not the serializer.
Traces: ecs-fargate-linux-parameters-unsupported-fields#task#1.

Cause 5 of 7: the revision offset reproduces on a third family, confirming it is the allocation order and not one fixture's setup.
AWS: after an invalid registration is refused with 400, the next accepted registration of that family is revision 1 with an ARN ending ':1'.
Emulator: returns revision 2 and the family ARN ending ':2'.
Why: same as cause 1 — the returned ARN is the handle the caller goes on to reference in CreateService/UpdateService/RunTask, so every downstream reference is to a revision AWS does not have.
Fix: validate before allocating the revision counter in the RegisterTaskDefinition handler; the underlying 'invalid request accepted at 200' refusal clusters are owned by open issue 20261120T081747Z-ecs-registertaskdefinition-accepts-a-healthy-container-dependency-with.md, but the revision/ARN rendering here is unowned.
Traces: ecs-fargate-task-definition-rejects-awslogs-without-stream-prefix#task#3 (same cluster: ecs-register-task-definition-volumes-from-missing-source-container-rejected#task#3).

Cause 6 of 7: ListTaskDefinitions enumerates a revision that should never have been created, and therefore returns it first.
AWS: the family has exactly one revision, so taskDefinitionArns holds a single ARN — the one ending ':1' in AWS's numbering, which is the only accepted registration.
Emulator: taskDefinitionArns[0] is the ARN ending ':1' (the revision consumed by the refused request) and taskDefinitionArns[1] is an extra ARN ending ':2'; AWS returns one element where the emulator returns two.
Why: a client that lists a family to find its current revision picks the wrong element, and any 'latest revision' computation is off by one.
Fix: the ListTaskDefinitions handler reads family state, so this closes with the revision-allocation fix in cause 1/5; verify the listing after it.
Traces: ecs-fargate-task-definition-rejects-awslogs-without-stream-prefix#task#4 (same cluster: ecs-register-task-definition-container-memory-exceeds-task-memory-rejected#task#4, ecs-register-task-definition-rejects-port-mapping-name-starting-with-hyphen#task#4).

Cause 7 of 7: ListTaskDefinitions returns an ARN for a family AWS has no revisions of at all.
AWS: when every registration attempted for a family was refused, the family has no revisions and ListTaskDefinitions returns an empty taskDefinitionArns list.
Emulator: taskDefinitionArns[0] carries an ARN ending ':1' for that family — a revision that only exists because the refused registration was accepted at 200.
Why: the family appears to exist, so a client sees a deployable revision where AWS offers none, and cleanup/drift tooling deregisters or references a phantom revision.
Fix: as cause 6 — no revision may be recorded in family state for a request that must be refused.
Traces: ecs-launch-and-exec-client-refusals#task#10 (same cluster: the #task#2 step of the eleven ecs-register-task-definition-* refusal fixtures).

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout: 1661 steps, 109 mismatched, score 93.4%. All 44 divergence clusters are service=ecs; these seven carry an empty owned_by and an empty stub_path.

Cause 1 — RegisterTaskDefinition, HTTP 200 both sides. $.taskDefinition.containerDefinitions[0].essential: expected True, got None. $.taskDefinition.revision: expected 1, got 2. $.taskDefinition.taskDefinitionArn: expected the family ARN ending ':1', got the same ARN ending ':2'.
Cause 2 — RegisterTaskDefinition, HTTP 200 both sides. $.taskDefinition.containerDefinitions[0].essential and [1].essential: expected True, got None. $.taskDefinition.revision: expected 1, got 2; taskDefinitionArn ':1' vs ':2'.
Cause 3 — RegisterTaskDefinition, HTTP 200 both sides. $.taskDefinition.compatibilities[0]: expected 'EC2', got 'EXTERNAL'. $.taskDefinition.compatibilities[1]: expected absent, got 'EC2'. $.taskDefinition.containerDefinitions[0].essential: expected True, got None. revision 1 vs 2; taskDefinitionArn ':1' vs ':2'.
Cause 4 — RegisterTaskDefinition, HTTP 200 both sides. $.taskDefinition.requiresAttributes[0]: expected {'name': 'com.amazonaws.ecs.capability.docker-remote-api.1.22'}, got {'name': 'com.amazonaws.ecs.capability.docker-remote-api.1.18'}.
Cause 5 — RegisterTaskDefinition, HTTP 200 both sides. $.taskDefinition.revision: expected 1, got 2. $.taskDefinition.taskDefinitionArn: expected the family ARN ending ':1', got ':2'.
Cause 6 — ListTaskDefinitions, HTTP 200 both sides. $.taskDefinitionArns[0]: expected the family ARN ending ':2' at that position, got the one ending ':1'; $.taskDefinitionArns[1]: expected absent, got the extra ARN ending ':2' — one element expected, two returned.
Cause 7 — ListTaskDefinitions, HTTP 200 both sides. $.taskDefinitionArns[0]: expected absent (empty list), got an ARN ending ':1' for the family.

Family names, account ids and the random suffixes in the recorded ARNs are per-run values; the requirement is the revision number, the element count and the ':<revision>' suffix relationship, not the literal recorded strings.

## Steps to Reproduce
Replay the wire corpus (trace set simparity-wire-aws-v1) against the emulator and re-run these fixtures/steps:
1. ecs-register-task-definition-container-cpu-exceeds-task-cpu-rejected#task#3 — register the valid revision after the refused one; compare taskDefinition.containerDefinitions[0].essential, taskDefinition.revision and taskDefinition.taskDefinitionArn.
2. ecs-register-task-definition-container-memory-exceeds-task-memory-rejected#task#3 — same, for both containerDefinitions[*].essential.
3. ecs-register-task-definition-rejects-port-mapping-name-starting-with-hyphen#task#3 — compare taskDefinition.compatibilities ordering and contents, plus essential/revision.
4. ecs-fargate-linux-parameters-unsupported-fields#task#1 — compare taskDefinition.requiresAttributes[0].name.
5. ecs-fargate-task-definition-rejects-awslogs-without-stream-prefix#task#3 — compare taskDefinition.revision and taskDefinitionArn.
6. ecs-fargate-task-definition-rejects-awslogs-without-stream-prefix#task#4 — compare the taskDefinitionArns list length and ordering.
7. ecs-launch-and-exec-client-refusals#task#10 — ListTaskDefinitions for a family whose every registration was refused; expect an empty taskDefinitionArns.
