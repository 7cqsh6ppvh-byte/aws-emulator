Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: eks.concurrent-cluster-delete-conflict eks.delete-cluster-blocked-by-nodegroup-dependency eks.nodegroup-update-serialization eks.nodegroup-full-lifecycle eks.certificate-authority-activate-before-distribution-complete-rejected eks.concurrent-certificate-authority-delete-during-activation-conflict eks.create-certificate-authority-out-of-range-validity-rejected eks.addon-schema-invalid-configuration-rejected-before-conflict eks.insights-refresh-cooldown-throttle
Issue-Shape-Id: com.amazonaws.eks#AWSWesleyFrontend
Issue-Key: eks|DescribeCluster|ResourceNotFoundException
Issue-Key: eks.nodegroup-update-serialization|run#7|AssertionError|assert status == "CREATING", f"expected CREATING right after CreateNodegroup, got {status}"
Issue-Key: eks|DescribeNodegroup|ResourceNotFoundException
Issue-Key: eks.certificate-authority-activate-before-distribution-complete-rejected|run#10|AssertionError|raise AssertionError(
Issue-Key: eks.concurrent-certificate-authority-delete-during-activation-conflict|run#23|AssertionError|assert mid_flight["signingStatus"] == "ACTIVATING", (
Issue-Key: eks.create-certificate-authority-out-of-range-validity-rejected|run#14|AssertionError|assert code == "ResourceInUseException", f"expected ResourceInUseException, got {code}"
Issue-Key: eks.addon-schema-invalid-configuration-rejected-before-conflict|_error_code#15|AssertionError|raise AssertionError("the call succeeded; real AWS rejects it, so there is no error code")
Issue-Key: eks.insights-refresh-cooldown-throttle|run#7|AssertionError|assert before["status"] == "IN_PROGRESS", f"the held refresh window closed before the second call: {before}"
Issue-Commit: b9829c8f19a1be6eea8e72f987daf2d6c7a512ec

# eks: asynchronous control-plane state is not modeled — DELETING/CREATING windows are skipped, dependency and in-flight-update gates never fire, and UpdateAddon skips schema validation (7 causes)

> _Note: this issue was identified against the code base at commit `b9829c8f19a1be6eea8e72f987daf2d6c7a512ec`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DeleteCluster, CreateNodegroup, DeleteNodegroup, CreateCertificateAuthority, ActivateCertificateAuthority, UpdateAddon, StartInsightsRefresh

## Description
Seven net-new root causes in the EKS control plane. All are grounded in checks that failed in this replay and that the report marks neither ALREADY FILED nor OWNED by an open issue. Related open issues record the same FAMILY of defect for other flows/resources and do not carry these checks: 20261130T015441Z-eks-nine-multi-step-flows-never-reach-their.md (asynchronous EKS transitions and polling clients), 20261029T175608Z-eks-3-net-new-root-causes-startinsightsrefresh-response.md (StartInsightsRefresh response wording plus async state that never settles) for Cause 7, and 20261202T123615Z-eks-add-on-lifecycle-state-is-not-modeled.md (add-on CREATING/DELETING not observable) for Causes 1-3. None of them covers the operations below.

