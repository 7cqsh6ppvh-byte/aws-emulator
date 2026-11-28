Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: 273664a55cf22b124742c38b3bbbae157adea818

# ScanSbom refusals drop the modeled ValidationException's required `reason` (and `fields`)

_Filed: 2026-11-28T22:21:49Z_
_Operation: ScanSbom | Class: error-response_

> _Note: this issue was identified against the code base at commit `273664a55cf22b124742c38b3bbbae157adea818`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`ScanSbom` declares the service's own `com.amazonaws.inspectorscan#ValidationException`, whose `reason` member is `@required` and whose enum values (`CANNOT_PARSE`, `UNSUPPORTED_SBOM_TYPE`, `FIELD_VALIDATION_FAILED`, `OTHER`, `UNKNOWN_OPERATION`) are exactly the classification the handler already computes internally. Every refusal path in the handler nevertheless routes through the SYNTHETIC framework shape `smithy.framework#ValidationException`, which carries `message` and nothing else, so the 400 body a client receives is missing a member the model marks required.

The handler is not short of the information: `SbomDefect` (src/ops/scan_sbom.rs:383-401) already distinguishes `CannotParse`, `UnsupportedFormat`, `InvalidValue` and `TooManyComponents` — a 1:1 map onto `CANNOT_PARSE` / `UNSUPPORTED_SBOM_TYPE` / `FIELD_VALIDATION_FAILED` — and then discards that class, folding it into the `message` string only.

The inconsistency is inside one file: the sibling failure constructor `internal()` DOES use the modeled shape and explicitly fills that shape's `@required` `reason` from the model's own enum, while `refused()` right above it bypasses the modeled `ValidationException` variant that the generated `ScanSbomErrorModeled` enum declares and never constructs. The generated variant `ScanSbomErrorModeled::ValidationException(ValidationException)` (src/ops/scan_sbom.rs:123) is dead code as a result.

## Evidence

Smithy model (smithy_query query="shape" shape="ValidationException"):
  "ValidationException": {"errorKind": "client", "httpError": 400, "members": {"message": {"target": "String", "required": true}, "reason": {"target": "ValidationExceptionReason", "required": true, "type": "enum", "doc": "<p>The reason for the validation failure.</p>"}, "fields": {"target": "ValidationExceptionFields", "type": "list", "doc": "<p>The fields that failed validation.</p>"}}}
  "ValidationExceptionReason": {"type": "enum", "values": ["UNKNOWN_OPERATION", "CANNOT_PARSE", "FIELD_VALIDATION_FAILED", "UNSUPPORTED_SBOM_TYPE", "OTHER"]}

Handler side — the refusal bypasses the modeled shape, services/service-com-amazonaws-inspectorscan-inspectorscan/src/ops/scan_sbom.rs:436-445:
  "/// The model marks `ValidationException$reason` required, which the modeled shape cannot leave out, so the refusal is rendered through the error channel that carries the message alone"
  "fn refused(message: impl Into<String>) -> ScanSbomError {"
  "    crate::scaffolded::Scaffolded::validation(message)"
  "}"

Sibling path in the SAME file DOES honour the same modelled constraint, scan_sbom.rs:463-473:
  "fn internal(message: impl Into<String>) -> ScanSbomError {"
  "    ScanSbomErrorModeled::InternalServerException(InternalServerException {"
  "        message: message.into(),"
  "        // From the model's `InternalServerExceptionReason` enum"
  "        reason: \"OTHER\".to_string(),"

This crate's own guidance states the rule the refusal path breaks, services/service-com-amazonaws-inspectorscan-inspectorscan/src/scaffolded.rs:215-220:
  "/// If this service's model declares its own `ValidationException` (or another"
  "/// client-input error) use THAT: the modeled shape may carry members beyond"
  "/// `message` — a `reason`, a field list — and a real client reads them. When the"
  "/// operation already lists it, it is a plain variant on the generated error enum;"

The class is computed and then thrown away, scan_sbom.rs:383-401 (`enum SbomDefect`): variants `CannotParse`, `UnsupportedFormat(&'m str)`, `InvalidValue(&'m str)`, `TooManyComponents(usize)`; only `condition()`/`message()` (scan_sbom.rs:407-423) consume them.

Test coverage of the CURRENT shape: tests/all/scan_sbom_refusal_reason.rs:298-304 asserts `members == vec!["message".to_string()]`, i.e. the body carries `message` alone; tests/all/scan_sbom_refusal_body.rs pins the same. Those tests encode the handler's choice, not the model's `@required reason`.

The already-fixed bootstrap issue for this service also asked for modeled-shape errors: "must be constructible and serialize with the modeled shape (`message`, and `reason`/`fields` where the model declares them)" (20261021T210841Z-bootstrap-service-com-amazonaws-inspectorscan-inspectorscan.md, Description).

## Steps to Reproduce

1. POST /scan/sbom with `{"sbom": {}}` (a document stating no `bomFormat`).
2. Observe HTTP 400 with body `{"__type": "ValidationException", "message": "Input SBOM failed validation: Invalid value for \"bomFormat\""}`.
3. Compare with the model: `smithy_query(query="shape", shape="ValidationException")` marks `reason` (a `ValidationExceptionReason` enum) `@required`; the body carries no `reason` member at all, so a client deserializing the modeled shape has no required member to read.
4. Contrast with a server fault from the same handler (`internal()`, scan_sbom.rs:463-473), which does construct the modeled `InternalServerException` and sets its `@required` `reason` to a value from the model's enum.
