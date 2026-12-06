Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: connect-contact-lens.unissued-next-token-on-chat-contact-rejected
Issue-Shape-Id: com.amazonaws.connectcontactlens#AmazonConnectContactLens
Issue-Key: connect-contact-lens.unissued-next-token-on-chat-contact-rejected|run#19|AssertionError|assert blank == ("InvalidRequestException", BLANK_TOKEN), (
Issue-Commit: 7409d21a9f2787bc7bdcfed216356424a846bbf3

# ListRealtimeContactAnalysisSegments' InvalidRequestException finding list is ordered by declared member order, so the unsupported-format note precedes the NextToken @pattern finding AWS states first

> _Note: this issue was identified against the code base at commit `7409d21a9f2787bc7bdcfed216356424a846bbf3`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListRealtimeContactAnalysisSegments

## Description
REOPENS 20261029T183457Z-connect-contact-lens-4-net-new-root-causes.md: its fix left the call refused with a message AWS does not word that way — the modelled InvalidRequestException now carries the right code and the right findings, but the bracketed finding list is emitted in the opposite order for a NextToken violation, so the check that grades that refusal still fails.

Cause 1 of 1: the `Invalid request body: [...]` finding list is assembled strictly in input-shape member-declaration order, which puts MaxResults' unsupported-format note ahead of NextToken's @pattern finding; AWS states the constraint violation(s) first and the validator's unsupported-format note(s) after them (failing check: connect-contact-lens.unissued-next-token-on-chat-contact-rejected).

AWS: Smithy (services/service-com-amazonaws-connectcontactlens-amazonconnectcontactlens/smithy-model/com-amazonaws-connectcontactlens-amazonconnectcontactlens.json) — ListRealtimeContactAnalysisSegments input members InstanceId (@required, @length 1..256, @pattern "\\S"), ContactId (@required, @length 1..256, @pattern "\\S"), MaxResults (integer, @range 1..100), NextToken (@length 1..131070, @pattern "\\S"), ListFilter; modelled errors AccessDeniedException(403), InternalServiceException(500), InvalidRequestException(400), ResourceNotFoundException(404), ThrottlingException(429). The model states the constraints but not the wording, so the MESSAGE is recorded behavior only. The recordings show a body-constraint refusal is HTTP 400, code "InvalidRequestException", message = fixed text `Invalid request body: [` + a comma-separated finding list + `]`, where the findings come in TWO kinds: a per-violated-member clause (for @pattern: `ECMA 262 regex ".*\\S.*" does not match input string "<the value the caller sent>"` — fixed text with the submitted value as its only variable part) and a per-carried-integer-member note about the validator itself (`format attribute "int32" not supported` — wholly fixed text, no request value in it). Both recordings of this service agree on the ORDER of the two kinds: the constraint violation is stated first and the unsupported-format note after it. Recorded with a whitespace ContactId plus MaxResults: `Invalid request body: [ECMA 262 regex ".*\\S.*" does not match input string "<ContactId>", format attribute "int32" not supported]`. Recorded with MaxResults=10 and NextToken=" " against a live chat contact: `Invalid request body: [ECMA 262 regex ".*\\S.*" does not match input string " ", format attribute "int32" not supported]`. The requirement is the ordering rule — violations, then the unsupported-format notes — not either recording's literal values.

Emulator: findings_for() in services/service-com-amazonaws-connectcontactlens-amazonconnectcontactlens/src/service/invalid_request.rs walks `input_schema.members()` once and, per member, pushes that member's violation findings AND then its unsupported-format note. Because MaxResults is declared before NextToken, a request carrying MaxResults with a pattern-violating NextToken yields the note first: the client is served HTTP 400 / InvalidRequestException with message `Invalid request body: [format attribute "int32" not supported, ECMA 262 regex ".*\\S.*" does not match input string " "]`. For ContactId (declared before MaxResults) the same walk happens to produce AWS's order, which is why only the NextToken case diverges. The crate's own unit test `several_findings_are_listed_in_member_order` pins the member-order rule, so the divergence is in the stated rule, not a slip.

Why: the finding list is part of the refusal contract — clients, support tooling and test assertions parse or compare the bracketed text, and a caller diagnosing a rejected pagination token sees the validator's own int32 note announced as the FIRST (primary) problem while the actual cause, the token failing `\\S`, is relegated to second. A caller matching the recorded message, or reading only the first finding, concludes MaxResults was the offending member. Status (400) and code (InvalidRequestException) are correct; only the message diverges.

