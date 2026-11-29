Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 8ce01863317bcd010455012273e5b1cf776046d1

# An instance EC2 reports with no Placement zone is given the empty string as its Availability Zone, so every zone the caller can name is refused

_Filed: 2026-11-29T12:56:11Z_
_Operation: SendSSHPublicKey | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `8ce01863317bcd010455012273e5b1cf776046d1`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`crate::state::ec2::instance` builds the `Instance` record both handlers decide against. For the instance's Availability Zone it substitutes the empty string when EC2's `DescribeInstances` answer carries no `Placement` (or no `Placement$AvailabilityZone`) — `.unwrap_or_default()` — and hands that empty string on as if it were the zone EC2 reported.

`SendSSHPublicKey` then compares the `AvailabilityZone` the caller named against that value (`if zone != instance.availability_zone`). Since the modelled `AvailabilityZone` member has `@length 6..32` and must satisfy `^(\w+-){2,3}\d+\w+$`, no value a caller can legally send can ever equal the empty string, so EVERY `AvailabilityZone` is refused with `InvalidArgsException` — including the instance's real one — and the refusal message quotes a zone nobody reported ("... which was launched in " with a blank).

The defect is that an UNESTABLISHED fact is converted into a positive fact that then decides a refusal. The very same function refuses to do that for the other two facts it reads out of the same EC2 answer: an unreadable lifecycle state yields `InstanceLookup::Unanswered` ("establishes nothing rather than standing in for a state EC2 did not name"), and a tag EC2 reports only half of makes the whole tag set unknown precisely because "inventing an empty string for the missing half would state a pair EC2 did not report". The zone is read the opposite way, with no comment anywhere in the crate justifying the difference.

## Evidence

The code that invents the value — `services/service-com-amazonaws-ec2instanceconnect-awsec2instanceconnectservice/src/state/ec2.rs:185-191`:
```
    InstanceLookup::Owned(Instance {
        instance_id: instance_id.to_string(),
        availability_zone: reported
            .placement()
            .and_then(|placement| placement.availability_zone())
            .unwrap_or_default()
            .to_string(),
```

The sibling reading of an unestablished fact, 25 lines above — `src/state/ec2.rs:156-170`:
```
    // The lifecycle state decides every other answer, so a value this service cannot read
    // establishes nothing rather than standing in for a state EC2 did not name.
    let Some(state) = reported
        .state()
        ...
        return InstanceLookup::Unanswered;
    };
```

The rule the same file states for exactly this situation — `src/state/ec2.rs:205-209` (doc of `known_tags`):
```
/// A tag EC2 reports without a key or without a value is not a
/// `(key, value)` pair an authorization clause can be decided against, and inventing an empty
/// string for the missing half would state a pair EC2 did not report, so a reported set
/// carrying one is not known: none of it is published, rather than a set with that tag
/// dropped being passed off as the complete one.
```

What the invented empty zone causes — `src/ops/send_ssh_public_key.rs:375-392`:
```
        // `AvailabilityZone` is optional (the service resolves the zone itself when it is
        // absent), and a value naming no zone at all was already refused for its name above.
        // A value that DOES name a zone, but not the instance's, is likewise a parameter
        // that is not valid: `InvalidArgsException`, HTTP 400.
        if let Some(zone) = input.availability_zone.as_deref() {
            if zone != instance.availability_zone {
                return Err(SendSSHPublicKeyErrorModeled::InvalidArgsException(
                    InvalidArgsException {
                        message: Some(format!(
                            "AvailabilityZone {zone} is not the Availability Zone of instance \
                             {}, which was launched in {}",
                            instance.instance_id, instance.availability_zone
```

That no legal input can equal the empty string is the model's own constraint on the member — `OPERATIONS.md:35`: "`AvailabilityZone` (string, len 6..32, pattern ^(\w+-){2,3}\d+\w+$)".

Test coverage: `tests/all/instance_connect_key_push.rs:350` (`an_availability_zone_is_accepted_only_when_it_is_the_instances_own`) and `tests/all/error_status_and_input_constraints.rs:956` (`an_availability_zone_that_names_a_zone_is_compared_with_the_instances_own`) only register fixtures that DO carry a zone (`Instance::new(INSTANCE_ID, "us-east-1a", ...)`, `error_status_and_input_constraints.rs:74-85`), and `tests/all/ec2_owned_instances.rs:337-344` only exercises an EC2 answer that DOES report a placement zone. No row covers an EC2 answer without one, and no comment in the crate justifies refusing against a zone EC2 did not report.

## Steps to Reproduce

1. Read `src/state/ec2.rs:185-191`: the `Instance` handed to the handler takes `availability_zone` from `reported.placement().and_then(|p| p.availability_zone()).unwrap_or_default()`, i.e. the empty string when EC2's `DescribeInstances` answer carries no `Placement` / no `Placement$AvailabilityZone`.
2. Read `src/ops/send_ssh_public_key.rs:379-392`: the caller's `AvailabilityZone` is compared with that value and any difference is refused as `InvalidArgsException`.
3. Note from `OPERATIONS.md:35` that `AvailabilityZone` is constrained to `len 6..32` with pattern `^(\w+-){2,3}\d+\w+$`, so the boundary validator admits no value that could equal the empty string.
4. Consequence: for a RUNNING instance EC2 reports without a placement zone, `SendSSHPublicKey` with any `AvailabilityZone` is answered `InvalidArgsException` with the message "AvailabilityZone <zone> is not the Availability Zone of instance <id>, which was launched in " (blank zone), and no key is stored — while the same function treats an unreadable lifecycle state as `Unanswered` (`src/state/ec2.rs:156-170`) and an incompletely reported tag set as not known (`src/state/ec2.rs:205-215`) rather than inventing a value to refuse on.
