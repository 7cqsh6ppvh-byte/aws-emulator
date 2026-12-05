Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 65890aa8f305c29f72f0c3f90abd10da43f8af26

# StartAssessment accepts a FrameworkId naming a framework version this catalog does not evaluate and silently records the assessment under @1.0

_Filed: 2026-12-03T03:04:53Z_
_Operation: StartAssessment | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `65890aa8f305c29f72f0c3f90abd10da43f8af26`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`StartAssessment` resolves its `FrameworkId` through `crate::state::assessment_framework`, which strips any well-formed `@<version>` suffix and keeps only the framework NAME. The version the caller asked for is then thrown away: the record is stamped `framework_id: format!("{framework}@{ASSESSMENT_FRAMEWORK_VERSION}")`, i.e. always `@1.0`.

So `StartAssessment` with `FrameworkId = "AMISecurity@2"` answers 200 and starts an assessment, even though this crate states in one place that `1.0` is "the only one this emulator evaluates", and the controls it ran are version 1.0's. `DescribeAssessment` on the returned id then reports `FrameworkId = "AMISecurity@1.0"` — not the value the start was given.

This contradicts the sibling read surface of the same crate. `AssessmentRecord::matches_framework_id` treats `"AMISecurity@2"` as naming a DIFFERENT version from the stored `"AMISecurity@1.0"`, so `ListAssessments(FrameworkId="AMISecurity@2")` selects nothing — behaviour this crate's own test pins with the stated reason "a version this catalog did not evaluate selects nothing". The two surfaces therefore disagree about the very same value: the read surface holds `AMISecurity@2` to be a version the catalog did not evaluate, while the write surface accepts it, runs version 1.0's controls for it, and relabels the result. The caller cannot find the assessment it just started by the framework id it started it with.

It also breaks the handler's own stated rule two lines above the lookup — a `FrameworkId` that "defines no controls to run" is "refused before anything is read" — since a version this catalog never evaluates defines no controls to run either.

## Evidence

The rule the crate states for the version it evaluates — services/service-com-amazonaws-marketplacecatalog-awsmpseymour/src/state.rs:876-884:
```
/// The framework version an assessment of this catalog reports.
...
/// AMISecurity"), so a report has to name a version: this is the one the
/// service's own documentation spells, and the only one this emulator
/// evaluates.
pub const ASSESSMENT_FRAMEWORK_VERSION: &str = "1.0";
```

The resolver that nevertheless admits every version — state.rs:4222-4232:
```
pub fn assessment_framework(framework_id: &str) -> Option<&'static str> {
    let framework = match framework_id.split_once('@') {
        Some((framework, version)) if is_version_suffix(version) => framework,
        Some(_) => return None,
        None => framework_id,
    };
    ASSESSMENT_FRAMEWORKS
        .iter()
        .copied()
        .find(|published| *published == framework)
}
```

The handler accepting it and discarding the version — src/ops/start_assessment.rs:187-200 and 426-429:
```
        // "The unique identifier of the framework that defines the controls to
        // run" — ... so a value naming none of them defines
        // no controls to run and is refused before anything is read.
        // `FrameworkId` is read as the framework it names, versioned or not,
        // the way `ListAssessments` reads it.
        let Some(framework) = crate::state::assessment_framework(&input.framework_id) else {
```
```
            framework_id: format!(
                "{framework}@{}",
                crate::state::ASSESSMENT_FRAMEWORK_VERSION
            ),
```

The sibling read surface calling the same value a version the catalog did not evaluate — state.rs:1987-1992:
```
    pub fn matches_framework_id(&self, framework_id: &str) -> bool {
        if self.framework_id == framework_id {
            return true;
        }
        self.framework == framework_id
    }
```
and tests/all/framework_id_validation.rs:276-308, which pins exactly that for the read side:
```
        // At a version: ... The framework itself IS
        // one this catalog has, so such a request is served — an empty page, since it
        // selects that version alone — rather than refused.
        for version in ["1", "9", "20260101"] {
            ...
                "case {case:?}: a version this catalog did not evaluate selects nothing, \
                 while {held:?} is held, got {:?}",
```

Test coverage: no existing test sends `StartAssessment` a versioned `FrameworkId`. tests/all/started_assessments.rs:894-984 enumerates every `StartAssessment` refusal row and uses only the unversioned `"AMISecurity"` / `"ContainerSecurity"` / `"FooSecurity"`; tests/all/assessments.rs:1157-1162 pins `matches_framework_id("AMISecurity@2") == false` on the read side only.

## Steps to Reproduce

1. POST /StartChangeSet with Catalog=AWSMarketplace and one change {ChangeType: "CreateProduct", Entity: {Type: "AmiProduct@1.0"}, Details: {"ProductTitle":"p","DeliveryOptions":[{"AmiDeliveryOptionDetails":{"AmiSource":{"AmiId":"ami-1","AccessRoleArn":"arn:aws:iam::000000000000:role/r","UserName":"ec2-user"},"UsageInstructions":"run it"}}]} and wait for SUCCEEDED; read the created entity id off the change set's EntityIdList.
2. POST /StartAssessment with Catalog=AWSMarketplace, EntityId=<that entity>, FrameworkId="AMISecurity@2" — a framework version this catalog never evaluates.
3. Observe 200 with an AssessmentId instead of the 422 ValidationException the handler's own comment promises for a FrameworkId that defines no controls to run.
4. POST /DescribeAssessment with that AssessmentIdentifier: FrameworkId comes back as "AMISecurity@1.0", not the "AMISecurity@2" the start was given.
5. POST /ListAssessments with Catalog=AWSMarketplace and FrameworkId="AMISecurity@2": the page is EMPTY, so the assessment just started cannot be found by the framework id it was started with.
