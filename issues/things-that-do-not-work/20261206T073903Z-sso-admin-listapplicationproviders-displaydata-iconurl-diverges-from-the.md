Issue-Source: trace-sweep-divergence
Issue-Trace: sso-admin-application-provider-describe-round-trip
Issue-Step: task#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: sso-admin-application-provider-describe-round-trip sso-admin-catalog-list-application-providers
Issue-Shape-Id: com.amazonaws.ssoadmin#SWBExternalService
Issue-Key: sso-admin|ListApplicationProviders|2xx->2xx|$.ApplicationProviders[*].DisplayData.IconUrl
Issue-Key: sso-admin|ListApplicationProviders|2xx->2xx|$.ApplicationProviders[*]
Issue-Commit: 62d7461fd2beffab3da5d8c09892672005f30cb9

# sso-admin ListApplicationProviders DisplayData.IconUrl diverges from the recorded catalog

> _Note: this issue was identified against the code base at commit `62d7461fd2beffab3da5d8c09892672005f30cb9`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListApplicationProviders

## Description
ListApplicationProviders answers 200 with the right envelope, the right entry order and the right ApplicationProviderArn / FederationProtocol / DisplayData.DisplayName / DisplayData.Description for every entry, but the optional DisplayData.IconUrl member it publishes per entry does not match the recorded application-provider catalog. The emulator carries the icon asset id on exactly five hard-coded catalog rows and derives the published address on an AWS-owned static asset host, so the member is announced on a host the emulator does not serve for those five entries and is absent for every other entry of the catalog. This is ONE fault (the per-entry IconUrl data and the host its address is composed on) with TWO recorded causes, and BOTH must be closed before this issue is done.

