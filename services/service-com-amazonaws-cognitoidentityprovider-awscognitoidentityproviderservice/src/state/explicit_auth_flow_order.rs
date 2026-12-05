// SPDX-License-Identifier: CC0-1.0

//! The ORDER an app client holds its `ExplicitAuthFlows` in.
//!
//! `ExplicitAuthFlows` is "the authentication flows that you want your user pool client to
//! support" (`CreateUserPoolClient.ExplicitAuthFlows`) — a SET of values of the enumerated
//! `ExplicitAuthFlowsType` and nothing else — so an app client holds that set in the
//! enumerated type's OWN order rather than as the sequence a request wrote: the recorded
//! service answers a READ of an app client with the flows in that order, however the create
//! or the update that configured it sequenced them.
//!
//! The CREATE's own response is the configuration it was handed, so there — and only there —
//! the member comes back as the submitted sequence, exactly as the scopes an app client may
//! authorize do ([`super::held_scopes`]).
//!
//! The order carries nothing of a request, an operation or a member, so configuring the same
//! flows in another sequence moves nothing and every read of one app client states one order.

/// The values of `ExplicitAuthFlowsType` in the order the enumerated type DECLARES them:
/// `smithy_query(query="shape",shape="ExplicitAuthFlowsType")` for the published snapshot's
/// own values, with the machine-to-machine flow this crate's overlay model declares behind
/// them (`smithy-model/local-additions.json`, the order it restates the type in).
///
/// A value a request carries that is not one of these is refused by the framework's own
/// enumerated-value check before a handler runs, so nothing outside this list can reach the
/// held set; one that somehow did would be held behind every declared value, in the order it
/// arrived in, rather than dropped.
pub const EXPLICIT_AUTH_FLOWS_DECLARED_ORDER: [&str; 12] = [
    "ADMIN_NO_SRP_AUTH",
    "CUSTOM_AUTH_FLOW_ONLY",
    "USER_PASSWORD_AUTH",
    "ALLOW_ADMIN_USER_PASSWORD_AUTH",
    "ALLOW_CUSTOM_AUTH",
    "ALLOW_USER_PASSWORD_AUTH",
    "ALLOW_USER_SRP_AUTH",
    "ALLOW_REFRESH_TOKEN_AUTH",
    "ALLOW_USER_AUTH",
    "ALLOW_TOKEN_EXCHANGE_DELEGATION",
    "ALLOW_TOKEN_EXCHANGE_IMPERSONATION",
    "ALLOW_CLIENT_TOKEN_AUTH",
];
/// The authentication flows an app client holds, in the order it holds them: the enumerated
/// type's declaration order ([`EXPLICIT_AUTH_FLOWS_DECLARED_ORDER`]).
///
/// The ORDER is all this decides: a value the request named twice stays named twice, in that
/// value's one place, because nothing in this service's recorded behaviour says a repeated
/// value is dropped — the flows an app client is gated on are read by membership
/// ([`crate::state::UserPoolClient::allows_any_of`]), so a repeated one gates exactly as a
/// single one does.
#[must_use]
pub fn held_explicit_auth_flows(flows: Vec<String>) -> Vec<String> {
    let mut held = flows;
    // Stable, so two entries this key cannot separate keep the order they arrived in.
    held.sort_by_key(|flow| declared_at(flow));
    held
}

/// Where `flow` sits in the declared order, and behind every declared value for one the
/// enumerated type does not declare.
fn declared_at(flow: &str) -> usize {
    EXPLICIT_AUTH_FLOWS_DECLARED_ORDER
        .iter()
        .position(|declared| *declared == flow)
        .unwrap_or(EXPLICIT_AUTH_FLOWS_DECLARED_ORDER.len())
}
