// SPDX-License-Identifier: CC0-1.0

//! WHICH `targetArn` a command-execution request may address, and how the two ways a value
//! fails are told apart.
//!
//! `GetCommandExecution$targetArn` and `DeleteCommandExecution$targetArn` are "the ARN of
//! the device on which the command execution is being performed" / "of the target device",
//! i.e. `arn:<partition>:iot:<region>:<account>:thing/<name>`. WHICH device such a request
//! names is decided by the ARN ALONE ([`command_execution_target`] — its form, its service,
//! its partition, its account and its resource type), and what a value that names none is
//! refused as depends on what the value is:
//!
//! * A value that is not an ARN at all carries no account to read it in, so it is a
//!   MALFORMED member: the modelled `ValidationException` (HTTP 400) with
//!   [`INVALID_COMMAND_EXECUTION_TARGET_MESSAGE`].
//! * A value that IS an ARN but names no device of the CALLER's own account — another
//!   account's or another partition's ARN, another service's, another IoT resource type's or
//!   a `thing/` ARN whose name no `/things/{thingName}` request could address — is refused as
//!   an AUTHORIZATION failure: HTTP 403 with [`TARGET_NOT_IN_ACCOUNT_MESSAGE`], which states
//!   that one condition. It is not a constraint violation, so a caller can tell a permissions
//!   problem from a malformed request instead of retrying a "fixed" ARN forever.
//!
//! A REMOVAL is authorized against the device it deletes from, so `DeleteCommandExecution`
//! answers that same 403 for one more condition: an ARN of this account's own form naming a
//! device the account holds NOTHING of ([`command_execution_device`]). What the account holds
//! of a device is the thing REGISTRY holding a thing of that name, or the EXECUTION store
//! holding an execution addressed to it: a command execution is started against a `targetArn`
//! whatever the registry holds, so the record such a start leaves is addressed by the very
//! same ARN and the device it names is one the account holds something of.
//!
//! The REPORT of one execution takes no such condition: `GetCommandExecution` answers from
//! the execution store, so whether the device holds the named EXECUTION is the question it
//! answers — as the modelled not-found error rather than as a permissions problem — and what
//! the account otherwise holds of that device never enters it.

/// How this service refuses a command-execution `targetArn` that is no ARN at all.
///
/// FIXED text naming the MEMBER that was not accepted, interpolating nothing: the sentence is
/// about the member rather than about the value one request happened to send, so the offending
/// value is not echoed back.
pub const INVALID_COMMAND_EXECUTION_TARGET_MESSAGE: &str = "Invalid targetArn";

/// How this service refuses a command-execution `targetArn` that can name no device of the
/// caller's own account.
///
/// A CONSTANT with no variable part: the refusal states that the ARN names no device of this
/// account at all, and names neither the ARN nor the account — an authorization answer tells
/// the caller nothing about what the account holds.
pub const TARGET_NOT_IN_ACCOUNT_MESSAGE: &str = "targetArn not found in account";

/// Why a command-execution `targetArn` was not accepted.
///
/// The two variants are DIFFERENT refusals — a malformed member and an authorization failure
/// — at different statuses, so a handler maps one value onto the answer for that case and the
/// reader and the deleter of one execution cannot classify one value two ways.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandExecutionTargetRefusal {
    /// The value is not an ARN, so there is nothing to resolve: the modelled 400.
    Malformed,
    /// The value is an ARN that names no device of the caller's account: the 403.
    NotInAccount,
}

/// The ACCOUNT field of `value` when it is a well-formed resource ARN at all, and `None`
/// when it is not one.
///
/// The parse is [`::service_common::arn::parse`], the ONE reading of a caller-supplied ARN
/// this tree has, so what counts as an ARN here and in every other service is one answer.
fn arn_account(value: &str) -> Option<&str> {
    ::service_common::arn::parse(value).map(|arn| arn.account)
}

