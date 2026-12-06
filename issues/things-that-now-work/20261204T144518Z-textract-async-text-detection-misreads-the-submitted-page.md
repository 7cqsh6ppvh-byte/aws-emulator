Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: textract.start-document-text-detection-job-lifecycle
Issue-Shape-Id: com.amazonaws.textract#Textract
Issue-Key: textract.start-document-text-detection-job-lifecycle|run#14|AssertionError|assert "ASYNC" in line_texts and "TEXTRACT" in line_texts and "JOB" in line_texts, (
Issue-Commit: e900c308a5cbb97390a1f01a44168d941ecbd1f1

# Textract async text detection misreads the submitted page: GetDocumentTextDetection LINE text substitutes glyphs and drops word breaks ('ASYNC TEXTRACT JOB LINE' comes back as 'ASYNC TEXTRACT JDBLINE')

> _Note: this issue was identified against the code base at commit `e900c308a5cbb97390a1f01a44168d941ecbd1f1`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetDocumentTextDetection

## Description
This issue carries 1 root cause in the textract crate.

--- Cause 1 of 1: the asynchronous document-text-detection path returns Blocks whose Text contains characters that were never drawn on the submitted S3 document and whose word boundaries are lost. Failing check: textract.start-document-text-detection-job-lifecycle.

AWS: Smithy (services/service-com-amazonaws-textract-textract/smithy-model/com-amazonaws-textract-textract.json): StartDocumentTextDetection input {DocumentLocation required, ClientRequestToken, JobTag, NotificationChannel, OutputConfig, KMSKeyId} -> output {JobId}; GetDocumentTextDetection input {JobId required, MaxResults, NextToken} -> output {DocumentMetadata, JobStatus, NextToken, Blocks: BlockList, Warnings, StatusMessage, DetectDocumentTextModelVersion}. Block$Text is modelled as "The word or line of text that's recognized by Amazon Textract." The requirement is general and not tied to one rendering: once JobStatus reaches SUCCEEDED, the LINE and WORD blocks AWS returns for a legible raster page carry exactly the ASCII characters drawn on it, and a run of whitespace between two drawn words becomes a WORD-block boundary — separate WORD blocks, with the LINE text keeping the space — rather than being swallowed so the two words fuse into one token. The async result must read the same pixels the same way the synchronous DetectDocumentText path does; the document source here is DocumentLocation.S3Object, the same object the caller PUT. No error is involved: StartDocumentTextDetection returns 200 with a JobId and GetDocumentTextDetection returns 200 with JobStatus SUCCEEDED; only the content of Block$Text diverges.

Emulator: the job lifecycle itself works — StartDocumentTextDetection returns a JobId and polling GetDocumentTextDetection reaches JobStatus 'SUCCEEDED' (those assertions passed) — but the recognised text is wrong in two ways that the recogniser produces together. For an S3 PNG drawing the single line 'ASYNC TEXTRACT JOB LINE', the joined upper-cased LINE texts came back as 'ASYNC TEXTRACT JDBLINE': the drawn glyph 'O' in 'JOB' was reported as 'D', and the space between 'JOB' and 'LINE' was dropped entirely so the two drawn words fused into one WORD/LINE token. 'ASYNC' and 'TEXTRACT' were read correctly, so the defect is per-mark and per-gap, not whole-page. Replay result: AssertionError: unexpected async OCR output: 'ASYNC TEXTRACT JDBLINE'. The quoted string is this run's example; the defect reproduces for any ASCII text rendered the same way.

Why: a client starts an async OCR job, waits for SUCCEEDED, and gets a structurally valid 200 whose strings contain characters that were never on the page and a word count that does not match it. Everything downstream of an async job — keyword matching, field lookup, redaction, indexing, splitting a LINE into words — runs on text the document does not contain, and nothing in the response (no Warnings, no StatusMessage, a terminal SUCCEEDED) signals the corruption. Because the word break is lost too, a caller cannot recover by re-tokenising the LINE text. The async path is the one used for large/batch documents, so the error is silently applied at scale.

