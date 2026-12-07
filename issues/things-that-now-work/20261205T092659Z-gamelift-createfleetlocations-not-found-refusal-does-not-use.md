Issue-Source: trace-sweep-divergence
Issue-Trace: gamelift-fleet-error-paths
Issue-Step: task#4
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: gamelift-fleet-error-paths
Issue-Shape-Id: com.amazonaws.gamelift#GameLift
Issue-Key: gamelift|CreateFleetLocations|4xx->4xx|$.Message
Issue-Commit: ba559d831bb89378b3e537ee6a65cbce84d54f21

# gamelift CreateFleetLocations not-found refusal does not use AWS's message wording

> _Note: this issue was identified against the code base at commit `ba559d831bb89378b3e537ee6a65cbce84d54f21`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateFleetLocations

## Description
One cause: the emulator's CreateFleetLocations not-found refusal carries a message the GameLift service never produces.

Cause 1 of 1 - NotFoundException message for an unknown FleetId is not AWS's wording.
AWS: CreateFleetLocations takes a required FleetId (Smithy: com.amazonaws.gamelift#CreateFleetLocationsInput.FleetId -> FleetIdOrArn, @required, @length 1-512, @pattern ^[a-z]*fleet-[a-zA-Z0-9\-]+$|^arn:.*:[a-z]*fleet\/[a-z]*fleet-[a-zA-Z0-9\-]+$) and a required Locations list (LocationConfigurationList, @length 1-100). When the FleetId is syntactically valid but names no fleet in the account/Region, the call is refused with HTTP 400 and error code NotFoundException (Smithy: com.amazonaws.gamelift#NotFoundException, client error, httpError 400, member Message: NonEmptyString; documented as "The requested resource was not found. The resource was either not created yet or deleted."). The message AWS returns for this error class is the fixed text "Fleet " ... " is not found" wrapped around exactly one variable part: the fleet identifier as supplied in the request's FleetId — i.e. "Fleet <FleetId> is not found". Fixed text: "Fleet " and " is not found". Variable part: the request's FleetId, substituted verbatim.
Emulator: the HTTP status (400) and the error code (NotFoundException) are correct, but the message is "Cannot find fleet with ID <FleetId>" — different fixed text, and the variable part is placed at the end instead of between the two fixed fragments.
Why: for an error class the message is part of the contract. Clients, SDK error-classification/retry helpers and test assertions that match on the refusal text — or that surface it to an operator — see wording no AWS Region ever produces, so a fleet-not-found condition on CreateFleetLocations is reported with a string the caller was not written against. Code paths that distinguish a missing fleet from other 400s by message text misclassify it.
Fix: the CreateFleetLocations handler's not-found error construction, and the shared gamelift fleet-lookup helper if the wording is produced there, must build the message as "Fleet <requested FleetId> is not found". The concrete fleet id in the recording is a per-run/placeholder value and is NOT part of the requirement; only the fixed text and the substitution of the request's FleetId are.
Traces: gamelift-fleet-error-paths#task#4.

Related but NOT covering this: open issue 20261204T083231Z-gamelift-describefleetlocationattributes-location-list-is-incomplete-and-the.md carries the same wording defect for DescribeFleetLocationAttributes (its replay keys are gamelift|DescribeFleetLocationAttributes|... only) and open issue 20261029T183132Z-gamelift-responses-omit-modeled-fields-matchmaking-defaults-terminationtime.md covers omitted response members on other operations. Neither carries the replay key for the CreateFleetLocations step above, so a fix to either would leave this operation diverging. If the wording comes from one shared fleet-lookup helper, fixing it there closes both, but this step must still be re-replayed.

## Evidence
gamelift-fleet-error-paths#task#4, CreateFleetLocations, expected HTTP 400 / actual HTTP 400, error code NotFoundException in both.
$.Message: value_mismatch — expected 'Fleet fleet-00000000-0000-0000-0000-000000000000 is not found', got 'Cannot find fleet with ID fleet-00000000-0000-0000-0000-000000000000'.
Fixed text required: 'Fleet ' + <FleetId> + ' is not found'. The id 'fleet-00000000-0000-0000-0000-000000000000' is the value taken from the request's FleetId member and is not itself part of the requirement.
Divergence key: service=gamelift|CreateFleetLocations|status=400->400|keys=$.Message. Verdict: mismatch. Cluster affected_count 1.

## Steps to Reproduce
1. Replay the wire corpus (simparity-wire-aws-v1) against the emulator.
2. Call CreateFleetLocations with a syntactically valid but non-existent FleetId (e.g. fleet-00000000-0000-0000-0000-000000000000) and any valid single-entry Locations list.
3. Assert HTTP 400 and error code NotFoundException (both already correct), then assert Message is exactly 'Fleet <the FleetId you sent> is not found'. The emulator returns 'Cannot find fleet with ID <the FleetId you sent>'.
4. Re-replay gamelift-fleet-error-paths#task#4 to confirm the cause is closed.
