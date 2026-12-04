Issue-Source: trace-sweep-divergence
Issue-Trace: gameliftstreams-disassociate-applications-request-validation
Issue-Step: task#11
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: gameliftstreams-disassociate-applications-request-validation
Issue-Shape-Id: com.amazonaws.gameliftstreams#GameLiftStreams
Issue-Key: gameliftstreams|GetStreamGroup|2xx->2xx|$.LocationStates[*].OnDemandCapacity
Issue-Commit: fe58e28c8b45d96c243acd5da74967cb7c507d13

# gameliftstreams GetStreamGroup reports LocationState.OnDemandCapacity as 0 for a location configured through MaximumCapacity

> _Note: this issue was identified against the code base at commit `fe58e28c8b45d96c243acd5da74967cb7c507d13`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetStreamGroup

## Description
One cause.

Cause 1 of 1: a stream-group READ projects LocationState.OnDemandCapacity from the stored deprecated OnDemandCapacity setting alone, so the member collapses to 0 for a location whose configuration carried its elastic capacity under MaximumCapacity, where the recording has that configured capacity echoed under OnDemandCapacity as well.

AWS: Smithy (services/service-com-amazonaws-gameliftstreams-gameliftstreams/smithy-model/com-amazonaws-gameliftstreams-gameliftstreams.json): GetStreamGroup is GET /streamgroups/{Identifier}, HTTP 200, output GetStreamGroupOutput.LocationStates -> list of com.amazonaws.gameliftstreams#LocationState. LocationState.OnDemandCapacity targets OnDemandCapacity, integer, @range min 0, documented as "The streaming capacity that Amazon GameLift Streams can allocate in response to stream requests, and then de-allocate when the session has terminated"; LocationState.MaximumCapacity is a separate integer member (@range min 0) documented as "the maximum capacity that the service can allocate for you". On the INPUT side the two are not independent: LocationConfiguration.OnDemandCapacity is @deprecated (message "This input field is deprecated in favor of explicit MaximumCapacity values.", since 2025-12-17) and documents "This field is deprecated. Use MaximumCapacity instead. This parameter cannot be used with MaximumCapacity or TargetIdleCapacity in the same location configuration. ... Default is 0 when creating a stream group or adding a location." The model does not state how a READ echoes the two names of that one elastic-capacity setting, so for that part: recorded behavior only. The recording for this fixture answers GetStreamGroup with HTTP 200 and LocationStates[0].OnDemandCapacity equal to the elastic capacity the location configuration asked for (2 in the fixture) — i.e. the capacity named under MaximumCapacity is reported under the deprecated member's name too — while every other member of the same LocationState (LocationName, Status, AlwaysOnCapacity, TargetIdleCapacity, MaximumCapacity, RequestedCapacity, AllocatedCapacity, IdleCapacity, InternalVpcIpv4CidrBlock) already agrees and no error is involved. Hypothesis: because OnDemandCapacity is the deprecated SPELLING of the elastic-capacity setting MaximumCapacity now carries, AWS echoes a location's elastic capacity under both members when that configuration names no always-on capacity of its own; the contrasting recording in fixture gameliftstreams-stream-group-application-association-lifecycle (whose configuration names AlwaysOnCapacity BESIDE MaximumCapacity, and which expects 0 there) is owned by the open issue 20261129T002613Z-gameliftstreams-locationstate-ondemandcapacity-is-derived-from-maximumcapacity-instead.md and argues the opposite reading, so the distinguishing factor is the presence of an always-on setting rather than the deprecated member being absent. Both recordings must be satisfied by ONE rule.

Emulator: the read path serves LocationState from the stream-group state projection, whose on_demand_capacity member is filled from the location slot's elastic-capacity helper. That helper now answers the STORED deprecated OnDemandCapacity setting only, so a location configured through MaximumCapacity has nothing to echo and the read reports 0. In the replay, GetStreamGroup answers HTTP 200 with $.LocationStates[0].OnDemandCapacity = 0 where the recording has 2; status, response shape and every other key of the step match.

Why: a client that reads a stream group to learn what capacity its locations hold sees no elastic capacity at all for a location it configured with one. Code that sums AlwaysOnCapacity + OnDemandCapacity to size how many concurrent sessions a location can take, that polls the group until a non-zero elastic capacity appears before placing StartStreamSession, or that round-trips a read back into UpdateStreamGroup / AddStreamGroupLocations concludes the location is always-on-only and under-provisions or refuses to stream. Because the zero comes out of state rather than out of one reply, it is served again by every later read of the same group, so the mistake does not self-correct.

