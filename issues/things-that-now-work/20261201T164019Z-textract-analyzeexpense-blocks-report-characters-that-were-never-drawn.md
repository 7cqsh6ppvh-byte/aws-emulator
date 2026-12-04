Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: textract.analyze-expense-extracts-summary-fields
Issue-Shape-Id: com.amazonaws.textract#Textract
Issue-Key: textract.analyze-expense-extracts-summary-fields|run#10|AssertionError|assert "TOTAL" in all_block_text, f"expected TOTAL label in OCR text: {all_block_text!r}"
Issue-Commit: a332222d218d1d245c4fff9cd63cdc27524e04f0

# AnalyzeExpense Blocks report characters that were never drawn and drop word breaks ('TOTAL' read as 'TOT!AL', 'DATE 01/02/2023' read as 'DATE01O2/2023')

> _Note: this issue was identified against the code base at commit `a332222d218d1d245c4fff9cd63cdc27524e04f0`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AnalyzeExpense

## Description
This issue carries 1 net-new root cause in the textract crate.

--- Cause 1 of 1: the OCR recogniser behind AnalyzeExpense reports characters that were not drawn on the submitted receipt page and drops drawn word/field separators, so the Block$Text strings in ExpenseDocument$Blocks do not match the page. Failing check: textract.analyze-expense-extracts-summary-fields.

AWS: Smithy (services/service-com-amazonaws-textract-textract/smithy-model/com-amazonaws-textract-textract.json): AnalyzeExpense input {Document required}, output {DocumentMetadata, ExpenseDocuments: ExpenseDocumentList}; Block$Text is documented as "The word or line of text that's recognized by Amazon Textract." The requirement is general and not tied to any one rendering: for a legible raster page that draws ASCII label/value lines, the LINE and WORD blocks AWS returns under ExpenseDocument$Blocks carry exactly the characters drawn — no character that is not on the page, no character dropped — and a run of whitespace drawn between two words becomes a WORD-block boundary (separate WORD blocks, the LINE text keeping the space) rather than being swallowed. Modelled errors for this operation are AccessDeniedException, BadDocumentException, DocumentTooLargeException, InvalidParameterException, InvalidS3ObjectException, ProvisionedThroughputExceededException, UnsupportedDocumentException, InternalServerError, ThrottlingException — none of them applies here: AWS answers this page with HTTP 200 and only the recognised content diverges.

Emulator: HTTP 200 with a structurally valid response (ExpenseDocuments non-empty and, unlike the state the related issue below recorded, SummaryFields now non-empty), but the recognised text of the page is wrong in two ways the recogniser produces together. (a) Inserted/substituted glyphs: a line drawing the word TOTAL came back as 'TOT!AL' — a '!' that was never drawn appears inside the word, making it both wrong and one character longer than the drawn word; and a drawn digit '0' came back as the letter 'O' ('01/02/2023' -> '01O2/2023'). (b) Dropped separators: the space drawn between 'DATE' and its value was swallowed so the label and value fused into one token, and the '/' drawn between the first two date components was dropped entirely. The joined Block$Text of the whole page was 'RECEIPT RECEIPT TOT!AL $12.34 TOT!AL $12.34 DATE01O2/2023 DATE01O2/2023' (each line appearing once as a LINE block and once across its WORD blocks, which is expected), so the assertion that the drawn label TOTAL appears in the OCR text failed while the amount 12.34 was read correctly. The quoted strings are this run's example values; the defect reproduces for any ASCII label/value lines rendered the same way.

Why: a client calls AnalyzeExpense to read a receipt and gets a 200 whose strings contain characters that were never on the page and whose field labels are fused with their values. Label matching ('TOTAL', 'DATE', 'SUBTOTAL'), date and number parsing, and any tokenisation of a LINE into words all run on text the document does not contain, and nothing in the response signals it — the caller cannot recover by re-tokenising the LINE text either, because the drawn separators are already gone. Downstream the normalized ExpenseField types derived from those labels are wrong or absent for a receipt that plainly carries them.

