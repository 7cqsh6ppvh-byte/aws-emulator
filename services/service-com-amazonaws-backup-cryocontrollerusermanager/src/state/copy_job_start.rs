// SPDX-License-Identifier: CC0-1.0

//! The refusals a COPY-JOB START states: for each condition that stops a copy before
//! anything is stored, the `Code` AWS Backup numbers that condition with on this call, the
//! fixed sentence it states it in, and what it carries in `Context`.
//!
//! # The rule this module implements
//!
//! Every client-input error of this service declares `{Code, Message, Type, Context}`
//! (`smithy_query(query="shape", shape="InvalidParameterValueException")`), and AWS Backup
//! fills them per CONDITION rather than per member: `Code` is the token of the condition,
//! `Message` is that condition's fixed sentence, and `Context` carries the ARN out of the
//! request the condition was decided on — or nothing, where AWS states nothing there. So a
//! refusal of this call is never the class-wide per-member template
//! ([`super::rejected_parameter`], whose sentence names a member and whose `Context` is that
//! member's NAME): a client keys its handling on the token and reads the resource out of
//! `Context`.
//!
//! The tokens are this CALL's. AWS Backup numbers one condition differently per operation —
//! the recovery point that resolves to nothing is [`ERROR_CODE_COPY_RECOVERY_POINT_NOT_FOUND`]
//! here and [`super::ERROR_CODE_RESTORE_RECOVERY_POINT_NOT_FOUND`] on the restore start, just
//! as a backup plan a selection cannot resolve is numbered once for the read and once for the
//! delete ([`super::ERROR_CODE_SELECTION_READ_PLAN_NOT_FOUND`]) — so nothing here is stated
//! for another operation on this one's evidence.
//!
//! # Where each condition is decided
//!
//! A member's own value is judged BEFORE either end of the copy is resolved, and the ROLE the
//! copy would be performed under before the recovery point it would read: a copy runs by
//! assuming that role, so a role AWS Backup cannot assume stops the call whatever the source
//! vault holds, and a caller is never told to fix a recovery point when the role is the
//! problem. The absence of a required member is settled even earlier, ahead of the
//! framework's deserialize-and-validate boundary, because the sentence and the class belong
//! to the member rather than to the boundary's constraint report
//! (`crate::ops::start_copy_job::refused_at_the_boundary`).
//!
//! A member stated with NOTHING — left out, stated as `null`, or stated with no characters —
//! is that member's ABSENCE wherever it is settled: AWS Backup asks whether the request named
//! the member at all before it judges the form of what it named, which is why the sentences
//! above say so in as many words ("… is null"). The three forms therefore earn one condition
//! ([`unstated_copy_recovery_point_arn`] for the two members the model types as an `ARN` with
//! no pattern, `crate::service::pre_handler` for a member stated `null`), and a member whose
//! grammar the MODEL declares is judged by that grammar instead, which admits no empty value
//! ([`MESSAGE_COPY_VAULT_NAME_INVALID`]).

use super::{InvalidParameterValueException, MissingParameterValueException, ResourceNotFoundException};

/// `Code` for "the backup vault a copy would write to is named by no ARN at all" — the
/// DESTINATION end, which the request names by ARN.
pub const ERROR_CODE_COPY_VAULT_ARN_IS_NULL: &str = "ERROR_41005";

/// The sentence AWS states for that condition — FIXED text: it names neither the member it
/// was stated for nor the vault, exactly as the neighbouring vault-ARN condition words its
/// own ([`super::MESSAGE_BACKUP_VAULT_ARN_INVALID`]).
pub const MESSAGE_COPY_VAULT_ARN_IS_NULL: &str = "Backup Vault ARN is null";

/// The sentence AWS states for "the backup vault a copy would read from is named by no name
/// at all" — the SOURCE end, which the request names by NAME rather than by ARN, so it is a
/// condition of its own. FIXED text, naming the member and nothing from the request.
pub const MESSAGE_COPY_VAULT_NAME_IS_NULL: &str = "Backup vault name is null";

