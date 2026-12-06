Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: textract.analyze-document-forms-extracts-key-value-pairs textract.analyze-document-deleted-s3-version-rejected textract.analyze-document-two-page-pdf-rejected
Issue-Shape-Id: com.amazonaws.textract#Textract
Issue-Key: textract.analyze-document-forms-extracts-key-value-pairs|run#18|AssertionError|assert "JOHN" in linked_value_text and "SMITH" in linked_value_text, (
Issue-Key: textract.analyze-document-deleted-s3-version-rejected|run#19|AssertionError|assert "BIRCH" in current and "WALNUT" not in current, f"current version read as {current!r}"
Issue-Key: textract.analyze-document-two-page-pdf-rejected|run#28|AssertionError|assert "SLATE" in by_page.get(1, set()) and "GRANITE" in by_page.get(2, set()), (
Issue-Commit: 056ebafdb97f0cc7c2e8b38acc9b8adeb109281c

# Textract AnalyzeDocument/GetDocumentAnalysis still misread the submitted page: WORD text substitutes and inserts characters that were never drawn, and a drawn word on page 2 of an async PDF job is split into fragments with characters dropped

> _Note: this issue was identified against the code base at commit `056ebafdb97f0cc7c2e8b38acc9b8adeb109281c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AnalyzeDocument

## Description
This issue carries TWO root causes, grounded in 3 failing checks of the simparity-behavioral-aws-v1 behavioral suite. Both are HTTP 200 responses whose recognised text does not describe the submitted document; neither is a refusal, so neither reopens a refusal-fixing issue.

Related issues that do NOT cover these causes: 20261203T053155Z-textract-glyph-recognition-is-wrong-on-every-analyzedocument.md is marked FIXED and its fix did not resolve these three checks (they still fail, and the suite does not mark them OWNED); 20261205T165610Z-textract-synchronous-two-page-pdf-refusal-returns-documenttoolargeexception.md (open) covers only the synchronous two-page refusal assertion of analyze-document-two-page-pdf-rejected, which now PASSES — the check proceeds past it and fails later, on the asynchronous page-2 text; 20261205T030258Z-textract-detectdocumenttext-s3object-source-misclassifies-a-drawn-glyph.md (open) carries DetectDocumentText only; 20261204T144518Z (async GetDocumentTextDetection), 20261202T063922Z (image-only PDF) and 20261030T113700Z (DetectDocumentText positive control) carry other checks.

--- Cause 1 of 2: AnalyzeDocument WORD text substitutes a lookalike character for a drawn glyph and inserts a character that was never drawn. Failing checks: textract.analyze-document-forms-extracts-key-value-pairs, textract.analyze-document-deleted-s3-version-rejected.

AWS: Smithy (services/service-com-amazonaws-textract-textract/smithy-model/com-amazonaws-textract-textract.json). AnalyzeDocument input {Document required, FeatureTypes required, HumanLoopConfig, QueriesConfig, AdaptersConfig}; output {DocumentMetadata, Blocks: BlockList, HumanLoopActivationOutput, AnalyzeDocumentModelVersion}. Block$Text is documented as "The word or line of text that's recognized by Amazon Textract." The requirement is general and independent of any one rendering: for a legible raster page drawing ASCII words, each WORD block's Text carries exactly the characters drawn — no substituted lookalike, none inserted, none dropped — and this must hold identically for the inline Document$Bytes source and the Document$S3Object source (including a version-pinned S3 read), since both are the same documented document source read by the same service. With FeatureTypes=[FORMS] the KEY_VALUE_SET block tagged VALUE, reached from the KEY block's VALUE relationship, parents the WORD blocks of the value actually drawn next to the key, so the value text of a page drawing "Name: John Smith" is the drawn "JOHN SMITH".

Emulator: HTTP 200 with structurally valid Blocks, correct DocumentMetadata and correct KEY/VALUE relationship structure, but the recognised characters diverge. (a) FORMS, inline Document.Bytes, page drawing "Name: John Smith" / "Date: 01/02/2024": the NAME key's VALUE relationship resolves to 'JOHN SMILH' — the drawn 'T' of SMITH reported as 'L'. (b) TABLES, Document.S3Object on a versioned bucket, page drawing the single word "BIRCH": the WORD set reads {'DIRCJH'} — the drawn leading 'B' reported as 'D' and a 'J' inserted that the page does not contain. Both values are this run's examples only; the defect is per-mark classification in the shared recogniser and reproduces for any ASCII string rendered the same way. The surrounding behaviour of both checks is correct: segmentation into one word, the KEY/VALUE entity typing and relationships, DocumentMetadata, and (in the version check) the preceding S3 version bookkeeping.

Why: a client calls AnalyzeDocument to read a document and gets a 200 whose shape passes validation while the recognised string contains characters the page does not contain. Field lookup, keyword matching, form-value extraction, redaction and comparison against an expected value then all run on text the document does not have, and nothing in the response signals it — the block Confidence does not mark the substituted or inserted mark as doubtful, and the LINE text is assembled from the same misclassified marks so the drawn string is unrecoverable. In the versioned-read check it additionally defeats the whole point of version pinning: a caller cannot tell a wrong version from a misread one, because neither the current-version word nor the pinned-version word reads back as drawn.

Fix: the per-mark glyph classification of the shared OCR module that the AnalyzeDocument handler reaches when it derives PAGE/LINE/WORD blocks (the module behind the handler's document-read and block-derivation steps), not the handler's own validation, serialization or source resolution — those are correct here. A drawn glyph must resolve to the character drawn ('T' must not classify as 'L', 'B' must not classify as 'D') and no mark may emit an extra character.

Traces: textract.analyze-document-forms-extracts-key-value-pairs (AssertionError: the NAME key's VALUE relationship did not resolve to the rendered value, got 'JOHN SMILH'); textract.analyze-document-deleted-s3-version-rejected (AssertionError: current version read as {'DIRCJH'}).

--- Cause 2 of 2: on the asynchronous StartDocumentAnalysis/GetDocumentAnalysis path, a drawn word on page 2 of a multi-page PDF is split into several WORD blocks with characters dropped. Failing check: textract.analyze-document-two-page-pdf-rejected.

AWS: Smithy (same model). StartDocumentAnalysis returns a JobId; GetDocumentAnalysis output {DocumentMetadata, JobStatus, NextToken, Blocks: BlockList, Warnings, StatusMessage, AnalyzeDocumentModelVersion}. Block$Text is "The word or line of text that's recognized by Amazon Textract."; Block$Page is the 1-based page the block was detected on. The requirement: once the job reaches SUCCEEDED, the Blocks of every page describe that page — a single drawn word on page N yields one WORD block on Page N whose Text is exactly the drawn characters, with the same fidelity as the synchronous path gives page 1 of the same file.

Emulator: the job reaches SUCCEEDED with DocumentMetadata.Pages == 2 and page 1 reads correctly ({'SLATE'}), but page 2 of the same two-page PDF — drawing the single word "GRANITE" — comes back as two WORD blocks reading {'G', 'ITE'}: the drawn word is fragmented and the characters 'RAN' are dropped entirely, so 'GRANITE' appears nowhere in the response. The synchronous read of the one-page PDF built from the same first sheet is exact, so page 1 rendering/segmentation works while the second page's marks are partly lost. Values are this run's examples; the defect is the async multi-page read path's word segmentation and mark recovery, not this particular caption.

Why: a client that submits a multi-page document asynchronously and indexes or searches the returned Blocks silently loses text that is on the page — a page whose only word is dropped looks like a blank or near-blank page. Because page 1 is exact, a caller sanity-checking the first page sees a healthy job and trusts the rest, and SUCCEEDED with no Warnings asserts the document was fully analysed.

Fix: the multi-page rasterisation and word-segmentation step the asynchronous document-analysis job runs when it derives Blocks for pages after the first (the job's page-iteration/document-read component and the shared OCR word segmentation it calls), not the StartDocumentAnalysis/GetDocumentAnalysis handlers' job bookkeeping, pagination or metadata — JobId shape, JobStatus, DocumentMetadata.Pages == 2 and Page tagging are all correct.

Traces: textract.analyze-document-two-page-pdf-rejected (AssertionError: words by page {1: {'SLATE'}, 2: {'ITE', 'G'}}, expected SLATE on page 1 and GRANITE on page 2).

## Evidence
Suite simparity-behavioral-aws-v1 replayed against the emulator booted from this checkout: 33/39 passed (84.6%), 4 mismatched, 2 errored, 0 skipped, 0 unloadable; bootstrap_signal false (the emulator was serving). Per-service: textract 32/36 (89%, 4 failed); cloudformation__textract 0/2 (both OWNED by 20261109T200548Z-cloudformation-textract-aws-textract-adapter-is-not-a.md, skipped); iam__s3__sns__sqs__textract 1/1 passed. Of the four textract failures, textract.detect-document-text-missing-s3-key-rejected is OWNED by 20261205T030258Z and was skipped; the three below are not owned and not ALREADY FILED.

[mismatch] textract.analyze-document-forms-extracts-key-value-pairs
  Call: textract.analyze_document(Document={'Bytes': <PNG drawing the lines "Name: John Smith" and "Date: 01/02/2024">}, FeatureTypes=['FORMS']).
  Passed: KEY_VALUE_SET blocks present, a block tagged KEY, a block tagged VALUE, and a KEY whose child words contain 'NAME'.
  Expected: the NAME key's VALUE relationship resolves to child WORD text containing 'JOHN' and 'SMITH'.
  Actual: 'JOHN SMILH' — the drawn 'T' of SMITH reported as 'L'.
  AssertionError: the NAME key's VALUE relationship did not resolve to the rendered value, got 'JOHN SMILH'
  HTTP 200; no error code involved. Fixed text of the assertion is the harness's; the diverging value is the recognised WORD text.

[mismatch] textract.analyze-document-deleted-s3-version-rejected
  Calls: s3.create_bucket + put_bucket_tagging + put_bucket_versioning(Enabled); put_object(Key='forms/intake.png', Body=PNG drawing 'WALNUT') then put_object(same key, PNG drawing 'BIRCH') — both version ids well formed and distinct (passed); textract.analyze_document(Document={'S3Object': {'Bucket': b, 'Name': 'forms/intake.png'}}, FeatureTypes=['TABLES']) with no Version, i.e. the current version.
  Expected: the WORD texts contain 'BIRCH' and not 'WALNUT'.
  Actual: {'DIRCJH'} — drawn 'B' reported as 'D' and an extra 'J' inserted; 'BIRCH' appears nowhere.
  AssertionError: current version read as {'DIRCJH'}
  HTTP 200. The check never reaches its later assertions (version-pinned read, InvalidS3ObjectException with the fixed-text message 'Unable to get object metadata from S3. Check object key, region and/or access permissions.' for a permanently deleted version), so those remain unverified.

[mismatch] textract.analyze-document-two-page-pdf-rejected
  Calls: analyze_document(Document={'Bytes': one-page PDF of the 'SLATE' sheet}, FeatureTypes=['TABLES']) -> PASSED (Pages == 1, 'SLATE' among WORD texts); analyze_document on the two-page PDF -> PASSED, refused with ('UnsupportedDocumentException', 'Request has unsupported document format') exactly as AWS specifies (fixed text, no variable part); put_object(Key='two-page.pdf', ContentType='application/pdf'); start_document_analysis(DocumentLocation={'S3Object': {...}}, FeatureTypes=['TABLES']) -> PASSED (JobId matches [a-zA-Z0-9_-]{1,64}); get_document_analysis polled to a terminal status -> PASSED (JobStatus 'SUCCEEDED', DocumentMetadata.Pages == 2).
  Expected: WORD texts grouped by Block.Page contain 'SLATE' on page 1 and 'GRANITE' on page 2.
  Actual: {1: {'SLATE'}, 2: {'ITE', 'G'}} — page 2's single drawn word fragmented into two WORD blocks with 'RAN' dropped.
  AssertionError: words by page {1: {'SLATE'}, 2: {'ITE', 'G'}}, expected SLATE on page 1 and GRANITE on page 2
  HTTP 200 on every call; the synchronous refusal that an open issue (20261205T165610Z) reported now matches AWS, so that assertion is no longer the failure point.

## Steps to Reproduce
1. Build and boot the emulator from this checkout and replay the simparity-behavioral-aws-v1 behavioral suite (textract group).
2. Cause 1a — run textract.analyze-document-forms-extracts-key-value-pairs: it renders a PNG drawing "Name: John Smith" / "Date: 01/02/2024" and calls AnalyzeDocument with Document.Bytes and FeatureTypes=['FORMS'], then follows the NAME KEY_VALUE_SET block's VALUE relationship to the value block's child WORDs. Observe 'JOHN SMILH' instead of 'JOHN SMITH' (HTTP 200).
3. Cause 1b — run textract.analyze-document-deleted-s3-version-rejected: it creates a versioned bucket, PUTs a PNG drawing 'WALNUT' then one drawing 'BIRCH' at forms/intake.png, and calls AnalyzeDocument with Document.S3Object and no Version. Observe the WORD set {'DIRCJH'} instead of containing 'BIRCH' (HTTP 200).
4. Render other ASCII strings through both document sources to confirm the substitution/insertion is in the shared recogniser's per-mark classification and not tied to these words.
5. Cause 2 — run textract.analyze-document-two-page-pdf-rejected: it builds a two-page letter-size PDF whose pages draw 'SLATE' and 'GRANITE', confirms the synchronous call is refused with UnsupportedDocumentException ('Request has unsupported document format'), uploads the PDF, calls StartDocumentAnalysis with FeatureTypes=['TABLES'] and polls GetDocumentAnalysis to SUCCEEDED (Pages == 2). Group the WORD blocks by Block.Page and observe {1: {'SLATE'}, 2: {'G', 'ITE'}} — page 2's word is split and 'RAN' is lost.
6. Vary the page-2 caption and page count to confirm the fragmentation/character loss affects pages after the first on the asynchronous multi-page path while page 1 reads exactly.
7. After the fix, re-replay all three checks; each must pass end to end, including the later assertions of the version check (version-pinned read and the InvalidS3ObjectException refusal for a deleted version) that are currently never reached.
