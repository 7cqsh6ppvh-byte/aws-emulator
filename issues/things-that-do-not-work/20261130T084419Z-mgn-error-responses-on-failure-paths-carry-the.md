Issue-Source: trace-sweep-divergence
Issue-Trace: mgn-account-bootstrap
Issue-Step: task#1
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: mgn-account-bootstrap mgn-inventory-export-import-request-validation-rejected
Issue-Shape-Id: com.amazonaws.mgn#ApplicationMigrationService
Issue-Key: mgn|InitializeService|4xx->2xx|$headers.content-length
Issue-Key: mgn|ListImportErrors|4xx->4xx|$.__type
Issue-Key: mgn|ListImportErrors|4xx->4xx|$.message
Issue-Key: mgn|ListImportErrors|4xx->4xx|$.resourceId
Issue-Key: mgn|ListImportErrors|4xx->4xx|$.resourceType
Issue-Key: mgn|ListImportErrors|4xx->4xx|$headers.x-amzn-errortype
Issue-Key: mgn|ListImportErrors|4xx->4xx|status
Issue-Related: 20261022T132055Z-mgn-initializeservice-returns-204-success-instead-of-modeled.md
Issue-Commit: 2b04194237ae6856fc6403553f70f5b7e117412e

# mgn error responses on failure paths carry the wrong status, code and body (2 causes)

