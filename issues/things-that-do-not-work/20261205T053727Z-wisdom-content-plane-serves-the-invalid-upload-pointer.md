Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: wisdom.create-content-invalid-upload-id-not-found wisdom.update-content-unknown-upload-id-rejected-keeps-body
Issue-Shape-Id: com.amazonaws.wisdom#WisdomService
Issue-Key: wisdom.create-content-invalid-upload-id-not-found|run#9|AssertionError|assert message == "Invalid uploadId", f"expected the invalid-uploadId message, got {message!r}"
Issue-Key: wisdom.update-content-unknown-upload-id-rejected-keeps-body|run#10|AssertionError|assert got == ("ValidationException", "Invalid uploadId"), f"unknown uploadId gave {got!r}"
Issue-Commit: 6ee419f5596e55ab939665f00fb206420dccd441

# wisdom content plane serves the invalid-upload-pointer refusal as "Invalid Upload Id" instead of AWS's "Invalid uploadId" (CreateContent and UpdateContent)

> _Note: this issue was identified against the code base at commit `6ee419f5596e55ab939665f00fb206420dccd441`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateContent

## Description
Two net-new causes in the Wisdom (service token `wisdom`) content plane, both the same defect class: a request AWS refuses IS refused, with the right error shape (ValidationException) and the right HTTP status (400), but the message literal the emulator emits is a title-cased, word-split rewrite of AWS's sentence. The member name is spelled as three capitalised words ("Invalid Upload Id") where AWS spells it exactly as the model spells the member, lowerCamelCase ("Invalid uploadId").

Related open issue that does NOT cover both: 20261204T215307Z-wisdom-refusal-messages-diverge-from-aws-for-createcontent.md was filed from the WIRE corpus and its Cause 1 names the same CreateContent literal (its replay key is `wisdom|CreateContent|4xx->4xx|$.message`). The behavioral replay did not report either check below as OWNED by it, and that issue says nothing about UpdateContent, whose uploadId refusal is a second, independently reachable call site. The fix must correct both call sites (most likely one shared literal/helper in the upload-pointer validation), and both checks below must be re-replayed.

