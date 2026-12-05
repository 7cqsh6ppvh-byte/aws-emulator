Issue-Source: trace-sweep-divergence
Issue-Trace: iot-wireless-downlink-send-requires-wireless-metadata
Issue-Step: task#7
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: iot-wireless-downlink-send-requires-wireless-metadata iot-wireless-multicast-session-start-on-deleted-group iotwireless-multicast-group-session-schedule-window
Issue-Shape-Id: com.amazonaws.iotwireless#iotwireless
Issue-Key: iotwireless|SendDataToWirelessDevice|4xx->2xx|$.Message
Issue-Key: iotwireless|SendDataToWirelessDevice|4xx->2xx|$headers.x-amzn-errortype
Issue-Key: iotwireless|SendDataToWirelessDevice|4xx->2xx|status
Issue-Key: iotwireless|GetMulticastGroupSession|2xx->2xx|$.LoRaWAN.DlDr
Issue-Key: iotwireless|GetMulticastGroupSession|2xx->2xx|$.LoRaWAN.DlFreq
Issue-Key: iotwireless|GetMulticastGroupSession|2xx->2xx|$.LoRaWAN.SessionStartTime
Issue-Key: iotwireless|GetMulticastGroupSession|2xx->2xx|$.LoRaWAN.SessionTimeout
Issue-Commit: 6b0c81899e166d2399d368907b42b67b56406c80

# iotwireless downlink send and multicast session reads diverge from AWS: unvalidated WirelessMetadata and an empty session LoRaWAN block

> _Note: this issue was identified against the code base at commit `6b0c81899e166d2399d368907b42b67b56406c80`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
SendDataToWirelessDevice

## Description
Three net-new wire divergences in iotwireless operations that ARE implemented (the replay reached handler logic, not a 501): the device downlink send accepts a request AWS refuses, and the multicast session read answers an EMPTY LoRaWAN block both when the group holds no session and when it holds one. 3 causes; ALL THREE must be closed before submitting.

NOTE on related open issues. 20261201T073355Z-iotwireless-multicast-session-reads-and-id-validation-2.md is a BEHAVIORAL issue whose Cause 1 describes the same no-session session read, but it carries only behavioral check ids (iotwireless.cancel-session-on-unknown-multicast-group-rejected) and no wire replay key, so the fixture steps below are not covered by it and are filed here; a fixer closing both should treat Cause 2 here as the wire evidence for that behaviour. 20261128T071353Z-iotwireless-constraint-violation-messages-and-read-responses-diverge.md owns the CreateDeviceProfile/StartWirelessDeviceImportTask message and GetFuotaTask.ProtocolType/CreatedAt keys of this same corpus (those clusters are reported as owned and are NOT re-filed here). 20261129T134442Z-iotwireless-session-scheduling-startfuotatask-accepts-an-unreadable-firmware.md covers StartFuotaTask image-readability and the group Status never reaching In_Session; it says nothing about the GetMulticastGroupSession body or about SendDataToWirelessDevice input validation. 20261129T134442Z-iotwireless-getmulticastgroupsession-stub.md and 20261128T053754Z-iotwireless-senddatatowirelessdevice-stub.md concern those operations being unimplemented scaffolds; both are implemented handlers now, so neither covers these causes.

