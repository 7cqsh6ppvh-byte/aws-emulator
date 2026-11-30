Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: textract.detect-document-text-reads-rendered-text textract.detect-document-text-from-s3-object-source textract.analyze-document-queries-feature-returns-query-block textract.analyze-expense-extracts-summary-fields
Issue-Shape-Id: com.amazonaws.textract#Textract
Issue-Key: textract.detect-document-text-reads-rendered-text|run#8|AssertionError|assert "SIM2REAL" in joined and token in joined, (
Issue-Key: textract.detect-document-text-from-s3-object-source|run#11|AssertionError|assert "SOURCED" in joined and "DOCUMENT" in joined, f"unexpected OCR output: {line_texts!r}"
Issue-Key: textract.analyze-document-queries-feature-returns-query-block|run#12|AssertionError|assert answer_ids, "QUERY block has no ANSWER relationship to a QUERY_RESULT block"
Issue-Key: textract.analyze-expense-extracts-summary-fields|run#7|AssertionError|assert expense_doc["SummaryFields"], "no SummaryFields extracted from the receipt"
Issue-Commit: 846fe1b080cebe951cd5e4ad8496c35dbf48d6fe

# Textract raster reading diverges on three paths: recognised glyphs/word breaks are wrong, QUERIES returns no ANSWER relationship or QUERY_RESULT, and AnalyzeExpense extracts no SummaryFields

> _Note: this issue was identified against the code base at commit `846fe1b080cebe951cd5e4ad8496c35dbf48d6fe`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DetectDocumentText

## Description
This issue bundles 3 distinct root causes in the textract crate; a fixer must close ALL THREE before submitting. Each cause below names its own failing check ids.

--- Cause 1 of 3: the OCR recogniser reports characters and word boundaries that were not drawn on the submitted page (DetectDocumentText, both the inline Document.Bytes path and the Document.S3Object path). Failing checks: textract.detect-document-text-reads-rendered-text, textract.detect-document-text-from-s3-object-source.

AWS: Smithy (services/service-com-amazonaws-textract-textract/smithy-model/com-amazonaws-textract-textract.json): DetectDocumentText input {Document required}, output {DocumentMetadata, Blocks: BlockList, DetectDocumentTextModelVersion}; Block$Text is documented as "The word or line of text that's recognized by Amazon Textract." The requirement is general and not tied to any one rendering: for a legible raster page that draws ASCII words, the LINE and WORD blocks AWS returns carry exactly the characters drawn, and a run of whitespace between two drawn words becomes a WORD-block boundary (separate WORD blocks, with the LINE text keeping the space) rather than being swallowed. There is no modelled error here — the call is a 200 on both paths; only the content of Block$Text diverges. Both the inline-Bytes and the S3Object source are the same documented document source (Document$Bytes / Document$S3Object), so both must read the same pixels the same way.

Emulator: HTTP 200 with structurally valid Blocks, but the recognised text is wrong in two ways that the recogniser produces together. (a) Glyph substitution/over-splitting: a page drawing the line 'SIM2REAL <token>' came back as 'SIM2REAL MMJCITSL6' where the drawn token was 'MMJDTSL6' — the single drawn glyph 'D' was reported as the two characters 'CI', so the word is both wrong and one character longer than what was drawn. (b) Lost word breaks plus substitution on the S3-sourced path: a page drawing the single line 'S3 SOURCED DOCUMENT' came back as the one LINE 'S3 SOU8CEDCXX3UMENT' — 'R' read as '8', the space between SOURCED and DOCUMENT dropped entirely so the two words fused into one WORD/LINE token, and 'DO' read as 'CXX3'. The token values quoted are this run's examples only; the defect reproduces for any ASCII string rendered the same way, which is why the inline check generates a fresh token per run.

