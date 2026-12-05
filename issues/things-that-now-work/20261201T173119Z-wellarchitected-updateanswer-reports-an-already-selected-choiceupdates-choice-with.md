Issue-Source: trace-sweep-divergence
Issue-Trace: wellarchitected-answer-refusal-causes
Issue-Step: task#6
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: wellarchitected-answer-refusal-causes
Issue-Shape-Id: com.amazonaws.wellarchitected#WellArchitectedApiServiceLambda
Issue-Key: wellarchitected|UpdateAnswer|4xx->4xx|$.Fields[*].Message
Issue-Commit: 21878ac8963129bd383fa6d9fcaa6e9ae73044bc

# UpdateAnswer reports an already-selected ChoiceUpdates choice with a constant "duplicate choices" field message instead of AWS's already-marked-as-selected diagnostic naming the choice ids

> _Note: this issue was identified against the code base at commit `21878ac8963129bd383fa6d9fcaa6e9ae73044bc`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateAnswer

## Description
Cause 1 of 1: UpdateAnswer's ValidationException field diagnostic for a ChoiceUpdates entry that selects a choice already marked as selected is a constant string that neither words the fault the way AWS words it nor names the offending choice.

AWS: Smithy model services/service-com-amazonaws-wellarchitected-wellarchitectedapiservicelambda/smithy-model/com-amazonaws-wellarchitected-wellarchitectedapiservicelambda.json — UpdateAnswer (PATCH /workloads/{WorkloadId}/lensReviews/{LensAlias}/answers/{QuestionId}) models error ValidationException (errorKind client, httpError 400) whose members are Message (required, ExceptionMessage), Reason (ValidationExceptionReason) and Fields (ValidationExceptionFieldList); ValidationExceptionField carries a required Name and a required Message, documented as "Stores information about a field passed inside a request that resulted in an exception." Input member ChoiceUpdates is a map of ChoiceId -> ChoiceUpdate. The model does not state the wording of this particular refusal, so for the message text this is recorded behavior only: the recording shows AWS answering HTTP 400 with a per-field diagnostic in Fields[0] whose Message is "contains choices that are already marked as selected: [<choiceId>[, <choiceId>...]]." Fixed text: "contains choices that are already marked as selected: [" ... "]."; variable part: the bracketed, comma-separated list of ChoiceId keys taken from the request's ChoiceUpdates that the stored answer already records as SELECTED (in the recorded step that list rendered as [cost_cloud_financial_management_partnership], which is one run's value filling the template, not part of it). Fields[0].Name and the top-level Message matched on replay, so only the field-level diagnostic diverges.

Emulator: for the same request the emulator answers HTTP 400 (status matches) but serves Fields[0].Message = "ChoiceUpdates contains duplicate choices." — a constant that (a) is worded for a different fault (a duplicated key in the request) rather than for a choice the answer already has selected, and (b) names no choice id at all, so the same string comes back whatever the request contained.

Why: a client relying on AWS's behavior cannot act on this refusal. Well-Architected console/SDK callers reconcile a rejected UpdateAnswer by parsing the bracketed choice-id list out of the field diagnostic to drop exactly those already-selected ChoiceUpdates entries and retry; against the emulator that list is absent, so the retry either repeats the same rejection or has to discard the whole ChoiceUpdates map. Callers that match on the diagnostic's wording to distinguish "already selected" from a genuinely duplicated key mis-classify the error, and tests asserting AWS's message fail against the emulator while passing against AWS.

Fix: UpdateAnswer's validation path — the pre-apply check that compares the request's ChoiceUpdates against the stored answer's selected choices. It must collect the offending ChoiceId keys and format the per-field ValidationExceptionField.Message from them using AWS's fixed text, instead of emitting one hard-coded "duplicate choices" string. Nothing in the serializer or the status mapping needs to change: the 400 and the ValidationException shape are already correct.

Related but NOT covering this: open issue 20261120T200450Z-wellarchitected-listanswers-refuses-an-undefined-pillarid-with-a-constant.md reports the same class of defect (a constant validation message) for ListAnswers/PillarId; it does not carry this fixture step and does not cover UpdateAnswer's ChoiceUpdates diagnostic.

Traces: wellarchitected-answer-refusal-causes#task#6 (UpdateAnswer, verdict mismatch, expected 400 / actual 400, divergence key service=wellarchitected|UpdateAnswer|status=400->400|keys=$.Fields[0].Message).

## Evidence
Replay of fixture wellarchitected-answer-refusal-causes, step task#6 (operation UpdateAnswer, service wellarchitected), verdict "mismatch", expected_status 400, actual_status 400, affected_count 1.

Detail as reported by the replay:
  $.Fields[0].Message: value_mismatch
    expected: 'contains choices that are already marked as selected: [cost_cloud_financial_management_partnership].'
    actual:   'ChoiceUpdates contains duplicate choices.'

Expected (AWS, per the recording): HTTP 400 ValidationException; Fields[0].Message = "contains choices that are already marked as selected: [<already-selected ChoiceIds from the request, comma separated>]." — the text before "[" and after "]" is fixed, the bracketed ids come from the request's ChoiceUpdates intersected with the answer's currently selected choices.
Actual (emulator): HTTP 400 with Fields[0].Message = "ChoiceUpdates contains duplicate choices." — constant, wrong fault wording, no choice ids.

$.Fields[0].Name and the top-level $.Message were not flagged, i.e. they already match AWS. Model basis: ValidationException {Message required, Reason, Fields}, ValidationExceptionField {Name required, Message required}, UpdateAnswer errors include ValidationException httpError 400.

## Steps to Reproduce
1. git_clone() the repo and boot the emulator built from it.
2. Replay the wire corpus (trace set simparity-wire-aws-v1); fixture wellarchitected-answer-refusal-causes, step task#6.
3. Equivalently, by hand against the emulator's wellarchitected endpoint:
   a. Create a workload and ensure its wellarchitected-framework lens review answer for the cost cloud-financial-management question already has a choice marked SELECTED (the fixture's earlier steps in wellarchitected-answer-refusal-causes do this).
   b. Call UpdateAnswer: PATCH /workloads/{WorkloadId}/lensReviews/wellarchitected/answers/{QuestionId} with a ChoiceUpdates map whose key is that already-selected ChoiceId and whose ChoiceUpdate sets Status SELECTED.
4. Observe the 400 ValidationException body: Fields[0].Message is the constant "ChoiceUpdates contains duplicate choices." instead of "contains choices that are already marked as selected: [<that ChoiceId>]."
5. Repeat with two already-selected choice ids in ChoiceUpdates: the emulator returns the identical constant, confirming the diagnostic is not derived from the request at all.
