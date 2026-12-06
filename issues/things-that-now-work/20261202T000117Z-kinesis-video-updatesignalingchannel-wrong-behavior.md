Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: e97df056800f4bf10d7ae9c63ef6f09e500fc4bd

# UpdateSignalingChannel mutates a channel in a transient status, skipping the is_active gate its sibling channel operations apply

_Filed: 2026-12-02T00:01:17Z_
_Operation: UpdateSignalingChannel | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `e97df056800f4bf10d7ae9c63ef6f09e500fc4bd`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`UpdateSignalingChannel` resolves the channel, checks `CurrentVersion`, then writes `message_ttl_seconds`, a fresh `Version`, `status = UPDATING` and a new `activates_at` — without ever reading whether the channel is in a status the service serves a mutation in. `SignalingChannel::is_active` exists for exactly this and its doc says it is stated once "so every operation that acts on a channel reads the status one way"; `UpdateMediaStorageConfiguration` and `GetSignalingChannelEndpoint` both read it and answer the modelled `ResourceInUseException`/`CHANNEL_NOT_ACTIVE_MESSAGE` for a non-ACTIVE channel. `UpdateSignalingChannel` declares the same error and applies no such gate.

Two observable consequences inside one activation window: (1) a channel that has never reached `ACTIVE` is moved from `CREATING` to `UPDATING`, a status that claims a create this service has not yet settled, and the create's pending activation instant is overwritten by the update's; (2) the same record, in the same status, is simultaneously refused by `GetSignalingChannelEndpoint` with "The requested channel is not active." while the mutation is served 200 — the crate contradicts itself about whether that channel can be acted on.

The existing version-guard test drives a stale `CurrentVersion` against a freshly created (CREATING) channel and pins 400 `VersionMismatchException` (tests/all/signaling_channel_lifecycle.rs:1929-1959), so the version comparison stays ahead of any status reading; no test pins a 200 for an update of a non-ACTIVE channel with the correct version (tests/all/signaling_channel_lifecycle.rs:1596-1597, 2574-2599 and tests/all/stream_record_state_model.rs:350 all wait for activation first).

## Evidence

The crate states the rule once — src/state.rs:563-576:
  "/// Whether this record is in the ONE status in which the channel is available to be
   /// acted on: [`STATUS_ACTIVE`].
   /// … a channel in one of them is the condition `ResourceInUseException` is modeled for …
   /// reported with [`CHANNEL_NOT_ACTIVE_MESSAGE`]. The companion of [`Stream::is_active`], stated once
   /// here so every operation that acts on a channel reads the status one way."
  `pub fn is_active(&self) -> bool { self.status == STATUS_ACTIVE }`

Siblings that read it — src/ops/update_media_storage_configuration.rs:190 `let channel_active = channel.is_active();` with 249-251: "// The status is read through each record's own `is_active`, so this\n// operation and the readers of a channel's availability state the rule once." and src/ops/get_signaling_channel_endpoint.rs:288-296: `if !channel_active { return Err(… ResourceInUseException { message: Some(crate::state::CHANNEL_NOT_ACTIVE_MESSAGE.to_string()) } …) }`

This handler never reads it — src/ops/update_signaling_channel.rs:182-233: `store.resolve_channel(None, Some(input.channel_arn.as_str()))` → `if input.current_version != channel.version` → `channel.message_ttl_seconds = …; channel.version = version; channel.status = crate::state::STATUS_UPDATING.to_string(); channel.activates_at = Some(::std::time::Instant::now() + crate::state::CHANNEL_ACTIVATION_SPAN);` — no `is_active` call appears anywhere in the file.

The transient window is real and is refused elsewhere — tests/all/signaling_channel_lifecycle.rs:2541-2563: "/// RULE … the asynchronous create leaves a channel in `CREATING` and the asynchronous update leaves it in `UPDATING`, so an endpoint request issued before the clock owes the channel `ACTIVE` is refused as in use" with `answer.error_code() == "ResourceInUseException" && answer.message() == kvs::state::CHANNEL_NOT_ACTIVE_MESSAGE`.

## Steps to Reproduce

1. POST /createSignalingChannel {"ChannelName": "c1"} and immediately POST /describeSignalingChannel — ChannelStatus is CREATING, and ChannelInfo carries the current Version
2. POST /getSignalingChannelEndpoint {"ChannelARN": "<arn>", "SingleMasterChannelEndpointConfiguration": {"Protocols": ["HTTPS"], "Role": "MASTER"}} inside that window — observe 400 ResourceInUseException "The requested channel is not active."
3. POST /updateSignalingChannel {"ChannelARN": "<arn>", "CurrentVersion": "<that version>", "SingleMasterConfiguration": {"MessageTtlSeconds": 90}} in the same window — observe HTTP 200
4. POST /describeSignalingChannel again — the channel that never reached ACTIVE now reports ChannelStatus UPDATING, and its activation instant has been replaced by the update's
