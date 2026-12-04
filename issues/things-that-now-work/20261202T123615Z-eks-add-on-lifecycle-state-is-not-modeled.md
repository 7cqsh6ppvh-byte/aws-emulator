Issue-Source: trace-sweep-divergence
Issue-Trace: eks-efsfips-traj-reference-install-retry-and-update-while-creating
Issue-Step: task#12
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: eks-efsfips-traj-reference-install-retry-and-update-while-creating eks-efsfips-traj-rollback-delete-and-reinstall-while-deleting
Issue-Shape-Id: com.amazonaws.eks#AWSWesleyFrontend
Issue-Key: eks|UpdateAddon|4xx->2xx|$.addonName
Issue-Key: eks|UpdateAddon|4xx->2xx|$.clusterName
Issue-Key: eks|UpdateAddon|4xx->2xx|$.message
Issue-Key: eks|UpdateAddon|4xx->2xx|$headers.x-amzn-errortype
Issue-Key: eks|UpdateAddon|4xx->2xx|status
Issue-Key: eks|DescribeAddon|2xx->2xx|$.addon.health.issues[*]
Issue-Key: eks|DescribeAddon|2xx->4xx|$.addon
Issue-Key: eks|DescribeAddon|2xx->4xx|status
Issue-Key: eks|DeleteAddon|2xx->4xx|$.addon
Issue-Key: eks|DeleteAddon|2xx->4xx|status
Issue-Key: eks|CreateAddon|4xx->2xx|$.message
Issue-Key: eks|CreateAddon|4xx->2xx|$headers.x-amzn-errortype
Issue-Key: eks|CreateAddon|4xx->2xx|status
Issue-Commit: 5a3ae73e2d2c3345affb720d676a0ed31aeb0d86

# eks add-on lifecycle state is not modeled: CREATING/DELETING are neither observable nor gated (5 causes)

> _Note: this issue was identified against the code base at commit `5a3ae73e2d2c3345affb720d676a0ed31aeb0d86`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateAddon

## Description
The emulator does not keep an EKS add-on in a transitional lifecycle state. AddonStatus models CREATING, ACTIVE, CREATE_FAILED, UPDATING, DELETING, DELETE_FAILED, DEGRADED and UPDATE_FAILED (Smithy: com.amazonaws.eks#AddonStatus), and AWS both PUBLISHES the transitional state on Addon.status and REFUSES a conflicting mutation while the add-on sits in one, with ResourceInUseException (Smithy: CreateAddon/UpdateAddon error ResourceInUseException, @httpError 409, members clusterName/addonName/message). This emulator instead treats an add-on as either fully present-and-ACTIVE or absent: a delete removes it outright rather than parking it in DELETING, and no mutation consults the current state before succeeding. Five distinct causes follow from that, all on the same add-on state machine.

Cause 1 of 5: UpdateAddon is not gated on the add-on's in-progress state.
AWS: an UpdateAddon against an add-on that is still in CREATING is refused with ResourceInUseException -> HTTP 409, x-amzn-errortype naming that error, and the error body carries clusterName, addonName and message. The message's fixed text is the sentence template 'Addon <addonName> cannot be updated as it is currently in <status> state'; the variable parts are addonName (from the request's addonName path label) and the add-on's CURRENT status from emulator state ('CREATING' here), and clusterName/addonName in the body come from the request path labels. Recorded response: 409 with clusterName '<the request's cluster>', addonName 'aws-efs-csi-driver', message 'Addon aws-efs-csi-driver cannot be updated as it is currently in CREATING state'.
Emulator: answers 200 with an UpdateAddon success payload — no status, no error code, no message, no x-amzn-errortype header.
Why: a client that installs an add-on and immediately retries an update believes the second update was accepted. It then polls an update id that reflects no real work, and the configuration change it thought it applied is silently lost; retry/backoff logic keyed on 409 never engages.
Fix: UpdateAddon's handler, in the pre-mutation state gate — read the stored add-on's status and raise ResourceInUseException (409) for any non-settled status before performing the update.
Traces: eks-efsfips-traj-reference-install-retry-and-update-while-creating#task#12.

