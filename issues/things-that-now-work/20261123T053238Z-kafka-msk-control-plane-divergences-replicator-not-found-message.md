Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: kafka.delete-nonexistent-resources-should-fail kafka.replicator-read-paths-report-clean-miss kafka.update-replication-info-nonexistent-replicator-rejected kafka.create-vpc-connection-malformed-cluster-arn-rejected kafka.vpc-connection-malformed-target-cluster-rejected kafka.scram-associate-invalid-arn-rejected
Issue-Shape-Id: com.amazonaws.kafka#Kafka
Issue-Key: kafka.delete-nonexistent-resources-should-fail|run#9|AssertionError|assert observed[label] == expected, f"{label}: expected {expected!r}, got {observed[label]!r}"
Issue-Key: kafka.replicator-read-paths-report-clean-miss|run#8|AssertionError|assert describe_err == expected, f"describe: expected {expected!r}, got {describe_err!r}"
Issue-Key: kafka.update-replication-info-nonexistent-replicator-rejected|run#13|AssertionError|assert code_describe == expected_describe, f"expected {expected_describe!r}, got {code_describe!r}"
Issue-Key: kafka.create-vpc-connection-malformed-cluster-arn-rejected|run#10|AssertionError|assert code in ("AccessDeniedException", "BadRequestException"), repr(code)
Issue-Key: kafka.vpc-connection-malformed-target-cluster-rejected|run#9|AssertionError|assert code == expected, f"expected {expected!r}, got {code!r}"
Issue-Key: kafka.scram-associate-invalid-arn-rejected|run#5|AssertionError|assert malformed == ("BadRequestException", "The provided secret ARN is invalid."), (
Issue-Commit: 089d95727e98bbbdc8a21b7993743873cfe21178

# MSK control-plane divergences: replicator not-found message, CreateVpcConnection refusal class/resource, and SCRAM secret-ARN validation order (4 causes, closed)

> _This report carried SEVEN causes when it was filed. Four of them are closed and are what remains here; the other three are re-filed open, so they are not recorded as working: the server-property refusal's version list (cause 2 as filed), the Express-cluster channel round trip and the cross-cluster replicator flow (causes 6 and 7 as filed) now live in `issues/things-that-do-not-work/20261123T053238Z-kafka-msk-server-property-version-list-order-and-two-lifecycles-that-outlast-a-client-sized-poll.md`. Every replay key listed above passes._

> _Note: this issue was identified against the code base at commit `089d95727e98bbbdc8a21b7993743873cfe21178`._

## Operation
CreateVpcConnection

## Description

=== Cause 1 of 4 (cause 1 as filed): the replicator not-found refusal drops MSK's "Invalid parameter replicatorArn: " prefix. (Failing checks: kafka.delete-nonexistent-resources-should-fail, kafka.replicator-read-paths-report-clean-miss, kafka.update-replication-info-nonexistent-replicator-rejected.)
AWS: Smithy com.amazonaws.kafka#Kafka binds NotFoundException (httpError 404) to DeleteReplicator (DELETE /replication/v1/replicators/{ReplicatorArn}), DescribeReplicator (GET /replication/v1/replicators/{ReplicatorArn}) and UpdateReplicationInfo (PUT /replication/v1/replicators/{ReplicatorArn}/replication-info); in all three ReplicatorArn is the @required @httpLabel. Recorded behavior: for a replicator ARN that was never issued, MSK answers 404 NotFoundException with Message "Invalid parameter replicatorArn: The requested resource doesn’t exist." The whole string is FIXED text except the parameter name "replicatorArn", the modeled wire (lower-camel) name of the offending input member; the apostrophe in "doesn’t" is U+2019. The replicator family is deliberately different from the other MSK resources: DeleteCluster, DeleteTopic, DeleteChannel and DeleteVpcConnection answer the unprefixed sentence.
Resolution: the replicator surface words that refusal from one place — `crate::state::replicator_resolves_to_nothing`, built on the `Invalid parameter <wire member>: ` framing in `crate::state::parameter_fault_sentence` — and DeleteReplicator, DescribeReplicator and UpdateReplicationInfo all resolve their ARN through it.

