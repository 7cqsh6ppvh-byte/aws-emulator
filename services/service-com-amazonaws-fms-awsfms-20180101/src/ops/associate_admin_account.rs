// SPDX-License-Identifier: CC0-1.0

//! @op AssociateAdminAccount
//!
//! Sets the Firewall Manager default administrator account, persisting it in
//! [`crate::state::ComAmazonawsFmsAwsfms20180101State::admin_account`] so
//! `GetAdminAccount` reports it. The organisation has exactly ONE default
//! administrator, so associating a DIFFERENT account while one is associated is
//! `InvalidOperationException`; re-associating the same account is idempotent
//! and leaves the existing association (and its timestamp) untouched.
//!
//! ### The account must belong to the organization
//!
//! `AdminAccount` is documented as an account that "must be a member account of
//! the organization in Organizations whose resources you want to protect", and
//! the operation's own documentation repeats it. Membership is Organizations'
//! state, so the account the request names is resolved against the accounts that
//! service records for the caller's organization
//! ([`crate::state::non_member_account_refusal`]) and an account the
//! organization does not hold is refused with the modelled
//! `InvalidInputException` — the refusal this service already makes for the same
//! documented requirement on `ListDiscoveredResources$MemberAccountIds`.
//!
//! The admission is not cosmetic: the record this handler writes is the
//! authorization gate every organization-scoped operation takes
//! ([`crate::state::require_administrator_at`]), the account the administrator
//! reads report, and a seed of the organization roster
//! ([`crate::state::ComAmazonawsFmsAwsfms20180101State::member_accounts`]) that
//! decides which accounts a policy applies to — so the account it admits is one
//! the organization really holds. A caller Organizations records no organization
//! for has no roster to be weighed against, and is answered from this service's
//! own state as before.

