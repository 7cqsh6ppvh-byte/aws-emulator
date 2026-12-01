Issue-Source: trace-sweep-divergence
Issue-Trace: sso-admin-catalog-list-application-providers
Issue-Step: task#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: sso-admin-catalog-list-application-providers sso-admin-application-provider-describe-round-trip sso-admin-application-provider-not-found-describe-rejected
Issue-Shape-Id: com.amazonaws.ssoadmin#SWBExternalService
Issue-Key: sso-admin|ListApplicationProviders|2xx->2xx|$.ApplicationProviders[*]
Issue-Key: sso-admin|ListApplicationProviders|2xx->2xx|$.ApplicationProviders[*].DisplayData.IconUrl
Issue-Key: sso-admin|DescribeApplicationProvider|2xx->2xx|$.ApplicationProvider.DisplayData.IconUrl
Issue-Key: sso-admin|DescribeApplicationProvider|2xx->2xx|$.DisplayData.IconUrl
Issue-Commit: 203a3078e6f68d689177c1e9c896349e437383aa

# sso-admin application-provider catalog is synthesized instead of served as AWS publishes it (3 causes)

> _Note: this issue was identified against the code base at commit `203a3078e6f68d689177c1e9c896349e437383aa`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListApplicationProviders

## Description
The emulator answers the IAM Identity Center application-provider read paths (ListApplicationProviders, DescribeApplicationProvider) from a catalog it builds itself: the member set is a short AWS-managed-only list, ResourceServerConfig is dropped, and every entry's DisplayData.IconUrl is computed from the provider identity instead of carrying the provider's published value. All three divergences are HTTP 200 vs 200 body-fidelity faults in that one catalog. 3 causes.

