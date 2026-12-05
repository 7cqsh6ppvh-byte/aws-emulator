Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: a4a6eb10b292ba0da3998f7b5c1e1ff6b3067718

# A delivery-option Id submitted in a change's details is reported verbatim in FrameworkSummary$DeliveryOptionId, outside the length and pattern that member's shape declares

_Filed: 2026-11-30T21:17:34Z_
_Operation: DescribeAssessment | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `a4a6eb10b292ba0da3998f7b5c1e1ff6b3067718`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

A change's `DeliveryOptions` entries may carry an `Id` of their own, and `identify_delivery_options` keeps that submitted string verbatim — it only mints an id when the member is absent or an empty string. `record_assessment` then copies that same string onto `AssessmentRecord::delivery_option_id`, and `AssessmentRecord::framework_summary` reports it as `AMISecuritySummary$DeliveryOptionId` / `ContainerSecuritySummary$DeliveryOptionId` on every `DescribeAssessment` and every `ListAssessments` summary. `StartAssessment` reads the same value out of the entity's stored details through `current_delivery_option`.

A change's details are opaque JSON the model declares no shape for, so nothing at the boundary bounds that `Id`; and nowhere in this crate is a submitted delivery-option id held to a form. Both reporting members target `ResourceId`, which is `@length(min: 1, max: 255)` with `@pattern("^[\w\-]+$")`, so a change submitting `"Id": "option one!"`, an id of 300 characters, or a non-ASCII id leaves the catalog answering a `FrameworkSummary` member with a value its own shape forbids.

This contradicts the rule this crate already implements for every OTHER details value the catalog reads out and reports: `details_defects` judges each such member against "the contract the model declares for the `EntitySummary` member that reports that value", and `EntityRecord::summary_text` / `summary_name` / `summary_visibility` additionally suppress a value at report time so that "a value a summary member cannot hold is reported by no projection of this record". The delivery-option id goes through neither side of that rule.

It also makes the record unreachable by the filter the model provides for it: `AMISecurityFilters$DeliveryOptionId` targets the same `ResourceId` shape and is NOT in `ListAssessmentsInput`'s `skip_validation` list, so the boundary refuses any value outside `^[\w\-]+$` — a caller can never send the out-of-contract id back to select the assessment that reports it.

## Evidence

MODEL — the reported member's shape (smithy_query query="shape" shape="AMISecuritySummary,ContainerSecuritySummary,AMISecurityFilters"):
```
"AMISecuritySummary": ... "DeliveryOptionId": {"target":"ResourceId", "length":{"min":1,"max":255}, "pattern":"^[\\w\\-]+$", "doc":"<p>The unique ID of the delivery option that was evaluated.</p>"}
"ContainerSecuritySummary": ... "DeliveryOptionId": {"target":"ResourceId", "length":{"min":1,"max":255}, "pattern":"^[\\w\\-]+$"}
"AMISecurityFilters": ... "DeliveryOptionId": {"target":"ResourceId", "length":{"min":1,"max":255}, "pattern":"^[\\w\\-]+$"}
```

SIDE 1 — the submitted id is kept verbatim, with no form check. `src/state.rs:2662-2672` (`identify_delivery_options`):
```
            if option
                .get(DELIVERY_OPTION_ID_MEMBER)
                .and_then(Value::as_str)
                .is_none_or(str::is_empty)
            {
                let minted = self.mint_delivery_option_id();
                if let Value::Object(members) = option {
                    members.insert(DELIVERY_OPTION_ID_MEMBER.to_string(), Value::String(minted));
                }
            }
            identified.push(option.clone());
```
and its own doc at `src/state.rs:2641-2642`: "An option submitted WITH an id keeps it: the change is updating the option that id names."

It is copied onto the record at `src/state.rs:2703-2706` (`record_assessment`):
```
            delivery_option_id: option
                .get(DELIVERY_OPTION_ID_MEMBER)
                .and_then(Value::as_str)
                .map(str::to_string),
```
the same value is read for a started assessment at `src/state/assessment_controls.rs:217-221` (`current_delivery_option`) and `src/ops/start_assessment.rs:388-389, 409`, and it is reported unchecked at `src/state.rs:1929-1940` (`framework_summary`):
```
    pub fn framework_summary(&self) -> Option<FrameworkSummary> {
        match self.framework.as_str() {
            FRAMEWORK_AMI_SECURITY => Some(FrameworkSummary::AMISecuritySummary(
                AMISecuritySummary {
                    delivery_option_id: self.delivery_option_id.clone(),
                },
```
reached from `src/ops/describe_assessment.rs:276` (`framework_summary: record.framework_summary(),`) and `src/state.rs:1975` (`AssessmentRecord::to_summary`, which `ListAssessments` maps over).

