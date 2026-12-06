Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: 7386f1230cfaf94ffa815b4ab0690c1c89b63b61

# The tag slice's "resolve the ARN, then check the store holds it" rule is implemented three times, once per tag handler

_Filed: 2026-12-06T19:25:50Z_
_Operation: TagResource | Class: maintainability_

> _Note: this issue was identified against the code base at commit `7386f1230cfaf94ffa815b4ab0690c1c89b63b61`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The two-step refusal rule every tag operation applies — an ARN this service mints no taggable resource for is `ValidationException(invalid_resource_arn)`, and an ARN of the right form the store holds no resource under is `ResourceNotFoundException(resource_not_found(resource_id, resource_type))` — is written out verbatim in all three tag handlers. Only the error-enum name differs. A fourth tag-addressed operation, or a change to which ARNs the slice accepts, has to be made in three places that can drift apart. The rule could live once beside its helpers in `src/state.rs` (which already owns `tagged_resource_of_arn`, `holds_tagged_resource`, `invalid_resource_arn` and `resource_not_found`) and be lifted into each operation's error channel at the call site; every response and every existing assertion stays byte-identical because the three copies already produce the same shapes and messages.

## Evidence

Copy 1 — src/ops/list_tags_for_resource.rs:169-187:
```
        let Some((resource_type, resource_id)) =
            crate::state::tagged_resource_of_arn(&input.resource_arn)
        else {
            return Err(ListTagsForResourceErrorModeled::ValidationException(
                crate::state::invalid_resource_arn(&input.resource_arn),
            )
            .into());
        };
...
        if !store.holds_tagged_resource(&input.resource_arn) {
            return Err(ListTagsForResourceErrorModeled::ResourceNotFoundException(
                crate::state::resource_not_found(resource_id, resource_type),
            )
            .into());
        }
```
Copy 2 — src/ops/tag_resource.rs:162-180:
```
        let Some((resource_type, resource_id)) =
            crate::state::tagged_resource_of_arn(&input.resource_arn)
        else {
            return Err(TagResourceErrorModeled::ValidationException(
                crate::state::invalid_resource_arn(&input.resource_arn),
            )
            .into());
        };
...
        if !store.holds_tagged_resource(&input.resource_arn) {
            return Err(TagResourceErrorModeled::ResourceNotFoundException(
                crate::state::resource_not_found(resource_id, resource_type),
            )
            .into());
        }
```
Copy 3 — src/ops/untag_resource.rs:164-182:
```
        let Some((resource_type, resource_id)) =
            crate::state::tagged_resource_of_arn(&input.resource_arn)
        else {
            return Err(UntagResourceErrorModeled::ValidationException(
                crate::state::invalid_resource_arn(&input.resource_arn),
            )
            .into());
        };
...
        if !store.holds_tagged_resource(&input.resource_arn) {
            return Err(UntagResourceErrorModeled::ResourceNotFoundException(
                crate::state::resource_not_found(resource_id, resource_type),
            )
            .into());
        }
```
The rule is already asserted over all three operations at once by `tests/all/profile_lifecycle.rs:1207` (`every_tag_operation_refuses_an_arn_that_names_no_resource_of_this_service`, whose header states "every tag operation refuses an ARN this service holds no resource under with `ResourceNotFoundException`, and one that names no taggable resource of this service with `ValidationException`, persisting nothing either way" — tests/all/profile_lifecycle.rs:51-53), with the happy path covered by `tests/all/profile_lifecycle.rs:1117`; both must keep passing unchanged.

## Steps to Reproduce

1. Open src/ops/list_tags_for_resource.rs:169-187, src/ops/tag_resource.rs:162-180 and src/ops/untag_resource.rs:164-182 side by side.
2. Observe the identical two-step ARN-resolution/existence rule, differing only in the error enum name.
3. Note that src/state.rs already hosts every helper the rule uses (tagged_resource_of_arn:903, holds_tagged_resource:806, invalid_resource_arn:1379, resource_not_found:1166) but not the rule itself.
4. Run the tag tests in tests/all/profile_lifecycle.rs (the_tag_slice_round_trips_every_tag_set_for_every_taggable_resource, every_tag_operation_refuses_an_arn_that_names_no_resource_of_this_service) to confirm the responses the single implementation must reproduce exactly.