Why: a client calls DetectDocumentText to read a document and gets a 200 whose shape passes its own schema validation while the strings inside it contain characters that were never on the page and word counts that do not match the page. Every downstream behaviour — keyword matching, field lookup, redaction, indexing, splitting a line into words — runs on text the document does not contain, and nothing in the response signals it. Because the word breaks are lost as well, a caller cannot even recover by tokenising the LINE text itself.

Fix: the glyph classification and mark/word segmentation in the shared OCR module (crate::state::ocr, reached via crate::state::read_submitted_document / read_content and consumed by crate::state::blocks), not the per-operation handlers: the inline-Bytes and S3Object paths diverge identically, so the defect is in the shared recogniser — per-mark classification (a drawn glyph must not resolve to two characters, nor to a lookalike) and the inter-word separator decision that turns gaps into WORD boundaries.

Related (does not cover these checks): the open issue 20261030T113700Z-textract-detectdocumenttext-positive-control-after-a-rejected-corrupt-image.md reports the same garbling on a different check, and the resolved issues 20261124T120152Z-textract-detectdocumenttext-document-bytes-misrecognises-glyphs-in-a-rendered.md and 20261124T021047Z-textract-ocr-glyph-recognition-still-wrong-on-two.md each claimed to fix glyph recognition on one of these two paths; both paths still misread. These are 200 responses, not refusals, so this is filed as the still-diverging content rather than as a reopened refusal.

Traces: textract.detect-document-text-reads-rendered-text, textract.detect-document-text-from-s3-object-source.

--- Cause 2 of 3: AnalyzeDocument with FeatureTypes=[QUERIES] returns the QUERY block but never links it to an answer — no ANSWER relationship and no QUERY_RESULT block. Failing check: textract.analyze-document-queries-feature-returns-query-block.

AWS: Smithy: AnalyzeDocument input {Document required, FeatureTypes required, QueriesConfig}, output {DocumentMetadata, Blocks: BlockList, HumanLoopActivationOutput, AnalyzeDocumentModelVersion}. For FeatureTypes containing QUERIES, AWS emits one BlockType=QUERY block per submitted Query echoing Query$Text and Query$Alias, and, when the page contains the answer, a BlockType=QUERY_RESULT block whose Text is the value read off the page, reachable from the QUERY block through a Relationship with Type=ANSWER whose Ids name that QUERY_RESULT block (Block$Relationships / RelationshipType ANSWER is modelled precisely for this link). The call is a 200; nothing is refused.

Emulator: for a page drawing 'Invoice Number: INV-99887' and QueriesConfig={Queries:[{Text:'What is the invoice number?', Alias:'INVOICE_NUMBER'}]}, the response carries exactly one QUERY block whose Query.Text and Query.Alias echo correctly (those assertions passed), but that QUERY block carries no Relationship of Type 'ANSWER' at all, so no QUERY_RESULT id can be resolved: AssertionError 'QUERY block has no ANSWER relationship to a QUERY_RESULT block'.

Why: QUERIES exists so a client can ask a question and read the answer. A client gets a 200 containing its own question echoed back and no answer anywhere in the Blocks list, which is indistinguishable from 'the document does not contain the answer' — so it concludes the field is absent on a document that plainly contains it, and any code that follows the ANSWER relationship finds an empty list instead of a block.

Fix: the QUERIES derivation in the shared state, crate::state::query_blocks (called from services/service-com-amazonaws-textract-textract/src/ops/analyze_document.rs where blocks.extend(crate::state::query_blocks(...)) runs): it must derive a QUERY_RESULT block from the page text matched against each query and emit the QUERY block's ANSWER Relationship naming that block's Id.

Related (does not cover this check): resolved issue 20261114T190633Z-textract-analyzedocument-queries-query-result-text-drops-leading.md fixed the TEXT of QUERY_RESULT; the link itself is now missing. Open issues 20261125T053817Z and 20261126T113734Z describe geometry/templated feature blocks, not this missing relationship.

Traces: textract.analyze-document-queries-feature-returns-query-block.