Cause 1 of 3: SendDataToWirelessDevice accepts a downlink carrying NO WirelessMetadata and answers 202 with a MessageId, instead of refusing the request.
AWS: Smithy — SendDataToWirelessDevice is POST /wireless-devices/{Id}/data, success code 202, input {Id (@httpLabel, required, WirelessDeviceId @length 0..256), TransmitMode (required, @range 0..1), PayloadData (required, @length 0..2048, @pattern base64), WirelessMetadata (WirelessMetadata{LoRaWAN: LoRaWANSendDataToDevice, Sidewalk: SidewalkSendDataToDevice})}; modeled errors InternalServerException 500, ResourceNotFoundException 404, ThrottlingException 429, ValidationException 400 (ValidationException$Message, @length 0..2048). The model does NOT mark WirelessMetadata required, so: recorded behavior only — AWS refuses a send with no WirelessMetadata member BEFORE queueing anything, with HTTP 400, error code ValidationException (the x-amzn-errortype header is present on the refusal, as the restJson1 error contract requires) and Message "Please input Wireless Metadata" — WHOLLY FIXED text: it interpolates no member name, device id, payload or value from the request or from state. Nothing is enqueued, so no MessageId is produced and the device's queued-message list is unchanged.
Emulator: the handler answers HTTP 202 with a MessageId and appends the frame to the device's downlink queue. No 400 is produced and no Message/x-amzn-errortype is emitted: the handle body checks only that the addressed device exists and that the queue is not full; input.wireless_metadata is merely passed to enqueue_downlink_message and is never required to be present.
Why: a whole negative class is reclassified as success. A client that relies on the API to reject a malformed downlink (metadata omitted by a serialization bug, a config gap, or a wrong SDK call shape) gets a MessageId for a frame AWS would never have accepted, so the request looks delivered; code branching on ValidationException never takes that branch, and a test suite written against AWS's refusal passes against the emulator for the wrong reason. The emulator's queue also diverges in state afterwards (one extra queued message that AWS does not hold).
Fix: SendDataToWirelessDevice's validation, ordered BEFORE the device lookup/enqueue — services/service-com-amazonaws-iotwireless-iotwireless/src/ops/send_data_to_wireless_device.rs lines 157-195: reject an input whose wireless_metadata is None with ValidationException carrying the fixed message above, leaving the device's queue untouched.
Traces: iot-wireless-downlink-send-requires-wireless-metadata#task#7.

Cause 2 of 3: GetMulticastGroupSession on a group that holds NO scheduled session answers 200 with a LoRaWAN block carrying NO members, instead of reporting the group's downlink channel (DlDr/DlFreq).
AWS: Smithy — GetMulticastGroupSession is GET /multicast-groups/{Id}/session, success 200, input {Id (@httpLabel, required, MulticastGroupId @length 0..256)}, output {LoRaWAN: LoRaWANMulticastSession{DlDr @range 0..15, DlFreq @range 100000000..1000000000, SessionStartTime @timestampFormat date-time, SessionTimeout @range 60..172800, PingSlotPeriod @range 32..4096}}; errors AccessDenied 403, InternalServer 500, ResourceNotFound 404, Throttling 429, Validation 400. The model does not say which members are populated when no session is scheduled, so: recorded behavior only — for a live group with no session (freshly created, or after its session was cancelled) the read answers 200 with LoRaWAN carrying DlDr and DlFreq equal to that same group's LoRaWAN.DefaultSessionParameters.DlDr/.DlFreq as GetMulticastGroup reports them (the channel the group derives from its RfRegion at create, or the channel of the last accepted session's plan), and carrying NO SessionStartTime/SessionTimeout/PingSlotPeriod because no session is scheduled. The requirement is that EQUALITY between the two reads; the particular integers in the recording are values of that group's state, not part of the contract.
Emulator: 200 with an empty LoRaWAN block — both DlDr and DlFreq absent from the body. MulticastGroup::reported_session() returns LoRaWANMulticastSession::default() (every member None) whenever self.session is None, even though the sibling reported_session_parameters() correctly falls back to the group's stored default_session_parameters for GetMulticastGroup.
Why: a client that reads the channel the group's next downlink will transmit on out of the documented session read finds the member missing and either crashes on the lookup or treats the channel as unset; the two reads of the same group disagree, so a cancel-then-verify flow cannot be performed against the emulator at all.
Fix: the multicast group's state/read path — services/service-com-amazonaws-iotwireless-iotwireless/src/state/sessions.rs lines 61-84 (reported_session, the None => LoRaWANMulticastSession::default() arm) must fall back to the group's own default session parameters for DlDr/DlFreq, exactly as reported_session_parameters() at lines 43-59 already does, leaving SessionStartTime/SessionTimeout/PingSlotPeriod absent; the handler at src/ops/get_multicast_group_session.rs lines 164-177 then needs no change.
Traces: iot-wireless-multicast-session-start-on-deleted-group#task#2 (cluster members iotwireless-multicast-group-session-schedule-window#task#2 and #task#7).

