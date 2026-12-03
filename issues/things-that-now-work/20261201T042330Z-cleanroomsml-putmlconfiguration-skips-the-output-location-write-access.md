Issue-Source: trace-sweep-divergence
Issue-Trace: cleanroomsml-ml-configuration-lifecycle
Issue-Step: task#7
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: cleanroomsml-ml-configuration-lifecycle
Issue-Shape-Id: com.amazonaws.cleanroomsml#AWSStarkControlService
Issue-Key: cleanroomsml|PutMLConfiguration|4xx->2xx|$
Issue-Key: cleanroomsml|PutMLConfiguration|4xx->2xx|$headers.x-amzn-errortype
Issue-Key: cleanroomsml|PutMLConfiguration|4xx->2xx|status
Issue-Key: cleanroomsml|GetMLConfiguration|4xx->2xx|$.message
Issue-Key: cleanroomsml|GetMLConfiguration|4xx->2xx|$headers.x-amzn-errortype
Issue-Key: cleanroomsml|GetMLConfiguration|4xx->2xx|status
Issue-Commit: e7c5c40318f1c439ecc60f367298f5a997ca73ac

# cleanroomsml PutMLConfiguration skips the output-location write-access check, so a refused assignment is persisted and served

> _Note: this issue was identified against the code base at commit `e7c5c40318f1c439ecc60f367298f5a997ca73ac`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutMLConfiguration

## Description
Two causes, both rooted in PutMLConfiguration accepting an ML output configuration whose service access role cannot write the S3 destination it names. 2 causes.

