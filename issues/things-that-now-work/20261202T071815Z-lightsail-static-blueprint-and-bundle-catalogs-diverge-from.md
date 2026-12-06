Issue-Source: trace-sweep-divergence
Issue-Trace: lightsail-catalog-get-blueprints
Issue-Step: task#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: lightsail-catalog-get-blueprints lightsail-catalog-and-operations-lifecycle lightsail-catalog-get-bundles
Issue-Shape-Id: com.amazonaws.lightsail#Lightsail_20161128
Issue-Key: lightsail|GetBlueprints|2xx->2xx|$.blueprints[*]
Issue-Key: lightsail|GetBlueprints|2xx->2xx|$.blueprints[*].licenseUrl
Issue-Key: lightsail|GetBlueprints|2xx->2xx|$.blueprints[*].productUrl
Issue-Key: lightsail|GetBundles|2xx->2xx|$.bundles[*]
Issue-Commit: 576b7533b0d18a75f0743451295611907703a047

# Lightsail static blueprint and bundle catalogs diverge from AWS: wrong blueprint set and URLs, truncated bundle list (3 causes)

> _Note: this issue was identified against the code base at commit `576b7533b0d18a75f0743451295611907703a047`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetBlueprints

## Description
The two Lightsail catalog readers (GetBlueprints, GetBundles) answer 200 but serve seed data that is not the catalog AWS publishes: the blueprint list differs in membership, order and per-entry product/license URLs, and the bundle list stops roughly half way through AWS's list, dropping every large instance tier and the whole WINDOWS bundle family. This bundle has 3 causes and all 3 must be closed.

