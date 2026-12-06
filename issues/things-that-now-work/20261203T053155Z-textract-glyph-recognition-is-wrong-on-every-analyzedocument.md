Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: textract.analyze-document-deleted-s3-version-rejected textract.analyze-document-forms-extracts-key-value-pairs textract.analyze-document-two-page-pdf-rejected
Issue-Shape-Id: com.amazonaws.textract#Textract
Issue-Key: textract.analyze-document-deleted-s3-version-rejected|run#19|AssertionError|assert "BIRCH" in current and "WALNUT" not in current, f"current version read as {current!r}"
Issue-Key: textract.analyze-document-forms-extracts-key-value-pairs|run#18|AssertionError|assert "JOHN" in linked_value_text and "SMITH" in linked_value_text, (
Issue-Key: textract.analyze-document-two-page-pdf-rejected|run#28|AssertionError|assert "SLATE" in by_page.get(1, set()) and "GRANITE" in by_page.get(2, set()), (
Issue-Commit: b65ee2b588659e6447ff540db186ed241cd2b4c1

# Textract glyph recognition is wrong on every AnalyzeDocument document source: drawn words come back with characters that were never drawn and with spurious word breaks (inline Bytes, versioned S3Object, and rasterized PDF pages)

> _Note: this issue was identified against the code base at commit `b65ee2b588659e6447ff540db186ed241cd2b4c1`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AnalyzeDocument

## Description
This issue carries ONE root cause, grounded in 3 failing checks that all exercise the same shared recogniser through three different document sources. A fixer must make all three checks pass before submitting; fixing one source path does not close this issue, because the three checks differ only in how the page reaches the recogniser.

Cause 1 of 1: the shared OCR recogniser that backs the AnalyzeDocument / StartDocumentAnalysis block derivation reports characters that were not drawn on the submitted page, and splits a single drawn word into two WORD blocks (and in one case fuses/truncates one). Failing checks: textract.analyze-document-deleted-s3-version-rejected, textract.analyze-document-forms-extracts-key-value-pairs, textract.analyze-document-two-page-pdf-rejected.

AWS: Smithy (services/service-com-amazonaws-textract-textract/smithy-model/com-amazonaws-textract-textract.json). AnalyzeDocument input {Document required, FeatureTypes required, HumanLoopConfig, QueriesConfig, AdaptersConfig}, output {DocumentMetadata, Blocks: BlockList, HumanLoopActivationOutput, AnalyzeDocumentModelVersion}; GetDocumentAnalysis output {DocumentMetadata, JobStatus, NextToken, Blocks, Warnings, StatusMessage, AnalyzeDocumentModelVersion}. Block$Text is documented as "The word or line of text that's recognized by Amazon Textract." AnalyzeDocument's own documentation states "Lines and words of text. A LINE Block object contains one or more WORD Block objects. All lines and words that are detected in the document are returned". The requirement is general and independent of any one rendering: for a legible raster page that draws ASCII words, the WORD blocks AWS returns carry exactly the characters drawn — no substituted lookalike, no character inserted, no character dropped — and a drawn word with no intervening whitespace stays ONE WORD block, while a run of whitespace between two drawn words becomes a WORD-block boundary. Nothing here is a refusal: all three calls are HTTP 200 (the async job reaches JobStatus SUCCEEDED and the correct DocumentMetadata.Pages); only the content of Block$Text diverges. The three sources — Document$Bytes, Document$S3Object (optionally pinned with Document$S3Object$Version), and DocumentLocation$S3Object read asynchronously via StartDocumentAnalysis/GetDocumentAnalysis — are the same documented document source, so all three must read the same pixels the same way.

