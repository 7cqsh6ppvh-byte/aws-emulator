Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: wisdom.create-content-upload-from-other-knowledge-base-rejected wisdom.create-content-upload-id-from-another-knowledge-base-rejected wisdom.create-content-upload-id-from-other-knowledge-base-rejected wisdom.update-content-upload-id-from-other-knowledge-base-rejected
Issue-Shape-Id: com.amazonaws.wisdom#WisdomService
Issue-Key: wisdom.create-content-upload-from-other-knowledge-base-rejected|run#7|AssertionError|assert (code, message) == ("ValidationException", "Invalid Upload Id"), (
Issue-Key: wisdom.create-content-upload-id-from-another-knowledge-base-rejected|run#12|AssertionError|assert got == ("ValidationException", "Invalid Upload Id"), (
Issue-Key: wisdom.create-content-upload-id-from-other-knowledge-base-rejected|run#7|AssertionError|assert got == ("ValidationException", "Invalid Upload Id"), (
Issue-Key: wisdom.update-content-upload-id-from-other-knowledge-base-rejected|run#9|AssertionError|assert got == ("ValidationException", "Invalid Upload Id"), (
Issue-Commit: 443b594ad1a5601e29898cdcbda2e6c2003e49f6

# wisdom content plane words a FOREIGN knowledge base's uploadId with "Invalid uploadId" instead of AWS's "Invalid Upload Id" (CreateContent and UpdateContent)

> _Note: this issue was identified against the code base at commit `443b594ad1a5601e29898cdcbda2e6c2003e49f6`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateContent

## Description
One net-new root cause in the Wisdom (service token `wisdom`) content-upload plane. Four behavioral checks fail on it, three through CreateContent and one through UpdateContent.

CONTEXT — this is NOT the same condition as the already-fixed issue 20261205T053727Z-wisdom-content-plane-serves-the-invalid-upload-pointer.md, and it is not a request to undo that fix. That issue was grounded in checks that supply an uploadId NO StartContentUpload ever minted (wisdom.create-content-invalid-upload-id-not-found, wisdom.update-content-unknown-upload-id-rejected-keeps-body), for which AWS's sentence is `Invalid uploadId`; the fix correctly changed that literal. What the fix ALSO did was collapse every uploadId-rejection condition onto that single sentence, including the distinct condition below, for which AWS words the refusal differently. Both wordings must coexist after the fix. Also distinct from the open wire issue 20261204T215307Z-wisdom-refusal-messages-diverge-from-aws-for-createcontent.md, whose Cause 1 is the not-a-live-pointer condition as well. Neither covers the foreign-knowledge-base condition, and the replay reported none of the four checks below as OWNED or ALREADY FILED.