> _Note: this issue was identified against the code base at commit `2b04194237ae6856fc6403553f70f5b7e117412e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
InitializeService

## Description
This issue carries 2 root causes, both on mgn failure paths: the emulator never produces the modeled/recorded error response for the call, answering either an unconditional success or the wrong exception shape. Close it only when BOTH causes below are closed.

=== Cause 1 of 2: InitializeService answers 204 success where the recorded response is a 400 ValidationException (fixture mgn-account-bootstrap, step task#1) ===

AWS: Smithy (services/service-com-amazonaws-mgn-applicationmigrationservice/smithy-model/com-amazonaws-mgn-applicationmigrationservice.json, com.amazonaws.mgn#ApplicationMigrationService) binds InitializeService to POST /InitializeService with success code 204 and models exactly two errors: AccessDeniedException (httpError 403) and ValidationException (httpError 400). com.amazonaws.mgn#ValidationException is a client error with members message, code, reason (ValidationExceptionReason) and fieldList. The recorded response for this step is HTTP 400 with header x-amzn-errortype: ValidationException and an awsJson1.1-style body {"__type": "com.amazon.mgn#ValidationException", "reason": "OTHER", "message": "Failed to create SLR or instance profiles"}. Requirements: status 400, the x-amzn-errortype header naming the exception, a body whose __type is com.amazon.mgn#ValidationException with reason drawn from ValidationExceptionReason, and a Content-Length matching the serialized body. The message text is recorded behavior only for this failure class: its fixed text is "Failed to create SLR or instance profiles" (it names the service-linked role / instance-profile setup that failed and has no variable part); the recorded Content-Length value 123 is simply the length of that one body and is not itself a requirement.

Emulator: the request is answered HTTP 204 with an empty body, no x-amzn-errortype header and no Content-Length. Replay detail verbatim: "status: expected 400, got 204"; "$: empty_body (expected {'message': 'Failed to create SLR or instance profiles', 'reason': 'OTHER', '__type': 'com.amazon.mgn#ValidationException'}, got {})"; "$headers.content-length: missing (expected '123', got None)"; "$headers.x-amzn-errortype: missing (expected 'ValidationException', got None)". The handler can only ever conclude in the 204 success response — the modeled client-error path is never taken.

Why: a client bootstrapping an account is told initialization succeeded when the service-linked-role / instance-profile establishment did not complete. SDKs key failure handling off the 4xx status and the x-amzn-errortype header, so no exception is raised, the ValidationException reason is never surfaced, no remediation or retry runs, and every later migration call proceeds against an account that was in fact never initialized — a silent-success divergence, not a cosmetic one.

Fix: the mgn InitializeService handler and the mgn error serializer. The handler must be able to conclude in failure from the initialization state it actually attempts to establish instead of unconditionally returning 204; the serializer must then emit HTTP 400 with x-amzn-errortype: ValidationException, Content-Length for the serialized body, and a body carrying __type com.amazon.mgn#ValidationException plus reason (and message/code/fieldList where known).

Note: open issue 20261022T132055Z-mgn-initializeservice-returns-204-success-instead-of-modeled.md describes this same InitializeService path, but the replay reports this cluster as NOT owned by it (its recorded key omits the $headers.content-length divergence that now also appears), so the cause is filed here with the current replay key rather than left uncovered. Open issue 20261104T100723Z-mgn-empty-body-204-tag-responses-omit-the.md covers the missing Content-Length on genuine empty-body 204 tag responses; it does not cover this error-body serialization.

=== Cause 2 of 2: ListImportErrors for an unknown importID answers 400 UninitializedAccountException instead of 404 ResourceNotFoundException (fixture mgn-inventory-export-import-request-validation-rejected, step task#4) ===

AWS: Smithy binds ListImportErrors to POST /ListImportErrors with success 200, required input importID (ImportID, @length 24..24, @pattern ^import-[0-9a-zA-Z]{17}$), and models UninitializedAccountException (400) and ValidationException (400); ResourceNotFoundException is NOT in its modeled error list, so the not-found response is recorded behavior only: on an account that HAS been initialized, a well-formed importID that names no existing import is answered HTTP 404 with body {"__type": "com.amazon.mgn#ResourceNotFoundException", "message": "Import with Id: '<importID>' was not found", "resourceId": "<importID>", "resourceType": "Import"} and the x-amzn-errortype header naming ResourceNotFoundException. com.amazonaws.mgn#ResourceNotFoundException is a client error with httpError 404 and members message, code, resourceId, resourceType. Message template: the fixed text is "Import with Id: '" + "' was not found"; the only variable part is the importID taken verbatim from the request (the recorded run used import-00000000000000000 — that value fills the template, it is not part of it). resourceId is likewise the requested importID and resourceType is the fixed literal "Import".

Emulator: the same request is answered HTTP 400 with body {"__type": "UninitializedAccountException", "message": "Account not initialized"} and header x-amzn-errortype: UninitializedAccountException. Replay detail verbatim: "status: expected 404, got 400"; "$.message: value_mismatch (expected \"Import with Id: 'import-00000000000000000' was not found\", got 'Account not initialized')"; "$.resourceId: missing (expected 'import-00000000000000000', got None)"; "$.resourceType: missing (expected 'Import', got None)"; "$.__type: value_mismatch (expected 'com.amazon.mgn#ResourceNotFoundException', got 'UninitializedAccountException')"; "$headers.x-amzn-errortype: shape_mismatch (expected '<shaped-not-asserted>', got 'UninitializedAccountException')". Two defects compose here: (a) the account-initialization gate refuses the call on an account the fixture has already initialized, so the handler body never runs, and (b) even past the gate there is no import lookup that distinguishes an unknown importID, so the modeled 404 ResourceNotFoundException with its resourceId/resourceType members is never produced. Note also that the emulator's __type is the bare exception name while the recorded body uses the fully qualified com.amazon.mgn#<Name> form.

Why: a client polling an import's errors cannot tell "this import does not exist" (404, retry pointless, resourceId/resourceType identify what was missing) from "your account is not initialized" (400, fix by initializing). SDK error-handling branches on the exception type, so not-found handling never runs, and a caller that has already initialized the account is sent back to initialize it again — an unrecoverable loop for the whole export/import flow.

Fix: the mgn account-initialization state and the is_initialized gate the ListImportErrors handler reads (it must pass for an initialized account), then the ListImportErrors handler's own lookup/validation, which must raise the recorded ResourceNotFoundException for an importID absent from state, and the mgn error serializer, which must emit status 404, the x-amzn-errortype header, and a body with the fully qualified __type plus message/resourceId/resourceType.

Note: open behavioral issue 20261130T003255Z-mgn-s3-reopens-mgn-s3-inventory-import-export-flow-still.md and its companion 20261130T003255Z-mgn-reopens-mgn-wave-application-control-plane-still-refuses.md describe the same account-gate refusal on StartImport/CreateWave, but neither carries this wire step's replay key and neither covers the missing ResourceNotFoundException lookup, so this cause is filed here.

Traces: Cause 1 — fixture mgn-account-bootstrap, step task#1 (sole cluster member). Cause 2 — fixture mgn-inventory-export-import-request-validation-rejected, step task#4 (sole cluster member).

## Evidence
Corpus simparity-wire-aws-v1, 46 steps replayed, emulator up (/__admin/health 200). Both clusters: verdict mismatch, stub_path empty, owned_by empty.

--- Cause 1: mgn-account-bootstrap#task#1 — InitializeService (service mgn) ---
divergence_key: service=mgn|InitializeService|status=400->204|keys=$,$headers.content-length,$headers.x-amzn-errortype,status
Expected (recorded AWS):
  HTTP 400
  x-amzn-errortype: ValidationException
  content-length: 123 (length of the serialized error body)
  body: {"__type": "com.amazon.mgn#ValidationException", "reason": "OTHER", "message": "Failed to create SLR or instance profiles"}
Actual (emulator):
  HTTP 204, empty body ({}), no x-amzn-errortype, no content-length
Replay detail verbatim:
  status: expected 400, got 204
  $: empty_body (expected {'message': 'Failed to create SLR or instance profiles', 'reason': 'OTHER', '__type': 'com.amazon.mgn#ValidationException'}, got {})
  $headers.content-length: missing (expected '123', got None)
  $headers.x-amzn-errortype: missing (expected 'ValidationException', got None)
Model support: InitializeService POST /InitializeService success 204; errors AccessDeniedException(403), ValidationException(400); ValidationException members message/code/reason(ValidationExceptionReason)/fieldList.

--- Cause 2: mgn-inventory-export-import-request-validation-rejected#task#4 — ListImportErrors (service mgn) ---
divergence_key: service=mgn|ListImportErrors|status=404->400|keys=$.__type,$.message,$.resourceId,$.resourceType,$headers.x-amzn-errortype,status
Expected (recorded AWS, initialized account, well-formed but unknown importID):
  HTTP 404
  x-amzn-errortype naming ResourceNotFoundException
  body: {"__type": "com.amazon.mgn#ResourceNotFoundException", "message": "Import with Id: '<importID>' was not found", "resourceId": "<importID>", "resourceType": "Import"}
  (recorded run: importID import-00000000000000000 — a value filling the template, not part of it)
Actual (emulator):
  HTTP 400
  x-amzn-errortype: UninitializedAccountException
  body: {"__type": "UninitializedAccountException", "message": "Account not initialized"}
Replay detail verbatim:
  status: expected 404, got 400
  $.message: value_mismatch (expected "Import with Id: 'import-00000000000000000' was not found", got 'Account not initialized')
  $.resourceId: missing (expected 'import-00000000000000000', got None)
  $.resourceType: missing (expected 'Import', got None)
  $.__type: value_mismatch (expected 'com.amazon.mgn#ResourceNotFoundException', got 'UninitializedAccountException')
  $headers.x-amzn-errortype: shape_mismatch (expected '<shaped-not-asserted>', got 'UninitializedAccountException')
Model support: ListImportErrors POST /ListImportErrors success 200, importID required @length 24..24 @pattern ^import-[0-9a-zA-Z]{17}$; modeled errors UninitializedAccountException(400), ValidationException(400) — ResourceNotFoundException(404, members message/code/resourceId/resourceType) exists in the model but is not bound to this operation, so the 404 is recorded behavior.

## Steps to Reproduce
1. git clone the mockforge-aws-emulator repo and boot the emulator built from that checkout.
2. Replay the simparity-wire-aws-v1 wire corpus (replay_wire_corpus).

Cause 1 — fixture mgn-account-bootstrap, step task#1:
3. POST /InitializeService against the mgn endpoint.
4. Emulator answers HTTP 204, empty body, no x-amzn-errortype and no content-length; the recorded AWS response is HTTP 400 with x-amzn-errortype: ValidationException and a com.amazon.mgn#ValidationException body (reason OTHER, message "Failed to create SLR or instance profiles").

Cause 2 — fixture mgn-inventory-export-import-request-validation-rejected, step task#4:
5. Replay that fixture through its earlier steps so the account is initialized, then POST /ListImportErrors with a well-formed importID that names no existing import (24 chars, ^import-[0-9a-zA-Z]{17}$).
6. Emulator answers HTTP 400 / UninitializedAccountException / "Account not initialized"; AWS answers HTTP 404 with __type com.amazon.mgn#ResourceNotFoundException, message "Import with Id: '<importID>' was not found", resourceId = that importID and resourceType = "Import".

7. After the fix, re-replay BOTH mgn-account-bootstrap#task#1 and mgn-inventory-export-import-request-validation-rejected#task#4; both must pass before closing.
