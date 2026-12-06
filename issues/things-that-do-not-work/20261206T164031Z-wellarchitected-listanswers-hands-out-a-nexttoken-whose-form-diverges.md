Issue-Source: trace-sweep-divergence
Issue-Trace: wellarchitected-pagination-and-limit-validation
Issue-Step: task#7
Issue-Severity: LOW
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: wellarchitected-pagination-and-limit-validation
Issue-Shape-Id: com.amazonaws.wellarchitected#WellArchitectedApiServiceLambda
Issue-Key: wellarchitected|ListAnswers|2xx->2xx|$.NextToken
Issue-Commit: 3042db7784c9ade8508bcd149da7bcdb2ac06a50

# ListAnswers hands out a NextToken whose form diverges from the continuation token AWS issues

> _Note: this issue was identified against the code base at commit `3042db7784c9ade8508bcd149da7bcdb2ac06a50`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListAnswers

## Description
Cause 1 of 1: the `NextToken` ListAnswers hands back on a short page (MaxResults smaller than the selected question set) is rendered in a form the corpus's shaped assertion for that member rejects. (fixture wellarchitected-pagination-and-limit-validation, step task#7)

AWS: Smithy (services/service-com-amazonaws-wellarchitected-wellarchitectedapiservicelambda/smithy-model/com-amazonaws-wellarchitected-wellarchitectedapiservicelambda.json): ListAnswers is GET /workloads/{WorkloadId}/lensReviews/{LensAlias}/answers, success 200, @paginated(inputToken: NextToken, outputToken: NextToken, pageSize: MaxResults); the output member NextToken targets NextToken, a string whose only stated constraint is @pattern(^[A-Za-z0-9+\/=_-]+$), documented as "The token to use to retrieve the next set of results". The model says nothing further about the value, so for its FORM this is recorded behavior only: the recorded AWS response for this step is HTTP 200 and the corpus asserts $.NextToken by SHAPE rather than literally (expected value reported as '<shaped-not-asserted>'), because the literal bytes of a continuation token are per-run. The requirement is therefore the token's shape class, not its bytes: ListAnswers must hand back an opaque continuation token of the same form AWS's own ListAnswers token has, and the emulator's value does not satisfy that shaped assertion. Hypothesis: the shape class recorded for an AWS Well-Architected NextToken is base64 over the STANDARD alphabet (A-Za-z0-9, '+', '/', with '=' padding) — the alphabet the modeled pattern was written around — whereas the emulator renders its token over the URL-safe alphabet, so the characters '-' and '_' it contains fall outside the recorded class even though they are inside the modeled @pattern. The status (200), the AnswerSummaries page itself and every other member of the response agree; only the token's rendering diverges.

Emulator: answers HTTP 200 with $.NextToken set to an 85-character string of the form shown in the evidence — base64 over the URL-SAFE alphabet (A-Za-z0-9, '-', '_') with its '=' padding, decoding to a 12-byte derived nonce followed by an AES-GCM sealing (plus 16-byte tag) of a one-member JSON cursor {"q": "<QuestionId>"}. The value is deterministic (the key and the nonce are both derived from constants and from the cursor), round-trips correctly through the emulator's own decoder, and satisfies the modeled @pattern — but its character set and length class are the emulator's own sealing scheme, not the form the recording shows for this member, which is what the shaped assertion compares.

Why: a client that treats NextToken as opaque and hands it straight back is unaffected, but anything that depends on the token's FORM breaks across AWS and the emulator: a test or a recorded-interaction harness that asserts the shape of the continuation token (exactly what this corpus step does), a client that stores a token in a column or a cache keyed by a stricter base64 charset, a proxy or log pipeline that validates or re-encodes the value, or a transport that round-trips the token through a decoder of the standard alphabet. Such a client passes against AWS and fails against the emulator, and a client developed against the emulator's token form sees a differently shaped value in production for the same request.

