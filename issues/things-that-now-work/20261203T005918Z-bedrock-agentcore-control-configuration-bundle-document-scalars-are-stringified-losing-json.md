Issue-Source: trace-sweep-divergence
Issue-Trace: bedrock-agentcore-control-configuration-bundle-lifecycle
Issue-Step: task#2
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: bedrock-agentcore-control-configuration-bundle-lifecycle bedrock-agentcore-control-configuration-bundle-round-trip
Issue-Shape-Id: com.amazonaws.bedrockagentcorecontrol#AmazonBedrockAgentCoreControl
Issue-Key: bedrock-agentcore-control|GetConfigurationBundle|2xx->2xx|$.components.arn:aws:bedrock-agentcore:us-west-2:000000000000:runtime/sim2realprobeagt-abcdefghij.configuration.temperature
Issue-Key: bedrock-agentcore-control|GetConfigurationBundleVersion|2xx->2xx|$.components.arn:aws:bedrock-agentcore:us-west-2:000000000000:runtime/sim2realprobeagt-abcdefghij.configuration.temperature
Issue-Key: bedrock-agentcore-control|GetConfigurationBundle|2xx->2xx|$.components.agent-runtime-config.configuration.maxTokens
Issue-Key: bedrock-agentcore-control|GetConfigurationBundle|2xx->2xx|$.components.agent-runtime-config.configuration.temperature
Issue-Key: bedrock-agentcore-control|GetConfigurationBundle|2xx->2xx|$.components.tool-config.configuration.enabled
Issue-Commit: 3f4ce96ce1f2ba85075b1e9951d6528ab23e262b

# Configuration bundle document scalars are stringified, losing JSON number and boolean types