/// The device NAME a command-execution request's ARN names as far as the VALUE decides it, or
/// why the supplied value names none.
///
/// The ARN is read with [`super::parse_job_target`], the one rule this service reads a
/// caller-supplied IoT target ARN with, and the ACCOUNT field is then compared with this
/// emulator's own account: only `arn:<partition>:iot:<region>:<this account>:thing/<name>`
/// can name a device of the caller. Everything else is refused, as one of the two classes
/// [`CommandExecutionTargetRefusal`] names.
///
/// What the account HOLDS of the device this names is the other half of the question, and it
/// is [`command_execution_device`]'s: this reading is the one every caller of that one starts
/// from, and the one a reader of the ARN alone (a test of the vocabulary) asks.
pub fn command_execution_target(
    target_arn: &str,
) -> Result<String, CommandExecutionTargetRefusal> {
    let Some(account) = arn_account(target_arn) else {
        return Err(CommandExecutionTargetRefusal::Malformed);
    };
    match super::parse_job_target(target_arn) {
        Ok(super::JobTarget::Thing(thing_name))
            if account == ::engine::emulator_account_id() =>
        {
            Ok(thing_name)
        }
        _ => Err(CommandExecutionTargetRefusal::NotInAccount),
    }
}

/// The device a REMOVAL of one command execution may delete from: the name its `targetArn`
/// carries ([`command_execution_target`]) once this account is shown to HOLD something of that
/// device, and otherwise why the value addresses none.
///
/// A `targetArn` of this account's own form still names no device a delete may address when
/// the account holds nothing of it: neither a thing of that name in the REGISTRY, nor an
/// execution addressed to it in the shared EXECUTION store. That is the one condition
/// [`TARGET_NOT_IN_ACCOUNT_MESSAGE`] states, and it is what makes the refusal escapable —
/// registering the thing, or starting an execution against it, is what puts the device in the
/// account. The REPORT of one execution does not ask this question at all: it reads the
/// execution store, which answers a device holding no such execution as the modelled
/// not-found error.
///
/// The execution store counts because a start is OVER-PERMISSIVE about its target: it
/// enqueues an execution against a `targetArn` the registry does not hold, and the record it
/// leaves is addressed by that same ARN, so the deleter of that record must resolve it.
/// Requiring registry membership alone would make such a record permanently undeletable.
///
/// LOCK ORDER: the service's own store first, the shared execution store second — the order
/// every writer of both keeps — and neither guard is held while the other is taken.
pub fn command_execution_device<Eng: ::std::marker::Send + ::std::marker::Sync + 'static>(
    engine: &Eng,
    target_arn: &str,
) -> Result<String, CommandExecutionTargetRefusal> {
    let thing_name = command_execution_target(target_arn)?;
    let registered = super::service_state(engine)
        .is_some_and(|state| state.lock().things.contains_key(&thing_name));
    let addressed = || {
        super::job_execution_store(engine)
            .is_some_and(|store| !store.lock().executions_for(&thing_name).is_empty())
    };
    if registered || addressed() {
        return Ok(thing_name);
    }
    Err(CommandExecutionTargetRefusal::NotInAccount)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The longest device name a `/things/{thingName}` request can address — `ThingName` is
    /// modelled len 1..128 (`smithy_query(query="shape",shape="ThingName")`).
    const LONGEST_THING_NAME_LENGTH: usize = 128;

    /// RULE: only an IoT `thing/` ARN of this emulator's own account can name a device; a
    /// value that is no ARN is malformed, and every other ARN names no device of the account.
    /// This is the reading of the VALUE alone, which is where every caller starts; what the
    /// account HOLDS of the device it names is `command_execution_device`'s question, driven
    /// end to end in `tests/all/command_execution_read.rs`.
    ///
    /// The rows span what the rule generalises over: the resource type the ARN names, its
    /// service, its partition, its account, its region, whether the thing name is one a
    /// request could address, and whether the value is an ARN at all.
    #[test]
    fn only_a_thing_arn_of_this_account_names_a_device() {
        let account = ::engine::emulator_account_id();
        // (case, targetArn, the device it names or why it names none)
        let rows: Vec<(&str, String, Result<String, CommandExecutionTargetRefusal>)> = vec![
            (
                "a thing ARN of this account",
                format!("arn:aws:iot:us-east-1:{account}:thing/laser-1"),
                Ok("laser-1".to_string()),
            ),
            (
                "a thing ARN of this account in another region",
                format!("arn:aws:iot:eu-west-1:{account}:thing/laser-1"),
                Ok("laser-1".to_string()),
            ),
            (
                // A start enqueues an execution against a target the registry does not
                // hold, so the ARN that addresses that record names its device here too.
                "a thing ARN of this account naming a device the registry does not hold",
                format!("arn:aws:iot:us-east-1:{account}:thing/laser-never-created"),
                Ok("laser-never-created".to_string()),
            ),
            (
                "a thing ARN of another account",
                "arn:aws:iot:us-east-1:111122223333:thing/laser-1".to_string(),
                Err(CommandExecutionTargetRefusal::NotInAccount),
            ),
            (
                "a thing group of this account",
                format!("arn:aws:iot:us-east-1:{account}:thinggroup/fleet"),
                Err(CommandExecutionTargetRefusal::NotInAccount),
            ),
            (
                "another service's thing ARN",
                format!("arn:aws:s3:us-east-1:{account}:thing/laser-1"),
                Err(CommandExecutionTargetRefusal::NotInAccount),
            ),
            (
                "a thing ARN with no name",
                format!("arn:aws:iot:us-east-1:{account}:thing/"),
                Err(CommandExecutionTargetRefusal::NotInAccount),
            ),
            (
                "a value that is no ARN",
                "laser-1".to_string(),
                Err(CommandExecutionTargetRefusal::Malformed),
            ),
            (
                "an ARN with no partition, vendor or resource",
                "arn:::::".to_string(),
                Err(CommandExecutionTargetRefusal::Malformed),
            ),
            (
                "the empty value",
                String::new(),
                Err(CommandExecutionTargetRefusal::Malformed),
            ),
        ];

        for (case, target_arn, expected) in rows {
            let actual = command_execution_target(&target_arn);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected:?} for {target_arn:?}, got {actual:?}"
            );
        }
    }

    /// RULE: what the account's thing registry holds does not enter the reading of the VALUE,
    /// so one `targetArn` resolves to the same device name whether or not the registry holds a
    /// thing of that name — an ARN naming a thing `CreateThing` made and an ARN naming a name
    /// no thing has carry the same device name.
    ///
    /// The rows span the form of the device name the ARN carries (`ThingName`: len 1..128,
    /// `^[a-zA-Z0-9:_-]+$`), one of them a name no registry of this emulator ever holds, so a
    /// registry-gated reading could not pass them. What the account must HOLD of the device
    /// for a request to address it is driven end to end in
    /// `tests/all/command_execution_read.rs`.
    #[test]
    fn the_registry_does_not_decide_which_device_a_value_names() {
        let account = ::engine::emulator_account_id();
        let longest = "a".repeat(LONGEST_THING_NAME_LENGTH);
        // (case, the device name the ARN carries)
        let rows: [(&str, &str); 4] = [
            ("a name a device was created under", "laser-registered"),
            ("a name no thing was ever created for", "laser-never-created"),
            ("a name of the modelled character class", "a:b_c-1"),
            ("a name at the modelled maximum length", longest.as_str()),
        ];

        for (case, thing_name) in rows {
            let target_arn = format!("arn:aws:iot:us-east-1:{account}:thing/{thing_name}");
            let actual = command_execution_target(&target_arn);
            assert_eq!(
                actual,
                Ok(thing_name.to_string()),
                "case {case:?}: expected {thing_name:?} for {target_arn:?}, got {actual:?}"
            );
        }
    }
}
