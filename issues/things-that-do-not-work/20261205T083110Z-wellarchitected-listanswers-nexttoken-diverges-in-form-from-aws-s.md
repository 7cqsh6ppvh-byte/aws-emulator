Issue-Source: trace-sweep-divergence
Issue-Trace: wellarchitected-pagination-and-limit-validation
Issue-Step: task#7
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: wellarchitected-pagination-and-limit-validation
Issue-Shape-Id: com.amazonaws.wellarchitected#WellArchitectedApiServiceLambda
Issue-Key: wellarchitected|ListAnswers|2xx->2xx|$.NextToken
Issue-Commit: 339525fde50f5f62094ff122ef6e6652afa692c4

# ListAnswers NextToken diverges in form from AWS's continuation token

> _Note: this issue was identified against the code base at commit `339525fde50f5f62094ff122ef6e6652afa692c4`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListAnswers

## Description
Cause 1 of 1: the continuation token ListAnswers hands out for a partial page does not have the form AWS's NextToken has for this operation, so the step's shaped assertion on $.NextToken fails even though the status (200) and the whole answer page match. (fixture wellarchitected-pagination-and-limit-validation, step task#7)

AWS: Smithy (services/service-com-amazonaws-wellarchitected-wellarchitectedapiservicelambda/smithy-model/com-amazonaws-wellarchitected-wellarchitectedapiservicelambda.json): ListAnswersOutput$NextToken targets com.amazonaws.wellarchitected#NextToken, a string with @pattern(^[A-Za-z0-9+\/=_-]+$) and NO length bound, documented only as "The token to use to retrieve the next set of results"; ListAnswersInput$NextToken is the same shape, bound @httpQuery("NextToken"). The model therefore constrains the alphabet and nothing else, so for the token's FORM this is recorded behavior only: the recorded AWS response for this step is HTTP 200 and the corpus asserts $.NextToken by SHAPE rather than literally (the expected value is reported as '<shaped-not-asserted>', because a continuation token is a per-run value), and the emulator's value does not satisfy that shaped assertion. What the recording does establish about the member: a token is present exactly when the selection does not fit the requested page, and it is a cursor naming a position in the enumeration that the caller hands back unchanged to continue it.

Emulator: answers HTTP 200 with the correct AnswerSummaries page and a $.NextToken that is an AEAD envelope rather than a position cursor: a 12-byte random nonce, the AES-256-GCM ciphertext of the cursor JSON ({"q": "<QuestionId>"}) and its 16-byte authentication tag, rendered in PADDED URL-safe base64 — in this replay an 84-character value ending in '=' (62 envelope bytes to carry one QuestionId). Two consequences of how it is minted, both visible on the wire: (a) fresh entropy is drawn per mint (state/cursor_token.rs seal_cursor -> cursor_entropy), so the SAME page boundary of the SAME request hands out a different token on every call — the token is never stable for a position; (b) the sealing key is created once per PROCESS (cursor_token.rs cursor_cipher), so a token is only openable by the process that minted it. The paging arithmetic itself is right: state::question_page mints a token only while selected items remain past the page, which is what the recording shows.

Why: a client that relies on AWS's token behavior gets a token whose form it cannot depend on. Anything that treats the value as a position — caching a token to resume an enumeration later, deduplicating pages by comparing the token it just received with the previous one, recording a request/response pair and replaying it, or asserting the token's form in a test written against AWS — behaves differently against the emulator: identical requests produce unequal tokens, and a token held across an emulator restart is refused with ValidationException/CANNOT_PARSE ("The next token that was passed in is invalid.") where AWS would continue the enumeration. Conversely a client developed against the emulator sees a differently shaped token in production for the same request.

Fix: the service's SHARED cursor minting, not ListAnswers' paging logic — state/cursor_token.rs (seal_cursor, cursor_coder, cursor_entropy, cursor_cipher) reached through state/refusals.rs encode_cursor / encode_keyed_cursor / encode_question_token, whose output ops/list_answers.rs returns as ListAnswersOutput$NextToken. The token must be rendered in the form AWS's continuation token for this service takes (a deterministic encoding of the enumeration position, inside NextToken's @pattern alphabet), so that the same position yields the same token and a token remains openable for as long as the enumeration position is meaningful rather than only within one process. The response envelope must keep what the model and recordings already agree on: HTTP 200, the same AnswerSummaries page, the echoed WorkloadId/LensAlias/LensArn, and NextToken present only when items remain past the page.

