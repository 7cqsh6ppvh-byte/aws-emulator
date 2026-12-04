// SPDX-License-Identifier: CC0-1.0

//! The `LimitType` object the account-level limit operations answer with, as AWS
//! carries it on the wire.
//!
//! Every member of it is `@required` (this service's model), so every limit an
//! answer carries reports all three: the definition that identifies the limit,
//! the rate it includes at no additional cost (`FreeLimitValue`, "the default
//! (free) limit value, in requests per second (RPS) … the rate included at no
//! additional cost") and `ProvisionedLimitValue`, "the rate that Amazon Cognito
//! currently enforces for your account". The enforced rate is a rate every limit
//! has — a limit the account has provisioned nothing on is enforced at the rate
//! it includes — so the member is reported whatever the account has set, and a
//! caller reads the rate in force from it alone.
//!
//! The shape lives in its own module, beside the other wire concerns of the
//! account-level limit operations, rather than among the shapes several
//! operations reach; it is generated from the published model snapshot in this
//! crate's `smithy-model/`, like every modelled shape here, so the member names,
//! the shape ids and the traits are the model's own and nothing about the wire is
//! hand-written.
//!
//! What the members CARRY is not decided here: a limit is rendered from the
//! account's own limit state ([`crate::state::ComAmazonawsCognitoidentityproviderAwscognitoidentityproviderserviceState::api_category_limit`]),
//! read by `crate::ops::get_provisioned_limit` and written by
//! `crate::ops::update_provisioned_limit`.
#![allow(unused_imports)]

use super::*;

smithy_macros::smithy_model!("smithy-model/com-amazonaws-cognitoidentityprovider-awscognitoidentityproviderservice.json");

/// The limit definition and current limit values for a provisioned limit, as the
/// two account-level limit operations answer it.
#[smithy_macros::smithy(shape = "com.amazonaws.cognitoidentityprovider#LimitType")]
#[derive(Debug, Clone, Default)]
pub struct LimitType {
    pub limit_definition: LimitDefinitionType,
    pub provisioned_limit_value: i32,
    pub free_limit_value: i32,
}
