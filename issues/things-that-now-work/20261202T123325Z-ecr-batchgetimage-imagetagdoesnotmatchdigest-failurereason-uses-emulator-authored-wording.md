Issue-Source: trace-sweep-divergence
Issue-Trace: api-batch-get-image-identifier-failures
Issue-Step: task#8
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: api-batch-get-image-identifier-failures
Issue-Shape-Id: com.amazonaws.ecr#AmazonEC2ContainerRegistry_V20150921
Issue-Key: ecr|BatchGetImage|2xx->2xx|$.failures[*].failureReason
Issue-Commit: 5a3ae73e2d2c3345affb720d676a0ed31aeb0d86

# ecr BatchGetImage ImageTagDoesNotMatchDigest failureReason uses emulator-authored wording instead of AWS's text

> _Note: this issue was identified against the code base at commit `5a3ae73e2d2c3345affb720d676a0ed31aeb0d86`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
BatchGetImage

## Description
Cause 1 of 1: BatchGetImage reports a per-image failure whose `failureReason` text is not AWS's, for the case where the caller supplies an imageId carrying BOTH an imageTag and an imageDigest that do not refer to the same manifest.

AWS: BatchGetImage is a batch operation — a per-image problem is NOT a modeled error, it is returned as a 200 with an entry in `failures` (Smithy: BatchGetImage output member `failures` -> ImageFailureList of ImageFailure; the modeled errors are only InvalidParameterException / LimitExceededException / RepositoryNotFoundException / ServerException / UnableToGetUpstreamImageException). ImageFailure carries `imageId`, `failureCode` (Smithy: ImageFailureCode enum, which includes the member `ImageTagDoesNotMatchDigest`) and `failureReason` (Smithy: ImageFailureReason, doc "The reason for the failure"). The model does not fix the reason string, so for the wording this is recorded behavior only: the recording shows AWS answering 200 with the failure reason "Invalid request parameters: given tag does not map to the given digest". That whole sentence is FIXED text for this failure class — it interpolates nothing: no repository name, no tag, no digest, no account id, and no per-run value. The request-derived parts of this failure live in the sibling `imageId` member (the echoed imageTag/imageDigest) and in `failureCode`, not in the reason string.

Emulator: answers 200 with the same shape but the reason "Requested image tag does not match the specified image digest" — a different, emulator-authored sentence for the same failure class. Both the expected and actual status are 200 and only `$.failures[0].failureReason` diverges, so the operation's shape, status and failure code are otherwise right; it is the message that is wrong.

Why: a batch operation's `failures[].failureReason` is the only human-readable explanation a client gets for a rejected image, and because the failure travels inside a 200 response there is no HTTP status or exception type to fall back on. Tooling, test fixtures and log scrapers that match on AWS's sentence (docker-push/pull wrappers, CI assertions, and any code that distinguishes a tag/digest mismatch from a plain ImageNotFound by reason text) see an unrecognized string and either report an unknown failure or mis-bucket it. Clients that surface the reason to a user print text AWS never emits, so the emulator is not substitutable for ECR for this case.

Fix: belongs in the ECR BatchGetImage handler's image-resolution path — specifically the branch that constructs the ImageFailure for an imageId whose imageTag and imageDigest disagree. The failure's `failureReason` must be the fixed AWS sentence "Invalid request parameters: given tag does not map to the given digest", emitted alongside failureCode ImageTagDoesNotMatchDigest and the echoed imageId; no part of it is derived from the request or from state, so it should be a constant in that handler (or in the shared ECR image-failure constructor, if other operations build the same failure code) rather than a locally phrased string.

Traces: api-batch-get-image-identifier-failures#task#8 and api-batch-get-image-identifier-failures#task#9 (same cluster, divergence_key service=ecr|BatchGetImage|status=200->200|keys=$.failures[0].failureReason). No open issue covers this: the ECR BatchGetImage issues on record (20261024T014332Z ECR BatchGetImage repository-policy denial, 20261107T192445Z pull-through-cache mirroring, 20261022T002237Z the original stub) are all resolved and all concern access/import behavior, not the tag-vs-digest failure wording.

## Evidence
Fixture api-batch-get-image-identifier-failures, step task#8 (and task#9), operation BatchGetImage, service ecr.

Expected (recorded AWS): HTTP 200, body $.failures[0].failureReason == "Invalid request parameters: given tag does not map to the given digest".
Actual (emulator): HTTP 200, body $.failures[0].failureReason == "Requested image tag does not match the specified image digest".

Replay verdict: mismatch; expected_status 200, actual_status 200; detail "$.failures[0].failureReason: value_mismatch (expected 'Invalid request parameters: given tag does not map to the given digest', got 'Requested image tag does not match the specified image digest')". affected_count 2. stub_path empty and owned_by empty, so this failure is neither blocked by an unimplemented operation nor already carried by an open issue.

Message anatomy: the expected sentence is entirely fixed text for the ImageTagDoesNotMatchDigest failure class — it contains no repository name, image tag, digest, registry id, timestamp or request id. The request-derived values for this failure are returned in the sibling members `failures[].imageId` (echoing the submitted imageTag/imageDigest) and `failures[].failureCode`.

Smithy citations: BatchGetImage output member `failures` -> ImageFailureList(ImageFailure); ImageFailure members imageId/failureCode/failureReason; ImageFailureCode enum value `ImageTagDoesNotMatchDigest`; BatchGetImage modeled errors do not include a tag/digest-mismatch exception, confirming this is a 200-with-failures case rather than an error response.

## Steps to Reproduce
1. Call ecr CreateRepository and push an image so that a known tag resolves to a known manifest digest in that repository.
2. Call ecr BatchGetImage with repositoryName = that repository and a single imageIds entry that sets BOTH imageTag and imageDigest, choosing a digest that is NOT the digest the given tag resolves to (e.g. the tag of one pushed image together with the digest of a different pushed image).
3. Observe the 200 response's failures[0]: failureCode is ImageTagDoesNotMatchDigest and failureReason is read back.
4. AWS returns failureReason "Invalid request parameters: given tag does not map to the given digest"; the emulator returns "Requested image tag does not match the specified image digest".
5. Equivalent replay: replay fixture api-batch-get-image-identifier-failures steps task#8 and task#9.