Not covered by the open issues: 20261120T200450Z-wellarchitected-listanswers-refuses-an-undefined-pillarid-with-a-constant.md owns task#6 of this same fixture (the PillarId refusal wording), 20261201T173119Z-wellarchitected-updateanswer-reports-an-already-selected-choiceupdates-choice-with.md is UpdateAnswer wording and 20261205T053825Z-wellarchitected-listlenses-reports-wrong-catalog-metadata-for-aws.md is ListLenses catalog content. None of them carries this step's replay key.

Traces: wellarchitected-pagination-and-limit-validation#task#7 (ListAnswers, expected 200 / actual 200, $.NextToken diverges).

## Evidence
Replay of fixture wellarchitected-pagination-and-limit-validation, step task#7, operation ListAnswers, verdict mismatch (expected_status 200, actual_status 200), divergence key service=wellarchitected|ListAnswers|status=200->200|keys=$.NextToken:

  $.NextToken: value_mismatch (expected '<shaped-not-asserted>', got '0htvi2RuDASovj9YYrxSITl5TT2J11EADktbfuB3WAnqDGxmenFJf6M9hX0p5gyhoWOhuB_iFM-TCPFVozM=')

Expected (AWS, recorded): HTTP 200 with a continuation token whose exact bytes are per-run and therefore asserted by SHAPE, the shape being AWS's continuation-token form for this operation (a cursor over the enumeration position, inside NextToken's @pattern(^[A-Za-z0-9+\/=_-]+$)).
Actual (emulator): HTTP 200 with the right answer page, but a NextToken that is an AES-256-GCM envelope in padded URL-safe base64 — 84 characters here, 62 envelope bytes (12-byte nonce + ciphertext of {"q":"<QuestionId>"} + 16-byte tag) — which does not satisfy that shaped assertion. The recorded token value itself is NOT the requirement; its form is. The literal emulator token quoted above is one run's value: the nonce is redrawn per mint, so the value differs on every call.

Emulator source:
- services/service-com-amazonaws-wellarchitected-wellarchitectedapiservicelambda/src/state/cursor_token.rs lines 25-104 (CURSOR_NONCE_LEN/CURSOR_TAG_LEN, cursor_cipher keyed per process, cursor_coder = base64 URL_SAFE with '=' padding, cursor_entropy drawn per mint, seal_cursor).
- .../src/state/refusals.rs lines 220-241 and 552-562 (encode_cursor -> seal_cursor, encode_keyed_cursor, encode_question_token keyed "q") and lines 624-650 (question_page, which mints the token only while items remain).
- .../src/ops/list_answers.rs lines 267-306 (page = state::question_page(...); next_token: page.next_token).
- Token non-portability across a restart surfaces through .../src/ops/list_answers.rs lines 184-190 and 356-362 (decode_question_token failing -> ValidationException CANNOT_PARSE, state::INVALID_NEXT_TOKEN_MESSAGE).

## Steps to Reproduce
1. Start the emulator from this checkout and point an AWS client at it.
2. Create a workload with an AWS-official lens associated, as the fixture's earlier steps do, so a live lens review with a multi-page question set exists.
3. Ask for a page smaller than the selection, e.g.
   GET /workloads/<workloadId>/lensReviews/wellarchitected/answers?MaxResults=1
   (aws wellarchitected list-answers --workload-id <id> --lens-alias wellarchitected --max-results 1)
4. Observe HTTP 200 with the correct AnswerSummaries page and a NextToken that is an 84-character padded URL-safe base64 AES-GCM envelope rather than AWS's continuation-token form.
5. Repeat the IDENTICAL request: the NextToken differs every time, because a fresh nonce is drawn per mint — AWS's token for the same position does not change that way.
6. Restart the emulator and hand a token obtained before the restart back in ?NextToken=: the request is refused with HTTP 400 ValidationException, Reason CANNOT_PARSE, Fields[0] = {Name: 'NextToken', Message: 'The next token that was passed in is invalid.'}, because the sealing key is per process.
7. Equivalent replay: replay fixture wellarchitected-pagination-and-limit-validation and inspect step task#7.