Cause 1 of 3 — ListApplicationProviders serves the wrong provider catalog (membership, order, and ResourceServerConfig).
AWS: ListApplicationProviders enumerates the whole published application-provider catalog, which contains both the AWS-managed providers (arn:aws:sso::aws:applicationProvider/<service>) and the third-party SAML catalog providers (arn:aws:sso::aws:applicationProvider/catalog/<Vendor>), and each element carries ResourceServerConfig when the provider exposes a resource server. Smithy: ListApplicationProviders output ApplicationProviders -> ApplicationProviderList of ApplicationProvider{ApplicationProviderArn (required, pattern ^arn:aws(-[a-z]{1,5}){0,3}:sso::aws:applicationProvider/[a-zA-Z0-9-/]+$), FederationProtocol, DisplayData, ResourceServerConfig}; ResourceServerConfig{Scopes: ResourceServerScopes map}; the operation is @paginated(items: ApplicationProviders, pageSize: MaxResults @range 1..100). The catalog contents themselves are recorded behavior only: the recording enumerates ~394 providers, mixing SAML catalog entries such as arn:aws:sso::aws:applicationProvider/catalog/Dmarcian and .../catalog/Buildkite (FederationProtocol SAML, DisplayData.DisplayName/Description naming the vendor) with OAUTH providers such as arn:aws:sso::aws:applicationProvider/athena, whose element also carries ResourceServerConfig.Scopes with an entry keyed 'athena:workgroup:read_write' (DetailedTitle/LongDescription describing the Athena WorkGroup scope).
Emulator: from index 6 onward the served list does not line up with the published catalog, and it is far shorter. At the position where the recording has .../catalog/Dmarcian (SAML) the emulator has .../athena (OAUTH); where the recording has .../catalog/Buildkite it has .../emr; where the recording has .../athena WITH ResourceServerConfig it has .../emr-serverless with no resource-server data at all. Every index from the first divergence up to the end of the published catalog is reported missing, so no arn:aws:sso::aws:applicationProvider/catalog/* provider is served at any position and no element in the emulator's list carries ResourceServerConfig.
Why: a client that enumerates the catalog to choose a provider for CreateApplication cannot find any third-party SAML provider, and a client that reads a provider's OAuth scopes off the list element (to build an application's grant/scope configuration) sees none. Paginating the catalog also yields a different page count and different page contents, so a cursor-walk comparison against AWS disagrees from the first page on.
Fix: the sso-admin application-provider catalog seed/state that backs ListApplicationProviders (the data table the handler enumerates) must carry the full published provider set in its published order, including the catalog/<Vendor> SAML providers, and the ApplicationProvider serializer must emit ResourceServerConfig.Scopes for the providers that have one rather than omitting the member.
Traces: sso-admin-catalog-list-application-providers#task#1 (ListApplicationProviders).

Cause 2 of 3 — DisplayData.IconUrl is synthesized for every provider, so it is emitted where the published provider has none.
AWS: DisplayData.IconUrl is optional. Smithy: DisplayData{DisplayName @length 1..100, IconUrl @length 1..768 @pattern ^(http|https)://.*$ 'A URL that points to an icon that represents the application provider', Description @length 1..128} — IconUrl is NOT required, so a provider without a published icon has the member absent from DisplayData. Recorded behavior only for the per-provider value: in this fixture's ListApplicationProviders response every one of the 100 returned providers has DisplayData with NO IconUrl member.
Emulator: it attaches an IconUrl to all 100 entries unconditionally, each of the form https://static.global.sso.amazonaws.com/app-<16 hex digits>/icons/default.png with the hex segment derived from the provider (e.g. app-d77638588eff9057, app-a68df20bc138e8f7, app-41bf901895abada0 for the first three entries). The host and the '/icons/default.png' suffix are fixed text in the emulator's template; the app-<hex> segment is the part it derives, and here the whole member should not be present at all.
Why: the member's presence is itself data — a portal client reading DisplayData.IconUrl renders a link for every provider and fetches an icon path that is not the provider's, instead of falling back to its no-icon rendering as it does against AWS. Code that treats IconUrl's presence as 'this provider publishes an icon' is wrong for every provider in the catalog.
Fix: ListApplicationProviders' DisplayData serializer (and the catalog seed behind it) must emit IconUrl only for providers whose catalog record carries one, and never compute it from the provider's ARN or name.
Traces: sso-admin-application-provider-describe-round-trip#task#1 (ListApplicationProviders).

Cause 3 of 3 — DescribeApplicationProvider reports a computed IconUrl instead of the provider's published one.
AWS: DescribeApplicationProvider returns the named provider's own published DisplayData. Smithy: DescribeApplicationProvider(ApplicationProviderArn required) -> {ApplicationProviderArn required, FederationProtocol, DisplayData, ResourceServerConfig}; DisplayData.IconUrl @pattern ^(http|https)://.*$. Recorded behavior only for the value: the published IconUrl for the described provider is a fixed catalog constant — stable across accounts, regions and runs, because these are AWS's global managed/catalog providers and not per-account resources — of the form https://static.global.sso.amazonaws.com/app-<id>/icons/default.png, and the recording shows the described provider's id segment is app-efbe0dd582ec4f87.
Emulator: it answers 200 with https://static.global.sso.amazonaws.com/app-6b435adcf9b736e8/icons/default.png — same fixed host and '/icons/default.png' suffix, different app-<hex> segment, because the segment is recomputed from the provider identity rather than read from the catalog record. The same divergence appears on both the top-level DisplayData.IconUrl and the nested ApplicationProvider.DisplayData.IconUrl of the reply. The same synthesis is visible in the list path, where the emulator reports app-dbde5a550951dd50 for arn:aws:sso::aws:applicationProvider/athena while the published catalog record for athena carries app-ef2b73498322a6ec — i.e. no provider's icon id agrees with AWS.
Why: the icon URL a client resolves, caches or pins for an Identity Center provider never matches the one AWS publishes for that provider, so a portal or test that asserts on the provider's icon identity fails, and a round-trip that lists a provider and then describes it cannot be reconciled with AWS data. Note the diverging segment is NOT a per-run value: it is constant for a given provider in AWS and constant-but-wrong in the emulator.
Fix: DescribeApplicationProvider's handler/serializer must return the IconUrl stored on the catalog record for the requested ARN; remove the derived-icon-id computation shared with the list path.
Traces: sso-admin-application-provider-not-found-describe-rejected#task#2 (DescribeApplicationProvider).

## Evidence
Replay of trace set simparity-wire-aws-v1 (14 fixtures, 83 steps, 80 passed, 3 mismatched, score 96.4%, emulator_up=true, bootstrap_signal=false). All three mismatches are sso-admin, verdict 'mismatch', expected_status 200 / actual_status 200, with no stub_path and no owning issue.

Cause 1 — fixture sso-admin-catalog-list-application-providers, step task#1, ListApplicationProviders:
  $.ApplicationProviders[6]: missing (expected {'ApplicationProviderArn': 'arn:aws:sso::aws:applicationProvider/catalog/Dmarcian', 'DisplayData': {'Description': 'Dmarcian Application', 'DisplayName': 'Dmarcian', 'IconUrl': '.../app-e033e0abe6cf11d2/icons/default.png'}, 'FederationProtocol': 'SAML'}, got {'ApplicationProviderArn': 'arn:aws:sso::aws:applicationProvider/athena', 'FederationProtocol': 'OAUTH', ...})
  $.ApplicationProviders[7]: expected .../catalog/Buildkite (SAML), got .../emr (OAUTH)
  $.ApplicationProviders[8]: expected .../athena with 'ResourceServerConfig': {'Scopes': {'athena:workgroup:read_write': {'DetailedTitle': 'Details on make workgroup related request to Amazon Athena', 'LongDescription': 'Read/Write action to the Amazon Athena WorkGroup'}}}, got .../emr-serverless with no ResourceServerConfig
  the divergence key enumerates missing elements through $.ApplicationProviders[393], i.e. the emulator's list is shorter than and misaligned with the published catalog.

Cause 2 — fixture sso-admin-application-provider-describe-round-trip, step task#1, ListApplicationProviders:
  $.ApplicationProviders[0].DisplayData.IconUrl: expected None, got 'https://static.global.sso.amazonaws.com/app-d77638588eff9057/icons/default.png'
  $.ApplicationProviders[1].DisplayData.IconUrl: expected None, got '.../app-a68df20bc138e8f7/icons/default.png'
  $.ApplicationProviders[2].DisplayData.IconUrl: expected None, got '.../app-41bf901895abada0/icons/default.png'
  ... identically for all 100 returned entries ($.ApplicationProviders[0..99].DisplayData.IconUrl).

Cause 3 — fixture sso-admin-application-provider-not-found-describe-rejected, step task#2, DescribeApplicationProvider:
  $.DisplayData.IconUrl: expected 'https://static.global.sso.amazonaws.com/app-efbe0dd582ec4f87/icons/default.png', got 'https://static.global.sso.amazonaws.com/app-6b435adcf9b736e8/icons/default.png'
  $.ApplicationProvider.DisplayData.IconUrl: same expected/actual pair.

Smithy consulted (services/service-com-amazonaws-ssoadmin-swbexternalservice/smithy-model/com-amazonaws-ssoadmin-swbexternalservice.json): ListApplicationProviders (paginated, items ApplicationProviders, MaxResults @range 1..100), DescribeApplicationProvider (ApplicationProviderArn required, @pattern ^arn:aws(-[a-z]{1,5}){0,3}:sso::aws:applicationProvider/[a-zA-Z0-9-/]+$), ApplicationProvider{ApplicationProviderArn required, FederationProtocol, DisplayData, ResourceServerConfig}, DisplayData{DisplayName @length 1..100, IconUrl optional @length 1..768 @pattern ^(http|https)://.*$, Description @length 1..128}, ResourceServerConfig{Scopes}. No open sso-admin or ApplicationProvider issue exists.

## Steps to Reproduce
1. git clone the repo and boot the emulator built from it.
2. Replay trace set simparity-wire-aws-v1 (replay_wire_corpus); 3 of 83 steps mismatch, all sso-admin.
3. Cause 1: replay fixture sso-admin-catalog-list-application-providers step task#1 — call ListApplicationProviders and compare ApplicationProviders element-by-element with the recording: from index 6 on the ARNs disagree, no arn:aws:sso::aws:applicationProvider/catalog/<Vendor> element is served anywhere in the list, the list ends well before the recorded element count, and no element carries ResourceServerConfig (the recorded athena element does).
4. Cause 2: replay fixture sso-admin-application-provider-describe-round-trip step task#1 — call ListApplicationProviders and read DisplayData.IconUrl on each of the 100 returned providers: the recording has the member absent on all of them, the emulator emits https://static.global.sso.amazonaws.com/app-<16 hex>/icons/default.png on all of them.
5. Cause 3: replay fixture sso-admin-application-provider-not-found-describe-rejected step task#2 — call DescribeApplicationProvider with that step's ApplicationProviderArn and compare DisplayData.IconUrl (and ApplicationProvider.DisplayData.IconUrl) with the recording: the app-<id> path segment differs (recorded app-efbe0dd582ec4f87 vs served app-6b435adcf9b736e8), and the same mismatch reproduces for any catalog provider, e.g. .../athena (recorded app-ef2b73498322a6ec vs served app-dbde5a550951dd50).