/// `Code` for that condition — the token the recorded refusal of a copy start naming its
/// source vault with nothing carries, in the missing-value class as the sibling null-value
/// conditions of this call are numbered ([`ERROR_CODE_COPY_VAULT_ARN_IS_NULL`],
/// [`ERROR_CODE_COPY_RECOVERY_POINT_ARN_IS_NULL`]).
pub const ERROR_CODE_COPY_VAULT_NAME_IS_NULL: &str = "ERROR_4002";

/// The sentence AWS states for "the name the copy reads its source vault by is not one a
/// backup vault can be called" — FIXED text: it states neither the grammar a vault name has
/// nor the name that was submitted, where the framework's own constraint report states both.
pub const MESSAGE_COPY_VAULT_NAME_INVALID: &str = "Backup vault name is not valid";

/// `Code` for that condition — the token the recorded refusal of a copy start whose source
/// vault NAME is outside the grammar the model declares for one carries, in the
/// parameter-value class as the sibling value conditions of this call are numbered
/// ([`ERROR_CODE_COPY_RECOVERY_POINT_ARN_INVALID`],
/// `super::ERROR_CODE_BACKUP_VAULT_ARN_INVALID`), on the member whose null condition is
/// [`ERROR_CODE_COPY_VAULT_NAME_IS_NULL`].
pub const ERROR_CODE_COPY_VAULT_NAME_INVALID: &str = "ERROR_3001";

/// The modelled refusal for a copy start whose source vault name is outside the grammar the
/// model declares for a `BackupVaultName` — see [`MESSAGE_COPY_VAULT_NAME_INVALID`], with
/// that condition's own token. `Context` is unset: the sentence is about the name the request
/// already carried, and AWS carries resource ARNs there rather than member values.
#[must_use]
pub fn rejected_copy_vault_name() -> InvalidParameterValueException {
    InvalidParameterValueException {
        code: Some(ERROR_CODE_COPY_VAULT_NAME_INVALID.to_string()),
        message: Some(MESSAGE_COPY_VAULT_NAME_INVALID.to_string()),
        ..Default::default()
    }
}

/// The modelled refusal for a copy start that names the vault it would write to with
/// nothing — see [`MESSAGE_COPY_VAULT_ARN_IS_NULL`], with the condition's own token.
/// `Context` is unset: there is no ARN in the request to carry there.
#[must_use]
pub fn copy_vault_arn_is_null() -> MissingParameterValueException {
    MissingParameterValueException {
        code: Some(ERROR_CODE_COPY_VAULT_ARN_IS_NULL.to_string()),
        message: Some(MESSAGE_COPY_VAULT_ARN_IS_NULL.to_string()),
        ..Default::default()
    }
}

/// The modelled refusal for a copy start that names the vault it would read from with
/// nothing — see [`MESSAGE_COPY_VAULT_NAME_IS_NULL`], with that condition's own token.
/// `Context` is unset: the request carries no vault ARN to attribute it to.
#[must_use]
pub fn copy_vault_name_is_null() -> MissingParameterValueException {
    MissingParameterValueException {
        code: Some(ERROR_CODE_COPY_VAULT_NAME_IS_NULL.to_string()),
        message: Some(MESSAGE_COPY_VAULT_NAME_IS_NULL.to_string()),
        ..Default::default()
    }
}

/// `Code` for "the `RecoveryPointArn` a copy start carries is not a recovery point's ARN".
///
/// AWS Backup numbers a condition by the CLASS it is refused in and the member of the call
/// it was decided on: the three conditions this call states about its `RecoveryPointArn`
/// share that member's number and differ in the class digit — the parameter-value one here,
/// the not-found one ([`ERROR_CODE_COPY_RECOVERY_POINT_NOT_FOUND`]) and the missing-value one
/// ([`ERROR_CODE_COPY_RECOVERY_POINT_ARN_IS_NULL`]).
pub const ERROR_CODE_COPY_RECOVERY_POINT_ARN_INVALID: &str = "ERROR_3603";

/// The sentence AWS states for that condition — FIXED text: it names neither the member nor
/// the value it refused, the way this service words the same condition for a vault's ARN
/// ([`super::MESSAGE_BACKUP_VAULT_ARN_INVALID`]).
pub const MESSAGE_COPY_RECOVERY_POINT_ARN_INVALID: &str = "Invalid recovery point ARN";

