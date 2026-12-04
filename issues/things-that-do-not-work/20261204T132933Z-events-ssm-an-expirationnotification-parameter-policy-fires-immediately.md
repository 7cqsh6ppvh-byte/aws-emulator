Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: events__ssm.parameter-expiration-notification-policy-event-arrives-before-expiry
Issue-Key: events__ssm.parameter-expiration-notification-policy-event-arrives-before-expiry|run#35|AssertionError|assert sent_at >= notify_at - datetime.timedelta(seconds=5), (
Issue-Commit: 09e9e409f77b611caa03786263292e5d81324a1b

# events__ssm: an ExpirationNotification parameter policy fires immediately at PutParameter time instead of at (Expiration − Before×Unit), so the 'Parameter Store Policy Action' event arrives ~1 day early

> _Note: this issue was identified against the code base at commit `09e9e409f77b611caa03786263292e5d81324a1b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutParameter

## Description
Cause 1 of 1: the SSM parameter-policy scheduler does not compute an ExpirationNotification policy's due time. It emits the 'Parameter Store Policy Action' event at the moment PutParameter stores the parameter, rather than at the policy's instant (the Expiration policy's Timestamp minus the ExpirationNotification policy's Before x Unit lead time). Failing check: events__ssm.parameter-expiration-notification-policy-event-arrives-before-expiry (verdict mismatch).

AWS: Smithy (com.amazonaws.ssm#AmazonSSM) PutParameter accepts Tier (ParameterTier, here 'Advanced') and Policies (ParameterPolicies, @length min 1 max 4096) holding the policy JSON; Policies is an opaque string and the event emission itself is not modelled, so the scheduling rule is recorded/documented behavior only (Parameter Store policies + Parameter Store EventBridge documentation, referenced by the check). An Advanced-tier parameter carrying an Expiration policy with Attributes.Timestamp = T plus an ExpirationNotification policy with Attributes {Before: n, Unit: Minutes|Hours|Days} publishes exactly ONE event onto the DEFAULT event bus at the instant (T - n x Unit) — not before it, and strictly before T — with source 'aws.ssm', detail-type 'Parameter Store Policy Action', resources [the parameter's ARN], and a detail carrying parameter-name (the parameter's name), parameter-type (its type), policy-type 'ExpirationNotification', action-status 'SUCCESS' and policy-content equal to the policy document as written. The parameter still exists and still reads its stored value after the notification fires, and NO 'Expiration' policy-action event is published until T itself. The due instant is derived from the request (the Expiration Timestamp and the Before/Unit pair); no single run's clock value is part of the requirement.

Emulator: the event IS published and IS routed to a rule patterned on {"source":["aws.ssm"],"detail-type":["Parameter Store Policy Action"],"detail":{"parameter-name":[<the parameter>]}}, and its source, detail-type and detail.parameter-name are all correct — but its `time` is the moment of the PutParameter call, not the policy's instant. In the replay the parameter was written with an Expiration Timestamp one day and two minutes out and an ExpirationNotification of Before='1' Unit='Days', so the notification was due 120 s after the write; the delivered event carried time 2026-12-04T13:04:19Z against a due instant of 2026-12-04T13:06:16.000Z, i.e. it was emitted ~2 minutes (one whole Days-lead-time period) early, essentially synchronously with the write. Hypothesis: the ExpirationNotification handler publishes on the write path and never schedules against (Expiration Timestamp - Before x Unit), so the lead time is read for validation only and discarded.

Why: a client relying on AWS's behavior treats this event as the signal that a credential/parameter is about to expire and rotates on it. Fired at write time the warning is indistinguishable from the creation itself: every rotation pipeline rotates immediately and then gets no warning at the moment the parameter actually nears expiry, so the parameter silently expires unrotated. Any consumer that keys off the event's `time`, or that asserts the notification lands inside the window (due instant, Expiration Timestamp), sees a timestamp outside that window.

Fix: the ssm parameter-policy scheduler — the due-time computation for ExpirationNotification (Expiration Timestamp minus Before x Unit, for every accepted Unit spelling) and the point at which its policy-action event is emitted; it must be published when that instant passes, not from the PutParameter handler.

Context: open issues 20261203T073943Z-events-ssm-an-expirationnotification-parameter-policy-emits-no.md, 20261201T091607Z-events-ssm-an-expirationnotification-policy-with-an-hours-cafc3a.md and 20261130T095817Z-events-ssm-3-causes-the-opsitem-create-event.md (cause 2) all record the sibling check events__ssm.expiration-notification-policy-emits-policy-action-event-before-expiry, where NO event is emitted at all. None of them carries this check's replay key, and this is the opposite failure mode: here the emission exists and is routed correctly, and what is wrong is WHEN it happens. Fixing the missing emission alone will not make this check pass, and a fix that emits on the write path will satisfy those issues while leaving this one broken.

Traces: events__ssm.parameter-expiration-notification-policy-event-arrives-before-expiry.

## Evidence
Check events__ssm.parameter-expiration-notification-policy-event-arrives-before-expiry — verdict: mismatch.

Expected (AWS): for a parameter written with Policies = [{"Type":"Expiration","Version":"1.0","Attributes":{"Timestamp":T}}, {"Type":"ExpirationNotification","Version":"1.0","Attributes":{"Before":"1","Unit":"Days"}}] where T = (notification instant + 1 day), the routed event satisfies:
  source      = 'aws.ssm'
  detail-type = 'Parameter Store Policy Action'
  detail.parameter-name = the parameter's name
  detail.policy-type    = 'ExpirationNotification'
  time        >= (T - 1 day), i.e. >= the notification instant, and time < T
and no 'Expiration' policy-action event arrives before T; ssm:GetParameter still returns the stored value afterwards.

Actual (emulator): the event is delivered with the correct source, detail-type and parameter-name, but its `time` precedes the notification instant:
  File "check_events__ssm_parameter_expiration_notification_policy_event_arrives_before_expiry.py", line 137, in run
    assert sent_at >= notify_at - datetime.timedelta(seconds=5), (
  AssertionError: notification sent at 2026-12-04T13:04:19Z, before its instant 2026-12-04T13:06:16.000Z

The two instants above are this run's clock values and are not themselves the requirement; the requirement is that the event's `time` is not earlier than (Expiration Timestamp - Before x Unit), which in this configuration is 120 s after the PutParameter call, whereas the emulator emitted 3 s after it. The check's earlier assertions — that DescribeParameters reports Tier 'Advanced' and both stored policy types, that FailedEntryCount == 0 on PutTargets, and that the event's source/detail-type/parameter-name are right — all passed, so the only divergence is the emission instant.

## Steps to Reproduce
1. sqs:CreateQueue; sqs:SetQueueAttributes with a Policy allowing Principal {"Service":"events.amazonaws.com"} sqs:SendMessage on the queue ARN, conditioned on the rule ARN.
2. events:PutRule on the default bus, State=ENABLED, EventPattern {"source":["aws.ssm"],"detail-type":["Parameter Store Policy Action"],"detail":{"parameter-name":["/<base>/rotation-key"]}}; events:PutTargets that queue on the rule (assert FailedEntryCount == 0).
3. Let NOTIFY = now + 120 s and EXPIRES = NOTIFY + 1 day. ssm:PutParameter Name='/<base>/rotation-key', Value='v1', Type='String', Tier='Advanced', Policies=[{"Type":"Expiration","Version":"1.0","Attributes":{"Timestamp":EXPIRES}},{"Type":"ExpirationNotification","Version":"1.0","Attributes":{"Before":"1","Unit":"Days"}}].
4. sqs:ReceiveMessage (WaitTimeSeconds=10) until a body whose detail.policy-type == 'ExpirationNotification' arrives, and read its `time`.
   Expected: the message does not appear until NOTIFY passes, and its `time` is >= NOTIFY and < EXPIRES.
   Emulator: the message is already in the queue within a few seconds of step 3, carrying a `time` of roughly the PutParameter instant — about one full lead-time period before NOTIFY.
5. ssm:GetParameter Name='/<base>/rotation-key' — the value must still read 'v1' (it does; only the emission instant diverges).