Fix: the single place this service renders a sealed cursor, not the pagination logic (the cursor contents, the start-exclusive resume point, the page cut and the decision to emit a token at all are all correct: the token appears exactly when the selection does not fit the requested page). The rendering belongs in the service's cursor-token encoder — the base64 coder `cursor_coder` that `seal_cursor` writes through — which must render the envelope in the alphabet AWS's own continuation tokens for this service use, so the issued value falls in the recorded shape class while remaining inside the modeled @pattern(^[A-Za-z0-9+\/=_-]+$). The matching decoder must keep accepting a token in either rendering so a cursor handed out before the change still opens rather than being refused as unparsable, and the token must stay a deterministic function of the position so one position remains one token. Nothing about the cursor document, the sealing or the refusal path for a token this service did not issue needs to change.

Traces: wellarchitected-pagination-and-limit-validation#task#7 (ListAnswers, expected 200 / actual 200, $.NextToken diverges). Emulator source of the rendering: services/service-com-amazonaws-wellarchitected-wellarchitectedapiservicelambda/src/state/cursor_token.rs lines 73-120 (`cursor_coder`, which selects base64 URL_SAFE, and `seal_cursor`, which encodes the nonce+sealed cursor through it), reached from src/state/refusals.rs lines 220-243 and 554-558 (`encode_cursor` / `encode_keyed_cursor` / `encode_question_token`) and lines 626-656 (`question_page`, which mints the page's token), which src/ops/list_answers.rs lines 267-306 returns as ListAnswersOutput$NextToken. Related but not covering this step: open issue 20261120T200450Z-wellarchitected-listanswers-refuses-an-undefined-pillarid-with-a-constant.md is the same fixture and operation but owns step task#6 (the ValidationException wording for an undefined PillarId) and carries that step's replay key, not this one's; 20261205T053825Z-wellarchitected-listlenses-reports-wrong-catalog-metadata-for-aws.md is ListLenses catalog metadata.

## Evidence
Replay of fixture wellarchitected-pagination-and-limit-validation, step task#7, operation ListAnswers, verdict mismatch (expected_status 200, actual_status 200), divergence_key service=wellarchitected|ListAnswers|status=200->200|keys=$.NextToken:

  $.NextToken: value_mismatch (expected '<shaped-not-asserted>', got '0-fTQqXNZcwpCb8zNIbwFyZUUtZ6DDfLOISR3LE6ylbm4MirkR8HZnmkyvAz8xT_MdBzJI6_LMfIWObgXTs=')

Expected (AWS, recorded): HTTP 200 whose NextToken is an opaque continuation token asserted by SHAPE rather than literally, because its bytes are per-run — i.e. the member must be a token of the form AWS issues for this operation.
Actual (emulator): HTTP 200 whose NextToken is an 85-character base64 string over the URL-SAFE alphabet (A-Za-z0-9 plus '-' and '_') with '=' padding; the recorded value in the detail above contains '-' at index 1 and '_' twice, characters that the modeled @pattern(^[A-Za-z0-9+\/=_-]+$) permits but that the recorded shape class for this member does not, so the shaped assertion fails. Everything else in the response (status, AnswerSummaries, WorkloadId, LensAlias, LensArn) matches.

Note on what is NOT being claimed: the exact token bytes are not a requirement and are not asserted here — the corpus asserts the member by shape precisely so a per-run token passes. The emulator's token is also deterministic rather than random (its key and nonce are derived from constants), so this is a difference in the token's FORM, not a run-to-run value difference.

## Steps to Reproduce
1. Start the emulator from this checkout and point an AWS client at it.
2. Create a workload with an AWS-official lens associated (as the fixture's earlier steps do), so a live lens review with a multi-question catalog exists.
3. Ask for a page smaller than the lens's question set, so the read must hand back a continuation token:
   GET /workloads/<workloadId>/lensReviews/wellarchitected/answers?MaxResults=1
   (aws wellarchitected list-answers --workload-id <id> --lens-alias wellarchitected --max-results 1)
4. Inspect NextToken in the 200 response: it is base64 over the URL-safe alphabet (contains '-' and/or '_', padded with '='), e.g. '0-fTQq...Ts=', rather than a token of the form AWS issues for this operation, so an assertion on the token's shape fails.
5. Equivalent replay: replay fixture wellarchitected-pagination-and-limit-validation and inspect step task#7.