/// `Code` for "a copy start names the recovery point it would read with no value at all" —
/// the missing-value class on the same member, numbered as
/// [`ERROR_CODE_COPY_RECOVERY_POINT_ARN_INVALID`] explains.
pub const ERROR_CODE_COPY_RECOVERY_POINT_ARN_IS_NULL: &str = "ERROR_4603";

/// The sentence AWS states for that condition — FIXED text naming the member and nothing
/// from the request, as the sibling null-value conditions of this service word theirs
/// (`super::restore`'s "IAM Role is null", [`MESSAGE_COPY_VAULT_ARN_IS_NULL`]).
pub const MESSAGE_COPY_RECOVERY_POINT_ARN_IS_NULL: &str = "Recovery Point ARN is null";

/// The modelled refusal for a copy start that names its source recovery point with nothing —
/// see [`MESSAGE_COPY_RECOVERY_POINT_ARN_IS_NULL`], with that condition's own token.
#[must_use]
pub fn copy_recovery_point_arn_is_null() -> MissingParameterValueException {
    MissingParameterValueException {
        code: Some(ERROR_CODE_COPY_RECOVERY_POINT_ARN_IS_NULL.to_string()),
        message: Some(MESSAGE_COPY_RECOVERY_POINT_ARN_IS_NULL.to_string()),
        ..Default::default()
    }
}

/// That same refusal for a `RecoveryPointArn` the request STATED WITH NO CHARACTERS, or
/// `None` for one that carries a value.
///
/// A member stated with no characters states no value: AWS Backup settles whether the
/// request named the member AT ALL before it judges the form of what it named, and the
/// sentence it answers with says so in as many words ("… is null"). So the empty value earns
/// the member's ABSENCE condition — the missing-value class, with that condition's own token
/// — and not the form condition ([`rejected_copy_recovery_point_arn`]), which is about a
/// value that WAS stated.
///
/// This holds of the members the model types as an `ARN` with NO pattern, which is why the
/// service judges them at all: a member whose grammar the model declares is judged by that
/// grammar, which admits no empty value and whose refusal is the one AWS words for a value
/// outside it ([`MESSAGE_COPY_VAULT_NAME_INVALID`]).
#[must_use]
pub fn unstated_copy_recovery_point_arn(
    recovery_point_arn: &str,
) -> Option<MissingParameterValueException> {
    recovery_point_arn
        .is_empty()
        .then(copy_recovery_point_arn_is_null)
}

/// [`copy_vault_arn_is_null`] for a `DestinationBackupVaultArn` the request STATED WITH NO
/// CHARACTERS, or `None` for one that carries a value — the same rule, on the other member
/// of this call the model types as an `ARN` with no pattern
/// ([`unstated_copy_recovery_point_arn`]).
#[must_use]
pub fn unstated_copy_vault_arn(
    destination_vault_arn: &str,
) -> Option<MissingParameterValueException> {
    destination_vault_arn.is_empty().then(copy_vault_arn_is_null)
}

/// The sentence AWS states for "the `IamRoleArn` a copy start would perform the copy under
/// is not one this service can act under" — FIXED text: it names the member and NOT the
/// value, so an ill-formed ARN is not quoted back.
pub const MESSAGE_COPY_ROLE_ARN_INVALID: &str = "Provided IamRoleArn is invalid.";

/// `Code` for "the (`SourceBackupVaultName`, `RecoveryPointArn`) pair a copy start names
/// resolves to no recovery point this account holds", as this CALL numbers it (the module
/// docs).
pub const ERROR_CODE_COPY_RECOVERY_POINT_NOT_FOUND: &str = "ERROR_2603";

