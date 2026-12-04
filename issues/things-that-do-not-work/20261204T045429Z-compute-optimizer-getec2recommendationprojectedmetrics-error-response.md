Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: f3f781280ad34fb1e04245a1ded3d55c983ff50d

# An instanceArn that is not an EC2 instance ARN is refused with the parameter template the crate states this service must never answer

_Filed: 2026-12-04T04:54:29Z_
_Operation: GetEC2RecommendationProjectedMetrics | Class: error-response_

> _Note: this issue was identified against the code base at commit `f3f781280ad34fb1e04245a1ded3d55c983ff50d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The crate refuses "a value that is not an Amazon EC2 instance ARN" in two places, two different ways.

`GetEC2InstanceRecommendations` refuses it with the crate's constant `INVALID_INSTANCE_ARN_MESSAGE` = "Invalid instance arn.", whose own doc says it "states the member that is wrong rather than the value the request carried". The crate's suite for that refusal class declares the generic form `"The value supplied for parameter"` to be "The generic wording this service must never answer: a refusal built from a member name and the value the request carried", and asserts it absent on every row — including the rows where the rejected value is `"not-an-arn"`, an empty string, a truncated ARN, a bare instance id, and well-formed ARNs of other services/resource kinds.

`GetEC2RecommendationProjectedMetrics` takes the very same class of value on its own `instanceArn` member and refuses it with exactly that forbidden template, interpolating the caller's value:

    "The value supplied for parameter instanceArn is not valid: {input.instance_arn} is not the Amazon Resource Name (ARN) of an Amazon EC2 instance."

So one and the same rejected value (`instanceArn: "not-an-arn"`) is answered "Invalid instance arn." by one reader of EC2 instance recommendations and a member-naming, value-echoing sentence by the other. The second also reflects caller-supplied input back into the error body, which the crate's refusal-wording suite states this service never does ("So no refusal reflects caller-supplied input back into the error body"). Note this is NOT the crate-wide picture being ambiguous: the ECS and RDS pairs agree with each other (both the list reader and the projected-metrics reader use the template), so `GetEC2RecommendationProjectedMetrics` is the one surface that contradicts its own sibling over an identical input class.

The already-fixed issue `20261029T172203Z-compute-optimizer-four-client-error-messages-are-emulator` removed this template from four other sites (GetEffectiveRecommendationPreferences' resourceArn, PutRecommendationPreferences' ASG scope, UpdateEnrollmentStatus' status, the export-limit text); this site was left behind.

## Evidence

The refusal that uses the forbidden template — services/service-com-amazonaws-computeoptimizer-computeoptimizerservice/src/ops/get_ec2_recommendation_projected_metrics.rs:226-232:
```
        let Some(parsed) = parsed else {
            return Err(invalid_parameter(format!(
                "The value supplied for parameter instanceArn is not valid: {} is not the \
                 Amazon Resource Name (ARN) of an Amazon EC2 instance.",
                input.instance_arn
            )));
        };
```

The sibling reader of the SAME resource, refusing the SAME class with the crate's constant — src/ops/get_ec2_instance_recommendations.rs:400-404:
```
/// What this operation answers when an `instanceArns` entry is not an Amazon EC2 instance
/// ARN: the constant refusal the real service answers for this condition, which states the
/// member that is wrong rather than the value the request carried — and words `arn` the way
/// Amazon EC2 instance recommendations word it, not the way the member is spelled.
const INVALID_INSTANCE_ARN_MESSAGE: &str = "Invalid instance arn.";
```
and its use — src/ops/get_ec2_instance_recommendations.rs:482-485:
```
    for arn in instance_arns {
        let Some(instance) = crate::state::parse_instance_arn(arn) else {
            return Err(invalid_parameter(INVALID_INSTANCE_ARN_MESSAGE.to_string()));
        };
```

The rule the crate states for this refusal class — tests/all/instance_arn_refusal_wording.rs:3-10:
```
//! The wording of the refusal a recommendation reader answers an instance ARN that is not
//! one.
//!
//! `GetEC2InstanceRecommendations` takes "the Amazon Resource Name (ARN) of the instances for
//! which to return recommendations", and anything else in that list is refused with the
//! service's OWN constant sentence for the condition: one text for every value in the class,
//! naming neither the input member it arrived on nor the value the request carried, and down
//! to the way it words "arn".
```
and the prohibition it asserts — tests/all/instance_arn_refusal_wording.rs:29-32:
```
/// The generic wording this service must never answer: a refusal built from a member name and
/// the value the request carried. Asserted absent on every row below, so a refusal that falls
/// back to a parameter template fails whatever its remaining text says.
const GENERIC_PARAMETER_PREFIX: &str = "The value supplied for parameter";
```
with the sentence it pins — tests/all/instance_arn_refusal_wording.rs:45:
```
    let expected = "Invalid instance arn.";
```

The service-wide statement of the same rule — tests/all/client_refusal_wording.rs:5-9:
```
//! Every refusal of a request this API will not accept carries the service's OWN constant
//! sentence for that refusal class: one text for every request in the class, naming the input
//! member or the rejected value only where that sentence itself does. So no refusal reflects
//! caller-supplied input back into the error body, and none of them varies with the resource
//! type, the Region, the in-flight job or the value that arrived.
```

Test coverage: the projected-metrics suite exercises exactly these inputs but asserts only the status and the error CODE, never the message — tests/all/ec2_recommendation_projected_metrics.rs:771-789 lists the rows "an identifier that is not an ARN", "an ARN that names no instance" and "another account's instance" as `(case, body, 400, "InvalidParameterValueException")`, and the loop at :791-808 asserts `status` and `error_code(&response)` only. So nothing pins the current wording, and correcting it leaves every existing test unchanged.

## Steps to Reproduce

1. Boot the emulator with the Compute Optimizer service mounted and opt the account in: UpdateEnrollmentStatus(status="Active", includeMemberAccounts=false).
2. Call GetEC2InstanceRecommendations with body {"instanceArns": ["not-an-arn"]}. Observe 400 InvalidParameterValueException with message exactly "Invalid instance arn."
3. Call GetEC2RecommendationProjectedMetrics with body {"instanceArn": "not-an-arn", "stat": "Maximum", "period": 3600, "startTime": <t>, "endTime": <t+3600>}.
4. Observe 400 InvalidParameterValueException with message "The value supplied for parameter instanceArn is not valid: not-an-arn is not the Amazon Resource Name (ARN) of an Amazon EC2 instance." — the member name and the caller's value are both echoed, the wording tests/all/instance_arn_refusal_wording.rs:29-32 declares this service must never answer.
5. Repeat step 3 with an Auto Scaling group ARN and with an RDS DB ARN: the same echoing template, where the sibling reader answers the one constant sentence.
