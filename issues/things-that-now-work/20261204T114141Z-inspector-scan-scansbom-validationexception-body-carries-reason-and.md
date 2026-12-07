Issue-Source: trace-sweep-divergence
Issue-Trace: inspector-scan-error-sbom-cannot-parse
Issue-Step: task#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: inspector-scan-error-sbom-cannot-parse inspector-scan-error-sbom-missing-required-fields inspector-scan-error-sbom-unsupported-type
Issue-Shape-Id: com.amazonaws.inspectorscan#InspectorScan
Issue-Key: inspector-scan|ScanSbom|4xx->4xx|$.reason
Issue-Key: inspector-scan|ScanSbom|4xx->4xx|$.fields
Issue-Commit: 204d449b94cbe2655ad7f60226fb654bb4ab4e80

# inspector-scan ScanSbom ValidationException body carries reason and fields members the recorded AWS response does not return

> _Note: this issue was identified against the code base at commit `204d449b94cbe2655ad7f60226fb654bb4ab4e80`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ScanSbom

## Description
ScanSbom refuses a defective input SBOM with the right status, the right error code and the right message, but it serializes a LARGER ValidationException body than AWS does: the emulator adds top-level `reason` (and, on the member-located paths, `fields`) members that the recorded AWS wire response for this operation does not carry at all. Every recorded ScanSbom validation refusal in the corpus carries `message` only; the emulator's body carries `message` plus the extra members. This is one fault — the shape the refusal is rendered as — showing up on the two refusal paths `SbomDefect` classifies, so both causes below are closed by the same change to how this operation's ValidationException is built/serialized.

Cause 1 of 2 — the unparseable-document path adds `reason`.
AWS: recorded behavior only. The recorded response for a `sbom` document nothing can be read as a BOM is HTTP 400, error code `ValidationException`, with a body whose only member is `message`; the message is the fixed text `Input SBOM failed validation: ` followed by the condition clause for the defect class (`Invalid json` here) — fixed text with no value taken from the request or from state. The replay reports no divergence on the status, the error code or the message, so those already match; the divergence is confined to the body's member set ($.reason). Note that the service's Smithy model marks ValidationException.reason required (Smithy: ValidationException members message (required), reason (required, enum ValidationExceptionReason: UNKNOWN_OPERATION | CANNOT_PARSE | FIELD_VALIDATION_FAILED | UNSUPPORTED_SBOM_TYPE | OTHER), fields (optional, list of ValidationExceptionField{name,message})); the recorded wire response nevertheless omits it, and the wire recording is what a client observes, so the recorded body is the requirement. Hypothesis: the real service renders this operation's refusals through its generic message-only error channel rather than through the fully populated modeled shape.
Emulator: answers HTTP 400 `ValidationException` with the same message but an additional top-level member `reason` whose value is the string `CANNOT_PARSE` (replay: `$.reason: type_mismatch (expected None, got 'CANNOT_PARSE')`).
Why: a client that branches on the presence of `reason` — or that round-trips the error body and compares it, or that uses a strict/unknown-member-rejecting decoder — behaves differently against the emulator than against AWS: locally it takes the classified branch, against AWS it takes the no-reason branch, so error handling written and tested against the emulator is exercised on a path AWS never produces, and the defect only surfaces in production.
Fix: the ValidationException construction/serialization for this operation — the shared `refused()` helper and the `SbomDefect::reason()` it is fed, in this operation's handler module (the refusal-building section of the ScanSbom handler). The member set the refusal is rendered with must match the recorded wire body; the status, code and message text must stay as they are.
Traces: inspector-scan-error-sbom-cannot-parse#task#1.

Cause 2 of 2 — the member-located refusal paths add both `reason` and `fields`.
AWS: recorded behavior only. For a document whose defect is located at a named CycloneDX member — a missing/invalid required member, or a document stating a BOM format or revision this operation does not scan — the recorded response is again HTTP 400, error code `ValidationException`, with `message` as the only body member. The message is again the fixed prefix `Input SBOM failed validation: ` plus the condition clause, whose variable part is the offending member's name as CycloneDX spells it (e.g. `Invalid value for "<member>"`), taken from the request document; the limit clause's number comes from the service's own ceiling. Smithy models `fields` (list of {name,message}) and the required `reason` on this shape, but the recording carries neither.
Emulator: answers HTTP 400 `ValidationException` with the same message plus a top-level `reason` of `FIELD_VALIDATION_FAILED` and a top-level `fields` array naming the member, e.g. `[{"name": "bomFormat", "message": "Invalid value for \"bomFormat\""}]` (replay: `$.fields: type_mismatch (expected None, got [...])` and `$.reason: type_mismatch (expected None, got 'FIELD_VALIDATION_FAILED')`). The same cluster covers the unsupported-SBOM-type recording, where the emulator classifies the refusal `UNSUPPORTED_SBOM_TYPE` instead — same extra member set, different value.
Why: same client consequence as cause 1, and worse for `fields`: a client that reads `fields[].name` to point a user at the offending SBOM member gets a member name from the emulator and nothing from AWS, so a UI or remediation path built on it is silently empty in production.
Fix: same component as cause 1 — `refused()` / `field_validation_failed()` / `SbomDefect::failed_fields()` in the ScanSbom handler's refusal section; the member set must follow the recorded wire body for every refusal class, not just the parse one.
Traces: inspector-scan-error-sbom-missing-required-fields#task#1 (cluster also covers inspector-scan-error-sbom-unsupported-type#task#1).