Cause 2 of 5: an add-on in CREATING is given a fabricated health issue.
AWS: Addon.health.issues is an AddonIssueList and is EMPTY for a healthy add-on; InsufficientNumberOfReplicas is a real AddonIssueCode (Smithy: com.amazonaws.eks#AddonIssueCode) but AWS publishes it only when the add-on's deployments genuinely have unschedulable pods. The recording shows DescribeAddon returning health with no issues for this add-on at this point in its life.
Emulator: DescribeAddon returns an extra health issue {code: 'InsufficientNumberOfReplicas', message: 'The add-on is unhealthy because all deployments have all pods unscheduled no nodes available to schedule pods'} — note the message is also ungrammatical and is the emulator's own wording, not AWS's.
Why: a client or operator that treats a non-empty health.issues list as a failure signal (the documented use of the field) aborts or alarms on a perfectly normal install. Health is the field add-on readiness checks key on, so this makes a healthy add-on indistinguishable from a broken one.
Fix: DescribeAddon's add-on-health projection in the add-on state — do not synthesize issues; emit health.issues only from a modeled unhealthy condition, and leave it empty otherwise.
Traces: eks-efsfips-traj-reference-install-retry-and-update-while-creating#task#9.

Cause 3 of 5: a deleted add-on is dropped from state instead of being held in DELETING, so DescribeAddon 404s.
AWS: DeleteAddon starts an asynchronous teardown; the add-on remains describable with status 'DELETING' until teardown finishes. DescribeAddon (Smithy: GET /clusters/{clusterName}/addons/{addonName}, success code 200, output member addon: Addon) therefore answers 200 with the full Addon — addonName, clusterName, status 'DELETING', addonVersion, health, addonArn, createdAt/modifiedAt, configurationValues, namespaceConfig — and only answers ResourceNotFoundException (404) once the add-on is actually gone.
Emulator: answers 404 with no addon at all, immediately after the delete was accepted.
Why: the standard delete-then-poll loop (delete, then DescribeAddon until it 404s or reports a terminal state) cannot observe DELETING. A client cannot distinguish 'teardown in progress' from 'teardown complete', so it either declares success before the add-on is torn down or treats its own successful delete as a missing-resource error.
Fix: DeleteAddon's handler and the add-on state — transition the stored add-on to DELETING and keep it readable until the teardown completes, rather than removing the record on the delete call.
Traces: eks-efsfips-traj-rollback-delete-and-reinstall-while-deleting#task#8.

Cause 4 of 5: a second DeleteAddon on an add-on already in DELETING answers 404 instead of 200.
AWS: DeleteAddon on an add-on that is already DELETING is accepted and returns 200 with the add-on in its DELETING state (output member addon: Addon, status 'DELETING') — the operation is effectively idempotent while teardown is in flight; 404 ResourceNotFoundException is reserved for an add-on that does not exist.
Emulator: answers 404 with no addon, because the first delete already erased the record (same root as Cause 3, observed through DeleteAddon rather than DescribeAddon).
Why: a client that re-issues a delete after a timeout or a dropped response gets a hard not-found error for a resource it legitimately owns, and cannot tell a lost response from a wrong cluster/add-on name.
Fix: DeleteAddon's handler — make the delete path idempotent over the DELETING state and return the stored add-on rather than erasing it.
Traces: eks-efsfips-traj-rollback-delete-and-reinstall-while-deleting#task#9.

Cause 5 of 5: CreateAddon is not gated on an add-on that still exists in DELETING.
AWS: CreateAddon for an add-on name that is still present on the cluster (including one being torn down) is refused with ResourceInUseException -> HTTP 409, with x-amzn-errortype naming that error. The message for this error class is the fixed sentence 'Addon already exists.' — it has no variable parts; the add-on and cluster identity travel in the error's addonName/clusterName members.
Emulator: answers 200 and creates a fresh add-on, because the DELETING add-on is no longer in state to conflict with.
Why: a reinstall issued during teardown appears to succeed and silently replaces the record of the add-on still being deleted. The client ends up with one add-on object whose state mixes a finished teardown and a new install, and the documented 'wait for the delete, then recreate' sequence is never enforced — so no client is ever told to wait.
Fix: CreateAddon's handler, in the pre-create existence check — raise ResourceInUseException (409) with AWS's 'Addon already exists.' message when an add-on of that name exists on the cluster in ANY state, including DELETING.
Traces: eks-efsfips-traj-rollback-delete-and-reinstall-while-deleting#task#10.

Related but NOT covering these: open issue 20261130T015441Z-eks-nine-multi-step-flows-never-reach-their.md concerns the cost of polling asynchronous EKS transitions, and 20261202T034149Z-eks-published-catalog-reads-serve-emulator-authored-add.md concerns the published add-on/cluster-version catalogue. Neither carries the replay keys above, and neither addresses the add-on status gate or the DELETING record.

## Evidence
Replay of trace set simparity-wire-aws-v1 (58 fixtures, 486 steps, 388 passed, 98 mismatched). All five clusters report verdict 'mismatch' with empty stub_path and empty owned_by.

Cause 1 — fixture eks-efsfips-traj-reference-install-retry-and-update-while-creating, step task#12, UpdateAddon:
  expected status 409, actual 200
  $.clusterName: missing (expected the probe cluster name, got None)
  $.addonName: missing (expected 'aws-efs-csi-driver', got None)
  $.message: missing (expected 'Addon aws-efs-csi-driver cannot be updated as it is currently in CREATING state', got None)
  $headers.x-amzn-errortype: missing (expected an error type, got None)

Cause 2 — fixture eks-efsfips-traj-reference-install-retry-and-update-while-creating, step task#9, DescribeAddon:
  expected status 200, actual 200
  $.addon.health.issues[0]: extra (expected None, got {'code': 'InsufficientNumberOfReplicas', 'message': 'The add-on is unhealthy because all deployments have all pods unscheduled no nodes available to schedule pods'})

Cause 3 — fixture eks-efsfips-traj-rollback-delete-and-reinstall-while-deleting, step task#8, DescribeAddon:
  expected status 200, actual 404
  $.addon: missing — expected the full Addon with addonName 'aws-efs-csi-driver', status 'DELETING', addonVersion 'v3.5.2-eksbuild.1', health.issues [], configurationValues '{"useFIPS": true}', namespaceConfig {'namespace': 'kube-system'}; got None

Cause 4 — same fixture, step task#9, DeleteAddon:
  expected status 200, actual 404
  $.addon: missing — expected the same Addon with status 'DELETING' (modifiedAt advanced); got None

Cause 5 — same fixture, step task#10, CreateAddon:
  expected status 409, actual 200
  $.message: missing (expected 'Addon already exists.', got None)
  $headers.x-amzn-errortype: missing (expected an error type, got None)

Smithy model consulted (services/service-com-amazonaws-eks-awswesleyfrontend/smithy-model/com-amazonaws-eks-awswesleyfrontend.json): AddonStatus enum = CREATING|ACTIVE|CREATE_FAILED|UPDATING|DELETING|DELETE_FAILED|DEGRADED|UPDATE_FAILED; CreateAddon and UpdateAddon both model ResourceInUseException with @httpError 409 (members clusterName, nodegroupName, addonName, message); DescribeAddon GET /clusters/{clusterName}/addons/{addonName} -> 200 {addon: Addon}; DeleteAddon DELETE /clusters/{clusterName}/addons/{addonName} -> 200 {addon: Addon}; AddonIssueCode includes InsufficientNumberOfReplicas.

Host names, cluster/add-on suffixes, ARNs, uuids and the createdAt/modifiedAt epochs in the recordings are per-run values and are not part of the requirement; the statuses, error codes, the message templates and the presence/absence of the addon and health.issues members are.

## Steps to Reproduce
Causes 1 and 2 (fixture eks-efsfips-traj-reference-install-retry-and-update-while-creating):
1. CreateCluster and wait for it to become ACTIVE.
2. CreateAddon on that cluster with addonName 'aws-efs-csi-driver', addonVersion 'v3.5.2-eksbuild.1' and configurationValues '{"useFIPS": true}'. The add-on is now in CREATING.
3. DescribeAddon for that add-on (step task#9). Observe addon.health.issues carries a synthesized InsufficientNumberOfReplicas entry; AWS returns an empty issues list.
4. While the add-on is still CREATING, call UpdateAddon on it (step task#12). Observe 200 with an update payload; AWS answers 409 ResourceInUseException with message 'Addon aws-efs-csi-driver cannot be updated as it is currently in CREATING state' plus clusterName/addonName and an x-amzn-errortype header.

Causes 3, 4 and 5 (fixture eks-efsfips-traj-rollback-delete-and-reinstall-while-deleting):
1. CreateCluster, wait for ACTIVE, then CreateAddon 'aws-efs-csi-driver' with configurationValues '{"useFIPS": true}' and wait for ACTIVE.
2. DeleteAddon for that add-on. It is accepted and should enter DELETING.
3. DescribeAddon for the same add-on (step task#8). Observe 404 with no addon; AWS answers 200 with the add-on at status 'DELETING'.
4. DeleteAddon again for the same add-on (step task#9). Observe 404; AWS answers 200 with the add-on still at status 'DELETING'.
5. CreateAddon the same add-on name on the same cluster while the delete is still in flight (step task#10). Observe 200 and a new add-on; AWS answers 409 ResourceInUseException with message 'Addon already exists.'

Re-replay the trace set to confirm: the representative binding is eks-efsfips-traj-reference-install-retry-and-update-while-creating#task#12, plus the four bindings in trace_ids.
