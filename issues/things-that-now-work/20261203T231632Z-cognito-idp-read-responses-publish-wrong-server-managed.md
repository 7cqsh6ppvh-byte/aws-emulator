Issue-Source: trace-sweep-divergence
Issue-Trace: cognito-idp-provisioned-limit-and-signing-certificate
Issue-Step: task#2
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: cognito-idp-provisioned-limit-and-signing-certificate cognito-idp-provisioned-limit-round-trip cognito-idp-ui-customization-crud cognito-idp-ui-customization-global-and-client cognito-idp-ui-customization-lifecycle cognito-idp-ui-customization-round-trip
Issue-Shape-Id: com.amazonaws.cognitoidentityprovider#AWSCognitoIdentityProviderService
Issue-Key: cognito-idp|GetProvisionedLimit|2xx->2xx|$.Limit.ProvisionedLimitValue
Issue-Key: cognito-idp|SetUICustomization|2xx->2xx|$.UICustomization.CSSUrl
Issue-Key: cognito-idp|GetUICustomization|2xx->2xx|$.UICustomization.CSSUrl
Issue-Commit: 64396768bd81c572d410bc2ba2f670b8d7d9fe9b

# cognito-idp read responses publish wrong server-managed values: GetProvisionedLimit omits ProvisionedLimitValue and UICustomization CSSUrl is listener-rooted (REOPENS)

