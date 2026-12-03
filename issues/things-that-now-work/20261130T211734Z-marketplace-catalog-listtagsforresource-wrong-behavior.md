Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: a4a6eb10b292ba0da3998f7b5c1e1ff6b3067718

# ListTagsForResource answers the stored ARN in a ResourceARN member bounded at 255, although the region bound that gates ARN minting is derived from ARN's 2048 — so the service reports (and then refuses) an ARN longer than the member allows

_Filed: 2026-11-30T21:17:34Z_
_Operation: ListTagsForResource | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `a4a6eb10b292ba0da3998f7b5c1e1ff6b3067718`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`ListTagsForResource` answers `ResourceArn` from the record the ARN resolved to (`stored_resource_arn`), and that stored ARN is minted with the region of the request's own SigV4 credential scope. The only bound on that region is `is_arn_region`, whose maximum `ARN_REGION_MAX` is computed from `ARN_MAX` = 2048 — the `@length` of the `ARN` shape — on the documented premise that `ARN` is "the shape every member carrying one of the ARNs minted here targets".

That premise is false inside this same crate: `ListTagsForResourceResponse$ResourceArn` carries exactly one of those minted ARNs and targets `ResourceARN`, which is `@length(min: 1, max: 255)` — a bound the crate itself already knows and enforces, as `RESOURCE_ARN_MAX` on the INPUT side of the very same operation.

Consequence: a request signed for a region of ~177 characters or more (well inside the ~1483 `is_arn_region` admits) makes `StartChangeSet` mint and store an entity ARN longer than 255 characters. `ListTagsForResource` addressed with a short, equivalent ARN (the region is deliberately not part of what identifies a resource) then answers that over-long ARN in a 255-character member. The same minted ARN cannot be sent back in: `check_resource_arn` -> `is_resource_arn` refuses anything past `RESOURCE_ARN_MAX`, so `ListTagsForResource`, `TagResource`, `UntagResource`, `GetResourcePolicy`, `PutResourcePolicy` and `DeleteResourcePolicy` all answer 422 for the ARN this service minted for the resource — while the assessment surface deliberately pins the opposite property for its own minted ARN ("`AssessmentIdentifier` accepts back: it resolves to the same id, in every region").

## Evidence

THE PREMISE, stated in the crate — `src/state/arns.rs:524-526`:
```
/// How long an ARN this service reports may be: the `@length(min: 1, max: 2048)`
/// of `ARN`, the shape every member carrying one of the ARNs minted here targets
/// (`smithy_query(query="shape", shape="ARN")`).
const ARN_MAX: usize = 2048;
```
and the region bound derived from it, `src/state/arns.rs:536-547`:
```
const ARN_REGION_MAX: usize = ARN_MAX
    - ("arn:aws:".len()
        + ARN_NAMESPACE.len()
        ...
        + ENTITY_MEMBER_MAX);
```
with `src/state/arns.rs:559-562`:
```
/// A member whose boundary validation this service replaces with a predicate of
/// its own is still bounded by it, length included ([`ENTITY_MEMBER_MAX`]); the
/// region reaches no boundary validator at all, so this predicate is what keeps
/// it inside the shape every ARN built from it is reported in.
```

THE COUNTEREXAMPLE IN THE SAME CRATE — `src/ops/list_tags_for_resource.rs:185-188`:
```
        Ok(ListTagsForResourceOutput {
            // The ARN the stored record carries, not the one the request was
            // written with.
            resource_arn: Some(arn.to_string()),
```
and that member's shape, which the crate's own generated surface records — `OPERATIONS.md:104`:
```
- **Output:** `ResourceArn` (string, len 1..255, pattern ^arn:[\w+=/,.@-]+:aws-marketplace:[\w+=/,.@-]*:[0-9]+:[\w+=,.@-]+(/[\w+=,.@-]+)*$), `Tags` (list<Tag>, len 1..200)
```
The crate already holds the INPUT side of the same operation to that 255 — `src/state/arns.rs:327-329`:
```
/// How long a resource ARN may be: the modelled `ResourceARN`
/// `@length(min: 1, max: 255)`, which [`RESOURCE_ARN_PATTERN`] does not state.
const RESOURCE_ARN_MAX: usize = 255;
```
enforced at `src/state/arns.rs:343-345` (`is_resource_arn`) and reached by `check_resource_arn` at `src/state/arns.rs:494-498`, which is what `src/ops/list_tags_for_resource.rs:161-167` calls. So the one ARN the service mints for the resource is refused 422 by the operation that reports it.

