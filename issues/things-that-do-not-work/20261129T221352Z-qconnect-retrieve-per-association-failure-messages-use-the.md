Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: qconnect.retrieve-every-association-unknown-rejected-in-errors qconnect.retrieve-refused-entries-keyed-by-requested-identifier-rejected qconnect.retrieve-multi-association-reports-each-failure-in-errors qconnect.retrieve-single-association-failure-rejected
Issue-Shape-Id: com.amazonaws.qconnect#WisdomService
Issue-Key: qconnect.retrieve-every-association-unknown-rejected-in-errors|run#23|AssertionError|assert entry["message"] == _NOT_FOUND_MSG, f"refused entry message was {entry['message']!r}"
Issue-Key: qconnect.retrieve-refused-entries-keyed-by-requested-identifier-rejected|run#25|AssertionError|assert entry["message"] == _NOT_FOUND_MSG, f"refused entry message was {entry['message']!r}"
Issue-Key: qconnect.retrieve-multi-association-reports-each-failure-in-errors|run#15|AssertionError|assert reported.get(association_id) == ("RESOURCE_NOT_FOUND", _KB_NOT_SERVING), (
Issue-Key: qconnect.retrieve-single-association-failure-rejected|run#15|AssertionError|assert alone == (404, "ResourceNotFoundException", "Associated knowledge base is not active."), (
Issue-Commit: be412f6341add358241caed4ec75aa267d0ce94d

# qconnect Retrieve: per-association failure messages use the wrong fixed text (unknown association, knowledge base not active) in errors[] and in the single-association 404 (3 causes)

