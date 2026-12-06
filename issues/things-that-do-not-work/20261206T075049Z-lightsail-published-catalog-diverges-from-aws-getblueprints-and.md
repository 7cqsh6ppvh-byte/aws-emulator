Issue-Source: trace-sweep-divergence
Issue-Trace: lightsail-catalog-get-blueprints
Issue-Step: task#1
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: lightsail-catalog-get-blueprints lightsail-catalog-and-operations-lifecycle lightsail-catalog-get-bundles
Issue-Shape-Id: com.amazonaws.lightsail#Lightsail_20161128
Issue-Key: lightsail|GetBlueprints|2xx->2xx|$.blueprints[*]
Issue-Key: lightsail|GetBundles|2xx->2xx|$.bundles[*]
Issue-Commit: c55b196fc43ccde0f702a0072063ea340b23ba5a

# Lightsail published catalog diverges from AWS: GetBlueprints and GetBundles return a different, incomplete catalog

> _Note: this issue was identified against the code base at commit `c55b196fc43ccde0f702a0072063ea340b23ba5a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetBlueprints

## Description
The two Lightsail catalog getters answer 200 but publish a catalog that is not AWS's: the blueprint list diverges in membership, ordering and per-entry members, and the bundle list stops roughly half way through the published set, dropping the larger Linux sizes and every WINDOWS bundle. This bundle has 3 causes and all 3 must be closed.

Cause 1 of 3: GetBlueprints (no appCategory, first page) returns a blueprint list whose membership and member values are not the published catalog.
  AWS: 200 with `blueprints` -> BlueprintList of Blueprint, each entry carrying {blueprintId, name, group, type ('os'|'app'), description, isActive, minPower, version, versionCode, productUrl, licenseUrl, platform}. Smithy: GetBlueprints -> GetBlueprintsResult.blueprints -> BlueprintList of Blueprint (members as above; Blueprint.type documented as "the type of the blueprint (os or app)", Blueprint.licenseUrl as "the end-user license agreement URL for the image or blueprint"). Which entries the catalog holds, and each entry's member values, are service-published data, so the recording is the authority: the recorded page carries ~39 entries, including the Windows Server OS blueprints with their published licenseUrl paths.
  Emulator: 200, but 36 of the recorded positions diverge ($.blueprints[2]..$.blueprints[38]): entries the recording holds are reported missing while the emulator's own entries are reported extra, and even where the blueprintId matches the member values differ — for windows_server_2019 every member matches except `licenseUrl`, which points at a different EULA path than the one AWS publishes for that blueprint.
  Why: a client that enumerates blueprints to pick an image — or that renders the EULA link a customer must accept before launching a Windows blueprint — gets a catalog that does not exist on AWS: ids it then passes to CreateInstances are absent, and the license URL it shows is not the one AWS serves for that image.
  Fix: the blueprint catalog data behind `crate::state::blueprint_catalog` in the lightsail service crate's state module (read by GetBlueprints' handler, which only pages over it) — make its membership, ordering and per-entry members the published catalog.
  Traces: lightsail-catalog-get-blueprints#task#1.

Cause 2 of 3: the same blueprint catalog omits the published `app` blueprints, so the list is shifted and an app position reports an OS image.
  AWS: 200 with the blueprint catalog holding `app` blueprints alongside the `os` ones — an app entry carries type 'app', its own `group`, a `minPower` above 0 and the Lightsail EULA `licenseUrl`. Smithy: Blueprint.type -> BlueprintType ('os' or 'app'); Blueprint.minPower "the minimum bundle power required to run this blueprint". Which app blueprints are published is recorded behavior: the recorded page has an app blueprint (group/type 'app', minPower 1000, the lightsail-eula.txt licenseUrl) at the position in question.
  Emulator: 200 with an `os` blueprint at that position instead ($.blueprints[16]: an openSUSE OS entry, type 'os', minPower 0) — the app blueprints are not in the catalog at all, so every later position is shifted.
  Why: a client looking up an application blueprint (the WordPress/LAMP-style stack ids the API's own docs use as the example form `app_wordpress_x_x`) finds none, so it cannot create an application instance at all; a client that indexes the list positionally reads the wrong image.
  Fix: the same blueprint catalog data in the lightsail service crate's state module — publish the `app` blueprints, not only the `os` ones.
  Traces: lightsail-catalog-and-operations-lifecycle#task#4.

Cause 3 of 3: GetBundles returns a truncated bundle catalog — the large Linux sizes and all WINDOWS bundles are absent, with no page token to fetch them.
  AWS: 200 with `bundles` -> BundleList of Bundle, each carrying {bundleId, name, instanceType, cpuCount, ramSizeInGb, diskSizeInGb, transferPerMonthInGb, power, price, publicIpv4AddressCount, isActive, supportedPlatforms}. Smithy: GetBundles -> GetBundlesResult.bundles -> BundleList of Bundle; Bundle.supportedPlatforms -> InstancePlatformList, documented "you can only launch a WINDOWS bundle on a blueprint that supports the WINDOWS platform". The published set is recorded behavior: the recorded page continues past the emulator's last entry with the larger Linux instance sizes (2xlarge through 16xlarge) and the WINDOWS-platform bundles.
  Emulator: 200 with a list that ends early — every recorded position from $.bundles[46] on is missing (actual None), i.e. no bundle with supportedPlatforms ['WINDOWS'] and none of the large Linux sizes is served, and the response offers no nextPageToken for them either, so they are unreachable rather than merely on a later page.
  Why: a client sizing an instance or launching a Windows blueprint cannot find any bundle that supports WINDOWS, and any id from the missing range is rejected as unknown; pricing/sizing logic built on the catalog sees a different product line-up than AWS publishes.
  Fix: the bundle catalog data behind `crate::state::bundles` in the lightsail service crate's state module (GetBundles' handler only filters by includeInactive/appCategory and pages over it) — publish the full active set, WINDOWS bundles and large Linux sizes included.
  Traces: lightsail-catalog-get-bundles#task#1.

## Evidence
Replay of simparity-wire-aws-v1 against the emulator booted from this checkout — 3 divergence clusters, verdict=mismatch, service=lightsail, expected status 200 / actual status 200 in all three (the bodies diverge, not the status):

1. lightsail-catalog-get-blueprints#task#1 GetBlueprints — divergence key `service=lightsail|GetBlueprints|status=200->200|keys=$.blueprints[2],$.blueprints[3],$.blueprints[4],$.blueprints[5],$.blueprints[7] .. $.blueprints[38]` (36 positions). Detail: `$.blueprints[2]: missing` where expected and actual both describe blueprintId 'windows_server_2019' but with different `licenseUrl` values (expected an .../ef297a90-.../8dcaef51-....txt path, actual a .../b0e459f5-.../0e7c7387-....txt path), then `$.blueprints[3]: missing ...` and so on through index 38.

2. lightsail-catalog-and-operations-lifecycle#task#4 GetBlueprints — `$.blueprints[16]: value_mismatch`: expected an app blueprint {type 'app', group '<app>_ls', minPower 1000, licenseUrl .../lightsail-eula.txt, platform 'LINUX_UNIX'}, got {blueprintId 'opensuse_15', type 'os', group 'opensuse_15', minPower 0}.

3. lightsail-catalog-get-bundles#task#1 GetBundles — divergence key `service=lightsail|GetBundles|status=200->200|keys=$.bundles[46] .. $.bundles[99]`. Detail: `$.bundles[46]: missing (expected {bundleId 'm_2xlarge_1_0', cpuCount 8, ramSizeInGb 64.0, power 5000, supportedPlatforms ['LINUX_UNIX'], ...}, got None)`, likewise 4xlarge/8xlarge/12xlarge/16xlarge, and `$.bundles[51]: missing (expected {bundleId 'm_large_win_1_0', ..., supportedPlatforms ['WINDOWS']}, got None)` — i.e. the emulator's list simply ends at index 45. No nextPageToken divergence was reported, so the entries are absent from the catalog rather than deferred to a later page.

Model check (services/service-com-amazonaws-lightsail-lightsail-20161128/smithy-model/...json): GetBlueprintsResult.blueprints -> BlueprintList of Blueprint {blueprintId, name, group, type, description, isActive, minPower, version, versionCode, productUrl, licenseUrl, platform, appCategory}; GetBundlesResult.bundles -> BundleList of Bundle {bundleId, name, instanceType, cpuCount, ramSizeInGb, diskSizeInGb, transferPerMonthInGb, power, price, publicIpv4AddressCount, isActive, supportedPlatforms, supportedAppCategories}. The model does not enumerate catalog entries, so membership and member values rest on the recordings. Handlers read the catalogs from state: services/service-com-amazonaws-lightsail-lightsail-20161128/src/ops/get_bundles.rs lines 197-210 (`crate::state::bundles` then `crate::state::bundle_page`) and src/ops/get_blueprints.rs lines 12-22 (`crate::state::blueprint_catalog`, paged).

Note: open issue 20261127T163509Z-lightsail-response-payloads-diverge-from-aws-snapshot-availability.md covers the snapshot/static-IP payload divergences only and does not cover either catalog getter.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the simparity-wire-aws-v1 wire corpus.
2. Replay fixture lightsail-catalog-get-blueprints step task#1 (GetBlueprints with no appCategory and no pageToken) and diff `$.blueprints` against the recording: membership, ordering and per-entry members (e.g. windows_server_2019's licenseUrl) must match the published catalog.
3. Replay fixture lightsail-catalog-and-operations-lifecycle step task#4 (GetBlueprints) and check that `$.blueprints` contains the published `app`-type blueprints (type 'app', minPower > 0, Lightsail EULA licenseUrl), not only `os` entries.
4. Replay fixture lightsail-catalog-get-bundles step task#1 (GetBundles) and count `$.bundles`: the recording continues past the emulator's last entry with the 2xlarge..16xlarge Linux bundles and the bundles whose supportedPlatforms is ['WINDOWS']. Confirm those are served (and that nothing is hidden behind an unreported nextPageToken).
