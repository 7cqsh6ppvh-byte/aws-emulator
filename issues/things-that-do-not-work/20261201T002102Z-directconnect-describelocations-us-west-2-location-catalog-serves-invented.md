Issue-Source: trace-sweep-divergence
Issue-Trace: directconnect-catalog-describe-locations
Issue-Step: task#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: directconnect-catalog-describe-locations
Issue-Shape-Id: com.amazonaws.directconnect#OvertureService
Issue-Key: directconnect|DescribeLocations|2xx->2xx|$.locations[*]
Issue-Commit: 59e16e3c78e062ed800b2244dada77b1a8f604fb

# DescribeLocations us-west-2 location catalog serves invented rows past the fourth element

> _Note: this issue was identified against the code base at commit `59e16e3c78e062ed800b2244dada77b1a8f604fb`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeLocations

## Description
Cause 1 of 1: the seeded Direct Connect location catalog diverges from the recorded us-west-2 DescribeLocations response from the fifth element onward, so six of the ten published Location elements are locations AWS does not publish in that Region while the locations it does publish are absent.

AWS: DescribeLocations takes smithy.api#Unit (no input members) and returns Locations { locations: LocationList }, each Location carrying locationCode, locationName, region, availablePortSpeeds, availableProviders, availableMacSecPortSpeeds and availableBillingModes (Smithy: com.amazonaws.directconnect#DescribeLocations -> Locations/Location; errors DirectConnectClientException 400, DirectConnectServerException 500). WHICH locations a Region publishes, and each one's speeds, delivery-partner roster and billing modes, is recorded behavior only — the model constrains none of it. The recording is HTTP 200 with ten locations for the signed Region us-west-2, and its fifth element (index 4) is locationCode "TPS19", locationName "TierPoint, Seattle, WA", availablePortSpeeds ["1G","10G"], availableMacSecPortSpeeds ["10G"], availableProviders ["Verizon","Zayo Group","TierPoint","AT&T","XO Communications","Arelion"], and availableBillingModes carrying PayAsYouGo on the location's own port speeds PLUS the full five-tier flat-rate ladder (FlatRateTier1..FlatRateTier5 on ["10G","100G"]) whose includedRegions are disjoint distance bands measured from the location's metro — the nearest band for this Seattle row being its own Region, us-west-2. Elements at indices 5 through 9 are likewise locations the recording publishes and the emulator does not.

Emulator: answers HTTP 200 with ten locations and matches the recording exactly for the first four elements, then substitutes catalogued rows for the rest. At index 4 it serves locationCode "EqSe3-EQ", locationName "Equinix SE3, Seattle, WA | Equinix, SE3, Seattle, WA" with a sixteen-name provider roster, availableMacSecPortSpeeds for 100G/10G and availableBillingModes holding only PayAsYouGo — no flat-rate tier at all — and indices 5..9 are five further rows (Flexential Hillsboro, two Pittock Block demarcations, T5@Portland, TierPoint Seattle) that do not appear in the recorded response. The replay reports every one of $.locations[4] .. $.locations[9] as the expected element missing, i.e. a positional element-for-element mismatch across the whole tail of the list, including locations whose entire flat-rate ladder is dropped.

Why: DescribeLocations is the discovery call a client makes to pick the locationCode it then passes to CreateConnection or CreateInterconnect, and to decide whether a site offers MACsec and which billing mode it can request there. A client driven off the emulated catalog selects codes AWS does not offer in us-west-2 (so the same program fails against AWS with an invalid-location rejection), never sees the locations AWS does offer there, and reads every tail location as usage-billing-only when AWS publishes a five-tier flat-rate ladder for it — so capability and cost logic keyed on availableBillingModes/availableMacSecPortSpeeds is wrong for most of the Region's catalog.