Fix: the glyph classification and mark/word segmentation in the shared OCR module (crate::state::ocr, reached via crate::state::read_submitted_document / read_content and consumed by crate::state::blocks and crate::state::expense_documents, the source of AnalyzeExpense's answer in services/service-com-amazonaws-textract-textract/src/ops/analyze_expense.rs) — not the AnalyzeExpense handler's serialization: per-mark classification must not invent a mark ('!' inside TOTAL) or resolve a drawn digit to a lookalike letter ('0' -> 'O'), and the inter-word separator decision must turn drawn gaps into WORD boundaries instead of fusing tokens, and must not discard drawn punctuation ('/').

Related (does not cover this check): open issue 20261130T063509Z-textract-raster-reading-diverges-on-three-paths-recognised.md lists this check id, but its recorded replay key for it is the 'no SummaryFields extracted from the receipt' assertion, which now passes — the surviving failure is the Block$Text content asserted two lines later, and that issue's Cause 1 is scoped to DetectDocumentText's inline-Bytes and S3Object paths. Open issue 20261030T113700Z-textract-detectdocumenttext-positive-control-after-a-rejected-corrupt-image.md reports comparable garbling on a DetectDocumentText check. Neither is a refusal, so this is filed as still-diverging 200 content, not as a reopened refusal.

Traces: textract.analyze-expense-extracts-summary-fields.

## Evidence
Suite simparity-behavioral-aws-v1 replayed against the emulator booted from this checkout: 24/39 checks passed (61.5%), 8 mismatched, 7 errored, 0 skipped, 0 unloadable; bootstrap_signal false (the emulator was serving). Per-service: textract 23/36 (64%), 13 failed; cloudformation__textract 0/2; iam__s3__sns__sqs__textract 1/1. Every other failing check in this run is marked OWNED by an existing issue or ALREADY FILED (the AnalyzeID scaffold stub); textract.analyze-expense-extracts-summary-fields is the only surviving failure.

Cause 1 — [mismatch] textract.analyze-expense-extracts-summary-fields:
  Call: analyze_expense(Document={'Bytes': png}) where the PNG draws three lines, 'RECEIPT', 'TOTAL $12.34', 'DATE 01/02/2023' (rendered black-on-white and upscaled 6x, so the glyphs are legible).
  Passed: HTTP 200, ExpenseDocuments non-empty, ExpenseDocuments[0]['SummaryFields'] non-empty, and '12.34' present in the joined Block text.
  Expected: the joined, upper-cased Block$Text of ExpenseDocuments[0]['Blocks'] contains the drawn label 'TOTAL' (and, generally, every drawn character, with the drawn spaces separating words).
  Actual joined Block text: 'RECEIPT RECEIPT TOT!AL $12.34 TOT!AL $12.34 DATE01O2/2023 DATE01O2/2023'
  AssertionError: expected TOTAL label in OCR text: 'RECEIPT RECEIPT TOT!AL $12.34 TOT!AL $12.34 DATE01O2/2023 DATE01O2/2023'
  Divergences visible in that string, against the page actually drawn:
    - 'TOTAL' -> 'TOT!AL': a '!' mark that was never drawn is inserted inside the word.
    - 'DATE 01/02/2023' -> 'DATE01O2/2023': the drawn space between label and value is swallowed (tokens fused), the drawn '/' between '01' and '02' is dropped, and the drawn digit '0' of '02' is reported as the letter 'O'.
    - 'RECEIPT' and '$12.34' were read correctly, so the defect is per-mark and per-gap, not whole-page.
  No error code or status divergence is involved: the response is HTTP 200 throughout; only the recognised characters and word breaks diverge. The literal strings above are one run's values — the requirement is that recognised text equals the drawn text for any such page.

## Steps to Reproduce
1. Build and boot the emulator from this checkout and replay the simparity-behavioral-aws-v1 behavioral suite (textract group).
2. Run textract.analyze-expense-extracts-summary-fields: it renders a PNG drawing the lines 'RECEIPT', 'TOTAL $12.34', 'DATE 01/02/2023' and calls AnalyzeExpense with Document.Bytes.
3. Join the upper-cased Block$Text of every block in ExpenseDocuments[0]['Blocks']. Observe 'RECEIPT RECEIPT TOT!AL $12.34 TOT!AL $12.34 DATE01O2/2023 DATE01O2/2023': the drawn word TOTAL is reported as 'TOT!AL', the space between 'DATE' and its value is gone, the drawn '/' is dropped and the drawn digit '0' is reported as 'O'.
4. Re-render the same check with other ASCII label/value lines (e.g. 'SUBTOTAL $9.00' / 'DATE 11/30/2026') to confirm the inserted/substituted glyphs and dropped word breaks are produced by the recogniser and are not tied to these particular strings.
5. After the fix, re-replay textract.analyze-expense-extracts-summary-fields; the joined Block text must contain exactly the drawn characters, with the drawn spaces separating WORD blocks, before submitting.
