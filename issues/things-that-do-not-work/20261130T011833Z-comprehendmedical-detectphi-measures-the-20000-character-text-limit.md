Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: comprehendmedical.detect-phi-text-limit-counts-code-points
Issue-Shape-Id: com.amazonaws.comprehendmedical#ComprehendMedical_20181030
Issue-Key: comprehendmedical|DetectPHI|TextSizeLimitExceededException
Issue-Commit: 29477dc8b0eb3d30b91c8ab1c3717fe5e361b0e8

# ComprehendMedical DetectPHI measures the 20000-character text limit in UTF-16 code units, refusing text AWS accepts

> _Note: this issue was identified against the code base at commit `29477dc8b0eb3d30b91c8ab1c3717fe5e361b0e8`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DetectPHI

## Description
Cause 1 of 1: the per-operation text-size limit of this service's synchronous text operations is compared against a UTF-16 code-unit count instead of a Unicode code-point count, so text that is within the published limit in code points is refused as oversized whenever it contains any non-BMP (astral) character.

  AWS: Smithy: DetectPHI input member `Text` targets `BoundedLengthString` with `@length min 1, max 20000`; the modelled refusal for oversized text is `TextSizeLimitExceededException` (errorKind client, HTTP 400, doc "The size of the text you submitted exceeds the size limit. Reduce the size of the text or use a smaller document and then retry your request."). The Smithy `@length` constraint on a string is measured in Unicode code points, so a `Text` of 20000 code points is within the limit regardless of how many UTF-16 units or UTF-8 bytes those code points encode to, and is analysed: HTTP 200 with the required `Entities` and `ModelVersion` members. Only the 20001st code point is refused, with HTTP 400 / `TextSizeLimitExceededException` and the service's standard constraint wording: the fixed text `"1 validation error detected: Value at 'text' failed to satisfy constraint: Member must have length less than or equal to "` followed by the variable part — the limit the SERVED operation enforces, which is `20000` for DetectPHI (and 10000 for InferICD10CM/InferRxNorm, 5000 for InferSNOMEDCT); the member name `text` in that message is likewise the request member being judged, not a literal of one recording.

  Emulator: a `Text` of exactly 20000 astral code points (U+1F489, one code point / two UTF-16 units / four UTF-8 bytes each) is refused with HTTP 400 `TextSizeLimitExceededException` and the message "1 validation error detected: Value at 'text' failed to satisfy constraint: Member must have length less than or equal to 20000" — i.e. the correct status, code and wording, but applied to a request AWS accepts. The counted quantity is UTF-16 code units (40000 here), so the effective limit collapses to 10000 code points for astral text and to anything between 10000 and 20000 for mixed text. The emulator states this intent explicitly: the limit "Counted as this service counts the characters of submitted text — in UTF-16 code units", and its own unit test asserts "an astral symbol counts as two".

  Why: a client that builds a request against the documented 20000-character limit — any clinical note containing emoji, astral CJK extension characters, or other non-BMP code points — has a valid request refused with a 400 it cannot act on: shortening the text to satisfy the emulator means sending less than AWS's limit allows, and the refusal message names a limit (20000) the request did not exceed, so the error is self-contradictory from the client's point of view. Code that chunks long documents at the published limit before calling the service will fail on exactly the documents that contain non-BMP characters, and the same miscount shifts the accept/refuse boundary of InferICD10CM, InferRxNorm and InferSNOMEDCT, which share this code path.

  Fix: the shared text-size validation of this service — the character counting the per-operation limit is compared against, in the text-limit gate consulted by the DetectPHI handler and by the boundary validator that words the refusal. It must count Unicode code points (what the modelled `@length` bound and the published limit are expressed in), not UTF-16 code units. Note that the response's own character count, if it must remain in UTF-16 units, is a separate quantity from the limit comparison and the two should stop sharing one counter. The existing open issue `20261127T064015Z-comprehendmedical-rule-based-inference-engine-diverges-from-recorded.md` concerns the CONTENT of the 200 bodies (scores, concepts, ModelVersion) and does not cover this accept/refuse boundary; none of the open stub issues cover it either, since DetectPHI is implemented and answers.

  Traces: comprehendmedical.detect-phi-text-limit-counts-code-points.

