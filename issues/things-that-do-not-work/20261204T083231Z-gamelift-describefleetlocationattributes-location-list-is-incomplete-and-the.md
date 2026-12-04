Issue-Source: trace-sweep-divergence
Issue-Trace: gamelift-fleet-locations-management
Issue-Step: task#5
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: gamelift-fleet-locations-management gamelift-anywhere-fleet-lifecycle
Issue-Shape-Id: com.amazonaws.gamelift#GameLift
Issue-Key: gamelift|DescribeFleetLocationAttributes|2xx->2xx|$.LocationAttributes[*]
Issue-Key: gamelift|DescribeFleetLocationAttributes|4xx->4xx|$.Message
Issue-Commit: f3d454c450565bd0b245befa8aede4e5545ba53c

# gamelift DescribeFleetLocationAttributes: location list is incomplete and the not-found refusal is not AWS's wording

> _Note: this issue was identified against the code base at commit `f3d454c450565bd0b245befa8aede4e5545ba53c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeFleetLocationAttributes

## Description
Three independent causes, one shared fault: the emulator's DescribeFleetLocationAttributes handler does not reproduce AWS's LocationAttributes projection, and its NotFoundException body does not use AWS's message wording. A fixer must close all THREE before submitting.

Cause 1 of 3 - LocationState omits PlayerGatewayStatus.
AWS: every LocationState in a DescribeFleetLocationAttributes reply carries PlayerGatewayStatus, the per-location player-gateway availability for that fleet. Smithy: com.amazonaws.gamelift#LocationState members Location (LocationStringModel, length 1-64, pattern ^[A-Za-z0-9\-]+$), Status (FleetStatus enum) and PlayerGatewayStatus (enum, values DISABLED | ENABLED) — documented as "The current status of player gateway in this location for this fleet. Note, even if a fleet has PlayerGatewayMode configured as ENABLED, player gateway might not be available in a specific location." For a fleet created without player gateway enabled the service reports DISABLED, which is what the recording shows for each of the fleet's custom locations.
Emulator: the member is absent from every LocationState entry; the emulator serves only {"Location": ..., "Status": ...}.
Why: a client that reads PlayerGatewayStatus to decide whether it may route players through the gateway in a given location gets null, cannot distinguish DISABLED from "not reported", and must either guess or treat the fleet as unusable. Round-tripping the location state back into a fleet-management call drops the setting.
Fix: the DescribeFleetLocationAttributes serializer for LocationState, backed by the fleet-location state record (it must store and report a per-location player-gateway status, defaulting to DISABLED when the fleet does not enable player gateway).
Traces: gamelift-fleet-locations-management#task#5.

Cause 2 of 3 - only the first fleet location is returned; the rest of the list is dropped.
AWS: DescribeFleetLocationAttributes returns one LocationAttributes entry per location of the fleet (the home Region plus every location added by CreateFleetLocations), subject to the Locations filter and to pagination via Limit/NextToken. Smithy: DescribeFleetLocationAttributesOutput.LocationAttributes is a LocationAttributesList with no maximum; the operation is @paginated (inputToken NextToken, outputToken NextToken, pageSize Limit), so a short list is only legitimate when a NextToken is returned. The recording adds two custom locations to the fleet and the recorded reply lists both, with no NextToken.
Emulator: LocationAttributes contains exactly one entry — the first location only — and no NextToken; the second location is missing entirely ($.LocationAttributes[1] expected present, got None).
Why: a multi-location fleet is invisible past its first location. A client that enumerates a fleet's locations to check readiness, to compute capacity per location, or to decide which locations to stop/start, sees a fleet with one location and will skip or wrongly re-create the others; because no NextToken is returned, the client has no signal that the page was truncated and cannot page to the rest.
Fix: the DescribeFleetLocationAttributes handler's state query (iterate every location recorded for the fleet rather than the first, apply the Locations filter, and emit NextToken when Limit truncates the list).
Traces: gamelift-fleet-locations-management#task#5.

Cause 3 of 3 - NotFoundException message for an unknown fleet is not AWS's wording.
AWS: calling DescribeFleetLocationAttributes with a fleet id that does not exist is refused with HTTP 400 and error code NotFoundException (Smithy: com.amazonaws.gamelift#NotFoundException, client error, httpError 400, member Message: NonEmptyString; documented as "The requested resource was not found. The resource was either not created yet or deleted."). The message AWS returns for this error class is the fixed text "Fleet " + " is not found" wrapped around one variable part: the fleet identifier exactly as it was supplied in the request's FleetId — i.e. "Fleet <FleetId> is not found".
Emulator: the status (400) and the error code (NotFoundException) are right, but the message is "Cannot find fleet with ID <FleetId>" — different fixed text and a different ordering of the variable part.
Why: the message is part of the contract for this error class. Clients, SDK retry/classification helpers and test assertions that match on the refusal text (or surface it to an operator) see wording no AWS region ever produces, so a fleet-not-found condition is reported with a string that does not match what the caller was written against.
Fix: the DescribeFleetLocationAttributes handler's not-found error construction (and the shared gamelift fleet-lookup helper, if the wording is produced there) must build the message as "Fleet <requested FleetId> is not found". The fleet id in the recording is a per-run generated value and is NOT part of the requirement; only the fixed text and the substitution of the request's FleetId are.
Traces: gamelift-anywhere-fleet-lifecycle#teardown#8.

Related but NOT covering these: open issue 20261029T183132Z-gamelift-responses-omit-modeled-fields-matchmaking-defaults-terminationtime.md covers omitted members on CreateMatchmakingConfiguration/DescribeMatchmakingConfigurations/DescribeFleetAttributes and the ListLocations managed-location catalog — a different operation set; it does not carry the replay key for either DescribeFleetLocationAttributes step above.

## Evidence
Cause 1: gamelift-fleet-locations-management#task#5 DescribeFleetLocationAttributes 200/200 — $.LocationAttributes[0] expected {'LocationState': {'Location': '<custom-location-1>', 'PlayerGatewayStatus': 'DISABLED', 'Status': 'ACTIVE'}}, got {'LocationState': {'Location': '<custom-location-1>', 'Status': 'ACTIVE'}}: PlayerGatewayStatus missing.
Cause 2: same step — $.LocationAttributes[1] expected {'LocationState': {'Location': '<custom-location-2>', 'PlayerGatewayStatus': 'DISABLED', 'Status': 'ACTIVE'}}, got None; the reply carried one entry and no NextToken where the recording carried two entries and no NextToken.
Cause 3: gamelift-anywhere-fleet-lifecycle#teardown#8 DescribeFleetLocationAttributes 400/400, NotFoundException — $.Message expected 'Fleet <FleetId> is not found', got 'Cannot find fleet with ID <FleetId>' (recorded FleetId fleet-42fb287b-a6c1-80f6-1563-c32a5197f24c is a per-run value; the fixed text is the requirement).

## Steps to Reproduce
1. Replay the wire corpus (simparity-wire-aws-v1).
2. Causes 1 and 2: CreateFleet (Anywhere/custom), then CreateFleetLocations adding two custom locations, then DescribeFleetLocationAttributes for that fleet with no Locations filter and no Limit. Count the LocationAttributes entries (both locations must be present, with no NextToken) and check LocationState.PlayerGatewayStatus on each (expect 'DISABLED').
3. Cause 3: call DescribeFleetLocationAttributes with a syntactically valid but non-existent FleetId (e.g. after DeleteFleet). Assert HTTP 400, error code NotFoundException, and Message exactly 'Fleet <the FleetId you sent> is not found'.
4. Re-replay gamelift-fleet-locations-management#task#5 and gamelift-anywhere-fleet-lifecycle#teardown#8 to confirm all three causes are closed.