Cause 3 of 3: GetMulticastGroupSession on a group that DOES hold a scheduled session answers 200 with an empty LoRaWAN block — none of DlDr, DlFreq, SessionStartTime, SessionTimeout is reported.
AWS: Smithy — same operation/shape as Cause 2; SessionStartTime targets SessionStartTimeTimestamp with @timestampFormat("date-time"), SessionTimeout @range 60..172800. Recorded behavior: after a StartMulticastGroupSession is accepted (204) for a group, the session read answers 200 with LoRaWAN carrying the ACCEPTED session's own plan — DlDr and DlFreq as requested, SessionStartTime as the requested instant in the date-time (ISO-8601 Zulu) form its member declares, and SessionTimeout as requested; the recorded values in this fixture are that run's request values and are not part of the requirement.
Emulator: 200 with LoRaWAN carrying none of the four members, i.e. the same empty block as Cause 2, even though the preceding start was accepted. Hypothesis: at the time of this read the group's state holds session == None (the accepted schedule is not retained for the group the read addresses), so reported_session() takes the same None => default() arm; the alternative — a stored session whose members are dropped on serialization — is excluded by reported_session() populating all five members on the Some arm.
Why: the whole running/scheduled half of the multicast session surface is unreadable. A client that schedules a session and then reads it back to confirm the channel, the start instant and the timeout gets an empty body, so it cannot distinguish "scheduled" from "no session" at all, and any flow gated on the read (confirm the plan, wait for the window, transmit) cannot proceed against the emulator.
Fix: the session schedule/read path in services/service-com-amazonaws-iotwireless-iotwireless/src/state/sessions.rs (MulticastGroup::schedule_session lines 17-30 and reported_session lines 61-84) — the session an accepted start wrote must still be the session the read reports for that group, and the read must emit DlDr/DlFreq/SessionStartTime/SessionTimeout from it (SessionStartTime in the modeled date-time form).
Traces: iotwireless-multicast-group-session-schedule-window#task#12.

## Evidence
Cause 1 — SendDataToWirelessDevice with no WirelessMetadata member (fixture iot-wireless-downlink-send-requires-wireless-metadata, step task#7)
  request: POST /wireless-devices/{Id}/data with {TransmitMode, PayloadData} and NO WirelessMetadata
  expected (AWS): HTTP 400, x-amzn-errortype present (ValidationException), $.Message = "Please input Wireless Metadata" (entirely fixed text), nothing enqueued
  actual (emulator): HTTP 202, $.MessageId returned, $.Message missing (None), no x-amzn-errortype header; the frame is appended to the device's downlink queue
  replay detail: "status: expected 400, got 202 / $.Message: missing (expected 'Please input Wireless Metadata', got None) / $headers.x-amzn-errortype: missing"

Cause 2 — GetMulticastGroupSession for a group holding no session
  expected (AWS): 200 with $.LoRaWAN.DlDr and $.LoRaWAN.DlFreq present and equal to that group's GetMulticastGroup LoRaWAN.DefaultSessionParameters.DlDr/.DlFreq (recorded run: 9 and 923300000 — this group's US915-derived channel, a state value, not a constant), and no SessionStartTime/SessionTimeout
  actual (emulator): 200 with $.LoRaWAN.DlDr missing (None) and $.LoRaWAN.DlFreq missing (None)
  fixtures: iot-wireless-multicast-session-start-on-deleted-group step task#2; iotwireless-multicast-group-session-schedule-window steps task#2 and task#7