> _Note: this issue was identified against the code base at commit `be412f6341add358241caed4ec75aa267d0ce94d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
Retrieve

## Description
Three distinct root causes in the qconnect (Wisdom) emulator's Retrieve handler, all about the MESSAGE text of a per-association retrieval failure. The service is bootstrapped and answering (37/58 qconnect checks pass), and Retrieve itself is now implemented: the HTTP status, the RetrieveErrorCode and the errors[]/refusal SHAPE are all correct in every one of these checks — only the fixed sentence diverges. The handler deliberately reuses one sentence for both the errors[] entry and the single-association refusal (see the comment on `Failure::entry_message` / `Failure::refusal` in the handler: "the same fixed text a request that named this source ALONE is refused with"); AWS does not — it words the batch entry and the refusal differently, and it words an unknown association differently from the other reads of a missing association. Open issue 20261127T111426Z-qconnect-seven-behavioral-divergences-constraint-violations-answered-badrequestexception.md does NOT cover these: its Cause 6 is GetKnowledgeBase.ingestionStatus (it only mentions the Retrieve wording as something that cause blocked), and the four checks below are not among its trace ids.

=== Cause 1 of 3: errors[] entry for an association the assistant does not hold carries 'Assistant Association does not exist.' instead of 'Could not find the specified association.' ===
Failing checks: qconnect.retrieve-every-association-unknown-rejected-in-errors, qconnect.retrieve-refused-entries-keyed-by-requested-identifier-rejected.
AWS: Smithy model (services/service-com-amazonaws-qconnect-wisdomservice/smithy-model) — Retrieve returns 200 with `errors` (RetrieveErrorList, @length max 5) whose RetrieveError requires associationId, code (RetrieveErrorCode) and message (String, @length max 1024), documented as "A human-readable description of the retrieval failure for the assistant association"; RESOURCE_NOT_FOUND is documented as "the assistant association or its knowledge base could not be found". The model does not fix the sentence, so: recorded behavior only — a Retrieve naming an assistantAssociationId this assistant never held answers 200, keys an errors[] entry by the identifier the request sent, code 'RESOURCE_NOT_FOUND', and message 'Could not find the specified association.' That is the whole fixed text: it carries NO variable part (it does not echo the requested id). It is NOT the same sentence as the direct read of a missing association — GetAssistantAssociation on a deleted association is 404 ResourceNotFoundException 'Assistant Association does not exist.', and the emulator gets that one right.
Emulator: the entry has the right associationId and code but message 'Assistant Association does not exist.' — the GetAssistantAssociation sentence, because `Failure::entry_message` maps FailureKind::UnknownAssociation to the shared state constant `MESSAGE_ASSOCIATION_NOT_FOUND`.
Why: a client cannot tell a per-association batch refusal from a whole-resource 404 by its message, which is the only free-text diagnostic RetrieveError carries; any test, log or user-facing report that matches AWS's wording sees a sentence AWS never sends for this class.
Fix: the per-association failure wording of the Retrieve handler — FailureKind::UnknownAssociation must get its own fixed sentence instead of reusing the association-not-found constant the direct reads use.
Traces: qconnect.retrieve-every-association-unknown-rejected-in-errors, qconnect.retrieve-refused-entries-keyed-by-requested-identifier-rejected.

=== Cause 2 of 3: errors[] entry for an association whose knowledge base serves no retrieval carries 'Knowledge Base is not serving.' instead of 'Associated knowledge base does not exist or is not active.' ===
Failing check: qconnect.retrieve-multi-association-reports-each-failure-in-errors.
AWS: Smithy model as above (RESOURCE_NOT_FOUND covers "the assistant association or its knowledge base could not be found"); the sentence itself is recorded behavior only — a Retrieve spanning several associations answers 200 and reports the association whose knowledge base is not active/not indexed as code 'RESOURCE_NOT_FOUND' with message 'Associated knowledge base does not exist or is not active.' Fixed text, no variable part (it names neither the knowledge base nor the association; the entry's own associationId identifies the source).
Emulator: code 'RESOURCE_NOT_FOUND' is right, message is 'Knowledge Base is not serving.' (the handler's MESSAGE_KNOWLEDGE_BASE_NOT_SERVING constant) — different fixed text.
Why: the message is the only place the class of a per-association failure is explained; a client that distinguishes "the association is unknown" from "its knowledge base is not active" by matching AWS's wording mis-classifies the failure, and the two classes are not separable by code alone (both are RESOURCE_NOT_FOUND).
Fix: the per-association failure wording of the Retrieve handler, for FailureKind::UnindexedKnowledgeBase in the errors[] path.
Traces: qconnect.retrieve-multi-association-reports-each-failure-in-errors.

=== Cause 3 of 3: the single-association 404 for a knowledge base that is not active carries 'Knowledge Base is not serving.' instead of 'Associated knowledge base is not active.' ===
Failing check: qconnect.retrieve-single-association-failure-rejected.
AWS: Smithy model — Retrieve models ResourceNotFoundException (errorKind client, httpError 404). Recorded behavior: a Retrieve whose knowledgeSource names a SINGLE association has nothing left to answer with and is refused HTTP 404 ResourceNotFoundException with message 'Associated knowledge base is not active.' — fixed text, no variable part. Note this is NOT the sentence the same failure gets as a batch errors[] entry (Cause 2, 'Associated knowledge base does not exist or is not active.'): AWS words the refusal and the batch entry differently, so one shared constant cannot satisfy both.
Emulator: HTTP 404 and code ResourceNotFoundException are right; the message is 'Knowledge Base is not serving.', because `Failure::refusal` is built from the same `entry_message()` the errors[] entry uses.
Why: a client that keys on the refusal message to decide whether to wait for ingestion/activation versus re-create the association gets wording AWS never sends, and the emulator's own contract ("one logical failure reads alike whether it is this entry's message or the refusal's") contradicts AWS, which varies the sentence by context.
Fix: the refusal path of the Retrieve handler — the single-association refusal must carry its own fixed sentence per FailureKind rather than reusing the errors[] entry sentence. The check's remaining assertions after this one (the refused Retrieve leaves the association in place; the deleted association then reads 404 'Assistant Association does not exist.'; a Retrieve over the deleted association is refused 404 with 'Could not find Active Association of type KNOWLEDGE_BASE') were never reached, so re-replay after the fix.
Traces: qconnect.retrieve-single-association-failure-rejected.

All three live in services/service-com-amazonaws-qconnect-wisdomservice/src/ops/retrieve.rs (the Failure::entry_message / Failure::refusal mapping and the MESSAGE_* constants it reads, one of which is the shared crate::state::MESSAGE_ASSOCIATION_NOT_FOUND).

## Evidence
Suite: simparity-behavioral-aws-v1 — Total 37/63 passed; qconnect 37/58 (21 failed). Per-cause expected vs actual:

Cause 1 (unknown association in errors[]):
- expected: every errors[] entry of a Retrieve naming only unknown association ids: code 'RESOURCE_NOT_FOUND', message 'Could not find the specified association.' (HTTP 200, results == [], one entry per requested id)
  actual (qconnect.retrieve-every-association-unknown-rejected-in-errors): AssertionError: refused entry message was 'Assistant Association does not exist.'  (assert entry["message"] == "Could not find the specified association.")
  actual (qconnect.retrieve-refused-entries-keyed-by-requested-identifier-rejected): AssertionError: refused entry message was 'Assistant Association does not exist.'
  The status (200), results == [], the entry keying by the requested identifier and code 'RESOURCE_NOT_FOUND' all matched; only the message diverged.

Cause 2 (not-active knowledge base in errors[]):
- expected: reported[association_id] == ('RESOURCE_NOT_FOUND', 'Associated knowledge base does not exist or is not active.')
  actual (qconnect.retrieve-multi-association-reports-each-failure-in-errors): AssertionError: the association to the unindexed knowledge base was reported as ('RESOURCE_NOT_FOUND', 'Knowledge Base is not serving.')

Cause 3 (single-association refusal):
- expected: (404, 'ResourceNotFoundException', 'Associated knowledge base is not active.')
  actual (qconnect.retrieve-single-association-failure-rejected): AssertionError: Retrieve over only the unindexed association answered (404, 'ResourceNotFoundException', 'Knowledge Base is not serving.')
  The control step in the same check — the same association beside a second id answered 200 with both ids in errors[] — passed.

Handler evidence (services/service-com-amazonaws-qconnect-wisdomservice/src/ops/retrieve.rs): `fn entry_message()` maps FailureKind::UnknownAssociation -> crate::state::MESSAGE_ASSOCIATION_NOT_FOUND and FailureKind::UnindexedKnowledgeBase -> MESSAGE_KNOWLEDGE_BASE_NOT_SERVING (= "Knowledge Base is not serving."), and `fn refusal()` reuses `self.entry_message()` for the modeled ResourceNotFoundException.

## Steps to Reproduce
Replay the four listed checks against the booted emulator (run_behavioral_suite, or each check individually). Minimal reproduction:

Setup: CreateAssistant(type='AGENT'); CreateKnowledgeBase(knowledgeBaseType='CUSTOM'); poll GetKnowledgeBase until status == 'ACTIVE'; CreateAssistantAssociation(assistantId, associationType='KNOWLEDGE_BASE', association={'knowledgeBaseId': kb}) — the knowledge base holds no ingested content, so it serves no retrieval.

Cause 1: Retrieve(assistantId, retrievalQuery='<any question>', retrievalConfiguration={'knowledgeSource': {'assistantAssociationIds': [str(uuid4()), str(uuid4())]}}) -> HTTP 200, results == [], two errors[] entries keyed by the two sent ids with code 'RESOURCE_NOT_FOUND' and message 'Assistant Association does not exist.' instead of 'Could not find the specified association.'

Cause 2: Retrieve(..., assistantAssociationIds=[<the live association id>, str(uuid4())]) -> 200 with two errors[] entries; the entry for the live association reads ('RESOURCE_NOT_FOUND', 'Knowledge Base is not serving.') instead of ('RESOURCE_NOT_FOUND', 'Associated knowledge base does not exist or is not active.').

Cause 3: Retrieve(..., assistantAssociationIds=[<the live association id>]) alone -> 404 ResourceNotFoundException with message 'Knowledge Base is not serving.' instead of 'Associated knowledge base is not active.' Then DeleteAssistantAssociation and repeat the single-association Retrieve to check the deleted-association refusal ('Could not find Active Association of type KNOWLEDGE_BASE'), which this check never reached.
