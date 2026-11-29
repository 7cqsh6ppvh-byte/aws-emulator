Issue-Source: trace-sweep-divergence
Issue-Trace: mgn-account-bootstrap
Issue-Step: task#1
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: mgn-account-bootstrap
Issue-Shape-Id: com.amazonaws.mgn#ApplicationMigrationService
Issue-Key: mgn|InitializeService|4xx->2xx|$headers.content-length
Issue-Related: 20261022T132055Z-mgn-initializeservice-returns-204-success-instead-of-modeled.md
Issue-Commit: 184dbc09d20c07bd6ed5d5ad92b39f3e37a5459a

# mgn InitializeService always answers 204 and never serializes the modeled ValidationException error response

> _Note: this issue was identified against the code base at commit `184dbc09d20c07bd6ed5d5ad92b39f3e37a5459a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
InitializeService

## Description
Single cause (Cause 1 of 1): mgn InitializeService has no failure path in the emulator at all — it unconditionally returns its modeled success code, so the modeled client-error response (status, errortype header, error body and the framing header that body requires) is never produced.

AWS: Smithy (services/service-com-amazonaws-mgn-applicationmigrationservice/smithy-model/com-amazonaws-mgn-applicationmigrationservice.json, com.amazonaws.mgn#ApplicationMigrationService) models InitializeService with http {method: POST, uri: /InitializeService, code: 204} and errors [AccessDeniedException httpError 403, ValidationException httpError 400]. com.amazonaws.mgn#ValidationException is a client error (httpError 400) with members message (LargeBoundedString, @length 0..65536), code (same), reason (target ValidationExceptionReason, values unknownOperation|cannotParse|fieldValidationFailed|other) and fieldList (ValidationExceptionFieldList). The service speaks awsJson-style REST errors, so the wire form of that error is: HTTP 400, response header x-amzn-errortype: ValidationException, a JSON body whose __type names the ValidationException shape and whose reason member carries the ValidationExceptionReason value, and a Content-Length header equal to the byte length of that serialized body. The recorded response for this step is exactly that: HTTP 400, x-amzn-errortype: ValidationException, Content-Length set to the body's length, body {"__type": "com.amazon.mgn#ValidationException", "reason": "OTHER", "message": "Failed to create SLR or instance profiles"}. Message rule: the fixed text of this error class is "Failed to create SLR or instance profiles" — it has no variable parts for this failure (the service-linked-role / instance-profile setup it names is not a request- or state-derived value); the reason value (OTHER) is state-derived, and the recorded Content-Length value (123) is purely a function of the body the emulator serializes and is NOT itself a requirement.

Emulator: the request is answered HTTP 204 with an empty body, with no x-amzn-errortype header and no Content-Length header. Replay detail verbatim: "status: expected 400, got 204"; "$: empty_body (expected {'message': 'Failed to create SLR or instance profiles', 'reason': 'OTHER', '__type': 'com.amazon.mgn#ValidationException'}, got {})"; "$headers.content-length: missing (expected '123', got None)"; "$headers.x-amzn-errortype: missing (expected 'ValidationException', got None)". The handler therefore returns the unconditional 204 success response regardless of whether initialization actually established the account's service-linked role and instance profiles, and the error serializer is never reached.

Why: a client bootstrapping an account through InitializeService is told initialization succeeded when it did not. SDKs decide success/failure from the 4xx status and the x-amzn-errortype header, so no exception is raised, the ValidationException reason is never surfaced, no retry or remediation runs, and every later mgn migration call proceeds against an account that was never initialized — a silent-success divergence, not a cosmetic one. The absent Content-Length additionally leaves the error body unframed for clients that length-delimit the response.

Fix: the mgn InitializeService handler plus its error serializer. The handler must be able to conclude in failure, driven by the initialization state it actually attempts to establish (service-linked role and instance profiles), instead of hard-returning the 204 success code; the error serializer must then emit HTTP 400 with header x-amzn-errortype: ValidationException, a body carrying __type for com.amazonaws.mgn#ValidationException with reason populated from ValidationExceptionReason and message set to this error class's fixed text, and a Content-Length computed from that serialized body. The Content-Length gap is the same error-framing defect the open issue "mgn empty-body 204 tag responses omit the Content-Length header" reports for the 204 tag responses, and the open issue "mgn InitializeService returns 204 success instead of modeled ValidationException failure" describes the same 204-instead-of-400 step but does not cover the missing Content-Length key in this cluster and did not own this replay key (the replay reported owned_by: [] for it); neither resolves this divergence.

Traces: fixture mgn-account-bootstrap, step task#1 — the only member of this cluster (affected_count 1).

## Evidence
Fixture mgn-account-bootstrap, step task#1, operation InitializeService, service mgn, verdict mismatch, divergence_key service=mgn|InitializeService|status=400->204|keys=$,$headers.content-length,$headers.x-amzn-errortype,status.

Expected (recorded AWS response):
  HTTP 400
  x-amzn-errortype: ValidationException
  content-length: byte length of the serialized error body (123 in the recording)
  body: {"__type": "com.amazon.mgn#ValidationException", "reason": "OTHER", "message": "Failed to create SLR or instance profiles"}

Actual (emulator):
  HTTP 204
  no x-amzn-errortype header
  no content-length header
  empty body ({})

Replay detail verbatim:
  status: expected 400, got 204
  $: empty_body (expected {'message': 'Failed to create SLR or instance profiles', 'reason': 'OTHER', '__type': 'com.amazon.mgn#ValidationException'}, got {})
  $headers.content-length: missing (expected '123', got None)
  $headers.x-amzn-errortype: missing (expected 'ValidationException', got None)

Model support (smithy_query): InitializeService http {POST /InitializeService, code 204}; errors AccessDeniedException (httpError 403), ValidationException (httpError 400). ValidationException members message/code (LargeBoundedString @length 0..65536), reason -> ValidationExceptionReason (unknownOperation|cannotParse|fieldValidationFailed|other), fieldList.

Fixed vs variable parts of the message: "Failed to create SLR or instance profiles" is entirely fixed text for this error class; reason is a state-derived ValidationExceptionReason value; the Content-Length number is derived from the emulator's own serialized body and is not a literal requirement.

## Steps to Reproduce
1. git_clone the mockforge-aws-emulator repo and boot the emulator built from that checkout.
2. Replay the simparity-wire-aws-v1 wire corpus (replay_wire_corpus), or replay fixture mgn-account-bootstrap alone.
3. Observe step task#1: POST /InitializeService against the mgn endpoint.
4. The emulator answers HTTP 204, empty body, with neither x-amzn-errortype nor content-length; the recorded AWS response is HTTP 400 with x-amzn-errortype: ValidationException, a content-length matching the body, and a com.amazon.mgn#ValidationException body with reason OTHER and message "Failed to create SLR or instance profiles".
5. Re-replay mgn-account-bootstrap#task#1 after the fix to confirm the 400 / ValidationException path, the errortype header and the Content-Length header are all produced.

## Resolution (Cause 1 of 1 declined for the replayed instance; the failure path it is about is extended)

The handler defect this report describes does not exist in the current tree: `InitializeService`
establishes the account's service-linked role and the two server instance profiles in the IAM
service that owns them, records the account as initialized only once IAM reports all three, and
answers an attempt that could not establish them with the modelled `ValidationException` — HTTP 400,
`x-amzn-errortype: ValidationException`, a body carrying the `__type` discriminator, the modelled
`reason`, and the sentence naming WHICH of those resources could not be created, framed with that
body's own `content-length`.

What this change adds is the condition that failure was missing: those creates are IAM writes made
FOR the caller, so IAM decides each of them against the identity-based policies in force on the
principal the request signed with. Before it, the establishment drove every write through the
emulator's own root credentials and consulted the caller's identity nowhere, so a caller IAM does
not allow to create a service-linked role or an instance profile was told initialization succeeded.
Now `iam:CreateServiceLinkedRole` on the role IAM files for this service's principal, and
`iam:CreateRole` / `iam:CreateInstanceProfile` / `iam:AddRoleToInstanceProfile` on each server
profile's own entities, are decided through the one shared evaluation this service's authorization
gate uses, and a write the caller may not make establishes nothing.

The cause is DECLINED for the REPLAYED instance: the recorded 400 is a fact about the recorded
account and identity (their service-linked role and instance profiles could not be created there),
while the replayed call on this emulator presents a credential neither STS nor IAM holds a record for
— the account's own published credential, which carries no identity-based policy — against an IAM
store holding no obstruction, so all three resources ARE established and the model's own success
code for that is 204. Refusing a call whose work succeeded would be a refusal fitted to one
recording. Every condition that does make the establishment fail is served as the modelled refusal:
a caller whose policies do not allow the IAM writes (`Failed to create SLR or instance profiles`, the
recorded sentence; `Failed to create instance profiles`; `Failed to create SLR`), and an account at
IAM's role or instance-profile quota. The replay key
`mgn|InitializeService|4xx->2xx|$headers.content-length` therefore remains unmatched by design.

Tests added: `tests/all/initialization_caller_permissions.rs`, a table over which of those IAM
writes the caller's documents cover and in which form of grant, asserting the status, the error type,
the body, which resources IAM reports afterwards and whether the account ended up initialized; plus a
unit test pinning that each write is judged against the resource it addresses.
