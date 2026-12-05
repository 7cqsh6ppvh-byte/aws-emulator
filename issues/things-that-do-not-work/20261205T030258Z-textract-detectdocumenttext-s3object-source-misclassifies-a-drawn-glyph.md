Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: textract.detect-document-text-missing-s3-key-rejected
Issue-Shape-Id: com.amazonaws.textract#Textract
Issue-Key: textract.detect-document-text-missing-s3-key-rejected|run#23|AssertionError|assert "CEDAR" in words and "MAPLE" not in words, (
Issue-Commit: 029376a3fec4af33ac3d4e9c0cc1a59d7b5652b1

# Textract DetectDocumentText (S3Object source) misclassifies a drawn glyph: a page drawing 'CEDAR' reads back as the WORD 'CEDAP'

> _Note: this issue was identified against the code base at commit `029376a3fec4af33ac3d4e9c0cc1a59d7b5652b1`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DetectDocumentText

## Description
This issue carries ONE root cause, grounded in 1 failing check.

Cause 1 of 1: the shared OCR recogniser that derives PAGE/LINE/WORD blocks for DetectDocumentText substitutes a lookalike character for a drawn glyph, so a WORD block reports a character that was never drawn on the submitted page. Failing check: textract.detect-document-text-missing-s3-key-rejected.

AWS: Smithy (services/service-com-amazonaws-textract-textract/smithy-model/com-amazonaws-textract-textract.json). DetectDocumentText input {Document required}; output {DocumentMetadata, Blocks: BlockList, DetectDocumentTextModelVersion}; modeled errors AccessDeniedException, BadDocumentException, DocumentTooLargeException, InternalServerError, InvalidParameterException, InvalidS3ObjectException, ProvisionedThroughputExceededException, ThrottlingException, UnsupportedDocumentException (all 400 client except the two 500 server ones). Block$Text is documented as "The word or line of text that's recognized by Amazon Textract." and the operation's own documentation states it "can detect lines of text and the words that make up a line of text", returning a PAGE block parenting LINE blocks that parent WORD blocks. The requirement is general and independent of any one rendering: for a legible raster page that draws ASCII words, each WORD block's Text carries exactly the characters drawn on the page — no substituted lookalike character, none inserted, none dropped — and this must hold identically for the Document$S3Object source and the inline Document$Bytes source, since both are the same documented document source read by the same service. This is not a refusal: the call is HTTP 200 with a correct DocumentMetadata (Pages == 1); only the content of Block$Text diverges.

Emulator: HTTP 200 with structurally valid Blocks and DocumentMetadata.Pages == 1, but the single WORD block's Text reports a character that was never drawn. In this run (values are this run's examples only; the defect reproduces for any ASCII string rendered the same way) a PNG drawing the single word 'CEDAR', written to S3 and read via Document={'S3Object': {'Bucket': b, 'Name': 'scans/later.png'}}, came back as the WORD list ['CEDAP'] — the drawn final 'R' was reported as 'P'. AssertionError: the newly written key read as words ['CEDAP'], expected CEDAR only. Notably the same check's earlier positive control on the same bucket — a PNG drawing 'MAPLE' read through the identical S3Object path — read back correctly, and the intervening refusal assertion passed exactly as AWS specifies (InvalidS3ObjectException with the fixed-text message "Unable to get object metadata from S3. Check object key, region and/or access permissions.", which has no variable part), as did the check that the refused key was not created. So neither the S3 source resolution, the error code/message, nor the page metadata diverges: only per-mark glyph classification does.

Why: a client calls DetectDocumentText to read a document and gets a 200 whose shape passes its own validation while the recognised string contains a character the page does not contain. Every downstream behaviour — keyword matching, field lookup, redaction, indexing, comparing the read text against an expected value — then runs on text the document does not have, and nothing in the response signals it; the Confidence on the block does not mark the substituted mark as doubtful. A caller cannot recover the drawn string from the LINE text either, because the LINE is assembled from the same misclassified marks.

Fix: the per-mark glyph classification in the shared OCR module reached from crate::state::read_submitted_document and consumed by crate::state::blocks (both are called from the DetectDocumentText handler), not the DetectDocumentText handler's own validation or serialization — the handler's source resolution, refusal mapping and metadata are all correct in this run, and a drawn glyph must resolve to the character drawn rather than to a visually similar one ('R' must not classify as 'P').

