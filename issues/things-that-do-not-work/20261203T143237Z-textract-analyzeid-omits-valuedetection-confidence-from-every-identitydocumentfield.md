Issue-Source: trace-sweep-divergence
Issue-Trace: textract-analyze-id-document-pages-validation
Issue-Step: task#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: textract-analyze-id-document-pages-validation textract-sync-expense-and-id-analysis textract-analyze-id-missing-s3-object-rejected textract-analyze-id-unsupported-document-format
Issue-Shape-Id: com.amazonaws.textract#Textract
Issue-Key: textract|AnalyzeID|2xx->2xx|$.IdentityDocuments[*].IdentityDocumentFields[*].ValueDetection.Confidence
Issue-Key: textract|AnalyzeID|2xx->2xx|$.IdentityDocuments[*].IdentityDocumentFields[*]
Issue-Commit: b609b069308778496832e25d5e0264d0161390df

# Textract AnalyzeID omits ValueDetection.Confidence from every IdentityDocumentField

> _Note: this issue was identified against the code base at commit `b609b069308778496832e25d5e0264d0161390df`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AnalyzeID

## Description
Three replayed AnalyzeID divergence clusters share one fault: the emulator serializes IdentityDocuments[*].IdentityDocumentFields[*].ValueDetection WITHOUT the Confidence member, so every extracted identity field comes back as a two-key object {Type:{Text:...}, ValueDetection:{Text:...}} where AWS serves a three-key one carrying a confidence score. HTTP status is correct (200) in all three; only the body shape diverges.

Cause 1 of 3: AnalyzeID on a multi-page DocumentPages request.
AWS: Smithy model com.amazonaws.textract#AnalyzeIDDetections declares members Text (required), NormalizedValue and Confidence (target Percent, float, @range min 0 max 100), and IdentityDocumentField has Type and ValueDetection both targeting AnalyzeIDDetections. Recorded behavior: AWS emits ValueDetection.Confidence for EVERY field of EVERY returned identity document, including fields it could not read, where the score is the floor of the range (0.0) rather than an absent member. Status 200.
Emulator: status 200, but Confidence is absent on all 21 ValueDetection objects of each identity document in the response (replay reports "$.IdentityDocuments[0].IdentityDocumentFields[0..20].ValueDetection.Confidence: missing (expected 0.0, got None)", and the same for IdentityDocuments[1]).
Why: a client that reads field.ValueDetection.Confidence to threshold or rank extractions gets a null/missing key instead of a number — in a typed SDK an Optional<Float> that is never present, in boto3 a KeyError. Code that filters low-confidence identity fields silently keeps or drops everything, and the modeled 0..100 contract is unobservable.
Fix: the AnalyzeID response serializer / field-construction for AnalyzeIDDetections in the textract service crate — Confidence must always be populated on ValueDetection (and set to 0.0 for a field with no detected text) rather than left unset and skipped by the JSON serializer.
Traces: textract-analyze-id-document-pages-validation#task#1, textract-sync-expense-and-id-analysis#task#2.

Cause 2 of 3: AnalyzeID issued after a rejected missing-S3-object request.
AWS: same model members as above; recorded behavior only for the sequencing — the positive-control AnalyzeID that follows the rejected request returns 200 with Confidence present on every ValueDetection.
Emulator: status 200, Confidence missing on all ValueDetection objects of IdentityDocuments[0] ("missing (expected 0.0, got None)" for fields 0..20).
Why: identical client impact, and it shows the omission is not a side effect of the preceding error path — the happy path is equally affected, so no AnalyzeID caller ever sees a confidence score.
Fix: same serializer/field construction as Cause 1.
Traces: textract-analyze-id-missing-s3-object-rejected#task#4.

Cause 3 of 3: AnalyzeID on an unsupported document format.
AWS: same model members. Recorded behavior: the response's IdentityDocumentFields entries are complete objects {Type:{Text:<normalized field name>}, ValueDetection:{Confidence:0.0, Text:""}} — i.e. when nothing is read, AWS still returns the full field list with an empty Text AND a 0.0 Confidence.
Emulator: status 200 and the correct Type.Text for each field, but each field object is {Type:{Text:<name>}, ValueDetection:{Text:""}} — the whole field compares as a mismatch purely because Confidence is dropped (replay: "expected {'Type': {'Text': 'FIRST_NAME'}, 'ValueDetection': {'Confidence': 0.0, 'Text': ''}}, got {'Type': {'Text': 'FIRST_NAME'}, 'ValueDetection': {'Text': ''}}", and the same for LAST_NAME, MIDDLE_NAME, SUFFIX, CITY_IN_ADDRESS, ZIP_CODE_IN_ADDRESS, STATE_IN_ADDRESS, STATE_NAME, DOCUMENT_NUMBER and the remaining fields 0..20).
Why: a client cannot distinguish "field present but unread" from "field shape incomplete"; any deserializer or schema check that requires the member to exist on an empty detection fails on this path.
Fix: same serializer/field construction as Cause 1 — the empty-detection builder must set Confidence to the range floor instead of leaving it None.
Traces: textract-analyze-id-unsupported-document-format#task#1.

