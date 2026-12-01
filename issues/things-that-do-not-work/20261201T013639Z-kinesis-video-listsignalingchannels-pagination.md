Issue-Severity: MEDIUM
Issue-Gap-Class: pagination
Issue-Commit: 6eff6a60769803720d40a735dfbdce0581cbd9ae

# ListSignalingChannels pages an unbounded request at 10,000 channels, although MaxResults' own documentation states the default is 500

_Filed: 2026-12-01T01:36:39Z_
_Operation: ListSignalingChannels | Class: pagination_

> _Note: this issue was identified against the code base at commit `6eff6a60769803720d40a735dfbdce0581cbd9ae`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`ListSignalingChannelsInput$MaxResults` is documented as defaulting to 500. The handler instead falls back to `MAX_PAGE_SIZE = 10_000` when the caller names no `MaxResults`, so an unbounded `ListSignalingChannels` returns up to 10,000 channels in ONE page and mints no `NextToken` where the documented default would have truncated the page at 500 and handed back a resume token.

The divergence is a copy of the SIBLING listing's rule, where it is correct: `ListStreamsInput$MaxResults` really is documented as "The default is 10,000", so `list_streams.rs` uses its modelled maximum as the default legitimately. `list_signaling_channels.rs` was written from that file — the comment above the fallback and the doc comment on the constant are the stream listing's, word for word, down to naming `ListStreamsInputLimit`'s MAXIMUM as the page bound — and the per-channel default of 500 the same file's own header quotes was never applied. Nothing in the crate mentions 500, and no test exercises the listing without an explicit `MaxResults`, so nothing justifies or pins the current fallback.

The two listings share the `ListStreamsInputLimit` shape (`@range(min: 1, max: 10000)`), which is what makes the modelled range an unreliable source for this operation's default: the DEFAULT is documented on the member, not on the shape.

## Evidence

The model's own sentence — `smithy_query(query="doc", shape="ListSignalingChannelsInput", member="MaxResults")`:
```
{"shape": "ListSignalingChannelsInput", "member": "MaxResults", "documentation": "<p>The maximum number of channels to return in the response. The default is 500.</p>"}
```

The same sentence inside the handler file itself — services/service-com-amazonaws-kinesisvideo-kinesisvideo-20170930/src/ops/list_signaling_channels.rs:55-56:
```
//! * `MaxResults` (ListStreamsInputLimit, range 1..10000) — The maximum number of channels to
//!   return in the response. The default is 500.
```

The code under it — src/ops/list_signaling_channels.rs:166-170:
```
        // `MaxResults` is the page bound; absent, the whole (filtered) index is one
        // page, which `ListStreamsInputLimit`'s modeled maximum expresses.
        let page_size = usize::try_from(input.max_results.unwrap_or(MAX_PAGE_SIZE))
            .unwrap_or(1)
            .max(1);
```
and src/ops/list_signaling_channels.rs:252-256:
```
/// `ListStreamsInputLimit`'s modeled maximum — the shape `MaxResults` targets here, from
/// `smithy_query(query="operation", operation="ListSignalingChannels")`. Used as the page
/// bound when the caller names none, so an unbounded request still paginates by the same
/// rule.
const MAX_PAGE_SIZE: i32 = 10_000;
```

The sibling the rule was copied from, where the documented default and the modelled maximum coincide — src/ops/list_streams.rs:52-53:
```
//! * `MaxResults` (ListStreamsInputLimit, range 1..10000) — The maximum number of streams to
//!   return in the response. The default is 10,000.
```
with src/ops/list_streams.rs:242: `const MAX_PAGE_SIZE: i32 = 10_000;`

Test coverage: tests/all/signaling_channel_lifecycle.rs:1221-1263 walks the token chain only with an EXPLICIT `MaxResults` (`let mut body = serde_json::json!({ "MaxResults": page_size });`, page sizes 1..=5) and the filter rows at :1140-1217 assert that "a complete page carries no NextToken" for an index of four channels — far below either candidate default, so no test pins the fallback value. `grep` for "default is 500" in the crate matches only the handler's own header line and the model JSON.

## Steps to Reproduce

1. POST /createSignalingChannel 501 times with distinct ChannelNames (ch-0001 … ch-0501) and wait out state::CHANNEL_ACTIVATION_SPAN
2. POST /listSignalingChannels with an empty body {} — no MaxResults
3. Observe ChannelInfoList carries all 501 entries and NextToken is null
4. Expected per ListSignalingChannelsInput$MaxResults ("The default is 500"): the page is truncated at 500 entries and a NextToken is returned to fetch the remainder
5. Contrast with POST /listStreams on 10,001 streams, where the same code path applies the documented default of 10,000 correctly