/// The modelled refusal for a `RecoveryPointArn` that is not an ARN, or `None` when it is.
///
/// The parameter-value class and NOT the class-wide member template: the sentence and the
/// token are the CONDITION's, and `Context` stays unset, since the value the condition was
/// decided on is the one the sentence already says is not an ARN. A copy start that names
/// the member with nothing is the neighbouring condition
/// ([`copy_recovery_point_arn_is_null`]), which AWS states in the missing-value class.
#[must_use]
pub fn rejected_copy_recovery_point_arn(
    recovery_point_arn: &str,
) -> Option<InvalidParameterValueException> {
    if super::is_arn(recovery_point_arn) {
        return None;
    }
    Some(InvalidParameterValueException {
        code: Some(ERROR_CODE_COPY_RECOVERY_POINT_ARN_INVALID.to_string()),
        message: Some(MESSAGE_COPY_RECOVERY_POINT_ARN_INVALID.to_string()),
        ..Default::default()
    })
}

/// The modelled refusal for "this copy start has no `IamRoleArn` it could assume a role
/// from" — see [`MESSAGE_COPY_ROLE_ARN_INVALID`]. No `Code`: this condition has no observed
/// token.
#[must_use]
pub fn copy_role_arn_invalid() -> InvalidParameterValueException {
    InvalidParameterValueException {
        message: Some(MESSAGE_COPY_ROLE_ARN_INVALID.to_string()),
        ..Default::default()
    }
}

/// That refusal for a value the request DID carry, or `None` when the value is an ARN.
///
/// A request that states the member with nothing is the same condition — there is no role ARN
/// to assume either way — and is answered with [`copy_role_arn_invalid`] directly, ahead of
/// the framework's boundary.
///
/// This is the ONE place in this service where an absent required member is answered in the
/// parameter-value class rather than the missing-value one, and it is what the RECORDED
/// refusal of a copy start naming no role carries: that answer states this sentence and an
/// error shape other than the missing-value one. The model's doc for the missing-value shape
/// ("Indicates that a required parameter is missing") is what this call does NOT do for this
/// member, so the recorded answer is followed; the neighbouring restore start, whose own
/// recorded refusal of a null role IS the missing-value class with its own token, keeps that
/// class (`super::rejected_null_restore_role`), because the class belongs to the condition on
/// the CALL rather than to the member everywhere.
///
/// Distinct from [`rejected_copy_role`], which is what IAM answers about a WELL-FORMED value.
#[must_use]
pub fn rejected_copy_role_arn(role_arn: &str) -> Option<InvalidParameterValueException> {
    (!super::is_arn(role_arn)).then(copy_role_arn_invalid)
}

/// `refusal`, as the COPY START states the recovery point it could not resolve: the
/// condition's own sentence (`super::MESSAGE_RECOVERY_POINT_NOT_FOUND`, which the store
/// words), with this call's token and the `RecoveryPointArn` the REQUEST carried in
/// `Context` — the resource a client reads out of the refusal to attribute it to the value
/// it passed.
#[must_use]
pub fn copy_start_recovery_point_not_found(
    mut refusal: ResourceNotFoundException,
    recovery_point_arn: &str,
) -> ResourceNotFoundException {
    refusal.code = Some(ERROR_CODE_COPY_RECOVERY_POINT_NOT_FOUND.to_string());
    refusal.context = Some(recovery_point_arn.to_string());
    refusal
}

/// The modelled refusal for a copy start whose `IamRoleArn` names no role AWS Backup can
/// assume, or `None` when nothing shows it cannot.
///
/// A copy is performed by ASSUMING the role the request names, so this is settled BEFORE
/// either end of the copy is resolved and nothing is stored when it refuses. The question is
/// the ONE reading every call of this service that resolves a caller-supplied role takes
/// (`super::rejected_selection_role`, `::service_common::iam_role::role_is_unassumable`
/// against `super::SERVICE_PRINCIPAL`), and the refusal is that condition's own
/// (`super::role_not_assumable`) — carrying, here, the role ARN out of the request in
/// `Context`, which is the resource the condition was decided on.
///
/// A value that is not an ARN at all is left alone: it earns [`rejected_copy_role_arn`]
/// instead, so one value earns one refusal. Awaited with NO store guard held.
pub async fn rejected_copy_role(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    role_arn: &str,
) -> Option<InvalidParameterValueException> {
    if rejected_copy_role_arn(role_arn).is_some() {
        return None;
    }
    let mut refusal = super::rejected_selection_role(ctx, region, role_arn).await?;
    refusal.context = Some(role_arn.to_string());
    Some(refusal)
}
