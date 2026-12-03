Issue-Source: trace-sweep-divergence
Issue-Trace: xray-trace-ingestion-and-query
Issue-Step: task#6
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: xray-trace-ingestion-and-query
Issue-Shape-Id: com.amazonaws.xray#AWSXRay
Issue-Key: xray|PutTraceSegments|2xx->2xx|$.UnprocessedTraceSegments[*].Message
Issue-Commit: 6f0775f73658400031bd14c80e90f865638d8ede

# xray PutTraceSegments mis-words the ParseError rejection: "Invalid entity." instead of "Invalid segment."

> _Note: this issue was identified against the code base at commit `6f0775f73658400031bd14c80e90f865638d8ede`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutTraceSegments

## Description
ONE net-new root cause in the xray service, found by replaying the wire fixture corpus simparity-wire-aws-v1 (24 fixtures, 135 steps, 112 passed, 11 divergence clusters, all on xray). xray is bootstrapped and answering, so this is a fidelity defect, not a bootstrap gap. This cluster is the only one of the eleven carrying neither a stub_path nor an owned_by.

RELATED, NOT COVERING: 20261127T143255Z-xray-6-net-new-behavioral-causes-puttracesegments-skips.md is RESOLVED (status fixed) and so covers nothing; it addressed the per-document MissingEndTime/InvalidId refusal classes and the entity-level ParseError wording, and the remaining wire divergence below shows the ParseError prefix is still assigned to the wrong rejection class. 20261127T200142Z-xray-trace-ingest-and-statistics-reads-empty-batch.md owns the WHOLE-REQUEST empty-batch refusal for the same operation (and is listed as owner of ten other clusters in this replay), not the per-document message wording.

Cause 1 of 1: a submitted segment document that cannot be parsed at all is reported in UnprocessedTraceSegments with the wrong fixed message prefix.
AWS: Smithy (services/service-com-amazonaws-xray-awsxray/smithy-model/com-amazonaws-xray-awsxray.json) models PutTraceSegments as POST /TraceSegments, success 200, input TraceSegmentDocuments (required, TraceSegmentDocumentList), output UnprocessedTraceSegments (UnprocessedTraceSegmentList), errors InvalidRequestException (HTTP 400) and ThrottledException (429). UnprocessedTraceSegment carries Id ("The segment's ID"), ErrorCode ("The error that caused processing to fail") and Message ("The error message"); the model publishes no value set for ErrorCode or Message, so the texts are recorded behavior only. Recorded behavior: a document the service could not read is reported per-document (the call itself still answers HTTP 200) with ErrorCode = "ParseError" and Message = "Invalid segment. ErrorCode: ParseError" — i.e. the fixed text "Invalid segment. ErrorCode: " followed by a restatement of the ErrorCode value. Nothing in that message comes from the request or from state; the only variable part is the code that follows the prefix.
Emulator: the same step answers HTTP 200 with ErrorCode "ParseError" (correct) but Message = "Invalid entity. ErrorCode: ParseError" — the fixed prefix is "Invalid entity. ErrorCode: " where AWS uses "Invalid segment. ErrorCode: ". The crate defines BOTH prefixes (crate::state::INVALID_ENTITY_MESSAGE_PREFIX = "Invalid entity. ErrorCode: " and crate::state::INVALID_SEGMENT_MESSAGE_PREFIX = "Invalid segment. ErrorCode: ") and splits them on its own rule — a document it cannot read as an entity at all takes the "Invalid entity" prefix, while a document that IS an entity object but breaks a member rule takes "Invalid segment". The recording shows AWS does not make that split for the ParseError class: an unreadable document is still reported as an invalid SEGMENT. So crate::state::SegmentRejection::unparseable (reached from crate::state::parse_segment_document, which services/service-com-amazonaws-xray-awsxray/src/ops/put_trace_segments.rs calls per document) picks the wrong one of the crate's two prefixes.
Why: the error message is a requirement. Per-document rejections are the ONLY channel PutTraceSegments has for a bad document — the call returns 200 either way — so a client, agent or daemon that classifies its own instrumentation failures by matching the reported Message (the usual pattern, since ErrorCode is not an enum in the model and the message is the only human-readable statement of what failed) sees a sentence AWS never emits. Its parse-failure branch does not fire, an unparseable document is silently counted as "some other failure", and a test asserting AWS's wording cannot pass against the emulator.
Fix: the per-document rejection constructor for the parse class — crate::state::SegmentRejection::unparseable and the prefix choice it makes between crate::state::INVALID_ENTITY_MESSAGE_PREFIX and crate::state::INVALID_SEGMENT_MESSAGE_PREFIX, as consumed by crate::state::parse_segment_document and serialized by the PutTraceSegments handler's UnprocessedTraceSegment mapping. A ParseError rejection must lead with the "Invalid segment. ErrorCode: " text and then restate the code; whether the "Invalid entity" prefix is used for any class at all should be re-derived from recordings rather than from the entity-vs-member distinction the module currently invents.
Traces: xray-trace-ingestion-and-query#task#6.

## Evidence
Replay summary (trace_set_id simparity-wire-aws-v1): emulator_up true, bootstrap_signal false, steps_total 135, steps_passed 112, steps_mismatched 23, steps_diverged 15, score_pct 83.0, divergence_count 11 — every cluster on service "xray"; ten carry an owned_by and were skipped as already filed.

Cause 1 — fixture xray-trace-ingestion-and-query, step task#6, operation PutTraceSegments, verdict mismatch, expected_status 200, actual_status 200 (divergence_key service=xray|PutTraceSegments|status=200->200|keys=$.UnprocessedTraceSegments[0].Message), affected_count 1:
  $.UnprocessedTraceSegments[0].Message: value_mismatch (expected 'Invalid segment. ErrorCode: ParseError', got 'Invalid entity. ErrorCode: ParseError')

Only the Message diverges: the HTTP status (200), the shape of UnprocessedTraceSegments and the sibling ErrorCode member ('ParseError') all match, so the rejection is classified correctly and only its fixed text is wrong. In the expected message, 'Invalid segment. ErrorCode: ' is fixed text and 'ParseError' is the code restated from the rejection's own ErrorCode; no part of it is taken from the request or from emulator state, so no per-run value is involved. The emulator's substituted fixed text 'Invalid entity. ErrorCode: ' is the crate's own constant INVALID_ENTITY_MESSAGE_PREFIX (services/service-com-amazonaws-xray-awsxray/src/state.rs line 176); the correct constant INVALID_SEGMENT_MESSAGE_PREFIX already exists on line 182 and is used for the member-rule rejection classes instead.

## Steps to Reproduce
1. git_clone, then replay_wire_corpus (it builds and boots the emulator from the checkout); confirm emulator_up true and bootstrap_signal false.
2. POST /TraceSegments (xray.PutTraceSegments) with TraceSegmentDocuments containing one document that cannot be read as a segment at all — text that is not JSON, or JSON that is not an object (an array, a number, a bare string).
3. Observe HTTP 200 (correct) with UnprocessedTraceSegments[0].ErrorCode = 'ParseError' (correct) but UnprocessedTraceSegments[0].Message = 'Invalid entity. ErrorCode: ParseError' instead of AWS's 'Invalid segment. ErrorCode: ParseError'.
4. Re-replay xray-trace-ingestion-and-query#task#6 to confirm the cause is closed.
