Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: devops-agent.asset-version-history-follows-content-edits-and-empties-on-delete devops-agent.create-asset-file-on-occupied-skill-path-rejected
Issue-Shape-Id: com.amazonaws.devopsagent#DevOpsAgent
Issue-Key: devops-agent.asset-version-history-follows-content-edits-and-empties-on-delete|run#7|AssertionError|assert ASSET_ID.fullmatch(asset_id), "CreateAsset returned an assetId not shaped ki-<uuid>"
Issue-Key: devops-agent.create-asset-file-on-occupied-skill-path-rejected|run#6|AssertionError|assert ASSET_ID.fullmatch(asset_id), "CreateAsset returned an assetId not shaped ki-<uuid>"
Issue-Commit: 8352cb6fb16c3b3336a743cbd3e6dd56632eb4a2

# devops-agent CreateAsset mints an assetId without the 'ki-' prefix AWS returns (ki-<lowercase-uuid>)

> _Note: this issue was identified against the code base at commit `8352cb6fb16c3b3336a743cbd3e6dd56632eb4a2`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateAsset

## Description
One net-new root cause the behavioral suite found in the devops-agent emulator. It is the only surviving devops-agent failure cluster of this run that is neither blocked by an unimplemented scaffold stub nor OWNED by an open issue's replay key.

=== Cause 1 of 1: CreateAsset returns an asset.assetId that is not shaped 'ki-<lowercase-uuid>' ===
AWS: Smithy (com.amazonaws.devopsagent#DevOpsAgent): CreateAsset POST /asset/agent-space/{agentSpaceId}/assets -> 201, output member `asset` -> Asset (@required); Asset$assetId -> ResourceId, @required, @length 1..128, @pattern ^[a-zA-Z0-9_.-]+$, documented "The unique identifier for this asset". The modeled pattern is permissive and pins no form, so: recorded behavior only — AWS's asset plane mints the asset identifier with a fixed literal prefix `ki-` followed by a 36-character lowercase UUID (8-4-4-4-12 lowercase hex groups joined by '-'), i.e. the full identifier matches ^ki-[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$. The `ki-` prefix and the lowercase-UUID body are the requirement; the hex digits of any one run are not. This is the id FORM, not a recorded value, and it is distinct from the AgentSpace identifier, which carries no prefix.
Emulator: CreateAsset answers 201 with an assetId that satisfies ResourceId but carries no `ki-` prefix (the emulator mints bare canonical hyphenated UUID text), so the shape assertion fails on the very first asset of each check: 'AssertionError: CreateAsset returned an assetId not shaped ki-<uuid>'. Because the id is minted for every asset, every asset-plane flow in the service is affected, and both checks abort at their CreateAsset call before any later assertion (version history, duplicate-path refusal) is ever exercised.
Why: a client that shape-validates, parses, or keys its own records on a devops-agent asset identifier — including one that tells an asset id apart from an agent-space id by the `ki-` prefix, or that reconstructs an id/ARN from stored parts — rejects or mis-stores every asset the emulator creates, and an id it round-trips back can never match AWS's form.
Fix: the asset-identifier mint in the service's state (services/service-com-amazonaws-devopsagent-devopsagent/src/state.rs, the asset-id mint reached from src/ops/create_asset.rs via the store's mint_asset_id) — mint `ki-` + a fresh lowercase UUID per asset instead of bare UUID text. RELATED, NOT COVERING: the open wire issue 20261129T145142Z-devops-agent-asset-projection-diverges-minted-assetid-form.md already reports that the minted assetId form is wrong but could only state that a canonical UUID is not the recorded form (its recorded value is redacted) and does not carry either of these behavioral checks' replay keys; these two behavioral checks pin the exact required form (the `ki-` prefix plus a lowercase UUID), so a fixer should satisfy that form and re-replay the check ids listed here. The agent-space id rule in 20261127T091917Z-devops-agent-9-net-new-causes-non-uuid.md (cause 1, a bare lowercase UUID) must NOT be carried over to assets — an asset id keeps the `ki-` prefix.
Traces: devops-agent.asset-version-history-follows-content-edits-and-empties-on-delete (fails at the CreateAsset assetId shape assertion), devops-agent.create-asset-file-on-occupied-skill-path-rejected (same assertion, same call).

## Evidence
Suite: 17/58 passed; devops-agent 17/55 with 38 failures. Every other devops-agent failure of this run is either blocked by an unimplemented stub (ListAssets, ListGoals, ListAssetTypes, ListBacklogTasks, ListJournalRecords, ListTriggers, TagResource, UpdateTrigger — already filed) or OWNED by 20261127T091917Z-devops-agent-9-net-new-causes-non-uuid.md; the three cloudformation__devops-agent checks are OWNED by 20261109T130414Z-cloudformation-devops-agent-3-net-new-causes-aws.md. This cluster is the remainder.

Cause 1 — both checks:
expected: CreateAsset(agentSpaceId=<space>, assetType='skill', metadata={'name': ..., 'description': ..., 'agent_types': ['GENERIC']}, content={'file': {'path': 'SKILL.md', 'body': {'text': ...}}}) -> 201 whose asset.assetId fully matches ^ki-[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$.
actual: 201 with an assetId lacking the 'ki-' prefix (bare canonical hyphenated UUID text), so the check raises:
  File "check_devops_agent_asset_version_history_follows_content_edits_and_empties_on_delete.py", line 83, in run
    assert ASSET_ID.fullmatch(asset_id), "CreateAsset returned an assetId not shaped ki-<uuid>"
  AssertionError: CreateAsset returned an assetId not shaped ki-<uuid>
and identically at line 76 of check_devops_agent_create_asset_file_on_occupied_skill_path_rejected.py. Both checks had already passed their CreateAgentSpace agentSpaceId UUID assertion in this run, so the agent-space id defect is no longer what stops them — the asset id form is. The 'ki-' prefix and the lowercase-UUID body are the fixed requirement; the specific hex digits of a run are not.

## Steps to Reproduce
Boot the emulator from this checkout and replay the two devops-agent checks listed in trace_ids. Directly:
1. CreateAgentSpace(name=<unique>, tags={'sim2real': 'asset-versions'}) and take agentSpace.agentSpaceId.
2. CreateAsset(agentSpaceId=<that id>, assetType='skill', metadata={'name': 'versioned-skill', 'description': '...', 'agent_types': ['GENERIC']}, content={'file': {'path': 'SKILL.md', 'body': {'text': 'draft one'}}}).
3. Inspect the 201 body's asset.assetId: it is bare UUID text and does not match ^ki-[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$ — AWS returns the same id with the literal 'ki-' prefix. Any CreateAsset call reproduces it.
