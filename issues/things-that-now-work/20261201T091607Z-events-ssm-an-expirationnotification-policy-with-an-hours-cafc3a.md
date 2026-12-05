Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: events__ssm.expiration-notification-policy-emits-policy-action-event-before-expiry
Issue-Key: events__ssm.expiration-notification-policy-emits-policy-action-event-before-expiry|_drain#24|Timeout|resp = sqs.receive_message(QueueUrl=url, MaxNumberOfMessages=10, WaitTimeSeconds=5)
Issue-Commit: 9aebd19bb28c84bc8dc4c1c171d000b515c63c54

# events__ssm: an ExpirationNotification policy with an Hours or Days lead time emits no 'Parameter Store Policy Action' event, so no notification ever reaches an EventBridge rule and the policy never finishes

> _Note: this issue was identified against the code base at commit `9aebd19bb28c84bc8dc4c1c171d000b515c63c54`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutParameter

## Description
Cause 1 of 1: an Advanced-tier parameter whose Policies carry an Expiration plus an ExpirationNotification policy never produces the 'Parameter Store Policy Action' event on the default event bus, so a rule scoped to those parameter names delivers nothing to its SQS target and the ExpirationNotification policy's status never advances to Finished. Failing check: events__ssm.expiration-notification-policy-emits-policy-action-event-before-expiry.

AWS: Smithy (ssm): PutParameter accepts Tier (ParameterTier enum, Advanced) and Policies (ParameterPolicies, @length 1..4096) carrying the policy JSON; the event emission itself is not modelled — AWS parameter-policies and Parameter Store EventBridge documentation only. Recorded behavior: Parameter Store enforces policies by periodic scans, and when an ExpirationNotification policy falls due (its parameter's Expiration timestamp minus the policy's Before/Unit lead time) it publishes one event on the DEFAULT bus with source 'aws.ssm', detail-type 'Parameter Store Policy Action', resources = [the parameter's ARN] and account = the caller's account, whose detail carries parameter-name = the parameter's name, parameter-type = its type ('String'), policy-type = 'ExpirationNotification', action-status = 'SUCCESS' and policy-content = the policy JSON exactly as written ({"Type":"ExpirationNotification","Version":"1.0","Attributes":{"Before":"<n>","Unit":"<Hours|Days>"}}). The event's time is strictly before the Expiration timestamp, the parameter still exists and still reads its value afterwards, and DescribeParameters then reports that parameter's policies as ExpirationNotification=Finished with Expiration=Pending. This holds for a lead time expressed in Hours and for one expressed in Days.

Emulator: nothing is published. The check puts two Advanced-tier parameters (lead time '1' Hours and '1' Days, each with an Expiration timestamp one lead-time beyond its due moment), with a rule on {source: [aws.ssm], detail-type: ['Parameter Store Policy Action'], detail: {parameter-name: [<both names>]}} and an SQS target whose policy grants events.amazonaws.com sqs:SendMessage. It drains the queue until both parameter names are seen and is killed at the suite's 60s budget with neither event having arrived (verdict mismatch, 'Check timed out after 60.0s'), so none of the envelope, the detail fields, the pre-expiry ordering, or the Finished/Pending policy statuses can be observed.

Why: ExpirationNotification exists precisely so an operator can rotate a credential before it expires; its only observable is this event. On the emulator the notification never fires, every rotation pipeline built on it is silent, and DescribeParameters keeps reporting the notification policy as not yet finished forever.

Fix: the SSM parameter-policy enforcement path (the periodic policy scan that evaluates stored Policies on a parameter) must, when an ExpirationNotification falls due, publish the 'Parameter Store Policy Action' event onto the default event bus with the envelope and detail above and advance that policy's PolicyStatus to Finished while leaving Expiration Pending and the parameter intact; the EventBridge routing layer already delivers matching default-bus events for other sources. Context: open issue 20261130T211353Z-events-ssm-an-expirationnotification-policy-with-an-hours.md and open issue 20261130T095817Z-events-ssm-3-causes-the-opsitem-create-event.md describe this same missing emission for OTHER checks; neither carries this check's replay key (the suite does not mark this check as owned), so this instance is reported here so that this check is re-replayed with them.

Traces: events__ssm.expiration-notification-policy-emits-policy-action-event-before-expiry (times out in the drain loop that waits for both parameters' events, check lines 36129-36139 of the report listing).

## Evidence
Check events__ssm.expiration-notification-policy-emits-policy-action-event-before-expiry — verdict: mismatch, 'Check timed out after 60.0s'.

Expected (AWS) for each of the two parameters (lead time 1 Hours and 1 Days) once its notification falls due, on the default bus:
  source      = 'aws.ssm'
  detail-type = 'Parameter Store Policy Action'
  resources   = [<parameter ARN from GetParameter>]
  account     = the caller's account
  detail.parameter-name  = the parameter's name
  detail.parameter-type  = 'String'
  detail.policy-type     = 'ExpirationNotification'
  detail.action-status   = 'SUCCESS'
  detail.policy-content  = {"Type":"ExpirationNotification","Version":"1.0","Attributes":{"Before":"1","Unit":"Hours"}} (resp. "Days") — the policy exactly as written
  event time strictly before that parameter's Expiration timestamp
and afterwards DescribeParameters reports {ExpirationNotification: 'Finished', Expiration: 'Pending'} for both parameters, whose values still read back.

Actual (emulator): no 'Parameter Store Policy Action' message ever arrives on the rule's queue — the drain loop sees neither parameter name and the check is killed at the 60s budget, so the policy statuses are never checked either.

## Steps to Reproduce
1. events:PutRule on the default bus with EventPattern {"source": ["aws.ssm"], "detail-type": ["Parameter Store Policy Action"], "detail": {"parameter-name": ["/<base>/hours", "/<base>/days"]}}, State=ENABLED.
2. sqs:CreateQueue a queue, set a Policy allowing Principal {"Service": "events.amazonaws.com"} sqs:SendMessage on its ARN conditioned on the rule ARN, and events:PutTargets that queue.
3. ssm:PutParameter Name='/<base>/hours', Value='lead-time', Type='String', Tier='Advanced', Policies=[{"Type":"Expiration","Version":"1.0","Attributes":{"Timestamp":"<now+1h+lead>"}},{"Type":"ExpirationNotification","Version":"1.0","Attributes":{"Before":"1","Unit":"Hours"}}].
4. ssm:PutParameter Name='/<base>/days' likewise with Timestamp '<now+1d+lead>' and Attributes {"Before":"1","Unit":"Days"}.
5. sqs:ReceiveMessage the queue until both parameter names are seen.
   Expected: one 'Parameter Store Policy Action' envelope per parameter, with source 'aws.ssm', resources [the parameter ARN], detail.policy-type 'ExpirationNotification', detail.action-status 'SUCCESS', detail.parameter-type 'String' and detail.policy-content equal to the ExpirationNotification policy as written, each sent before that parameter's Expiration timestamp.
   Emulator: the queue stays empty.
6. ssm:DescribeParameters filtered on both names: expect each parameter's Policies to report ExpirationNotification='Finished' and Expiration='Pending', and ssm:GetParameter to still return Value 'lead-time'.
