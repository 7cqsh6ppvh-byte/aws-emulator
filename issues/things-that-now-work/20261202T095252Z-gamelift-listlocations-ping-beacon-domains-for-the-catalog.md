Issue-Source: trace-sweep-divergence
Issue-Trace: gamelift-catalog-list-locations
Issue-Step: task#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: gamelift-catalog-list-locations
Issue-Shape-Id: com.amazonaws.gamelift#GameLift
Issue-Key: gamelift|ListLocations|2xx->2xx|$.Locations[*].PingBeacon.UDPEndpoint.Domain
Issue-Commit: 10aaa0ed4ac97ad7e55c2ee2e2469d2d3e840c70

# gamelift ListLocations ping-beacon domains for the catalog tail are built from the emulator's own region, not the location's

> _Note: this issue was identified against the code base at commit `10aaa0ed4ac97ad7e55c2ee2e2469d2d3e840c70`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListLocations

## Description
One cause, one fault: the managed-location catalog ListLocations serves no longer derives each location's PingBeacon.UDPEndpoint.Domain from that location's own name; the tail of the catalog is filled in with beacons that name the emulator's own region (and the wrong local-zone prefix), and the same beacon domain is repeated for different locations.

Cause 1 of 1: PingBeacon.UDPEndpoint.Domain does not correspond to the location it is returned for.
AWS: recorded behavior only - the Smithy model constrains the member but not its value (ListLocations output Locations: LocationModelList, paginated with Limit range 1-200 and NextToken; LocationModel members LocationName, LocationArn, PingBeacon; PingBeacon.UDPEndpoint of shape UDPEndpoint with Domain: NonZeroAndMaxString @length 1-1024 and Port: PositiveInteger @range min 1; the docs say only "The domain name of the UDP endpoint" and that ping beacons are "fixed endpoints that you can use to measure network latency between a player device and an Amazon GameLift Servers hosting location"). The recording shows the value is a function of the location itself, in two forms: for a plain AWS Region location the beacon domain is gamelift-ping.<that location's region>.api.aws (recorded: ap-northeast-1 -> gamelift-ping.ap-northeast-1.api.aws, ap-northeast-2 -> gamelift-ping.ap-northeast-2.api.aws, ap-south-2 -> gamelift-ping.ap-south-2.api.aws, us-east-1 -> gamelift-ping.us-east-1.api.aws), and for a local-zone location the beacon domain is gamelift-ping-<that location's zone code>.<that location's parent region>.api.aws (recorded: gamelift-ping-nyc.us-east-1.api.aws). The fixed text is the literal "gamelift-ping" prefix, the optional "-<zone>" suffix on it, and the literal ".api.aws" suffix; the variable parts are the zone code and the region, and both must be taken from the location entry the beacon is attached to. The particular 46 catalog members, their order and the port are environment/catalog data and are not the requirement; the derivation is.
Emulator: the last five catalog entries carry beacon domains whose region segment is always the emulator's own region and whose zone prefix belongs to a different location than the entry it is attached to. Replay of gamelift-catalog-list-locations#task#1 (ListLocations, 200 expected and 200 returned, so the status and envelope are right) reports $.Locations[41].PingBeacon.UDPEndpoint.Domain = gamelift-ping.us-west-2.api.aws where the location's own beacon is gamelift-ping.ap-northeast-1.api.aws; [42] = gamelift-ping-den.us-west-2.api.aws vs gamelift-ping.ap-northeast-2.api.aws; [43] = gamelift-ping-lax.us-west-2.api.aws vs gamelift-ping-nyc.us-east-1.api.aws; [44] = gamelift-ping-phx.us-west-2.api.aws vs gamelift-ping.ap-south-2.api.aws; [45] = gamelift-ping-phx.us-west-2.api.aws vs gamelift-ping.us-east-1.api.aws. Note that [44] and [45] are handed the SAME domain, so the beacon value is not even unique per location. The leading entries of the catalog match, so the table is right at the head and degenerates at the tail. Hypothesis: the per-location beacon table is shorter than the location list and the remaining entries fall back to a locally-built "own region" beacon (reusing the last zone prefixes), rather than each entry's domain being computed from its LocationName.
Why: PingBeacon exists so a game client can measure player latency to each hosting location and place the session in the closest one. A client that pings these entries measures the latency to the emulator's single region five times over, so every one of those locations looks equidistant (and two of them identical). Latency-based fleet/queue placement built on that reply chooses the wrong location, and a client that parses the domain to recover the region/zone of a location mis-identifies it.
Fix: the ListLocations handler's managed-location catalog source - the per-location PingBeacon.UDPEndpoint data must be derived from each entry's LocationName (gamelift-ping.<region>.api.aws for a Region location, gamelift-ping-<zone>.<region>.api.aws for a local zone) for every entry in the catalog, instead of a partial table with an own-region fallback.
Traces: gamelift-catalog-list-locations#task#1.

Related: open issue 20261029T183132Z-gamelift-responses-omit-modeled-fields-matchmaking-defaults-terminationtime.md (its Cause 4 covers ListLocations serving only a single own-region entry with no PingBeacon at all). That cause no longer describes what the emulator does - the catalog and the beacons are now served - and the replay does not report this cluster as owned by it, so this residual derivation defect is filed separately; it does not cover it.

## Evidence
Fixture gamelift-catalog-list-locations, step task#1, operation ListLocations, expected status 200, actual status 200, verdict mismatch (cluster affects 1 step).
Diverging members (expected vs actual):
  $.Locations[41].PingBeacon.UDPEndpoint.Domain: expected 'gamelift-ping.ap-northeast-1.api.aws', got 'gamelift-ping.us-west-2.api.aws'
  $.Locations[42].PingBeacon.UDPEndpoint.Domain: expected 'gamelift-ping.ap-northeast-2.api.aws', got 'gamelift-ping-den.us-west-2.api.aws'
  $.Locations[43].PingBeacon.UDPEndpoint.Domain: expected 'gamelift-ping-nyc.us-east-1.api.aws', got 'gamelift-ping-lax.us-west-2.api.aws'
  $.Locations[44].PingBeacon.UDPEndpoint.Domain: expected 'gamelift-ping.ap-south-2.api.aws', got 'gamelift-ping-phx.us-west-2.api.aws'
  $.Locations[45].PingBeacon.UDPEndpoint.Domain: expected 'gamelift-ping.us-east-1.api.aws', got 'gamelift-ping-phx.us-west-2.api.aws'
Every returned tail domain carries the emulator's own region (us-west-2) regardless of the location it belongs to, and entries [44] and [45] are given the identical domain. Entries [0]..[40] matched, so only the tail of the catalog is affected. The literal region/zone strings above are the recorded catalog's values and are examples: the requirement is that each entry's domain be derived from that entry's own LocationName.

## Steps to Reproduce
1. Replay the wire corpus (simparity-wire-aws-v1) against the emulator.
2. Call ListLocations with no filters and no Limit.
3. Walk the returned Locations list and, for each entry, compare PingBeacon.UDPEndpoint.Domain against the entry's own LocationName: a Region location must yield gamelift-ping.<region>.api.aws and a local-zone location gamelift-ping-<zone>.<region>.api.aws.
4. Observe that the final entries instead carry gamelift-ping[-<zone>].<emulator's own region>.api.aws, with a zone prefix belonging to another location and with one domain repeated across two different locations.
5. Re-replay gamelift-catalog-list-locations#task#1 to confirm the cause is closed.
