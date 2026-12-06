Issue-Source: trace-sweep-divergence
Issue-Trace: outposts-site-lifecycle
Issue-Step: task#4
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: outposts-site-lifecycle
Issue-Shape-Id: com.amazonaws.outposts#OutpostsOlafService
Issue-Key: outposts|UpdateSite|2xx->2xx|$.Site.Tags.resourceArn
Issue-Commit: 1765dfd6976b05bde8676dd49b98105a38ce9d14

# outposts UpdateSite answers a Site whose Tags map has lost the site's tags

> _Note: this issue was identified against the code base at commit `1765dfd6976b05bde8676dd49b98105a38ce9d14`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateSite

## Description
1 net-new root cause: the `Site` that a successful `UpdateSite` projects into its 200 response does not report the tags the site carries, so a partial update of a site reads back as if the site had been untagged.

Cause 1 of 1: UpdateSite's Site projection drops the site's tag map (fixture outposts-site-lifecycle, step task#4).

AWS: Smithy `UpdateSite` (PATCH /sites/{SiteId}, success 200) -> `UpdateSiteOutput{Site: Site}`; its input members are `SiteId` (@required, @httpLabel), `Name`, `Description`, `Notes` and NOTHING else, so the operation cannot change tags. `Site$Tags` is a `TagMap` documented "The site tags." (smithy_query shape=Site), and tags are written by `TagResource` (POST /tags/{ResourceArn}) / removed by `UntagResource`. A site's tags are therefore part of the site, and every projection of the site — including the one a partial update answers — reports the site's whole tag map, unchanged by the update. Recorded behavior confirms it: the recorded step answers 200 with `Site.Tags` still holding the entry the site was tagged with earlier in the fixture. In that entry the KEY is fixed text supplied by the earlier tagging call (recorded key `resourceArn`) and the VALUE is the value supplied with it — in this fixture the site's own ARN, i.e. the template `arn:aws:<partition>:outposts:<region>:<accountId>:site/<siteId>` filled from the endpoint's partition/Region/account and the minted site id. The requirement is that the key/value pair the caller applied is reported; the literal ARN string of any one recording (e.g. the run-specific `.../site/os-a612ee1209973631d`) is a generated value and not part of the contract.

Emulator: HTTP 200 with the same `Site`, but the tag entry is absent from the answered map — the replay reports `$.Site.Tags.resourceArn: missing (expected the site's own ARN, got None)`. Every other member of the answered `Site` matched, and no other step of that fixture diverged, so the divergence is confined to the tag map this operation projects.

Why: a client that annotates a site and then renames it (or edits its description/notes) sees the returned `Site` come back with no tags, although `UpdateSite` has no tag input and cannot have removed them. Tag-driven bookkeeping that reads the updated `Site` back — cost-allocation keys, inventory selection by tag, "tag then update" provisioning scripts, assertions on `Site.Tags` after an update — silently loses state, and a round-trip through `UpdateSite` looks like an untag the caller never requested.

Fix: the `UpdateSite` handler's `Site` projection together with the site tag state it reads — services/service-com-amazonaws-outposts-outpostsolafservice/src/ops/update_site.rs (the handler resolves the record with `store.site_mut(&region, &site_id)`, applies name/description/notes with `crate::state::apply`, and answers `record.site.clone()`) and the site arm of the store's tag map, services/service-com-amazonaws-outposts-outpostsolafservice/src/state/store.rs (`tags`/`tags_mut`, `SITE_RESOURCE_TYPE => self.site_mut(...)?.site.tags`), which services/service-com-amazonaws-outposts-outpostsolafservice/src/ops/tag_resource.rs writes through. Hypothesis: by the time `UpdateSite` resolves the site, the stored `Site` it projects no longer carries the tag the fixture applied — the tagging write and this operation's lookup do not land on the same stored record (region/identifier resolution of the ARN form vs the bare id), or a step between them replaces the stored `Site` projection without carrying its tag map over. `GetSite` builds its answer the same way (src/ops/get_site.rs, `record.site.clone()`), so whatever loses the map loses it for every later read of that site too. The requirement either way: the `Site` answered by `UpdateSite` reports every tag the site holds, as a present map (empty when it holds none), and an update never drops one.

Traces: outposts-site-lifecycle#task#4.

Not covered by anything open: the only open outposts issues are 20261204T102414Z (ListCatalogItems' hardware catalog), 20261028T213649Z (UpdateOutpost/DeleteOutpost capacity-task gating) and the s3outposts/cloudformation ones — all other operations. This exact cause was previously bundled as cause 1 of the now-RESOLVED issue 20261122T134654Z-outposts-response-projections-diverge-createoutpost-availability-zone-identity (and earlier 20261111T141239Z); that bundle's other cause (CreateOutpost AvailabilityZoneId) no longer diverges while this one still does, so the bundle was closed with this cause unfixed. A resolved issue does not cover a live divergence, hence this net-new filing.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout: emulator up, 17 fixtures, 114 steps, 111 passed, 3 mismatched, score 97.4%. Two of the three clusters are owned by the open issue 20261204T102414Z (ListCatalogItems); this is the one unowned cluster.

Fixture outposts-site-lifecycle, step task#4, operation UpdateSite, verdict mismatch:
  expected_status 200, actual_status 200
  divergence_key: outposts|UpdateSite|status=200->200|keys=$.Site.Tags.resourceArn
  detail: $.Site.Tags.resourceArn: missing (expected 'arn:aws:outposts:us-west-2:000000000000:site/os-a612ee1209973631d', got None)
The expected value is the site's own ARN as supplied to the earlier tagging call in that fixture — its fixed text is the ARN template arn:aws:<partition>:outposts:<region>:<accountId>:site/<siteId>, and the partition/Region/account/site-id in it are per-environment values, so the requirement is the PRESENCE of the key with the value as supplied, not that literal string. No other key of $.Site diverged, and no other step of outposts-site-lifecycle diverged.

Model evidence: smithy_query(query="operation", operation="UpdateSite") — input {SiteId (required, httpLabel), Name, Description, Notes}, output {Site: Site}, http {method PATCH, uri /sites/{SiteId}, code 200}; no tag member in the input. smithy_query(query="shape", shape="Site") — member Tags -> TagMap, doc "The site tags.". smithy_query(query="operation", operation="TagResource") — POST /tags/{ResourceArn} with required Tags: TagMap, the only way a site's tags are written.

Code read: src/ops/update_site.rs lines 183-193 (site_mut, apply(name/description/notes), answer record.site.clone()); src/ops/get_site.rs lines 175-181 (same projection); src/state/store.rs tags/tags_mut (site arm -> record.site.tags); src/ops/tag_resource.rs lines 166-202 (tags.extend(input.tags)); src/state.rs tags_member (a tagless resource is an empty map, never an absent member).

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the wire corpus simparity-wire-aws-v1.
2. Representative: fixture outposts-site-lifecycle, step task#4. The fixture creates a site (POST /sites), applies a tag to the returned site ARN with TagResource (POST /tags/{ResourceArn}, Tags carrying one key/value), and then updates the site with PATCH /sites/{SiteId} carrying a changed Name/Description/Notes.
3. Compare the 200 response of that PATCH against the recording: the emulator answers Site.Tags without the tag that was applied ($.Site.Tags.resourceArn missing), while AWS answers 200 with Site.Tags containing it, key and value exactly as supplied.
4. Follow-up that isolates the state from the projection: after the PATCH, call ListTagsForResource on the same site ARN and GetSite on the same SiteId. If those report the tag, UpdateSite's response projection is dropping it; if they do not, the tagging write and the update's record lookup are not landing on the same stored site record.
