Issue-Source: trace-sweep-divergence
Issue-Trace: lambda-capacity-provider-propagated-tag-key-length-bound
Issue-Step: task#6
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: lambda-capacity-provider-propagated-tag-key-length-bound list-capacity-providers-state-filter-enum-values
Issue-Shape-Id: com.amazonaws.lambda#AWSGirApiService
Issue-Key: lambda|CreateCapacityProvider|4xx->2xx|$.message
Issue-Key: lambda|CreateCapacityProvider|4xx->2xx|$headers.x-amzn-errortype
Issue-Key: lambda|CreateCapacityProvider|4xx->2xx|status
Issue-Key: lambda|GetCapacityProvider|4xx->2xx|$.Message
Issue-Key: lambda|GetCapacityProvider|4xx->2xx|$.Type
Issue-Key: lambda|GetCapacityProvider|4xx->2xx|$headers.x-amzn-errortype
Issue-Key: lambda|GetCapacityProvider|4xx->2xx|status
Issue-Key: lambda|CreateCapacityProvider|2xx->4xx|$.CapacityProvider
Issue-Key: lambda|CreateCapacityProvider|2xx->4xx|status
Issue-Key: lambda|GetCapacityProvider|2xx->2xx|$.CapacityProvider.CapacityProviderScalingConfig.ScalingMode
Issue-Key: lambda|GetCapacityProvider|2xx->2xx|$.CapacityProvider.PropagateTags.ExplicitTags.tttttttttttttttttttttttttttttttttttttttttttttttttttttttttttttttttttttttttttttttttttttttttttttttttttttttttttttttttttttttttttttttt
Issue-Key: lambda|ListCapacityProviders|2xx->2xx|$.CapacityProviders[*]
Issue-Related: 20261029T233239Z-lambda-capacity-provider-payloads-drop-telemetryconfig-and-the.md
Issue-Commit: d01638e93c68be10dc3ec1f04b29d7dbf3b6a10b

# lambda capacity-provider create and read drop modelled members and skip tag-key validation (5 causes)

