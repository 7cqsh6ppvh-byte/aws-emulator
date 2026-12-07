Issue-Source: trace-sweep-divergence
Issue-Trace: directconnect-catalog-describe-locations
Issue-Step: task#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: directconnect-catalog-describe-locations
Issue-Shape-Id: com.amazonaws.directconnect#OvertureService
Issue-Key: directconnect|DescribeLocations|2xx->2xx|$.locations[*]
Issue-Commit: 545fd280b563f1605bb82b2a9701f1d1630b4c77

# DescribeLocations catalog diverges past the sixth entry: locations missing and FlatRateTier billing modes absent

> _Note: this issue was identified against the code base at commit `545fd280b563f1605bb82b2a9701f1d1630b4c77`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeLocations

## Description
Cause 1 of 1: the emulator's DescribeLocations location catalog diverges from AWS's from list index 6 onward, both in which locations it contains and in the billing-mode detail each location carries.

AWS: Smithy: DescribeLocations has an empty input (input_shape Unit) and returns Locations.locations : LocationList of Location; Location members are locationCode, locationName, region, availablePortSpeeds, availableProviders, availableMacSecPortSpeeds and availableBillingModes : AvailableBillingModeList of AvailableBillingMode {billingMode : BillingMode enum, availablePortSpeeds, includedRegions : IncludedRegionList}; BillingMode enum values are PayAsYouGo, FlatRateTier1..FlatRateTier5, PortPairFlatRateTier1..PortPairFlatRateTier5. The model does not enumerate the physical location catalog itself, so for the catalog contents this is recorded behavior only: the recording shows AWS returning a longer location list whose entries from index 6 on include locations the emulator does not serve at all (for example locationCode CSDE1 / locationName "CoreSite DE1, Denver, CO" in region us-west-2), and shows each such location advertising the full set of availableBillingModes — a PayAsYouGo entry plus FlatRateTier1..FlatRateTier5 entries, each FlatRate entry carrying availablePortSpeeds and the includedRegions list of Regions covered by that tier. Status is 200 in both the recording and the emulator; this is a response-body divergence, not a status or error-code one.

Emulator: the response is 200 but the list differs from index 6 through index 9 ($.locations[6], $.locations[7], $.locations[8], $.locations[9] all diverge). At index 6, where the recording has the CoreSite Denver entry, the emulator instead serves the Equinix Seattle entry (locationCode EqSe3-EQ), i.e. the catalog is short by at least one entry and everything after the gap is shifted. The entries the emulator does return also carry a truncated availableBillingModes: only a single {billingMode: PayAsYouGo, availablePortSpeeds: [...]} element, with none of the FlatRateTier1..FlatRateTier5 elements and therefore no includedRegions data anywhere in the response.

Why: DescribeLocations is the discovery call a client makes before CreateConnection / CreateLAG, so a client driven by the emulator cannot select a location that AWS does offer (any request naming an absent locationCode will be rejected by the emulator even though it is valid on AWS), and position-indexed consumers read the wrong location because the gap shifts the tail of the list. Because every location reports PayAsYouGo as its only billing mode, a client that chooses a flat-rate tier, or that reads includedRegions to decide which Regions a tier covers, concludes flat-rate billing is unavailable everywhere and that no tier-to-Region mapping exists.

Fix: the DirectConnect DescribeLocations handler's backing catalog data (the seeded static location table it serializes from) — it needs the full location set in AWS's order, and each location's availableBillingModes needs the FlatRateTier1..FlatRateTier5 entries with their availablePortSpeeds and includedRegions, not PayAsYouGo alone.

Traces: directconnect-catalog-describe-locations#task#1 (divergence key service=directconnect|DescribeLocations|status=200->200|keys=$.locations[6],$.locations[7],$.locations[8],$.locations[9]).

No open issue covers this; the three open issues naming directconnect are about CloudFormation resource types, a CloudFormation PROPERTY_VALIDATION message and the service-quotas default-quota catalog, none of which touch DescribeLocations.

## Evidence
Fixture directconnect-catalog-describe-locations, step task#1, operation DescribeLocations. Expected status 200, actual status 200; body mismatch on $.locations[6] through $.locations[9].

Expected $.locations[6] (recorded AWS): locationCode 'CSDE1', locationName 'CoreSite DE1, Denver, CO', region 'us-west-2', availablePortSpeeds ['100G','1G','10G'], availableMacSecPortSpeeds ['100G','10G'], availableProviders [9 providers], availableBillingModes = PayAsYouGo (['100G','1G','10G']) plus FlatRateTier1 (includedRegions ['us-west-1']), FlatRateTier2, FlatRateTier3, FlatRateTier4 and FlatRateTier5, each with availablePortSpeeds ['10G','100G'] and its own includedRegions list.

Actual $.locations[6] (emulator): locationCode 'EqSe3-EQ', locationName 'Equinix SE3, Seattle, WA | Equinix, SE3, Seattle, WA', region 'us-west-2', availableBillingModes = [{billingMode 'PayAsYouGo', availablePortSpeeds ['100G','1G','10G']}] only — no FlatRateTier* elements and no includedRegions.

The literal location codes, provider lists and Region lists above are the recording's values filling AWS's shape; the requirement is that the catalog contain the locations AWS serves, in AWS's order, each with its full availableBillingModes including the FlatRateTier tiers and their includedRegions.

## Steps to Reproduce
1. Boot the emulator from this checkout.
2. Replay fixture directconnect-catalog-describe-locations, step task#1 (DescribeLocations with an empty request body against the directconnect endpoint).
3. Compare the response's locations list element by element with the recorded response: elements 6..9 differ — element 6 is the Equinix SE3 Seattle entry instead of the CoreSite DE1 Denver entry (locationCode CSDE1), confirming the catalog is missing entries and shifted.
4. Inspect availableBillingModes on any returned location: the emulator yields only a PayAsYouGo entry, while the recording yields PayAsYouGo plus FlatRateTier1..FlatRateTier5 with includedRegions.