Cause 1 of 3: GetBlueprints serves a blueprint set that does not match AWS's catalog (standalone catalog read).
  AWS: 200 with `blueprints` holding AWS's published Blueprint list, in AWS's order, each entry carrying blueprintId, name, group, type ('os' or 'app'), description, isActive, minPower, version, versionCode, productUrl, licenseUrl and platform. Smithy: GetBlueprints -> GetBlueprintsResult.blueprints -> BlueprintList of Blueprint (members blueprintId -> NonEmptyString, name -> ResourceName, group, type -> BlueprintType, description, isActive, minPower, version, versionCode, productUrl 'The product URL to learn more about the image or blueprint', licenseUrl 'The end-user license agreement URL for the image or blueprint', platform -> InstancePlatform). The model does not fix WHICH blueprints exist, so the entry set itself is recorded behavior only: the recording returns ~39 entries including app blueprints the emulator does not list at all, and publishes for each marketplace blueprint a `productUrl` of the AWS Marketplace product-page form and a `licenseUrl` pointing at that product's EULA document.
  Emulator: 200, but from index 2 onward the list is not the recorded catalog: entries AWS lists are absent, entries AWS does not list are inserted, and for the marketplace-backed entries both URL members carry different values (a different Marketplace product-page form and a different EULA document id). The divergence is therefore in catalog membership, ordering AND per-entry values, not in one field of one entry.
  Why: a client picks a blueprintId off GetBlueprints and feeds it to CreateInstances; when the served catalog omits blueprints AWS offers and offers blueprints AWS does not, that selection either finds no candidate (a console/launch flow filtering on type='app' or on a specific blueprintId sees an empty or wrong choice set) or picks an id that does not exist on real AWS, so code validated against the emulator breaks on the real service. A caller that surfaces licenseUrl for EULA acceptance shows the wrong document.
  Fix: the static blueprint catalog table behind GetBlueprints in the lightsail service crate (the handler's seed catalog data) — make its entry set, ordering and per-entry productUrl/licenseUrl match the AWS catalog the corpus records.
  Traces: lightsail-catalog-get-blueprints#task#1.

Cause 2 of 3: the same GetBlueprints catalog diverges on the lifecycle path, where one catalog slot holds a different blueprint entirely.
  AWS: 200 with the same published BlueprintList; at the recorded position the entry is an 'app'-type blueprint (group/type 'app', a non-zero minPower, the Lightsail EULA licenseUrl) and the following entries are the marketplace blueprints with AWS's product/license URLs. Smithy as in Cause 1; the specific slot contents are recorded behavior only.
  Emulator: 200 with an 'os'-type blueprint (`opensuse_15`) occupying that position instead of the recorded app blueprint, and the subsequent entries' productUrl/licenseUrl members again differing from AWS's values for the same blueprintIds.
  Why: confirms the divergence is the catalog data itself rather than one fixture's view of it — a client enumerating app blueprints (Lightsail's app/os split drives the launch wizard's two lists) gets an OS image where AWS returns an application stack, so type-filtered enumeration and minPower-based bundle compatibility checks both compute the wrong answer.
  Fix: same static blueprint catalog in the lightsail service crate — the entry at that catalog position and the URL members of the marketplace entries.
  Traces: lightsail-catalog-and-operations-lifecycle#task#4.

Cause 3 of 3: GetBundles returns a truncated bundle catalog, dropping the large instance tiers and every WINDOWS bundle.
  AWS: 200 with `bundles` holding AWS's full published Bundle list — including the large LINUX_UNIX tiers (2xlarge through 16xlarge, with their cpuCount/ramSizeInGb/diskSizeInGb/power/price/transferPerMonthInGb and supportedPlatforms ['LINUX_UNIX']) and the WINDOWS family, whose entries carry supportedPlatforms ['WINDOWS']. Smithy: GetBundles -> GetBundlesResult.bundles -> BundleList of Bundle (bundleId, instanceType, name, power, price, cpuCount, ramSizeInGb, diskSizeInGb, transferPerMonthInGb, publicIpv4AddressCount, supportedPlatforms -> InstancePlatformList, documented 'You can only launch a WINDOWS bundle on a blueprint that supports the WINDOWS platform'). Which bundles exist is recorded behavior only; the recording shows the list continuing well past the emulator's last entry.
  Emulator: 200 with a list that ends early — every entry from the recorded index 46 onward is absent, so none of the large LINUX_UNIX tiers and none of the WINDOWS-platform bundles are served at all.
  Why: a WINDOWS blueprint can only be launched on a bundle whose supportedPlatforms contains WINDOWS, and the emulator publishes none, so a client that resolves its bundle by querying the catalog can never launch a Windows instance and can never select a large tier; sizing logic that matches a blueprint's minPower against available bundle power also finds no candidate for high-minPower blueprints.
  Fix: the static bundle catalog table behind GetBundles in the lightsail service crate — extend the seed data to AWS's full bundle list, including the WINDOWS supportedPlatforms entries and the large instance tiers.
  Traces: lightsail-catalog-get-bundles#task#1.

## Evidence
Replay of simparity-wire-aws-v1 against the emulator booted from this checkout: 3 net-new divergence clusters (verdict=mismatch, service=lightsail), none carrying stub_path or owned_by.

1. lightsail-catalog-get-blueprints#task#1 GetBlueprints — expected 200, got 200; divergence keys cover $.blueprints[2]..$.blueprints[38] plus the licenseUrl/productUrl members of $.blueprints[17]..$.blueprints[32]. Example: $.blueprints[2] expected the windows_server_2019 entry with licenseUrl 'https://d7umqicpi7263.cloudfront.net/eula/product/ef297a90-3ad0-4674-83b4-7f0ec07c39bb/8dcaef51-8e20-41b3-a622-57864d247f86.txt', got the same blueprintId with a different EULA document path — and the surrounding indices differ in membership and order.

2. lightsail-catalog-and-operations-lifecycle#task#4 GetBlueprints — expected 200, got 200; $.blueprints[16]: expected an app-type blueprint (type 'app', minPower 1000, licenseUrl the Lightsail EULA), got {'blueprintId': 'opensuse_15', 'type': 'os', 'minPower': 0, ...}. $.blueprints[17]..[32] productUrl/licenseUrl differ for the same blueprintIds (recorded Marketplace 'pp/B0...' product pages vs the emulator's 'pp/prodview-...' forms).

3. lightsail-catalog-get-bundles#task#1 GetBundles — expected 200, got 200; $.bundles[46]..$.bundles[99] all 'missing (expected {...}, got None)'. The absent entries include m_2xlarge_1_0 / m_4xlarge_1_0 / m_8xlarge_1_0 / m_12xlarge_1_0 / m_16xlarge_1_0 (supportedPlatforms ['LINUX_UNIX']) and the WINDOWS family starting at m_large_win_1_0 (supportedPlatforms ['WINDOWS']).

Model check (services/service-com-amazonaws-lightsail-lightsail-20161128/smithy-model): GetBlueprintsResult.blueprints -> BlueprintList of Blueprint with productUrl and licenseUrl members; GetBundlesResult.bundles -> BundleList of Bundle with supportedPlatforms -> InstancePlatformList and the documented rule that a WINDOWS blueprint requires a WINDOWS bundle. Neither operation's model enumerates catalog contents, so the expected entry sets rest on the recordings.

No open issue owns these clusters; the nearest open Lightsail issues (20261127T163509Z-lightsail-response-payloads-diverge-from-aws-snapshot-availability.md and 20261127T194606Z-lightsail-eight-behavioral-divergences-gui-session-accepted-on.md) cover snapshot/zone payloads and behavioral checks, not the blueprint/bundle catalog data.

## Steps to Reproduce
1. Clone this checkout, boot the emulator from it and replay the simparity-wire-aws-v1 wire corpus.
2. Replay fixture lightsail-catalog-get-blueprints step task#1 (GetBlueprints with no filters) and diff the full $.blueprints list against the recorded response: entry set, ordering, and each entry's productUrl/licenseUrl must match.
3. Replay fixture lightsail-catalog-and-operations-lifecycle step task#4 (GetBlueprints) and check that the catalog position the recording fills with an app-type blueprint is not occupied by the os blueprint 'opensuse_15', and that the marketplace entries' productUrl/licenseUrl match the recording.
4. Replay fixture lightsail-catalog-get-bundles step task#1 (GetBundles) and count $.bundles: the list must continue past index 45 and must include the 2xlarge..16xlarge LINUX_UNIX tiers and at least one bundle whose supportedPlatforms contains 'WINDOWS'.
5. As a functional cross-check, select a WINDOWS blueprint from GetBlueprints and look for a compatible bundle in GetBundles — on the emulator there is none.

## Resolution

The per-entry URL columns of causes 1 and 2 are closed. `Blueprint$productUrl` is the page AWS
publishes for THAT image and `Blueprint$licenseUrl` the agreement AWS publishes for THAT image in
the form AWS serves it, so where this catalog does not hold the published page it reports NEITHER
optional member — never a well-formed link to another product's listing and another product's
terms. The 16 application-stack rows of `BLUEPRINTS` (`src/state/blueprints.rs`) carried a
`marketplace/pp/prodview-…` path authored in this crate, with a licence link derived from it, while
a recorded answer reports those images on listings named by a Marketplace product CODE; they now
carry `BLUEPRINT_PAGE_NOT_PUBLISHED` and `BlueprintLicense::NotPublished`. Replay: the
`$.blueprints[*].productUrl` and `$.blueprints[*].licenseUrl` keys are now FIXED.

Cause 3's functional claim does not hold against this checkout and is pinned by a new suite
(`tests/all/blueprint_plan_compatibility.rs`): the plan catalog publishes the large Linux/Unix
tiers (2xlarge through 16xlarge) and the WINDOWS column of every general-purpose size, so every
published image — the Windows releases and the Windows SQL application images included — has a
published plan sold on its platform whose power meets its `minPower`. Replay reports
`$.bundles[0..45]` matching the recording field for field.

STILL OPEN, with nothing invented for it (the `$.blueprints[*]` and `$.bundles[*]` keys): AWS's
catalog prose for the rows after `ubuntu_22_04`, the Marketplace product codes and agreement
documents of the 16 application stacks, the four rows a recorded answer serves after the last
stack, and the memory-optimized plan family's sizes above `m_xlarge_1_0` together with its Windows
column (`m_large_win_1_0`), which a recorded answer names by id and platform only. A marketing
paragraph, a Marketplace product code, an agreement document id and a plan's monthly price are
values no AWS rule produces; they are named nowhere in this report, in the replay detail (which
withholds recorded values) or in this repository, and the emulator has no egress to read AWS's
catalogs. Writing them from guesswork would publish exactly the locally authored catalog data this
issue family is about, so they wait for a recording that reports their contents; the evidence for
the memory-optimized rows is recorded in that family's doc comment.
