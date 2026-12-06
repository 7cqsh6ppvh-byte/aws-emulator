Issue-Severity: MEDIUM
Issue-Gap-Class: pagination
Issue-Commit: 4154081471189cc3eb026b30e9d9d82b492f5fb9

# The database walk is paged by OFFSET over a sequence re-swept from the live Amazon RDS inventory, so a resumed page silently skips a database when an earlier one is deleted between pages

_Filed: 2026-12-02T02:08:41Z_
_Operation: GetRDSDatabaseRecommendations | Class: pagination_

> _Note: this issue was identified against the code base at commit `4154081471189cc3eb026b30e9d9d82b492f5fb9`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`GetRDSDatabaseRecommendations` re-derives its whole selection on every call — `crate::state::analysed_databases` sweeps the account's live Amazon RDS inventory, in DB instance identifier order, on each request — and then pages that freshly built sequence with `crate::state::offset_page`, i.e. by POSITION. A `nextToken` therefore names "skip N items of whatever sequence the next call builds".

When the inventory changes between two pages of one walk, the positions shift and the walk drops (or repeats) a database that existed at both calls. With DB instances a, b, c, d and maxResults=2: page 1 reports [a, b] and hands out offset 2; if `a` is then deleted in Amazon RDS, the next call re-sweeps [b, c, d] and offset 2 reports [d] — `c` is never reported, although it was present for the whole walk and the walk ends with no token, telling the caller it saw everything. A DB instance created with a smaller identifier mid-walk makes the same walk report one database twice.

The three sibling readers of this crate whose selection is swept live from ANOTHER service's inventory the same way — EC2 instances, EBS volumes, Lambda function versions — all page by a BOUNDARY identifier instead, resuming at exactly the resource the token named, precisely so a changed sequence cannot shift the walk; their own comments state that rationale. This reader skips the mechanism the crate already has for that case.

## Evidence

The selection is re-swept live on every call — src/state/rds_inventory.rs:126-129 and :144-182:
```
/// The analysed Amazon Aurora and RDS databases of one account at the endpoint of `region`,
/// in the order a reader reports and pages them: the rows the findings catalog holds for the
/// account, then one row per DB instance of its Amazon RDS inventory the catalog holds none
/// for, in DB instance identifier order.
...
    let (Some(inventory), Some(observations)) = (
        rds::state::service_state(engine),
```
and the handler pages that sequence by position — src/ops/get_rds_database_recommendations.rs:353-389:
```
        let analysed = crate::state::analysed_databases(
            &*self.engine, store, &region, &account_id, crate::state::now_secs(),
        );
        ...
        let Some((page, next_token)) =
            crate::state::offset_page(selected, offset, page_size, selection_fingerprint)
```
`offset_page` is explicitly positional — src/state.rs:2476-2479 and :2491-2504:
```
/// The tail every offset-paged reader of this service ends with, stated once: the page is the
/// `page_size` items of the selected sequence that follow `offset`
...
    let mut page: Vec<T> = selected.into_iter().skip(offset).take(page_size.saturating_add(1))
```
The sibling live-inventory readers resume at the resource itself — src/ops/get_ebs_volume_recommendations.rs:336-349:
```
        // One page, resuming at the volume a `nextToken` named ... A token whose volume the
        // selected sequence no longer holds — the analysis moved on — names no boundary of
        // THIS result set, so it is refused rather than answered with an empty final page ...
        let Some((volume_recommendations, next_token)) = crate::state::boundary_page(
```
same in src/ops/get_ec2_instance_recommendations.rs:343-356 and src/ops/get_lambda_function_recommendations.rs:353-366, over `analysed_volumes` / `analysed_instances` / `analysed_functions`, which sweep the EC2 and Lambda inventories exactly as `analysed_databases` sweeps the RDS one.

Test coverage: tests/all/rds_database_recommendations.rs and tests/all/shared_paging_rules.rs exercise paging over a STATIC inventory only — no test changes the RDS inventory between two pages of one walk, so nothing pins the current offset behaviour.

## Steps to Reproduce

1. Start the emulator, call ComputeOptimizer UpdateEnrollmentStatus with status=Active and let the analysis delay elapse.
2. In Amazon RDS, create four `available` DB instances whose identifiers sort as a < b < c < d, each with CloudWatch utilization published in the look-back window, so GetRDSDatabaseRecommendations reports all four.
3. Call GetRDSDatabaseRecommendations with maxResults=2: the answer carries the recommendations for a and b plus a nextToken (cursor offset 2).
4. Call RDS DeleteDBInstance for a.
5. Call GetRDSDatabaseRecommendations again with maxResults=2 and that nextToken: the answer carries d alone and no nextToken, so c — present throughout the walk — is never reported and the caller is told the walk is complete.
6. Repeat with a DB instance created mid-walk whose identifier sorts before b: the resumed page reports b twice.