Cause 1 of 2 — CreateContent re-cases the invalid-uploadId refusal message.
AWS: Smithy (com.amazonaws.wisdom#WisdomService, services/service-com-amazonaws-wisdom-wisdomservice/smithy-model/com-amazonaws-wisdom-wisdomservice.json) CreateContent POST /knowledgeBases/{knowledgeBaseId}/contents; member `uploadId` -> UploadId, @required, @length{min:1,max:1200}, documented as a pointer returned by StartContentUpload; modeled errors AccessDeniedException(403), ConflictException(409), ResourceNotFoundException(404), ServiceQuotaExceededException(402), ValidationException(400). The model does not state the refusal text for an uploadId no StartContentUpload ever minted, so: recorded behavior only — the recording shows AWS answering HTTP 400, error code ValidationException, body message "Invalid uploadId". That sentence is entirely FIXED text: it has no variable parts, and in particular the supplied uploadId value is NOT interpolated into it; the only token that could look variable is the member name, which is fixed and must be spelled `uploadId` exactly as the model spells the member.
Emulator: HTTP 400 / ValidationException (status and shape correct) with body message "Invalid Upload Id".
Why: for this error class the message is the only distinguishing signal — ValidationException carries no sub-code — so a client that branches on, asserts on, logs or surfaces the refusal text never recognises the invalid-upload-pointer condition and reports it to the operator as an unknown validation failure. Suites and SDK error-mapping helpers that match the exact AWS sentence break against the emulator.
Fix: the uploadId validation in the wisdom CreateContent handler — the literal it raises must be AWS's text, not a prettified/title-cased variant. Audit the neighbouring refusal literals in the same handler for the same re-casing.
Traces: wisdom.create-content-invalid-upload-id-not-found.

Cause 2 of 2 — UpdateContent re-cases the same invalid-uploadId refusal message.
AWS: Smithy (same model) UpdateContent POST /knowledgeBases/{knowledgeBaseId}/contents/{contentId}; member `uploadId` -> UploadId, optional, @length{min:1,max:1200}; modeled errors AccessDeniedException(403), PreconditionFailedException(412), ResourceNotFoundException(404), ValidationException(400). The model does not state the refusal text, so: recorded behavior only — the recording shows AWS answering HTTP 400, error code ValidationException, body message "Invalid uploadId" (same fixed sentence, no interpolated value), and the targeted content keeping its existing revision and served bytes.
Emulator: HTTP 400 / ValidationException with body message "Invalid Upload Id" — the same re-cased sentence as Cause 1, reached through the UpdateContent path.
Why: same as Cause 1 — a caller replacing a content asset cannot distinguish "the upload pointer is not live" from any other validation failure, so retry/refresh logic keyed on AWS's sentence does not fire.
Fix: the uploadId validation on the wisdom UpdateContent handler; if it shares a validator with CreateContent, correct the single literal there so both call sites emit AWS's text.
Traces: wisdom.update-content-unknown-upload-id-rejected-keeps-body.

## Evidence
Behavioral suite simparity-behavioral-aws-v1 replayed against the emulator built from this checkout: 65/69 passed, 2 mismatched, 2 errored (the 2 errored are cloudformation__wisdom checks already OWNED by 20261109T223435Z-cloudformation-wisdom-cloudformation-does-not-register-aws-wisdom.md and are not part of this issue).

Cause 1 — [mismatch] wisdom.create-content-invalid-upload-id-not-found:
  check_wisdom_create_content_invalid_upload_id_not_found.py line 37:
    assert message == "Invalid uploadId", f"expected the invalid-uploadId message, got {message!r}"
  AssertionError: expected the invalid-uploadId message, got 'Invalid Upload Id'
  The check first asserts code == "ValidationException" and that assertion passes, so only the message text diverges. Expected: HTTP 400, ValidationException, message "Invalid uploadId". Actual: HTTP 400, ValidationException, message "Invalid Upload Id".

Cause 2 — [mismatch] wisdom.update-content-unknown-upload-id-rejected-keeps-body:
  check_wisdom_update_content_unknown_upload_id_rejected_keeps_body.py line 118:
    assert got == ("ValidationException", "Invalid uploadId"), f"unknown uploadId gave {got!r}"
  AssertionError: unknown uploadId gave ('ValidationException', 'Invalid Upload Id')
  Expected: (ValidationException, "Invalid uploadId"). Actual: (ValidationException, "Invalid Upload Id").

Fixed vs variable parts of the required message: "Invalid uploadId" is 100% fixed text for this error class; no request value, id, name, limit or timestamp appears in it. The divergence is purely the emulator's casing/word-splitting of the fixed text.

Model evidence (smithy_query on services/service-com-amazonaws-wisdom-wisdomservice/smithy-model/com-amazonaws-wisdom-wisdomservice.json):
  CreateContent.uploadId -> UploadId @required @length{min:1,max:1200}; errors include ValidationException httpError 400.
  UpdateContent.uploadId -> UploadId @length{min:1,max:1200}; errors include ValidationException httpError 400.
  StartContentUpload output.uploadId -> UploadId @required — the only source of a valid pointer.
  The refusal text itself is not modeled; it is taken from the recorded responses.

## Steps to Reproduce
1. git_clone, then run_behavioral_suite() against the emulator built from this checkout.
2. Cause 1: replay wisdom.create-content-invalid-upload-id-not-found — CreateKnowledgeBase(knowledgeBaseType=CUSTOM), then CreateContent(knowledgeBaseId=<kb>, name=<unique>, uploadId="bogus-upload-<random hex>") with an uploadId StartContentUpload never issued. Observe HTTP 400 ValidationException with message 'Invalid Upload Id'; AWS answers HTTP 400 ValidationException with message 'Invalid uploadId'.
3. Cause 2: replay wisdom.update-content-unknown-upload-id-rejected-keeps-body — create a knowledge base, StartContentUpload + PUT the first body, CreateContent with that uploadId, wait ACTIVE, then UpdateContent(knowledgeBaseId=<kb>, contentId=<content>, uploadId=<an uploadId no upload minted>). Observe ('ValidationException', 'Invalid Upload Id'); AWS answers ('ValidationException', 'Invalid uploadId').
4. Both causes must be closed before submitting: re-replay BOTH wisdom.create-content-invalid-upload-id-not-found AND wisdom.update-content-unknown-upload-id-rejected-keeps-body and confirm each reports HTTP 400, ValidationException and the exact message 'Invalid uploadId'.
