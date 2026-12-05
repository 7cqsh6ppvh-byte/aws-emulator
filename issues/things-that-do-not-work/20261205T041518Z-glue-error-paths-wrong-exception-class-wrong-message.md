Issue-Source: trace-sweep-divergence
Issue-Trace: glue-glossary-error-paths
Issue-Step: task#1
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: glue-glossary-error-paths glue-glossary-idempotent-create-and-invalid-delete glue-not-found-error-paths glue-glossary-term-lifecycle glue-data-catalog-export-configuration-validation-errors glue-tsd-expression-filter-mistakes glue-connection-type-catalog glue-gjwr-traj-hand-written-job-definition-refusals
Issue-Shape-Id: com.amazonaws.glue#AWSGlue
Issue-Key: glue|GetGlossary|4xx->4xx|$.Message
Issue-Key: glue|GetGlossary|4xx->4xx|$.__type
Issue-Key: glue|GetGlossaryTerm|4xx->4xx|$.Message
Issue-Key: glue|GetGlossaryTerm|4xx->4xx|$.__type
Issue-Key: glue|CreateGlossaryTerm|4xx->4xx|$.Message
Issue-Key: glue|CreateGlossaryTerm|4xx->4xx|$.__type
Issue-Key: glue|DeleteGlossary|2xx->4xx|$
Issue-Key: glue|DeleteGlossary|2xx->4xx|status
Issue-Key: glue|PutDataCatalogExportConfiguration|4xx->2xx|$.Message
Issue-Key: glue|PutDataCatalogExportConfiguration|4xx->2xx|$.__type
Issue-Key: glue|PutDataCatalogExportConfiguration|4xx->2xx|status
Issue-Key: glue|GetTables|4xx->2xx|$.Message
Issue-Key: glue|GetTables|4xx->2xx|$.__type
Issue-Key: glue|GetTables|4xx->2xx|status
Issue-Key: glue|DescribeConnectionType|4xx->4xx|$.Message
Issue-Key: glue|CreateJob|4xx->4xx|$.message
Issue-Commit: af81b4024dd28e8b764114ddda112f8558e3df2c

# Glue error paths: wrong exception class, wrong message, or no refusal at all (8 causes)