Fix: the operation's seeded state, not its handler or serializer — the first four elements round-trip byte-identically, so rendering is correct and the stored catalog rows are what diverge. Correct the us-west-2 rows of the catalog table and the flat-rate ladder constants they reference so the Region publishes the recorded ten locations, in the recorded order, each with the recorded code, name, port speeds, MACsec speeds, provider roster and full billing-mode ladder; the invented rows for that Region must go rather than be appended alongside, since the recorded list length is itself part of the response.

Traces: directconnect-catalog-describe-locations#task#1 (DescribeLocations, expected 200, actual 200, element mismatch at $.locations[4] through $.locations[9]).

## Evidence
Fixture directconnect-catalog-describe-locations step task#1, DescribeLocations. Expected status 200, actual status 200 — the divergence is in the body.

Divergence key: service=directconnect|DescribeLocations|status=200->200|keys=$.locations[4],$.locations[5],$.locations[6],$.locations[7],$.locations[8],$.locations[9]

$.locations[4] expected (recorded): {'locationCode': 'TPS19', 'locationName': 'TierPoint, Seattle, WA', 'region': 'us-west-2', 'availablePortSpeeds': ['1G', '10G'], 'availableMacSecPortSpeeds': ['10G'], 'availableProviders': ['Verizon', 'Zayo Group', 'TierPoint', 'AT&T', 'XO Communications', 'Arelion'], 'availableBillingModes': [PayAsYouGo on ['1G','10G'], FlatRateTier1 on ['10G','100G'] includedRegions ['us-west-2'], FlatRateTier2 on ['10G','100G'] includedRegions ['us-east-2','eu-west-1','us-east-1','eu-west-2','us-west-1'], FlatRateTier3, FlatRateTier4, FlatRateTier5 each on ['10G','100G'] with their own disjoint includedRegions bands]}

$.locations[4] actual (emulator): {'locationCode': 'EqSe3-EQ', 'locationName': 'Equinix SE3, Seattle, WA | Equinix, SE3, Seattle, WA', 'region': 'us-west-2', 'availablePortSpeeds': ['100G', '1G', '10G'], 'availableMacSecPortSpeeds': ['100G', '10G'], 'availableProviders': [16 names incl. 'Telstra', 'Colt', 'Console Connect', 'Internet2', 'Equinix, Inc.', 'Comcast'], 'availableBillingModes': [{'billingMode': 'PayAsYouGo', 'availablePortSpeeds': ['100G', '1G', '10G']}]} — no flat-rate tier published.

$.locations[5] .. $.locations[9]: same shape of failure, each recorded element reported missing because the emulator occupies that position with a different location (Flexential Hillsboro / Pittock Block x2 / T5@Portland / TierPoint Seattle).

$.locations[0] .. $.locations[3] match the recording exactly, which localises the defect to the stored catalog rows rather than to the handler or the output serializer.

Source of the served data: services/service-com-amazonaws-directconnect-overtureservice/src/state/published_locations.rs — the catalog table's region "us-west-2" rows after the fourth (EqSe3-EQ at ~line 650 onward through TierPointSEA at ~line 740), whose comments already label themselves as catalogued guesses rather than recorded facts; rendered by state/location_catalog.rs and returned unchanged by src/ops/describe_locations.rs (lines 165-174).

## Steps to Reproduce
1. Boot the emulator from this checkout and replay fixture directconnect-catalog-describe-locations.
2. At step task#1 the client calls directconnect DescribeLocations with no input, signed for us-west-2.
3. Compare the returned locations list element-by-element against the recorded 200 response: elements 0-3 match; elements 4-9 are different locations entirely, and the recorded locations (starting with locationCode TPS19, 'TierPoint, Seattle, WA', which publishes FlatRateTier1..FlatRateTier5 alongside PayAsYouGo) appear nowhere in the response.
4. Equivalently, assert that the response contains a location whose locationCode is TPS19 and whose availableBillingModes include FlatRateTier1 with includedRegions ['us-west-2'] — the emulator publishes no such element.
