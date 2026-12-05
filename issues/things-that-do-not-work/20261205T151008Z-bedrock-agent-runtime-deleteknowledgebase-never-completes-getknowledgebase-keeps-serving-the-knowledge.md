Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: bedrock-agent-runtime.get-document-content-media-id-with-extracted-format-rejected
Issue-Shape-Id: com.amazonaws.bedrockagentruntime#AmazonBedrockAgentRunTimeService
Issue-Key: bedrock-agent-runtime.get-document-content-media-id-with-extracted-format-rejected|_gone#22|AssertionError|raise AssertionError(f"knowledge base still present {budget_s:.0f} s after its delete")
Issue-Commit: 6c25c05a28fd5ead79d1b728bec8c2fc8ae3249e

# DeleteKnowledgeBase never completes: GetKnowledgeBase keeps serving the knowledge base after its delete, so the deleted-KB refusal is unreachable

> _Note: this issue was identified against the code base at commit `6c25c05a28fd5ead79d1b728bec8c2fc8ae3249e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DeleteKnowledgeBase

## Description
Cause 1 of 1: a knowledge base that has been deleted stays readable, so its deletion never settles and the data-plane not-found refusal for a deleted knowledge base can never be observed. Failing check: bedrock-agent-runtime.get-document-content-media-id-with-extracted-format-rejected.

AWS: DeleteKnowledgeBase is modelled DELETE /knowledgebases/{knowledgeBaseId} with HTTP 202 and a required output member `status` of KnowledgeBaseStatus (Smithy: com.amazonaws.bedrockagent#KnowledgeBaseStatus = CREATING | ACTIVE | DELETING | UPDATING | FAILED | DELETE_UNSUCCESSFUL | UPDATE_UNSUCCESSFUL); the call is accepted, the knowledge base moves to DELETING and is then retired, after which GetKnowledgeBase (GET /knowledgebases/{knowledgeBaseId}, modelled errors include ResourceNotFoundException @httpError 404) answers 404 ResourceNotFoundException for that id. Recorded behavior only for the data plane: once the knowledge base is gone, bedrock-agent-runtime GetDocumentContent for a document that lived in it answers ResourceNotFoundException with the message `Knowledge Base with id <knowledgeBaseId> does not exist` — the fixed text is `Knowledge Base with id ` ... ` does not exist`, and the only variable part is the knowledgeBaseId taken from the request.

Emulator: after DeleteDataSource and DeleteKnowledgeBase both returned successfully for the knowledge base the check had just created and ingested a document into, GetKnowledgeBase for the same id kept answering 200 with the knowledge base body instead of ever becoming 404 ResourceNotFoundException. The check's deletion poll (GetKnowledgeBase until ResourceNotFoundException) therefore never observed completion and ran out of its wait budget: `AssertionError: knowledge base still present 1 s after its delete`. Because the knowledge base is still present, the final step the check exists to assert — GetDocumentContent on the deleted knowledge base refusing with ResourceNotFoundException `Knowledge Base with id <kb> does not exist` — is unreachable in the emulator. Note the emulator has no real background teardown to simulate, so a deleted knowledge base must be not-found as soon as (or very shortly after) the accepted delete returns; here it is not.

Why: a client that deletes a knowledge base and then waits for GetKnowledgeBase to answer ResourceNotFoundException (the standard delete waiter) never terminates against this emulator, and stale knowledge bases keep serving control-plane reads and document content that should already be gone. Teardown in test harnesses and in CloudFormation-style delete flows hangs rather than converging, and the deleted-resource refusal clients handle (404 ResourceNotFoundException) is never produced.

Fix: the DeleteKnowledgeBase handler and the bedrock-agent knowledge-base state it mutates — an accepted delete must retire the knowledge base (and its data sources and ingested documents) from the store so that GetKnowledgeBase answers 404 ResourceNotFoundException, and the bedrock-agent-runtime GetDocumentContent handler must answer ResourceNotFoundException with AWS's wording `Knowledge Base with id <knowledgeBaseId> does not exist` for a knowledge base that is gone.

Traces: bedrock-agent-runtime.get-document-content-media-id-with-extracted-format-rejected (mismatch at the post-delete GetKnowledgeBase poll).

## Evidence
Check bedrock-agent-runtime.get-document-content-media-id-with-extracted-format-rejected.

Expected (AWS): DeleteKnowledgeBase accepted (202, status DELETING) -> GetKnowledgeBase for that id eventually answers 404 ResourceNotFoundException -> bedrock-agent-runtime GetDocumentContent(outputFormat=RAW) for a document of that knowledge base answers ResourceNotFoundException, message `Knowledge Base with id <knowledgeBaseId> does not exist`.

Actual (emulator): DeleteDataSource and DeleteKnowledgeBase both returned, then GetKnowledgeBase for the same knowledgeBaseId kept answering 200 with the knowledge base; the poll loop never saw ResourceNotFoundException and failed with:

  File "check_bedrock_agent_runtime_get_document_content_media_id_with_extracted_format_rejected.py", line 76, in run
    _gone(agent, kb_id, _budget(ctx, _KB_GONE_WAIT_S, 60.0))
  File "...", line 267/293, in _gone
    raise AssertionError(f"knowledge base still present {budget_s:.0f} s after its delete")
  AssertionError: knowledge base still present 1 s after its delete

Everything before the delete passed (RAW content, documentContentLength, EXTRACTED application/json, both ValidationException refusals), so only the post-delete lifecycle diverges. Smithy support: DeleteKnowledgeBase http 202 + required `status` (KnowledgeBaseStatus includes DELETING); GetKnowledgeBase models ResourceNotFoundException @httpError 404.

## Steps to Reproduce
1. bedrock-agent: CreateKnowledgeBase, CreateDataSource, ingest an inline document and wait until the document reads INDEXED.
2. bedrock-agent-runtime: GetDocumentContent for the document (RAW) and confirm it is served.
3. bedrock-agent: DeleteDataSource(knowledgeBaseId, dataSourceId) then DeleteKnowledgeBase(knowledgeBaseId).
4. Poll bedrock-agent GetKnowledgeBase(knowledgeBaseId): AWS converges on 404 ResourceNotFoundException; the emulator keeps answering 200 with the knowledge base, so the poll never completes.
5. Call bedrock-agent-runtime GetDocumentContent(knowledgeBaseId, dataSourceId, documentId, outputFormat='RAW'): AWS answers ResourceNotFoundException `Knowledge Base with id <knowledgeBaseId> does not exist`; in the emulator the knowledge base is still present so this refusal is never produced.
