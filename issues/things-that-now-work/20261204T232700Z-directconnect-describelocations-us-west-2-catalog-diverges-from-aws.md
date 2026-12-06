Issue-Source: trace-sweep-divergence
Issue-Trace: directconnect-catalog-describe-locations
Issue-Step: task#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: directconnect-catalog-describe-locations
Issue-Shape-Id: com.amazonaws.directconnect#OvertureService
Issue-Key: directconnect|DescribeLocations|2xx->2xx|$.locations[*]
Issue-Commit: 9b08f69024dfadbf9c6058287083a5649c76903c

# DescribeLocations us-west-2 catalog diverges from AWS after the fifth location

> _Note: this issue was identified against the code base at commit `9b08f69024dfadbf9c6058287083a5649c76903c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeLocations

## Description
Cause 1 of 1: the tail of the `us-west-2` Direct Connect location catalog is populated with locations AWS does not publish there, so `DescribeLocations` answers 200 with a list whose first five elements are right and whose last five name different buildings, with different port speeds, provider rosters, MACsec speeds and billing modes.

AWS: Smithy: `DescribeLocations` takes `smithy.api#Unit` and returns `Locations$locations` (`LocationList` of `Location` { locationCode, locationName, region, availablePortSpeeds, availableProviders, availableMacSecPortSpeeds, availableBillingModes }); errors `DirectConnectClientException` (HTTP 400) and `DirectConnectServerException` (HTTP 500). The model fixes the SHAPE only and says nothing about which locations a Region publishes, so the catalog contents are recorded behavior only. The recording shows `us-west-2` publishing ten locations in a fixed published order, and its SIXTH element (`$.locations[5]`) is the whole-building Portland row: locationCode `PEH51`, locationName `Pittock Block, Portland, OR`, region `us-west-2`, availablePortSpeeds [100G, 1G, 10G], availableMacSecPortSpeeds [100G, 10G], availableProviders [Datapath.io GmbH, Verizon, Allstream, Zayo Group, AT&T, XO Communications, Arelion], and availableBillingModes carrying `PayAsYouGo` plus the full five-tier flat-rate ladder measured from the Pacific Northwest metros (`FlatRateTier1` .. `FlatRateTier5`, each on [10G, 100G] and each naming its own disjoint band of includedRegions, tier 1 being the location's own Region). Elements six through ten of the recorded list are all different from what is served.

Emulator: 200 with ten `us-west-2` locations whose first five agree, and whose sixth is `EqSe3-EQ` / `Equinix SE3, Seattle, WA | Equinix, SE3, Seattle, WA` publishing `availableBillingModes` = [`PayAsYouGo`] alone. The replay reports every one of `$.locations[5]`, `$.locations[6]`, `$.locations[7]`, `$.locations[8]` and `$.locations[9]` as diverging (status 200 -> 200, verdict mismatch), i.e. the last half of the Region's published list is wrong wholesale, not a single field.

Why: `DescribeLocations` is how a client enumerates the `locationCode` values it may then pass to `CreateConnection`, `CreateInterconnect` and `CreateLag`. A client that picks a code from the emulator's list can pick one AWS does not publish in that Region (the call then fails against AWS), and can never pick one AWS does publish but the emulator omits. The same rows also decide what a client believes it can configure: a location served with `PayAsYouGo` alone and no MACsec-capable speeds leads a client to skip the flat-rate billing mode and the MACsec port speeds AWS actually offers there, and a client that compares the catalog against expected inventory sees drift that does not exist.

Fix: the seeded location catalog in this service's state, not the operation. The handler (`src/ops/describe_locations.rs`) is a pure read that renders whatever rows the store holds for the signed Region, so the wrong rows come from the catalog seed and its per-row rendering — `src/state/published_locations.rs` (`BUILT_IN_LOCATIONS`, the `region: "us-west-2"` rows after the recorded `EqSe2-EQ` / `EqSe2-WBE` / `SNAP` / `ECPO1` / `TPS19` ones, which are commented as catalogued guesses) and the rendering it feeds in `src/state/location_catalog.rs`. The flat-rate band sets the recording needs for this Region already exist there (`PACIFIC_NORTHWEST_FLAT_RATE_LADDER`); it is the row identities, speeds, MACsec flags and provider rosters of the tail entries that must come from the recording.

No existing open issue covers this operation; the open `directconnect: DirectConnectGateway responses omit directConnectGatewayArn and directConnectGatewayType` issue is a different operation family and does not cover the location catalog.

Traces: fixture `directconnect-catalog-describe-locations`, step `task#1`.

## Evidence
Fixture `directconnect-catalog-describe-locations`, step `task#1`, operation `DescribeLocations`, verdict mismatch, expected_status 200, actual_status 200.

Diverging response paths: `$.locations[5]`, `$.locations[6]`, `$.locations[7]`, `$.locations[8]`, `$.locations[9]`.

`$.locations[5]` expected (recorded AWS):
  locationCode: `PEH51`
  locationName: `Pittock Block, Portland, OR`
  region: `us-west-2`
  availablePortSpeeds: [`100G`, `1G`, `10G`]
  availableMacSecPortSpeeds: [`100G`, `10G`]
  availableProviders: [`Datapath.io GmbH`, `Verizon`, `Allstream`, `Zayo Group`, `AT&T`, `XO Communications`, `Arelion`]
  availableBillingModes: `PayAsYouGo` on [100G, 1G, 10G]; `FlatRateTier1` on [10G, 100G] includedRegions [us-west-2]; `FlatRateTier2` .. `FlatRateTier5` on [10G, 100G], each naming its own disjoint includedRegions band

`$.locations[5]` actual (emulator):
  locationCode: `EqSe3-EQ`
  locationName: `Equinix SE3, Seattle, WA | Equinix, SE3, Seattle, WA`
  region: `us-west-2`
  availablePortSpeeds: [`100G`, `1G`, `10G`]
  availableMacSecPortSpeeds: [`100G`, `10G`]
  availableProviders: [`Telstra`, `Colt`, `Verizon`, `Console Connect`, `Internet2`, `Megaport`, `GTT`, `Allstream`, `Equinix, Inc.`, `Zayo Group`, `CenturyLink`, `AT&T`, `Comcast`, `PacketFabric`, `Telus`, `Arelion`]
  availableBillingModes: `PayAsYouGo` only — no flat-rate tier at all

The list LENGTH agrees (ten `us-west-2` locations) and the first five elements pass, so this is the published identity and attributes of the tail rows, not a count or an ordering-only difference. Note the generic requirement: the recorded codes, names, speeds, rosters and billing-mode bands above are the catalog AWS publishes for this Region; host, port, request id and clock values play no part in this comparison.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay wire fixture `directconnect-catalog-describe-locations`.
2. At step `task#1`, call `DescribeLocations` (empty body) against the `directconnect` endpoint with a request signed for `us-west-2`.
3. Read `locations` from the 200 response and compare element by element with the recorded response.
4. Elements 0..4 match; elements 5..9 diverge. Element 5 is served as `EqSe3-EQ` (`Equinix SE3, Seattle, WA | Equinix, SE3, Seattle, WA`, `availableBillingModes` = PayAsYouGo only) where the recording has `PEH51` (`Pittock Block, Portland, OR`, PayAsYouGo plus the full five-tier Pacific Northwest flat-rate ladder).
