Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: events__ssm.expiration-notification-policy-emits-policy-action-event-before-expiry
Issue-Key: events__ssm.expiration-notification-policy-emits-policy-action-event-before-expiry|_statuses#29|Timeout|for page in ssm.get_paginator("describe_parameters").paginate(
Issue-Commit: 32a84f6563fb23d935f65003e0d1e6c575124928

# events__ssm: an ExpirationNotification parameter policy emits no 'Parameter Store Policy Action' event, so an EventBridge rule on it delivers nothing before expiry

> _Note: this issue was identified against the code base at commit `32a84f6563fb23d935f65003e0d1e6c575124928`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutParameter

## Description
Cause 1 of 1: an Advanced-tier parameter whose Policies carry an Expiration policy plus an ExpirationNotification policy never publishes the 'Parameter Store Policy Action' event on the default event bus, so an EventBridge rule matched on that detail-type and parameter name delivers nothing to its SQS target and the notification is never observable. Failing check: events__ssm.expiration-notification-policy-emits-policy-action-event-before-expiry (verdict mismatch, 'Check timed out after 60.0s' while the check was still draining the rule's queue waiting for the two parameters' events).

AWS: Smithy (com.amazonaws.ssm#AmazonSSM): PutParameter carries Tier (ParameterTier, 'Advanced') and Policies (ParameterPolicies) holding the policy JSON; the event emission itself is not modelled, so this is recorded/documented behavior only (parameter-policies and Parameter Store EventBridge documentation). Parameter Store evaluates stored policies periodically, and when an ExpirationNotification falls due — the parameter's Expiration Timestamp minus the policy's Before/Unit lead time — it puts ONE event on the DEFAULT bus with source 'aws.ssm', detail-type 'Parameter Store Policy Action', resources = [that parameter's ARN] and account = the caller's account, whose detail carries parameter-name (the parameter's name), parameter-type (its type, 'String' here), policy-type 'ExpirationNotification', action-status 'SUCCESS' and policy-content equal to the ExpirationNotification policy exactly as written. The event's time is strictly before the Expiration timestamp, and the parameter still exists and still reads its value afterwards. This holds both for a lead time expressed in Hours and for one expressed in Days.

Emulator: nothing is published. The check creates a rule on {source: [aws.ssm], detail-type: ['Parameter Store Policy Action'], detail: {parameter-name: [<both names>]}} with an SQS target whose queue policy grants events.amazonaws.com sqs:SendMessage, puts two Advanced-tier parameters (lead times '1' Hours and '1' Days, each with an Expiration timestamp one lead time beyond its due moment) and then drains the queue; no message ever arrives and the check is killed at the suite's 60s budget, so neither the envelope, the detail fields, the pre-expiry ordering nor the policy statuses can be observed.

Why: ExpirationNotification exists so an operator can rotate a credential before it expires, and this event is its only observable. On the emulator every rotation/alerting pipeline built on it stays silent and a parameter simply expires with no warning.

Fix: the SSM parameter-policy enforcement path (the periodic scan that evaluates a parameter's stored Policies) must, when an ExpirationNotification falls due, publish the 'Parameter Store Policy Action' event onto the default event bus with the envelope and detail described above; the EventBridge routing layer already delivers matching default-bus events for other sources.

Context: open issues 20261130T211353Z-events-ssm-an-expirationnotification-policy-with-an-hours.md, 20261201T091607Z-events-ssm-an-expirationnotification-policy-with-an-hours-cafc3a.md and 20261130T095817Z-events-ssm-3-causes-the-opsitem-create-event.md describe this same missing emission, but the suite does not mark this check as owned by any of them (no open issue carries its current replay key), so this instance is reported so that this check is re-replayed with them. It is the same defect, not a new one.

Traces: events__ssm.expiration-notification-policy-emits-policy-action-event-before-expiry.

## Evidence
Check events__ssm.expiration-notification-policy-emits-policy-action-event-before-expiry — verdict: mismatch, 'Check timed out after 60.0s'.

Expected (AWS), once each of the two parameters' notifications falls due, on the default bus:
  source      = 'aws.ssm'
  detail-type = 'Parameter Store Policy Action'
  resources   = [the parameter's ARN]
  account     = the caller's account
  detail.parameter-name = the parameter's name
  detail.parameter-type = 'String'
  detail.policy-type    = 'ExpirationNotification'
  detail.action-status  = 'SUCCESS'
  detail.policy-content = the ExpirationNotification policy exactly as written, i.e. {"Type":"ExpirationNotification","Version":"1.0","Attributes":{"Before":"<n>","Unit":"Hours"}} (respectively "Days")
with the event time strictly before that parameter's Expiration timestamp, the parameter still readable afterwards.

Actual (emulator): sqs:ReceiveMessage on the rule's target queue returns no messages at all for either parameter; the drain loop never sees a parameter name and the check is killed at the 60s budget. The parameter names, ARNs and timestamps are per-run values and are not requirements.

## Steps to Reproduce
1. events:PutRule on the default bus, State=ENABLED, EventPattern {"source": ["aws.ssm"], "detail-type": ["Parameter Store Policy Action"], "detail": {"parameter-name": ["/<base>/hours", "/<base>/days"]}}.
2. sqs:CreateQueue, sqs:SetQueueAttributes with a Policy allowing Principal {"Service": "events.amazonaws.com"} sqs:SendMessage on the queue ARN conditioned on the rule ARN, then events:PutTargets that queue on the rule.
3. ssm:PutParameter Name='/<base>/hours', Value='lead-time', Type='String', Tier='Advanced', Policies=[{"Type":"Expiration","Version":"1.0","Attributes":{"Timestamp":"<due+1h>"}},{"Type":"ExpirationNotification","Version":"1.0","Attributes":{"Before":"1","Unit":"Hours"}}].
4. ssm:PutParameter Name='/<base>/days' likewise with Timestamp '<due+1d>' and Attributes {"Before":"1","Unit":"Days"}.
5. sqs:ReceiveMessage the queue until both parameter names are seen.
   Expected: one 'Parameter Store Policy Action' envelope per parameter, as detailed in Evidence, each delivered before that parameter's Expiration timestamp.
   Emulator: the queue stays empty.