Fix: the stream-group state projection, not the serializer or the handler — the LocationState construction in the gameliftstreams service state (its on_demand_capacity member) and the location slot's elastic-capacity helper that feeds it. The helper must answer the location's elastic capacity the way AWS echoes it, covering BOTH spellings of that one configuration setting (the deprecated OnDemandCapacity and the MaximumCapacity that deprecates it) instead of the stored deprecated member alone, while still yielding the 0 that the always-on-configured recording expects; MaximumCapacity keeps reporting the stored maximum-capacity setting on its own member. The already-open issue 20261201T070801Z-gameliftstreams-createstreamgroup-reply-reports-locationstate-ondemandcapacity-as-0.md carries the CreateStreamGroup side of the same projection and the replay does NOT report it as owning this GetStreamGroup cluster (owned_by is empty), and 20261129T002613Z-gameliftstreams-locationstate-ondemandcapacity-is-derived-from-maximumcapacity-instead.md owns the contrasting lifecycle recording; neither covers this step, so the three must be reconciled into one rule rather than by flipping the helper back and forth.

Traces: gameliftstreams-disassociate-applications-request-validation#task#11 (GetStreamGroup, HTTP 200 expected and returned).

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout: emulator_up=true, bootstrap_signal=false, 13 fixtures replayed, 98 steps total, 78 passed, 19 mismatched, 1 errored, score 79.6%, 9 divergence clusters.

Divergence cluster service=gameliftstreams|GetStreamGroup|status=200->200|keys=$.LocationStates[0].OnDemandCapacity
  fixture gameliftstreams-disassociate-applications-request-validation step task#11 (GetStreamGroup)
  expected HTTP 200, actual HTTP 200
  expected $.LocationStates[0].OnDemandCapacity = 2
  actual   $.LocationStates[0].OnDemandCapacity = 0
  detail: "$.LocationStates[0].OnDemandCapacity: value_mismatch (expected 2, got 0)"
  affected_count 1; stub_path empty and owned_by EMPTY, i.e. no filed issue carries this replay key.
  No other response key of the step diverges, so the status, the error-free shape and the remaining LocationState members already match.

Model (smithy_query, shape query on services/service-com-amazonaws-gameliftstreams-gameliftstreams/smithy-model/com-amazonaws-gameliftstreams-gameliftstreams.json):
  LocationState.OnDemandCapacity -> OnDemandCapacity, integer, @range min 0, doc "The streaming capacity that Amazon GameLift Streams can allocate in response to stream requests, and then de-allocate when the session has terminated. ..."
  LocationState.MaximumCapacity -> MaximumCapacity, integer, @range min 0 (a separate member), doc "This indicates the maximum capacity that the service can allocate for you. ..."
  LocationConfiguration.OnDemandCapacity -> @deprecated{message "This input field is deprecated in favor of explicit MaximumCapacity values.", since "2025-12-17"}, doc "This field is deprecated. Use MaximumCapacity instead. This parameter cannot be used with MaximumCapacity or TargetIdleCapacity in the same location configuration. ... Default is 0 when creating a stream group or adding a location."
  LocationConfiguration doc: "When configuring a location for the first time, you must specify a numeric value for at least one of the two capacity types."

Source (services/service-com-amazonaws-gameliftstreams-gameliftstreams/src/state.rs):
  line 1277 — `on_demand_capacity: Some(slot.elastic_capacity()),` inside `location_state()`, the projection the group reads serve.
  lines 978-980 — `pub fn elastic_capacity(&self) -> i32 { self.on_demand_capacity.unwrap_or(0).max(0) }` — the stored deprecated member only, so a MaximumCapacity-configured location answers 0.
  line 1279 — `maximum_capacity: Some(slot.maximum_capacity.unwrap_or(0).max(0))`, the stored maximum-capacity setting already reported on its own member.
  lines 953-959 — `requested_capacity()` already falls back across always_on -> maximum -> on_demand, so the stored settings needed to echo this member are present in state; the divergence is in the projection, not in parsing or storage.

## Steps to Reproduce
1. Boot the emulator and point a gameliftstreams client (or plain HTTP) at it.
2. POST /streamgroups (CreateStreamGroup) with a valid Description and StreamClass and a LocationConfigurations entry that carries its elastic capacity under MaximumCapacity (the member that deprecates OnDemandCapacity) and names no OnDemandCapacity of its own.
3. Let the location reach ACTIVE, then GET /streamgroups/<identifier> (GetStreamGroup).
4. Read LocationStates[0] of the 200 reply: the emulator reports OnDemandCapacity = 0, while the recording for the same request shape reports the configured elastic capacity there (2 in the fixture). MaximumCapacity and every other LocationState member match.
5. Repeat the GET: the same zero is served again, so the value is wrong in the state projection rather than in a single reply.

Or re-replay fixture gameliftstreams-disassociate-applications-request-validation, step task#11.