Note: the other two textract clusters in this replay (DetectDocumentText and AnalyzeDocument page/word geometry and generated confidence) are already owned by open issues 20261201T060641Z-textract-synchronous-blocks-report-unmeasured-page-extent-grid.md and 20261201T041926Z-textract-analyzedocument-serves-canvas-sized-page-geometry-grid.md and are not re-filed here. No open textract issue covers AnalyzeID's missing ValueDetection.Confidence.

## Evidence
Replay summary: trace_set_id simparity-wire-aws-v1, emulator_up true, 73 steps, 57 passed, 16 mismatched, score 78.1%.

Cause 1 — fixture textract-analyze-id-document-pages-validation step task#1 (cluster also covers textract-sync-expense-and-id-analysis#task#2), operation AnalyzeID, verdict mismatch, expected_status 200 / actual_status 200:
  $.IdentityDocuments[0].IdentityDocumentFields[0].ValueDetection.Confidence: missing (expected 0.0, got None)
  ... identical for IdentityDocumentFields[1] through [20] of IdentityDocuments[0] and IdentityDocuments[1]

Cause 2 — fixture textract-analyze-id-missing-s3-object-rejected step task#4, operation AnalyzeID, verdict mismatch, 200 -> 200:
  $.IdentityDocuments[0].IdentityDocumentFields[0..20].ValueDetection.Confidence: missing (expected 0.0, got None)

Cause 3 — fixture textract-analyze-id-unsupported-document-format step task#1, operation AnalyzeID, verdict mismatch, 200 -> 200:
  $.IdentityDocuments[0].IdentityDocumentFields[0]: missing (expected {'Type': {'Text': 'FIRST_NAME'}, 'ValueDetection': {'Confidence': 0.0, 'Text': ''}}, got {'Type': {'Text': 'FIRST_NAME'}, 'ValueDetection': {'Text': ''}})
  $.IdentityDocuments[0].IdentityDocumentFields[1]: expected {'Type': {'Text': 'LAST_NAME'}, 'ValueDetection': {'Confidence': 0.0, 'Text': ''}}, got {'Type': {'Text': 'LAST_NAME'}, 'ValueDetection': {'Text': ''}}
  ... same for MIDDLE_NAME, SUFFIX, CITY_IN_ADDRESS, ZIP_CODE_IN_ADDRESS, STATE_IN_ADDRESS, STATE_NAME, DOCUMENT_NUMBER and fields up to index 20

Model evidence (services/service-com-amazonaws-textract-textract/smithy-model/com-amazonaws-textract-textract.json):
  com.amazonaws.textract#AnalyzeIDDetections members = Text (String, required), NormalizedValue (NormalizedValue), Confidence (Percent, float, @range {min:0,max:100}, doc "The confidence score of the detected text.")
  com.amazonaws.textract#IdentityDocumentField members = Type (AnalyzeIDDetections), ValueDetection (AnalyzeIDDetections)
  AnalyzeID output = IdentityDocuments (IdentityDocumentList), DocumentMetadata, AnalyzeIDModelVersion

Fixed vs variable parts: the diverging element is a structural member name (Confidence) and the fact that it is serialized at all — fixed. Its numeric value is state-derived (0.0 for an unread/empty detection per the recordings, otherwise the model's 0..100 score for the detected text) and must not be hard-coded to any one recording's number.

## Steps to Reproduce
1. git clone the repo and boot the emulator built from it.
2. Replay the wire corpus (replay_wire_corpus) for trace set simparity-wire-aws-v1.
3. Cause 1: replay fixture textract-analyze-id-document-pages-validation, step task#1 — a Textract AnalyzeID call with a multi-entry DocumentPages list. Inspect the 200 response body: every IdentityDocuments[*].IdentityDocumentFields[*].ValueDetection object lacks the Confidence member, where the recording has Confidence present (0.0 for unread fields). Same under textract-sync-expense-and-id-analysis step task#2.
4. Cause 2: replay fixture textract-analyze-id-missing-s3-object-rejected, step task#4 — the AnalyzeID positive control issued after the rejected missing-S3-object request. The 200 body again omits ValueDetection.Confidence on all 21 fields.
5. Cause 3: replay fixture textract-analyze-id-unsupported-document-format, step task#1 — AnalyzeID on an unsupported format. Compare each IdentityDocumentFields entry against the recording: Type.Text and ValueDetection.Text match, but the expected ValueDetection.Confidence 0.0 is absent, so the entire field object mismatches.
6. Fix check: after populating Confidence on every AnalyzeIDDetections ValueDetection, re-replay all three fixtures plus textract-sync-expense-and-id-analysis#task#2 and confirm all four steps pass.