> _Note: this issue was identified against the code base at commit `d01638e93c68be10dc3ec1f04b29d7dbf3b6a10b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateCapacityProvider

## Description
The capacity-provider surface diverges in two linked ways: CreateCapacityProvider does not enforce the map-key constraints on propagateTags.explicitTags, so a request AWS refuses is accepted and a provider AWS never created now exists; and the records that are stored and served back are missing modelled members (CapacityProviderScalingConfig.ScalingMode, PropagateTags.ExplicitTags, TelemetryConfig) in both the single-record read and the list summary. Note the separately-owned issue 20261029T233239Z-lambda-capacity-provider-payloads-drop-telemetryconfig-and-the.md covers TelemetryConfig on the CreateCapacityProvider/GetCapacityProvider clusters it names; the clusters below were reported as net-new and additionally lose ScalingMode, PropagateTags.ExplicitTags and the whole set of ListCapacityProviders summary members, so they are not covered by it.

Cause 1 of 5: CreateCapacityProvider does not validate propagateTags.explicitTags map keys.
AWS: recorded behavior only for the message, model-stated for the rule. The refusal is HTTP 400 with "1 validation error detected: Value '{<key>=<value>}' at 'propagateTags.explicitTags' failed to satisfy constraint: Map keys must satisfy constraint: [Member must have length less than or equal to 128, Member must have length greater than or equal to 1, Member must satisfy regular expression pattern: ([\\p{L}\\p{Z}\\p{N}_.:/=+\\-@]*)]" -- fixed text apart from the echoed map entry and the three limits.
Emulator: answers 202 and creates the provider; $.message and $headers.x-amzn-errortype are absent.
Why: a client that relies on the service to reject an over-long tag key gets a provider carrying a key AWS would never store, and no error at all. Every downstream assertion in the scenario then runs against a state AWS does not have.
Fix: CreateCapacityProvider's input validation -- apply the map-key length and pattern constraints to propagateTags.explicitTags and emit the map-keys refusal.
Traces: lambda-capacity-provider-propagated-tag-key-length-bound#task#6.

Cause 2 of 5: GetCapacityProvider answers 200 for a provider that should not exist (cascade of cause 1).
AWS: HTTP 404 with "Capacity provider not found: <capacity-provider-arn>. Check that the ARN is correct and the capacity provider exists in this Region." and $.Type 'User' -- fixed text with the ARN taken from the request.
Emulator: 200 with the (illegally created) provider body.
Why: the not-found path for an absent capacity provider is unreachable in this scenario, so a client cannot distinguish "created" from "refused".
Fix: follows from cause 1 (the create must not succeed); no separate change expected in GetCapacityProvider's handler beyond that.
Traces: lambda-capacity-provider-propagated-tag-key-length-bound#task#7.

Cause 3 of 5: CreateCapacityProvider then answers 409 where AWS answers 202 (cascade of cause 1).
AWS: HTTP 202 with the full CapacityProvider body (Smithy: CapacityProvider requires CapacityProviderArn, State, VpcConfig, PermissionsConfig, and carries InstanceRequirements, CapacityProviderScalingConfig, KmsKeyArn, LastModified, PropagateTags, TelemetryConfig).
Emulator: 409 with no $.CapacityProvider at all, because the provider from cause 1 already occupies the name.
Why: the legal create is blocked by a record AWS would not have, so the scenario can never reach the state it is testing.
Fix: follows from cause 1.
Traces: lambda-capacity-provider-propagated-tag-key-length-bound#task#8.

Cause 4 of 5: GetCapacityProvider omits CapacityProviderScalingConfig.ScalingMode, PropagateTags.ExplicitTags entries and TelemetryConfig.
AWS: Smithy -- CapacityProvider.CapacityProviderScalingConfig, .PropagateTags and .TelemetryConfig are all modelled members; the recorded read carries ScalingMode 'Auto', the explicit tag entry sent at create time, and TelemetryConfig.LoggingConfig {LogGroup, SystemLogLevel}.
Emulator: those three are absent from the response.
Why: a client reading back a provider cannot see the scaling mode it set, the tags it asked to propagate, or where the provider logs -- so a configure-then-verify loop reports the settings were not applied.
Fix: the capacity-provider state record and the GetCapacityProvider serializer -- store and emit ScalingMode, PropagateTags.ExplicitTags and TelemetryConfig.
Traces: lambda-capacity-provider-propagated-tag-key-length-bound#task#9.

Cause 5 of 5: ListCapacityProviders summaries are truncated to five members.
AWS: Smithy -- each list entry is a CapacityProvider; the recorded entry carries CapacityProviderArn, State, VpcConfig, PermissionsConfig, LastModified AND CapacityProviderScalingConfig (with ScalingMode), InstanceRequirements (with Architectures) and TelemetryConfig.
Emulator: the entry carries only CapacityProviderArn, State, VpcConfig, PermissionsConfig and LastModified.
Why: a client that enumerates providers to find one with a given scaling mode or architecture has nothing to filter on, and must issue a Get per provider -- a behavioral difference, not a cosmetic one.
Fix: the ListCapacityProviders serializer -- emit the same member set as the single-record read.
Traces: list-capacity-providers-state-filter-enum-values#task#8.

## Evidence
Cause 1 (lambda-capacity-provider-propagated-tag-key-length-bound#task#6, CreateCapacityProvider): status expected 400, got 202; $.message missing (expected "1 validation error detected: Value '{tttt...(128 t's)=owner}' at 'propagateTags.explicitTags' failed to satisfy constraint: Map keys must satisfy constraint: [Member must have length less than or equal to 128, Member must have length greater than or equal to 1, Member must satisfy regular expression pattern: ([\\p{L}\\p{Z}\\p{N}_.:/=+\\-@]*)]"); $headers.x-amzn-errortype missing.

Cause 2 (#task#7, GetCapacityProvider): status expected 404, got 200; $.Message missing (expected 'Capacity provider not found: arn:aws:lambda:us-west-2:000000000000:capacity-provider:sim2real-probe-lambda-cpkey-b2cb2031. Check that the ARN is correct and the capacity provider exists in this Region.'); $.Type missing (expected 'User'); $headers.x-amzn-errortype missing.

Cause 3 (#task#8, CreateCapacityProvider): status expected 202, got 409; $.CapacityProvider missing entirely (expected the full record incl. CapacityProviderScalingConfig {ScalingMode 'Auto', MaxVCpuCount 12}, PropagateTags {Mode 'Explicit', ExplicitTags {...}}, InstanceRequirements {Architectures ['x86_64']}, PermissionsConfig, TelemetryConfig).

Cause 4 (#task#9, GetCapacityProvider): status 200==200; $.CapacityProvider.CapacityProviderScalingConfig.ScalingMode missing (expected 'Auto'); $.CapacityProvider.PropagateTags.ExplicitTags.<128-char key> missing (expected 'owner'); $.CapacityProvider.TelemetryConfig missing (expected {'LoggingConfig': {'LogGroup': '/aws/lambda/capacity-provider/<name>', 'SystemLogLevel': 'INFO'}}).

Cause 5 (list-capacity-providers-state-filter-enum-values#task#8, ListCapacityProviders): status 200==200; $.CapacityProviders[0] expected to carry CapacityProviderScalingConfig {ScalingMode 'Auto'}, InstanceRequirements {Architectures ['x86_64']} and TelemetryConfig; actual entry carries only CapacityProviderArn, State, VpcConfig, PermissionsConfig, LastModified.

Model citation: smithy_query query=shape shape=CapacityProvider.

## Steps to Reproduce
1. git_clone, then replay_wire_corpus.
2. Causes 1-4: replay fixture lambda-capacity-provider-propagated-tag-key-length-bound. Step task#6 sends CreateCapacityProvider with a propagateTags.explicitTags key of 128+ characters; observe 202 instead of the 400 map-keys refusal. Steps task#7/#8 then diverge as cascades (200 instead of 404, 409 instead of 202). Step task#9 reads the provider back and shows ScalingMode, PropagateTags.ExplicitTags and TelemetryConfig absent.
3. Cause 5: replay fixture list-capacity-providers-state-filter-enum-values, step task#8 -- ListCapacityProviders and compare CapacityProviders[0] member-for-member against GetCapacityProvider's record.