Cause 1 of 1 — a live uploadId issued by ANOTHER knowledge base is refused with the wrong message sentence on CreateContent and UpdateContent.
AWS: Smithy com.amazonaws.wisdom#WisdomService (services/service-com-amazonaws-wisdom-wisdomservice/smithy-model/com-amazonaws-wisdom-wisdomservice.json). StartContentUpload POST /knowledgeBases/{knowledgeBaseId}/upload mints `uploadId` -> UploadId, @required, @length{min:1,max:1200}, scoped to the knowledge base named in the route. CreateContent POST /knowledgeBases/{knowledgeBaseId}/contents takes `uploadId` -> UploadId @required @length{min:1,max:1200}, documented as "A pointer to the uploaded asset. This value is returned by StartContentUpload"; modeled errors AccessDeniedException(403), ConflictException(409), ResourceNotFoundException(404), ServiceQuotaExceededException(402), ValidationException(400). UpdateContent POST /knowledgeBases/{knowledgeBaseId}/contents/{contentId} takes the same optional `uploadId`; modeled errors AccessDeniedException(403), PreconditionFailedException(412), ResourceNotFoundException(404), ValidationException(400). The model does not state any refusal text, so: recorded behavior only — the recorded behavior for an uploadId that IS live but was minted under a DIFFERENT knowledge base is HTTP 400, error code ValidationException, body message `Invalid Upload Id`, and nothing is stored (the other knowledge base does not list the refused content; the targeted content keeps its revisionId and its served bytes). That sentence is entirely FIXED text for this error class: no part of it comes from the request or from state — the supplied uploadId, the knowledge base ids and the content name are NOT interpolated into it. AWS therefore words TWO different conditions differently on the same member: an uploadId that is not a live pointer at all (never minted, or expired) -> `Invalid uploadId`; a live pointer belonging to another knowledge base -> `Invalid Upload Id`.
Emulator: HTTP 400 with error code ValidationException (status and error shape are correct) and body message `Invalid uploadId` for the foreign-knowledge-base condition too — the emulator serves one sentence for the whole class and so cannot express the second condition. The remaining state assertions of all four checks are not reached; only the message text diverges at the failing assertion.
Why: ValidationException carries no sub-code, so the message is the only signal distinguishing these two conditions. A client that branches on, asserts on, logs or surfaces the refusal text cannot tell "this pointer belongs to a different knowledge base — re-upload into the right one" from "this pointer is not live — call StartContentUpload again". Refresh/retry logic keyed on AWS's sentences takes the wrong branch, and suites and SDK error-mapping helpers that match AWS's exact text fail against the emulator.
Fix: the shared upload-pointer validation in this service's state, which both handlers call — it currently folds the not-found/expired check and the wrong-knowledge-base check into one `ok_or` of a single constant, so the condition that held cannot be reported. Split the foreign-knowledge-base branch out and give it AWS's `Invalid Upload Id` text while the never-minted/expired branches keep `Invalid uploadId`; then make both call sites (CreateContent's uploadId resolution and UpdateContent's) propagate whichever sentence the condition selected. The Amazon Q in Connect view of the same endpoint keeps its own copy of this constant, so audit it for the same collapse so a client cannot read a different sentence depending on which model it addressed.
Traces: wisdom.create-content-upload-from-other-knowledge-base-rejected, wisdom.create-content-upload-id-from-another-knowledge-base-rejected, wisdom.create-content-upload-id-from-other-knowledge-base-rejected, wisdom.update-content-upload-id-from-other-knowledge-base-rejected. Code citations: services/service-com-amazonaws-wisdom-wisdomservice/src/state.rs lines 2432-2451 (`live_content_upload`, the three filters funnelled into one `ok_or(MESSAGE_INVALID_UPLOAD_ID)`) and line 661 (`pub const MESSAGE_INVALID_UPLOAD_ID: &str = "Invalid uploadId";`, whose doc comment states the deliberate decision to word the whole class with ONE sentence); services/service-com-amazonaws-wisdom-wisdomservice/src/ops/create_content.rs lines 311-329 (the CreateContent call site, whose own doc comment at lines 311-318 claims "Which of those conditions held decides the sentence" — the helper does not in fact do that).

## Evidence
Behavioral suite simparity-behavioral-aws-v1 replayed against the emulator built from this checkout: 63/69 passed (91.3%), 4 mismatched, 2 errored, 0 skipped, 0 unloadable. The 2 errored checks are cloudformation__wisdom checks the report marks OWNED by 20261109T223435Z-cloudformation-wisdom-cloudformation-does-not-register-aws-wisdom.md and are not part of this issue. All 4 mismatches are the single cause below; none was reported as OWNED or ALREADY FILED.

In every one of the four checks the expected and actual HTTP status (400) and error code (ValidationException) agree; only the message literal diverges, and the emulator's literal is the one AWS reserves for a DIFFERENT condition.

1) [mismatch] wisdom.create-content-upload-from-other-knowledge-base-rejected
   check_wisdom_create_content_upload_from_other_knowledge_base_rejected.py line 81:
     assert (code, message) == ("ValidationException", "Invalid Upload Id")
   AssertionError: CreateContent with another base's uploadId gave ('ValidationException', 'Invalid uploadId')
   Scenario: two CUSTOM knowledge bases (home, other); StartContentUpload + presigned PUT into `home`; CreateContent(knowledgeBaseId=other, name=<unique>, uploadId=<home's uploadId>).
   Expected: ValidationException / "Invalid Upload Id". Actual: ValidationException / "Invalid uploadId".

2) [mismatch] wisdom.create-content-upload-id-from-another-knowledge-base-rejected
   check_wisdom_create_content_upload_id_from_another_knowledge_base_rejected.py line 108:
     assert got == ("ValidationException", "Invalid Upload Id")
   AssertionError: CreateContent in another knowledge base was refused with ('ValidationException', 'Invalid uploadId')

3) [mismatch] wisdom.create-content-upload-id-from-other-knowledge-base-rejected
   check_wisdom_create_content_upload_id_from_other_knowledge_base_rejected.py line 95:
     assert got == ("ValidationException", "Invalid Upload Id")
   AssertionError: expected ('ValidationException', 'Invalid Upload Id') for another knowledge base's upload id, got ('ValidationException', 'Invalid uploadId')