> _Note: this issue was identified against the code base at commit `af81b4024dd28e8b764114ddda112f8558e3df2c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetGlossary

## Description
Eight net-new refusal-path causes in the glue emulator. Three families: the business-glossary operations pre-validate their identifier against the modeled pattern and answer ValidationException where AWS looks the entity up and answers EntityNotFoundException (or succeeds); two operations accept an invalid request with 200 where AWS refuses it with InvalidInputException; and three refusals carry emulator-authored message text.

Cause 1 of 8: GetGlossary on an absent glossary answers ValidationException instead of EntityNotFoundException.
AWS: Smithy GetGlossary models Identifier (GlossaryId, length 1-36, pattern ^[a-z0-9]+$) and lists EntityNotFoundException ('A specified entity does not exist', client error, HTTP 400) among its errors. The recording shows that AWS does NOT enforce that pattern server-side: an identifier that violates it is looked up and refused with HTTP 400, __type EntityNotFoundException and Message '{"Message":"Business glossary <identifier> not found."}'. Fixed text: 'Business glossary ' ... ' not found.' wrapped in the recorded JSON-object envelope; the only variable part is the identifier taken verbatim from the request (the recording's sim2real-probe-glue-no-such-glossary-<suffix> value is one run's input, not part of the template).
Emulator: HTTP 400 with __type ValidationException and no Message member at all — it rejects the identifier on the modeled pattern before any lookup, reporting the regex constraint in a lowercase 'message'.
Why: a client distinguishing "glossary gone" from "bad input" branches on the error code; it sees ValidationException and treats a missing glossary as a caller bug, never taking the not-found path (create-if-absent, cleanup-tolerant deletes), and it finds no Message to surface.
Fix: the GetGlossary handler's validation/error mapping — resolve the identifier against glossary state and raise EntityNotFoundException with the service's message instead of enforcing the client-side pattern.
Traces: glue-glossary-error-paths#task#1 (representative); same cluster also glue-glossary-idempotent-create-and-invalid-delete#task#4 and glue-not-found-error-paths#task#4.

Cause 2 of 8: GetGlossaryTerm on an absent term answers ValidationException instead of EntityNotFoundException.
AWS: Smithy GetGlossaryTerm models Identifier (GlossaryTermId, 1-36, ^[a-z0-9]+$) and declares EntityNotFoundException. Recorded: HTTP 400, __type EntityNotFoundException, Message '{"Message":"Business glossary term <identifier> not found."}' — fixed text 'Business glossary term ' ... ' not found.', variable part the requested identifier.
Emulator: HTTP 400 with __type ValidationException and no Message.
Why: same as cause 1 — error-code branching on a missing term takes the wrong path, and the message a client logs or shows is absent.
Fix: the GetGlossaryTerm handler's validation/error mapping.
Traces: glue-glossary-error-paths#task#2; same cluster also glue-not-found-error-paths#task#5.

Cause 3 of 8: CreateGlossaryTerm under an absent glossary answers ValidationException instead of EntityNotFoundException.
AWS: Smithy CreateGlossaryTerm models GlossaryIdentifier (required, GlossaryId, ^[a-z0-9]+$) and declares EntityNotFoundException. Recorded: HTTP 400, __type EntityNotFoundException, Message '{"Message":"Business glossary <glossary identifier> not found."}' — the parent glossary identifier from the request fills the template.
Emulator: HTTP 400 with __type ValidationException and no Message.
Why: a client creating terms into a glossary it expects to exist cannot tell that the parent is missing (which it would fix by creating the glossary) from its own malformed input.
Fix: the CreateGlossaryTerm handler — resolve the parent glossary and raise EntityNotFoundException.
Traces: glue-glossary-error-paths#task#3; same cluster also glue-glossary-term-lifecycle#task#7.

Cause 4 of 8: DeleteGlossary refuses an identifier AWS accepts, so the delete is not idempotent.
AWS: Smithy DeleteGlossary models Identifier (GlossaryId, ^[a-z0-9]+$) with an empty output and does NOT list a validation/not-found error for this shape. Recorded: a DELETE for an identifier that does not match that pattern and names no existing glossary answers HTTP 200 with an empty body — the pattern is not enforced server-side and the delete is a no-op success.
Emulator: HTTP 400 with __type ValidationException and message "1 validation error detected: Value '<identifier>' at 'identifier' failed to satisfy constraint: Member must satisfy regular expression pattern: [a-z0-9]+".
Why: teardown and retry logic relies on delete being idempotent — against the emulator a cleanup pass raises where AWS returns success, so fixtures and client teardown abort.
Fix: the DeleteGlossary handler's input validation — drop the server-side pattern precondition and answer 200 with an empty body for an identifier that resolves to nothing.
Traces: glue-glossary-idempotent-create-and-invalid-delete#task#3.

Cause 5 of 8: PutDataCatalogExportConfiguration accepts a request that omits its required setting.
AWS: Smithy PutDataCatalogExportConfiguration declares InvalidInputException (client error, HTTP 400). Recorded: a put that omits the export setting is refused with HTTP 400, __type InvalidInputException, Message '{"Message":"ExportSetting is required."}' — fixed text naming the missing member, in the recorded JSON-object envelope.
Emulator: HTTP 200 — the request is accepted and no error is raised.
Why: a client that relies on the service to reject an incomplete configuration gets a success for a write that configured nothing, and discovers the gap only later (if at all); negative tests pass vacuously.
Fix: the PutDataCatalogExportConfiguration handler's input validation.
Traces: glue-data-catalog-export-configuration-validation-errors#task#1; same cluster also glue-data-catalog-export-configuration-validation-errors#task#2.

Cause 6 of 8: GetTables accepts a malformed Expression filter instead of refusing it.
AWS: Smithy GetTables models Expression (FilterString, length 0-2048) and declares InvalidInputException. Recorded: an expression with an unbalanced group is refused with HTTP 400, __type InvalidInputException, Message 'Unclosed group near index <n>' followed by a newline and the offending expression — the fixed text is the regex-compiler diagnostic 'Unclosed group near index ', the variable parts are the failing index and the expression taken from the request.
Emulator: HTTP 200 with a normal table listing, as if the filter compiled.
Why: a client building filter expressions programmatically gets silently wrong result sets instead of the error that tells it the expression is broken.
Fix: the GetTables handler's Expression validation (compile the filter before applying it and map the failure to InvalidInputException).
Traces: glue-tsd-expression-filter-mistakes#task#8.

Cause 7 of 8: DescribeConnectionType's refusal for an unknown type carries emulator-authored text.
AWS: Smithy DescribeConnectionType declares ValidationException/InvalidInputException (HTTP 400). Recorded: for a connection type that is not in the catalog the 400 body's Message is exactly 'The connection type is not available.' — wholly fixed text, no variable part.
Emulator: HTTP 400 with Message 'The connection type does not exist.'
Why: the message is part of the contract a client matches on or surfaces to a user; rewritten text breaks message-based assertions and support diagnostics.
Fix: the DescribeConnectionType handler's error message. Related open issue 20261204T140928Z-glue-5-net-new-causes-connection-type-catalog.md covers other DescribeConnectionType clusters but not this fixture/step, so this cause is net-new.
Traces: glue-connection-type-catalog#task#5.

Cause 8 of 8: CreateJob's invalid-WorkerType message lists the enum value set with duplicates.
AWS: Smithy WorkerType is an enum with 23 distinct values (Standard, G.025X, G.1X, G.2X, G.4X, G.8X, G.12X, G.16X, Z.2X, R.1X, R.2X, R.4X, R.8X and the .GRAVITON variants). Recorded refusal: HTTP 400 with message "1 validation error detected: Value '<value>' at 'workerType' failed to satisfy constraint: Member must satisfy enum value set: [<each enum value, once>]" — the fixed text is the constraint sentence, the variable parts are the rejected value from the request and the member path; the value set is the enum, each member appearing exactly once.
Emulator: the same sentence but with the set rendered with many values repeated (R.4X, R.2X, R.1X, G.12X.GRAVITON, G.1X.GRAVITON, G.2X.GRAVITON, G.16X.GRAVITON, G.16X, G.4X.GRAVITON, G.12X, G.8X.GRAVITON, R.1X.GRAVITON, R.2X.GRAVITON, R.4X.GRAVITON, R.8X.GRAVITON, R.8X each twice), so the bracketed list is longer than the enum.
Why: the message is the contract; a client or test that parses the advertised value set out of the refusal reads a list with duplicates and a different length than AWS reports. Hypothesis: the validator renders both the enum's names and its wire values into one list instead of de-duplicating.
Fix: the CreateJob input validation's enum-set message rendering.
Traces: glue-gjwr-traj-hand-written-job-definition-refusals#task#4.

## Evidence
Replay of trace set simparity-wire-aws-v1 (232 fixtures, 1709 steps, 92.1%). Expected vs actual per cause:

1) GetGlossary, glue-glossary-error-paths#task#1 — expected 400 __type 'EntityNotFoundException' with Message '{"Message":"Business glossary sim2real-probe-glue-no-such-glossary-dcfd0705 not found."}'; actual 400 __type 'ValidationException', $.Message missing. Also glue-glossary-idempotent-create-and-invalid-delete#task#4, glue-not-found-error-paths#task#4.

2) GetGlossaryTerm, glue-glossary-error-paths#task#2 — expected 400 __type 'EntityNotFoundException', Message '{"Message":"Business glossary term sim2real-probe-glue-no-such-term-dcfd0705 not found."}'; actual 400 __type 'ValidationException', $.Message missing. Also glue-not-found-error-paths#task#5.

3) CreateGlossaryTerm, glue-glossary-error-paths#task#3 — expected 400 __type 'EntityNotFoundException', Message '{"Message":"Business glossary sim2real-probe-glue-no-such-glossary-dcfd0705 not found."}'; actual 400 __type 'ValidationException', $.Message missing. Also glue-glossary-term-lifecycle#task#7.

4) DeleteGlossary, glue-glossary-idempotent-create-and-invalid-delete#task#3 — expected 200 with body {}; actual 400 {'__type': 'ValidationException', 'message': "1 validation error detected: Value '5717528f-b8c0-4dc5-ba4c-4a3bc7ad0a29' at 'identifier' failed to satisfy constraint: Member must satisfy regular expression pattern: [a-z0-9]+"}.

5) PutDataCatalogExportConfiguration, glue-data-catalog-export-configuration-validation-errors#task#1 — expected 400 __type 'InvalidInputException', Message '{"Message":"ExportSetting is required."}'; actual 200 with neither member. Also task#2 of the same fixture.

6) GetTables, glue-tsd-expression-filter-mistakes#task#8 — expected 400 __type 'InvalidInputException', Message 'Unclosed group near index 15\nandes_3_0_(data'; actual 200.

7) DescribeConnectionType, glue-connection-type-catalog#task#5 — expected 400 $.Message 'The connection type is not available.'; actual 400 $.Message 'The connection type does not exist.'

8) CreateJob, glue-gjwr-traj-hand-written-job-definition-refusals#task#4 — expected 400 $.message "1 validation error detected: Value 'G.1x' at 'workerType' failed to satisfy constraint: Member must satisfy enum value set: [R.4X, R.2X, R.1X, G.8X, G.12X.GRAVITON, G.1X.GRAVITON, G.2X.GRAVITON, G.4X, G.16X.GRAVITON, G.16X, G.025X, G.4X.GRAVITON, G.2X, G.1X, G.12X, G.8X.GRAVITON, R.1X.GRAVITON, R.2X.GRAVITON, R.4X.GRAVITON, Z.2X, R.8X.GRAVITON, R.8X, Standard]"; actual the same sentence with 39 bracketed entries, many duplicated (R.4X, R.4X, R.2X, R.2X, R.1X, R.1X, ... R.8X.GRAVITON, R.8X, Standard).

## Steps to Reproduce
1. git clone the repo and boot the emulator built from it.
2. Replay the simparity-wire-aws-v1 wire corpus against it.
3. Causes 1-3: replay fixture glue-glossary-error-paths steps task#1 (GetGlossary), task#2 (GetGlossaryTerm) and task#3 (CreateGlossaryTerm) with an identifier that names no glossary/term and compare __type and Message against the recording.
4. Cause 4: replay glue-glossary-idempotent-create-and-invalid-delete step task#3 (DeleteGlossary with a UUID-form identifier) and check for 200 with an empty body.
5. Cause 5: replay glue-data-catalog-export-configuration-validation-errors steps task#1 and task#2 (PutDataCatalogExportConfiguration omitting the export setting) and check for the 400 InvalidInputException.
6. Cause 6: replay glue-tsd-expression-filter-mistakes step task#8 (GetTables with an unbalanced-group Expression) and check for the 400 InvalidInputException.
7. Cause 7: replay glue-connection-type-catalog step task#5 (DescribeConnectionType for an unknown connection type) and compare the Message text.
8. Cause 8: replay glue-gjwr-traj-hand-written-job-definition-refusals step task#4 (CreateJob with WorkerType 'G.1x') and compare the bracketed enum value set in the message.
