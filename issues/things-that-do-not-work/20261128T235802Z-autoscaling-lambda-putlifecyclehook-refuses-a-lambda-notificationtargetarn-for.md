Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: autoscaling__lambda.lifecycle-hook-lambda-target-without-invoke-grant-rejected autoscaling__lambda.lifecycle-hook-lambda-target-without-role-receives-test-notification
Issue-Key: autoscaling__lambda.lifecycle-hook-lambda-target-without-invoke-grant-rejected|run#31|AssertionError|assert got == want, (
Issue-Key: autoscaling__lambda.lifecycle-hook-lambda-target-without-role-receives-test-notification|_put_hook#33|Timeout|raise
Issue-Commit: 2dcf0c744e4b8ef434d64fc8d1d5fa47d35f0bc2

# autoscaling__lambda: PutLifecycleHook refuses a Lambda NotificationTargetARN for a missing RoleARN, so neither the target-publish refusal nor the test notification is reachable (2 causes)

> _Note: this issue was identified against the code base at commit `2dcf0c744e4b8ef434d64fc8d1d5fa47d35f0bc2`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutLifecycleHook

## Description
REOPENS 20261127T094414Z-autoscaling-sns-sqs-putlifecyclehook-with-an-sns-notificationtargetarn.md: its fix left the call refused. That issue asked for the RoleARN/NotificationTargetARN pairing rule on the SNS target path; the rule is now applied to EVERY notification target, including a Lambda function ARN, where AWS does not apply it. Open issue 20261127T094414Z-autoscaling-lambda-2-net-new-causes-a-lambda.md describes the same two checks from the opposite failure mode (the call was then ACCEPTED); it does not carry either check's current replay key and the suite reports both as unowned, so the current behaviour is filed here.

Cause 1 of 2: PutLifecycleHook with a Lambda function as NotificationTargetARN and no RoleARN is refused by the SNS/SQS-only RoleARN rule instead of by the target's own publish probe.
AWS: RoleARN is required only for an SNS or SQS notification target. Smithy (com-amazonaws-autoscaling-autoscaling-2011-01-01) PutLifecycleHookType$RoleARN: "The ARN of the IAM role that allows the Auto Scaling group to publish to the specified notification target. Valid only if the notification target is an Amazon SNS topic or an Amazon SQS queue. Required for new lifecycle hooks, but optional when updating existing hooks." For a Lambda target, Auto Scaling instead publishes a test message as its service-linked role while handling the call; when the function's resource policy does not let arn:aws:iam::<account>:role/aws-service-role/autoscaling.amazonaws.com/AWSServiceRoleForAutoScaling invoke it, the call is refused with HTTP 400, error code ValidationError and the message "Unable to publish test message to notification target <function ARN>. Please check your target configuration and try to put lifecycle hook again." — the fixed text is "Unable to publish test message to notification target " and ". Please check your target configuration and try to put lifecycle hook again.", and the only variable part is the function ARN copied from the request. DescribeLifecycleHooks then lists no hook. PutLifecycleHook models only LimitExceededFault/ResourceContentionFault, so the refusal itself is recorded behavior.
Emulator: the call is refused with ('ValidationError', "'RoleARN' parameter required when 'NotificationTargetARN' parameter is specified") — the SNS/SQS pairing message — regardless of the target's kind, so the Lambda target is never probed and the grant state of the function is never consulted.
Why: a client that wires a Lambda lifecycle-hook target the way AWS accepts it (no RoleARN) can never create the hook here, and a client that tests the permission negative gets a refusal that names the wrong defect: it points at a missing parameter instead of at the function policy that must grant the Auto Scaling service-linked role.
Fix: PutLifecycleHook input validation in the autoscaling handler — scope the RoleARN-required rule to SNS and SQS target ARNs, and move the Lambda target to a publish probe that refuses with the message above.
Traces: autoscaling__lambda.lifecycle-hook-lambda-target-without-invoke-grant-rejected

