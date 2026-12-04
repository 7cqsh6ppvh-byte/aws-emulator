Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: appsync.channel-namespace-crud-lifecycle
Issue-Shape-Id: com.amazonaws.appsync#AWSDeepdishControlPlaneService
Issue-Key: appsync.channel-namespace-crud-lifecycle|run#14|AssertionError|assert updated["lastModified"] > first_modified, (
Issue-Commit: e97df056800f4bf10d7ae9c63ef6f09e500fc4bd

# appsync UpdateChannelNamespace does not re-stamp ChannelNamespace$lastModified — it keeps the creation timestamp

> _Note: this issue was identified against the code base at commit `e97df056800f4bf10d7ae9c63ef6f09e500fc4bd`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateChannelNamespace

## Description
Cause 1 of 1: UpdateChannelNamespace mutates a channel namespace's auth modes but leaves the stored ChannelNamespace$lastModified at the value minted by CreateChannelNamespace, so the timestamp never advances across a successful update.

AWS: Smithy (com.amazonaws.appsync#ChannelNamespace) models two distinct timestamps on the resource: `created` — "The date and time that the ChannelNamespace was created" — and `lastModified` — "The date and time that the ChannelNamespace was last changed." UpdateChannelNamespace returns an UpdateChannelNamespaceResponse carrying that same ChannelNamespace shape. Because `lastModified` is defined as the time of the last CHANGE (as opposed to `created`, the time of creation), a successful UpdateChannelNamespace that actually changes the resource must set `lastModified` to the time of that change, so it is strictly later than the value a GetChannelNamespace taken before the update returned, whenever the update lands in a later clock tick. Real AWS returns the advanced value both in the UpdateChannelNamespace response and in a subsequent GetChannelNamespace. The timestamp's concrete value is of course per-run; the requirement is that it is re-stamped on change, and therefore strictly greater than the pre-update value. No status/error code is involved — both calls succeed (HTTP 200).

Emulator: the update itself is applied (the response's subscribeAuthModes correctly comes back with two entries, API_KEY and AWS_IAM), but the returned ChannelNamespace$lastModified is byte-for-byte the value GetChannelNamespace returned before the update. The check deliberately polls the wall clock until it has passed the captured lastModified second before issuing the update, so the two timestamps landing on the same second is not a clock-granularity artifact — the field is simply never rewritten. Replay output: `AssertionError: expected lastModified to strictly advance on update: first=2026-12-02 00:09:00+00:00 updated=2026-12-02 00:09:00+00:00` (the specific instant is a per-run value; the defect is first == updated).

Why: a client relying on AWS's behavior uses lastModified as the resource's change marker — to drive caches and "last changed" displays, to decide whether a locally held copy of a channel namespace is stale, to order concurrent reconciler passes, and to confirm an UpdateChannelNamespace actually took effect. Against this emulator that marker is frozen at creation time, so every such client concludes the namespace has never been modified: caches are never invalidated, drift detectors report no change after a real change, and reconcilers that gate a retry or a downstream step on an advanced lastModified either loop forever or skip the step. The resource's `created` and `lastModified` also become indistinguishable, collapsing two separately modeled fields into one.

Fix: the UpdateChannelNamespace handler's state mutation in the appsync service crate (services/service-com-amazonaws-appsync-awsdeepdishcontrolplaneservice). Where it writes the new subscribeAuthModes/publishAuthModes/codeHandlers/handlerConfigs onto the stored ChannelNamespace record, it must also set that record's `lastModified` to the current service time, leaving `created` untouched, and serialize the refreshed value into the UpdateChannelNamespace response as well as into later GetChannelNamespace/ListChannelNamespaces reads of the same resource.

Traces: appsync.channel-namespace-crud-lifecycle (create -> get -> update -> delete -> get lifecycle; fails at the post-update lastModified assertion, after the auth-mode change itself verified correctly).

## Evidence
Check: appsync.channel-namespace-crud-lifecycle (verdict: mismatch), check_appsync_channel_namespace_crud_lifecycle.py line 79.

Sequence exercised:
1. CreateApi with an eventConfig whose authProviders are [API_KEY, AWS_IAM] -> apiId.
2. CreateChannelNamespace(apiId, name, subscribeAuthModes=[API_KEY], publishAuthModes=[API_KEY]) -> 200.
3. GetChannelNamespace(apiId, name) -> 200; capture lastModified as `first`.
4. Poll the wall clock (bounded, 10s) until now > first, guaranteeing the next call lands in a strictly later second.
5. UpdateChannelNamespace(apiId, name, subscribeAuthModes=[API_KEY, AWS_IAM]) -> 200.

Expected (AWS): the response's channelNamespace.subscribeAuthModes has 2 entries AND channelNamespace.lastModified > `first`, because Smithy defines ChannelNamespace$lastModified as "the date and time that the ChannelNamespace was last changed" and step 5 changed it.

Actual (emulator): subscribeAuthModes has 2 entries (the mutation applied), but lastModified is unchanged from step 3:

  AssertionError: expected lastModified to strictly advance on update: first=2026-12-02 00:09:00+00:00 updated=2026-12-02 00:09:00+00:00

The two instants are identical even though step 4 proved the clock had already moved past `first` before the update was issued, so this is not timestamp-granularity rounding: UpdateChannelNamespace does not write lastModified at all. (The datetime shown is a per-run value; the requirement asserted is only the strict ordering first < updated.)

## Steps to Reproduce
1. CreateApi(name=<unique>, eventConfig={authProviders:[{authType:API_KEY},{authType:AWS_IAM}], connectionAuthModes:[{authType:API_KEY}], defaultPublishAuthModes:[{authType:API_KEY}], defaultSubscribeAuthModes:[{authType:API_KEY}]}) and note apiId.
2. CreateChannelNamespace(apiId=apiId, name=<unique, letters/digits/hyphens only>, subscribeAuthModes=[{authType:API_KEY}], publishAuthModes=[{authType:API_KEY}]).
3. GetChannelNamespace(apiId=apiId, name=<name>) and record channelNamespace.lastModified as FIRST.
4. Sleep/poll until the wall clock is strictly past FIRST (a second or two is enough).
5. UpdateChannelNamespace(apiId=apiId, name=<name>, subscribeAuthModes=[{authType:API_KEY},{authType:AWS_IAM}]).
6. Observe the response: subscribeAuthModes correctly holds 2 entries, but channelNamespace.lastModified still equals FIRST. Against real AWS it is strictly greater than FIRST. A follow-up GetChannelNamespace shows the same stale value.

Replay with: run the behavioral check appsync.channel-namespace-crud-lifecycle.
