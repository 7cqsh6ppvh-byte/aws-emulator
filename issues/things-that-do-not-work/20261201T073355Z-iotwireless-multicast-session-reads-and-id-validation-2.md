Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: iotwireless.cancel-session-on-unknown-multicast-group-rejected iotwireless.multicast-session-cancel-rejects-non-uuid-group-id
Issue-Shape-Id: com.amazonaws.iotwireless#iotwireless
Issue-Key: iotwireless.cancel-session-on-unknown-multicast-group-rejected|run#9|KeyError|pair = (session["DlDr"], session["DlFreq"])
Issue-Key: iotwireless.multicast-session-cancel-rejects-non-uuid-group-id|run#16|AssertionError|assert got == (400, "ValidationException", "Bad Request"), (
Issue-Commit: 5e93ca35485bc630832a294b53fd285bee670791

# iotwireless multicast session reads and id validation: 2 net-new causes — GetMulticastGroupSession omits DlDr/DlFreq for a group with no session, and CancelMulticastGroupSession answers 404 instead of 400 ValidationException for a non-UUID group id

> _Note: this issue was identified against the code base at commit `5e93ca35485bc630832a294b53fd285bee670791`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetMulticastGroupSession

## Description
Two net-new root causes in the iotwireless multicast-session surface. 2 causes; BOTH must be closed before submitting.

NOTE on related open issues. 20261129T134442Z-iotwireless-session-scheduling-startfuotatask-accepts-an-unreadable-firmware.md owns iotwireless.multicast-session-cancel-ends-running-session and covers (a) StartFuotaTask not gating on firmware readability and (b) a scheduled multicast session never reaching Status In_Session on GetMulticastGroup; it explicitly states the cancel-to-Pending/DefaultSessionParameters behaviour on GetMulticastGroup already matches, and says nothing about the GetMulticastGroupSession body or about id-form validation. The stub issues 20261128T053754Z-iotwireless-cancelmulticastgroupsession-stub.md and 20261129T134442Z-iotwireless-getmulticastgroupsession-stub.md concern those two operations being unimplemented scaffolds; both are now implemented handlers (the replay reached handler logic, not a 501 NotImplemented), so neither covers the causes below. Neither check's replay key is carried by any open issue.

