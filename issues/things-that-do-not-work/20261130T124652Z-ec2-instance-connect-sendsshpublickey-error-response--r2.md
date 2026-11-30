Issue-Severity: LOW
Issue-Gap-Class: error-response
Issue-Commit: 4b97d190e3c5ca5afa526c61a3e9414717223f2d

# The lifecycle-state comment in SendSSHPublicKey claims a launching instance is answered 503 EC2InstanceUnavailableException, which the code under it (and the handler's own doc) contradicts

_Filed: 2026-11-30T12:46:52Z_
_Operation: SendSSHPublicKey | Class: error-response_

> _Note: this issue was identified against the code base at commit `4b97d190e3c5ca5afa526c61a3e9414717223f2d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The inline comment that introduces the lifecycle-state gate in `SendSSHPublicKey` states a rule the code directly under it breaks: it says "a launching instance is 'currently unavailable' (HTTP 503)", while `InstanceState::blocks_connect` — the shared mapping the same comment points at — returns `None` for `Pending` (the launching state), so a push at a launching instance is SERVED with `Success: true` and the key is stored. The handler's own module doc one screen above says the opposite of the comment ("an instance that is still LAUNCHING takes the key"), the serial-console handler's module doc says the same, `state.rs` records that the `NotYetAvailable` arm the comment describes is reached by NOTHING, and two integration tests pin `Pending` -> HTTP 200.

The code and the tests are the correct side of this contradiction; the COMMENT is the defect. It is not cosmetic: it is the only text in the crate that asserts a 503 for a launching instance, and it sits immediately above the dead `ConnectBlocked::NotYetAvailable` arm it purports to explain, so a later reader has a documented invitation to make `blocks_connect` map `Pending` to `NotYetAvailable` and thereby break the behaviour the suite pins. The fix is to reword the comment to state the rule the crate actually implements (launching takes the key; the `NotYetAvailable` arm answers a transient unavailability no lifecycle state maps to); no response byte and no test should change.

## Evidence

The false claim — `src/ops/send_ssh_public_key.rs:341-344`:
```
        // ... and it must be in a state a connection can be made to. The mapping from
        // lifecycle state to outcome lives on the state enum, shared with the serial-console
        // push: a launching instance is "currently unavailable" (HTTP 503); one on its way
        // down, stopped or terminated is an invalid state (HTTP 400).
```

The code directly under it, which never produces that answer for a launching instance — `src/state.rs:340-347` (the "state enum" the comment names):
```
    pub fn blocks_connect(self) -> Option<ConnectBlocked> {
        match self {
            Self::Pending | Self::Running => None,
            Self::Stopping | Self::Stopped | Self::ShuttingDown | Self::Terminated => {
                Some(ConnectBlocked::InvalidState)
            }
        }
    }
```
with `src/state.rs:290-292` naming `Pending` as the launching state ("/// Launching; its guest has not come up yet, and a key pushed at it is stored for the guest to be served once it has") and `src/state.rs:337-339`: "An instance that is still LAUNCHING is on its way to `running`: the key it is pushed is stored against it...".

The same handler's own module doc, which says the opposite of its inline comment — `src/ops/send_ssh_public_key.rs:37-40`:
```
//! 7. its lifecycle state can still take a key, else `EC2InstanceStateInvalidException` (400,
//!    stopped, terminated or on its way to either); an instance that is still LAUNCHING takes
//!    the key, which its guest is served once it has come up
//!    ([`crate::state::InstanceState::blocks_connect`]);
```
and the sibling handler's doc, `src/ops/send_serial_console_ssh_public_key.rs:29-32`: "an instance that is still LAUNCHING takes the key, which is stored for the 60 seconds it stays".

The arm the comment describes is documented as unreachable — `src/state.rs:315-320`:
```
    /// NOTHING reaches this today: the condition it names is a transient unavailability of an
    /// instance that exists and could otherwise take a key, which this service holds no state
    /// for, and no lifecycle state maps to it ([`InstanceState::blocks_connect`]).
```

Test coverage pinning the behaviour the comment contradicts: `tests/all/instance_connect_key_push.rs:295` `(InstanceState::Pending, 200, ""),` inside `the_instance_lifecycle_state_decides_the_outcome_of_both_operations` (which also asserts one stored key for every 200 row, `:339-344`), and `tests/all/ec2_owned_instances.rs:298-302`: "while pending: expected the push at an instance that is still launching to be served".

## Steps to Reproduce

1. Open `services/service-com-amazonaws-ec2instanceconnect-awsec2instanceconnectservice/src/ops/send_ssh_public_key.rs` and read the comment at lines 341-344: it states that a launching instance is answered "currently unavailable" (HTTP 503).
2. Read the same file's module doc at lines 37-40: it states that "an instance that is still LAUNCHING takes the key" — the opposite claim about the same state.
3. Follow the comment's own pointer to `src/state.rs:340-347` (`InstanceState::blocks_connect`): `Self::Pending | Self::Running => None`, i.e. a launching instance is not blocked at all, and `src/state.rs:315-320` records that the `NotYetAvailable` arm the comment explains is reached by nothing.
4. Confirm which side is live: run the crate's tests; `tests/all/instance_connect_key_push.rs:295` asserts `(InstanceState::Pending, 200, "")` for BOTH operations, and `tests/all/ec2_owned_instances.rs:295-307` asserts HTTP 200 and `Success: true` for a push at an instance EC2 reports `pending`.
5. Conclude that the comment at lines 341-344 states a rule the code under it breaks; reword the comment (do not change `blocks_connect`, which the tests pin).
