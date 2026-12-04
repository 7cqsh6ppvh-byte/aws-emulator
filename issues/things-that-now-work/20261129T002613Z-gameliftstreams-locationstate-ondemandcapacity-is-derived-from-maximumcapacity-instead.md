Issue-Source: trace-sweep-divergence
Issue-Trace: gameliftstreams-stream-group-application-association-lifecycle
Issue-Step: task#6
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: gameliftstreams-stream-group-application-association-lifecycle
Issue-Shape-Id: com.amazonaws.gameliftstreams#GameLiftStreams
Issue-Key: gameliftstreams|GetStreamGroup|2xx->2xx|$.LocationStates[*].OnDemandCapacity
Issue-Commit: a683f8311719090b58baa5d52d8795a15e8ca76e

# gameliftstreams LocationState.OnDemandCapacity is derived from MaximumCapacity instead of the deprecated OnDemandCapacity setting

> _Note: this issue was identified against the code base at commit `a683f8311719090b58baa5d52d8795a15e8ca76e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetStreamGroup

## Description
One cause. A stream-group read reports a non-zero LocationStates[].OnDemandCapacity for a location whose configuration never named OnDemandCapacity, because the emulator aliases the location's MaximumCapacity setting onto the reported OnDemandCapacity.

Cause 1 of 1: LocationState.OnDemandCapacity reports the elastic capacity configured through MaximumCapacity

AWS: GetStreamGroup (Smithy: GET /streamgroups/{Identifier}, 200, output GetStreamGroupOutput with LocationStates -> list of com.amazonaws.gameliftstreams#LocationState) reports each location's capacity settings back as separate members. LocationState.OnDemandCapacity (integer, @range min 0) is the echo of the location configuration's OnDemandCapacity member, and that INPUT member is @deprecated ("This input field is deprecated in favor of explicit MaximumCapacity values.", since 2025-12-17) with documented default "Default is 0 when creating a stream group or adding a location" and the explicit statement "This parameter cannot be used with MaximumCapacity or TargetIdleCapacity in the same location configuration." LocationState.MaximumCapacity is a distinct member carrying the maximum-capacity setting. So for a location configured WITHOUT the deprecated OnDemandCapacity, AWS reports OnDemandCapacity as its default 0 and reports the configured bound under MaximumCapacity only. Recorded behavior confirms this: the lifecycle fixture's stream-group reads expect LocationStates[0].OnDemandCapacity = 0 while the other capacity members of the same LocationState (AlwaysOnCapacity, MaximumCapacity, TargetIdleCapacity, RequestedCapacity, AllocatedCapacity, IdleCapacity) all match. Hypothesis: the two members are kept independent on the wire precisely because one is the deprecated spelling of the setting and the other the current one, so a client can tell which spelling configured the location.

Emulator: the stream-group projection computes the reported OnDemandCapacity as `maximum_capacity.or(on_demand_capacity).unwrap_or(0)` — i.e. it treats MaximumCapacity and the deprecated OnDemandCapacity as one "elastic capacity" and reports that single number under BOTH members. For a location configured through MaximumCapacity (no OnDemandCapacity in the request) the reply therefore carries the maximum-capacity value under OnDemandCapacity. In the replayed lifecycle, GetStreamGroup answers HTTP 200 with LocationStates[0].OnDemandCapacity = 2 where AWS answers 0; status, error-free shape and every other LocationState member agree.

Why: a client reading LocationState cannot tell a location configured with on-demand (deprecated) capacity from one configured with a maximum-capacity bound — the two members report the same number. Code that migrates off the deprecated member by checking "is OnDemandCapacity still 0?", that sums AlwaysOnCapacity + OnDemandCapacity to estimate billable elastic capacity, or that round-trips a read into UpdateStreamGroup/AddStreamGroupLocations (where OnDemandCapacity may NOT be sent together with MaximumCapacity or TargetIdleCapacity) gets a wrong answer or builds a request AWS refuses.

Fix: the stream-group state projection, not the serializer: the LocationState construction in the gameliftstreams service state, where on_demand_capacity is filled from the slot's elastic-capacity helper. Report the location's stored OnDemandCapacity setting (defaulting to 0 when the configuration named none) under LocationState.OnDemandCapacity, and keep MaximumCapacity as the only member reporting the maximum-capacity setting. The internal elastic-capacity notion may stay for the capacity arithmetic (stream_capacity / allocated_capacity / the group roll-up), but it must not be what the OnDemandCapacity member echoes.

Traces: gameliftstreams-stream-group-application-association-lifecycle#task#6 (also #task#8 and #task#16 of the same fixture, same cluster). Not covered by the open issue 20261127T120935Z-gameliftstreams-validationexception-bodies-diverge-from-aws-raw-pattern.md, which is about 400 ValidationException BODIES; this is a 200 success-payload value.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout (13 fixtures, 98 steps, 75 passed, 23 mismatched, score 76.5%; emulator_up=true, bootstrap_signal=false).

Divergence cluster service=gameliftstreams|GetStreamGroup|status=200->200|keys=$.LocationStates[0].OnDemandCapacity
  fixture gameliftstreams-stream-group-application-association-lifecycle step task#6 (GetStreamGroup, HTTP 200 expected and returned)
  expected $.LocationStates[0].OnDemandCapacity: 0
  actual   $.LocationStates[0].OnDemandCapacity: 2
  same divergence at steps task#8 and task#16 of the same fixture (affected_count 3)
  no other key of the response diverges, so status, error-free shape and the remaining LocationState members already match.

Model (smithy_query on services/service-com-amazonaws-gameliftstreams-gameliftstreams/smithy-model/com-amazonaws-gameliftstreams-gameliftstreams.json):
  LocationState.OnDemandCapacity -> OnDemandCapacity, integer, @range min 0, doc "The streaming capacity that Amazon GameLift Streams can allocate in response to stream requests, and then de-allocate when the session has terminated."
  LocationState.MaximumCapacity -> MaximumCapacity, integer, @range min 0 (separate member)
  LocationConfiguration.OnDemandCapacity -> @deprecated{message: "This input field is deprecated in favor of explicit MaximumCapacity values.", since: "2025-12-17"}, doc "This field is deprecated. Use MaximumCapacity instead. This parameter cannot be used with MaximumCapacity or TargetIdleCapacity in the same location configuration. ... Default is 0 when creating a stream group or adding a location."

Source (services/service-com-amazonaws-gameliftstreams-gameliftstreams/src/state.rs):
  line 1239 — `on_demand_capacity: Some(slot.elastic_capacity()),` in the LocationState projection
  lines 938-943 — `pub fn elastic_capacity(&self) -> i32 { self.maximum_capacity.or(self.on_demand_capacity).unwrap_or(0).max(0) }`
  line 1241 — `maximum_capacity: Some(slot.maximum_capacity.unwrap_or(0).max(0))`, i.e. the same stored setting is already reported under its own member.
  The stored settings themselves are faithful: LocationSlot::activating (line 848) copies always_on/on_demand/target_idle/maximum straight from the LocationConfiguration, so the information needed to echo OnDemandCapacity correctly is present in state.

## Steps to Reproduce
1. Boot the emulator and point a gameliftstreams client (or plain HTTP) at it.
2. POST /streamgroups creating a stream group whose LocationConfigurations entry names AlwaysOnCapacity and MaximumCapacity and does NOT name the deprecated OnDemandCapacity.
3. Wait for the location to reach ACTIVE, then GET /streamgroups/<id> (GetStreamGroup).
4. Read LocationStates[0]. The emulator reports OnDemandCapacity equal to the MaximumCapacity that was configured; AWS reports OnDemandCapacity 0 (the default for a configuration that did not name it) and only MaximumCapacity carries that value.

Or re-replay fixture gameliftstreams-stream-group-application-association-lifecycle, steps task#6, task#8 and task#16.
