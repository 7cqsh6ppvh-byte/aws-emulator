Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ecs.deployment-read-ops-on-missing-cluster-not-found
Issue-Shape-Id: com.amazonaws.ecs#AmazonEC2ContainerServiceV20141113
Issue-Key: ecs|DescribeDaemonDeployments|InvalidParameterException
Issue-Commit: 8317bdaec7a0b6f0816fc20f70ba62825d1c2f4d

# ECS DescribeDaemonDeployments/DescribeDaemonRevisions refuse an ARN under an unknown cluster with InvalidParameterException instead of reporting it on failures[]

> _Note: this issue was identified against the code base at commit `8317bdaec7a0b6f0816fc20f70ba62825d1c2f4d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeDaemonDeployments

## Description
Cause 1 of 1: DescribeDaemonDeployments (and its sibling DescribeDaemonRevisions) turn a per-entry "not found" into a whole-request refusal when the ARN's cluster segment names a cluster this endpoint holds no record of. Failing check: ecs.deployment-read-ops-on-missing-cluster-not-found.

AWS: DescribeDaemonDeployments is a batch read whose output carries BOTH channels — Smithy (ECS 2014-11-13) DescribeDaemonDeployments: input daemonDeploymentArns (StringList, required, "You can specify up to 20 ARNs"), output daemonDeployments (DaemonDeploymentList) + failures (Failures); same shape for DescribeDaemonRevisions (daemonRevisionArns -> daemonRevisions + failures). Recorded behavior: for a well-formed daemon-deployment ARN whose cluster segment is a cluster that does not exist, AWS answers HTTP 200 with daemonDeployments: [] and a non-empty failures list — the per-entry failure report naming the ARN exactly as the caller sent it (ECS's failures convention: arn = the request's identifier, reason = MISSING; the recording asserts only that failures is non-empty, so the reason string is recorded behavior only). The same request against ListDaemonDeployments with the same unknown-cluster daemonArn answers 200 with an empty daemonDeployments list, and the check observed that. This is deliberately NOT the service-deployment rule: in the same recording DescribeServiceDeployments / ListServiceDeployments / DescribeServiceRevisions on an unknown cluster are refused HTTP 400 ClusterNotFoundException with message "Cluster not found." (fixed text, no variable part), and the emulator gets those right. The daemon reads report per entry instead.

Emulator: HTTP 400, error code InvalidParameterException, message "Request parameter(s) are invalid." The handler refuses the whole call before reporting anything, in its missing-cluster pre-check: services/service-com-amazonaws-ecs-amazonec2containerservicev20141113/src/ops/describe_daemon_deployments.rs lines 215-230 (guard.names_a_missing_cluster(...) -> InvalidParameterException with crate::state::DAEMON_DEPLOYMENT_ARNS_INVALID_MESSAGE), and identically in .../src/ops/describe_daemon_revisions.rs lines 209-224 (DAEMON_REVISION_ARN_INVALID_MESSAGE). The module docs state this refusal as intended ("one whose CLUSTER this account holds no record of ... is refused as the unusable parameter the member was given"), so the divergence is in the handler's model of the operation, not a stray branch. Note that the message's fixed text is also the generic parameter sentence; AWS's documented InvalidParameterException wording for this service is "The specified parameter isn't valid. Review the available parameters for the API request." — but on this input AWS does not take the error channel at all, so the correct fix is to drop the refusal, not to reword it.

Why: a client that batches daemon-deployment or daemon-revision ARNs (the normal use of a 20-entry batch read — e.g. re-describing rollouts across clusters, or after a cluster was deleted) loses every resolvable entry in the batch: one stale ARN turns a 200 carrying the other rollouts plus one MISSING failure into a 400 with no body. Code that walks resp["failures"] to classify stale identifiers never sees them, and code that branches on ClusterNotFoundException does not match InvalidParameterException either, so the call is simply unrecoverable. The behavioral check cannot get past this call at all, so the daemon-read not-found semantics are entirely unverified behind it.

Fix: the two read handlers' missing-cluster pre-check — describe_daemon_deployments.rs and describe_daemon_revisions.rs. Remove the whole-request InvalidParameterException for an entry whose cluster is unknown and let it fall through to the existing per-entry loop, which already emits crate::state::missing_failure(reference) for an unresolvable entry; keep the shape/count refusal (DaemonArnListRead::refusal) for entries that are not daemon ARNs at all and for batches over the 20-ARN cap, since those are not exercised by this check. Not covered by the open issue 20261029T220901Z-ecs-express-gateway-and-daemon-operations-skip-validation.md, which carries CreateDaemon / ListDaemons / DescribeDaemonTaskDefinition causes and neither of these two operations.

Traces: ecs.deployment-read-ops-on-missing-cluster-not-found (the check's own daemon section wraps the call, so the failure surfaces as AssertionError: "daemon deployment/revision ops not exercisable here: An error occurred (InvalidParameterException) when calling the DescribeDaemonDeployments operation: Request parameter(s) are invalid.").

## Evidence
Behavioral suite simparity-behavioral-aws-v1, check ecs.deployment-read-ops-on-missing-cluster-not-found (verdict: mismatch):

  File "run.py", line 461, in <lambda>
  File "check_ecs_deployment_read_ops_on_missing_cluster_not_found.py", line 298, in run
  AssertionError: daemon deployment/revision ops not exercisable here: An error occurred
  (InvalidParameterException) when calling the DescribeDaemonDeployments operation:
  Request parameter(s) are invalid.

Expected (the check's oracle, quoting its own docstring): "On a nonexistent cluster, service deployment/revision reads return ClusterNotFoundException, ListDaemonDeployments returns empty, and DescribeDaemonDeployments/DescribeDaemonRevisions report the bogus ARN in `failures[]` rather than raising." The assertions are:
  resp = ecs.describe_daemon_deployments(daemonDeploymentArns=[bogus_daemon_deployment_arn])
  assert resp["daemonDeployments"] == []
  assert resp.get("failures")
and the same pair for describe_daemon_revisions(daemonRevisionArns=[bogus_daemon_revision_arn]).

Actual: HTTP 400 / InvalidParameterException / "Request parameter(s) are invalid." The immediately preceding ecs.list_daemon_deployments(daemonArn=<same unknown-cluster ARN>) did NOT raise (it answered an empty list), so the refusal is specifically the describe-side missing-cluster branch, not ARN-shape validation.

In the same check and against the same emulator, the service-side equivalents pass: DescribeServiceDeployments, ListServiceDeployments and DescribeServiceRevisions on the unknown cluster all answer 400 ClusterNotFoundException with message "Cluster not found."

Code: services/service-com-amazonaws-ecs-amazonec2containerservicev20141113/src/ops/describe_daemon_deployments.rs:215-230 and .../describe_daemon_revisions.rs:209-224 return InvalidParameterException when names_a_missing_cluster() is true, short-circuiting the per-entry failures loop at describe_daemon_deployments.rs:238-250 / describe_daemon_revisions.rs:230-241 that already builds the correct MISSING report via crate::state::missing_failure().

Smithy (services/service-com-amazonaws-ecs-amazonec2containerservicev20141113/smithy-model/...json): DescribeDaemonDeployments -> output {daemonDeployments: DaemonDeploymentList, failures: Failures}; DescribeDaemonRevisions -> output {daemonRevisions, failures}; both model InvalidParameterException (400) and ClusterNotFoundException (400) as errors, and both are readonly batch reads with a `failures` channel, which is the channel AWS uses for an entry it cannot resolve.

## Steps to Reproduce
1. CreateCluster with a fresh name, register a daemon task definition (RegisterDaemonTaskDefinition) and a Managed Instances capacity provider, then CreateDaemon on that cluster.
2. Poll ListDaemonDeployments(daemonArn=<daemon arn>) until it returns a deployment, and take its daemonDeploymentArn; DescribeDaemonDeployments on it to take targetDaemonRevision.arn.
3. Build a bogus ARN by replacing the cluster segment of the daemon-deployment ARN with a cluster name that was never created (e.g. .../daemon-deployment/<no-such-cluster>/<daemon>/<id>).
4. Call ListDaemonDeployments with the matching bogus daemon ARN -> emulator answers 200 with an empty list (correct).
5. Call DescribeDaemonDeployments(daemonDeploymentArns=[<bogus arn>]) -> emulator answers HTTP 400 InvalidParameterException "Request parameter(s) are invalid."; AWS answers HTTP 200 with daemonDeployments: [] and one failures entry naming that ARN.
6. Repeat with DescribeDaemonRevisions(daemonRevisionArns=[<bogus revision arn>]) -> same wrong refusal from the same branch.
7. Replay check ecs.deployment-read-ops-on-missing-cluster-not-found to confirm.