## Evidence
Behavioral suite simparity-behavioral-aws-v1, service comprehendmedical, check `detect-phi-text-limit-counts-code-points` (verdict: error).

The check sends `DetectPHI` with `Text = "\U0001F489" * 20000` (20000 Unicode code points, asserted to be 40000 UTF-16 code units) and expects HTTP 200 with a non-empty `ModelVersion`; it then sends one more astral code point (20001) and expects HTTP 400 `TextSizeLimitExceededException` with message "1 validation error detected: Value at 'text' failed to satisfy constraint: Member must have length less than or equal to 20000".

Expected (AWS): first call -> 200, body carries `Entities` + `ModelVersion`. Second call -> 400 `TextSizeLimitExceededException`, message as above.

Actual (emulator): the FIRST call already fails:
  botocore.errorfactory.TextSizeLimitExceededException: An error occurred (TextSizeLimitExceededException) when calling the DetectPHI operation: 1 validation error detected: Value at 'text' failed to satisfy constraint: Member must have length less than or equal to 20000

So the status (400), the error code (`TextSizeLimitExceededException`) and the message wording are all what AWS uses for the oversize class — the divergence is purely in WHICH requests fall into that class. 20000 code points (40000 UTF-16 units) is judged oversized.

Model evidence (smithy_query, services/service-com-amazonaws-comprehendmedical-comprehendmedical-20181030/smithy-model/com-amazonaws-comprehendmedical-comprehendmedical-20181030.json):
  DetectPHIRequest.Text -> BoundedLengthString, required, @length {min: 1, max: 20000}, doc "A UTF-8 text string containing the clinical content being examined for PHI entities."
  DetectPHI errors include TextSizeLimitExceededException (errorKind client, httpError 400).

Emulator source evidence:
  services/service-com-amazonaws-comprehendmedical-comprehendmedical-20181030/src/ops/detect_phi.rs lines 1961-1965 — the handler calls `crate::service::text_limit::refuse_over_limit(Self::NAME, input.text.as_str())` before analysing.
  services/service-com-amazonaws-comprehendmedical-comprehendmedical-20181030/src/service/text_limit.rs line 99 — `if crate::ops::infer_icd10_cm::text_characters(text) <= limit { return None; }`, with the module doc at lines 35-37 stating the count is "in UTF-16 code units (`crate::ops::infer_icd10_cm::text_characters`)"; `text_limit` at line 48 returns `Some(20_000)` for DetectPHI; the message is built by `crate::service::validation::text_over_limit(limit)` (line 104).
  Same file, lines 137-171 — the crate's own test fixes the wrong rule: "the characters counted are UTF-16 code units, so an astral symbol counts as two", expecting `"\u{1f321}".repeat(2_501)` to be refused by a 5000-limit operation.

## Steps to Reproduce
1. Build and start the emulator from this checkout; point an AWS SDK/CLI `comprehendmedical` client at it.
2. Call DetectPHI with a `Text` of exactly 20000 non-BMP (astral) Unicode code points, e.g. in Python:
     import boto3
     cm = boto3.client("comprehendmedical", endpoint_url="<emulator>")
     cm.detect_phi(Text="\U0001F489" * 20000)
   Expected (AWS): HTTP 200 with `Entities` and a non-empty `ModelVersion`.
   Actual: HTTP 400 TextSizeLimitExceededException, "1 validation error detected: Value at 'text' failed to satisfy constraint: Member must have length less than or equal to 20000".
3. Call it again with 20001 of the same code points. Expected (AWS): that same 400 / TextSizeLimitExceededException with that message. The emulator also refuses here, so the refusal boundary — not the refusal itself — is the defect.
4. Narrow the boundary: 10000 astral code points is accepted, 10001 is refused, showing the limit is being applied to the UTF-16 code-unit count (2 per astral code point) rather than to the code-point count.
5. Same shape on the operations sharing the gate: InferICD10CM / InferRxNorm refuse at 5001 astral code points (10000 limit) and InferSNOMEDCT at 2501 (5000 limit), where AWS refuses only past 10000 and 5000 code points respectively.
6. Replay the behavioral check directly: comprehendmedical.detect-phi-text-limit-counts-code-points.
