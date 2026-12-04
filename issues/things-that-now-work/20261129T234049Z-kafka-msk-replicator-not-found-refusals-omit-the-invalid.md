Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: kafka.replicator-read-paths-report-clean-miss kafka.delete-nonexistent-resources-should-fail kafka.replicator-delete-transition kafka.update-replication-info-nonexistent-replicator-rejected
Issue-Shape-Id: com.amazonaws.kafka#Kafka
Issue-Key: kafka.replicator-read-paths-report-clean-miss|run#8|AssertionError|assert describe_err == expected, f"describe: expected {expected!r}, got {describe_err!r}"
Issue-Key: kafka.delete-nonexistent-resources-should-fail|run#9|AssertionError|assert observed[label] == expected, f"{label}: expected {expected!r}, got {observed[label]!r}"
Issue-Key: kafka.replicator-delete-transition|run#14|AssertionError|assert redelete_message == "Invalid parameter replicatorArn: The requested resource doesn\u2019t exist.", (
Issue-Key: kafka.update-replication-info-nonexistent-replicator-rejected|run#13|AssertionError|assert code_describe == expected_describe, f"expected {expected_describe!r}, got {code_describe!r}"
Issue-Commit: fbdf065f4081ed74b3f199cb2f8c1c4fbe917f6f

# MSK replicator not-found refusals omit the "Invalid parameter replicatorArn: " prefix AWS puts on the NotFoundException message (DescribeReplicator, DeleteReplicator)

