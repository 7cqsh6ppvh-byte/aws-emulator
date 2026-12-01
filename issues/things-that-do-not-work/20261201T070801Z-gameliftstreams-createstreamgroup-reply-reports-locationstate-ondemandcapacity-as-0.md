Issue-Source: trace-sweep-divergence
Issue-Trace: gameliftstreams-disassociate-applications-request-validation
Issue-Step: setup#4
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: gameliftstreams-disassociate-applications-request-validation
Issue-Shape-Id: com.amazonaws.gameliftstreams#GameLiftStreams
Issue-Key: gameliftstreams|CreateStreamGroup|2xx->2xx|$.LocationStates[*].OnDemandCapacity
Issue-Commit: ddbf8eedb55b141b4bb10666e68faea29f8a5fde

# gameliftstreams CreateStreamGroup reply reports LocationState.OnDemandCapacity as 0 for a location configured through MaximumCapacity

> _Note: this issue was identified against the code base at commit `ddbf8eedb55b141b4bb10666e68faea29f8a5fde`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateStreamGroup

## Description
One cause. The 201 reply of CreateStreamGroup echoes the new group's LocationStates, and the emulator reports LocationState.OnDemandCapacity as the service default 0 for a location whose configuration carried its elastic capacity under MaximumCapacity, where the recording shows that configured capacity echoed under OnDemandCapacity as well.

Cause 1 of 1: LocationState.OnDemandCapacity is echoed from the stored deprecated OnDemandCapacity member alone, so it collapses to 0 for a location configured through MaximumCapacity

