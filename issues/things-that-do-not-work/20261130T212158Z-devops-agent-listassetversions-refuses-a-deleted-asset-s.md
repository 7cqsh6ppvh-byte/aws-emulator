Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: devops-agent.asset-version-history-follows-content-edits-and-empties-on-delete
Issue-Shape-Id: com.amazonaws.devopsagent#DevOpsAgent
Issue-Key: devops-agent|ListAssetVersions|ResourceNotFoundException
Issue-Commit: 9b44e77f8255e073cc5e5f10f4a36b3367bae05e

# devops-agent ListAssetVersions refuses a deleted asset's history with 404 ResourceNotFoundException instead of answering 200 with an empty version list

> _Note: this issue was identified against the code base at commit `9b44e77f8255e073cc5e5f10f4a36b3367bae05e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListAssetVersions

## Description
One net-new root cause the behavioral suite found in the devops-agent emulator (the three cloudformation__devops-agent checks are OWNED by 20261109T130414Z-cloudformation-devops-agent-3-net-new-causes-aws.md and the other devops-agent failures are either OWNED by 20261127T091917Z-devops-agent-9-net-new-causes-non-uuid.md or ALREADY FILED against unimplemented List*/Tag/UpdateTrigger stubs, so they are excluded here).

=== Cause 1 of 1: a deleted asset's version listing is refused 404 instead of listing empty ===
AWS: Smithy: ListAssetVersions, GET /asset/agent-space/{agentSpaceId}/assets/{assetId}/versions, success 200, output ListAssetVersionsResponse{items: AssetVersionMetadataList (required), nextToken (optional)}; ResourceNotFoundException (404) is a modeled error of the operation. The model does not state what a listing answers once the asset is deleted — recorded behavior only: after DeleteAsset succeeds, the asset's reads are refused 404 ResourceNotFoundException with the message 'Asset not found: <assetId>' (fixed text 'Asset not found: ' plus the assetId taken from the request) — this holds for GetAsset and for UpdateAssetFile on that asset — while ListAssetVersions on the same agentSpaceId/assetId still answers HTTP 200 with items == [] and NO nextToken: the history empties rather than becoming unreachable.
Emulator: DeleteAsset removes the whole asset record from the space's asset map, so the version listing's asset lookup misses and the call is refused 404 ResourceNotFoundException with message 'Asset not found: ' + the assetId from the request (the replay shows 'An error occurred (ResourceNotFoundException) when calling the ListAssetVersions operation: Asset not found: ki-<uuid>'; the id is just this run's asset). The same call for the live asset answers 200 and pages [1], [2], [3] correctly, so the divergence is confined to the post-delete listing.
Why: a client that enumerates an asset's revisions after deleting it — cleanup verification, audit/history views, a reconciler that expects an empty history to mean 'fully removed' — gets a hard 404 ClientError where AWS hands it an empty page, so it either raises or has to special-case a not-found as success; the status (404 vs 200) and the presence of a modeled error where AWS returns a well-formed empty result are both part of the contract.
Fix: the ListAssetVersions handler's asset lookup, together with how DeleteAsset retires the record in the service state: a version listing addressed to an assetId the reachable agent space no longer holds must answer 200 with items: [] and no nextToken, while the asset reads (GetAsset, GetAssetContent, UpdateAssetFile) keep refusing 404 'Asset not found: <assetId>'. Note the open issue 20261127T212020Z-devops-agent-delete-operations-refuse-live-resources-and.md does not cover this: it concerns deletes refusing live resources and deleted resources staying READABLE, whereas here the deleted asset is correctly unreadable but its version listing must still answer. The check's replay key previously sat with Cause 1 (non-UUID agentSpaceId) of 20261127T091917Z-devops-agent-9-net-new-causes-non-uuid.md; the check now gets past that assertion (the space id is a UUID and the asset id is ki-<uuid>) and fails on this listing instead, so this is net-new work.
Traces: devops-agent.asset-version-history-follows-content-edits-and-empties-on-delete.

## Evidence
Suite: 17/58 passed; devops-agent 17/55 with 38 failures (all others OWNED or ALREADY FILED).

Check devops-agent.asset-version-history-follows-content-edits-and-empties-on-delete ([error]):
  botocore.errorfactory.ResourceNotFoundException: An error occurred (ResourceNotFoundException) when calling the ListAssetVersions operation: Asset not found: ki-cd1f8881-5bbc-49bb-916f-779b659d79ac

Expected (recorded AWS): after agent.delete_asset(agentSpaceId=<space>, assetId=<asset>), the check's final step
  after = agent.list_asset_versions(agentSpaceId=<space>, assetId=<asset>)
  assert after['items'] == []          # a deleted asset still lists versions ...
  assert not after.get('nextToken')    # an empty history carried a nextToken ...
answers HTTP 200 with {'items': []} and no nextToken. The immediately preceding steps of the same check — GetAsset and UpdateAssetFile on the deleted asset — are expected to be, and are, refused 404 ResourceNotFoundException 'Asset not found: <asset-id>'.

Actual (emulator): the listing is refused 404 ResourceNotFoundException 'Asset not found: <assetId>'. Code path: services/service-com-amazonaws-devopsagent-devopsagent/src/ops/delete_asset.rs:169 removes the record (`space.assets.remove(&input.asset_id)`), and services/service-com-amazonaws-devopsagent-devopsagent/src/ops/list_asset_versions.rs:205-209 turns the resulting miss into ResourceNotFoundException{message: crate::state::asset_not_found_message(&input.asset_id)} (state.rs:543, format!("Asset not found: {asset_id}")). The message's fixed text is 'Asset not found: ' and its only variable part is the assetId from the request; the 'ki-cd1f8881-…' value above is this run's generated id, not part of the requirement.

## Steps to Reproduce
1. Boot the emulator and replay devops-agent.asset-version-history-follows-content-edits-and-empties-on-delete.
2. Manually: CreateAgentSpace(name=<unique>) -> agentSpaceId; CreateAsset(agentSpaceId, assetType='skill', metadata={'name': 'versioned-skill', 'description': ..., 'agent_types': ['GENERIC']}, content={'file': {'path': 'SKILL.md', 'body': {'text': 'draft one'}}}) -> assetId (version 1).
3. UpdateAssetFile(agentSpaceId, assetId, path='SKILL.md', content={'text': 'draft two'}) -> version 2; UpdateAsset(agentSpaceId, assetId, content={'file': {'path': 'SKILL.md', 'body': {'text': 'draft three'}}}) -> version 3. ListAssetVersions(maxResults=1) pages through [1, 2, 3] — correct.
4. DeleteAsset(agentSpaceId, assetId).
5. GetAsset(agentSpaceId, assetId) and UpdateAssetFile(agentSpaceId, assetId, path='SKILL.md', content={'text': 'draft four'}) -> both 404 ResourceNotFoundException 'Asset not found: <assetId>' (correct).
6. ListAssetVersions(agentSpaceId, assetId) -> observed 404 ResourceNotFoundException 'Asset not found: <assetId>'; expected HTTP 200 with {'items': []} and no nextToken.