--- Cause 3 of 3: AnalyzeExpense returns an ExpenseDocument with an empty SummaryFields list for a receipt whose labelled lines are legible. Failing check: textract.analyze-expense-extracts-summary-fields.

AWS: Smithy: AnalyzeExpense input {Document required}, output {DocumentMetadata, ExpenseDocuments: ExpenseDocumentList}; the operation is documented as returning 'SummaryFields- Contains all other information a receipt, such as header information or the vendors name', i.e. every labelled line of the receipt that is not part of a line-item table becomes an ExpenseField under ExpenseDocument$SummaryFields with its normalized Type and its detected ValueDetection text. The requirement is general: a receipt page drawing label/value lines yields a non-empty SummaryFields list whose detected values are the values drawn on that page. The call is a 200; nothing is refused.

Emulator: for a page drawing 'RECEIPT' / 'TOTAL $12.34' / 'DATE 01/02/2023', AnalyzeExpense answers 200 with a non-empty ExpenseDocuments list whose first ExpenseDocument has SummaryFields empty: AssertionError 'no SummaryFields extracted from the receipt'. The check fails before it can compare the detected amount, so the Blocks text assertions were not reached.

Why: AnalyzeExpense's entire purpose is the structured fields; a client receives a successful response that says the receipt contains no header, no vendor, no total and no date, so it records a receipt with no extracted data and has no error to retry or branch on.

Fix: the expense derivation in crate::state::expense_documents (the module services/service-com-amazonaws-textract-textract/src/ops/analyze_expense.rs documents as the source of its answer): labelled lines outside a table must be emitted as SummaryFields with their normalized Type and the value text read off the page. If the lines are not being recognised at all, Cause 1's recogniser is the upstream dependency, but the empty-list derivation must be closed on its own because the check asserts SummaryFields before any text comparison.

Related (does not cover this check): resolved issues 20261113T235649Z-textract-raster-reading-is-wrong-end-to-end.md and 20261119T223911Z-textract-ocr-still-misclassifies-glyphs-inside-recognised-words.md touched expense extraction; the open issue 20261127T152649Z-textract-accept-refuse-verdicts-diverge-analyzeexpense-refuses-documents.md is about AnalyzeExpense REFUSING documents, a different behaviour from this 200-with-no-fields.

Traces: textract.analyze-expense-extracts-summary-fields.

## Evidence
Suite simparity-behavioral-aws-v1 replayed against the emulator booted from this checkout: 21/39 checks passed, 11 mismatched, 7 errored, 0 skipped, 0 unloadable; bootstrap_signal false (the emulator was serving — 21 checks passed). Per-service: textract 21/36 (58%), 15 failed. All other textract failures in this run are marked OWNED by an existing issue or ALREADY FILED (AnalyzeID stub); the four checks below are not, and cluster into the three causes above.

Cause 1 — [mismatch] textract.detect-document-text-reads-rendered-text:
  Call: detect_document_text(Document={'Bytes': png}) on a PNG drawing two lines, 'SIM2REAL     <token>' and 'TEXTRACT     CHECK', where <token> is 8 characters generated fresh for the run from an OCR-unambiguous alphabet (no 0/O, 1/I/Q).
  Expected: the joined, upper-cased LINE texts contain 'SIM2REAL' and the drawn token exactly.
  Actual: line_texts == ['SIM2REAL MMJCITSL6', 'TEXTRACT CHECK'] for the drawn token 'MMJDTSL6'.
  AssertionError: expected run-specific token 'MMJDTSL6' in OCR output, got: ['SIM2REAL MMJCITSL6', 'TEXTRACT CHECK']
  Note the drawn 'D' is reported as the two characters 'CI' — a mark split into two glyphs, not merely a lookalike substitution. 'SIM2REAL', 'TEXTRACT' and 'CHECK' were read correctly, so the defect is per-mark, not whole-page.