> _Note: this issue was identified against the code base at commit `3f4ce96ce1f2ba85075b1e9951d6528ab23e262b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetConfigurationBundle

## Description
Every configuration-bundle read path returns the component `configuration` document with its JSON scalars coerced to strings: numbers come back as quoted decimal text and booleans as the quoted words "true"/"false". The bundle's shape, not just one value, is wrong — the same coercion shows up on both read operations and on values that were written through the bundle's own write path, so this is one defect in how the emulator stores/serializes the `Document` member rather than three independent response bugs. Three net-new causes are bundled here; all three must be closed.

Cause 1 of 3: GetConfigurationBundle returns a numeric component configuration value as a string.
AWS: Smithy: GetConfigurationBundle.components -> ComponentConfigurationMap, value ComponentConfiguration.configuration @target Document @required, documented as "The configuration values as a flexible JSON document." A Smithy `document` is serialized as the literal JSON that was supplied, so a JSON number stays an unquoted JSON number and a JSON boolean stays an unquoted JSON literal; the document type performs no scalar-to-string coercion. HTTP 200, GET /configuration-bundles/{bundleId}. The recording agrees: the component's `configuration.temperature` is the JSON number 0.5.
Emulator: for the runtime component key (an `arn:aws:bedrock-agentcore:<region>:<account>:runtime/<runtimeId>` map key), `$.components.<componentId>.configuration.temperature` is the JSON string '0.5' instead of the number 0.5. Status is 200 and every other field matches; only the document's scalar type diverges.
Why: a client deserializing the document into a typed configuration (a float/double for temperature) gets a type error or silently reads text where it expected a number, so any consumer that validates or arithmetically uses a bundled configuration value breaks against the emulator while working against AWS. Round-tripping a bundle through the emulator also changes the caller's own data.
Fix: the GetConfigurationBundle handler's output serializer for the ComponentConfiguration.configuration document member (and the state representation it reads from) must preserve JSON scalar types instead of rendering every leaf as a string.
Traces: bedrock-agentcore-control-configuration-bundle-lifecycle#task#2.

Cause 2 of 3: GetConfigurationBundleVersion returns the same stringified numeric value.
AWS: Smithy: GetConfigurationBundleVersion.components -> ComponentConfigurationMap with the identical ComponentConfiguration.configuration @target Document @required member; HTTP 200, GET /configuration-bundles/{bundleId}/versions/{versionId}. The versioned read returns the stored document verbatim, so a JSON number remains a JSON number. Recorded response: `configuration.temperature` is the number 0.5.
Emulator: `$.components.<runtime component id>.configuration.temperature` is the JSON string '0.5' (expected 0.5). Status 200 otherwise matches.
Why: the version-pinned read is what a client uses to reproduce or diff a historical configuration; with the scalar retyped, a diff against the live bundle or against the caller's source-of-truth document reports a spurious change, and typed deserialization fails exactly as in cause 1.
Fix: same document serializer/state representation as cause 1, reached through the GetConfigurationBundleVersion handler — fixing one read path only is insufficient, both must emit native JSON scalars.
Traces: bedrock-agentcore-control-configuration-bundle-lifecycle#task#4, and the same divergence recurs at bedrock-agentcore-control-configuration-bundle-lifecycle#task#7.

Cause 3 of 3: integers and booleans in a written-then-read bundle are all stringified, so the bundle write/read round trip is lossy for every scalar type.
AWS: Smithy: ComponentConfiguration.configuration @target Document @required ("The configuration values as a flexible JSON document"). A document round trip is type-preserving: an integer written as 4096 reads back as 4096, a boolean written as true reads back as the JSON literal true. HTTP 200 on GetConfigurationBundle.
Emulator: for the `agent-runtime-config` component, `configuration.maxTokens` is the string '4096' (expected the number 4096) and `configuration.temperature` is the string '0.5' (expected 0.5); for the `tool-config` component, `configuration.enabled` is the string 'true' (expected the boolean true). This shows the coercion is not confined to floats — integers and booleans are affected too, and it survives the service's own write path, so the stored state (not only response rendering) holds strings.
Why: the bundle is advertised as a flexible JSON document store, so clients put typed configuration in and expect it back unchanged. Against the emulator an integer limit becomes text and a boolean feature flag becomes the non-empty string 'true' — which is truthy in most languages even when it should be false, so a round-tripped flag can invert behavior rather than merely failing to parse.
Fix: preserve the document's JSON value tree (numbers, integers and booleans as native JSON) in the configuration-bundle state on the create/update path, and keep those types when serializing both GET responses; do not normalize document leaves to strings.
Traces: bedrock-agentcore-control-configuration-bundle-round-trip#task#2.

No open issue covers this: the existing bedrock-agentcore-control configuration-bundle issue (20261129T224017Z-bedrock-agentcore-control-listconfigurationbundleversions-stub.md) is an unimplemented-operation stub for ListConfigurationBundleVersions and says nothing about document typing; the replay reported no `owned_by` for any of these three clusters.

## Evidence
Replay of simparity-wire-aws-v1 (58 fixtures, 298 steps, 282 passed) reported these three unowned mismatch clusters, all status 200 vs expected 200 with only document scalar types diverging:

Cause 1 — fixture bedrock-agentcore-control-configuration-bundle-lifecycle, step task#2, GetConfigurationBundle:
  $.components.arn:aws:bedrock-agentcore:us-west-2:000000000000:runtime/sim2realprobeagt-abcdefghij.configuration.temperature: type_mismatch (expected 0.5, got '0.5')

Cause 2 — fixture bedrock-agentcore-control-configuration-bundle-lifecycle, step task#4, GetConfigurationBundleVersion (same cluster also covers task#7):
  $.components.arn:aws:bedrock-agentcore:us-west-2:000000000000:runtime/sim2realprobeagt-abcdefghij.configuration.temperature: type_mismatch (expected 0.5, got '0.5')

Cause 3 — fixture bedrock-agentcore-control-configuration-bundle-round-trip, step task#2, GetConfigurationBundle:
  $.components.agent-runtime-config.configuration.maxTokens: type_mismatch (expected 4096, got '4096')
  $.components.agent-runtime-config.configuration.temperature: type_mismatch (expected 0.5, got '0.5')
  $.components.tool-config.configuration.enabled: type_mismatch (expected True, got 'true')

Expected (AWS, per the model): `configuration` is a Smithy Document, so each leaf keeps its JSON type — unquoted 0.5, unquoted 4096, unquoted true.
Actual (emulator): each leaf is a JSON string — "0.5", "4096", "true".
The component ids, runtime id, account and region above are per-run values from the recording; the requirement is the type of every document leaf, not these particular names or numbers.

## Steps to Reproduce
1. Clone the repo and boot the emulator built from it.
2. Replay the wire corpus: replay_wire_corpus() over trace set simparity-wire-aws-v1.
3. Cause 1: replay fixture bedrock-agentcore-control-configuration-bundle-lifecycle and inspect step task#2 (GetConfigurationBundle) — the runtime component's configuration.temperature is returned as the JSON string "0.5" rather than the number 0.5.
4. Cause 2: in the same fixture, inspect steps task#4 and task#7 (GetConfigurationBundleVersion) — the same value is again a JSON string.
5. Cause 3: replay fixture bedrock-agentcore-control-configuration-bundle-round-trip and inspect step task#2 (GetConfigurationBundle) — a bundle whose components were written with an integer (maxTokens), a float (temperature) and a boolean (enabled) reads back with all three as JSON strings ("4096", "0.5", "true").
6. All three steps return HTTP 200; the only divergence is the JSON type of the document leaves, so the check is simply that each leaf is an unquoted JSON number/boolean.
