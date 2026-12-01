// SPDX-License-Identifier: CC0-1.0

//! The authentication flows an app client of this service may be configured
//! with, as AWS admits them on the wire.
//!
//! `GetClientToken` — the machine-to-machine (M2M) authorization grant —
//! documents its own precondition: "you must configure the app client with a
//! client secret and enable the `ALLOW_CLIENT_TOKEN_AUTH` authentication flow.
//! The `ALLOW_CLIENT_TOKEN_AUTH` flow is mutually exclusive with user
//! authentication flows" (`smithy_query(query="doc",shape="GetClientToken")`).
//! The published model snapshot in this directory's `smithy-model/` declares
//! `ExplicitAuthFlowsType` WITHOUT that value, so the two halves of the snapshot
//! disagree and the enumerated type is the narrower one: a request configuring
//! the only flow a modelled operation requires would be refused as naming a
//! value that does not exist, and the whole client-credentials surface would be
//! unreachable.
//!
//! So the value set is declared from this crate's overlay model
//! (`smithy-model/local-additions.json`, see `smithy-model/LOCAL-ADDITIONS.md`),
//! which restates the enumerated type with every value the snapshot declares
//! plus that one, and the two app-client write operations' inputs are generated
//! from the same overlay (`create_user_pool_client_types.rs`,
//! `update_user_pool_client_types.rs`) so the set the framework validates
//! against and the set a refusal states are one set.
#![allow(unused_imports)]

use super::*;

/// The values `ExplicitAuthFlowsType` accepts on the wire: the snapshot's own,
/// beside the machine-to-machine flow `GetClientToken` requires, which this
/// crate's overlay model declares with them.
pub const EXPLICIT_AUTH_FLOWS_TYPE_VALUES: &[&str] = &[
    "ADMIN_NO_SRP_AUTH",
    "ALLOW_ADMIN_USER_PASSWORD_AUTH",
    "ALLOW_CLIENT_TOKEN_AUTH",
    "ALLOW_CUSTOM_AUTH",
    "ALLOW_REFRESH_TOKEN_AUTH",
    "ALLOW_TOKEN_EXCHANGE_DELEGATION",
    "ALLOW_TOKEN_EXCHANGE_IMPERSONATION",
    "ALLOW_USER_AUTH",
    "ALLOW_USER_PASSWORD_AUTH",
    "ALLOW_USER_SRP_AUTH",
    "CUSTOM_AUTH_FLOW_ONLY",
    "USER_PASSWORD_AUTH",
];
