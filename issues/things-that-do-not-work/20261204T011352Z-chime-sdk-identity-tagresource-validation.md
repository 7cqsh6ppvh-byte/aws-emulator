Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: c4c72331ce9afc9cd2664e1343e328cf7b1f8c1c

# A chime app-instance/user/bot ARN carrying an EMPTY id is tagged instead of refused as a resource this service does not hold

_Filed: 2026-12-04T01:13:52Z_
_Operation: TagResource | Class: validation_

> _Note: this issue was identified against the code base at commit `c4c72331ce9afc9cd2664e1343e328cf7b1f8c1c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`crate::state::taggable` decides whether a tagging call may address an ARN by asking `names_identity_resource(arn)` whether the ARN names a resource THIS service mints, and only then consulting its own store. `names_identity_resource` guards the id segment with `!id.is_empty()` / `!child_id.is_empty()`, so an ARN of exactly this service's own resource types that carries NO id — `arn:aws:chime:<region>:<account>:app-instance/`, `…:app-instance/<uuid>/user/`, `…:app-instance/<uuid>/bot/` — answers `false`.

`false` does not mean "absent". It means `taggable` passes `None` to the shared predicate, and `None` is the shared predicate's encoding for "the ARN names ANOTHER member's resource", which it then takes at its word (`own_resource_exists.unwrap_or(true)`). The ARN is therefore ADMITTED: `tagging_arn_refusal` finds no own-store refusal and no withdrawal, `TagResource` stores the pairs and answers 204, and `ListTagsForResource` answers 200 with those tags — for an ARN that cannot name any resource, in this service or any sibling. `UntagResource` is admitted on the same ARNs through the same predicate.

That is the opposite of the rule the crate's own tagging suite states and asserts for every other id of these three types, including a bot id of a LIVE app instance: 400 with `Code` `NotFound`. The empty id is the one value of the same resource type that escapes it, and it escapes into a hollow 204 that writes state.

The decision lives once, in `state::taggable` / `names_identity_resource`, so all three tagging handlers inherit it; `TagResource` is named here because it is the call that persists the tags.

## Evidence

The crate's own rule, pinned by its own test — `services/service-com-amazonaws-chimesdkidentity-chimeidentityservice/tests/all/resource_tagging.rs:342`:

    /// RULE: a tagging call that names a resource of this service that does not exist is
    /// refused with the `NotFound` code and writes nothing, …

and its rows at `tests/all/resource_tagging.rs:352`:

    // Rows: each kind of ARN of THIS service that names nothing — an app instance, a
    // user, and a bot (a resource type this service mints but holds no record of) — plus
    // an ARN outside this family's ARN namespace altogether, …
        ("a bot of a live app instance", format!("{instance}/bot/b1")),

asserted at `tests/all/resource_tagging.rs:378` for all three routes:

    (status, payload["Code"].as_str()),
    (400, Some("NotFound")),

The code that lets the empty-id form out of that rule — `src/state.rs:866`:

    pub fn names_identity_resource(arn: &str) -> bool {
        …
        match tokens.as_slice() {
            ["app-instance", id] => !id.is_empty(),
            …
            _ => identity_kind(arn).is_some(),

and `src/state.rs:913`:

    ["app-instance", id, child, child_id] if !id.is_empty() && !child_id.is_empty() => {

Which turns "no id" into "another member's resource" — `src/state.rs:684`:

    pub fn taggable(&self, arn: &str) -> bool {
        ::service_common::chime_tags::addresses_taggable_resource(
            arn,
            names_identity_resource(arn).then(|| self.resource_exists(arn)),
        )
    }

and the shared predicate's own statement of what `None` means — `services/common/src/chime_tags.rs:335`:

    /// `own_resource_exists` is what the CALLING member's own store says about it:
    /// `Some(true)` / `Some(false)` when the ARN names a resource type that member mints and
    /// its store does or does not hold it, and `None` when the ARN names another member's
    /// resource. A sibling's resource is taken at its word rather than refused as absent: …

`services/common/src/chime_tags.rs:345`:

    pub fn addresses_taggable_resource(resource_arn: &str, own_resource_exists: Option<bool>) -> bool {
        crate::arn::is_resource_arn_of(resource_arn, CHIME_ARN_NAMESPACE)
            && own_resource_exists.unwrap_or(true)
    }

The ARN clears `is_resource_arn_of` because `app-instance/` is a non-empty resource field of vendor `chime` (`services/common/src/arn.rs:236`, `vendor(value) == Some(expected)`), and the model admits it: `ChimeArn` is `pattern ^arn:[a-z0-9-\.]{1,63}:…:[^/].{0,1023}$` (OPERATIONS.md:202), which only forbids a resource field STARTING with `/`.

Nothing then refuses it — `src/state/tagging_arn.rs:206`:

    let unresolved = (!store.taggable(resource_arn)).then(|| store.unresolved_arn(resource_arn));

so `src/ops/tag_resource.rs:196` finds `None` and falls through to the write at `src/ops/tag_resource.rs:221`:

    let outcome = tags.tag(&input.resource_arn, pairs);

Note that the crate already knows an empty id has to be checked separately where it matters: `src/state.rs:1127` filters it explicitly — `::service_common::arn::resource_id_of_type(resource_arn, "apps").filter(|id| !id.is_empty())` — and `services/common/src/arn.rs:223` says so outright: "The id may be empty (`thing/`): a caller that requires a non-empty id checks it, because \"no id\" and \"another type\" are different refusals." `names_identity_resource` collapses exactly those two refusals into one.

Test coverage: `tests/all/resource_tagging.rs::a_tagging_call_this_service_cannot_serve_is_refused_and_writes_nothing` covers every non-empty id of the three types and no empty-id row, which is why the hole is unpinned.

## Steps to Reproduce

1. Start the emulator with this service mounted and create an AppInstance (POST /app-instances) so a live instance ARN `I` exists.
2. Call TagResource with an ARN of this service's own resource type carrying no id: POST /tags?operation=tag-resource with body {"ResourceARN": "arn:aws:chime:us-west-2:000000000000:app-instance/", "Tags": [{"Key":"k","Value":"v"}]}.
3. Observe 204 and no refusal, where `tests/all/resource_tagging.rs:342` states a tagging call naming a resource of this service that does not exist is refused 400 with Code `NotFound` (as it is for `I`+"x").
4. Call GET /tags?arn=arn%3Aaws%3Achime%3Aus-west-2%3A000000000000%3Aapp-instance%2F and observe 200 with the stored tag — tags persisted for an ARN that can name no resource.
5. Repeat with `<I>/user/` and `<I>/bot/` (the empty-id forms of the two identity children) and with POST /tags?operation=untag-resource; each is admitted instead of refused, while `<I>/bot/b1` is correctly refused 400 NotFound.