//!
//! ### Why the same account is a 200 and a different one is the error
//!
//! `InvalidOperationException`'s documentation (reproduced under `## Errors`
//! below) illustrates the error with "you might have submitted an
//! AssociateAdminAccount request for an account ID that was already set as the
//! Firewall Manager administrator". That sentence is an EXAMPLE of the error's
//! class — "there was nothing to do or the operation wasn't possible" — not a
//! statement that this request must fail. The pairing implemented here reads it
//! as the "nothing to do / not possible" class and resolves the two cases the
//! class covers in the only self-consistent way:
//!
//! * a DIFFERENT account while one is associated is genuinely NOT POSSIBLE —
//!   there is one default administrator per organisation, and the model offers no
//!   way to replace it in a single call (`DisassociateAdminAccount` exists for
//!   that), so this is the branch that errors;
//! * the SAME account is already in the state the caller asked for, so answering
//!   200 keeps the call IDEMPOTENT — the property a client retrying a timed-out
//!   or replayed request depends on, and the reason a bare "nothing to do" is not
//!   treated as a failure here.
//!
//! This is also the pairing the bootstrap issue's plan prescribes.
//!
//! ### The administrator slot while a disassociation is in flight
//!
//! `DisassociateAdminAccount` does not tear the association down instantly: it
//! moves it to `PENDING_DELETION` and the clock completes it (see that handler
//! and [`crate::state::ComAmazonawsFmsAwsfms20180101State::settle_admin_account`]).
//! So this handler settles what the clock owes FIRST and then decides against the
//! association that is still ACTIVE:
//!
//! * a completed disassociation leaves the slot free, so a fresh association — of
//!   that same account or of another one — is written as a new `READY` record;
//! * while a disassociation is still pending, the account is on its way out and
//!   its role is being deleted, so there is no association to make and no
//!   existing one to be idempotent about: that is the "wasn't possible" case of
//!   `InvalidOperationException`.
//!
//! ### One reading of the clock for the whole request
//!
//! This handler is a WRITER of the administrator slot: it resolves the current
//! association, decides from it, and then persists a record carrying an instant.
//! `SystemTime` is not monotonic, so every one of those steps is made at the ONE
//! instant taken at the top of `handle` and handed to
//! [`crate::state::ComAmazonawsFmsAwsfms20180101State::active_admin_account_mut_at`]
//! — the resolver that exists for a handler that changes the slot — rather than
//! each step reading the clock for itself. The sibling writer
//! `DisassociateAdminAccount` follows the same discipline.
//!
//! ## Shape of an operation
//!
//! Each operation is a struct that owns the shared engine and implements
//! [`smithy_server_runtime::Operation`]. The framework constructs one per service via
//! `AssociateAdminAccount::new(engine)` and drives it through the centralized request walk:
//! deserialize → validate → `handle` → serialize. You write ONLY the `handle` body.
//!
//! ## Reaching this service's state
//!
//! The engine is held on `self` (constructor-injected), NOT passed per request — so
//! engine access is guaranteed by the time any request runs. Reach the store through
//! [`crate::state::service_state`] and read and write it through the guard it hands back:
//!
//! ```ignore
//!     let state = crate::state::service_state(&*self.engine)
//!         .ok_or(/* a modelled server error */)?;
//!     state.lock().your_field = /* ... */;
//! ```
//!
//! `ctx` ([`smithy_server_runtime::OperationContext`]) carries request metadata only —
//! headers, URI, method, and anything middleware placed in `ctx.parts().extensions`.
//! The engine is NOT reached through `ctx`.
//!
//! @generated by the emulator core scaffold op-stub generator.
//! Shared types live in `super::types`; the error channel in `crate::scaffolded`.
//!
//! ---
//!
//! # Modeled contract for `AssociateAdminAccount`
//!
//! What AWS documents for this operation, from this service's Smithy model. HTML is
//! stripped and long entries are clipped at ` …`. For the FULL text of any one item,
//! ask the model rather than reading the raw JSON:
//!
//! ```text
//! smithy_query(query="doc",shape="<Shape>",member="<Member>",model_path="services/service-com-amazonaws-fms-awsfms-20180101/smithy-model/com-amazonaws-fms-awsfms-20180101.json")
//! ```
//!
//! Sets a Firewall Manager default administrator account. The Firewall Manager default
//! administrator account can manage third-party firewalls and has full administrative scope
//! that allows administration of all policy types, accounts, organizational units, and
//! Regions. This account must be a member account of the organization in Organizations
//! whose resources you want to protect. For information about working with Firewall Manager
//! administrator accounts, see Managing Firewall Manager administrators in the Firewall
//! Manager Developer Guide.
//!
//! ## Input
//!
//! * `AdminAccount` (AWSAccountId, len 1..1024, pattern ^[0-9]+$) **required** — The Amazon
//!   Web Services account ID to associate with Firewall Manager as the Firewall Manager
//!   default administrator account. This account must be a member account of the organization
//!   in Organizations whose resources you want to protect. For more information about
//!   Organizations, see Managing the Amazon Web Services Accounts in Your Organization.
//!
//! ## Errors
//!
//! * `InternalErrorException` (HTTP 400) — The operation failed because of a system problem,
//!   even though the request was valid. Retry your request.
//! * `InvalidInputException` (HTTP 400) — The parameters of the request were invalid.
//! * `InvalidOperationException` (HTTP 400) — The operation failed because there was nothing
//!   to do or the operation wasn't possible. For example, you might have submitted an
//!   AssociateAdminAccount request for an account ID that was already set as the Firewall
//!   Manager administrator. Or you might have tried to access a Region that's disabled by
//!   default, and that you need to enable for the Firewall Manager administrator account and
//!   for Organizations before you can access it.
//! * `LimitExceededException` (HTTP 400) — The operation exceeds a resource limit, for
//!   example, the maximum number of policy objects that you can create for an Amazon Web
//!   Services account. For more information, see Firewall Manager Limits in the WAF Developer
//!   Guide.
//! * `ResourceNotFoundException` (HTTP 400) — The specified resource was not found.

#[allow(unused_imports)]
use super::types::*;