THE REGION IS NOT PART OF IDENTITY, so a short ARN reaches the long record — `src/state/arns.rs:277-280` (`CatalogResource::policy_key` doc) and `src/state.rs:2327-2333` (`stored_resource_arn`, which matches on type and id only):
```
            CatalogResource::Entity { entity_type, id } => self
                .entities
                .get(id)
                .filter(|held| &held.entity_type == entity_type)
                .map(|held| held.arn.as_str()),
```

TEST COVERAGE — the existing test states the rule that is broken and checks it only on the three `ARN`-shaped members, never on `ListTagsForResourceResponse$ResourceArn`. `tests/all/minted_arn_regions.rs:9-14`:
```
//! The rule under test: a value this service mints into an answered member satisfies the
//! constraint of the shape that member targets, so the one caller-chosen field of a
//! minted ARN — the region of the request's SigV4 credential scope, which no boundary
//! validator sees — names the ARN only when `ARN`'s `^[a-zA-Z0-9:*/-]+$` and its
//! `@length(max: 2048)` admit it in that field
```
and `tests/all/minted_arn_regions.rs:44-50`:
```
const REGION_LIMIT: usize = 2048 - 564;
```
with the row at `tests/all/minted_arn_regions.rs:284-288` asserting a region of `REGION_LIMIT` ('a' x 1484) is carried into the minted ARNs. Grepping that file for `ListTagsForResource` / `/ResourceArn` returns nothing — every `check_arn` call reads `/ChangeSetArn`, `/EntityArn`, `/AssessmentArn` or `/EntityDetails/<id>/EntityArn` (lines 316-526). The contrary property IS pinned for the assessment identifier, `tests/all/assessments.rs:1210`: "`AssessmentIdentifier` accepts back: it resolves to the same id, in every region".

## Steps to Reproduce

1. Start the emulator with this service registered.
2. POST /StartChangeSet {"Catalog":"AWSMarketplace","ChangeSet":[{"ChangeType":"CreateProduct","Entity":{"Type":"AmiProduct@1.0"},"Details":"{\"ProductTitle\":\"p\"}"}]} with an Authorization header whose credential scope region is 200 ASCII letters, e.g. Credential=AKIDEXAMPLE/20260101/<'a' x 200>/aws-marketplace/aws4_request — `is_arn_region` admits it (200 <= ARN_REGION_MAX), so the change set is accepted.
3. Wait out CHANGE_SET_PREPARING + CHANGE_SET_APPLYING, then POST /ListChangeSets {"Catalog":"AWSMarketplace"} and read the created entity id from the change set's EntityIdList.
4. GET /DescribeEntity?catalog=AWSMarketplace&entityId=<that id> — EntityArn is arn:aws:aws-marketplace:<'a' x 200>:000000000000:AWSMarketplace/AmiProduct/<id>, roughly 280 characters.
5. POST /ListTagsForResource {"ResourceArn":"arn:aws:aws-marketplace:us-east-1:000000000000:AWSMarketplace/AmiProduct/<that id>"} (a short, equivalent ARN, which `check_resource_arn` accepts because the region does not identify the resource) — the answer's ResourceArn is the ~280-character stored ARN, past `ResourceARN`'s @length(max: 255) that this member targets.
6. POST /ListTagsForResource {"ResourceArn":"<the ~280-character ARN just reported>"} — refused 422 ValidationException "Requested resource arn '...' is invalid.", so the operation refuses the very ARN it answered and the resource is unaddressable through the ARN the service minted for it.
7. Repeat step 6 against TagResource, UntagResource, GetResourcePolicy, PutResourcePolicy and DeleteResourcePolicy with that ARN — all six refuse it for the same reason (`check_resource_arn`).
