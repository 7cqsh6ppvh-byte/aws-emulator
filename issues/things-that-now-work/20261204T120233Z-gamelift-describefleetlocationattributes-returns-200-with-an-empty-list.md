Issue-Source: trace-sweep-divergence
Issue-Trace: gamelift-fleet-locations-management
Issue-Step: task#7
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: gamelift-fleet-locations-management
Issue-Shape-Id: com.amazonaws.gamelift#GameLift
Issue-Key: gamelift|DescribeFleetLocationAttributes|4xx->2xx|$
Issue-Key: gamelift|DescribeFleetLocationAttributes|4xx->2xx|$.Message
Issue-Key: gamelift|DescribeFleetLocationAttributes|4xx->2xx|$.__type
Issue-Key: gamelift|DescribeFleetLocationAttributes|4xx->2xx|status
Issue-Commit: addf8642a79ded7fc09ff5dcab1b8c815e5aa038

# gamelift DescribeFleetLocationAttributes returns 200 with an empty list instead of NotFoundException for a location the fleet is not in

> _Note: this issue was identified against the code base at commit `addf8642a79ded7fc09ff5dcab1b8c815e5aa038`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeFleetLocationAttributes

## Description
One cause: the emulator's DescribeFleetLocationAttributes handler treats a Locations filter that names a location the fleet is not (or is no longer) in as an empty result set instead of a not-found refusal.

Cause 1 of 1 - a Locations filter naming a location the fleet does not have must be refused with NotFoundException, not answered 200 with an empty LocationAttributes list.
AWS: DescribeFleetLocationAttributes retrieves per-location information for a fleet; its optional Locations member is documented as "A list of fleet locations to retrieve information for. Specify locations in the form of an Amazon Web Services Region code, such as us-west-2." When the request names a location that is not a location of that fleet - for example a custom location that was removed with DeleteFleetLocations - the service does not report success with nothing in it; it refuses the call with HTTP 400 and error code NotFoundException (Smithy: com.amazonaws.gamelift#DescribeFleetLocationAttributes errors include NotFoundException, client error, httpError 400; com.amazonaws.gamelift#NotFoundException, member Message: NonEmptyString, documented as "The requested resource was not found. The resource was either not created yet or deleted."). The message AWS returns for this error class is the fixed text "Fleet " + " is not present in location " wrapped around two variable parts, both taken from the request: the fleet identifier as supplied in FleetId and the location name as supplied in Locations - i.e. "Fleet <FleetId> is not present in location <Location>". The recording confirms both the code and that wording, and the fixture polls for it, so the condition is the steady state and not a propagation delay.
Emulator: the call succeeds. It answers HTTP 200 with {"FleetId": ..., "FleetArn": ..., "LocationAttributes": []} - no __type, no Message - and keeps answering that way for the whole poll window (poll capped at 60s, error code None not in ['NotFoundException'] after 7 attempts). The expected status 400 is never reached.
Why: a removed (or never-added) fleet location is indistinguishable from a location that exists but has no attributes to report. A client that calls DescribeFleetLocationAttributes with an explicit Locations filter to confirm a DeleteFleetLocations took effect, or to verify a location before stopping/starting capacity there, gets a success and an empty list; it cannot tell "this location is not part of the fleet" from "this location is part of the fleet and reported nothing", so it will either report the teardown as not yet complete forever or, worse, proceed to drive capacity at a location the fleet does not have. Error-path tests that assert NotFoundException see a 2xx and either hang on a poll or pass a success through as a valid state.
Fix: the DescribeFleetLocationAttributes handler's state query and its error construction - after resolving the fleet, every entry of the request's Locations filter must be checked against the locations recorded for that fleet, and the first entry that is not one of them must raise NotFoundException (HTTP 400) with Message built as "Fleet <requested FleetId> is not present in location <the requested location>", rather than the filter silently narrowing the result set to nothing. The fleet id and location name in the recording are per-run generated values and are NOT part of the requirement; only the fixed text and the substitution of the request's values are.
Traces: gamelift-fleet-locations-management#task#7.

Related but NOT covering this: open issue 20261204T083231Z-gamelift-describefleetlocationattributes-location-list-is-incomplete-and-the.md covers the same operation but three different causes - a missing LocationState.PlayerGatewayStatus member, a truncated LocationAttributes list on the unfiltered 200 reply (task#5), and the wording of the NotFoundException raised for an unknown FLEET id (teardown#8). None of those is the refusal for a known fleet queried at a location it does not have, and that issue does not carry the replay key gamelift-fleet-locations-management#task#7. Making the list complete would not produce this 400: a filter naming a location the fleet lacks must still be refused.

## Evidence
gamelift-fleet-locations-management#task#7, operation DescribeFleetLocationAttributes.
Expected (recorded AWS): HTTP 400 with body {"__type": "NotFoundException", "Message": "Fleet <FleetId> is not present in location <Location>"} - fixed text "Fleet " / " is not present in location ", with <FleetId> and <Location> substituted from the request (the recorded run shows FleetId fleet-0db14cbe-2a30-4d3a-d1a4-5775c57b2694 and location custom-sim2real-probe-gamelift-loc2-a5702df2, both per-run values, not requirements).
Actual (emulator): HTTP 200 with {"FleetId": "fleet-0db14cbe-...", "FleetArn": "arn:aws:gamelift:<region>:<account>:fleet/fleet-0db14cbe-...", "LocationAttributes": []}.
Field-level verdicts from the replay: status: expected 400, got 200; $.__type: missing (expected 'NotFoundException', got None); $.Message: missing (expected the not-present-in-location text, got None); $: poll capped at 60s / poll: error code None not in ['NotFoundException'] after 7 attempt(s).

## Steps to Reproduce
1. Replay the wire corpus (simparity-wire-aws-v1) against the emulator.
2. CreateFleet for an Anywhere/custom fleet, then CreateFleetLocations adding two custom locations, then DeleteFleetLocations removing the second one (the fixture's earlier steps in gamelift-fleet-locations-management).
3. Call DescribeFleetLocationAttributes with that FleetId and Locations = [the removed custom location].
4. Assert HTTP 400, error code NotFoundException (__type), and Message exactly 'Fleet <the FleetId you sent> is not present in location <the location you sent>'. The emulator instead answers 200 with LocationAttributes: [] and never transitions, so a poll for the error exhausts its window.
5. Re-replay gamelift-fleet-locations-management#task#7 to confirm the cause is closed.
