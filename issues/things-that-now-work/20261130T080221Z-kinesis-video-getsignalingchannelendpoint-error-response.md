Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: a0d4f0f1d4599d430228adb06248a45e4285f3a4

# GetSignalingChannelEndpoint never raises its modeled ResourceInUseException: endpoints are announced for a channel that is not ACTIVE

_Filed: 2026-11-30T08:02:21Z_
_Operation: GetSignalingChannelEndpoint | Class: error-response_

> _Note: this issue was identified against the code base at commit `a0d4f0f1d4599d430228adb06248a45e4285f3a4`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`GetSignalingChannelEndpoint` declares `ResourceInUseException` (HTTP 400), and that shape's documentation names the condition it covers for this surface: the addressed `ChannelARN` "is not in Active status". The handler reads the stored channel but keeps only two fields from it — the media-storage status and the channel type — and discards `status`, so a channel still in `CREATING` (and a channel `UpdateSignalingChannel` has just moved to `UPDATING`) is handed `HTTPS`/`WSS` endpoints with a 200. The variant is present in the operation's error enum and is never constructed anywhere in the file.

The crate implements this very gate for a channel one operation over: `UpdateMediaStorageConfiguration` refuses with `ResourceInUseException` when `channel_status != STATUS_ACTIVE`, quoting the same model sentence in its comment. So the status is known, the refusal class is modeled, the message constant exists (`MEDIA_STORAGE_IN_USE_MESSAGE` for the channel surface), and only this operation skips the check.

## Evidence

Model text for the declared error — `smithy_query(query="doc", shape="ResourceInUseException")`:
> "When the input StreamARN or ChannelARN in CLOUD_STORAGE_MODE is already mapped to a different Kinesis Video Stream resource, or if the provided input StreamARN or ChannelARN is not in Active status, try one of the following : ... The DescribeStream or DescribeSignalingChannel API to determine the status of the resource."

The operation declares it — OPERATIONS.md:130:
```
- **Errors:** `AccessDeniedException (HTTP 401)`, `ClientLimitExceededException (HTTP 400)`, `InvalidArgumentException (HTTP 400)`, `ResourceInUseException (HTTP 400)`, `ResourceNotFoundException (HTTP 404)`
```
and the handler's own header repeats the trigger — src/ops/get_signaling_channel_endpoint.rs:87-93:
```
//! * `ResourceInUseException` (HTTP 400) — When the input StreamARN or ChannelARN in
...
//!   the provided input StreamARN or ChannelARN is not in Active status, try one of the
```
with the variant declared — src/ops/get_signaling_channel_endpoint.rs:117:
```
    ResourceInUseException(ResourceInUseException),
```

The handler throws the status away — src/ops/get_signaling_channel_endpoint.rs:198-215:
```
            let channel = store
                .resolve_channel(None, Some(input.channel_arn.as_str()))
                .map_err(|_| { ... })?;
            (
                channel.media_storage_status == crate::state::MEDIA_STORAGE_ENABLED,
                channel.channel_type.clone(),
            )
```
(`grep -n 'ResourceInUseException|status' src/ops/get_signaling_channel_endpoint.rs` returns only lines 87, 89, 93, 117 and 212 — `channel.status` is never read and the error is never constructed.)

The sibling that applies exactly this gate — src/ops/update_media_storage_configuration.rs:243-262:
```
            // Either resource must be ACTIVE, and the stream must not already hold
            // another channel's media: both are the cases `ResourceInUseException` is
            // modeled for ("already mapped to a different Kinesis Video Stream
            // resource, or if the provided input StreamARN or ChannelARN is not in
            // Active status") ...
            if stream.status != crate::state::STATUS_ACTIVE
                || channel_status != crate::state::STATUS_ACTIVE
            {
                return Err(
                    UpdateMediaStorageConfigurationErrorModeled::ResourceInUseException(
                        ResourceInUseException {
                            message: Some(
                                crate::state::MEDIA_STORAGE_IN_USE_MESSAGE.to_string(),
                            ),
                        },
                    )
                    .into(),
                );
            }
```

That a freshly created channel is NOT ACTIVE for a window is the crate's own design — src/state.rs:173-182 (`CHANNEL_ACTIVATION_SPAN`: "the channel is left in a non-terminal status and the move to `ACTIVE` is owed by the clock … deliberately non-zero, so a caller that describes the channel immediately still observes the transient status") and src/ops/create_signaling_channel.rs:257 (`status: crate::state::STATUS_CREATING.to_string()`), with `UpdateSignalingChannel` putting a channel back into `UPDATING` at src/ops/update_signaling_channel.rs:231.

Test coverage: the endpoint suite exercises this path without waiting for activation (tests/all/signaling_channel_lifecycle.rs:2260-2261 `let arn = create_channel(&router, "webrtc-precondition").await;` with no `wait_for_activation()`, then tests/all/signaling_channel_lifecycle.rs:2304-2329 expects 200 for HTTPS/WSS), and the reason it states is about protocols only — "The protocols that need no media-storage configuration are served, by protocol value: the same set comes back in the same order whichever order it was asked in" — so no test states a reason for serving a channel that is not in Active status.

## Steps to Reproduce

1. POST /createSignalingChannel {"ChannelName": "endpoint-1"} — 200, and the stored record is in CREATING for state::CHANNEL_ACTIVATION_SPAN
2. Immediately POST /describeSignalingChannel {"ChannelName": "endpoint-1"} — ChannelInfo.ChannelStatus is "CREATING", so the channel is not in Active status
3. Immediately POST /getSignalingChannelEndpoint {"ChannelARN": "<the ARN>", "SingleMasterChannelEndpointConfiguration": {"Protocols": ["HTTPS"], "Role": "MASTER"}} — answers HTTP 200 with a ResourceEndpointList, although the operation declares ResourceInUseException and its own header states that error is for a ChannelARN "not in Active status"
4. POST /updateSignalingChannel {"ChannelARN": "<the ARN>", "CurrentVersion": "<the version just read>", "SingleMasterConfiguration": {"MessageTtlSeconds": 90}} to put the channel into UPDATING, then repeat step 3 — still 200
5. Compare with POST /updateMediaStorageConfiguration against the same non-ACTIVE channel, which refuses 400 ResourceInUseException ("The channel/stream is currently not available for this operation because it is being updated.") from the identical state
