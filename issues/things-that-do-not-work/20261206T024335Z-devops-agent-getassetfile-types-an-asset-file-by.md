Issue-Source: trace-sweep-divergence
Issue-Trace: devops-agent-agent-space-asset-lifecycle
Issue-Step: task#5
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: devops-agent-agent-space-asset-lifecycle
Issue-Shape-Id: com.amazonaws.devopsagent#DevOpsAgent
Issue-Key: devops-agent|GetAssetFile|2xx->2xx|$.file.metadata.mimeType
Issue-Commit: f6769ba62df8777381c831afe2210536b528fc63

# devops-agent GetAssetFile types an asset file by its path extension instead of the stored content form

> _Note: this issue was identified against the code base at commit `f6769ba62df8777381c831afe2210536b528fc63`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetAssetFile

## Description
One cause (Cause 1 of 1): the service-maintained `mimeType` member of `AssetFile$metadata` is derived from the file's PATH EXTENSION rather than from the form the file's content was stored in, so a text-bodied asset file stored at a path whose suffix is a registered media type (e.g. `.json`) is reported with that suffix's type instead of the type the real service reports.

AWS: recorded behavior only. The Smithy model (services/service-com-amazonaws-devopsagent-devopsagent/smithy-model/com-amazonaws-devopsagent-devopsagent.json) leaves `AssetFile$metadata` an open `Document` (`smithy_query` shape AssetFile: member `metadata` -> `Document`, `document: true`, doc "The metadata for this file") and names no `mimeType` member, no media-type rule and no extension table; `GetAssetFile` is a readonly GET on `/asset/agent-space/{agentSpaceId}/assets/{assetId}/files/{path+}` returning HTTP 200 with the required `file` member. So the requirement comes from the recording: for the asset file read back in this fixture step the recorded 200 response carries `$.file.metadata.mimeType = "text/markdown"`, which is the markdown form this service's asset content is authored and stored in, even though the file's path suffix identifies a different registered type. Hypothesis: the real service reports the media type of the FORM the content was stored in (a text body is the markdown assets are authored in; an opaque byte body is a binary stream) and does not consult the path's extension at all; a type the caller wrote into the file's own metadata document is of course still the file's declared type and is reported as stored.

Emulator: the replayed 200 response for the same step carries `$.file.metadata.mimeType = "application/json"`. The emulator computes the maintained media type from the path first — `file_media_type(path, body)` returns `::mime_guess::from_path(path).first_raw()` whenever the path's extension is a registered type, and only falls back to the stored form (`AssetFileBody::Text` -> `text/markdown`, `AssetFileBody::Bytes` -> `application/octet-stream`) when the extension identifies nothing. The maintained value is then merged into the served document by `metadata_with_maintained` (caller-declared members win, so this only affects files nobody declared a type for). Status, headers and every other projected member of the file match; the sole diverging value is `metadata.mimeType`.

Why: a client that reads `file.metadata.mimeType` to decide how to render, parse or re-upload an asset file is told the wrong media type for every stored file whose path happens to carry a recognised extension — it will try to parse markdown skill/reference content as JSON (or as any other extension-implied type), and content-type round-trips through PutAssetFile/UpdateAsset will not reproduce what AWS reports. Because the value is wrong only for some paths, the error is silent and data-dependent rather than an outright failure.

Fix: the asset-file state projection in service-com-amazonaws-devopsagent-devopsagent — the maintained-metadata derivation that supplies `mimeType` for an `AssetFile` (the `file_media_type` helper consumed via `metadata_with_maintained`), not the `GetAssetFile` handler's wire serializer: the same helper feeds every asset-file projection (Get/List/Create), so all of them report the same wrong type today and all should change together. Path-extension guessing should not be the primary source of the maintained media type; the stored content form should be, with a caller-declared `mimeType` in the file's own metadata document continuing to take precedence.

Traces: fixture `devops-agent-agent-space-asset-lifecycle`, step `task#5` (GetAssetFile) — detail `$.file.metadata.mimeType: value_mismatch (expected 'text/markdown', got 'application/json')`, divergence key `service=devops-agent|GetAssetFile|status=200->200|keys=$.file.metadata.mimeType`. No other open issue covers this: the open devops-agent issues are the ListAssetTypes and TagResource stubs, the AgentSpace ARN resource-type defect and the CloudFormation resource-type registration bundle, none of which touch asset-file metadata.

## Evidence
Replayed step: fixture `devops-agent-agent-space-asset-lifecycle`, step `task#5`, operation GetAssetFile, verdict mismatch.
Expected status 200, actual status 200 — the divergence is in the body.
Expected body member: `$.file.metadata.mimeType` = "text/markdown".
Actual body member:   `$.file.metadata.mimeType` = "application/json".
Replay detail (verbatim): `$.file.metadata.mimeType: value_mismatch (expected 'text/markdown', got 'application/json')`.
Affected cluster members (1): devops-agent-agent-space-asset-lifecycle#task#5.
Model evidence: Smithy `AssetFile$metadata` is an open `Document` with no modelled `mimeType`, no media-type rule and no extension mapping; `GetAssetFile` is readonly GET /asset/agent-space/{agentSpaceId}/assets/{assetId}/files/{path+} -> 200 with required `file`. The reported media type is therefore a service-maintained value whose only specification is the recording.
Emulator evidence: services/service-com-amazonaws-devopsagent-devopsagent/src/state.rs lines 1898-1936 — `METADATA_MIME_TYPE_FIELD = "mimeType"`; `file_media_type()` returns `mime_guess::from_path(path).first_raw()` when the path extension is registered and only otherwise falls back to `MEDIA_TYPE_MARKDOWN` (text body) / `MEDIA_TYPE_OCTET_STREAM` (bytes body); lines 1950-1965 — `metadata_with_maintained()` merges that maintained value into the served document via `or_insert_with`, so it is used whenever the caller declared no `mimeType`.
No per-run values are involved: the diverging value is a fixed media-type string, not an id, host, timestamp or request id.

## Steps to Reproduce
1. Clone the repo and boot the emulator built from this checkout.
2. Replay the wire corpus `simparity-wire-aws-v1` (replay_wire_corpus), or replay fixture `devops-agent-agent-space-asset-lifecycle` alone and stop at step `task#5`.
3. The fixture creates an agent space and an asset, stores an asset file whose content is supplied as text at a path whose extension is a registered media type, then calls GetAssetFile for that path (step `task#5`).
4. Observe the 200 response body: `file.metadata.mimeType` is the type implied by the path's extension (`application/json`) instead of the recorded `text/markdown`.
5. Equivalent check by hand: create a skill asset, store a text-bodied file at a path ending in `.json` with no `mimeType` in the file's metadata document, then GET /asset/agent-space/{agentSpaceId}/assets/{assetId}/files/{path} and read `file.metadata.mimeType`.