Emulator: HTTP 200 with structurally valid Blocks on all three paths, but the recognised text contains characters that were never on the page and word boundaries the page does not have. The three observed shapes of the same defect (values are this run's examples only; the defect reproduces for any ASCII string rendered the same way):
  (a) Versioned S3Object source — a PNG drawing the single word 'BIRCH' came back as the two WORD blocks {'JH', 'DIRC'}: the word was split in two, 'B' and 'R' were dropped/merged into glyphs that were not drawn, and no WORD carries the drawn string. AssertionError: current version read as {'JH', 'DIRC'}.
  (b) Inline Bytes source with FeatureTypes=[FORMS] — a PNG drawing 'Name: John Smith' / 'Date: 01/02/2024' produced correct KEY_VALUE_SET structure (a KEY block whose child words read 'NAME', with a VALUE relationship resolving to a VALUE block), but the VALUE block's child words read 'JOHN SMILH': the drawn 'T' of SMITH was reported as 'L'. AssertionError: the NAME key's VALUE relationship did not resolve to the rendered value, got 'JOHN SMILH'. The FORMS linkage itself is correct — only the glyphs are wrong.
  (c) Rasterized PDF pages read asynchronously — a two-page PDF drawing 'SLATE' on page 1 and 'GRANITE' on page 2 produced, per Block$Page, {1: {'SLATE'}, 2: {'ITE', 'GFI/!i'}}: page 1 read exactly, page 2's single drawn word split into two WORD blocks of which neither is 'GRANITE', with the punctuation characters '/' and '!' and a lowercase 'i' reported for glyphs that were drawn as uppercase letters. AssertionError: words by page {1: {'SLATE'}, 2: {'ITE', 'GFI/!i'}}, expected SLATE on page 1 and GRANITE on page 2.
That page 1 of the same PDF, and 'NAME' in (b), read correctly shows the defect is per-mark classification and per-gap segmentation, not a whole-page failure to decode.

Why: a client calls AnalyzeDocument (or the asynchronous analysis) to read a document and gets a 200 whose shape passes its own validation while the strings inside it contain characters the page does not contain and a word count that does not match the page. Every downstream behaviour — keyword matching, field lookup, form-value extraction, redaction, indexing, splitting a LINE into words — then runs on text the document does not have, and nothing in the response signals it. Because word breaks are invented as well, a caller cannot recover by re-tokenising the LINE text. In (b) the damage is worse than a bad LINE string: the FORMS value a client reads for the 'Name' field is a name the document never stated.

Fix: the glyph classification and the mark/word segmentation in the shared OCR module reached from crate::state::read_submitted_document and consumed by crate::state::blocks (services/service-com-amazonaws-textract-textract/src/ops/analyze_document.rs calls both; the asynchronous path consumes the same derivation), not the per-operation handlers — three different source paths diverge identically, so the defect is in the shared recogniser. Two decisions are wrong: per-mark classification (a drawn glyph must resolve to the character drawn, not to a lookalike and not to two characters) and the inter-word separator decision (only drawn whitespace becomes a WORD boundary).

Also observed (not a separate cause, recorded so the fixer knows these assertions were never reached): checks (a) and (c) fail at their first positive-control read, so the refusals they exist to verify were never exercised — AnalyzeDocument naming a permanently deleted S3 object version must answer InvalidS3ObjectException with message "Unable to get object metadata from S3. Check object key, region and/or access permissions.", and synchronous AnalyzeDocument on a two-page PDF must answer UnsupportedDocumentException with message "Request has unsupported document format" (both fixed-text messages with no variable part). Those remain unverified until the recogniser is correct.

Related open issues that do NOT cover these three checks: 20261130T063509Z-textract-raster-reading-diverges-on-three-paths-recognised.md reports the same class of garbling on the DetectDocumentText checks, QUERIES and AnalyzeExpense — its replay keys are detect-document-text-reads-rendered-text, detect-document-text-from-s3-object-source, analyze-document-queries-feature-returns-query-block and analyze-expense-extracts-summary-fields, none of which are the three checks here; 20261030T113700Z-textract-detectdocumenttext-positive-control-after-a-rejected-corrupt-image.md and 20261201T164019Z-textract-analyzeexpense-blocks-report-characters-that-were-never-drawn.md likewise cover other checks. 20261130T072924Z, 20261201T041926Z and 20261201T060641Z are about geometry, confidence and templated feature blocks, not recognised characters. These are 200 responses, not refusals, so this is filed as still-diverging content and not as a reopened refusal.

Traces: textract.analyze-document-deleted-s3-version-rejected, textract.analyze-document-forms-extracts-key-value-pairs, textract.analyze-document-two-page-pdf-rejected.

## Evidence
Suite simparity-behavioral-aws-v1 replayed against the emulator booted from this checkout: 32/39 passed (82.1%), 5 mismatched, 2 errored, 0 skipped, 0 unloadable; bootstrap_signal false (the emulator was serving). Per-service: textract 31/36 (86%), 5 failed; cloudformation__textract 0/2, both OWNED by 20261109T200548Z. Of the 5 textract failures, analyze-expense-extracts-summary-fields and detect-document-text-from-s3-object-source are marked OWNED by existing issues and were skipped; the three below are not owned and all cluster into the single cause above.

[mismatch] textract.analyze-document-deleted-s3-version-rejected
  Calls: s3.create_bucket + put_bucket_versioning(Enabled); put_object(Key='forms/intake.png', Body=PNG drawing 'WALNUT') -> version A; put_object(same key, PNG drawing 'BIRCH') -> version B; then textract.analyze_document(Document={'S3Object': {'Bucket': b, 'Name': 'forms/intake.png'}}, FeatureTypes=['TABLES']).
  Expected: the set of WORD-block Texts contains 'BIRCH' and does not contain 'WALNUT'.
  Actual: {'JH', 'DIRC'} — two WORD blocks, neither of which is a word drawn on the page.
  AssertionError: current version read as {'JH', 'DIRC'}
  HTTP 200; the S3 source resolved and the current version was selected (no 'WALNUT' leaked), so only the recognised characters and word breaks diverge. The later assertions (reading version A, then the InvalidS3ObjectException refusal for the deleted version A) were never reached.

[mismatch] textract.analyze-document-forms-extracts-key-value-pairs
  Call: textract.analyze_document(Document={'Bytes': PNG drawing 'Name: John Smith' and 'Date: 01/02/2024', LANCZOS-upscaled 6x}, FeatureTypes=['FORMS']).
  Passed: KEY_VALUE_SET blocks exist; at least one tagged KEY and one tagged VALUE; a KEY block whose CHILD words read 'NAME'; that KEY block carries a VALUE relationship resolving to a VALUE block.
  Expected: the VALUE block's CHILD WORD texts, upper-cased and joined, contain 'JOHN' and 'SMITH'.
  Actual: 'JOHN SMILH' — the drawn 'T' reported as 'L'.
  AssertionError: the NAME key's VALUE relationship did not resolve to the rendered value, got 'JOHN SMILH'

[mismatch] textract.analyze-document-two-page-pdf-rejected
  Calls: textract.analyze_document(Document={'Bytes': one-page PDF drawing 'SLATE'}, FeatureTypes=['TABLES']) — PASSED (Pages == 1, 'SLATE' among the WORD texts); then the two-page PDF put to S3 and textract.start_document_analysis(DocumentLocation={'S3Object': {...}}, FeatureTypes=['TABLES']), polled with get_document_analysis to a terminal status.
  Passed: JobId matches ^[a-zA-Z0-9_-]{1,64}$; JobStatus SUCCEEDED; DocumentMetadata.Pages == 2.
  Expected: grouping WORD blocks by Block$Page gives 'SLATE' on page 1 and 'GRANITE' on page 2.
  Actual: {1: {'SLATE'}, 2: {'ITE', 'GFI/!i'}} — page 2's one drawn word split into two WORD blocks containing '/', '!' and a lowercase 'i' that were never drawn.
  AssertionError: words by page {1: {'SLATE'}, 2: {'ITE', 'GFI/!i'}}, expected SLATE on page 1 and GRANITE on page 2
  HTTP 200 throughout; page assignment and page count are correct, so only recognition diverges. The intermediate assertion that synchronous AnalyzeDocument refuses the two-page PDF with UnsupportedDocumentException / 'Request has unsupported document format' passed in this run.

No error code is involved in any of the three checks — all are 200/SUCCEEDED responses whose Block$Text content diverges.

## Steps to Reproduce
1. Build and boot the emulator from this checkout and replay the simparity-behavioral-aws-v1 behavioral suite (textract group).
2. Run textract.analyze-document-forms-extracts-key-value-pairs: it renders 'Name: John Smith' / 'Date: 01/02/2024' to a PNG and calls AnalyzeDocument with Document.Bytes and FeatureTypes=['FORMS']. Observe the KEY/VALUE structure is correct but the VALUE block's child words read 'JOHN SMILH' instead of 'JOHN SMITH'.
3. Run textract.analyze-document-deleted-s3-version-rejected: it creates a versioned bucket, writes a PNG drawing 'WALNUT' then one drawing 'BIRCH' to the same key, and calls AnalyzeDocument with Document.S3Object. Observe the WORD texts are {'JH', 'DIRC'} — 'BIRCH' split into two words, neither the drawn string.
4. Run textract.analyze-document-two-page-pdf-rejected: it builds a two-page PDF drawing 'SLATE' and 'GRANITE', PUTs it to S3, calls StartDocumentAnalysis and polls GetDocumentAnalysis. Observe JobStatus SUCCEEDED with Pages 2 but WORD texts grouped by Page of {1: {'SLATE'}, 2: {'ITE', 'GFI/!i'}}.
5. Re-render any other ASCII strings through the same three paths to confirm the defect is in the shared recogniser and not tied to these particular words.
6. After the fix, re-replay all three checks — textract.analyze-document-deleted-s3-version-rejected, textract.analyze-document-forms-extracts-key-value-pairs, textract.analyze-document-two-page-pdf-rejected. All three must pass before submitting; note that checks 3 and 4 then proceed past their positive controls into refusal assertions (InvalidS3ObjectException for a permanently deleted S3 object version, UnsupportedDocumentException for a two-page PDF read synchronously) that this run never reached.
