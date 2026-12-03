Issue-Source: trace-sweep-divergence
Issue-Trace: chime-sdk-voice-voice-connector-group-not-found-and-list
Issue-Step: task#2
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: chime-sdk-voice-voice-connector-group-not-found-and-list chime-sdk-voice-voice-connector-group-validation-and-not-found
Issue-Shape-Id: com.amazonaws.chimesdkvoice#ChimeSDKTelephonyService
Issue-Key: chime-sdk-voice|GetVoiceConnectorGroup|4xx->4xx|$.Message
Issue-Key: chime-sdk-voice|UpdateVoiceConnectorGroup|4xx->4xx|$.Message
Issue-Key: chime-sdk-voice|DeleteVoiceConnectorGroup|4xx->4xx|$.Message
Issue-Commit: dc6a889aa231bdf6c89872a9cfaca06214d92797

# VoiceConnectorGroup 404 answers one generic sentence instead of AWS's per-operation NotFoundException wording

> _Note: this issue was identified against the code base at commit `dc6a889aa231bdf6c89872a9cfaca06214d92797`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetVoiceConnectorGroup

## Description
The three Voice Connector GROUP operations that resolve a group id (GetVoiceConnectorGroup, UpdateVoiceConnectorGroup, DeleteVoiceConnectorGroup) all route their 404 through the single shared payload helper `voice_connector_group_not_found`, so all three answer ONE sentence. On the wire each of the three operations words its own NotFoundException sentence for a group id nothing holds; only the quoted id is a value taken from the request. The HTTP status (404), the error class (NotFoundException) and the `Code` (`NotFound`) are already correct in every case — the divergence is the `Message` text, which is a requirement, so a group-not-found refusal must be worded per operation and not from one shared sentence.

This issue bundles 3 causes, one per operation. All three must be closed before submitting.

Cause 1 of 3: GetVoiceConnectorGroup on an id no group holds.
  AWS: Smithy: GetVoiceConnectorGroup GET /voice-connector-groups/{VoiceConnectorGroupId}; input member VoiceConnectorGroupId (NonEmptyString, pattern \S, @required, httpLabel); modeled error NotFoundException (HTTP 404) — "The requested resource couldn't be found." The model does not state the sentence, so the message text is recorded behavior only: the fixture's 404 body carries `Message` = `Could not find VoiceConnectorGroup for voice connector group id '<VoiceConnectorGroupId>'`. Fixed text: `Could not find VoiceConnectorGroup for voice connector group id '` + `'`. Variable part: the request's `VoiceConnectorGroupId` path label, single-quoted (the recording's `234d877b7648e0ef0af4a8` is that run's id filling the template, not part of it).
  Emulator: answers 404 NotFoundException with `Message` = `Could not find VoiceConnectorGroup for Id: '234d877b7648e0ef0af4a8'` — the shared generic sentence `Could not find VoiceConnectorGroup for Id: '<id>'`.
  Why: a client that branches on, logs, or asserts against the refusal text sees a sentence AWS never emits for this operation; any consumer that parses the resource phrase out of the message (test suites, log-scrapers, support tooling that distinguishes which lookup failed) mis-classifies the failure, and the emulator makes all three group operations indistinguishable where AWS distinguishes them.
  Fix: the operation's error payload — the per-resource NotFoundException message construction for this operation, rather than the one shared group helper the handler currently calls.
  Traces: chime-sdk-voice-voice-connector-group-not-found-and-list#task#2; also chime-sdk-voice-voice-connector-group-validation-and-not-found#task#4.

Cause 2 of 3: UpdateVoiceConnectorGroup on an id no group holds.
  AWS: Smithy: UpdateVoiceConnectorGroup PUT /voice-connector-groups/{VoiceConnectorGroupId} (success 202); input VoiceConnectorGroupId (NonEmptyString, pattern \S, @required, httpLabel), Name (@required, length 1..256, pattern ^[a-zA-Z0-9 _.-]+$), VoiceConnectorItems (@required); modeled error NotFoundException (HTTP 404). Message text is recorded behavior only: the fixture's 404 body carries `Message` = `Could not find VoiceConnectorGroup for <VoiceConnectorGroupId>`. Fixed text: `Could not find VoiceConnectorGroup for ` — note this operation's sentence does NOT quote the id. Variable part: the request's `VoiceConnectorGroupId`, bare.
  Emulator: answers 404 NotFoundException with `Message` = `Could not find VoiceConnectorGroup for Id: '234d877b7648e0ef0af4a8'` — the shared sentence, which adds the `Id: ` label and single-quotes the id.
  Why: the update path's refusal text differs from AWS both in the label and in the quoting of the id, so a client that extracts the failing id from the message (by stripping the known prefix, or by reading the quoted token) gets a quoted-and-labelled value where AWS gives a bare one, and recovery logic keyed on that id picks up the wrong string.
  Fix: the operation's error payload — this operation's own NotFoundException message construction.
  Traces: chime-sdk-voice-voice-connector-group-not-found-and-list#task#3; also chime-sdk-voice-voice-connector-group-validation-and-not-found#task#5.