Cause 1 of 7: DeleteCluster removes the cluster synchronously, so there is no DELETING window to read back.
  AWS: Smithy: DeleteCluster -> DeleteClusterResponse{cluster: Cluster}; Cluster.status is ClusterStatus with values CREATING, ACTIVE, DELETING, FAILED, UPDATING, PENDING; DeleteCluster declares ResourceInUseException (409) and ResourceNotFoundException (404). An accepted DeleteCluster answers 200 with the cluster payload in status DELETING, DescribeCluster keeps answering 200 with status DELETING until teardown finishes, a repeat DeleteCluster is idempotent and returns the same ARN still DELETING, and CreateCluster on the same name while it is DELETING is refused 409 ResourceInUseException "Cluster already exists with name: <name>" (fixed text "Cluster already exists with name: " plus the requested name).
  Emulator: after DeleteCluster the cluster record is gone immediately — DescribeCluster on the just-deleted name answers 404 ResourceNotFoundException "No cluster found for name: <name>" (fixed text "No cluster found for name: " plus the requested name, here the check's generated cluster name), so no caller can ever observe DELETING and the name is released at once.
  Why: every client that deletes a cluster polls DescribeCluster for DELETING and then for the not-found that ends the wait (the AWS CLI waiter, CloudFormation, Terraform, CDK). A delete that teleports to not-found makes a concurrent/repeat delete, a mid-deletion name re-use refusal and any "wait until deleted" loop behave differently from AWS, and it silently hides whatever a real teardown would have refused.
  Fix: the DeleteCluster handler and the cluster state machine it drives (the cluster status transition DELETING -> removed), not the DescribeCluster reader.
  Traces: eks.concurrent-cluster-delete-conflict (botocore ResourceNotFoundException on DescribeCluster where the check asserts status == "DELETING" after two concurrent DeleteCluster calls).

Cause 2 of 7: DeleteCluster is not gated on attached node groups.
  AWS: Smithy: DeleteCluster errors include ResourceInUseException (409). A cluster that still has a managed node group cannot be deleted: the call is refused 409 ResourceInUseException with message "Cluster has nodegroups attached" (fixed text, no variable part), nothing is deleted, and DescribeCluster still answers 200 with status ACTIVE. Only after the node group is gone is DeleteCluster accepted and the cluster reads DELETING.
  Emulator: with a node group present and listed by ListNodegroups, the cluster does not survive the DeleteCluster attempt — the check's immediately following DescribeCluster answers 404 ResourceNotFoundException "No cluster found for name: <name>" instead of 200/ACTIVE. Hypothesis: the dependency gate is absent, so the delete is performed (and, per Cause 1, performed synchronously) rather than refused.
  Why: the attached-dependency refusal is what stops a client from orphaning node groups, ENIs and ASGs; an accepted delete leaves a client believing its teardown order does not matter and makes a real-AWS run of the same script fail where the emulator passed.
  Fix: the DeleteCluster handler's pre-delete dependency check (node groups, Fargate profiles) in the cluster state, ahead of the removal step.
  Traces: eks.delete-cluster-blocked-by-nodegroup-dependency (botocore ResourceNotFoundException on DescribeCluster where the check asserts the refused delete left status ACTIVE).

Cause 3 of 7: the node group lifecycle has no transitional states — CREATING and DELETING are never observable.
  AWS: Smithy: NodegroupStatus = CREATING, ACTIVE, UPDATING, DELETING, CREATE_FAILED, DELETE_FAILED, DEGRADED; CreateNodegroup/DeleteNodegroup both return Nodegroup. A fresh CreateNodegroup answers 200 with status CREATING and DescribeNodegroup reports CREATING until the group's instances join; DeleteNodegroup answers 200 with status DELETING and DescribeNodegroup reports DELETING until the group disappears, after which DescribeNodegroup is 404 ResourceNotFoundException "The requested resource does not exist." (fixed text).
  Emulator: DescribeNodegroup immediately after CreateNodegroup reports ACTIVE instead of CREATING, and immediately after DeleteNodegroup the record is already gone — DescribeNodegroup answers 404 ResourceNotFoundException ("The requested resource does not exist.") where DELETING is required. Because the group is never CREATING, the ordering gate on top of it does not fire either: UpdateNodegroupVersion/UpdateNodegroupConfig against a CREATING group cannot be refused (Smithy: both declare ResourceInUseException 409, whose message for this class is "Nodegroup <name> is not ACTIVE"-style in-flight wording) because the group is ACTIVE on the first read.
  Why: a client that creates a node group waits for CREATING -> ACTIVE and one that deletes it waits for DELETING -> not-found; both waits are skipped here, and an update a real cluster would refuse mid-create is accepted, so request serialization a client depends on is not reproduced.
  Fix: the node group state machine behind CreateNodegroup/DeleteNodegroup (status transitions and their timing) plus the state gate in the UpdateNodegroupVersion/UpdateNodegroupConfig handlers.
  Traces: eks.nodegroup-update-serialization (AssertionError: expected CREATING right after CreateNodegroup, got ACTIVE); eks.nodegroup-full-lifecycle (botocore ResourceNotFoundException on DescribeNodegroup where the check asserts status DELETING right after DeleteNodegroup).

Cause 4 of 7: certificate-authority rotation settles instantly — distributionStatus is COMPLETE on arrival and signingStatus jumps to IN_USE, so IN_PROGRESS and ACTIVATING are never observable.
  AWS: Smithy: CertificateAuthorityDistributionStatus = IN_PROGRESS, COMPLETE, FAILED, DELETING, documented as "A successor CA can only be activated after its distribution status is COMPLETE"; CertificateAuthoritySigningStatus = NOT_USED, ACTIVATING, IN_USE, documented as "ACTIVATING means it's being promoted to the signer". So a freshly appended successor CA reads distributionStatus IN_PROGRESS while EKS distributes its trust, ActivateCertificateAuthority before that is COMPLETE is refused (the check records a ResourceInUseException/InvalidRequestException-class refusal with its exact message and the CA left NOT_USED with no activatedAt), and while an accepted activation update is in flight the CA's own signingStatus reads ACTIVATING, only becoming IN_USE when the update completes.
  Emulator: DescribeCertificateAuthority on a CA created one call earlier already reports distributionStatus COMPLETE, so the pre-COMPLETE activation refusal can never be exercised; and after an accepted ActivateCertificateAuthority whose update is still InProgress the CA's signingStatus already reads IN_USE instead of ACTIVATING. The intermediate members of both enums are effectively dead values.
  Why: a client rotating a cluster CA drives exactly these states — it waits for distributionStatus COMPLETE before activating and watches ACTIVATING to know a promotion is in flight (and to know a delete of that CA will be refused). With both collapsed, the emulator both hides the refusals and reports a rotation as finished before any real one would be.
  Fix: the certificate-authority state in the cluster, and the update records CreateCertificateAuthority/ActivateCertificateAuthority open — the status must follow the update's progress instead of being written terminal at accept time.
  Traces: eks.certificate-authority-activate-before-distribution-complete-rejected (AssertionError: successor CA distributed to the trust bundle faster than this check could race it — the pre-COMPLETE rejection could not be triggered); eks.concurrent-certificate-authority-delete-during-activation-conflict (AssertionError: expected ca_b's own signingStatus to read ACTIVATING while its activation update is in flight, got 'IN_USE').

Cause 5 of 7: a second CreateCertificateAuthority while the cluster already has an update in flight is refused with the wrong error code and message.
  AWS: Smithy: CreateCertificateAuthority declares ResourceInUseException (409) and does NOT declare InvalidRequestException. A CertificateAuthorityUpdate requested while the cluster already has an update in progress is refused 409 ResourceInUseException with message "Cannot CertificateAuthorityUpdate because cluster <clusterName> currently has update <updateId> in progress" — fixed text "Cannot CertificateAuthorityUpdate because cluster " / " currently has update " / " in progress", with the cluster name from the request and the update id from the in-flight update — and the CA set is left unchanged.
  Emulator: the same call is refused as InvalidRequestException (400). The error code a client switches on is wrong, and an InvalidRequestException is not even in this operation's modeled error set, so a strict SDK/consumer sees an undeclared error for the operation.
  Why: ResourceInUseException is the retryable "busy, try again" signal for EKS conflicts; clients retry it and treat InvalidRequestException as a permanent bad request. Reporting the busy state as a validation failure turns a retryable step into a hard failure.
  Fix: the in-flight-update conflict path of the CreateCertificateAuthority handler — the error it raises and the message it formats.
  Traces: eks.create-certificate-authority-out-of-range-validity-rejected (AssertionError: expected ResourceInUseException, got InvalidRequestException).

Cause 6 of 7: UpdateAddon does not validate configurationValues against the add-on's configuration schema.
  AWS: Smithy: UpdateAddon.configurationValues is a String and the operation declares InvalidParameterException (400). A configuration document that violates the add-on's JSON schema is refused 400 InvalidParameterException with message "ConfigurationValue provided in request is not supported: Json schema validation failed with error: [<schema error>]" — fixed text "ConfigurationValue provided in request is not supported: Json schema validation failed with error: [" ... "]", with the bracketed part the schema error for the offending path (e.g. "$.<member>: string found, boolean expected" for a wrong JSON type, "$.<member>: is not defined in the schema and the schema does not allow additional properties" for a key the closed schema does not declare). This validation runs BEFORE any state conflict is considered, and no update is created.
  Emulator: CreateAddon's rejection of the same documents behaves, but UpdateAddon accepts a schema-invalid configurationValues outright — the call succeeds and an update is recorded, where AWS has no success path at all for that input.
  Why: a client that edits an add-on's configuration relies on this refusal to catch a typo'd or mistyped key before it reaches the cluster; accepting it stores a configuration the real add-on would never run with, and the client discovers the breakage only in the cluster.
  Fix: the UpdateAddon handler's request validation — the configurationValues schema check CreateAddon already performs, applied on the update path (and ordered before the in-use/conflict checks).
  Traces: eks.addon-schema-invalid-configuration-rejected-before-conflict (AssertionError: the call succeeded; real AWS rejects it, so there is no error code — raised on eks.update_addon with a schema-invalid configurationValues).

Cause 7 of 7: StartInsightsRefresh completes synchronously, so there is no IN_PROGRESS window and the concurrent-refresh refusal never fires.
  AWS: Smithy: StartInsightsRefresh -> {message, status: InsightsRefreshStatus} with values IN_PROGRESS, FAILED, COMPLETED; the operation declares InvalidRequestException (400). A started refresh reports IN_PROGRESS and stays IN_PROGRESS while it runs; a StartInsightsRefresh issued during that window is refused 400 InvalidRequestException ("Another refresh operation is already in progress for the cluster." — the same class EKS uses for its own scheduled refresh) and does NOT restart the running refresh; once it is COMPLETED a new one starts with a fresh startedAt.
  Emulator: the refresh is already COMPLETED by the time the very next read lands — status COMPLETED with message "The cluster insights refresh completed." and startedAt/endedAt a fraction of a second apart — so the IN_PROGRESS window the refusal depends on does not exist and a second start is simply accepted.
  Why: a client polls this status to know when fresh insights are available and relies on the in-progress refusal to avoid stacking refreshes; an instantly-COMPLETED refresh reports readiness that has not happened and removes a documented refusal from the API surface.
  Fix: the StartInsightsRefresh handler and the per-cluster refresh state it owns (an in-progress window with the concurrent-start refusal on top), the same component 20261029T175608Z-eks-3-net-new-root-causes-startinsightsrefresh-response.md names for its wording causes.
  Traces: eks.insights-refresh-cooldown-throttle (AssertionError: the held refresh window closed before the second call: {... 'status': 'COMPLETED', 'message': 'The cluster insights refresh completed.' ...}).

## Evidence
Behavioral suite simparity-behavioral-aws-v1 replayed against the emulator built from this checkout: 316/365 passed; the eight checks below failed under the `### eks` heading and are marked neither ALREADY FILED nor OWNED.

Cause 1 — eks.concurrent-cluster-delete-conflict [error]:
  botocore.errorfactory.ResourceNotFoundException: An error occurred (ResourceNotFoundException) when calling the DescribeCluster operation: No cluster found for name: <cluster>.
  Expected: 200 with cluster.status == "DELETING" (and a repeat DeleteCluster returning the same ARN still DELETING, plus CreateCluster on the name refused 409 ResourceInUseException "Cluster already exists with name: <cluster>"). The generated cluster name in the message is that run's value, not part of the requirement.

Cause 2 — eks.delete-cluster-blocked-by-nodegroup-dependency [error]:
  botocore.errorfactory.ResourceNotFoundException: An error occurred (ResourceNotFoundException) when calling the DescribeCluster operation: No cluster found for name: <cluster>.
  Expected: DeleteCluster refused 409 ResourceInUseException "Cluster has nodegroups attached" with DescribeCluster still 200/ACTIVE afterwards.

Cause 3 — eks.nodegroup-update-serialization [mismatch]:
  AssertionError: expected CREATING right after CreateNodegroup, got ACTIVE
  eks.nodegroup-full-lifecycle [error]:
  botocore.errorfactory.ResourceNotFoundException: An error occurred (ResourceNotFoundException) when calling the DescribeNodegroup operation: The requested resource does not exist.
  Expected: DescribeNodegroup 200 with status DELETING right after DeleteNodegroup (the 404 with that exact message is correct only AFTER the group is gone).

Cause 4 — eks.certificate-authority-activate-before-distribution-complete-rejected [mismatch]:
  AssertionError: successor CA distributed to the trust bundle faster than this check could race it -- ActivateCertificateAuthority's pre-COMPLETE rejection could not be triggered deterministically this run (DescribeCertificateAuthority reported distributionStatus COMPLETE on the call right after CreateCertificateAuthority).
  eks.concurrent-certificate-authority-delete-during-activation-conflict [mismatch]:
  AssertionError: expected ca_b's own signingStatus to read ACTIVATING while its activation update is in flight, got 'IN_USE'

Cause 5 — eks.create-certificate-authority-out-of-range-validity-rejected [mismatch]:
  AssertionError: expected ResourceInUseException, got InvalidRequestException (second CreateCertificateAuthority while the first successor's cluster update is still InProgress; required message "Cannot CertificateAuthorityUpdate because cluster <clusterName> currently has update <updateId> in progress").

Cause 6 — eks.addon-schema-invalid-configuration-rejected-before-conflict [mismatch]:
  AssertionError: the call succeeded; real AWS rejects it, so there is no error code — raised at the UpdateAddon call with configurationValues '{"useFIPS": "true"}' / '{"useFips": true}' on add-on aws-efs-csi-driver. Expected 400 InvalidParameterException "ConfigurationValue provided in request is not supported: Json schema validation failed with error: [$.useFIPS: string found, boolean expected]" (and the additional-properties wording for the undeclared key). The add-on name and member names are request values; the sentence around them is fixed text.

Cause 7 — eks.insights-refresh-cooldown-throttle [mismatch]:
  AssertionError: the held refresh window closed before the second call: {'message': 'The cluster insights refresh completed.', 'status': 'COMPLETED', 'startedAt': ...:45:31.615, 'endedAt': ...:45:32.115}
  Expected: status IN_PROGRESS on that read, and the second StartInsightsRefresh refused 400 InvalidRequestException without restarting the running refresh. The timestamps are per-run values; the requirement is that the window is observable.

## Steps to Reproduce
1. Build and boot the emulator from this checkout.
2. Cause 1: CreateCluster (valid cluster role, two AZ-distinct subnets), wait ACTIVE, then DeleteCluster twice concurrently and immediately DescribeCluster the name — observe 404 "No cluster found for name: <name>" instead of 200 with status DELETING; also try CreateCluster on the same name mid-deletion (must be 409 ResourceInUseException "Cluster already exists with name: <name>").
3. Cause 2: on an ACTIVE cluster, CreateNodegroup, confirm ListNodegroups shows it, then DeleteCluster — observe it is not refused 409 ResourceInUseException "Cluster has nodegroups attached", and DescribeCluster no longer answers 200/ACTIVE.
4. Cause 3: CreateNodegroup and DescribeNodegroup immediately (expect CREATING, observe ACTIVE); then UpdateNodegroupConfig/UpdateNodegroupVersion while it should still be CREATING (expect a 409/400 conflict, observe acceptance); then DeleteNodegroup and DescribeNodegroup immediately (expect 200 DELETING, observe 404 "The requested resource does not exist.").
5. Cause 4: CreateCertificateAuthority on an ACTIVE cluster, then DescribeCertificateAuthority at once (expect distributionStatus IN_PROGRESS, observe COMPLETE); wait for distribution, ActivateCertificateAuthority, and while its update is InProgress read the CA back (expect signingStatus ACTIVATING, observe IN_USE).
6. Cause 5: CreateCertificateAuthority twice in a row without waiting for the first update — the second must be 409 ResourceInUseException "Cannot CertificateAuthorityUpdate because cluster <name> currently has update <id> in progress"; observe InvalidRequestException.
7. Cause 6: CreateAddon aws-efs-csi-driver with a valid configurationValues, then UpdateAddon with '{"useFIPS": "true"}' and with '{"useFips": true}' — both must be 400 InvalidParameterException with the Json-schema-validation message; observe success.
8. Cause 7: StartInsightsRefresh on an ACTIVE cluster, read the refresh back immediately (expect IN_PROGRESS) and issue a second StartInsightsRefresh in that window (expect 400 InvalidRequestException and the running refresh untouched).
9. Re-replay the check ids in trace_ids to confirm.
