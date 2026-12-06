Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: textract.detect-document-text-from-s3-object-source textract.analyze-document-queries-feature-returns-query-block
Issue-Shape-Id: com.amazonaws.textract#Textract
Issue-Key: textract.detect-document-text-from-s3-object-source|run#11|AssertionError|assert "SOURCED" in joined and "DOCUMENT" in joined, f"unexpected OCR output: {line_texts!r}"
Issue-Key: textract.analyze-document-queries-feature-returns-query-block|run#16|AssertionError|assert any("99887" in text.replace(" ", "") for text in answer_texts), (
Issue-Commit: 740c75b9f44f7d0618f57046f3ef91fbe4dfedac

# Textract OCR text layer substitutes characters never drawn on the page: DetectDocumentText (S3Object) reads 'DOCUMENT' as 'CXX3UMENT' and the QUERIES QUERY_RESULT answers 'INV-90887' for a drawn 'INV-99887'

> _Note: this issue was identified against the code base at commit `740c75b9f44f7d0618f57046f3ef91fbe4dfedac`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DetectDocumentText

## Description
This issue carries TWO root causes, grounded in 2 failing checks. Both are in the textract service and both are HTTP 200 responses whose structure is correct and whose recognised TEXT is wrong; they are counted and must be closed separately.

Cause 1 of 2: DetectDocumentText with a Document.S3Object source returns LINE/WORD text in which several drawn glyphs are replaced by lookalike or unrelated characters, so a legible page reads back as a string the page does not contain. Failing check: textract.detect-document-text-from-s3-object-source.

AWS: Smithy (services/service-com-amazonaws-textract-textract/smithy-model/com-amazonaws-textract-textract.json) — DetectDocumentText input {Document required}; output {DocumentMetadata, Blocks: BlockList, DetectDocumentTextModelVersion}; modeled errors AccessDeniedException, BadDocumentException, DocumentTooLargeException, InvalidParameterException, InvalidS3ObjectException, ProvisionedThroughputExceededException, UnsupportedDocumentException (400 client) plus InternalServerError and ThrottlingException (500 server). Block$Text is documented as "The word or line of text that's recognized by Amazon Textract." The requirement is general and independent of any one rendering: for a legible raster page that draws ASCII words, every WORD block's Text and the LINE text assembled from them carry exactly the characters drawn — none substituted, none inserted, none dropped — and the result is the same whether the page arrives as Document$S3Object or inline Document$Bytes, because both are the same documented document source. This is not a refusal: the recorded call is HTTP 200 with structurally valid Blocks, a Pages count of 1, and a non-empty DetectDocumentTextModelVersion; only the content of Block$Text diverges.

