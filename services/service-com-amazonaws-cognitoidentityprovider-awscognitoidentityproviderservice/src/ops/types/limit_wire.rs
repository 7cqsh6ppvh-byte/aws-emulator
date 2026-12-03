// SPDX-License-Identifier: CC0-1.0

//! The `LimitType` object the account-level limit operations answer with, as AWS
//! carries it on the wire.
//!
//! A limit always reports the rate it includes at no additional cost
//! (`FreeLimitValue`) and the definition that identifies it. The PROVISIONED rate
//! — "the rate that Amazon Cognito currently enforces for your account" — is a
//! rate the account itself has set, so a limit the account has set nothing on
//! carries no such rate and the answer omits the member: a caller takes the rate
//! in force from `ProvisionedLimitValue` when the limit carries one and from
//! `FreeLimitValue` otherwise, which is how a client of this API reads a limit
//! before it has provisioned it. Omitting it is also the only thing that
//! distinguishes the two states through this API, and
//! `UpdateProvisionedLimit` answers for exactly that distinction: a request for
//! the rate the account already carries adjusts nothing and is refused, while the
//! first write of any rate in the limit's range is stored.
//!
//! The published model snapshot in this directory's `smithy-model/` marks that
//! member `@required`, which leaves the "nothing provisioned" state no rendering
//! at all, so the shape is declared HERE rather than beside the other shapes
//! several operations reach — generated, like every modelled shape in this crate,
//! from the small overlay model `smithy-model/local-additions.json`, which
//! restates `LimitType` with every member against the snapshot's own targets (see
//! `smithy-model/LOCAL-ADDITIONS.md`). Nothing about the wire is hand-written:
//! the member names, the shape ids and the traits all come from that file.
//!
//! What the members CARRY is not decided here: a limit is rendered from the
//! account's own limit state ([`crate::state::ComAmazonawsCognitoidentityproviderAwscognitoidentityproviderserviceState::api_category_limit`]),
//! read by `crate::ops::get_provisioned_limit` and written by
//! `crate::ops::update_provisioned_limit`.
#![allow(unused_imports)]

use super::*;

smithy_macros::smithy_model!("smithy-model/local-additions.json");

/// The limit definition and current limit values for a provisioned limit, as the
/// two account-level limit operations answer it.
#[smithy_macros::smithy(shape = "com.amazonaws.cognitoidentityprovider#LimitType")]
#[derive(Debug, Clone, Default)]
pub struct LimitType {
    pub limit_definition: LimitDefinitionType,
    pub provisioned_limit_value: Option<i32>,
    pub free_limit_value: i32,
}
