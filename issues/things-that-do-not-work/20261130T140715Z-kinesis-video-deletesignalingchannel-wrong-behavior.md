Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: dd41faa76ee597509e6ab54c72a4b619d071e958

# DeleteSignalingChannel removes the channel inside the call, although the model calls it an asynchronous operation and every other async lifecycle step in this crate settles on the clock

_Filed: 2026-11-30T14:07:15Z_
_Operation: DeleteSignalingChannel | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `dd41faa76ee597509e6ab54c72a4b619d071e958`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`DeleteSignalingChannel` is the only asynchronous lifecycle transition in this crate that is implemented synchronously. The handler resolves the channel, checks the media-storage interlock and the version guard, and then deletes the record and its ARN index entry in the same call, so the channel never passes through a transient status: a `DescribeSignalingChannel` issued immediately after the delete answers 404, and a repeated delete of the same ARN answers 404 ResourceNotFoundException.

The crate derives the opposite treatment from the very same model phrase everywhere else. `crate::state` spells the doctrine out for the channel surface (`CHANNEL_ACTIVATION_SPAN`): because the model documents `CreateSignalingChannel` and `UpdateSignalingChannel` as asynchronous, "the channel is left in a non-terminal status and the move to `ACTIVE` is owed by the clock rather than performed by whoever reads it next", and the handlers do exactly that (`CreateSignalingChannel` sets `STATUS_CREATING` + `activates_at`, `UpdateSignalingChannel` sets `STATUS_UPDATING` + `activates_at`). The sibling DELETE on the stream surface does the same for a removal: `DeleteStream` marks the record `STATUS_DELETING`, sets `deletes_at` and lets `settle_clock` remove it after `STREAM_DELETION_SPAN`, so the transient status and the `ResourceInUseException` it carries are observable. The channel record has no `deletes_at` field at all and `STATUS_DELETING` is constructed in exactly one handler (`delete_stream.rs:241`), so a channel can never be observed mid-deletion even though the shared `Status` enum models `DELETING`.

Effect: a client that polls `DescribeSignalingChannel` after a delete — the documented way to watch an asynchronous operation complete — never sees the deleting state this family's other transitions expose, and a retried delete (the normal reaction to a lost response) is answered as a missing resource rather than as a delete already under way.

## Evidence

Model text, `smithy_query(query="doc", shape="DeleteSignalingChannel")`:
> "Deletes a specified signaling channel. `DeleteSignalingChannel` is an asynchronous operation. If you don't specify the channel's current version, the most recent version is deleted."

The handler removes the record inside the call — src/ops/delete_signaling_channel.rs:222-224:
```
        let channel_name = channel.channel_name.clone();
        store.signaling_channels.remove(&channel_name);
        store.channel_arn_index.remove(&input.channel_arn);
```

The crate's own doctrine for the channel surface's asynchronous steps — src/state.rs:173-182:
```
/// How long a freshly created signaling channel reports `CREATING`, and a just-updated
/// one `UPDATING`, before the clock owes it `ACTIVE`.
///
/// The model documents `CreateSignalingChannel` as "an asynchronous operation" and
/// `UpdateSignalingChannel` as "an asynchronous operation [that] takes time to
/// complete", so the channel is left in a non-terminal status and the move to `ACTIVE`
/// is owed by the clock rather than performed by whoever reads it next.
pub const CHANNEL_ACTIVATION_SPAN: Duration = Duration::from_millis(500);
```

The sibling DELETE that does defer — src/ops/delete_stream.rs:235-244:
```
        // "This method marks the stream for deletion": the record stays, in the
        // non-terminal `DELETING` status, and the clock owes its removal. ...
        stream.status = crate::state::STATUS_DELETING.to_string();
        stream.activates_at = None;
        stream.deletes_at =
            Some(::std::time::Instant::now() + crate::state::STREAM_DELETION_SPAN);
```
with the settlement in src/state.rs:594-612 (`settle_clock` removes a record whose `deletes_at` has fallen due) and the span documented at src/state.rs:147-156.

The channel record carries no deferred-removal state: src/state.rs:490-519 defines `SignalingChannel` with `activates_at` only (no `deletes_at`), and `grep -n 'STATUS_DELETING|deletes_at' src/` matches only state.rs:46/151/344/600, delete_stream.rs:211/241/243 and create_stream.rs:262 — no channel path.

Test coverage that pins today's synchronous removal (and that a fix changes): tests/all/signaling_channel_lifecycle.rs:1712-1731 — "The stored version deletes it, and a second delete of the same ARN is a missing resource rather than a second success" (expects 404 `ResourceNotFoundException` on the second delete) — and :1746-1756 — "a deleted channel must not read back". Both assertions describe consequences of the synchronous removal rather than an independent justification for it; by contrast the same file states the asynchronous doctrine for the other two transitions at :253-259 ("A freshly created channel is reported in the non-terminal status the asynchronous create leaves it in, and the clock owes it ACTIVE") and :1547-1550 ("leaves the channel in the non-terminal status the asynchronous update owes").

## Steps to Reproduce

1. POST /createSignalingChannel {"ChannelName": "async-delete"} and wait out state::CHANNEL_ACTIVATION_SPAN so DescribeSignalingChannel reports ChannelStatus ACTIVE
2. POST /describeSignalingChannel {"ChannelName": "async-delete"} and keep ChannelInfo.Version
3. POST /deleteSignalingChannel {"ChannelARN": "<the ARN>", "CurrentVersion": "<that Version>"} — 200
4. Immediately POST /describeSignalingChannel {"ChannelName": "async-delete"} — 404 ResourceNotFoundException: the record is already gone, so the non-terminal status the asynchronous delete would be in is never observable (compare /deleteStream, where DescribeStream keeps reporting the stream with Status DELETING for state::STREAM_DELETION_SPAN)
5. Repeat the same /deleteSignalingChannel call — 404 ResourceNotFoundException, where the stream surface answers a repeat delete of a record already being deleted with 400 ResourceInUseException ("The requested stream is not active.") per delete_stream.rs:211-218