> _Note: this issue was identified against the code base at commit `fbdf065f4081ed74b3f199cb2f8c1c4fbe917f6f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeReplicator

## Description
One root cause, four failing checks.

Cause 1 of 1: every replicator read/delete path that misses returns the right error code and status but the wrong error MESSAGE — it serves the generic MSK not-found sentence instead of the replicator-qualified one AWS returns.
Failing check ids: kafka.replicator-read-paths-report-clean-miss, kafka.delete-nonexistent-resources-should-fail, kafka.replicator-delete-transition, kafka.update-replication-info-nonexistent-replicator-rejected.

AWS: DescribeReplicator and DeleteReplicator both model NotFoundException (Smithy: services/service-com-amazonaws-kafka-kafka — DescribeReplicator GET /replication/v1/replicators/{ReplicatorArn}, DeleteReplicator DELETE /replication/v1/replicators/{ReplicatorArn}; errors include NotFoundException, errorKind client, httpError 404; ReplicatorArn is a required @httpLabel). The model does not fix the message text, so the message is recorded behavior only: for a replicator ARN that was never issued, or one whose replicator has already been deleted, real MSK answers HTTP 404 with Error.Code "NotFoundException" and Error.Message
    Invalid parameter replicatorArn: The requested resource doesn’t exist.
That message is entirely fixed text for this error class — there are no request- or state-derived values in it. Two parts matter and both are exact: the leading qualifier names the offending input member, "Invalid parameter " + the wire member name of the ARN parameter (replicatorArn, the lowerCamel wire name of ReplicatorArn) + ": "; and the sentence that follows, "The requested resource doesn’t exist.", carries a typographic apostrophe U+2019 in "doesn’t", not an ASCII "'". MSK uses the bare sentence (no qualifier) for its other resource kinds — DeleteCluster, DeleteTopic, DeleteChannel, DeleteVpcConnection and DeleteClusterPolicy on a never-issued ARN all return just "The requested resource doesn’t exist." — so the replicator surface is specifically the one that prefixes the parameter name, and the checks assert both forms side by side.

Emulator: the replicator paths return NotFoundException with the UNQUALIFIED message "The requested resource doesn’t exist." — the "Invalid parameter replicatorArn: " prefix is missing. Observed in replay:
  - DescribeReplicator on a never-issued replicator ARN: expected ('NotFoundException', 'Invalid parameter replicatorArn: The requested resource doesn’t exist.'), got ('NotFoundException', 'The requested resource doesn’t exist.') — kafka.replicator-read-paths-report-clean-miss and kafka.update-replication-info-nonexistent-replicator-rejected.
  - DeleteReplicator on a never-issued replicator ARN: same expected/got pair — kafka.delete-nonexistent-resources-should-fail ("DeleteReplicator: expected ('NotFoundException', 'Invalid parameter replicatorArn: ...'), got ('NotFoundException', 'The requested resource doesn’t exist.')").
  - DeleteReplicator repeated on an already-deleted replicator: message 'The requested resource doesn’t exist.' where 'Invalid parameter replicatorArn: The requested resource doesn’t exist.' is required — kafka.replicator-delete-transition.
The code (NotFoundException) and the status are correct in all four; only the message diverges, which is why these cluster as one defect rather than a missing-operation gap. Note the emulator is using the same not-found message for every MSK resource kind, which is correct for cluster/topic/channel/VPC-connection but wrong for the replicator.

Why: the error message is part of the contract. Clients and operators that match MSK's refusal text — replicator reconcilers that distinguish "this replicator ARN is unknown/malformed" from a generic missing-resource answer, CDK/Terraform-style providers and support tooling that parse the qualifier to report WHICH parameter was bad, and test suites pinned to MSK's exact wording — see a different sentence than AWS sends. They cannot tell from the emulator's answer that replicatorArn was the offending member, so error-path branches and assertions that pass against AWS fail (or silently take the wrong branch) against the emulator, even though the resource really was absent.

Fix: the replicator handlers' not-found error construction in the kafka service crate — the shared replicator-lookup helper behind DescribeReplicator and DeleteReplicator (and whatever UpdateReplicationInfo/DeleteReplicator reuse for "replicator already gone"). It must build the NotFoundException message with the parameter qualifier for replicator ARNs ("Invalid parameter replicatorArn: " + the generic sentence) while leaving the other MSK resource kinds on the unqualified sentence, and must emit the U+2019 apostrophe. Fix it in the one place the replicator miss is raised so the never-issued and the already-deleted paths agree.

Traces: kafka.replicator-read-paths-report-clean-miss (DescribeReplicator then DeleteReplicator on a bogus replicator ARN, after a ListReplicators positive control); kafka.delete-nonexistent-resources-should-fail (the DeleteReplicator case of the per-resource Delete* sweep, which also pins the unqualified form for the other resources); kafka.replicator-delete-transition (the re-delete after the replicator is gone); kafka.update-replication-info-nonexistent-replicator-rejected (the DescribeReplicator effect-absent probe following UpdateReplicationInfo).

## Evidence
Expected (real MSK, 404 NotFoundException):
  Error.Code    = "NotFoundException"
  Error.Message = "Invalid parameter replicatorArn: The requested resource doesn’t exist."   (U+2019 apostrophe; all fixed text)

Actual (emulator, same calls):
  Error.Code    = "NotFoundException"
  Error.Message = "The requested resource doesn’t exist."   (missing the "Invalid parameter replicatorArn: " qualifier)

Replay assertions:
- kafka.replicator-read-paths-report-clean-miss: AssertionError: describe: expected ('NotFoundException', 'Invalid parameter replicatorArn: The requested resource doesn’t exist.'), got ('NotFoundException', 'The requested resource doesn’t exist.')
- kafka.update-replication-info-nonexistent-replicator-rejected: AssertionError: expected ('NotFoundException', 'Invalid parameter replicatorArn: The requested resource doesn’t exist.'), got ('NotFoundException', 'The requested resource doesn’t exist.')
- kafka.delete-nonexistent-resources-should-fail: AssertionError: DeleteReplicator: expected ('NotFoundException', 'Invalid parameter replicatorArn: The requested resource doesn’t exist.'), got ('NotFoundException', 'The requested resource doesn’t exist.')
- kafka.replicator-delete-transition: AssertionError: delete on an already-deleted replicator: message 'The requested resource doesn’t exist.'

Contrast asserted by the same sweep (and already correct in the emulator): DeleteCluster, DeleteTopic, DeleteChannel, DeleteVpcConnection, DeleteClusterPolicy on a never-issued ARN -> ('NotFoundException', 'The requested resource doesn’t exist.') with NO qualifier; DeleteConfiguration -> ('BadRequestException', 'Configuration ARN does not exist.').

Smithy consulted: DescribeReplicator / DeleteReplicator — NotFoundException (client, httpError 404); ReplicatorArn required @httpLabel; message text not modelled, so taken from the recorded refusal.

## Steps to Reproduce
1. Boot the emulator and point an AWS SDK client at the kafka (MSK) endpoint.
2. Confirm the replicator surface is live: kafka.list_replicators() returns a "Replicators" key (positive control, so the result below is not just a blanket error).
3. Build a replicator ARN that was never issued, for the emulator's region/account:
   arn:aws:kafka:<region>:<account>:replicator/<unused-name>/<uuid>
4. Call DescribeReplicator(ReplicatorArn=<that ARN>). Read Error.Code and Error.Message off the ClientError.
   Expected: 404, "NotFoundException", "Invalid parameter replicatorArn: The requested resource doesn’t exist."
   Actual:   404, "NotFoundException", "The requested resource doesn’t exist."
5. Call DeleteReplicator(ReplicatorArn=<same ARN>) — same expected/actual message divergence.
6. For the already-deleted variant: create a replicator, delete it, wait until it is gone, then call DeleteReplicator on its ARN again — the refusal again carries the unqualified message instead of the replicatorArn-qualified one.
7. Control (should stay as-is): DeleteCluster/DeleteTopic/DeleteChannel/DeleteVpcConnection on a never-issued ARN must keep returning the UNQUALIFIED "The requested resource doesn’t exist."; only the replicator paths take the prefix.
8. Re-replay kafka.replicator-read-paths-report-clean-miss, kafka.delete-nonexistent-resources-should-fail, kafka.replicator-delete-transition and kafka.update-replication-info-nonexistent-replicator-rejected to confirm the fix.
