Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: sagemaker.add-association-missing-source-not-found sagemaker.add-association-nonexistent-entities-not-found sagemaker.add-association-nonexistent-resource-not-found sagemaker.add-association-source-not-found
Issue-Shape-Id: com.amazonaws.sagemaker#SageMaker
Issue-Key: sagemaker.add-association-missing-source-not-found|run#10|AssertionError|assert err["Message"] == expected_message, (
Issue-Key: sagemaker.add-association-nonexistent-entities-not-found|run#11|AssertionError|assert err["Message"] == expected_message, (
Issue-Key: sagemaker.add-association-nonexistent-resource-not-found|run#17|AssertionError|assert err["Message"] == expected_message, (
Issue-Key: sagemaker.add-association-source-not-found|run#17|AssertionError|assert err["Message"] == expected_message, (
Issue-Commit: 0dda0d7dbaa21b121c55e53e4848ba357a077c75

# sagemaker: AddAssociation's ResourceNotFound message names the entity kind ("Artifact '<arn>' does not exist.") instead of AWS's generic "Resource '<arn>' does not exist."

> _Note: this issue was identified against the code base at commit `0dda0d7dbaa21b121c55e53e4848ba357a077c75`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AddAssociation

## Description
Cause 1 of 1: AddAssociation refuses an unresolvable SourceArn/DestinationArn with the correct error shape and status, but words the message with the lineage entity's kind as the noun instead of the generic noun AWS uses for this operation.

AWS: Smithy model com.amazonaws.sagemaker#AddAssociation declares inputs SourceArn and DestinationArn (both @required, target AssociationEntityArn, @length 0..256, @pattern ^arn:aws[a-z\-]*:sagemaker:[a-z0-9\-]*:[0-9]{12}:(experiment|experiment-trial-component|artifact|action|context)/), and errors ResourceLimitExceeded and ResourceNotFound (com.amazonaws.sagemaker#ResourceNotFound, errorKind client, HTTP 400, member Message -> FailureReason @length 0..1024, doc "Resource being access is not found."). The model does not state the message text, so this is recorded behavior: for an end of the edge that names no existing lineage entity, AddAssociation answers HTTP 400, error code ResourceNotFound, with the message template `Resource '<arn>' does not exist.` — fixed text `Resource '`, `' does not exist.`, and the one variable part being the offending ARN taken verbatim from the request (SourceArn or DestinationArn, whichever could not be resolved). The noun is the generic `Resource` regardless of which lineage entity kind (experiment / experiment-trial-component / artifact / action / context) the submitted ARN names. Note this differs from the per-entity reads (e.g. DescribeArtifact), where AWS does use the kind as the noun — the kind-named sentence is right there and wrong here.

Emulator: it substitutes the entity kind parsed out of the submitted ARN for the noun, so the same refusal comes back as `Artifact 'arn:aws:sagemaker:<region>:<account>:artifact/<id>' does not exist.` for an artifact ARN and `Action 'arn:aws:sagemaker:<region>:<account>:action/<name>' does not exist.` for an action ARN. The error code (ResourceNotFound) and the status are correct; only the message's fixed text diverges — the first word is the entity kind instead of `Resource`. The divergence shows on both ends of the edge: it appears for an unresolvable SourceArn (add-association-source-not-found, add-association-missing-source-not-found, add-association-nonexistent-resource-not-found) and for an unresolvable DestinationArn (add-association-nonexistent-entities-not-found), so it is one shared message builder, not a per-member slip.

Why: a client that matches, logs or branches on AddAssociation's not-found sentence — the lineage-tracking SDK helpers and user code that assert the documented wording, plus anything that keys retries/diagnostics off it — sees a sentence AWS never emits. Code and status are indistinguishable from AWS, so the mismatch only surfaces as a wrong message in an operator's logs or as a failed assertion deep in a lineage workflow. The positive controls in the same checks (a real Artifact as the source, two real lineage entities associated and listed) all pass, so the only defect is the wording.

