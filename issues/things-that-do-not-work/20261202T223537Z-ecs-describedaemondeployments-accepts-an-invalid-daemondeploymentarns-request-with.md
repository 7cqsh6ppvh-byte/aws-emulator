Issue-Source: trace-sweep-divergence
Issue-Trace: ecs-daemon-and-express-gateway-error-paths
Issue-Step: task#5
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: ecs-daemon-and-express-gateway-error-paths
Issue-Shape-Id: com.amazonaws.ecs#AmazonEC2ContainerServiceV20141113
Issue-Key: ecs|DescribeDaemonDeployments|4xx->2xx|$.__type
Issue-Key: ecs|DescribeDaemonDeployments|4xx->2xx|$.message
Issue-Key: ecs|DescribeDaemonDeployments|4xx->2xx|status
Issue-Commit: 81f05e1f00c6c6bea574cb617b3c21328dfcb14c

# ecs DescribeDaemonDeployments accepts an invalid daemonDeploymentArns request with HTTP 200 instead of 400 InvalidParameterException

> _Note: this issue was identified against the code base at commit `81f05e1f00c6c6bea574cb617b3c21328dfcb14c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeDaemonDeployments

## Description
One net-new root cause on the ECS daemon-deployment read path: the request-parameter validation of DescribeDaemonDeployments never runs, so a request AWS refuses is served as a success.

Cause 1 of 1: DescribeDaemonDeployments (fixture ecs-daemon-and-express-gateway-error-paths, step task#5).
AWS: DescribeDaemonDeployments takes a @required daemonDeploymentArns list (Smithy ECS 2014-11-13: DescribeDaemonDeployments.input daemonDeploymentArns -> StringList, required; modeled errors AccessDeniedException 403, ClientException 400, ClusterNotFoundException 400, InvalidParameterException 400, UnsupportedFeatureException 400, ServerException 500). When the request's daemonDeploymentArns entries are not usable daemon-deployment identifiers, the call is refused before any lookup: HTTP 400 with error code InvalidParameterException and the generic parameter-validation message 'Request parameter(s) are invalid.' — that whole sentence is fixed text for this error class, with no variable parts interpolated from the request or from state (the recorded response carries exactly that sentence). The operation is read-only, so the refusal is purely a parameter judgement.
Emulator: HTTP 200 with a success body; no __type member and no message member are emitted at all, so neither the error code nor the refusal sentence is produced. The invalid identifiers are simply absorbed (not even reported back through the modeled `failures` list).
Why: a client that validates its daemon-deployment identifiers by calling this read, or that branches on InvalidParameterException to re-derive an ARN before retrying, never sees the refusal — it receives a 200 and concludes the identifiers were accepted, then proceeds with an empty/garbage daemon-deployment set. Every negative test of this parameter passes wrongly against the emulator and fails against AWS. Because the operation is the describe half of the daemon-deployment surface, the bad identifier is carried forward silently rather than being rejected at the boundary.
Fix: DescribeDaemonDeployments' validation stage in the ECS daemon handler — validate each daemonDeploymentArns entry and raise InvalidParameterException (HTTP 400, message 'Request parameter(s) are invalid.') before serializing a success response.
Traces: ecs-daemon-and-express-gateway-error-paths#task#5.

Relation to already-open work: the open issue 'ECS express-gateway and daemon operations skip validation and misclassify not-found errors' (20261029T220901Z-ecs-express-gateway-and-daemon-operations-skip-validation.md) covers CreateDaemon, ListDaemons and DescribeDaemonTaskDefinition on this same fixture family, and the open issue 'ecs: 7 net-new root causes in not-found / error-classification semantics' (20261029T175650Z-ecs-7-net-new-root-causes-in-not.md) touches the daemon surface — but neither carries the DescribeDaemonDeployments replay key (ecs-daemon-and-express-gateway-error-paths#task#5) and neither names this operation, so this cause is filed separately.

## Evidence
Replay of simparity-wire-aws-v1, cluster service=ecs|DescribeDaemonDeployments|status=400->200|keys=$.__type,$.message,status (fixture ecs-daemon-and-express-gateway-error-paths, step task#5, verdict mismatch, 1 affected step):
- status: expected 400, got 200
- $.__type: expected 'InvalidParameterException', got absent (None)
- $.message: expected 'Request parameter(s) are invalid.', got absent (None)

Expected (AWS, recorded): HTTP 400, body {"__type": "InvalidParameterException", "message": "Request parameter(s) are invalid."}. The message is entirely fixed text for this error class; no request value or state value is interpolated into it.
Actual (emulator): HTTP 200 with a DescribeDaemonDeploymentsResponse body; no __type, no message.
Smithy (ECS 2014-11-13, com.amazonaws.ecs#AmazonEC2ContainerServiceV20141113): DescribeDaemonDeployments input member daemonDeploymentArns is @required (target StringList); errors include InvalidParameterException with httpError 400; the operation is marked readonly.

## Steps to Reproduce
1. Clone the repo and boot the emulator, then call replay_wire_corpus().
2. Locate the ecs cluster with divergence_key 'service=ecs|DescribeDaemonDeployments|status=400->200|keys=$.__type,$.message,status' (fixture ecs-daemon-and-express-gateway-error-paths, step task#5).
3. Replay fixture ecs-daemon-and-express-gateway-error-paths up to step task#5: it issues DescribeDaemonDeployments with daemonDeploymentArns entries that are not valid daemon-deployment identifiers.
4. Observe the emulator answers HTTP 200 with a success body, where AWS answers HTTP 400 with __type 'InvalidParameterException' and message 'Request parameter(s) are invalid.'