Fix: the finding-list assembly for this operation's modelled refusal — findings_for() in services/service-com-amazonaws-connectcontactlens-amazonconnectcontactlens/src/service/invalid_request.rs (used by both modelled_refusal() on the front-door path and refused_for() on Service::override_refusal) — must emit every violated-member finding first (in declared member order) and only then the unsupported-format notes for the integer members the request carries, and the crate's member-order test must be re-pinned to that two-phase rule.

Traces: connect-contact-lens.unissued-next-token-on-chat-contact-rejected (the check's two earlier assertions — the no-session ResourceNotFoundException 404 with "Real-time contact analysis not found." with no token and with a well-formed unissued NextToken — pass; it fails only on the blank-NextToken message).

## Evidence
Behavioral suite simparity-behavioral-aws-v1, service connect-contact-lens: 14/17 passed (82%), 3 failed. Of those three, one is marked ALREADY FILED (blocked by the unimplemented connect StopContact stub) and one is OWNED by 20261128T064820Z-connect-contact-lens-2-net-new-causes-block.md; this issue covers the third.

[mismatch] connect-contact-lens.unissued-next-token-on-chat-contact-rejected:
  File "check_connect_contact_lens_unissued_next_token_on_chat_contact_rejected.py", line 126, in run
    assert blank == ("InvalidRequestException", BLANK_TOKEN)
  AssertionError: blank NextToken on a chat contact: expected the pattern refusal, got ('InvalidRequestException', 'Invalid request body: [format attribute "int32" not supported, ECMA 262 regex ".*\\S.*" does not match input string " "]')

  Request: list_realtime_contact_analysis_segments(InstanceId=<ACTIVE instance>, ContactId=<live CHAT contact>, MaxResults=10, NextToken=" ").
  Expected (AWS, recorded): HTTP 400, Error.Code "InvalidRequestException", Error.Message 'Invalid request body: [ECMA 262 regex ".*\\S.*" does not match input string " ", format attribute "int32" not supported]' — fixed text 'Invalid request body: [', the @pattern clause 'ECMA 262 regex ".*\\S.*" does not match input string "' + <the NextToken value the caller sent> + '"', then ', ', then the wholly fixed note 'format attribute "int32" not supported', then ']'.
  Actual (emulator): HTTP 400, Error.Code "InvalidRequestException", Error.Message 'Invalid request body: [format attribute "int32" not supported, ECMA 262 regex ".*\\S.*" does not match input string " "]' — same two findings, reversed.

  Code read for grounding: services/service-com-amazonaws-connectcontactlens-amazonconnectcontactlens/src/service/invalid_request.rs lines 138-171 (findings_for: one pass over input_schema.members(), pushing each member's violation findings and then its unsupported_format note inside the same iteration) and lines 331-361 (the test `several_findings_are_listed_in_member_order`, which pins member-declaration order as the rule). Member declaration order from the model is InstanceId, ContactId, MaxResults, NextToken, ListFilter — so MaxResults' note is emitted before NextToken's pattern finding, while the ContactId case (ContactId before MaxResults) coincidentally matches AWS.

  Corroborating recording in the already-fixed issue 20261029T183457Z-connect-contact-lens-4-net-new-root-causes.md (Cause 3): with a whitespace-only ContactId plus MaxResults, AWS answers 'Invalid request body: [ECMA 262 regex ".*\\S.*" does not match input string "<ContactId>", format attribute "int32" not supported]' — the violation first, the format note second.

## Steps to Reproduce
1. Boot the emulator from this checkout and point boto3 `connect` and `connect-contact-lens` clients at it.
2. instance_id = connect.create_instance(IdentityManagementType="CONNECT_MANAGED", InstanceAlias=<unique alias>, InboundCallsEnabled=True, OutboundCallsEnabled=False)["Id"]; poll connect.describe_instance until InstanceStatus == "ACTIVE".
3. Create a CONTACT_FLOW whose only block is DisconnectParticipant via connect.create_contact_flow(...), then contact_id = connect.start_chat_contact(InstanceId=instance_id, ContactFlowId=<flow>, ParticipantDetails={"DisplayName": "Customer"})["ContactId"].
4. Call connect-contact-lens.list_realtime_contact_analysis_segments(InstanceId=instance_id, ContactId=contact_id, MaxResults=10, NextToken=" ").
5. Observe HTTP 400 / InvalidRequestException with Message 'Invalid request body: [format attribute "int32" not supported, ECMA 262 regex ".*\\S.*" does not match input string " "]'. AWS answers the same status and code with the two findings in the other order: the @pattern finding for NextToken first, the 'format attribute "int32" not supported' note after it.
6. For the contrast that shows the rule, call the same operation with ContactId="   " and MaxResults=100: the emulator's order matches AWS there only because ContactId is declared before MaxResults.
7. Re-replay connect-contact-lens.unissued-next-token-on-chat-contact-rejected to confirm the fix.