Cause 3 — GetMulticastGroupSession for a group whose start was accepted
  expected (AWS): 200 with $.LoRaWAN.DlDr, $.LoRaWAN.DlFreq, $.LoRaWAN.SessionStartTime (date-time form) and $.LoRaWAN.SessionTimeout all present, equal to the accepted start's plan (recorded run: 9, 923300000, '1970-01-01T00:00:00Z', 60 — request/state values, not requirements)
  actual (emulator): 200 with all four members missing (None)
  fixture: iotwireless-multicast-group-session-schedule-window step task#12

Model citations (services/service-com-amazonaws-iotwireless-iotwireless/smithy-model/com-amazonaws-iotwireless-iotwireless.json):
  SendDataToWirelessDevice -> POST /wireless-devices/{Id}/data, code 202, input {Id @httpLabel required, TransmitMode required @range 0..1, PayloadData required @length 0..2048 @pattern base64, WirelessMetadata (not modeled required)}, output {MessageId}, errors {InternalServer 500, ResourceNotFound 404, Throttling 429, Validation 400}; ValidationException{Message @length 0..2048} httpError 400.
  GetMulticastGroupSession -> GET /multicast-groups/{Id}/session, code 200, output {LoRaWAN: LoRaWANMulticastSession{DlDr 0..15, DlFreq 100000000..1000000000, SessionStartTime @timestampFormat date-time, SessionTimeout 60..172800, PingSlotPeriod 32..4096}}.

Code sites: src/ops/send_data_to_wireless_device.rs lines 142-199 (handle: device lookup + enqueue, no WirelessMetadata gate); src/state/sessions.rs lines 17-30 (schedule_session), 43-59 (reported_session_parameters, the correct fallback), 61-84 (reported_session, the None => default() arm); src/ops/get_multicast_group_session.rs lines 152-177.

## Steps to Reproduce
Cause 1 (fixture iot-wireless-downlink-send-requires-wireless-metadata#task#7):
1. CreateWirelessDevice(Type="LoRaWAN", ...) and note Id (or use any device the account holds).
2. SendDataToWirelessDevice(Id=<id>, TransmitMode=0, PayloadData=<base64>) with the WirelessMetadata member OMITTED.
3. Emulator answers 202 with a MessageId; AWS answers HTTP 400 with x-amzn-errortype ValidationException and Message "Please input Wireless Metadata".
4. ListQueuedMessages(Id=<id>): the emulator holds the frame AWS never accepted.

Cause 2 (fixtures iot-wireless-multicast-session-start-on-deleted-group#task#2, iotwireless-multicast-group-session-schedule-window#task#2 / #task#7):
1. CreateMulticastGroup(Name=<unique>, LoRaWAN={RfRegion: "US915", DlClass: "ClassC"}) and note Id. Do NOT start a session.
2. GetMulticastGroup(Id=<id>) and record LoRaWAN.DefaultSessionParameters.DlDr and .DlFreq (both non-null).
3. GetMulticastGroupSession(Id=<id>): the emulator's 200 body contains neither LoRaWAN.DlDr nor LoRaWAN.DlFreq; AWS returns both, equal to the values from step 2, and no SessionStartTime/SessionTimeout.

Cause 3 (fixture iotwireless-multicast-group-session-schedule-window#task#12):
1. CreateMulticastGroup(LoRaWAN={RfRegion: "US915", DlClass: "ClassC"}) -> Id.
2. StartMulticastGroupSession(Id=<id>, LoRaWAN={SessionStartTime: <an instant inside the accepted window, date-time form>, SessionTimeout: 60, DlDr: 9, DlFreq: 923300000}) -> 204.
3. GetMulticastGroupSession(Id=<id>): the emulator's 200 body carries an empty LoRaWAN block; AWS returns DlDr, DlFreq, SessionStartTime (date-time) and SessionTimeout equal to the plan accepted in step 2.
