Issue-Source: trace-sweep-divergence
Issue-Trace: devops-agent-delete-asset-file-path-validation
Issue-Step: task#6
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: devops-agent-delete-asset-file-path-validation devops-agent-get-asset-content-version-bounds devops-agent-get-asset-file-input-bounds
Issue-Shape-Id: com.amazonaws.devopsagent#DevOpsAgent
Issue-Key: devops-agent|GetAssetFile|2xx->2xx|$.file.metadata.mimeType
Issue-Commit: 130c116184da8f61fa6afadabb7c176038f5b61d

# devops-agent GetAssetFile reports file.metadata.mimeType from the body variant instead of the file's path extension

> _Note: this issue was identified against the code base at commit `130c116184da8f61fa6afadabb7c176038f5b61d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetAssetFile

## Description
One net-new cause the wire corpus found in the devops-agent emulator. Every other devops-agent divergence this replay reported is already OWNED by an open issue (20261127T212020Z-devops-agent-delete-operations-refuse-live-resources-and.md and 20261127T212020Z-devops-agent-range-constraint-validationexception-omits-fieldlist-and.md) and is excluded here.

=== Cause 1 of 1: the served mimeType of an asset file ignores the file's path ===
AWS: Smithy: GetAssetFile GET /asset/agent-space/{agentSpaceId}/assets/{assetId}/files/{path+}, 200, output member `file` (required) -> AssetFile, whose `metadata` member targets `Document` (document: true). The model therefore names no key of that document and states nothing about a media type, so this is recorded behavior only: the service completes an asset file's served metadata with a `mimeType` member carrying the media type of the file AS IDENTIFIED BY ITS PATH — a file stored at a path whose extension is `.json` is reported with `mimeType` "application/json", not the media type of the transport form the content happened to arrive in. The content, path and version members of the same response all match, so the divergence is confined to this one metadata member.
Emulator: the served `mimeType` is chosen from the stored body VARIANT only. services/service-com-amazonaws-devopsagent-devopsagent/src/state.rs:1518 `file_media_type(body)` maps `AssetFileBody::Text(_)` -> `MEDIA_TYPE_MARKDOWN` ("text/markdown", state.rs:1526) and `AssetFileBody::Bytes(_)` -> "application/octet-stream", and `AssetFileRecord::metadata_to_api` (state.rs:1335-1338) merges that constant in under the `mimeType` key for every file. So EVERY text-bodied file — whatever it is named and whatever it holds — is served as "text/markdown": the replay reports `$.file.metadata.mimeType: value_mismatch (expected 'application/json', got 'text/markdown')` on a 200 response for a `.json` asset file. The source comment at state.rs:1510-1517 states this choice explicitly ("A file's media type follows the FORM the file was stored in, not the bytes it happens to hold and not the name it is stored under"), which is the defect: AWS types the file by its name.
Why: a client that reads an asset file back and dispatches on `metadata.mimeType` — picking a parser, setting a Content-Type when it re-serves the file, or rendering it in a UI — is told a JSON asset file (or any non-markdown text file: `.yaml`, `.txt`, `.csv`, `.toml`) is markdown. It then parses or renders the content with the wrong handler, and any round-trip comparison against AWS's metadata document disagrees on this member while every other member matches.
Fix: the asset-file media-type derivation in this service's state — `file_media_type` / `AssetFileRecord::metadata_to_api` in services/service-com-amazonaws-devopsagent-devopsagent/src/state.rs — must derive the served `mimeType` from the stored file's `path` extension (`.json` -> application/json, `.md` -> text/markdown, and so on) rather than from the body variant, keeping the existing precedence whereby a caller-described `mimeType` in the file's own metadata document is preserved (`metadata_with_maintained`, state.rs:1544). Because the value is produced in the shared `to_api` path, GetAssetFile, ListAssetFiles, CreateAssetFile and UpdateAssetFile all report the corrected value together.
Traces: devops-agent-delete-asset-file-path-validation#task#6 (representative), and the cluster's other members devops-agent-get-asset-content-version-bounds#task#6, devops-agent-get-asset-content-version-bounds#task#7, devops-agent-get-asset-file-input-bounds#task#3.

## Evidence
Replay of trace set simparity-wire-aws-v1 (26 fixtures, 209 steps, 168 passed, score 80.4%, bootstrap_signal false, emulator_up true).

Divergence cluster `service=devops-agent|GetAssetFile|status=200->200|keys=$.file.metadata.mimeType`, verdict `mismatch`, owned_by [] and stub_path "" (net-new), affected_count 4.

Representative: fixture devops-agent-delete-asset-file-path-validation, step task#6.
expected_status 200, actual_status 200 — the status, the error-free shape and every other asserted member of `$.file` agree.
detail: `$.file.metadata.mimeType: value_mismatch (expected 'application/json', got 'text/markdown')`.

So: expected served metadata member `mimeType` = the media type implied by the stored file's path extension (here `application/json`, for a file stored at a `.json` path); actual = `text/markdown`, the constant the emulator attaches to every text-bodied file.

Other members of the same cluster, each a GetAssetFile 200 whose only diverging key is $.file.metadata.mimeType:
- devops-agent-get-asset-content-version-bounds#task#6
- devops-agent-get-asset-content-version-bounds#task#7
- devops-agent-get-asset-file-input-bounds#task#3

Code confirming the cause (citations, not values to copy): services/service-com-amazonaws-devopsagent-devopsagent/src/state.rs:1518-1523 (`file_media_type` switches on the AssetFileBody variant), :1526 (`MEDIA_TYPE_MARKDOWN = "text/markdown"`), :1335-1338 (`metadata_to_api` merges it under `mimeType` for every file), and services/service-com-amazonaws-devopsagent-devopsagent/src/ops/get_asset_file.rs:208-210 (the handler returns `file.to_api()` unchanged).

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the wire corpus (trace set simparity-wire-aws-v1).
2. Replay fixture `devops-agent-delete-asset-file-path-validation` and inspect step `task#6`: CreateAgentSpace, then create an asset holding a file whose path ends in `.json` with a TEXT body, then GET /asset/agent-space/{agentSpaceId}/assets/{assetId}/files/{path+} for that path.
3. The call answers 200 and `$.file.metadata.mimeType` is `text/markdown`; the recorded response has `application/json` for the same `.json` path. Every other member of `$.file` matches.
4. Same divergence, same single key, in devops-agent-get-asset-content-version-bounds#task#6, devops-agent-get-asset-content-version-bounds#task#7 and devops-agent-get-asset-file-input-bounds#task#3.
5. Re-replay those four steps after the fix: the served mimeType must follow the stored file's path extension, while a mimeType the caller put in the file's own metadata document is still preserved.