Cause 1 of 2: GetMulticastGroupSession on a multicast group that holds NO scheduled session returns a LoRaWAN block with none of its members, instead of reporting the group's default session channel (DlDr/DlFreq).
Failing check: iotwireless.cancel-session-on-unknown-multicast-group-rejected.
AWS: Smithy — GetMulticastGroupSession is GET /multicast-groups/{Id}/session, success 200, input {Id (@httpLabel, required, MulticastGroupId, @length 0..256)}, output {LoRaWAN: LoRaWANMulticastSession{DlDr @range 0..15, DlFreq @range 100000000..1000000000, SessionStartTime @timestampFormat date-time, SessionTimeout @range 60..172800, PingSlotPeriod @range 32..4096}}; modeled errors AccessDeniedException 403, InternalServerException 500, ResourceNotFoundException 404, ThrottlingException 429, ValidationException 400. The model does not say which members are populated when no session is scheduled, so: recorded behavior only — for a live group with no session (freshly created, or immediately after CancelMulticastGroupSession), the session read answers 200 with LoRaWAN carrying the group's DOWNLINK CHANNEL, i.e. DlDr and DlFreq equal to the same group's LoRaWAN.DefaultSessionParameters.DlDr/.DlFreq as GetMulticastGroup reports them (the values the group derives from its RfRegion at create, or the channel of the last accepted session's plan), and carrying no SessionStartTime/SessionTimeout for a session that is not scheduled. The requirement is the EQUALITY between the two reads — the particular integers are values from the group's state (US915 defaults in the recording), never part of the contract.
Emulator: the session read answers 200 with an EMPTY LoRaWAN block — DlDr and DlFreq are both absent from the body, so a client indexing them raises (replay: KeyError: 'DlDr' at session["DlDr"], while the immediately preceding GetMulticastGroup for the same group reported non-null DefaultSessionParameters.DlDr/.DlFreq). MulticastGroup::reported_session() returns LoRaWANMulticastSession::default() — every member None — whenever self.session is None, even though the sibling reported_session_parameters() correctly falls back to the group's stored defaults for GetMulticastGroup.
Why: a client that reads the channel a group's next downlink will transmit on out of GetMulticastGroupSession (the documented read for it) gets a body with the field missing and crashes or silently treats the channel as unset; the two reads of the same group disagree, so the cancel-then-verify flow (cancel the session, confirm the group is back on its default channel) cannot be performed against the emulator at all. It also hides every later assertion in the check (the not-found wording of cancel/read on an unknown id, and on a deleted group) behind the crash.
Fix: the state/read path for the multicast group's session — MulticastGroup::reported_session() must fall back to the group's own default session parameters for DlDr/DlFreq when no session is scheduled (the same fallback reported_session_parameters() already performs), leaving SessionStartTime/SessionTimeout/PingSlotPeriod absent; the GetMulticastGroupSession handler itself then needs no change.
Traces: iotwireless.cancel-session-on-unknown-multicast-group-rejected. Code sites: services/service-com-amazonaws-iotwireless-iotwireless/src/state/sessions.rs lines 61-84 (reported_session, the None => LoRaWANMulticastSession::default() arm) and lines 43-59 (reported_session_parameters, the correct fallback); services/service-com-amazonaws-iotwireless-iotwireless/src/ops/get_multicast_group_session.rs lines 164-177.

Cause 2 of 2: CancelMulticastGroupSession does not validate the FORM of the group id — an id that is not a UUID is looked up in the store and refused as not found (404 ResourceNotFoundException) instead of being refused as malformed input (400 ValidationException).
Failing check: iotwireless.multicast-session-cancel-rejects-non-uuid-group-id.
AWS: Smithy — CancelMulticastGroupSession is DELETE /multicast-groups/{Id}/session, success 204, input {Id (@httpLabel, required, MulticastGroupId, @length 0..256, no @pattern)}; modeled errors AccessDeniedException 403, ConflictException 409, InternalServerException 500, ResourceNotFoundException 404, ThrottlingException 429, ValidationException 400. The model states no id syntax, so: recorded behavior only — AWS distinguishes two negative classes on this label. (a) An id that IS in UUID form but names no group the account holds is HTTP 404, code ResourceNotFoundException, message "Cannot complete the step because resource is not found, with resource type MulticastGroup, resource Id <id>" — fixed text as quoted, with <id> the requested Id, plus the ResourceId/ResourceType members (the requested id, and "MulticastGroup"). The emulator already matches this class. (b) An id that is NOT in UUID form (the recording uses a valid group id with its dashes stripped, 32 hex characters, i.e. still within @length 0..256) is refused BEFORE any lookup with HTTP 400, code ValidationException and message "Bad Request" — wholly fixed text, interpolating neither the id nor any member name — and nothing is cancelled: a session scheduled on the real group is left untouched.
Emulator: the dash-stripped id is carried straight into the store lookup and answered 404 ResourceNotFoundException with message "Cannot complete the step because resource is not found, with resource type MulticastGroup, resource Id 22dbc33997c74f289c061522d3a10e56" (the id value there is the recording's, not part of the template). No code path in the handler inspects the id's syntax; the only gate is store.multicast_groups.get_mut(&input.id).
Why: the malformed-input and absent-resource classes collapse into one. A client that retries or treats 404 as "already gone" silently accepts a request it mistyped (a UUID with dashes stripped, a truncated id, a name passed where an id belongs) as a completed cancel, and never sees the 400 that says the id itself is wrong; code that branches on ValidationException vs ResourceNotFoundException takes the wrong branch, and a status-code-driven retry policy retries a request that can never succeed.
Fix: the CancelMulticastGroupSession handler's validation — reject an Id that is not in UUID form with the ValidationException above before the store lookup, so the refusal is ordered ahead of the not-found check and leaves state untouched. The same label is shared by every multicast-group-addressing operation (GetMulticastGroupSession, GetMulticastGroup, DeleteMulticastGroup, StartMulticastGroupSession), which refuse through one common helper, so the id-form gate belongs beside that helper in the service state module rather than being inlined in one handler.
Traces: iotwireless.multicast-session-cancel-rejects-non-uuid-group-id. Code sites: services/service-com-amazonaws-iotwireless-iotwireless/src/ops/cancel_multicast_group_session.rs lines 144-162 (the lookup with no form check); services/service-com-amazonaws-iotwireless-iotwireless/src/state.rs (multicast_group_not_found, the shared not-found wording the handlers refuse through).

## Evidence
Cause 1 — GetMulticastGroupSession for a group with no session (check iotwireless.cancel-session-on-unknown-multicast-group-rejected):
  CreateMulticastGroup(Name=<unique>, LoRaWAN={RfRegion: "US915", DlClass: "ClassC"}) -> Id
  CancelMulticastGroupSession(Id=<id>) -> 204 (correct; idempotent on a group with no session)
  GetMulticastGroup(Id=<id>) -> LoRaWAN.DefaultSessionParameters with non-null DlDr and DlFreq (correct)
  GetMulticastGroupSession(Id=<id>):
    expected (AWS): 200, LoRaWAN.DlDr and LoRaWAN.DlFreq present and EQUAL to that group's DefaultSessionParameters.DlDr/.DlFreq
    actual (emulator): 200 with LoRaWAN carrying neither member — the client raises `KeyError: 'DlDr'` at `pair = (session["DlDr"], session["DlFreq"])` (check line 68)
  Because the read crashes, the check's later assertions were never reached and are NOT claimed here.

Cause 2 — CancelMulticastGroupSession id form (check iotwireless.multicast-session-cancel-rejects-non-uuid-group-id):
  CreateMulticastGroup(LoRaWAN={RfRegion: "US915", DlClass: "ClassC"}) -> Id (UUID form)
  StartMulticastGroupSession(Id, LoRaWAN={SessionStartTime: now+45min, SessionTimeout: 64, DlDr: 8, DlFreq: 923300000}) -> 204; GetMulticastGroup.Status == "Session_Waiting" (correct)
  CancelMulticastGroupSession(Id=<a random, unheld UUID>):
    expected (AWS): 404, ResourceNotFoundException, "Cannot complete the step because resource is not found, with resource type MulticastGroup, resource Id <that uuid>"
    actual (emulator): matches — this class is already correct.
  CancelMulticastGroupSession(Id=<the real group id with all '-' removed>):
    expected (AWS): 400, code "ValidationException", message "Bad Request" (entirely fixed text), and the scheduled session untouched
    actual (emulator): (404, 'ResourceNotFoundException', 'Cannot complete the step because resource is not found, with resource type MulticastGroup, resource Id 22dbc33997c74f289c061522d3a10e56') — i.e. the not-found wording with the malformed id interpolated into it. The 32-hex id shown is this run's value; the requirement is the status/code/message class, not that literal.

Model (services/service-com-amazonaws-iotwireless-iotwireless/smithy-model/com-amazonaws-iotwireless-iotwireless.json):
  CancelMulticastGroupSession: DELETE /multicast-groups/{Id}/session, code 204, Id -> MulticastGroupId (string, @length 0..256, no @pattern), errors {AccessDenied 403, Conflict 409, InternalServer 500, ResourceNotFound 404, Throttling 429, Validation 400}.
  GetMulticastGroupSession: GET /multicast-groups/{Id}/session, code 200, output LoRaWAN -> LoRaWANMulticastSession{DlDr 0..15, DlFreq 1e8..1e9, SessionStartTime date-time, SessionTimeout 60..172800, PingSlotPeriod 32..4096}.
  LoRaWANMulticastGet.DefaultSessionParameters -> DefaultSessionParametersMulticast{DlDr, DlFreq} (what GetMulticastGroup reports and what the session read must agree with when no session is scheduled).

## Steps to Reproduce
Cause 1 (iotwireless.cancel-session-on-unknown-multicast-group-rejected):
1. CreateMulticastGroup(Name="sim2real-behav-iotw-mccancel-<n>", LoRaWAN={RfRegion: "US915", DlClass: "ClassC"}) and note Id. Do NOT start a session.
2. CancelMulticastGroupSession(Id=<id>) -> 204.
3. GetMulticastGroup(Id=<id>) and record LoRaWAN.DefaultSessionParameters.DlDr and .DlFreq (both non-null).
4. GetMulticastGroupSession(Id=<id>) and read LoRaWAN.DlDr / LoRaWAN.DlFreq: the emulator's body contains neither key; AWS returns both, equal to the values recorded in step 3.

Cause 2 (iotwireless.multicast-session-cancel-rejects-non-uuid-group-id):
1. CreateMulticastGroup(Name="sim2real-behav-iotw-mgc-<n>", LoRaWAN={RfRegion: "US915", DlClass: "ClassC"}) and note Id.
2. StartMulticastGroupSession(Id=<id>, LoRaWAN={SessionStartTime: now+45 minutes UTC whole seconds, SessionTimeout: 64, DlDr: 8, DlFreq: 923300000}) -> 204; GetMulticastGroup(Id).Status == "Session_Waiting".
3. CancelMulticastGroupSession(Id=<a fresh random uuid4 string>) -> 404 ResourceNotFoundException "Cannot complete the step because resource is not found, with resource type MulticastGroup, resource Id <that uuid>" (already correct).
4. CancelMulticastGroupSession(Id=<id>.replace("-", "")) -> emulator answers 404 ResourceNotFoundException naming that dash-stripped id; AWS answers HTTP 400 with code ValidationException and message "Bad Request".
5. GetMulticastGroupSession(Id=<id>) afterwards: the scheduled SessionStartTime must still be the instant from step 2 (the refused cancel must touch nothing).
6. CancelMulticastGroupSession(Id=<id>) -> 204, then GetMulticastGroup(Id).Status == "Pending".
