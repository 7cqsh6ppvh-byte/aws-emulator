Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: 32a30a0a3f063386e39b1f85734dbe6f48234104

# Collapse the twice-implemented unresolved-ARN class/code decision in state/tagging_arn.rs and state/unresolved_arn.rs

_Filed: 2026-12-03T09:19:31Z_
_Operation: TagResource | Class: maintainability_

> _Note: this issue was identified against the code base at commit `32a30a0a3f063386e39b1f85734dbe6f48234104`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

This crate decides "an ARN this service holds no live resource under earns WHICH error class and WHICH `Code`" twice, in two modules that each describe themselves as the ONE statement of that rule.

`src/state/unresolved_arn.rs::unresolved_refusal` maps `UnresolvedArn::DeletedAppInstance -> Forbidden{FORBIDDEN_CODE}` and `UnresolvedArn::NeverExisted -> BadRequest{NOT_FOUND_CODE}`. `src/state/tagging_arn.rs::unresolved_tagging_refusal` performs the identical two-arm mapping over the identical `UnresolvedArn` input, with the identical two codes (which it imports from `unresolved_arn`) and the identical forbidden sentence; the only thing that differs is the absent-resource MESSAGE (the tagging copy says "resource {arn} does not exist", the other says "{ShapeName} {arn} does not exist"), for which each module keeps its own private `absent_resource_message`.

The two copies are backed by two structurally identical enums — `TaggingArnRefusal` and `UnresolvedRefusal` — that differ only in whether `code` is `String` or `&'static str`, which forces every handler to carry one of two near-identical match blocks when wrapping the verdict in its own error enum.

Because the class/code decision is written twice, the two can drift: changing which class a deleted `AppInstance` earns, or which `Code` an absent resource carries, in one module and not the other would make a tagging call and a describe/update/delete disagree about the same ARN — exactly the drift both module headers say they exist to prevent (`unresolved_arn.rs` even states its rule "reads the own-store half of `tagging_arn::tagging_arn_refusal` the same way round, from the same `UnresolvedArn`"). The decision can be stated once (a single classifier over `UnresolvedArn`, parameterised by the absent-resource sentence) with both existing wordings, both existing codes and both existing enums' observable results preserved, so no response body and no existing test changes.

## Evidence

Copy 1 — services/service-com-amazonaws-chimesdkidentity-chimeidentityservice/src/state/tagging_arn.rs:112-132:
```
fn unresolved_tagging_refusal(
    unresolved: UnresolvedArn,
    resource_arn: &str,
) -> TaggingArnRefusal {
    match unresolved {
        UnresolvedArn::DeletedAppInstance => TaggingArnRefusal::Forbidden {
            code: FORBIDDEN_CODE.to_string(),
            message: FORBIDDEN_REQUEST_MESSAGE.to_string(),
        },
        UnresolvedArn::NeverExisted => TaggingArnRefusal::BadRequest {
            code: NOT_FOUND_CODE.to_string(),
            message: absent_resource_message(resource_arn),
        },
    }
}
```
(its own `absent_resource_message`, tagging_arn.rs:100-102: `format!("resource {resource_arn} does not exist")`)

Copy 2 — services/service-com-amazonaws-chimesdkidentity-chimeidentityservice/src/state/unresolved_arn.rs:136-151:
```
pub fn unresolved_refusal(
    unresolved: UnresolvedArn,
    addressed: AddressedResource,
    arn: &str,
) -> UnresolvedRefusal {
    match unresolved {
        UnresolvedArn::DeletedAppInstance => UnresolvedRefusal::Forbidden {
            code: FORBIDDEN_CODE,
            message: FORBIDDEN_REQUEST_MESSAGE.to_string(),
        },
        UnresolvedArn::NeverExisted => UnresolvedRefusal::BadRequest {
            code: NOT_FOUND_CODE,
            message: absent_resource_message(addressed, arn),
        },
    }
}
```
(its own `absent_resource_message`, unresolved_arn.rs:116-118: `format!("{} {arn} does not exist", addressed.shape_name())`)

The crate states both are the same one rule:
- tagging_arn.rs:3 — `//! The ONE rule that decides whether a tagging call may address a `ResourceARN`.`
- tagging_arn.rs:37-41 — `//! Both directions read the one refusal ([`unresolved_tagging_refusal`]) and neither restates a class, a code or a sentence of its own ... — `Code` included, which is the member a client branches on.`
- unresolved_arn.rs:3 — `//! The ONE rule that decides how a request addressing an ARN this service holds no live resource for is refused.`
- unresolved_arn.rs:15-16 — `//! The rule itself reads the own-store half of [`super::tagging_arn::tagging_arn_refusal`] the same way round, from the same [`super::UnresolvedArn`]:`
- tagging_arn.rs:47 — `use super::unresolved_arn::{FORBIDDEN_CODE, NOT_FOUND_CODE};` (the codes are already shared; only the branch is duplicated)

The two parallel enums: tagging_arn.rs:77-93 (`TaggingArnRefusal { BadRequest { code: String, message: String }, Forbidden { .. } }`) and unresolved_arn.rs:97-113 (`UnresolvedRefusal { BadRequest { code: &'static str, message: String }, Forbidden { .. } }`).

First operation whose handler calls the tagging copy: src/ops/tag_resource.rs:196-198 — `if let Some(refusal) = crate::state::tagging_arn_refusal(&store, &tags, &input.resource_arn)`.

Existing tests that cover both copies (and must stay unchanged):
- tests/all/resource_tagging.rs:347 `a_tagging_call_this_service_cannot_serve_is_refused_and_writes_nothing` (asserts `(400, Some("NotFound"))` at resource_tagging.rs:380) and tests/all/resource_tagging.rs:749 `a_tag_write_cannot_outlive_the_delete_of_the_resource_it_names`.
- tests/all/token_reuse_and_deleted_refusals.rs:1305 `every_unresolved_arn_is_refused_by_one_shared_decision`, which asserts `(403, Some("Forbidden"), ...)` and `(400, Some("NotFound"), "{kind} {arn} does not exist")` for the non-tagging copy (token_reuse_and_deleted_refusals.rs:1366-1395), and whose helper comment at :1212-1214 records that handler copies of this refusal were already consolidated once ("One operation per former copy of the refusal").

## Steps to Reproduce

1. Open services/service-com-amazonaws-chimesdkidentity-chimeidentityservice/src/state/unresolved_arn.rs and read `unresolved_refusal` (lines 136-151): DeletedAppInstance -> Forbidden/FORBIDDEN_CODE, NeverExisted -> BadRequest/NOT_FOUND_CODE.
2. Open src/state/tagging_arn.rs and read `unresolved_tagging_refusal` (lines 112-132): the same two arms over the same `UnresolvedArn`, with the same two codes and the same forbidden sentence, differing only in the absent-resource message.
3. Note that both module headers (tagging_arn.rs:3 and unresolved_arn.rs:3) call themselves "The ONE rule", and unresolved_arn.rs:15-16 states its rule is the same one `tagging_arn_refusal` reads.
4. Change the class or the `Code` of one arm in either module only (e.g. make NeverExisted carry a different `Code`): `TagResource`/`UntagResource`/`ListTagsForResource` and `DescribeAppInstanceUser`/`DeleteAppInstanceBot`/`PutAppInstanceRetentionSettings` then answer the same unresolvable ARN with different `Code`s, and only one of tests/all/resource_tagging.rs:347 or tests/all/token_reuse_and_deleted_refusals.rs:1305 fails — the drift the two headers say cannot happen.
