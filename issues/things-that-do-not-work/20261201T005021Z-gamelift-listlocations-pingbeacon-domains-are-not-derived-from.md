Issue-Source: trace-sweep-divergence
Issue-Trace: gamelift-catalog-list-locations
Issue-Step: task#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: gamelift-catalog-list-locations
Issue-Shape-Id: com.amazonaws.gamelift#GameLift
Issue-Key: gamelift|ListLocations|2xx->2xx|$.Locations[*].PingBeacon.UDPEndpoint.Domain
Issue-Commit: d8dee6f504e02dbd1be758f7d37021a18ac90479

# gamelift ListLocations PingBeacon domains are not derived from the location — every beacon points at the emulator's own region

> _Note: this issue was identified against the code base at commit `d8dee6f504e02dbd1be758f7d37021a18ac90479`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListLocations

## Description
One cause.

Cause 1 of 1: ListLocations serves a managed-location catalog whose PingBeacon.UDPEndpoint.Domain does not correspond to the location it is attached to.

AWS: ListLocations returns the GameLift-supported location catalog, and each managed location carries PingBeacon.UDPEndpoint with a Domain and a Port. Smithy (com.amazonaws.gamelift#GameLift): ListLocations output Locations: LocationModelList, paginated (Limit range 1-200, NextToken); LocationModel members LocationName (LocationStringModel, pattern ^[A-Za-z0-9\-]+$), LocationArn (custom locations only) and PingBeacon; PingBeacon.UDPEndpoint -> UDPEndpoint{Domain: NonZeroAndMaxString, Port: PositiveInteger}, whose Port doc says "For Amazon GameLift Servers ping beacons, this is typically port 7770" and whose Domain doc says "The domain name of the UDP endpoint". The model does not state the domain's spelling, so for the Domain form this is recorded behavior only: in the recording every beacon domain is a function of its OWN location name — a managed AWS Region location <region> gets gamelift-ping.<region>.api.aws, and a local-zone location <region>-<city>-<n> gets gamelift-ping-<city>.<region>.api.aws. The requirement is that relationship (the beacon of a location resolves in that location), not any one recorded hostname; the region names and zone cities in a given catalog are environment data.

Emulator: the beacon domain is unrelated to the entry it is attached to — every domain it emits names the emulator's own region (us-west-2) with a city suffix that appears to come from a fixed rotating list rather than from the location. For the five entries the replay reports, the location asks for an ap-northeast-1 / ap-northeast-2 / us-east-1-nyc / ap-south-2 / us-east-1 beacon and the emulator answers gamelift-ping.us-west-2.api.aws, gamelift-ping-den.us-west-2.api.aws, gamelift-ping-lax.us-west-2.api.aws, gamelift-ping-phx.us-west-2.api.aws and gamelift-ping-phx.us-west-2.api.aws respectively — note the same domain served for two different locations, which cannot be a correct per-location beacon under any region mapping. Status is 200/200; only the Domain members diverge.

Why: PingBeacon exists so a game client can UDP-probe each candidate hosting location and pick the lowest-latency one. A client that reads these domains probes one region (or the same host twice) for every location, so all measured latencies are identical and the placement decision built on them is arbitrary; a client that instead parses the domain to recover the location it belongs to derives the wrong location entirely.

Fix: the ListLocations handler's location-catalog source — the beacon domain must be generated from each catalog entry's own LocationName (region form gamelift-ping.<region>.api.aws, local-zone form gamelift-ping-<city>.<region>.api.aws) instead of from the emulator's configured region plus a positional suffix.

Related: the open issue "GameLift responses omit modeled fields: matchmaking defaults, TerminationTime, managed locations" (20261029T183132Z-gamelift-responses-omit-modeled-fields-matchmaking-defaults-terminationtime.md) raised ListLocations as its Cause 4, when the emulator returned a single us-west-2 entry with no PingBeacon at all. The catalog now has the full set of entries and beacons, so that cause no longer describes what is served; this issue is the residual defect in how each beacon's Domain is derived, and it is reported as unowned by the replay.

Traces: gamelift-catalog-list-locations#task#1.

## Evidence
gamelift-catalog-list-locations#task#1, ListLocations, expected_status 200 / actual_status 200, verdict mismatch (host_not_own on five Domain members):
  $.Locations[41].PingBeacon.UDPEndpoint.Domain: expected 'gamelift-ping.ap-northeast-1.api.aws', got 'gamelift-ping.us-west-2.api.aws'
  $.Locations[42].PingBeacon.UDPEndpoint.Domain: expected 'gamelift-ping.ap-northeast-2.api.aws', got 'gamelift-ping-den.us-west-2.api.aws'
  $.Locations[43].PingBeacon.UDPEndpoint.Domain: expected 'gamelift-ping-nyc.us-east-1.api.aws', got 'gamelift-ping-lax.us-west-2.api.aws'
  $.Locations[44].PingBeacon.UDPEndpoint.Domain: expected 'gamelift-ping.ap-south-2.api.aws', got 'gamelift-ping-phx.us-west-2.api.aws'
  $.Locations[45].PingBeacon.UDPEndpoint.Domain: expected 'gamelift-ping.us-east-1.api.aws', got 'gamelift-ping-phx.us-west-2.api.aws'
Fixed part of the expectation: the literal prefix 'gamelift-ping', the literal suffix '.api.aws', and the '-<city>' infix used for a local zone. Variable parts taken from the catalog entry itself: the <region> segment and, for a local zone, the <city> token — both read off that entry's LocationName. Entries [44] and [45] receiving the identical domain shows the value is not a function of the location at all.

## Steps to Reproduce
1. Replay the wire corpus (simparity-wire-aws-v1) against the emulator.
2. Call ListLocations with no filters.
3. For each returned entry, compare PingBeacon.UDPEndpoint.Domain against the entry's own LocationName: a Region location <region> must yield gamelift-ping.<region>.api.aws and a local zone <region>-<city>-<n> must yield gamelift-ping-<city>.<region>.api.aws. Observe that every domain names the emulator's region instead, and that at least two distinct locations are given the same domain.
4. Re-replay gamelift-catalog-list-locations#task#1 to confirm the fix.
