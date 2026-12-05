Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: f8d9d7b611fe9c9dbb200b0083e2dfdf2461d402

# Discovery reads publish an s3:// descriptor source URL, which this model says the data plane never returns

_Filed: 2026-12-05T09:08:13Z_
_Operation: BatchGetDiscoverableRegistryRecord | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `f8d9d7b611fe9c9dbb200b0083e2dfdf2461d402`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

This service's own model states twice that a discovery read does NOT hand back an `s3://` descriptor source URL: the member doc of `DescriptorSourceFromUrl$url` ("The data plane doesn't return Amazon S3 (`s3://`) source URLs") and the doc of the string shape behind it, `DescriptorSourceUrl` ("The registry accepts `s3://` URLs only for agent skill sources, and its discovery operations never return them").

The projection every discovery read goes through copies the stored URL through verbatim, with no check on its scheme at all: `crate::state::owner::source()` writes `url: held.url.clone()`. So an agent-skill record whose `skillMd` (or any other) descriptor source was created with an `s3://` URL — which the owning control plane explicitly accepts for agent skill sources, and which its `DescriptorSourceUrl` `@pattern` `^(https|s3)://.*$` admits — is answered by `BatchGetDiscoverableRegistryRecord` (and by `SearchDiscoverableRegistryRecords`, which publishes the same `RegistryRecordSummary$descriptors`) with that `s3://` URL inside `descriptors.*.source.fromUrl.url`.

The projection is where the withholding decisions of this surface are taken, and its own comment enumerates them: the only thing it withholds is a member THIS model declares no field for (a descriptor source's credential-provider configurations). The `s3://` rule the model states for this very member is not applied anywhere in the crate — `grep -r 's3://' services/service-com-amazonaws-agentregistry-agentregistry` matches nothing outside the model JSON. Secondarily, the same URL is also folded into the text a search ranks a query against (`crate::state::descriptor_text` -> `source_text`), so an s3 location that should not be published is matchable as well.

## Evidence

Smithy, THIS service's model — `smithy_query(query="shape", shape="DescriptorSourceFromUrl")`, member `url`: "<p> The URL from which the descriptor content is retrieved. For an agent skill that synchronizes its SKILL.md from GitHub, this is the GitHub folder URL. The data plane doesn't return Amazon S3 (<code>s3://</code>) source URLs.</p>"

Smithy, THIS service's model — `smithy_query(query="doc", shape="DescriptorSourceUrl")`: "<p>The URL of a descriptor source, up to 2,048 characters, that starts with <code>https://</code> or <code>s3://</code>. The registry accepts <code>s3://</code> URLs only for agent skill sources, and its discovery operations never return them.</p>"

The handler path does the opposite — services/service-com-amazonaws-agentregistry-agentregistry/src/state/owner.rs:282-291 (reached from the batch read at src/ops/batch_get_discoverable_registry_record.rs:182-185 `crate::state::owner::resolve::<_, Self::Error>(&*self.engine, &entry.registry_id)` and then src/state.rs:493-498 `batch_get_summary()` -> src/state.rs:513-529 `descriptors: self.descriptors.clone()`):
```
fn source(held: &owner::DescriptorSource) -> discovery::DescriptorSource {
    discovery::DescriptorSource {
        from_url: held
            .from_url
            .as_ref()
            .map(|held| discovery::DescriptorSourceFromUrl {
                url: held.url.clone(),
            }),
    }
}
```
and the projection's stated withholding rule, which knows nothing of the s3 rule — owner.rs:205-210: "EVERY entry both models declare is carried over, with every value the entry holds, so a discovery read reports the descriptor content the store holds rather than a part of it; what a projection drops is only what THIS model declares no member for (a descriptor source's credential-provider configurations, the data nested under an agent skills definition beside its skill markdown)".

The case is reachable through the owning plane: `smithy_query(model_path="services/service-com-amazonaws-agentregistrycontrol-agentregistrycontrol/smithy-model/...json", query="shape", shape="DescriptorSourceUrl")` -> pattern `^(https|s3)://.*$`, doc "The registry accepts <code>s3://</code> URLs only for agent skill sources, and its discovery operations never return them", and the create stores the descriptor set as sent — services/service-com-amazonaws-agentregistrycontrol-agentregistrycontrol/src/ops/create_registry_record.rs:459 `descriptors: input.descriptors,`.

Test coverage: the descriptor-projection suite drives every entry key through both planes but only ever with an https URL — services/service-com-amazonaws-agentregistry-agentregistry/tests/all/owner_store_is_the_discovery_surface.rs:1605 `const DESCRIPTOR_URL: &str = "https://example.invalid/descriptors/probe.json";` used at :1661 `let source = json!({ "fromUrl": { "url": DESCRIPTOR_URL } });` and asserted at :1907-1912 ("the {read} reports the descriptor set the owning plane holds"). No test in either crate uses an `s3://` URL, so nothing pins the current behaviour and a fix leaves these rows green.

## Steps to Reproduce

1. Through the control plane, create a registry (POST /registries) and wait for it to be READY.
2. Create a SKILL record in it (POST /registries/{registryId}/records) whose descriptors carry an agent skills source with an S3 URL, e.g. `{"agentSkillsDefinition": {"data": "...", "dataSchemaVersion": "...", "additionalData": {"skillMd": {"source": {"fromUrl": {"url": "s3://my-bucket/skills/SKILL.md"}}}}}}` — accepted, since `DescriptorSourceUrl` admits `^(https|s3)://.*$` for agent skill sources.
3. Submit the record for approval and let it settle at APPROVED, so it is discoverable.
4. Call POST /discoverable-records-batch with `{"entries": [{"registryId": "<registryId>", "recordIds": ["<recordId>"]}]}`.
5. Observe `registryRecords[0].descriptors.agentSkillsDefinition.additionalData.skillMd.source.fromUrl.url` comes back as `s3://my-bucket/skills/SKILL.md`, although this model states the data plane never returns `s3://` source URLs. The same URL is also returned by POST /discoverable-records-search for that record.