Cause 2 of 2: a hook whose target is a Lambda function the service-linked role MAY invoke is still refused, so no autoscaling:TEST_NOTIFICATION is ever delivered.
AWS: after lambda:AddPermission grants lambda:InvokeFunction to the Auto Scaling service-linked role, the identical PutLifecycleHook (NotificationTargetARN=<function ARN>, no RoleARN) is accepted; DescribeLifecycleHooks lists the hook with that NotificationTargetARN and with NO RoleARN member, and Auto Scaling invokes the function once with the test notification. Smithy PutLifecycleHookType$NotificationTargetARN: "When you specify a notification target, Amazon EC2 Auto Scaling sends it a test message. Test messages contain the following additional key-value pair: \"Event\": \"autoscaling:TEST_NOTIFICATION\"". The payload also names the group (AutoScalingGroupName) and the caller's account (AccountId); those members are recorded behavior only.
Emulator: the same ValidationError from cause 1 is returned for every attempt. The check retries the refusal with bounded backoff (1+2+4+8+15+15+15 s) and is cut off by the suite's 60 s budget, reported as "Error: Check timed out after 60.0s"; no hook is ever created and no invocation of the function occurs.
Why: the Lambda target is the serverless way to react to launch and terminate transitions. A caller gets neither the hook nor any notification, so hook-driven bootstrap/drain logic cannot be stood up at all, and the failure surfaces as a hang rather than a diagnosable error.
Fix: the same PutLifecycleHook validation, plus the notification-delivery path for a Lambda target — invoke the function with the test-notification payload (Service, Event 'autoscaling:TEST_NOTIFICATION', AutoScalingGroupName, AccountId) when the hook is created, and omit RoleARN from DescribeLifecycleHooks for a hook created without one.
Traces: autoscaling__lambda.lifecycle-hook-lambda-target-without-role-receives-test-notification

## Evidence
Cause 1 — request: put_lifecycle_hook(AutoScalingGroupName=<group>, LifecycleHookName=<hook>, LifecycleTransition='autoscaling:EC2_INSTANCE_TERMINATING', NotificationTargetARN=<lambda function arn>, HeartbeatTimeout=60, DefaultResult='CONTINUE'), RoleARN omitted, the function carrying no invoke grant for the Auto Scaling service-linked role.
Expected: ('ValidationError', 'Unable to publish test message to notification target <function arn>. Please check your target configuration and try to put lifecycle hook again.') and describe_lifecycle_hooks listing no hook.
Actual: AssertionError: a hook whose function lacks an invoke grant was refused with ('ValidationError', "'RoleARN' parameter required when 'NotificationTargetARN' parameter is specified").

Cause 2 — the same call after lambda:AddPermission grants lambda:InvokeFunction to arn:aws:iam::<account>:role/aws-service-role/autoscaling.amazonaws.com/AWSServiceRoleForAutoScaling, with LifecycleTransition='autoscaling:EC2_INSTANCE_LAUNCHING' and DefaultResult='ABANDON'.
Expected: HTTP 200; describe_lifecycle_hooks lists the hook with NotificationTargetARN == the function ARN and no RoleARN key; the function's log group holds a payload whose Event is 'autoscaling:TEST_NOTIFICATION', whose AutoScalingGroupName is the group and whose AccountId is the caller's account.
Actual: the same ValidationError is returned on every retry; replay detail "Error: Check timed out after 60.0s" (the check's bounded retry of that ValidationError consumes the budget). No hook, no invocation.

## Steps to Reproduce
1. Create an IAM role trusted by lambda.amazonaws.com and a python3.13 Lambda function with it; create a launch template and an Auto Scaling group (Min/Max/Desired 0).
2. Without granting any invoke permission, call put_lifecycle_hook(AutoScalingGroupName=<group>, LifecycleHookName=<hook>, LifecycleTransition='autoscaling:EC2_INSTANCE_TERMINATING', NotificationTargetARN=<function arn>, HeartbeatTimeout=60, DefaultResult='CONTINUE'). Observe ValidationError "'RoleARN' parameter required when 'NotificationTargetARN' parameter is specified" instead of ValidationError "Unable to publish test message to notification target <function arn>. Please check your target configuration and try to put lifecycle hook again.".
3. Call lambda add_permission(Action='lambda:InvokeFunction', Principal='arn:aws:iam::<account>:role/aws-service-role/autoscaling.amazonaws.com/AWSServiceRoleForAutoScaling') and repeat the identical put_lifecycle_hook. Observe the same ValidationError instead of HTTP 200, no hook in describe_lifecycle_hooks, and no autoscaling:TEST_NOTIFICATION payload in the function's CloudWatch log group.