AWS: Smithy: CreateStreamGroup (POST /streamgroups, http code 201, output CreateStreamGroupOutput.LocationStates -> list of com.amazonaws.gameliftstreams#LocationState); LocationState.OnDemandCapacity -> OnDemandCapacity, integer, @range min 0, documented as "the streaming capacity that Amazon GameLift Streams can allocate in response to stream requests, and then de-allocate when the session has terminated"; LocationState.MaximumCapacity is a separate member of the same shape; the INPUT member LocationConfiguration.OnDemandCapacity is @deprecated (message "This input field is deprecated in favor of explicit MaximumCapacity values.", since 2025-12-17) with the documented rule "This field is deprecated. Use MaximumCapacity instead. This parameter cannot be used with MaximumCapacity or TargetIdleCapacity in the same location configuration. ... Default is 0 when creating a stream group or adding a location." The model does not state how the reply echoes the two names of the same elastic capacity, so for that part: recorded behavior only. The recording shows the create reply of this fixture answering HTTP 201 with LocationStates[0].OnDemandCapacity = 2 — i.e. the elastic capacity the location configuration asked for, reported under the deprecated member's name too — while every other member of that same LocationState (LocationName, Status, AlwaysOnCapacity, TargetIdleCapacity, MaximumCapacity, RequestedCapacity, AllocatedCapacity, IdleCapacity, InternalVpcIpv4CidrBlock) already agrees. Hypothesis: because OnDemandCapacity is the deprecated SPELLING of the elastic-capacity setting that MaximumCapacity now carries, AWS echoes the location's elastic capacity under both members for a location whose configuration names that capacity and no always-on capacity of its own; the contrasting recording of fixture gameliftstreams-stream-group-application-association-lifecycle (reported in the open issue 20261129T002613Z-gameliftstreams-locationstate-ondemandcapacity-is-derived-from-maximumcapacity-instead.md, whose configuration names AlwaysOnCapacity BESIDE MaximumCapacity) expects 0 there, so the always-on setting is what distinguishes the two recordings rather than the deprecated member being absent.

Emulator: the stream-group LocationState projection fills on_demand_capacity from the location slot's elastic-capacity helper, which now reads the STORED deprecated OnDemandCapacity setting only (`self.on_demand_capacity.unwrap_or(0).max(0)`). A location configured through MaximumCapacity therefore has nothing to echo and the reply reports 0. In the replay, CreateStreamGroup answers HTTP 201 with $.LocationStates[0].OnDemandCapacity = 0 where the recording has 2; status and every other response key match, and no error is involved.

Why: a client that reads the create reply to learn the capacity its new stream group was provisioned with sees no elastic capacity at all for the location it just configured. Code that sums AlwaysOnCapacity + OnDemandCapacity to size how many concurrent sessions the group can take, that waits for a non-zero elastic capacity before placing a StartStreamSession, or that round-trips the created group's LocationStates back into UpdateStreamGroup/AddStreamGroupLocations, concludes the location is always-on-only and under-provisions or refuses to stream. The same zero is then served by the subsequent reads of the group, so the error does not self-correct.

Fix: the stream-group state projection, not the serializer — the LocationState construction in the gameliftstreams service state (the on_demand_capacity member of location_state) and the elastic-capacity helper on the location slot that feeds it. The helper must answer the location's elastic capacity as AWS echoes it, covering BOTH spellings of that configuration setting (the deprecated OnDemandCapacity and the MaximumCapacity that deprecates it) rather than only the stored deprecated member, while keeping the 0 the always-on-configured recording expects; MaximumCapacity keeps reporting the stored maximum-capacity setting on its own member. Note that the open issue 20261129T002613Z-gameliftstreams-locationstate-ondemandcapacity-is-derived-from-maximumcapacity-instead.md owns the GetStreamGroup side of this member and argues for the opposite reading, so the two recordings must be reconciled in ONE rule rather than by flipping the helper again; that issue does not cover this CreateStreamGroup cluster, which the replay reports unowned.

Traces: gameliftstreams-disassociate-applications-request-validation#setup#4 (CreateStreamGroup, 201 expected and returned). The same fixture's GetStreamGroup read at task#11 shows the same value diverging and is owned by the issue named above.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout: emulator_up=true, bootstrap_signal=false, 13 fixtures replayed, 98 steps, 77 passed, 21 mismatched, score 78.6%.

Divergence cluster service=gameliftstreams|CreateStreamGroup|status=201->201|keys=$.LocationStates[0].OnDemandCapacity
  fixture gameliftstreams-disassociate-applications-request-validation step setup#4 (CreateStreamGroup)
  expected HTTP 201, actual HTTP 201
  expected $.LocationStates[0].OnDemandCapacity = 2
  actual   $.LocationStates[0].OnDemandCapacity = 0
  affected_count 1; owned_by empty and stub_path empty, i.e. no filed issue carries this replay key.
  No other response key of the step diverges, so status, shape and the remaining LocationState members already match.

Model (smithy_query on services/service-com-amazonaws-gameliftstreams-gameliftstreams/smithy-model/com-amazonaws-gameliftstreams-gameliftstreams.json):
  CreateStreamGroup: http {method POST, uri /streamgroups, code 201}, output CreateStreamGroupOutput with LocationStates (list of LocationState).
  LocationState.OnDemandCapacity -> OnDemandCapacity, integer, @range min 0.
  LocationState.MaximumCapacity -> MaximumCapacity, integer, @range min 0 (separate member).
  LocationConfiguration.OnDemandCapacity -> @deprecated{message "This input field is deprecated in favor of explicit MaximumCapacity values.", since "2025-12-17"}, doc "This field is deprecated. Use MaximumCapacity instead. This parameter cannot be used with MaximumCapacity or TargetIdleCapacity in the same location configuration. ... Default is 0 when creating a stream group or adding a location."

Source (services/service-com-amazonaws-gameliftstreams-gameliftstreams/src/state.rs):
  line 1236 — `on_demand_capacity: Some(slot.elastic_capacity()),` in the LocationState projection used by the create reply, the group reads and AddStreamGroupLocations.
  lines 937-939 — `pub fn elastic_capacity(&self) -> i32 { self.on_demand_capacity.unwrap_or(0).max(0) }` — the stored deprecated member only, so a MaximumCapacity-configured location answers 0.
  line 1238 — `maximum_capacity: Some(slot.maximum_capacity.unwrap_or(0).max(0))`, the stored maximum-capacity setting on its own member.
  lines 848-858 — LocationSlot::activating copies always_on/on_demand/target_idle/maximum straight from the LocationConfiguration, so state holds everything needed to echo this member; the divergence is in the projection, not in storage or parsing.

## Steps to Reproduce
1. Boot the emulator and point a gameliftstreams client (or plain HTTP) at it.
2. POST /streamgroups (CreateStreamGroup) with a valid Description and StreamClass and a LocationConfigurations entry that carries its elastic capacity under MaximumCapacity (the member that deprecates OnDemandCapacity) and does not name OnDemandCapacity.
3. Read LocationStates[0] of the 201 reply: the emulator reports OnDemandCapacity = 0, while the recording for the same request shape has the configured elastic capacity (2 in the fixture) echoed there. MaximumCapacity and every other LocationState member match.
4. GET /streamgroups/<id> afterwards and the same zero is served again, so the value is wrong in state's projection and not only in the create reply.

Or re-replay fixture gameliftstreams-disassociate-applications-request-validation, step setup#4.