// `#[operation_error]` below expands to an invocation of the LOCAL declarative
// `smithy!` macro, which this line is what emits into the module. Without it the
// expansion fails with `cannot find macro 'smithy' in this scope` and the
// `AssociateAdminAccountError` enum is never produced.
smithy_macros::smithy_model!("smithy-model/com-amazonaws-fms-awsfms-20180101.json");

#[derive(Debug, Clone, Default)]
pub struct AssociateAdminAccountOutput;

impl AssociateAdminAccountOutput {
    // `with_http` carries this operation's modelled response status. Remove it and
    // the status falls back to the protocol default, so a modelled 204 answers 200.
    pub const SCHEMA: ::aws_smithy_schema::Schema = ::aws_smithy_schema::Schema::new_struct(
        ::aws_smithy_schema::ShapeId::from_static("smithy.api#Unit", "smithy.api", "Unit"),
        ::aws_smithy_schema::ShapeType::Structure,
        &[],
    );
}

pub static ASSOCIATE_ADMIN_ACCOUNT_OUTPUT_SCHEMA: &::aws_smithy_schema::Schema = &AssociateAdminAccountOutput::SCHEMA;

impl ::aws_smithy_schema::serde::SerializableStruct for AssociateAdminAccountOutput {
    fn serialize_members(&self, _s: &mut dyn ::aws_smithy_schema::serde::ShapeSerializer) -> Result<(), ::aws_smithy_schema::serde::SerdeError> { Ok(()) }
}

// The operation's MODELED errors. `#[operation_error]` accepts only variants the
// model declares for this operation, so the scaffold's `NotImplemented` cannot live
// here — hence the `AssociateAdminAccountError` alias below. An operation that models no errors
// generates an UNINHABITED enum here, which is correct and expected: there is nothing
// to construct until the model says otherwise.
#[smithy_macros::operation_error("com.amazonaws.fms#AssociateAdminAccount")]
#[derive(Debug)]
pub enum AssociateAdminAccountErrorModeled {
    InternalErrorException(InternalErrorException),
    InvalidInputException(InvalidInputException),
    InvalidOperationException(InvalidOperationException),
    LimitExceededException(LimitExceededException),
    ResourceNotFoundException(ResourceNotFoundException),
}

/// This operation's error channel, as the generated `impl Operation` names it
/// (`crate::ops::associate_admin_account::AssociateAdminAccountError`). Wrapping the modeled enum is what
/// lets a scaffolded operation answer 501 for one whose model declares no errors at all.
pub type AssociateAdminAccountError = crate::scaffolded::Scaffolded<AssociateAdminAccountErrorModeled>;

/// Lets `?` and `.into()` lift a modeled failure into the error channel, so an
/// implemented handler writes `Err(SomeModeledError.into())` rather than naming the
/// wrapper variant. See `crate::scaffolded` for how to drop the wrapper entirely once
/// this operation is implemented.
impl From<AssociateAdminAccountErrorModeled> for AssociateAdminAccountError {
    fn from(modeled: AssociateAdminAccountErrorModeled) -> Self {
        crate::scaffolded::Scaffolded::Modeled(modeled)
    }
}

/// The `AssociateAdminAccount` operation.
///
/// Owns the shared engine (the constructor seam) and implements
/// [`smithy_server_runtime::Operation`]. Generic over the engine type `Eng`, so this
/// crate names no concrete engine type: a migrated service that needs state picks a
/// concrete engine where it mounts the service, not here.
pub struct AssociateAdminAccount<Eng> {
    engine: ::std::sync::Arc<Eng>,
}

impl<Eng> AssociateAdminAccount<Eng> {
    /// Construct the operation from the shared engine. INFALLIBLE — the engine is a
    /// construction-time dependency, so engine access is guaranteed by the time any
    /// request runs. Called by the generated `EmulatedService::new(engine)` constructor.
    pub fn new(engine: ::std::sync::Arc<Eng>) -> Self {
        Self { engine }
    }
}