Fix: the shared OCR recogniser the async job result is derived from (crate::state::ocr, reached via crate::state::read_submitted_document / read_content and consumed by crate::state::blocks) and the point where the GetDocumentTextDetection handler materialises the job's Blocks: per-mark glyph classification (a drawn glyph must not resolve to a lookalike character) and the inter-word separator decision that turns a pixel gap into a WORD boundary. If the async handler recognises the document through its own copy of that logic rather than the shared module, that duplicate is the component to correct.

Related (does not cover this check): open issue 20261130T063509Z-textract-raster-reading-diverges-on-three-paths-recognised.md reports the same class of garbling on the SYNCHRONOUS DetectDocumentText inline-Bytes and S3Object checks, 20261203T053155Z-textract-glyph-recognition-is-wrong-on-every-analyzedocument.md on AnalyzeDocument, and 20261030T113700Z-textract-detectdocumenttext-positive-control-after-a-rejected-corrupt-image.md on a DetectDocumentText positive control. None of them carries the replay key of the async check, and none mentions StartDocumentTextDetection/GetDocumentTextDetection, so the async result path is filed here. This is a 200 with diverging content, not a refusal, so it is not filed as a reopened refusal.

Traces: textract.start-document-text-detection-job-lifecycle.

## Evidence
Suite simparity-behavioral-aws-v1 replayed against the emulator booted from this checkout: 31/39 checks passed, 6 mismatched, 2 errored, 0 skipped, 0 unloadable; bootstrap_signal false (the emulator was serving). Per-service: textract 30/36 (83%), 6 failed; cloudformation__textract 0/2, 2 failed. Every other failing check in this run is marked OWNED by an existing issue; textract.start-document-text-detection-job-lifecycle is the only unowned one.

Cause 1 — [mismatch] textract.start-document-text-detection-job-lifecycle:
  Setup: s3.create_bucket + s3.put_object of a PNG (ContentType image/png) drawing the single line 'ASYNC TEXTRACT JOB LINE', key 'sim2real-async-doc.png'.
  Call: textract.start_document_text_detection(DocumentLocation={'S3Object': {'Bucket': b, 'Name': k}}) -> JobId; then textract.get_document_text_detection(JobId=...) polled every 3 s until a terminal JobStatus, following NextToken to collect all Blocks.
  Passed: a JobId was returned and the terminal JobStatus == 'SUCCEEDED'.
  Expected: the joined, upper-cased LINE texts contain 'ASYNC', 'TEXTRACT' and 'JOB' — i.e. the characters drawn on the page, with the gap between 'JOB' and 'LINE' preserved as a word boundary.
  Actual: line_texts == 'ASYNC TEXTRACT JDBLINE' — the drawn 'O' of 'JOB' reported as 'D', and the space between 'JOB' and 'LINE' dropped so the two drawn words fused into one token.
  AssertionError: unexpected async OCR output: 'ASYNC TEXTRACT JDBLINE'
  HTTP 200 on every call; no error code, no Warnings and no StatusMessage are involved — only Block$Text diverges. The drawn string is the check's own fixed text; the defect is in the recogniser, not in these particular values.

## Steps to Reproduce
1. Build and boot the emulator from this checkout and replay the simparity-behavioral-aws-v1 behavioral suite (textract group).
2. Run textract.start-document-text-detection-job-lifecycle: it creates a bucket, PUTs a PNG drawing the single line 'ASYNC TEXTRACT JOB LINE', calls StartDocumentTextDetection with DocumentLocation.S3Object, then polls GetDocumentTextDetection to a terminal status and concatenates the LINE blocks.
3. Observe JobStatus reaches SUCCEEDED (correct) but the joined LINE text is 'ASYNC TEXTRACT JDBLINE': the drawn 'O' is reported as 'D' and the word break between 'JOB' and 'LINE' is gone, so the assertion that 'JOB' appears in the output fails.
4. Re-render the same bucket object with any other ASCII phrase containing an 'O' and a space-separated word pair and repeat — the substitution and the lost word break reproduce, confirming the defect is in the recogniser/segmentation and not tied to these values.
5. After the fix, re-replay textract.start-document-text-detection-job-lifecycle; it must pass (every drawn word present as its own WORD block, LINE text matching the drawn characters) before submitting.
