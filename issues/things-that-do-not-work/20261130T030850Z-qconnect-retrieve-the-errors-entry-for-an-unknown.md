Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: qconnect.retrieve-unknown-association-refused-beside-answered-one
Issue-Shape-Id: com.amazonaws.qconnect#WisdomService
Issue-Key: qconnect.retrieve-unknown-association-refused-beside-answered-one|run#33|AssertionError|assert refused["message"] == _NOT_FOUND_MSG, f"refused entry message was {refused['message']!r}"
Issue-Commit: c24d5617eedc154e3456e4cb89c9f07d59e94c4b

# qconnect Retrieve: the errors[] entry for an unknown association beside an answered one carries 'Assistant Association does not exist.' instead of 'Could not find the specified association.'

> _Note: this issue was identified against the code base at commit `c24d5617eedc154e3456e4cb89c9f07d59e94c4b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
Retrieve

## Description
One root cause, grounded in the one surviving failing check of this sweep. Open issue 20261129T221352Z-qconnect-retrieve-per-association-failure-messages-use-the.md describes the SAME per-association wording defect in its Cause 1, but it does NOT carry this check's replay key (its Issue-Trace-Ids are retrieve-every-association-unknown-rejected-in-errors, retrieve-refused-entries-keyed-by-requested-identifier-rejected, retrieve-multi-association-reports-each-failure-in-errors, retrieve-single-association-failure-rejected) and the suite did not mark this check as owned by it, so it is filed here and must be re-replayed alongside it.

Cause 1 of 1: a Retrieve whose knowledgeSource mixes one live, serving assistant association with one association id the assistant has never held answers 200 and refuses only the unknown entry in errors[], but the entry's message is the whole-resource 404 sentence rather than the per-association batch sentence.
Failing check: qconnect.retrieve-unknown-association-refused-beside-answered-one.

AWS: Smithy (services/service-com-amazonaws-qconnect-wisdomservice/smithy-model/com-amazonaws-qconnect-wisdomservice.json) — Retrieve answers 200 and carries `errors` (RetrieveErrorList) of RetrieveError{associationId (Uuid, required), code (RetrieveErrorCode, required), message (String, @length max 1024, required, documented "A human-readable description of the retrieval failure for the assistant association")}; RetrieveError itself is documented "An error returned for a single assistant association whose knowledge base retrieval failed during a Retrieve operation. The overall operation still succeeds and returns the results from the associations that were queried successfully." RetrieveErrorCode RESOURCE_NOT_FOUND is documented "the assistant association or its knowledge base could not be found". The model does not fix the sentence, so for the text: recorded behavior only — an association id the assistant does not hold produces, beside the answered association's result, exactly one errors[] entry keyed by the identifier the request sent, code 'RESOURCE_NOT_FOUND', and message 'Could not find the specified association.' That string is entirely FIXED TEXT: this message class has no variable part (it does not echo the requested id, the assistant id or the knowledge base id — the entry's own associationId member identifies the source). It is deliberately NOT the sentence a direct read of a missing association gets: GetAssistantAssociation on an id the assistant does not hold is 404 ResourceNotFoundException 'Assistant Association does not exist.', and the emulator gets that one right.

Emulator: the mixed Retrieve answers 200, the live association's result row is correct ((associationId, 'KNOWLEDGE_BASE', the uploaded passage)), errors[] has exactly one entry, it is keyed by the unknown id, and its code is 'RESOURCE_NOT_FOUND' — all correct. Only the message diverges: 'Assistant Association does not exist.' (the GetAssistantAssociation whole-resource sentence, i.e. the shared crate::state::MESSAGE_ASSOCIATION_NOT_FOUND constant) instead of 'Could not find the specified association.'

Why: message is the only free-text diagnostic RetrieveError carries, and both per-association not-found classes share code RESOURCE_NOT_FOUND, so wording is the only way to separate them. A client that matches AWS's wording to tell a per-association batch refusal (retry just that source, or drop it from the knowledge source list) from a whole-resource 404 (the association itself is gone — re-create it) mis-classifies the failure, and any assertion, log scrape or user-facing report keyed on AWS's sentence sees text AWS never sends for this class. Worse, because the emulator reuses the whole-resource sentence, a partial-batch refusal is indistinguishable from a hard 404 on the association.

Fix: the per-association failure wording of the Retrieve handler — the FailureKind::UnknownAssociation arm of the errors[] message mapping must carry its own fixed sentence for the batch-entry context instead of reusing the association-not-found constant the direct reads (GetAssistantAssociation, DeleteAssistantAssociation) use. The mapping is a single shared constant today, which is why the defect reproduces whether the unknown id is alone in the knowledge source or sits beside a live, answering association.

Traces: qconnect.retrieve-unknown-association-refused-beside-answered-one (the mixed live+unknown case; see also the two all-unknown checks listed in the open issue above, which are the same mapping reached with no answered row).

## Evidence
Suite: simparity-behavioral-aws-v1 — Total 44/63 passed (69.8%); qconnect 44/58 (14 failed). All other qconnect/cloudformation__qconnect failures in this run were marked ALREADY FILED (unimplemented SendMessage, StartImportJob) or OWNED by an existing open issue; this check was the only unowned survivor.

[mismatch] qconnect.retrieve-unknown-association-refused-beside-answered-one
  File "check_qconnect_retrieve_unknown_association_refused_beside_answered_one.py", line 171, in run
    assert refused["message"] == _NOT_FOUND_MSG, f"refused entry message was {refused['message']!r}"
  AssertionError: refused entry message was 'Assistant Association does not exist.'

Expected vs actual for the errors[0] entry of Retrieve(assistantId, retrievalQuery=<question>, retrievalConfiguration={'knowledgeSource': {'assistantAssociationIds': [<live association>, <uuid4 never associated>]}}):
  expected: HTTP 200; results == [(<live association>, 'KNOWLEDGE_BASE', <uploaded passage>)]; len(errors) == 1; errors[0].associationId == <the unknown uuid4 as sent>; errors[0].code == 'RESOURCE_NOT_FOUND'; errors[0].message == 'Could not find the specified association.'
  actual:   HTTP 200; results, len(errors) == 1, errors[0].associationId and errors[0].code ALL matched; errors[0].message == 'Assistant Association does not exist.'

Message breakdown: 'Could not find the specified association.' is 100% fixed text for this error class — there is no variable part to fill from the request or from emulator state. The emulator's 'Assistant Association does not exist.' is likewise fixed text, but it is the text of a DIFFERENT error class (the GetAssistantAssociation / DeleteAssistantAssociation 404 ResourceNotFoundException), which the same check's control steps confirm the emulator words correctly elsewhere.

The check's earlier positive control passed: the live association retrieved ALONE answered exactly the uploaded passage with no errors[], so ingestion, retrieval and the result-row shape are all correct and the divergence is isolated to the refused entry's fixed sentence.

Handler evidence: the errors[]-entry message mapping in services/service-com-amazonaws-qconnect-wisdomservice/src/ops/retrieve.rs maps the unknown-association failure kind to the shared crate::state::MESSAGE_ASSOCIATION_NOT_FOUND ("Assistant Association does not exist.") used by the whole-resource reads.

## Steps to Reproduce
Boot the emulator and replay qconnect.retrieve-unknown-association-refused-beside-answered-one (run_behavioral_suite, or the check alone). Minimal reproduction against the booted emulator:

1. CreateAssistant(name=<unique>, type='AGENT') -> assistantId.
2. CreateKnowledgeBase(name=<unique>, knowledgeBaseType='CUSTOM', vectorIngestionConfiguration={'chunkingConfiguration': {'chunkingStrategy': 'NONE'}}) -> knowledgeBaseId; poll GetKnowledgeBase until status == 'ACTIVE'.
3. StartContentUpload(knowledgeBaseId, contentType='text/plain'); PUT a one-sentence passage to the returned url with headersToInclude; CreateContent(knowledgeBaseId, name=<unique>, uploadId) -> contentId.
4. CreateAssistantAssociation(assistantId, associationType='KNOWLEDGE_BASE', association={'knowledgeBaseId': knowledgeBaseId}) -> assistantAssociationId; poll GetKnowledgeBase until ingestionStatus == 'SYNC_SUCCESS'.
5. Positive control: Retrieve(assistantId, retrievalQuery=<a question the passage answers>, retrievalConfiguration={'knowledgeSource': {'assistantAssociationIds': [assistantAssociationId]}}) -> 200, results == [the passage], no errors[]. (This passes today.)
6. The divergence: Retrieve(assistantId, retrievalQuery=<same question>, retrievalConfiguration={'knowledgeSource': {'assistantAssociationIds': [assistantAssociationId, str(uuid.uuid4())]}}).

Observed: 200 with the live association's result row correct and exactly one errors[] entry keyed by the unknown uuid with code 'RESOURCE_NOT_FOUND', but message 'Assistant Association does not exist.'
Expected: that entry's message is 'Could not find the specified association.'

Contrast step (already correct, do not change it): GetAssistantAssociation(assistantId, assistantAssociationId=str(uuid.uuid4())) -> 404 ResourceNotFoundException 'Assistant Association does not exist.' The fix must leave this sentence in place while giving the Retrieve errors[] entry its own text.
