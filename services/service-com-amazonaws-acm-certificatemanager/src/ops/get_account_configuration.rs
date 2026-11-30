// SPDX-License-Identifier: CC0-1.0

//! @op GetAccountConfiguration
//!
//! Reports the account-level expiry-events configuration held in [`crate::state`],
//! as the last successful `PutAccountConfiguration` wrote it.
//!
//! A pure read: this handler takes the store's guard, copies the singleton and
//! releases it, so a Get leaves the next caller seeing exactly what it saw. An
//! account that has written no configuration is not unconfigured — it is running on
//! ACM's documented default, "accounts receive events starting 45 days before
//! certificate expiration" (`ExpiryEventsConfiguration$DaysBeforeExpiry` doc) — so
//! `ExpiryEvents` reports [`crate::state::DEFAULT_DAYS_BEFORE_EXPIRY`] until a write
//! replaces it.
//!
//! Hand-authored rather than scaffolded: the op-stub generator declined this
//! operation because its input is `smithy.api#Unit` (recorded in
//! `src/ops/SKIPPED_STUBS.md`), so it had no handler file and no entry in the
//! service's `operations(...)` allow-list and was answered by the framework's
//! unroutable-operation path. `build.rs` derives that allow-list from the
//! `//! @op <Name>` header of every `src/ops/*.rs`, so this file is what wires it.
//!
//! ## Reaching this service's state
//!
//! The engine is held on `self` (constructor-injected), NOT passed per request — so
//! engine access is guaranteed by the time any request runs. Reach the store through
//! [`crate::state::service_state`] and read it through the guard it hands back;
//! never construct an engine in a handler.
//!
//! `ctx` ([`smithy_server_runtime::OperationContext`]) carries request metadata only.
//!
//! Shared types live in `super::types`; the error channel in `crate::scaffolded`.
//!
//! ## Why this operation's own types are declared from HERE
//!
//! They live at the usual `types/<operation>_types.rs` path, but `types/mod.rs` — the
//! registry that declares every sibling `_types` module — is rendered from the model
//! by the scaffold generator, and the generator emits (and so declares) no module for
//! an operation it declined. A hand-written file dropped into `src/ops/types/` is
//! therefore reachable only while that generated registry happens to name it, and the
//! next model refresh rewrites the registry and strands it. Declaring the module from
//! this hand-authored handler, which no refresh rewrites, is what keeps it reachable.
//!
//! ---
//!
//! # Modeled contract for `GetAccountConfiguration`
//!
//! What AWS documents for this operation, from this service's Smithy model. HTML is
//! stripped and long entries are clipped at ` …`. For the FULL text of any one item,
//! ask the model rather than reading the raw JSON:
//!
//! ```text
//! smithy_query(query="doc",shape="<Shape>",member="<Member>",model_path="services/service-com-amazonaws-acm-certificatemanager/smithy-model/com-amazonaws-acm-certificatemanager.json")
//! ```
//!
//! Returns the account configuration options associated with an Amazon Web Services
//! account.
//!
//! ## Input
//!
//! `smithy.api#Unit` — no members.
//!
//! ## Output
//!
//! * `ExpiryEvents` (ExpiryEventsConfiguration) — Expiration events configuration options
//!   associated with the Amazon Web Services account.
//!
//! ## Errors
//!
//! * `AccessDeniedException` (HTTP 403) — You do not have access required to perform this
//!   action.
//! * `ThrottlingException` (HTTP 400) — The request was denied because it exceeded a quota.

#[allow(unused_imports)]
use super::types::*;

// This operation's own input and output types, declared here rather than from
// `types/mod.rs` for the reason the module docs give. The path is relative to this
// file's own directory, `src/ops/`. The two types are re-exported so this module's
// `impl Operation` names them unqualified, as every sibling handler names its own
// (through `use super::types::*`), and so they stay part of this crate's public
// surface — reached as `ops::get_account_configuration::…` and, through the glob
// `ops/mod.rs` emits for each operation module, as `ops::…`, rather than under
// `ops::types::…` where a RENDERED operation's types live.
//
// It is declared BEFORE the `smithy_model!` line below on purpose: that line defines
// a declarative `smithy!` macro in this module, and a macro definition is in textual
// scope for everything that FOLLOWS it, nested modules included. Declared after it,
// this module would see both that `smithy!` and the one its own `smithy_model!`
// defines, and every `#[smithy_macros::smithy(…)]` attribute in it would fail to
// resolve as ambiguous (`E0659`).
#[path = "types/get_account_configuration_types.rs"]
mod own_types;

pub use own_types::{
    GET_ACCOUNT_CONFIGURATION_INPUT_SCHEMA, GET_ACCOUNT_CONFIGURATION_OUTPUT_SCHEMA,
    GetAccountConfigurationInput, GetAccountConfigurationOutput,
};

