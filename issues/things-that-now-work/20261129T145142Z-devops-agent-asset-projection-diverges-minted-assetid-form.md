Issue-Source: trace-sweep-divergence
Issue-Trace: devops-agent-agent-space-asset-lifecycle
Issue-Step: task#2
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: devops-agent-agent-space-asset-lifecycle
Issue-Shape-Id: com.amazonaws.devopsagent#DevOpsAgent
Issue-Key: devops-agent|CreateAsset|2xx->2xx|$.asset.assetId
Issue-Key: devops-agent|GetAssetFile|2xx->2xx|$.file.metadata.mimeType
Issue-Commit: bdaabfa4246455bbee30f26f56af4e7ba3e5ff7c

# devops-agent asset projection diverges: minted assetId form and content-sniffed asset-file mimeType

> _Note: this issue was identified against the code base at commit `bdaabfa4246455bbee30f26f56af4e7ba3e5ff7c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateAsset, GetAssetFile

## Description
Two net-new wire divergence clusters in devops-agent that share one fault: the values the emulator DERIVES for an asset's projection (the minted assetId, and the media type it reports for an asset file) are not the values AWS's asset plane reports. Both clusters carry AWS's status (201 for CreateAsset, 200 for GetAssetFile) — the divergence is the body. A fixer must close BOTH causes before submitting.

=== Cause 1 of 2: CreateAsset mints an assetId of a form the recordings never carry (a canonical hyphenated UUID) ===
AWS: Smithy: CreateAsset POST /asset/agent-space/{agentSpaceId}/assets -> 201, output asset -> Asset (required); Asset$assetId -> ResourceId, @required, @length 1..128, @pattern ^[a-zA-Z0-9_.-]+$, documented "The unique identifier for this asset". The modeled pattern is permissive and pins no form. Recorded behavior only: the corpus asserts the SHAPE of the recorded asset.assetId (the literal value is redacted as '<shaped-not-asserted>'), and that shape class does NOT accept a 36-character canonical hyphenated lowercase UUID — i.e. AWS's asset-plane identifier is an opaque id of a different form from the AgentSpace identifier (which the recordings DO carry as a 36-char lowercase UUID; see the note below). The requirement is the id FORM the recordings carry for an asset, not any one recorded value.
Emulator: CreateAsset answers 201 but asset.assetId is minted as canonical hyphenated UUID text — services/service-com-amazonaws-devopsagent-devopsagent/src/state.rs AssetIdentifierMint::next with ASSET_ID_LEN = 36 ("the canonical hyphenated lowercase UUID text"), reached from src/ops/create_asset.rs via store.mint_asset_id(). The value satisfies ResourceId but fails the corpus's shaped assertion on asset.assetId, so EVERY asset the emulator creates carries an id of the wrong form.
Why: a client that shape-validates, parses or keys its own records on an asset-plane identifier (and one that distinguishes an asset id from an agent-space id by its form) rejects or mis-stores every asset the emulator creates, and an id it round-trips back to the emulator can never be exercised against AWS's form.
Fix: the asset-identifier mint in src/state.rs (AssetIdentifierMint, used by the CreateAsset handler's store.mint_asset_id()) — mint an identifier of the form the recorded CreateAsset response carries for asset.assetId instead of UUID text; a fixer should read that form off the recorded step named under Traces when replaying it. NOTE: this is the inverse of the agent-space defect — the open issues 20261127T212020Z-devops-agent-agentspace-responses-drop-awssourcemode-and-description.md (cause 3) and 20261127T091917Z-devops-agent-9-net-new-causes-non-uuid.md (cause 1) require the AGENT SPACE id to become a lowercase UUID; neither covers asset.assetId, and the UUID rule must not be carried over to assets.
Traces: devops-agent-agent-space-asset-lifecycle#task#2 (CreateAsset, 201 -> 201, $.asset.assetId).

=== Cause 2 of 2: GetAssetFile retypes a stored text file by parsing its content, reporting application/json where AWS reports text/markdown ===
AWS: Smithy: GetAssetFile GET /asset/agent-space/{agentSpaceId}/assets/{assetId}/files/{path+} -> 200, output file -> AssetFile (required); AssetFile$metadata is a Document, so the model names no key and states no typing rule — recorded behavior only: the file stored for the asset in this lifecycle fixture comes back with file.metadata.mimeType = "text/markdown". The service reports the media type of a file stored as a text body as the markdown its assets are authored in; it does NOT re-type a text body by parsing the text, so a text file whose content happens to be a JSON document still reports text/markdown. (Hypothesis, not stated by the model or the recording: AWS derives the type from the stored file's path/authoring format rather than from its bytes.)
Emulator: GetAssetFile answers 200 but file.metadata.mimeType is "application/json". src/state.rs file_media_type() runs the body through serde_json and returns MEDIA_TYPE_JSON whenever the content parses as a JSON object or array (is_json_document), falling back to text/markdown only for other text; metadata_to_api() then inserts that computed value as the mimeType member. So any asset file whose text is a JSON document is typed application/json where AWS reports text/markdown.
Why: a client that switches on an asset file's mimeType — to pick a renderer, to decide whether the file is agent-authored markdown, or to validate an upload round-trip — is told the wrong media type for the file it stored, and the metadata document it reads back disagrees with AWS for the same bytes.
Fix: the asset-file media-type derivation in src/state.rs (file_media_type / AssetFileRecord::metadata_to_api, served by src/ops/get_asset_file.rs and the other asset-file readers) — stop content-sniffing a stored text body; report the media type AWS records for a text asset file (text/markdown) and keep a caller-described mimeType untouched.
Traces: devops-agent-agent-space-asset-lifecycle#task#5 (GetAssetFile, 200 -> 200, $.file.metadata.mimeType).

## Evidence
Replay of simparity-wire-aws-v1 against the emulator built from this checkout (26 fixtures replayed, 155/209 steps passed). Both clusters are verdict=mismatch with the expected status, and neither is reported as owned by an open issue or blocked by a stub.

Cause 1 — fixture devops-agent-agent-space-asset-lifecycle, step task#2, CreateAsset, expected 201 / actual 201:
  $.asset.assetId: value_mismatch (expected '<shaped-not-asserted>', got 'a5542f75-b32e-4dd4-805b-a8c2ae614c46')
  The uuid shown is this run's minted value; the requirement is the recorded assetId FORM, which that canonical hyphenated UUID is not.

Cause 2 — fixture devops-agent-agent-space-asset-lifecycle, step task#5, GetAssetFile, expected 200 / actual 200:
  $.file.metadata.mimeType: value_mismatch (expected 'text/markdown', got 'application/json')
  The caller described no mimeType (metadata_with_maintained only or_inserts the maintained member), so the reported value is entirely the emulator's content-sniffed one.

## Steps to Reproduce
Boot the emulator from this checkout and replay the two named fixture steps (devops-agent-agent-space-asset-lifecycle#task#2 and #task#5).
1. CreateAgentSpace, then CreateAsset on that space with a single text file as content — inspect the 201 body's asset.assetId: it is canonical hyphenated UUID text, not the id form the recorded CreateAsset response carries for an asset.
2. GET /asset/agent-space/{agentSpaceId}/assets/{assetId}/files/{path} for that file, whose text content parses as a JSON document — the 200 body reports file.metadata.mimeType = 'application/json' where AWS records 'text/markdown'.