=== Cause 2 of 4 (cause 3 as filed): CreateVpcConnection answered NotFoundException — an error it does not model — for a target cluster it could not resolve. (Failing check: kafka.create-vpc-connection-malformed-cluster-arn-rejected.)
AWS: Smithy models CreateVpcConnection as POST /v1/vpc-connection with TargetClusterArn @required (jsonName targetClusterArn), and its bound error set is BadRequestException 400, ForbiddenException 403, UnauthorizedException 401, TooManyRequestsException 429, InternalServerErrorException 500, ServiceUnavailableException 503 — NotFoundException is NOT bound to this operation. Recorded behavior: a TargetClusterArn with this account's correct kafka cluster ARN prefix but a structurally invalid trailing id segment is refused either by authorization (AccessDeniedException over resource "*") or by Kafka input validation (BadRequestException); never as not-found.
Resolution: `kafka:CreateVpcConnection` is an action only the TARGET cluster's own resource-based policy can grant, and that document lives ON the cluster, so a target this endpoint resolves no cluster for carries nothing that could grant the action: the handler answers the authorization decision (`crate::state::authorization::no_grant_for_unaddressed_target`) for every unresolvable target, and the operation's error union no longer widens NotFoundException in.

=== Cause 3 of 4 (cause 4 as filed): CreateVpcConnection's authorization denial named the submitted TargetClusterArn where MSK names "*". (Failing check: kafka.vpc-connection-malformed-target-cluster-rejected.)
AWS: recorded behavior only (the model binds no AccessDeniedException shape; the denial is the IAM-layer refusal). For a TargetClusterArn that is not an ARN at all, MSK answers AccessDeniedException whose Message is "User: <caller ARN> is not authorized to perform: kafka:CreateVpcConnection on resource: *". The only variable is the caller's principal ARN; the submitted value is never echoed, because an unparseable value stands for no resource.
Resolution: the target is named in the request BODY rather than addressed by the request, so every denial over it is taken against the wildcard (`UngrantedResource::Unaddressed`), including the unresolvable-target denial of cause 3.

=== Cause 4 of 4 (cause 5 as filed): BatchAssociateScramSecret answered the cluster's 404 for a SecretArnList entry that is not an ARN at all. (Failing check: kafka.scram-associate-invalid-arn-rejected.)
AWS: Smithy models BatchAssociateScramSecret as POST /v1/clusters/{ClusterArn}/scram-secrets with ClusterArn @required @httpLabel and SecretArnList @required (jsonName secretArnList), binding both BadRequestException (400) and NotFoundException (404). Recorded behavior: an entry that is not an ARN ("not-a-secrets-manager-arn") is refused BadRequestException "The provided secret ARN is invalid." — fixed text — even when the path cluster also does not exist, while a WELL-FORMED Secrets Manager ARN against a nonexistent cluster keeps NotFoundException "The requested resource doesn’t exist."
Resolution: a request member is judged from the REQUEST alone when nothing could ever be resolved for it, and against RESOURCES only after the resource the call acts on has been resolved. The entry-is-an-ARN gate therefore runs ahead of cluster resolution and the entry-is-a-secret gate after it, which reconciles this recording with the one in 20261116T025242Z (an ARN-shaped entry still defers to the absent cluster's 404).

## Evidence
All six replay keys above pass. The suites that assert the rules behind them, rather than the recorded instances:
`tests/all/resource_resolution_refusals.rs` (the replicator family's wording, over every resource family),
`tests/all/vpc_connection_target_reaches_no_grant.rs` (every way a target resolves to nothing, and that no target is ever answered 404),
`tests/all/vpc_connection_admission.rs` (the denial's own sentence and resource token),
`tests/all/scram_secret_reference_order.rs` and `tests/all/cluster_resolved_before_body_members.rs` (which gate wins, over both kinds of unusable entry crossed with three ways a cluster resolves to nothing).

Model evidence (services/service-com-amazonaws-kafka-kafka/smithy-model/com-amazonaws-kafka-kafka.json): DeleteReplicator DELETE /replication/v1/replicators/{ReplicatorArn}, DescribeReplicator GET same URI, UpdateReplicationInfo PUT .../replication-info — all three bind NotFoundException (404) and take ReplicatorArn as @required @httpLabel. CreateVpcConnection POST /v1/vpc-connection, TargetClusterArn @required (jsonName targetClusterArn), errors = BadRequestException 400 / ForbiddenException 403 / UnauthorizedException 401 / TooManyRequestsException 429 / InternalServerErrorException 500 / ServiceUnavailableException 503 — no NotFoundException. BatchAssociateScramSecret POST /v1/clusters/{ClusterArn}/scram-secrets, ClusterArn @required @httpLabel + SecretArnList @required (jsonName secretArnList), binds BadRequestException 400 and NotFoundException 404.