// `#[operation_error]` below expands to an invocation of the LOCAL declarative
// `smithy!` macro, which this line is what emits into the module. Without it the
// expansion fails with `cannot find macro 'smithy' in this scope` and the
// `GetAccountConfigurationError` enum is never produced.
smithy_macros::smithy_model!("smithy-model/com-amazonaws-acm-certificatemanager.json");

// The operation's MODELED errors. `#[operation_error]` accepts only variants the
// model declares for this operation, so the scaffold's `NotImplemented` cannot live
// here — hence the `GetAccountConfigurationError` alias below.
#[smithy_macros::operation_error("com.amazonaws.acm#GetAccountConfiguration")]
#[derive(Debug)]
pub enum GetAccountConfigurationErrorModeled {
    AccessDeniedException(AccessDeniedException),
    ThrottlingException(ThrottlingException),
}

/// This operation's error channel, as the generated `impl Operation` names it
/// (`crate::ops::get_account_configuration::GetAccountConfigurationError`).
pub type GetAccountConfigurationError =
    crate::scaffolded::Scaffolded<GetAccountConfigurationErrorModeled>;

/// Lets `?` and `.into()` lift a modeled failure into the error channel, so the
/// handler writes `Err(SomeModeledError.into())` rather than naming the wrapper
/// variant.
impl From<GetAccountConfigurationErrorModeled> for GetAccountConfigurationError {
    fn from(modeled: GetAccountConfigurationErrorModeled) -> Self {
        crate::scaffolded::Scaffolded::Modeled(modeled)
    }
}

/// The `GetAccountConfiguration` operation.
///
/// Owns the shared engine (the constructor seam) and implements
/// [`smithy_server_runtime::Operation`]. Generic over the engine type `Eng`, so this
/// crate names no concrete engine type.
pub struct GetAccountConfiguration<Eng> {
    engine: ::std::sync::Arc<Eng>,
}

impl<Eng> GetAccountConfiguration<Eng> {
    /// Construct the operation from the shared engine. INFALLIBLE — the engine is a
    /// construction-time dependency, so engine access is guaranteed by the time any
    /// request runs. Called by the generated `EmulatedService::new(engine)` constructor.
    pub fn new(engine: ::std::sync::Arc<Eng>) -> Self {
        Self { engine }
    }
}

impl<Eng: ::std::marker::Send + ::std::marker::Sync + 'static> smithy_server_runtime::Operation
    for GetAccountConfiguration<Eng>
{
    type Input = GetAccountConfigurationInput;
    type Output = GetAccountConfigurationOutput;
    type Error = GetAccountConfigurationError;

    const NAME: &'static str = "GetAccountConfiguration";
    const INPUT_SCHEMA: &'static ::aws_smithy_schema::Schema =
        GET_ACCOUNT_CONFIGURATION_INPUT_SCHEMA;
    const OUTPUT_SCHEMA: &'static ::aws_smithy_schema::Schema =
        GET_ACCOUNT_CONFIGURATION_OUTPUT_SCHEMA;
    const SUCCESS_STATUS: u16 = 200u16;

    async fn handle(
        &self,
        input: Self::Input,
        ctx: &smithy_server_runtime::OperationContext<'_>,
    ) -> Result<Self::Output, Self::Error> {
        // The input is `smithy.api#Unit`, so there is nothing to read from it; `ctx`
        // carries the credential the request presented, which is who the authorization
        // gate judges.
        let _ = &input;

        // Authorization comes FIRST: AWS decides it at the IAM layer, ahead of the
        // service looking at anything, so a caller whose identity-based policies do not
        // allow the action is refused without being told what this account configured.
        // The configuration is account-level and names no resource, so it is judged
        // against the resource IAM writes for such a request
        // ([`crate::service::authorization::ANY_RESOURCE`]).
        crate::service::authorization::authorize(
            &*self.engine,
            ctx,
            Self::NAME,
            crate::service::authorization::ANY_RESOURCE,
        )
        .map_err(GetAccountConfigurationErrorModeled::AccessDeniedException)?;

        // Unreachable in the assembled emulator (the engine is the shared store), and
        // this operation models no server fault, so the wrapper's refusal is the one
        // honest answer left.
        let Some(state) = crate::state::service_state(&*self.engine) else {
            return Err(crate::scaffolded::Scaffolded::validation(
                "the acm account configuration store is unavailable",
            ));
        };

        // Read-only for the account configuration: take the guard, copy what is
        // stored, release it. The one write is the crate-wide convention — apply
        // whatever the clock already owes before reading the store, so every
        // operation sees the state a caller would see after any other.
        let stored = {
            let mut store = state.lock();
            store.materialize_due(std::time::SystemTime::now());
            store.account_configuration.clone()
        };

        Ok(GetAccountConfigurationOutput {
            expiry_events: Some(crate::state::expiry_events_configuration(stored.as_ref())),
        })
    }
}