Fix: the refusal sentence AddAssociation builds for ResourceNotFound — the handler's existence check for the two edge ends calls the lineage family's shared kind-naming message helper (`crate::state::lineage_entity_does_not_exist`), which is the right sentence for the per-entity Describe/Delete reads but not for AddAssociation. AddAssociation must word its own ResourceNotFound with the generic `Resource` noun, leaving the kind-naming helper to the operations that genuinely use it.

Traces: sagemaker.add-association-source-not-found, sagemaker.add-association-missing-source-not-found, sagemaker.add-association-nonexistent-resource-not-found, sagemaker.add-association-nonexistent-entities-not-found. The handler is services/service-com-amazonaws-sagemaker-sagemaker/src/ops/add_association.rs (the existence loop over [source_arn, destination_arn], lines 201-208, message built at line 204).

## Evidence
All four checks assert err["Code"] == "ResourceNotFound" (passes) and then err["Message"] == f"Resource '{arn}' does not exist." (fails).

1) sagemaker.add-association-missing-source-not-found — AddAssociation(SourceArn=<never-created artifact ARN>, DestinationArn=<real context ARN>):
   Expected: "Resource 'arn:aws:sagemaker:us-west-2:000000000000:artifact/deadbeefdeadbeefdeadbeefdeadbeef' does not exist."
   Actual:   "Artifact 'arn:aws:sagemaker:us-west-2:000000000000:artifact/deadbeefdeadbeefdeadbeefdeadbeef' does not exist."

2) sagemaker.add-association-nonexistent-entities-not-found — unresolvable DestinationArn:
   Expected: "Resource 'arn:aws:sagemaker:us-west-2:000000000000:artifact/6bac14486d35433ab5b44f55d56dde09' does not exist."
   Actual:   "Artifact 'arn:aws:sagemaker:us-west-2:000000000000:artifact/6bac14486d35433ab5b44f55d56dde09' does not exist."

3) sagemaker.add-association-nonexistent-resource-not-found:
   Expected: "Resource 'arn:aws:sagemaker:us-west-2:000000000000:artifact/4b48df1a861246b2903b13c08680a2ea' does not exist."
   Actual:   "Artifact 'arn:aws:sagemaker:us-west-2:000000000000:artifact/4b48df1a861246b2903b13c08680a2ea' does not exist."

4) sagemaker.add-association-source-not-found — an action ARN, showing the noun tracks the ARN's kind:
   Expected: "Resource 'arn:aws:sagemaker:us-west-2:000000000000:action/sim2real-does-not-exist-xyz' does not exist."
   Actual:   "Action 'arn:aws:sagemaker:us-west-2:000000000000:action/sim2real-does-not-exist-xyz' does not exist."

(The region, account id and resource ids above are this run's values filling the template; the requirement is the fixed text `Resource '` + the request's ARN + `' does not exist.`)

In every case the ResourceNotFound code, the 400 status, the absence-of-effect assertion (ListAssociations on the destination returns []) and the positive control (associating two real lineage entities) are all correct — only the message's leading noun diverges.

## Steps to Reproduce
1. Create a real lineage entity to use as the other end, e.g. CreateContext(ContextName=<name>, Source={SourceUri: ...}, ContextType=...) and keep its ContextArn.
2. Call AddAssociation with SourceArn set to a well-formed but never-created lineage ARN, e.g. arn:aws:sagemaker:<region>:<account>:artifact/deadbeefdeadbeefdeadbeefdeadbeef, and DestinationArn set to the context ARN from step 1.
3. Observe the ClientError: Code is ResourceNotFound (correct, HTTP 400) but Message is "Artifact '<arn>' does not exist." where AWS returns "Resource '<arn>' does not exist."
4. Repeat with an action ARN (arn:aws:sagemaker:<region>:<account>:action/<nonexistent-name>) as the source: the noun becomes "Action", confirming it is derived from the ARN's entity kind.
5. Repeat with the roles swapped — a real artifact as SourceArn and a never-created artifact ARN as DestinationArn — the same kind-named sentence comes back for the destination end.
6. Replay: sagemaker.add-association-missing-source-not-found, sagemaker.add-association-nonexistent-entities-not-found, sagemaker.add-association-nonexistent-resource-not-found, sagemaker.add-association-source-not-found.
