Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: c02a490fd49584857c3c81d7f1adee88582b11cf

# CreateNotificationRule applies the reserved-tag-key test before the per-rule tag bound, the reverse of the order the crate states for every tag-supplying path

_Filed: 2026-12-05T18:06:23Z_
_Operation: CreateNotificationRule | Class: error-response_

> _Note: this issue was identified against the code base at commit `c02a490fd49584857c3c81d7f1adee88582b11cf`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

This crate states ONE ordering rule for the two tag checks it applies to a caller-supplied tag map: the per-rule COUNT bound is a property of the request as a whole and is refused BEFORE any individual key is looked at. `TagResource` and `UntagResource` both implement that order. `CreateNotificationRule` — which also supplies tag keys, through `CreateNotificationRule$Tags` ("A list of tags to apply to this notification rule. Key names cannot start with \"aws\".") — implements the opposite order: it runs the reserved-prefix test first (inside `st::rule_tags_from`) and only then compares the map size to `MAX_TAGS_PER_RULE`.

Consequence: one and the same tag map — more than `MAX_TAGS_PER_RULE` entries, one of whose keys carries the reserved `aws:` prefix — is refused with `ValidationException` by `CreateNotificationRule` and with `LimitExceededException` by `TagResource`. A client that branches on the error code sees two different answers for the same violated bound depending only on which path supplied the map, and the bound the crate says is refused "before any of its keys is looked at" is in fact reported second on the create path.

## Evidence

The ordering rule the crate states, `src/ops/untag_resource.rs:196-202`:
```
        // The reserved-prefix test belongs to a caller-supplied TAG KEY, not to one
        // operation, so the path that names keys to remove applies it — and words the
        // refusal — through the same helper the paths that name keys to apply use.
        //
        // It follows the count bound, as it does on the path that supplies keys: the bound
        // is a property of the request as a whole, so a request that breaks it is refused
        // before any of its keys is looked at.
```
and the order it implements, `src/ops/untag_resource.rs:193-207`: `if input.tag_keys.len() > st::MAX_TAGS_PER_RULE { return Err(over_tag_limit()); }` then `if let Some(message) = st::reserved_tag_key_refusal(...)`.

The sibling tag-supplying path, `src/ops/tag_resource.rs:189-197`:
```
        // The bound precedes the work: a request naming more tags than one rule may hold
        // can never succeed, so it is refused before anything is built from it.
        if input.tags.len() > st::MAX_TAGS_PER_RULE {
            return Err(over_tag_limit());
        }
        // The documented key rule ("Tag key names cannot start with \"aws\"") is the one
        // the create path applies to the same map, so it is applied — and worded — by the
        // same helper.
        let supplied = st::rule_tags_from(Some(&input.tags)).map_err(invalid)?;
```

The create path, in the reverse order — `src/ops/create_notification_rule.rs:218-233`:
```
        let tags = st::rule_tags_from(input.tags.as_ref()).map_err(invalid)?;
        // A rule holds a bounded number of tags, for the same reason the store holds a
        // bounded number of rules: tagging is caller-driven growth of a stored resource.
        if tags.len() > st::MAX_TAGS_PER_RULE {
            return Err(
                CreateNotificationRuleErrorModeled::LimitExceededException(
```
where `st::rule_tags_from` is what runs the key test — `src/state.rs:1153-1158`:
```
        // The key test is the one every tagging path applies, through the one helper: which
        // keys the refusal lists — and in which order — does not depend on the order the
        // request's map happened to iterate in.
        if let Some(message) = reserved_tag_key_refusal(stored.keys().map(String::as_str)) {
            return Err(message);
        }
```

Test coverage: the bound is pinned only on the `TagResource` path — `tests/all/tag_resource.rs:572-636` (`a_rule_holds_a_bounded_number_of_tags`, rows `max - 1`, `max`, `max + 1`, `max * 4`, all driven through `/tagResource`). No test in `tests/all/` sends an over-bound `Tags` map to `/createNotificationRule`, and no test combines an over-bound map with a reserved key on any path, so nothing pins the create path's inverted order.

## Steps to Reproduce

1. POST /tagResource for an existing rule with a `Tags` map holding `codestar::state::MAX_TAGS_PER_RULE + 1` entries, one of which is keyed `aws:owner` -> 400 `LimitExceededException` (the count bound wins, src/ops/tag_resource.rs:191).
2. POST /createNotificationRule with a valid Name/Resource/DetailType/EventTypeIds/Targets and the SAME `Tags` map (`MAX_TAGS_PER_RULE + 1` entries, one keyed `aws:owner`) -> 400 `ValidationException` carrying the reserved-key text, not `LimitExceededException` (src/ops/create_notification_rule.rs:218 runs before :221).
3. Compare the two error codes: the same violated per-rule tag bound is reported under two different modelled errors depending only on which path supplied the map, although src/ops/untag_resource.rs:199-202 states the bound is refused "before any of its keys is looked at" on "the path that supplies keys".