Not covered by any open issue: the open inspector-scan issues (20261128T031651Z scansbom-parameter-ignored, 20261129T171934Z scansbom-wrong-behavior, 20261202T070421Z scansbom-validation) are all about the 200-response report contents (the `vulnerabilities` array, `ScanRecord.finding_ids` ordering, a nameless carried-over tool component); none of them touches the member set of the 400 ValidationException body.

## Evidence
Replay of the bound wire corpus (trace set simparity-wire-aws-v1) against the emulator built from this checkout: 11 steps, 8 passed, 3 mismatched, score 72.7%. Both mismatch clusters are inspector-scan/ScanSbom and both are extra-member divergences in the 400 body; no stub_path and no owned_by on either.

Cluster 1 — fixture inspector-scan-error-sbom-cannot-parse, step task#1, verdict mismatch, expected_status 400, actual_status 400:
  detail: $.reason: type_mismatch (expected None, got 'CANNOT_PARSE')
  divergence_key: service=inspector-scan|ScanSbom|status=400->400|keys=$.reason
  Expected (recorded AWS body): message only, no `reason`.
  Actual (emulator body): message plus "reason": "CANNOT_PARSE".

Cluster 2 — fixture inspector-scan-error-sbom-missing-required-fields, step task#1, verdict mismatch, expected_status 400, actual_status 400, affected_count 2 (also inspector-scan-error-sbom-unsupported-type#task#1):
  detail: $.fields: type_mismatch (expected None, got [{'name': 'bomFormat', 'message': 'Invalid value for "bomFormat"'}])
          $.reason: type_mismatch (expected None, got 'FIELD_VALIDATION_FAILED')
  divergence_key: service=inspector-scan|ScanSbom|status=400->400|keys=$.fields,$.reason
  Expected (recorded AWS body): message only, no `reason`, no `fields`.
  Actual (emulator body): message plus "reason": "FIELD_VALIDATION_FAILED" and a one-entry "fields" array naming the failing CycloneDX member.

Status (400), error code (ValidationException) and message text are NOT in the divergence key set for either cluster, so they match the recording; the whole divergence is the extra body members.

Emulator source of the extra members (services/service-com-amazonaws-inspectorscan-inspectorscan/src/ops/scan_sbom.rs): `refused()` at lines 506-517 always sets `reason` and passes `fields` through; `SbomDefect::reason()` at lines 455-461 maps CannotParse -> CANNOT_PARSE, UnsupportedFormat -> UNSUPPORTED_SBOM_TYPE, InvalidValue/TooManyComponents -> FIELD_VALIDATION_FAILED; `SbomDefect::failed_fields()` at lines 467-477 builds the `fields` entry; `field_validation_failed()` at lines 522-525. The doc comment at lines 496-505 states this is deliberate because the model marks `reason` required — the recorded wire response disagrees with that model, and the recording is what clients see.

Smithy model consulted: services/service-com-amazonaws-inspectorscan-inspectorscan/smithy-model/com-amazonaws-inspectorscan-inspectorscan.json — ScanSbom POST /scan/sbom, errors AccessDeniedException(403), InternalServerException(500), ThrottlingException(429), ValidationException(400); ValidationException{message required, reason required (ValidationExceptionReason), fields optional (ValidationExceptionField{name required, message required})}.

## Steps to Reproduce
1. Build and boot the emulator from this checkout.
2. Cause 1: POST /scan/sbom with a `sbom` document that cannot be read as a BOM at all (e.g. {"outputFormat":"CYCLONE_DX_1_5","sbom":"not-an-object"}). Observe HTTP 400 with x-amzn-errortype ValidationException and a body carrying `message` AND `"reason":"CANNOT_PARSE"`; the recorded AWS response for the same request carries `message` only. Replay fixture inspector-scan-error-sbom-cannot-parse, step task#1.
3. Cause 2: POST /scan/sbom with a document missing/invalidating a required CycloneDX member (e.g. {"outputFormat":"CYCLONE_DX_1_5","sbom":{"specVersion":"1.5","version":1,"components":[]}} — no `bomFormat`). Observe HTTP 400 ValidationException whose body carries `message`, `"reason":"FIELD_VALIDATION_FAILED"` and a `fields` array naming the member; the recording carries `message` only. Replay fixture inspector-scan-error-sbom-missing-required-fields, step task#1, and inspector-scan-error-sbom-unsupported-type, step task#1 (a document stating a BOM format/revision this operation does not scan), which diverges the same way with reason UNSUPPORTED_SBOM_TYPE.
4. Re-replay the wire corpus: all three steps must pass with the status, error code and message unchanged and the body reduced to the recorded member set.