Related issues that do NOT cover this check: open 20261203T053155Z-textract-glyph-recognition-is-wrong-on-every-analyzedocument.md reports the same class of defect on AnalyzeDocument, but its replay keys are textract.analyze-document-deleted-s3-version-rejected, textract.analyze-document-forms-extracts-key-value-pairs and textract.analyze-document-two-page-pdf-rejected — not this check; open 20261030T113700Z-textract-detectdocumenttext-positive-control-after-a-rejected-corrupt-image.md, 20261130T072924Z (geometry/confidence), 20261201T041926Z, 20261202T063922Z (image-only PDF), 20261203T143237Z (AnalyzeID) and 20261204T144518Z (asynchronous GetDocumentTextDetection) likewise carry other checks. This is a 200 response rather than a refusal, so it is filed as still-diverging response content and not as a reopened refusal.

Traces: textract.detect-document-text-missing-s3-key-rejected.

## Evidence
Suite simparity-behavioral-aws-v1 replayed against the emulator booted from this checkout: 33/39 passed (84.6%), 4 mismatched, 2 errored, 0 skipped, 0 unloadable; bootstrap_signal false (the emulator was serving). Per-service: textract 32/36 (89%), 4 failed; cloudformation__textract 0/2 (both OWNED by 20261109T200548Z); iam__s3__sns__sqs__textract 1/1. Three of the four textract failures are marked OWNED by 20261203T053155Z and were skipped; the one below is not owned.

[mismatch] textract.detect-document-text-missing-s3-key-rejected
  Calls: s3.create_bucket + put_bucket_tagging; put_object(Key='scans/present.png', Body=PNG drawing 'MAPLE'); textract.detect_document_text(Document={'S3Object': {'Bucket': b, 'Name': 'scans/present.png'}}) -> PASSED, 'MAPLE' among the WORD texts. Then textract.detect_document_text(Document={'S3Object': {'Bucket': b, 'Name': 'scans/later.png'}}) for a key that does not exist -> PASSED, refused with Code 'InvalidS3ObjectException' and the fixed-text Message 'Unable to get object metadata from S3. Check object key, region and/or access permissions.' (no variable part). list_objects_v2(Prefix='scans/later') -> PASSED, KeyCount 0. Then put_object(Key='scans/later.png', Body=PNG drawing 'CEDAR') and the identical detect_document_text call repeated.
  Expected: DocumentMetadata.Pages == 1 (passed) and the WORD-block Texts contain 'CEDAR' and not 'MAPLE'.
  Actual: ['CEDAP'] — one WORD block whose Text substitutes 'P' for the drawn final 'R'; 'CEDAR' appears nowhere in the response.
  AssertionError: the newly written key read as words ['CEDAP'], expected CEDAR only
  HTTP 200; no error code involved in the diverging call. The segmentation is right (one drawn word, one WORD block) and the earlier read of 'MAPLE' through the same path is exact, so the divergence is per-mark classification of one glyph, not a whole-page decode failure.

## Steps to Reproduce
1. Build and boot the emulator from this checkout and replay the simparity-behavioral-aws-v1 behavioral suite (textract group).
2. Run textract.detect-document-text-missing-s3-key-rejected. It creates a bucket, PUTs a PNG drawing 'MAPLE' at scans/present.png and reads it with DetectDocumentText via Document.S3Object (this read is exact), then checks that naming the absent key scans/later.png is refused with InvalidS3ObjectException and the message 'Unable to get object metadata from S3. Check object key, region and/or access permissions.' (it is), then PUTs a PNG drawing 'CEDAR' at scans/later.png and repeats the identical DetectDocumentText call.
3. Observe the final response: HTTP 200, DocumentMetadata.Pages == 1, but the WORD-block Texts are ['CEDAP'] rather than containing 'CEDAR' — the drawn 'R' is reported as 'P'.
4. Render other ASCII strings containing R/P and similar lookalike pairs through the same S3Object path to confirm the substitution is in the shared recogniser's per-mark classification and not tied to this particular word.
5. After the fix, re-replay textract.detect-document-text-missing-s3-key-rejected; it must pass end to end (positive control, refusal, post-write read).