SIDE 2 — the rule this crate states and applies to every other details value it reads out and reports. `src/state.rs:3373-3377` (`details_defects` doc):
```
/// The members of a change's details belong to its change type, which the model
/// declares no shape for, so what the catalog can judge is what it reads — and
/// it reads a member to REPORT it, so the contract each one is judged against is
/// the one the model declares for the `EntitySummary` member that reports that
/// value
```
and the report-time half, `src/state.rs:1533-1536` (`EntityRecord::summary_name` doc):
```
    /// Judged here as well as on the write path, exactly as an entity's
    /// `Visibility` is ([`details_defects`] fails the change set and
    /// [`detail_visibility`] drops the value): a value a summary member cannot
    /// hold is reported by no projection of this record.
```
with `src/state.rs:1563-1571` (`summary_text`) returning `None` for a details value `summary_member_contract` does not admit. Neither path covers `DeliveryOptions[].Id`: grep for `DELIVERY_OPTION_ID_MEMBER` over `src/` shows it read only at `state.rs:2663`, `state.rs:2704`, `state.rs:3693` and `assessment_controls.rs:219`, never judged.

TEST COVERAGE — the only submitted delivery-option id the suite exercises is itself inside the shape's contract, so nothing pins today's behaviour. `tests/all/assessment_production.rs:621`:
```
    let submitted_id = "do-submitted-by-the-caller";
```
(`^[\w\-]+$`, 26 characters). `tests/all/assessment_production.rs:613-616` states the rule the test is for ("an option submitted with an id keeps it"), and there is no row for an id outside `ResourceId`.

## Steps to Reproduce

1. Start the emulator with this service registered.
2. POST /StartChangeSet with {"Catalog":"AWSMarketplace","ChangeSet":[{"ChangeType":"CreateProduct","Entity":{"Type":"AmiProduct@1.0"},"DetailsDocument":{"ProductTitle":"p","DeliveryOptions":[{"Id":"option one!","Details":{"AmiDeliveryOptionDetails":{"AmiSource":{"AmiId":"ami-0abcdef1234567890","AccessRoleArn":"arn:aws:iam::123456789012:role/MarketplaceScan","UserName":"ec2-user"},"SecurityGroups":[{"IpRanges":["10.0.0.0/16"]}],"UsageInstructions":"launch it"}}}]}}]} — the change set is accepted (nothing judges DeliveryOptions[].Id).
3. Wait out CHANGE_SET_PREPARING + CHANGE_SET_APPLYING, then GET /DescribeChangeSet for it — Status is SUCCEEDED, so the change was applied and an assessment was recorded.
4. POST /ListAssessments {"Catalog":"AWSMarketplace"} — the AssessmentSummary reports /FrameworkSummary/AMISecuritySummary/DeliveryOptionId = "option one!", a value `ResourceId`'s @pattern("^[\\w\\-]+$") forbids (expected: the catalog never reports an id outside the shape of the member reporting it — either the change is failed with an ErrorDetail the way an out-of-contract Name or Visibility is, or the submitted id is not adopted).
5. POST /DescribeAssessment {"Catalog":"AWSMarketplace","AssessmentIdentifier":"<that assessment id>","MaxResults":50} — the same out-of-contract DeliveryOptionId is reported.
6. POST /ListAssessments {"Catalog":"AWSMarketplace","FrameworkFilters":{"AMISecurityFilters":{"DeliveryOptionId":"option one!"}}} — refused at the boundary against the same ResourceId pattern, so the record the service reports cannot be selected by the filter the model declares for it.
7. Repeat step 2 with "Id" set to 300 'a' characters: the reported DeliveryOptionId is 300 characters, past ResourceId's @length(max: 255).
8. For contrast, submit "ProductTitle" with a leading space or a line break instead: `details_defects` fails the change set with an INVALID_VALUE ErrorDetail, because that details member IS held to the contract of the summary member reporting it.
