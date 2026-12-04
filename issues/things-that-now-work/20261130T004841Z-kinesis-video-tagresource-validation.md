Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: d01638e93c68be10dc3ec1f04b29d7dbf3b6a10b

# The ResourceARN-keyed tagging trio accepts a STREAM ARN, although the model documents all three operations for a signaling channel

_Filed: 2026-11-30T00:48:41Z_
_Operation: TagResource | Class: validation_

> _Note: this issue was identified against the code base at commit `d01638e93c68be10dc3ec1f04b29d7dbf3b6a10b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`TagResource`, `UntagResource` and `ListTagsForResource` are modelled as the SIGNALING-CHANNEL tagging surface: the operation docs and the `ResourceARN` member docs each name "a signaling channel", and the model gives streams a separate trio (`TagStream`, `UntagStream`, `ListTagsForStream`, each keyed on `StreamName`/`StreamARN`).

This crate resolves the bare `ResourceARN` KIND-AGNOSTICALLY: `crate::state::resource_tags`/`resource_tags_mut` try the channel ARN index first and then FALL BACK to the stream ARN index, so a `stream/<name>/<millis>` ARN is accepted by all three channel operations. `POST /TagResource` with a stream ARN answers 200 and mutates the stored STREAM's tag map (observable afterwards through `/listTagsForStream`), `POST /UntagResource` removes a stream's tags, and `/ListTagsForResource` reports them. The crate does not do this by accident of a generic helper it cannot tell apart: it reads the ARN's resource kind elsewhere (`arn_resource_kind`, used by `resource_not_found_message` to word a stream-ARN refusal with the STREAM sentence), so the kind is available at exactly the point the fallback is taken.

The consequence is that one resource is writable through two surfaces the model keeps apart: a client that mis-addresses a stream ARN to the channel surface is told it succeeded, and a test asserting that the channel-only surface refuses a stream ARN passes against AWS and fails against nothing here. The root cause is the shared state helper, so the same acceptance holds for `UntagResource` and `ListTagsForResource`; `TagResource` is named here because it is the first (and the mutating) caller.

## Evidence

Model text, `smithy_query(query="doc", shape="TagResource")`:
> "Adds one or more tags to a signaling channel. A tag is a key-value pair (the value is optional) that you can define and assign to Amazon Web Services resources."

`smithy_query(query="doc", shape="TagResourceInput", member="ResourceARN")`:
> "The Amazon Resource Name (ARN) of the signaling channel to which you want to add tags."

`smithy_query(query="doc", shape="UntagResource")`:
> "Removes one or more tags from a signaling channel. In the request, specify only a tag key or keys; don't specify the value."

`smithy_query(query="doc", shape="ListTagsForResourceInput", member="ResourceARN")`:
> "The Amazon Resource Name (ARN) of the signaling channel for which you want to list tags."

The handler path that accepts a stream ARN — services/service-com-amazonaws-kinesisvideo-kinesisvideo-20170930/src/ops/tag_resource.rs:169-182:
```
        // The ARN this operation is keyed on names the resource KIND it addresses, so
        // the refusal for an ARN that resolves to nothing is worded for that kind.
        let stored = store
            .resource_tags_mut(input.resource_arn.as_str())
            .ok_or_else(|| {
```
and the helper it calls — src/state.rs:748-760:
```
    pub fn resource_tags_mut(
        &mut self,
        resource_arn: &str,
    ) -> Option<&mut BTreeMap<String, String>> {
        if let Some(name) = self.channel_arn_index.get(resource_arn).cloned() {
            return self
                .signaling_channels
                .get_mut(&name)
                .map(|channel| &mut channel.tags);
        }
        let name = self.stream_arn_index.get(resource_arn).cloned()?;
        self.streams.get_mut(&name).map(|stream| &mut stream.tags)
    }
```
(the read half is the same fallback at src/state.rs:735-744, reached by `ListTagsForResource` at src/ops/list_tags_for_resource.rs:190-205 and the removal by `UntagResource` at src/ops/untag_resource.rs:164-179).

The crate already knows the ARN's kind at this point — src/state.rs:257-262:
```
pub fn resource_not_found_message(resource_arn: &str) -> &'static str {
    match arn_resource_kind(resource_arn) {
        Some(RESOURCE_KIND_STREAM) => STREAM_NOT_FOUND_MESSAGE,
        _ => CHANNEL_NOT_FOUND_MESSAGE,
    }
}
```

The model's separate stream surface, which this crate implements too (so the stream trio is not missing and does not need the channel trio): OPERATIONS.md:163-168 (`ListTagsForStream` — `StreamARN`/`StreamName`), OPERATIONS.md:184-189 (`TagStream`), OPERATIONS.md:198-203 (`UntagStream`).

Test coverage: the trio is exercised with CHANNEL ARNs only — tests/all/signaling_channel_lifecycle.rs:1384-1544 (`"/TagResource"`, `"/UntagResource"`, `"/ListTagsForResource"` with `channel_arn`, plus `let absent = "arn:aws:kinesisvideo:us-east-1:000000000000:channel/absent/1";` for the 404 rows). No test anywhere in tests/ addresses a stream ARN to these three paths (`grep -n 'TagResource\|UntagResource' tests/` returns only channel cases, routing cases and boundary-validator cases), so nothing pins today's acceptance.

## Steps to Reproduce

1. POST /createStream {"StreamName": "cross-surface"} and keep the returned StreamARN (it is an `arn:...:kinesisvideo:<region>:<account>:stream/cross-surface/<millis>`)
2. POST /TagResource {"ResourceARN": "<that StreamARN>", "Tags": [{"Key": "owner", "Value": "team"}]} — answers HTTP 200, although TagResource is modelled as "Adds one or more tags to a signaling channel" and its ResourceARN as "the ARN of the signaling channel"
3. POST /listTagsForStream {"StreamName": "cross-surface"} — reports {"owner": "team"}, proving the channel-surface write landed on the stream record
4. POST /ListTagsForResource {"ResourceARN": "<that StreamARN>"} — answers 200 with the stream's tag map instead of refusing the non-channel ARN
5. POST /UntagResource {"ResourceARN": "<that StreamARN>", "TagKeyList": ["owner"]} — answers 200 and the key is gone from /listTagsForStream