Cause 1 of 2: IconUrl announced on a host the emulator does not serve, for entries the recording publishes none for (fixture sso-admin-application-provider-describe-round-trip, step task#1).
AWS: Smithy: ListApplicationProviders -> ListApplicationProvidersResponse.ApplicationProviders (ApplicationProviderList of ApplicationProvider); ApplicationProvider.DisplayData -> DisplayData; DisplayData.IconUrl target IconUrl, OPTIONAL, @length min 1 max 768, @pattern ^(http|https):\/\/.*$, doc "A URL that points to an icon that represents the application provider." The model carries no list of providers and no icon addresses at all, so WHICH entries publish an icon is recorded behavior only. In this recording the 200 response reports DisplayData with DisplayName and Description and NO IconUrl member on any entry; because the member is optional, its absence is itself data (the entry publishes no portal icon).
Emulator: 200, and IconUrl IS present on five entries of the page -- $.ApplicationProviders[0], [3], [6], [8] and [15] -- each as an absolute URL of the form https://static.global.sso.amazonaws.com/app-<assetId>/icons/default.png (the recorded run shows app-d77638588eff9057, app-f6f06139684c6ff5, app-e033e0abe6cf11d2, app-ef2b73498322a6ec, app-efbe0dd582ec4f87; those ids are per-run catalog data, the TEMPLATE is the requirement: fixed scheme+host, fixed "app-" prefix, the entry's own asset id, fixed "/icons/default.png"). The replay verdict for each of the five paths is host_not_own: the address names a host that is neither the emulator's own listener nor a host it serves, and the crate states outright that it holds no artwork and serves no asset route (services/service-com-amazonaws-ssoadmin-swbexternalservice/src/service/provider_icon.rs).
Why: a client that renders the portal tile fetches IconUrl next. Pointed at an AWS-owned asset host, that fetch leaves the emulator entirely -- in an isolated or offline environment it fails or hangs, and where egress exists the client silently depends on a third-party host the emulator does not control, so a run that is supposed to be hermetic is not. A client that reads the member's PRESENCE as "this provider publishes an icon" also classifies five providers wrongly.
Fix: the application-provider catalog state and its projection -- BuiltInApplicationProvider::icon_url / published_icon_asset_id and provider_icon_url -- must not announce an address on a host the emulator is not reached on; the emulator should either omit the member where the recorded catalog omits it or publish it on the endpoint it actually serves (Hypothesis: serving the icon from this service's own asset route, which src/service/provider_icon.rs currently declines to do, satisfies this cause and Cause 2 together).
Traces: sso-admin-application-provider-describe-round-trip#task#1.

Cause 2 of 2: IconUrl omitted for nearly every entry the recorded catalog publishes one for (fixture sso-admin-catalog-list-application-providers, step task#1).
AWS: recorded behavior only -- the Smithy model carries no provider catalog, only the per-entry ApplicationProvider structure and the optional DisplayData.IconUrl described above. The recorded 200 response publishes an IconUrl for EVERY catalog entry, each under that entry's own asset id: catalog/DuoNetworkGateway, catalog/DruvaInSync, catalog/AdobeConnect and catalog/CMNTY all carry one, as does every further entry of the page. The per-entry asset id is data belonging to the entry; the rest of the address (scheme, host, "app-" prefix, "/icons/default.png") is fixed text.
Emulator: 200, same entry order and same ARN / FederationProtocol / DisplayName / Description, but DisplayData is emitted with DisplayName and Description ONLY -- IconUrl is missing -- for every entry whose asset id the hard-coded catalog does not record. The replay reports the whole page diverging except the five rows that do carry an id, i.e. ~389 of the ~394 entries, plus $.ApplicationProviders[15] (the `custom` provider) whose emitted asset id does not equal the recorded one. Example: expected {"ApplicationProviderArn": "arn:aws:sso::aws:applicationProvider/catalog/DuoNetworkGateway", "FederationProtocol": "SAML", "DisplayData": {"DisplayName": ..., "Description": ..., "IconUrl": <published address>}}, got the same entry with DisplayData lacking IconUrl.
Why: a client that renders the IAM Identity Center application catalog gets no icon for essentially the whole catalog, and a client that reads the member's absence as "this provider publishes no icon" concludes it for ~389 providers that do. DescribeApplicationProvider reports the same entry through the same projection (to_shape), so the single-entry read is wrong in the same way.
Fix: the catalog state/projection again -- the per-entry published icon asset id in state/application_provider_catalog.rs is recorded per entry rather than for five rows, so IconUrl must be reported for every entry the published catalog publishes one for, including the `custom` provider's recorded id, instead of defaulting to None.
Traces: sso-admin-catalog-list-application-providers#task#1.

No existing open issue covers either cause (list_existing_issues found no sso-admin issues).

## Evidence
Replay of trace set simparity-wire-aws-v1: 83 steps, 81 passed, 2 mismatched, score 97.6%; both mismatches are sso-admin ListApplicationProviders.

Cause 1 -- fixture sso-admin-application-provider-describe-round-trip, step task#1, verdict mismatch, expected_status 200, actual_status 200:
  $.ApplicationProviders[0].DisplayData.IconUrl: host_not_own (expected None, got 'https://static.global.sso.amazonaws.com/app-d77638588eff9057/icons/default.png')
  $.ApplicationProviders[3].DisplayData.IconUrl: host_not_own (expected None, got 'https://static.global.sso.amazonaws.com/app-f6f06139684c6ff5/icons/default.png')
  $.ApplicationProviders[6].DisplayData.IconUrl: host_not_own (expected None, got 'https://static.global.sso.amazonaws.com/app-e033e0abe6cf11d2/icons/default.png')
  $.ApplicationProviders[8].DisplayData.IconUrl: host_not_own (expected None, got 'https://static.global.sso.amazonaws.com/app-ef2b73498322a6ec/icons/default.png')
  $.ApplicationProviders[15].DisplayData.IconUrl: host_not_own (expected None, got 'https://static.global.sso.amazonaws.com/app-efbe0dd582ec4f87/icons/default.png')
Those five indexes are exactly the five rows of BUILT_IN_APPLICATION_PROVIDERS wrapped in published_icon(...) (catalog/Statuspage, glue, catalog/Dmarcian, athena, custom) in services/service-com-amazonaws-ssoadmin-swbexternalservice/src/state/application_provider_catalog.rs:402-471, composed by provider_icon_url in src/state/provider_icons.rs:52-57 on the fixed host PROVIDER_ICON_ASSET_HOST = "static.global.sso.amazonaws.com" (src/state/provider_icons.rs:29). src/service/provider_icon.rs states the emulator serves no route for that address.

Cause 2 -- fixture sso-admin-catalog-list-application-providers, step task#1, verdict mismatch, expected_status 200, actual_status 200 (excerpt):
  $.ApplicationProviders[1]: missing (expected {'ApplicationProviderArn': 'arn:aws:sso::aws:applicationProvider/catalog/DuoNetworkGateway', 'DisplayData': {'Description': 'Duo Network Gateway Application', 'DisplayName': 'Duo Network Gateway', 'IconUrl': 'https://static.global.sso.amazonaws.com/app-d26e3c96d66ddb5c/icons/default.png'}, 'FederationProtocol': 'SAML'}, got {'ApplicationProviderArn': 'arn:aws:sso::aws:applicationProvider/catalog/DuoNetworkGateway', 'FederationProtocol': 'SAML', 'DisplayData': {'DisplayName': 'Duo Network Gateway', 'Description': 'Duo Network Gateway Application'}})
  $.ApplicationProviders[2]: same, expected IconUrl '...app-8a46821382494630/icons/default.png' for catalog/DruvaInSync, got no IconUrl
  $.ApplicationProviders[4]: same, expected IconUrl '...app-8169e7e8bc808e26/icons/default.png' for catalog/AdobeConnect, got no IconUrl
  $.ApplicationProviders[5]: same, expected IconUrl '...app-f30329fdb4bfce81/icons/default.png' for catalog/CMNTY, got no IconUrl
The cluster's divergence key lists every index of the page except [0], [3], [6] and [8] -- i.e. ~389 of ~394 entries plus [15] -- so only the four rows whose asset id is hard-coded and matches agree.

Smithy evidence (services/service-com-amazonaws-ssoadmin-swbexternalservice/smithy-model/com-amazonaws-ssoadmin-swbexternalservice.json): DisplayData.IconUrl -> target IconUrl, optional, @length 1..768, @pattern ^(http|https):\/\/.*$, doc "A URL that points to an icon that represents the application provider."; ApplicationProvider.DisplayData optional; ListApplicationProviders paginated on NextToken/MaxResults with items ApplicationProviders. The model defines no catalog membership and no icon address, so the published addresses are recorded behavior.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay trace set simparity-wire-aws-v1 (replay_wire_corpus); 2 of 83 steps mismatch, both on sso-admin ListApplicationProviders.
2. Cause 1: replay fixture sso-admin-application-provider-describe-round-trip, step task#1 -- POST to the sso-admin endpoint with target ListApplicationProviders (no MaxResults/NextToken) and compare the 200 body against the recording. $.ApplicationProviders[0|3|6|8|15].DisplayData.IconUrl is emitted as https://static.global.sso.amazonaws.com/app-<assetId>/icons/default.png where the recording carries no IconUrl member; the address names a host the emulator does not serve (verdict host_not_own).
3. Cause 2: replay fixture sso-admin-catalog-list-application-providers, step task#1 -- the same ListApplicationProviders read. Every entry whose asset id is not one of the five hard-coded rows comes back with DisplayData = {DisplayName, Description} and no IconUrl, where the recording publishes an IconUrl for every entry (e.g. catalog/DuoNetworkGateway, catalog/DruvaInSync, catalog/AdobeConnect, catalog/CMNTY); $.ApplicationProviders[15] (the `custom` provider) comes back with an asset id other than the recorded one.
4. Both causes are visible in code at services/service-com-amazonaws-ssoadmin-swbexternalservice/src/state/application_provider_catalog.rs (published_icon used on five rows; aws_managed_provider / customer_managed_provider / catalog_application all set published_icon_asset_id: None) and src/state/provider_icons.rs (address composed on the fixed foreign asset host). DescribeApplicationProvider shares the same to_shape projection, so re-check it after the fix.
