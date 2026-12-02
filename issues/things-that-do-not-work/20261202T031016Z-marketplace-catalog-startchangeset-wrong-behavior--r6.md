Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 6dd0c0d768f680769d9032195b9042a4078852ac

# A later change's DeliveryOptions list REPLACES the entity's stored list, although the assessment path's own rule is that a product's delivery options accumulate across applied changes

_Filed: 2026-12-02T03:10:16Z_
_Operation: StartChangeSet | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `6dd0c0d768f680769d9032195b9042a4078852ac`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

Two places in this crate state opposite rules for the one stored member `DeliveryOptions`, and the write path implements only one of them.

`apply_changes` merges a change's details into the entity one TOP-LEVEL member at a time (`held.insert(key, value)`), so a change that carries `DeliveryOptions` overwrites whatever list the entity had accumulated. `applied_details_growth` documents exactly that ("a change carrying DELIVERY_OPTIONS_DETAIL_MEMBER replaces the list the merge held") and the length budget is computed on that basis.

`current_delivery_option` — the helper `StartAssessment` reads an entity's delivery form through — states the opposite as its premise: "A product's delivery options accumulate in its details under [DELIVERY_OPTIONS_DETAIL_MEMBER], in the order the changes that submitted them were applied", and concludes from it that an assessment of the ENTITY evaluates "the LAST option its details carry, the one it delivers now". With the replace semantics the code actually has, that premise is false: the options of every earlier applied change set are gone, so the "accumulated, in application order" list the helper reasons about never exists.

The observable loss: an entity that got delivery option A from one change set and option B from a second carries only B. `DescribeEntity`/`BatchDescribeEntities` stop reporting option A (no change ever removed it), while the assessment this catalog recorded for A survives in the assessment store and is still selectable by `ListAssessments`'s `AMISecurityFilters.DeliveryOptionId` — a reported delivery-option id that the entity no longer carries anywhere. One of the two rules has to go; as written, the one the assessment path depends on is the one the store does not keep.

## Evidence

SIDE 1 — the write path replaces the member. services/service-com-amazonaws-marketplacecatalog-awsmpseymour/src/state.rs:2622-2626 (inside `apply_changes`):
```
                    if let Value::Object(held) = &mut entry.details {
                        for (key, value) in members {
                            held.insert(key, value);
                        }
                    }
```
`members` is the change's own details object, so `held["DeliveryOptions"]` becomes that change's list. The same reading is written out at src/state.rs:3686-3689:
```
/// Measured on the MERGED details rather than on one change's own, because a
/// change carrying [`DELIVERY_OPTIONS_DETAIL_MEMBER`] replaces the list the
/// merge held: what still needs ids is whatever the merge carries at that
/// point, and an option already holding an id grows by nothing.
```

SIDE 2 — the assessment path's rule, which that write breaks. services/service-com-amazonaws-marketplacecatalog-awsmpseymour/src/state/assessment_controls.rs:197-209:
```
/// The delivery option an entity currently delivers, as an assessment of that
/// entity reads it: the id the catalog assigned it, if it carries one, and the
/// members a framework's controls read.
///
/// A product's delivery options accumulate in its details under
/// [`DELIVERY_OPTIONS_DETAIL_MEMBER`], in the order the changes that submitted
/// them were applied, and `FrameworkSummary` names ONE delivery option as the
/// one an assessment evaluated — so an assessment of the ENTITY evaluates the
/// LAST option its details carry, the one it delivers now.
```
That is the helper `StartAssessment` reads the assessed option through: src/ops/start_assessment.rs:388-389:
```
        let (delivery_option_id, submitted) =
            crate::state::current_delivery_option(&entity.details);
```

The two cannot both hold: under the write at state.rs:2622-2626 the entity's details never carry the options of more than the last change that submitted the member, so there is no "order the changes that submitted them were applied" to read a last option from.

TEST COVERAGE — nothing pins the multi-change-set case: tests/all/assessment_production.rs exercises delivery options submitted by ONE change (it compares a caller-supplied id beside an assigned one), and the delivery-option suites assert on the options of the change just applied, so no existing assertion states that an earlier change set's option is meant to disappear.

## Steps to Reproduce

1. POST /StartChangeSet {"Catalog":"AWSMarketplace","ChangeSet":[{"ChangeType":"CreateProduct","Entity":{"Type":"AmiProduct@1.0"},"DetailsDocument":{"ProductTitle":"p","DeliveryOptions":[{"Details":{"AmiDeliveryOptionDetails":{"AmiSource":{"AmiId":"ami-0aaaaaaaaaaaaaaaa","AccessRoleArn":"arn:aws:iam::123456789012:role/MarketplaceScan","UserName":"ec2-user"},"SecurityGroups":[{"IpRanges":["10.0.0.0/16"]}],"UsageInstructions":"launch A"}}}]}}]} and wait for it to SUCCEED.
2. GET /DescribeEntity?catalog=AWSMarketplace&entityId=<entity id> — Details carries DeliveryOptions with one option, id do-000000000001; POST /ListAssessments {"Catalog":"AWSMarketplace"} reports its assessment with FrameworkSummary.AMISecuritySummary.DeliveryOptionId = "do-000000000001".
3. POST /StartChangeSet again against the SAME entity (Entity.Identifier = <entity id>, a different ChangeType) with DetailsDocument {"DeliveryOptions":[{"Details":{"AmiDeliveryOptionDetails":{"AmiSource":{"AmiId":"ami-0bbbbbbbbbbbbbbbb","AccessRoleArn":"arn:aws:iam::123456789012:role/MarketplaceScan","UserName":"ec2-user"},"SecurityGroups":[{"IpRanges":["10.0.0.0/16"]}],"UsageInstructions":"launch B"}}}]} and wait for it to SUCCEED.
4. GET /DescribeEntity for the same entity: Details.DeliveryOptions now holds ONLY the second option (do-000000000002). Option do-000000000001 is gone from the entity although no change removed it — the "delivery options accumulate ... in the order the changes that submitted them were applied" premise of current_delivery_option (state/assessment_controls.rs:201-203) does not hold.
5. POST /ListAssessments {"Catalog":"AWSMarketplace","FrameworkFilters":{"AMISecurityFilters":{"DeliveryOptionId":"do-000000000001"}}} — the assessment of the vanished option is still reported, so the catalog reports a delivery-option id for an option its entity no longer carries.
6. POST /StartAssessment {"Catalog":"AWSMarketplace","FrameworkId":"AMISecurity","EntityId":"<entity id>"} — the option assessed is the only one left (do-000000000002); under the accumulate rule the helper states, the entity would have carried both and the last of them would have been read from the accumulated list.