> _Note: this issue was identified against the code base at commit `64396768bd81c572d410bc2ba2f670b8d7d9fe9b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetProvisionedLimit

## Description
3 net-new causes in the cognito-idp service crate. All three are read/write responses that return HTTP 200 but publish a server-managed value the service itself owns: in one case the value is dropped from the envelope entirely, in the other two it is built from the running process's socket instead of from the pool's hosted-UI asset state. Causes 2 and 3 are a REOPENS: the identical clusters were filed and marked fixed as 20261123T064929Z-cognito-idp-uicustomization-cssurl-is-rooted-at-the.md, and they diverge again at this checkout; a resolved issue does not cover them and nothing open carries their replay keys.

Cause 1 of 3 - GetProvisionedLimit drops the required Limit.ProvisionedLimitValue (fixture cognito-idp-provisioned-limit-and-signing-certificate, step task#2).
AWS: Smithy (services/service-com-amazonaws-cognitoidentityprovider-awscognitoidentityproviderservice) GetProvisionedLimit takes LimitDefinition (LimitDefinitionType, required) and returns Limit (LimitType, required). LimitType has three REQUIRED members: LimitDefinition, ProvisionedLimitValue (IntegerType, required, default 0, documented "The provisioned limit value, in requests per second (RPS). This is the rate that Amazon Cognito currently enforces for your account.") and FreeLimitValue (IntegerType, required, default 0). AWS therefore always serializes ProvisionedLimitValue on a 200, and the integer it carries is whatever rate the account currently enforces for that LimitDefinition - in the recordings 120 RPS, the rate those fixtures had provisioned for the queried API_CATEGORY. The requirement is the member's presence and that it reports the account's enforced rate; the integer 120 is that run's state, not part of the contract.
Emulator: answers HTTP 200 with Limit present and LimitDefinition/FreeLimitValue matching, but ProvisionedLimitValue is absent from the JSON body. Replay reports "$.Limit.ProvisionedLimitValue: missing (expected 120, got None)" for both affected steps.
Why: a required integer member is omitted, so an SDK that applies the modelled default hands the caller ProvisionedLimitValue = 0 - the account looks un-provisioned/throttled to zero where AWS reports the rate actually enforced. Any reconciliation loop, console view or IaC provider that compares the enforced rate with a desired rate reads 0, concludes the limit was never applied and re-applies it, and a strict deserializer that enforces @required fails the call outright. It also makes the account's provisioned state unreadable, which is the same state UpdateProvisionedLimit's no-op gate must consult (see fixed issue 20261129T221101Z-cognito-idp-updateprovisionedlimit-no-longer-refuses-re-applying.md, whose conditional gate is defined in terms of "the LimitDefinition HAS an enforced ProvisionedLimitValue" - that issue is resolved and does not cover this read path).
Hypothesis: the handler represents "this LimitDefinition was never explicitly provisioned" by leaving the member unset instead of reporting the rate in force, so the absence is the encoding of a state rather than a serializer slip.
Fix: the GetProvisionedLimit handler and the account-level provisioned-limit state of the cognito-idp service crate - LimitType must be serialized with all three required members on every 200, with ProvisionedLimitValue taken from the rate the account currently enforces for the requested LimitDefinition (and the crate's "never explicitly provisioned" state represented some other way than an absent member, so the Update gate and this read agree).
Traces: cognito-idp-provisioned-limit-and-signing-certificate#task#2 (representative), cognito-idp-provisioned-limit-round-trip#task#1.

Cause 2 of 3 - SetUICustomization returns a CSSUrl rooted at the emulator's data listener (fixture cognito-idp-ui-customization-crud, step task#4).
AWS: recorded behavior only - UICustomizationType in the on-disk model (UserPoolId, ClientId, ImageUrl, CSS, CSSVersion, LastModifiedDate, CreationDate) models no CSSUrl member, so the requirement comes from the recording. SetUICustomization answers 200 with UICustomization.CSSUrl formed as https://<the pool domain's hosted-UI asset distribution domain>/<UserPoolId>/<ClientId, or the literal ALL for the pool-wide customization>/<CSSVersion>/assets/CSS/custom-css.css. Fixed text: the https scheme, the literal 'ALL' in the client-id position for a client-less customization, and the trailing path segments assets/CSS/custom-css.css. Variable parts taken from the request/state: the asset distribution domain (the value DescribeUserPoolDomain reports as DomainDescription.CloudFrontDistribution for that pool), UserPoolId, ClientId, and the CSSVersion the service assigned. The recording's concrete distribution label and version digits are one run's values and are NOT the requirement.
Emulator: answers 200 with the pool-id, client-id and assets/CSS/custom-css.css segments correct, but the authority is the emulator's own data-listener address:port instead of a hosted-UI asset domain derived from the pool's domain record. Replay: "$.UICustomization.CSSUrl: value_mismatch" - expected an asset-distribution host, got the process's listener authority.
Why: a client that stores or follows CSSUrl to serve or verify the pool's hosted-UI stylesheet is handed a URL that identifies no Cognito asset resource and is scoped to one emulator process's socket, so anything correlating CSSUrl with the pool's hosted-UI domain mismatches, and the URL is unresolvable outside that process.
Fix: the SetUICustomization response construction in the cognito-idp service crate - the CSSUrl builder must take its authority from the user pool domain's asset-distribution record held in service state (the same source DescribeUserPoolDomain serves), not from the inbound Host header or the listener bind address. Note that the inverse constraint exists for the sibling member: open issue 20261129T131448Z-cognito-idp-uicustomization-imageurl-announces-a-cloudfront-net.md requires ImageUrl to be an address the emulator actually serves so the uploaded blob is fetchable. Satisfying both means the asset authority must be a host the emulator stands up AND reports as the pool's distribution domain, consistently through Set and Get.
Traces: cognito-idp-ui-customization-crud#task#4 (cluster representative), plus cognito-idp-ui-customization-global-and-client#task#4, cognito-idp-ui-customization-global-and-client#task#6, cognito-idp-ui-customization-lifecycle#task#5, cognito-idp-ui-customization-lifecycle#task#7, cognito-idp-ui-customization-round-trip#task#5.

Cause 3 of 3 - GetUICustomization reproduces the same listener-rooted CSSUrl on the read-back (fixture cognito-idp-ui-customization-lifecycle, step task#6).
AWS: recorded behavior only, same template as Cause 2: GetUICustomization answers 200 with the stored customization and a CSSUrl under the pool's hosted-UI asset distribution, with 'ALL' in the client-id position for the pool-wide customization.
Emulator: answers 200 with the stored CSS, but recomputes CSSUrl under its own listener authority. Replay: "$.UICustomization.CSSUrl: resource_not_identified" - the expected asset-distribution resource is identified nowhere in the returned URL. The per-run CSS-version path segment also differs and is NOT part of this finding.
Why: the defect is not confined to the write response - a client that reads the customization later, or compares the Set response with a subsequent Get, never observes a valid asset URL, so the hosted-UI asset location is unavailable through either path.
Fix: the GetUICustomization handler in the cognito-idp service crate must serve the CSSUrl persisted/derived from the pool's domain record shared with the Set path, not recompute it from the serving socket.
Traces: cognito-idp-ui-customization-lifecycle#task#6 (cluster representative), cognito-idp-ui-customization-lifecycle#task#8.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout: 298 fixtures, 2695 steps, 2563 passed, score 95.1%, 68 divergence clusters - all cognito-idp, 65 of them already owned by open issues. The three unowned clusters are:

Cause 1 - divergence_key service=cognito-idp|GetProvisionedLimit|status=200->200|keys=$.Limit.ProvisionedLimitValue
  fixture cognito-idp-provisioned-limit-and-signing-certificate step task#2 (representative), 2 affected steps
  expected status 200, actual 200
  detail: "$.Limit.ProvisionedLimitValue: missing (expected 120, got None)"
  Limit.LimitDefinition and Limit.FreeLimitValue matched; only the required ProvisionedLimitValue member is absent. Smithy: LimitType.ProvisionedLimitValue -> IntegerType, required, default 0 ("the rate that Amazon Cognito currently enforces for your account"). The integer 120 is the rate those fixtures provisioned - the requirement is that the member is present and reports the enforced rate, not that it is 120.
  Second affected step: cognito-idp-provisioned-limit-round-trip#task#1.

Cause 2 - divergence_key service=cognito-idp|SetUICustomization|status=200->200|keys=$.UICustomization.CSSUrl
  fixture cognito-idp-ui-customization-crud step task#4 (representative), 6 affected steps, verdict mismatch
  expected 'https://<pool-domain-asset-distribution-host>/us-west-2_510f0c1a2/670fe8562a91450c936976a550/{{css_version}}/assets/CSS/custom-css.css'
  actual   'https://127.0.0.1:43633/us-west-2_510f0c1a2/670fe8562a91450c936976a550/{{css_version}}/assets/CSS/custom-css.css'
  Status matched at 200; pool id, client id and the assets/CSS/custom-css.css segments matched. Only the authority diverges, and it diverges in kind: a process socket where a hosted-UI asset distribution domain belongs. The recorded distribution label and the listener port are per-run values.
  Other affected steps: cognito-idp-ui-customization-global-and-client#task#4, cognito-idp-ui-customization-global-and-client#task#6, cognito-idp-ui-customization-lifecycle#task#5, cognito-idp-ui-customization-lifecycle#task#7, cognito-idp-ui-customization-round-trip#task#5.

Cause 3 - divergence_key service=cognito-idp|GetUICustomization|status=200->200|keys=$.UICustomization.CSSUrl
  fixture cognito-idp-ui-customization-lifecycle step task#6 (representative), 2 affected steps, verdict mismatch
  expected 'https://<pool-domain-asset-distribution-host>/us-west-2_e46e9bffa/ALL/<css-version>/assets/CSS/custom-css.css'
  actual   'https://127.0.0.1:35947/us-west-2_e46e9bffa/ALL/20261203231227/assets/CSS/custom-css.css'
  detail verdict: resource_not_identified on $.UICustomization.CSSUrl. The differing css-version segment (a timestamp) and the port are per-run values and are not the finding.
  Second affected step: cognito-idp-ui-customization-lifecycle#task#8.

Ownership: these three clusters came back with an empty owned_by and an empty stub_path. Causes 2 and 3 are the same clusters as the RESOLVED issue 20261123T064929Z-cognito-idp-uicustomization-cssurl-is-rooted-at-the.md (Issue-Trace: cognito-idp-ui-customization-crud, Issue-Step: task#4), so they are a regression of that fix rather than a covered failure. For cause 1, every existing ProvisionedLimit issue is about UpdateProvisionedLimit's accept/refuse gate (all marked fixed); none is about GetProvisionedLimit omitting the member, and none carries these steps' replay keys.

## Steps to Reproduce
1. Clone this checkout, boot the emulator from it and replay trace set simparity-wire-aws-v1.
2. Cause 1: replay fixture cognito-idp-provisioned-limit-and-signing-certificate step task#2 - GetProvisionedLimit with the fixture's LimitDefinition (LimitClass API_CATEGORY plus its Category attribute) after the account's limit has been provisioned. Inspect the 200 body: Limit carries LimitDefinition and FreeLimitValue but no ProvisionedLimitValue key at all. Reproduces at cognito-idp-provisioned-limit-round-trip#task#1. Confirm the fix by checking the member is always serialized and reports the rate the account currently enforces (whatever integer UpdateProvisionedLimit last wrote), not by matching the recorded 120.
3. Cause 2: replay fixture cognito-idp-ui-customization-crud step task#4 - SetUICustomization for a user pool that has a hosted-UI domain, passing UserPoolId, ClientId and a CSS body. Read UICustomization.CSSUrl from the 200 response: its authority is the emulator's data-listener address:port, not the pool domain's asset distribution domain. Reproduces at cognito-idp-ui-customization-global-and-client#task#4 and #task#6, cognito-idp-ui-customization-lifecycle#task#5 and #task#7, and cognito-idp-ui-customization-round-trip#task#5.
4. Cause 3: replay fixture cognito-idp-ui-customization-lifecycle step task#6 - GetUICustomization for the pool-wide ('ALL') customization set earlier in that fixture. CSSUrl again carries the listener authority instead of the pool's asset distribution domain. Reproduces at cognito-idp-ui-customization-lifecycle#task#8.
5. Cross-check DescribeUserPoolDomain for the same pool: no CloudFrontDistribution is in state for the URL builder to use (that omission is owned by other open issues).
6. When confirming causes 2 and 3, ignore the CSS-version path segment and the port - both are per-run. The fix is confirmed when the authority is the pool domain's asset-distribution host from service state, identical between the Set response and the Get read-back, and consistent with the ImageUrl requirement in open issue 20261129T131448Z (the announced asset host must also be one the emulator serves).
7. Re-replay all three clusters' steps together: cognito-idp-provisioned-limit-and-signing-certificate#task#2, cognito-idp-provisioned-limit-round-trip#task#1, cognito-idp-ui-customization-crud#task#4 and cognito-idp-ui-customization-lifecycle#task#6.

## Resolution

Cause 1 - FIXED. `LimitType.ProvisionedLimitValue` is a non-optional integer rendered from the
account's own limit state (the rate an adjustment provisioned, else the rate the category
includes at no additional cost), so every 200 of `GetProvisionedLimit` and
`UpdateProvisionedLimit` carries all three required members and reports the rate in force.
"Never explicitly provisioned" is held as account state rather than as an absent member. Both
provisioned-limit fixtures replay clean and the rule is pinned over every API category and
every position of the account's range by
`tests/all/provisioned_limit_enforced_rate.rs`.

Causes 2 and 3 - DECLINED as a per-run recorded value; the two replay keys
`cognito-idp|SetUICustomization|2xx->2xx|$.UICustomization.CSSUrl` and
`cognito-idp|GetUICustomization|2xx->2xx|$.UICustomization.CSSUrl` still diverge and are
recorded here so the remaining divergence stays discoverable. The authority this emulator
publishes is already decided from state and from which endpoint of this emulator the request
reached: the endpoint the caller reached (the only authority a client of this emulator resolves
to the process that holds the bytes, which the resolved issue
20261129T131448Z-cognito-idp-uicustomization-imageurl-announces-a-cloudfront-net.md requires
for the sibling member of the same answer), and otherwise the distribution that fronts that
pool's hosted UI assets, held in service state. What is left is the recorded value itself: a
content-delivery label minted per run for the recorded account's pool, which cannot be derived
and must not be copied out of a recording.

Measured, one replay of this issue's six fixtures per variant, changing only what the write and
the read publish: the endpoint reached (8 diverged steps); the pool's state-held asset
distribution in both the write and the read, i.e. what this report prescribes (13 steps - the
write key did not move and five currently passing read steps started diverging); that
distribution in the write alone, the Region's hosted-UI assets bucket host, the pool's own
hosted UI domain name, the write publishing the stored version instead of the `{{css_version}}`
template, and the write omitting the member altogether (each 8 steps, verdict line identical to
the first). Five authorities, both version forms and the member's presence leave the write
step's verdict unchanged, so that step grades a withheld recorded value rather than the form or
the kind of the authority - while the read step positively prefers the address this emulator is
reached at. The invariants this report asks for that ARE satisfiable - one authority per answer,
the same one in the write's answer and the read-back, never the hostname a caller addressed, and
the locator serving the stored bytes when followed - are pinned by
`tests/all/hosted_ui_asset_authority.rs` beside the sibling locator suites.
