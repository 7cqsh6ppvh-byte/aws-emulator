Issue-Severity: MEDIUM
Issue-Gap-Class: pagination
Issue-Commit: eb0e57278aff1e9d4d65bb616d1670c4dcbffccf

# One pagination-cursor tag is shared by all three listings, so a nextToken issued by ListClusters is read as a start key in the snapshots map and silently empties the page

_Filed: 2026-11-29T07:02:29Z_
_Operation: ListClusterSnapshots | Class: pagination_

> _Note: this issue was identified against the code base at commit `eb0e57278aff1e9d4d65bb616d1670c4dcbffccf`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

All three paginated operations encode and decode their cursor through the same `state::encode_page_token` / `state::decode_page_token` pair, which stamps and strips ONE tag (`"docdb-elastic/clusters#"`) regardless of which listing issued the token and which collection it is about. The token carries a store key and nothing that says which map that key belongs to.

So a cursor handed out by `ListClusters` (a `clusterArn`) decodes successfully inside `ListClusterSnapshots` and is used as the inclusive lower bound of a walk over `snapshots`, whose keys are snapshot ARNs. Snapshot ARNs sort BELOW cluster ARNs of the same account and region (`...:cluster-snapshot/` vs `...:cluster/`, and `'-'` = 0x2D < `'/'` = 0x2F), so the range is empty: the call answers HTTP 200 with an empty `snapshots` list and no `nextToken`, reporting "there are no snapshots" for a store full of them, instead of refusing a cursor that listing never issued. The mirror case is as wrong in the other direction: a `ListClusterSnapshots` cursor fed to `ListClusters` lands below every cluster ARN and re-serves the FIRST page, so a caller that crosses the two walks gets duplicates. `ListPendingMaintenanceActions` shares the same tag and the same exposure.

The handlers each state that they refuse a cursor they did not issue, and the shared tag's own doc states that is what the tag is for; a cursor from a sibling listing defeats both and is read as the "arbitrary start key" the tag was supposed to prevent.

## Evidence

The one tag and the pair that use it — src/state.rs:619-636:
```
/// The tag this service stamps on every pagination cursor it issues, so a token it
/// did not issue is rejected rather than read as an arbitrary start key.
const PAGE_TOKEN_TAG: &str = "docdb-elastic/clusters#";
...
pub fn encode_page_token(next_key: &str) -> String {
    ::hex::encode(format!("{PAGE_TOKEN_TAG}{next_key}").as_bytes())
}
...
pub fn decode_page_token(token: &str) -> Option<String> {
    let decoded = String::from_utf8(::hex::decode(token).ok()?).ok()?;
    decoded.strip_prefix(PAGE_TOKEN_TAG).map(str::to_string)
}
```

Issued over cluster ARNs — src/ops/list_clusters.rs:185-191:
```
        for (cluster_arn, record) in guard
            .clusters
            .range_mut((first, std::ops::Bound::Unbounded))
        {
            if clusters.len() == page_size {
                next_token = Some(state::encode_page_token(cluster_arn));
```

Accepted, undistinguished, as a start key over snapshot ARNs — src/ops/list_cluster_snapshots.rs:180-205:
```
        // The cursor names the key the next page starts at. A token this service did
        // not issue is a bad request, not an empty page.
        let start = match input.next_token.as_deref() {
            None => None,
            Some(token) => Some(state::decode_page_token(token).ok_or_else(|| { ... })?),
        };
...
        for (snapshot_arn, record) in guard
            .snapshots
            .range_mut((first, std::ops::Bound::Unbounded))
```
and the same decode in src/ops/list_pending_maintenance_actions.rs:157-169.

Test coverage: only unparseable strings are exercised — tests/all/cluster_lifecycle.rs:652-665 (`["not-a-token", "zzzz", "0"]`), tests/all/cluster_snapshot_listing.rs:520-531, tests/all/maintenance_and_restore.rs:562-576 — so no test pins the cross-listing case either way.

## Steps to Reproduce

1. CreateCluster twice (names 'alpha', 'bravo') and CreateClusterSnapshot once against each cluster, so the store holds 2 clusters and 2 snapshots in one region/account.
2. GET /clusters?maxResults=1 -> 200 with one cluster and a `nextToken` T (T decodes to the second cluster's ARN).
3. GET /cluster-snapshots?nextToken=T -> expected a refusal of a cursor this listing never issued (the handler's own comment: "A token this service did not issue is a bad request, not an empty page"); actual: HTTP 200 with `snapshots: []` and no nextToken, i.e. both stored snapshots are silently dropped.
4. Mirror: GET /cluster-snapshots?maxResults=20 -> take its nextToken S (a snapshot ARN) and call GET /clusters?nextToken=S -> actual: the first page of clusters again, so a caller walking with S never advances.
