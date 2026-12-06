Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 8bf7c153ac51c318416926f03e1110d6adb8cdd6

# An instance EC2 answered for but reported with no lifecycle state is treated as "EC2 could not be asked at all", so the seeded fallback registry decides the push

_Filed: 2026-12-06T06:57:34Z_
_Operation: SendSerialConsoleSSHPublicKey | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `8bf7c153ac51c318416926f03e1110d6adb8cdd6`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`crate::state::ec2::instance` is the one hop both pushes resolve an instance through. After EC2's `DescribeInstances` answer HAS been read and the instance HAS been found in it (`reported` is in hand, src/state/ec2.rs:148-155), the function returns `InstanceLookup::Unanswered` whenever that reported record carries no readable lifecycle state (`Instance$State` / `InstanceState$Name` absent — both optional members of EC2's own answer).

`InstanceLookup::Unanswered` is documented in the same file as the variant for "EC2 could not be asked at all", and `InstanceLookup::resolve` is documented as reading this service's own registry "ONLY when EC2 could not be asked at all" — which is also what `state::seed_instances` says the registry exists for ("the emulator that mounts this service ALONE, where no service can answer for an instance"). So an instance EC2 DID answer for is decided by the seeded fallback record for that id instead of by EC2's answer:

* for `SendSerialConsoleSSHPublicKey`, the seeded record's `serial_console_supported` and `instance_type` then decide `EC2InstanceTypeInvalidException` (e.g. the seeded `i-0c3d4e5f607182930` is `m3.medium`, serial console NOT supported) while EC2 reported a different instance type entirely; the seeded record's lifecycle state decides `EC2InstanceStateInvalidException`; and its tag set (always `None` for a seeded entry) decides the tag-conditioned half of the IAM decision;
* an id EC2 reported but that is not in the seeded registry is answered `EC2InstanceNotFoundException` even though EC2 answered that it holds it;
* for `SendSSHPublicKey` the same substitution supplies the Availability Zone the caller's `AvailabilityZone` is compared against.

The crate already has the construct for "EC2 answered, but did not establish this fact": `Instance::serial_console_supported: Option<bool>`, which is carried back as unestablished and "refuses nothing". The lifecycle state is instead routed into the variant reserved for "nothing answered at all", which hands the decision to a stale local record rather than keeping EC2's answer.

## Evidence

The variant's own definition — services/service-com-amazonaws-ec2instanceconnect-awsec2instanceconnectservice/src/state/ec2.rs:34-40:
```
    /// EC2 holds an instance with that id: this much of the record it reported.
    Owned(Instance),
    /// EC2 answered, and holds no instance with that id.
    Absent,
    /// EC2 could not be asked at all, so nothing is known about the id.
    Unanswered,
```

The rule `resolve` states and implements — src/state/ec2.rs:46-65:
```
    /// This is the fallback rule, in one place for both pushes: EC2's answer decides — an
    /// instance it reported IS the instance the push is served against, and an id it
    /// answered "absent" for is not found whatever this service's own registry holds — and
    /// the fallback registry ([`super::seed_instances`]) is read ONLY when EC2 could not be
    /// asked at all.
...
            Self::Unanswered => fallback.lock().instance(instance_id).cloned(),
```

The code that breaks it, on a path where EC2's answer has already been read and the instance found in it — src/state/ec2.rs:148-171:
```
    let Some(reported) = described
        .reservations()
        .iter()
        .flat_map(|reservation| reservation.instances())
        .find(|reported| reported.instance_id() == Some(instance_id))
    else {
        return InstanceLookup::Absent;
    };

    // The lifecycle state decides every other answer, so a value this service cannot read
    // establishes nothing rather than standing in for a state EC2 did not name.
    let Some(state) = reported
        .state()
        ...
    else {
        ::tracing::debug!(... "Amazon EC2 reported the instance of a key push in no lifecycle state this service knows");
        return InstanceLookup::Unanswered;
    };
```
Note the log line itself says "Amazon EC2 reported the instance" — i.e. EC2 was asked and answered — immediately before returning the variant that means it was not.

The module doc that reserves that variant for a mounted-alone emulator — src/state/ec2.rs:15-20:
```
//! What EC2 answers decides the push: an instance it reports is the instance the push is
//! served against, and an id it does not hold is `EC2InstanceNotFoundException`. Only when
//! EC2 cannot be asked AT ALL — an emulator with no EC2 mounted, where no service can
//! answer for an instance — is nothing known
//! ([`InstanceLookup::Unanswered`]), and the caller falls back to this service's own
//! registry
```
and what the fallback records are for — src/state.rs:580-585:
```
/// An instance is EC2's resource and a push asks EC2 about the id it names ([`ec2`]), so in
/// an emulator that mounts EC2 these records are not what decides a push. They exist for
/// the emulator that mounts this service ALONE, where no service can answer for an
/// instance and an empty registry would answer 404 for every push: four instances that
/// between them reach every branch the two operations have (running Nitro, stopped, running
/// but not serial-console capable, terminated).
```

The sibling reading of a fact EC2 answered without establishing, in the same function — src/state/ec2.rs:177-183 and state.rs:444-455:
```
    let serial_console_supported = instance_type_is_nitro(ctx, region, &instance_type).await;
```
```
    /// TRUE only where the capability is established as absent ... A capability nothing established
    /// ([`Instance::serial_console_supported`] `None`) refuses nothing
```

The handler this reaches — src/ops/send_serial_console_ssh_public_key.rs:295-300:
```
        let owner_access = crate::state::ec2::serial_console_access_enabled(ctx, &region).await;
        let owner_says = crate::state::ec2::instance(ctx, &region, &input.instance_id).await;
        let found = owner_says.resolve(&input.instance_id, &store);
```

Test coverage: `tests/all/ec2_owned_instances.rs` drives both pushes against instances EC2 holds, but every row there launches through `RunInstances` so EC2 always reports a state (`tests/all/ec2_owned_instances.rs:7-19`, `162-200`); no row covers an EC2 answer whose `Instance$State` is absent, and no comment in the crate justifies letting the seeded registry decide such a push.

## Steps to Reproduce

1. Read src/state/ec2.rs:34-40 and 46-65: `InstanceLookup::Unanswered` means "EC2 could not be asked at all", and it is the ONLY variant on which `resolve` reads this service's own seeded registry.
2. Read src/state/ec2.rs:148-171: the instance has already been located inside EC2's `DescribeInstances` answer (`reported`), yet when that record carries no `Instance$State` / `InstanceState$Name` the function returns `InstanceLookup::Unanswered`.
3. Follow it into src/ops/send_serial_console_ssh_public_key.rs:296-297 (`owner_says.resolve(...)`): the push is now decided by `state::seed_instances()` (src/state.rs:589-625) for that id — its lifecycle state, its `instance_type`, its `serial_console_supported` and its (absent) tag set — instead of by what EC2 reported.
4. Consequence: for an id EC2 answered for without a lifecycle state, the serial-console push answers `EC2InstanceTypeInvalidException` naming the SEEDED instance type (`m3.medium`) where EC2 reported another, or `EC2InstanceNotFoundException` for an id EC2 said it holds; and `SendSSHPublicKey` compares the caller's `AvailabilityZone` against the seeded zone instead of EC2's.
5. Contrast with src/state/ec2.rs:177-183 and src/state.rs:444-455, where the other fact EC2 may answer without establishing (`serial_console_supported`) is carried back INSIDE the `Owned` record as unestablished and "refuses nothing", rather than discarding EC2's whole answer.
