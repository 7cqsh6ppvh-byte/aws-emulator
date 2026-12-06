Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ec2.run-instances-both-availability-zone-and-zone-id-rejected
Issue-Shape-Id: com.amazonaws.ec2#AmazonEC2
Issue-Key: ec2.run-instances-both-availability-zone-and-zone-id-rejected|run#10|AssertionError|assert (code, message) == _BOTH_ZONE_FIELDS, (
Issue-Commit: bec8f2975afe0f4437e2d77bf6b289cc3dc2347e

# RunInstances: the InvalidParameterCombination message for Placement.AvailabilityZone + AvailabilityZoneId is re-worded

> _Note: this issue was identified against the code base at commit `bec8f2975afe0f4437e2d77bf6b289cc3dc2347e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
RunInstances

## Description
Cause 1 of 1: RunInstances refuses a Placement that names both AvailabilityZone and AvailabilityZoneId with the right error code but the wrong message text.

AWS: Smithy (services/service-com-amazonaws-ec2-amazonec2/smithy-model/com-amazonaws-ec2-amazonec2.json) — shape `com.amazonaws.ec2#Placement`, members `AvailabilityZone` (xmlName `availabilityZone`) and `AvailabilityZoneId` (xmlName `availabilityZoneId`); both members document the rule verbatim: "On input, you can specify AvailabilityZone or AvailabilityZoneId, but not both. If you specify neither one, Amazon EC2 automatically selects an Availability Zone for you." The recorded AWS refusal for RunInstances with both members set is HTTP 400, error code `InvalidParameterCombination`, message exactly: "AvailabilityZone and AvailabilityZoneId can't be used together. Specify only one of these parameters." The whole message is FIXED text — it contains no value taken from the request or from state, so there is nothing per-run in it; it must be reproduced character for character, including the PascalCase member names `AvailabilityZone`/`AvailabilityZoneId` as the model spells them and the closing sentence "Specify only one of these parameters.". The refusal holds even when the two fields agree on the same zone.

Emulator: the status and the code are right (`InvalidParameterCombination`), but the message is a different sentence: "The parameter availabilityZone cannot be used with the parameter availabilityZoneId". It uses the lowerCamel wire names instead of the member names AWS prints, re-words the rule as "The parameter X cannot be used with the parameter Y", and drops the "Specify only one of these parameters." sentence entirely.

Why: a client that matches on the refusal text — an SDK retry/branching policy, a CDK/Terraform error classifier, a test asserting the documented refusal, or an operator reading the message — does not recognize the emulator's sentence as AWS's AvailabilityZone/AvailabilityZoneId conflict. Because the code matches, the mismatch is silent: the call is refused as expected but the diagnosis a human or tool reads is wrong, and any assertion on AWS's wording fails against the emulator while passing against AWS.

Fix: the RunInstances handler's placement validation (the Placement input validation for the AvailabilityZone/AvailabilityZoneId mutual exclusion) must emit AWS's exact message string with the `InvalidParameterCombination` code; the error construction site for this check is what needs to change, not the code classification.

Traces: behavioral check `ec2.run-instances-both-availability-zone-and-zone-id-rejected`. The check sets Placement={'AvailabilityZone': <zone-name>, 'AvailabilityZoneId': <zone-id>} for the same zone on a RunInstances into a subnet in that zone, and asserts the (code, message) pair; it then confirms the refused launch created nothing and that naming only AvailabilityZoneId launches normally (both of those parts already pass).

## Evidence
Check: ec2.run-instances-both-availability-zone-and-zone-id-rejected (verdict: mismatch)

Assertion from the replay:
  AssertionError: naming both AvailabilityZone='us-west-2a' and AvailabilityZoneId='usw2-az2', which agree on the same zone, must still be refused ('InvalidParameterCombination', "AvailabilityZone and AvailabilityZoneId can't be used together. Specify only one of these parameters."); got 'InvalidParameterCombination': 'The parameter availabilityZone cannot be used with the parameter availabilityZoneId'

Expected (AWS):
  HTTP 400
  Code:    InvalidParameterCombination
  Message: AvailabilityZone and AvailabilityZoneId can't be used together. Specify only one of these parameters.
           (entirely fixed text — no request- or state-derived values)

Actual (emulator):
  Code:    InvalidParameterCombination   (correct)
  Message: The parameter availabilityZone cannot be used with the parameter availabilityZoneId   (diverges)

Model citation: com.amazonaws.ec2#Placement members AvailabilityZone and AvailabilityZoneId both document "On input, you can specify AvailabilityZone or AvailabilityZoneId, but not both."

## Steps to Reproduce
1. Create a VPC (e.g. CidrBlock 10.81.0.0/16) and a subnet in an available zone that offers t3.micro.
2. Resolve that zone's ZoneName and ZoneId via DescribeAvailabilityZones / DescribeInstanceTypeOfferings.
3. Call RunInstances with ImageId=<an AL2023 AMI>, InstanceType=t3.micro, MinCount=1, MaxCount=1, SubnetId=<the subnet>, and Placement={"AvailabilityZone": <ZoneName>, "AvailabilityZoneId": <ZoneId>} — both naming the SAME zone.
4. Observe the error code and message. Expected: InvalidParameterCombination with message "AvailabilityZone and AvailabilityZoneId can't be used together. Specify only one of these parameters." Observed: InvalidParameterCombination with message "The parameter availabilityZone cannot be used with the parameter availabilityZoneId".
5. Re-replay the behavioral check ec2.run-instances-both-availability-zone-and-zone-id-rejected to confirm.