4) [mismatch] wisdom.update-content-upload-id-from-other-knowledge-base-rejected
   check_wisdom_update_content_upload_id_from_other_knowledge_base_rejected.py line 107:
     assert got == ("ValidationException", "Invalid Upload Id")
   AssertionError: expected ('ValidationException', 'Invalid Upload Id') for another knowledge base's upload id, got ('ValidationException', 'Invalid uploadId')
   Scenario: knowledge bases `home` and `elsewhere`; a content created and ACTIVE in `home`; StartContentUpload + PUT into `elsewhere`; UpdateContent(knowledgeBaseId=home, contentId=<home content>, revisionId=<current>, uploadId=<elsewhere's uploadId>). The check then asserts the content's revisionId and served bytes are unchanged, which it never reaches.

Fixed vs variable parts of the required message: "Invalid Upload Id" is 100% fixed text for the foreign-knowledge-base condition — no uploadId, knowledge base id, content id, content name, limit or timestamp appears in it. The divergence is purely that the emulator emits the sentence AWS uses for the not-a-live-pointer condition.

Emulator source evidence (this checkout):
  services/service-com-amazonaws-wisdom-wisdomservice/src/state.rs:661
    pub const MESSAGE_INVALID_UPLOAD_ID: &str = "Invalid uploadId";
    doc comment: "ONE sentence for the whole class: ... the condition that held is not read back out of the text and no call site words it differently."
  services/service-com-amazonaws-wisdom-wisdomservice/src/state.rs:2441-2451
    pub fn live_content_upload(&self, upload_id, knowledge_base_id, now) -> Result<&ContentUpload, &'static str> {
        self.content_upload(upload_id)
            .filter(|upload| !upload.has_expired(now))
            .filter(|upload| upload.knowledge_base_id == knowledge_base_id)
            .ok_or(MESSAGE_INVALID_UPLOAD_ID)
    }
    -> the knowledge-base-scoping filter and the not-found/expired filters share one error value, so the foreign-knowledge-base condition is indistinguishable in the response.
  services/service-com-amazonaws-wisdom-wisdomservice/src/ops/create_content.rs:319-329 — the CreateContent call site raises ValidationException with whatever single string the helper returned.

Model evidence (smithy_query on services/service-com-amazonaws-wisdom-wisdomservice/smithy-model/com-amazonaws-wisdom-wisdomservice.json):
  CreateContent.uploadId -> UploadId @required @length{min:1,max:1200}; errors include ValidationException httpError 400.
  UpdateContent.uploadId -> UploadId @length{min:1,max:1200}; errors include ValidationException httpError 400, PreconditionFailedException httpError 412.
  StartContentUpload POST /knowledgeBases/{knowledgeBaseId}/upload, output.uploadId -> UploadId @required — the pointer is minted under one knowledge base's route.
  Neither refusal sentence is modeled; both are taken from the recorded behavior.

## Steps to Reproduce
1. git_clone, then run_behavioral_suite() against the emulator built from this checkout.
2. CreateContent path (checks 1-3): CreateKnowledgeBase(knowledgeBaseType=CUSTOM) twice -> `home` and `other`. StartContentUpload(knowledgeBaseId=home, contentType="text/plain") and PUT the body to the presigned URL it returns. Then CreateContent(knowledgeBaseId=other, name=<unique>, uploadId=<the uploadId minted under home>). Observe ('ValidationException', 'Invalid uploadId'); AWS answers HTTP 400 ('ValidationException', 'Invalid Upload Id').
3. UpdateContent path (check 4): with `home` and `elsewhere` knowledge bases, StartContentUpload+PUT into `home`, CreateContent there, poll GetContent until ACTIVE. StartContentUpload+PUT into `elsewhere`. Then UpdateContent(knowledgeBaseId=home, contentId=<the home content>, revisionId=<its current revisionId>, uploadId=<the uploadId minted under elsewhere>). Observe ('ValidationException', 'Invalid uploadId'); AWS answers HTTP 400 ('ValidationException', 'Invalid Upload Id').
4. Regression guard — the not-a-live-pointer condition must KEEP the other sentence: CreateContent(knowledgeBaseId=<kb>, name=<unique>, uploadId="bogus-upload-<random hex>") and UpdateContent with an uploadId no StartContentUpload minted must still answer HTTP 400 ('ValidationException', 'Invalid uploadId') — the behavior already-fixed issue 20261205T053727Z-wisdom-content-plane-serves-the-invalid-upload-pointer.md established, covered by checks wisdom.create-content-invalid-upload-id-not-found and wisdom.update-content-unknown-upload-id-rejected-keeps-body. Do not re-collapse the two conditions onto one literal in either direction.
5. To confirm the fix, re-replay ALL FOUR of wisdom.create-content-upload-from-other-knowledge-base-rejected, wisdom.create-content-upload-id-from-another-knowledge-base-rejected, wisdom.create-content-upload-id-from-other-knowledge-base-rejected and wisdom.update-content-upload-id-from-other-knowledge-base-rejected, plus the two regression-guard checks in step 4, and confirm each reports HTTP 400, ValidationException and the sentence AWS words its own condition with.