Emulator: HTTP 200, structurally correct response (one PAGE parenting LINE blocks parenting WORD blocks, confidences in 0..100, bounding boxes inside the unit square, model version present), but the recognised string differs from the drawn string by several character substitutions. In this run (values are this run's example only; the defect is the substituting recogniser, not this word) a PNG drawing the single line "S3 SOURCED DOCUMENT", written to S3 and read with Document={'S3Object': {'Bucket': b, 'Name': '<key>.png'}}, came back with the single LINE text 'S3 SOURCED CXX3UMENT' — the drawn 'DOCUMENT' was reported as 'CXX3UMENT' ('D'->'C', 'O'->'X', 'C'->'X', 'U' preceded by a spurious '3'). AssertionError: unexpected OCR output: ['S3 SOURCED CXX3UMENT']. Note that the first two drawn tokens 'S3' and 'SOURCED' decoded exactly, so S3 source resolution, page metadata, segmentation and geometry are all right; only per-mark glyph classification diverges.

Why: a client calls DetectDocumentText to read a document and receives a 200 whose shape passes its own validation while the recognised text contains characters the page does not contain. Keyword matching, field extraction, redaction, indexing and any comparison against an expected value then run on text the document does not have, and nothing in the response flags it — the WORD Confidence does not mark the substituted marks as doubtful, and the LINE text cannot be used to recover the drawn string because it is assembled from the same misclassified marks.

Fix: the per-mark glyph classification in the shared OCR recogniser reached from the DetectDocumentText handler (the module that reads the submitted document and derives PAGE/LINE/WORD blocks), not the handler's source resolution, validation or serialization — those are correct in this run. A drawn glyph must resolve to the character drawn rather than to a visually similar or unrelated one.

Traces: textract.detect-document-text-from-s3-object-source.

Cause 2 of 2: AnalyzeDocument with FeatureTypes=[QUERIES] returns a QUERY_RESULT whose Text misreads the value drawn on the page, so the answer text does not contain the drawn value. Failing check: textract.analyze-document-queries-feature-returns-query-block.

AWS: Smithy (same model) — AnalyzeDocument input {Document required, FeatureTypes required, HumanLoopConfig, QueriesConfig, AdaptersConfig}; output {DocumentMetadata, Blocks, HumanLoopActivationOutput, AnalyzeDocumentModelVersion}; BlockType enum includes QUERY and QUERY_RESULT; Query$Text is "Question that Amazon Textract will apply to the document" and Query$Alias is the "Alias attached to the query, for ease of location" (both @length 1..200). Block$Text is "The word or line of text that's recognized by Amazon Textract." The requirement: with FeatureTypes=[QUERIES] the response carries one QUERY block echoing the submitted Text and Alias, an ANSWER relationship from it to a QUERY_RESULT block, and that QUERY_RESULT's Text is the value as drawn on the page — the answer is read from the page's pixels, so its characters are exactly those drawn. HTTP 200; no error is involved.

Emulator: HTTP 200. The QUERY block, its echoed Text/Alias and the ANSWER relationship to a QUERY_RESULT are all correct (those assertions passed), but the QUERY_RESULT Text misreads the drawn value. In this run a PNG drawing "Invoice Number: INV-99887" queried with {'Text': 'What is the invoice number?', 'Alias': 'INVOICE_NUMBER'} answered ['INV-90887'] — the second drawn '9' reported as '0'. AssertionError: QUERY_RESULT text does not contain the invoice number rendered into the document pixels ('INV-99887'); got ['INV-90887']. The divergence is a single-digit substitution, i.e. the same per-mark classification defect surfacing on the QUERIES answer path.

Why: QUERIES exists so a client can take a field value straight from the answer without parsing the page. A 200 carrying a well-formed QUERY/QUERY_RESULT pair whose answer digits are wrong is worse than a refusal: an invoice number, amount, account number or date is silently off by a character, every consumer treats it as the extracted field, and the response offers no signal that it was misread.

Fix: the same per-mark glyph classification in the shared OCR recogniser, as reached from the AnalyzeDocument handler's QUERIES answer-extraction path (the code that selects the page region for a query and renders it into QUERY_RESULT$Text), not the QUERY block construction or the relationship wiring, which are correct.

Traces: textract.analyze-document-queries-feature-returns-query-block.

Related issues that do NOT cover these checks: open 20261205T030258Z-textract-detectdocumenttext-s3object-source-misclassifies-a-drawn-glyph.md reports the same class of defect on DetectDocumentText but its replay key is textract.detect-document-text-missing-s3-key-rejected; open 20261206T090218Z-textract-analyzedocument-getdocumentanalysis-still-misread-the-submitted-page.md owns textract.analyze-document-deleted-s3-version-rejected, textract.analyze-document-forms-extracts-key-value-pairs and textract.analyze-document-two-page-pdf-rejected; open 20261030T113700Z-textract-detectdocumenttext-positive-control-after-a-rejected-corrupt-image.md owns textract.detect-document-text-corrupt-image-rejected; open 20261204T144518Z-textract-async-text-detection-misreads-the-submitted-page.md covers the asynchronous GetDocumentTextDetection path. None of them carries either check filed here. Both responses are 200s rather than refusals, so neither is filed as a reopened refusal.

## Evidence
Suite simparity-behavioral-aws-v1 replayed against the emulator booted from this checkout: 30/39 passed (76.9%), 7 mismatched, 2 errored, 0 skipped, 0 unloadable; bootstrap_signal false (the emulator was serving). Per-service: textract 29/36 (81%), 7 failed; cloudformation__textract 0/2 (both OWNED by 20261109T200548Z and skipped); iam__s3__sns__sqs__textract 1/1. Five of the seven textract failures are marked OWNED by existing issues and were skipped; the two below are not owned.

[mismatch] textract.detect-document-text-from-s3-object-source
  Calls: s3.create_bucket + put_bucket_tagging; put_object(Key='sim2real-doc.png', ContentType='image/png', Body=PNG drawing the single line 'S3 SOURCED DOCUMENT'); textract.detect_document_text(Document={'S3Object': {'Bucket': <bucket>, 'Name': 'sim2real-doc.png'}}).
  Expected: the LINE texts contain 'SOURCED' and 'DOCUMENT' (both drawn on the page); >=2 WORD blocks with Confidence in [0,100], BoundingBox Left/Top in [0,1] and Width/Height in (0,1]; a non-empty DetectDocumentTextModelVersion.
  Actual: HTTP 200; LINE texts ['S3 SOURCED CXX3UMENT'] — 'DOCUMENT' reported as 'CXX3UMENT'. 'DOCUMENT' appears nowhere in the response.
  AssertionError: unexpected OCR output: ['S3 SOURCED CXX3UMENT']
  No error code involved: the status is 200 and the structural assertions were not the ones that failed. 'S3' and 'SOURCED' decoded exactly, so the divergence is per-mark glyph classification, not a whole-page decode failure or an S3-source resolution failure.

[mismatch] textract.analyze-document-queries-feature-returns-query-block
  Calls: textract.analyze_document(Document={'Bytes': PNG drawing 'Invoice Number: INV-99887'}, FeatureTypes=['QUERIES'], QueriesConfig={'Queries': [{'Text': 'What is the invoice number?', 'Alias': 'INVOICE_NUMBER'}]}).
  Passed: exactly one QUERY block; Query.Text echoes 'What is the invoice number?'; Query.Alias echoes 'INVOICE_NUMBER'; an ANSWER relationship resolves to a block of BlockType QUERY_RESULT.
  Expected: that QUERY_RESULT's Text contains the invoice number drawn into the page pixels ('INV-99887', ignoring spaces).
  Actual: HTTP 200 with QUERY_RESULT Texts ['INV-90887'] — the drawn second '9' reported as '0'.
  AssertionError: QUERY_RESULT text does not contain the invoice number rendered into the document pixels ('INV-99887'); got ['INV-90887']
  No error code involved: the status is 200 and only the answer text diverges.

In both cases the values quoted ('S3 SOURCED DOCUMENT', 'INV-99887') are this run's rendered inputs and fill the general requirement that Block$Text carry the characters drawn; they are not themselves the requirement.

## Steps to Reproduce
1. Build and boot the emulator from this checkout and replay the simparity-behavioral-aws-v1 behavioral suite (textract group).
2. Cause 1: run textral check textract.detect-document-text-from-s3-object-source. It creates a bucket, PUTs a PNG that draws the single line 'S3 SOURCED DOCUMENT', then calls DetectDocumentText with Document={'S3Object': {'Bucket': <bucket>, 'Name': 'sim2real-doc.png'}}. Observe HTTP 200 with LINE text 'S3 SOURCED CXX3UMENT' instead of 'S3 SOURCED DOCUMENT'; the structural assertions (word count, confidence range, bounding-box ranges, DetectDocumentTextModelVersion) all hold.
3. Render other ASCII strings through the same S3Object path (and the same strings inline via Document.Bytes) to confirm the substitutions come from the shared recogniser's per-mark classification and are not tied to this word or to the S3 source.
4. Cause 2: run textract.analyze-document-queries-feature-returns-query-block. It submits a PNG drawing 'Invoice Number: INV-99887' with FeatureTypes=['QUERIES'] and one query {'Text': 'What is the invoice number?', 'Alias': 'INVOICE_NUMBER'}. Observe that the QUERY block, its echoed Text/Alias and the ANSWER relationship are correct, but the linked QUERY_RESULT Text is 'INV-90887' — a digit the page never drew.
5. Vary the drawn value (other digit strings, other aliases) to confirm the answer text follows the same substituting recogniser rather than this particular number.
6. After the fix, re-replay BOTH checks: textract.detect-document-text-from-s3-object-source and textract.analyze-document-queries-feature-returns-query-block. Each must pass end to end before the issue is closed.