Cause 1 — [mismatch] textract.detect-document-text-from-s3-object-source:
  Calls: s3.put_object of a PNG drawing the single line 'S3 SOURCED DOCUMENT', then detect_document_text(Document={'S3Object': {'Bucket': b, 'Name': k}}).
  Expected: the joined LINE text contains both 'SOURCED' and 'DOCUMENT', with at least two WORD blocks.
  Actual: line_texts == ['S3 SOU8CEDCXX3UMENT'] — 'R' read as '8', the space between SOURCED and DOCUMENT dropped so the two words fused, and 'DO' read as 'CXX3'.
  AssertionError: unexpected OCR output: ['S3 SOU8CEDCXX3UMENT']
  The call itself succeeded (HTTP 200) and the S3 source was resolved, so only the recognised characters and word breaks diverge.

Cause 2 — [mismatch] textract.analyze-document-queries-feature-returns-query-block:
  Call: analyze_document(Document={'Bytes': png drawing 'Invoice Number: INV-99887'}, FeatureTypes=['QUERIES'], QueriesConfig={'Queries': [{'Text': 'What is the invoice number?', 'Alias': 'INVOICE_NUMBER'}]}).
  Passed: exactly one BlockType=QUERY block, with Query.Text == 'What is the invoice number?' and Query.Alias == 'INVOICE_NUMBER'.
  Expected: that QUERY block carries a Relationships entry with Type == 'ANSWER' whose Ids resolve to BlockType=QUERY_RESULT block(s), one of whose Text contains the value drawn on the page.
  Actual: no ANSWER relationship at all, so answer_ids == [].
  AssertionError: QUERY block has no ANSWER relationship to a QUERY_RESULT block

Cause 3 — [mismatch] textract.analyze-expense-extracts-summary-fields:
  Call: analyze_expense(Document={'Bytes': png drawing 'RECEIPT' / 'TOTAL $12.34' / 'DATE 01/02/2023'}).
  Passed: ExpenseDocuments is non-empty.
  Expected: ExpenseDocuments[0]['SummaryFields'] non-empty, with the detected text reflecting the drawn amount.
  Actual: SummaryFields is empty (falsy).
  AssertionError: no SummaryFields extracted from the receipt
  HTTP 200 throughout; no error code is involved in any of the four checks.

## Steps to Reproduce
1. Build and boot the emulator from this checkout and replay the simparity-behavioral-aws-v1 behavioral suite (textract group).
2. Cause 1: run textract.detect-document-text-reads-rendered-text — it renders two lines containing a freshly generated 8-character token and calls DetectDocumentText with the inline Bytes; observe the LINE text reports characters that were not drawn (here the drawn 'D' comes back as 'CI'). Then run textract.detect-document-text-from-s3-object-source — it PUTs a PNG drawing 'S3 SOURCED DOCUMENT' to S3 and calls DetectDocumentText with Document.S3Object; observe a single LINE 'S3 SOU8CEDCXX3UMENT': substituted characters and the word break between the two drawn words dropped. Re-render with any other ASCII string to confirm the defect is in the recogniser, not tied to these values.
3. Cause 2: run textract.analyze-document-queries-feature-returns-query-block — AnalyzeDocument with FeatureTypes=['QUERIES'] and one Query over a page drawing 'Invoice Number: INV-99887'. Observe the QUERY block echoes Text and Alias but carries no Relationships entry of Type 'ANSWER', and no QUERY_RESULT block exists in Blocks.
4. Cause 3: run textract.analyze-expense-extracts-summary-fields — AnalyzeExpense over a page drawing 'RECEIPT', 'TOTAL $12.34', 'DATE 01/02/2023'. Observe HTTP 200 with ExpenseDocuments[0].SummaryFields == [].
5. After the fix, re-replay all four checks: textract.detect-document-text-reads-rendered-text, textract.detect-document-text-from-s3-object-source, textract.analyze-document-queries-feature-returns-query-block, textract.analyze-expense-extracts-summary-fields. All must pass before submitting.