Cause 1 of 2: PutMLConfiguration does not refuse an output location the role cannot write.
AWS: Smithy (services/service-com-amazonaws-cleanroomsml-awsstarkcontrolservice/smithy-model/com-amazonaws-cleanroomsml-awsstarkcontrolservice.json): PutMLConfiguration PUT /memberships/{membershipIdentifier}/ml-configurations, input defaultOutputLocation (MLOutputConfiguration: required roleArn IamRoleArn pattern ^arn:aws[-a-z]*:iam::[0-9]{12}:role/.+$, destination.s3Destination.s3Uri), modeled errors AccessDeniedException (httpError 403, "You do not have sufficient access to perform this action."), ThrottlingException (429), ValidationException (400). AccessDeniedException models `message` only, so the model does not state the sentence — recorded behavior only for the wording. The recording shows AWS validating, at assignment time, that the passed service access role can WRITE the S3 prefix the configuration points at, and refusing when it cannot with HTTP 403, error code AccessDeniedException and message `Role <roleArn> does not have write access to S3 URI <s3Uri>.` The fixed text is `Role `, ` does not have write access to S3 URI ` and the trailing `.`; the variable parts are the roleArn and the s3Uri taken verbatim from the request's defaultOutputLocation (the recording's own role name and bucket merely fill those slots and are not part of the requirement).
Emulator: answers HTTP 200 with an empty body and PERSISTS the configuration. src/ops/put_ml_configuration.rs validates only that the membership resolves (ValidationException) and that the per-account resource quota is not exceeded, then calls store.put_ml_configuration unconditionally; nothing inspects defaultOutputLocation.roleArn against the destination S3 URI, and the handler never constructs its modeled AccessDeniedException. No `x-amzn-errortype` header is emitted because no error is produced at all.
Why: a client that relies on AWS rejecting an unusable output location gets a success for a configuration that can never receive ML output. The misconfiguration is discovered only much later — when an export or inference job tries to write and fails — instead of at the call that is supposed to reject it, and a negative test that asserts 403/AccessDeniedException for a role without write access passes nothing.
Fix: PutMLConfiguration's validation in its handler — resolve the role's write capability for the destination prefix (the same access check this service's job-start paths use for an output location) before the store is written, and return the modeled AccessDeniedException (403) with the sentence above when it fails, persisting nothing.
Traces: cleanroomsml-ml-configuration-lifecycle#task#7.

Cause 2 of 2: a membership whose only assignment was refused reads back as configured.
AWS: Smithy: GetMLConfiguration GET /memberships/{membershipIdentifier}/ml-configurations, modeled errors include ResourceNotFoundException (httpError 404, "The resource you are requesting does not exist."). Because the preceding assignment was denied, nothing is stored for that membership, so AWS answers the read with HTTP 404, code ResourceNotFoundException and message `ML Configuration not found for membership ID: <membershipIdentifier>.` (fixed text `ML Configuration not found for membership ID: ` plus the trailing `.`; the membership identifier from the request URI label is the only variable part).
Emulator: answers HTTP 200 with a GetMLConfigurationResponse describing the configuration the denied PutMLConfiguration stored, and emits no x-amzn-errortype header.
Why: the state the emulator serves disagrees with AWS's — a client reading back after a refused assignment sees an output location AWS never accepted, so idempotency and "is this membership configured?" logic takes the wrong branch. This is the observable state consequence of Cause 1, but it is a distinct failing step and must be re-replayed separately: once the write-access refusal exists, the read must also answer 404 with the message above (its wording is tracked by the companion issue filed in this sweep for the Get/Delete not-found sentence).
Fix: the same PutMLConfiguration handler and this service's state — a refused assignment must leave the ml_configurations store untouched, so GetMLConfiguration resolves nothing for that membership.
Traces: cleanroomsml-ml-configuration-lifecycle#task#8.

Related open issues that do NOT cover these: 20261127T085901Z-cleanroomsml-putmlconfiguration-stub.md (asks for the operation to be implemented at all; it is now implemented and answers 200, so that issue does not carry this refusal), and 20261130T214850Z-cleanroomsml-getmlconfiguration-not-found-message-uses-the-generic.md (message wording only, not the missing 403/the wrongly persisted record).

## Evidence
Cause 1 — fixture cleanroomsml-ml-configuration-lifecycle step task#7, PutMLConfiguration:
  Expected: HTTP 403, body {"message": "Role <roleArn> does not have write access to S3 URI <s3Uri>."} (recording: "Role arn:aws:iam::000000000000:role/sim2real-probe-crml-mlcfg-bare-4633e69b does not have write access to S3 URI s3://sim2real-probe-crml-mlcfg-294a187558/ml-output-denied/."), header x-amzn-errortype present (AccessDeniedException).
  Actual:   HTTP 200, empty body, no x-amzn-errortype header. Replay detail: "status: expected 403, got 200; $: empty_body; $headers.x-amzn-errortype: missing".
  The role ARN and the s3 URI above are the request's values filling the message template; the fixed text of the sentence is the requirement.

Cause 2 — fixture cleanroomsml-ml-configuration-lifecycle step task#8, GetMLConfiguration:
  Expected: HTTP 404, message "ML Configuration not found for membership ID: <membershipIdentifier>." (recording: "... f23505db-4d10-47cc-8cb9-d58bbc1dbe6d."), x-amzn-errortype present (ResourceNotFoundException).
  Actual:   HTTP 200 with the configuration stored by the denied put; $.message missing, x-amzn-errortype missing. Replay detail: "status: expected 404, got 200".

Code: services/service-com-amazonaws-cleanroomsml-awsstarkcontrolservice/src/ops/put_ml_configuration.rs lines 146-221 (membership and quota checks only, then store.put_ml_configuration at lines 213-218; AccessDeniedException is declared at line 95 and never constructed).

## Steps to Reproduce
1. cleanrooms: CreateCollaboration, then CreateMembership -> membershipIdentifier M.
2. s3: create a bucket B and an output prefix the service access role R is NOT granted write access to (the fixture uses a bare role with no S3 write policy for that prefix).
3. cleanroomsml: PutMLConfiguration(membershipIdentifier=M, defaultOutputLocation={roleArn=R, destination.s3Destination.s3Uri=s3://B/<denied-prefix>/}). Observe HTTP 200 and an empty body instead of HTTP 403 AccessDeniedException with message "Role R does not have write access to S3 URI s3://B/<denied-prefix>/.".
4. cleanroomsml: GetMLConfiguration(membershipIdentifier=M). Observe HTTP 200 returning the configuration the refused call stored, instead of HTTP 404 ResourceNotFoundException "ML Configuration not found for membership ID: M.".
5. Replay fixture cleanroomsml-ml-configuration-lifecycle steps task#7 and task#8.