impl<Eng: ::std::marker::Send + ::std::marker::Sync + 'static> smithy_server_runtime::Operation
    for AssociateAdminAccount<Eng>
{
    type Input = AssociateAdminAccountInput;
    type Output = AssociateAdminAccountOutput;
    type Error = AssociateAdminAccountError;

    const NAME: &'static str = "AssociateAdminAccount";
    const INPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::ASSOCIATE_ADMIN_ACCOUNT_INPUT_SCHEMA;
    const OUTPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = ASSOCIATE_ADMIN_ACCOUNT_OUTPUT_SCHEMA;
    const SUCCESS_STATUS: u16 = 200u16;

    async fn handle(
        &self,
        input: Self::Input,
        ctx: &smithy_server_runtime::OperationContext<'_>,
    ) -> Result<Self::Output, Self::Error> {
        let _ = ctx;
        let Some(state) = crate::state::service_state(&*self.engine) else {
            return Err(AssociateAdminAccountErrorModeled::InternalErrorException(
                InternalErrorException {
                    message: Some("the Firewall Manager store is unavailable".to_string()),
                },
            )
            .into());
        };

        // "This account must be a member account of the organization in
        // Organizations whose resources you want to protect" — `AdminAccount`'s
        // own documentation, and the operation's. Who belongs to the
        // organization is Organizations' state, so the account is resolved there
        // ([`crate::state::non_member_account_refusal`]) and one that
        // organization does not hold is refused as a bad parameter instead of
        // becoming this service's administrator — and so the organization roster
        // this service derives from the association, and the authorization gate
        // the association IS, rest on an account the organization really holds.
        //
        // Read BEFORE this store's guard is taken: it takes the Organizations
        // store's lock, and this service holds no lock of its own while it does.
        if let Some(refusal) = crate::state::non_member_account_refusal(
            &*self.engine,
            "AdminAccount",
            &input.admin_account,
        ) {
            return Err(AssociateAdminAccountErrorModeled::InvalidInputException(refusal).into());
        }

        // ONE reading of the clock for the whole request: this handler resolves
        // the association, decides from it and then writes it, and `SystemTime`
        // is not monotonic, so a second reading could see the slot free and then
        // taken, and would stamp the record it persists from an instant other
        // than the one the decision was made at.
        let now = ::std::time::SystemTime::now();

        let mut store = state.lock();
        // Resolved AS OF `now`: this resolver settles what the clock owes at that
        // instant before it answers, so a disassociation already completed frees
        // the administrator slot for this request rather than blocking it, and
        // the write below neither re-derives the active-association predicate nor
        // reads the clock again.
        let current = store
            .active_admin_account_mut_at(now)
            .map(|admin| (admin.account_id.clone(), admin.removal_pending()));
        match current {
            // Idempotent re-association: this account already IS the default
            // administrator, so there is nothing to change.
            Some((existing, false)) if existing == input.admin_account => {
                Ok(AssociateAdminAccountOutput)
            }
            // This account is still the administrator, but its role is being
            // deleted on the way out of the organisation, so the association the
            // caller asks for cannot be made (not even for the same account: the
            // record is not one a retry can be answered from).
            Some((existing, true)) => Err(
                AssociateAdminAccountErrorModeled::InvalidOperationException(
                    InvalidOperationException {
                        message: Some(format!(
                            "the Firewall Manager administrator association for account \
                             {existing} is pending deletion"
                        )),
                    },
                )
                .into(),
            ),
            // A different account is already associated. An organisation has one
            // default administrator, so there is no second association to make —
            // which is what `InvalidOperationException` reports.
            Some((existing, false)) => Err(
                AssociateAdminAccountErrorModeled::InvalidOperationException(
                    InvalidOperationException {
                        message: Some(format!(
                            "account {existing} is already set as the Firewall Manager \
                             administrator"
                        )),
                    },
                )
                .into(),
            ),
            None => {
                store.admin_account = Some(crate::state::AdminAccountRecord {
                    account_id: input.admin_account.clone(),
                    role_status: crate::state::ROLE_STATUS_READY.to_string(),
                    // The instant the decision above was made at, not a second
                    // reading of the clock.
                    associated_at: now,
                    removal_due: None,
                });
                Ok(AssociateAdminAccountOutput)
            }
        }
    }
}