Cause 3 of 3: DeleteVoiceConnectorGroup on an id no group holds.
  AWS: Smithy: DeleteVoiceConnectorGroup DELETE /voice-connector-groups/{VoiceConnectorGroupId} (success 204); input VoiceConnectorGroupId (NonEmptyString, pattern \S, @required, httpLabel); modeled error NotFoundException (HTTP 404). Message text is recorded behavior only: the fixture's 404 body carries `Message` = `Could not find VoiceConnectorGroup for ID '<VoiceConnectorGroupId>'`. Fixed text: `Could not find VoiceConnectorGroup for ID '` + `'` — upper-case `ID`, no colon. Variable part: the request's `VoiceConnectorGroupId`, single-quoted.
  Emulator: answers 404 NotFoundException with `Message` = `Could not find VoiceConnectorGroup for Id: '234d877b7648e0ef0af4a8'` — the shared sentence, with `Id: ` instead of `ID `.
  Why: a client asserting the delete-path refusal, or matching it against AWS's recorded text, sees a sentence that differs in casing and punctuation from the one AWS emits; idempotent-delete handling that recognises the not-found sentence by exact match treats the response as an unknown failure instead of an already-deleted group.
  Fix: the operation's error payload — this operation's own NotFoundException message construction.
  Traces: chime-sdk-voice-voice-connector-group-not-found-and-list#task#4; also chime-sdk-voice-voice-connector-group-validation-and-not-found#task#6.

Related but NOT the same defect: the open issue `20261201T013034Z-chime-sdk-voice-getvoiceconnectortermination-404-uses-the-generic-connector-not-found.md` reports the same shape of fault for the CONNECTOR/termination sentence and carries that replay key; it does not cover any of the three group operations above.

## Evidence
Replay of simparity-wire-aws-v1 against the emulator (3 divergence clusters, 6 affected steps, all verdict=mismatch, status 404 expected and 404 actual — body `$.Message` only):

1) GetVoiceConnectorGroup — fixture chime-sdk-voice-voice-connector-group-not-found-and-list step task#2 (cluster also covers chime-sdk-voice-voice-connector-group-validation-and-not-found#task#4)
   expected $.Message: "Could not find VoiceConnectorGroup for voice connector group id '234d877b7648e0ef0af4a8'"
   actual   $.Message: "Could not find VoiceConnectorGroup for Id: '234d877b7648e0ef0af4a8'"

2) UpdateVoiceConnectorGroup — fixture chime-sdk-voice-voice-connector-group-not-found-and-list step task#3 (cluster also covers chime-sdk-voice-voice-connector-group-validation-and-not-found#task#5)
   expected $.Message: "Could not find VoiceConnectorGroup for 234d877b7648e0ef0af4a8"  (unquoted id, no `Id:` label)
   actual   $.Message: "Could not find VoiceConnectorGroup for Id: '234d877b7648e0ef0af4a8'"

3) DeleteVoiceConnectorGroup — fixture chime-sdk-voice-voice-connector-group-not-found-and-list step task#4 (cluster also covers chime-sdk-voice-voice-connector-group-validation-and-not-found#task#6)
   expected $.Message: "Could not find VoiceConnectorGroup for ID '234d877b7648e0ef0af4a8'"  (upper-case ID, no colon)
   actual   $.Message: "Could not find VoiceConnectorGroup for Id: '234d877b7648e0ef0af4a8'"

Status, error class and `Code` match in all three (404 / NotFoundException / `NotFound`); only the message sentence diverges, and it diverges identically because one helper serves all three operations.

Source of the single sentence: services/service-com-amazonaws-chimesdkvoice-chimesdktelephonyservice/src/state.rs lines 208-222 — `pub fn voice_connector_group_not_found(voice_connector_group_id: &str) -> NotFoundException` formats `"Could not find VoiceConnectorGroup for Id: '{voice_connector_group_id}'"`. Called by services/.../src/ops/get_voice_connector_group.rs line 168, and by the update and delete handlers for the same resource; its own doc comment grounds the sentence in a behavioral unit for a group read-back, and that one sentence is then reused for all three wire operations, which word it three different ways. The sibling helper `voice_connector_not_found` (state.rs lines 194-206) shows the intended pattern of a per-resource sentence; here the split needed is per-operation.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the simparity-wire-aws-v1 corpus.
2. Cause 1: GET /voice-connector-groups/<unknown-group-id> (fixture chime-sdk-voice-voice-connector-group-not-found-and-list, step task#2). Observe 404 NotFoundException with Message "Could not find VoiceConnectorGroup for Id: '<id>'" where AWS answers "Could not find VoiceConnectorGroup for voice connector group id '<id>'".
3. Cause 2: PUT /voice-connector-groups/<unknown-group-id> with a valid Name and VoiceConnectorItems (same fixture, step task#3). Observe the same generic sentence where AWS answers "Could not find VoiceConnectorGroup for <id>" (id unquoted, no `Id:` label).
4. Cause 3: DELETE /voice-connector-groups/<unknown-group-id> (same fixture, step task#4). Observe the same generic sentence where AWS answers "Could not find VoiceConnectorGroup for ID '<id>'".
5. The same three divergences reproduce from fixture chime-sdk-voice-voice-connector-group-validation-and-not-found at steps task#4, task#5 and task#6 respectively.
6. After fixing, re-replay both fixtures; all six steps must pass with 404 / NotFoundException / Code `NotFound` and each operation's own message text, with the id taken from the request.
