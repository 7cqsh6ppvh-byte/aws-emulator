// SPDX-License-Identifier: CC0-1.0

//! @op GetPaymentInstrumentBalance
//!
//! REPORTS the balance a payment instrument holds in one token on one blockchain chain:
//! `POST /payments/getPaymentInstrumentBalance -> 200`.
//!
//! The instrument is the one `CreatePaymentInstrument` minted
//! ([`crate::state::PaymentInstrumentRecord`]), so this read computes its answer from what
//! was stored and resolves what the request named before reporting anything:
//!
//! 1. The MANAGER is the pre-condition every call of the payments plane keeps
//!    ([`crate::state::payment_manager_resolved`]): a payment manager is created through the
//!    AgentCore CONTROL plane, so a request naming one the account does not hold — a manager
//!    a delete has already carried out included — is denied in that plane's one sentence
//!    before any instrument is looked up, and the balance of an instrument under a manager
//!    nothing owns is never reported.
//! 2. The INSTRUMENT is read off this service's own store: the id has to name an instrument
//!    that manager owns and that draws on the connector the request named, else the request
//!    addresses no instrument of this account and is the modelled 404.
//! 3. The BALANCE is what this plane holds for that wallet in the token asked for, on the
//!    chain asked for ([`crate::state::PaymentInstrumentRecord::token_balance`]): the funds
//!    of an embedded crypto wallet are held on the blockchain network itself, which this
//!    emulator does not reach and no operation of this service credits or debits, so the
//!    amount is the zero base units the wallet was created with, reported with the decimal
//!    places the token carries and the network family the chain belongs to.
//!
//! ## Input
//!
//! * `paymentManagerArn` (PaymentManagerArn) **required** — the manager that owns the
//!   instrument.
//! * `paymentConnectorId` (PaymentConnectorId) **required** — the connector the instrument
//!   draws on.
//! * `paymentInstrumentId` (PaymentInstrumentId) **required** — the instrument to report the
//!   balance of.
//! * `chain` (BlockchainChainId) **required** — the chain the balance is read on.
//! * `token` (InstrumentBalanceToken) **required** — the token the balance is read in.
//! * `agentName`, `userId` (`@httpHeader`) — the agent and user the request is made for,
//!   carried for observability.
//!
//! ## Output
//!
//! * `paymentInstrumentId` **required** — the instrument reported on.
//! * `tokenBalance` (TokenBalance) **required** — `amount` in the token's smallest
//!   denomination, its `decimals`, the `token`, the `network` family and the `chain`.
//!
//! ## Errors
//!
//! * `AccessDeniedException` (HTTP 403) — the account holds no payment manager of that ARN.
//! * `ResourceNotFoundException` (HTTP 404) — that manager owns no such payment instrument.
//! * `ValidationException` (HTTP 400) — the request names a chain or token this plane
//!   reports no balance for.
//! * `InternalServerException` (HTTP 500) — the shared engine does not carry this service's
//!   state.
//! * `ThrottlingException` (HTTP 429).
//!
//! ---
//!
//! # Modeled contract for `GetPaymentInstrumentBalance`
//!
//! What AWS documents for this operation, from this service's Smithy model. HTML is
//! stripped and long entries are clipped at ` …`. For the FULL text of any one item,
//! ask the model rather than reading the raw JSON:
//!
//! ```text
//! smithy_query(query="doc",shape="<Shape>",member="<Member>",model_path="services/service-com-amazonaws-bedrockagentcore-amazonbedrockagentcore/smithy-model/com-amazonaws-bedrockagentcore-amazonbedrockagentcore.json")
//! ```
//!
//! Get the balance of a payment instrument.
//!
//! ## Input
//!
//! * `agentName` (PaymentAgentName, len ..256) — The agent name associated with this request,
//!   used for observability.
//! * `chain` (BlockchainChainId, one of: BASE | BASE_SEPOLIA | ETHEREUM | SOLANA |
//!   SOLANA_DEVNET) **required** — The specific blockchain chain to query balance on.
//!   Required because balances are chain-specific.
//! * `paymentConnectorId` (PaymentConnectorId, len 12..211, pattern
//!   ^([0-9a-z][-]?){1,100}-[0-9a-z]{10}$) **required** — The ID of the payment connector
//!   associated with this instrument.
//! * `paymentInstrumentId` (PaymentInstrumentId, len 34..34, pattern
//!   ^payment-instrument-[0-9a-zA-Z-]{15}$) **required** — The ID of the payment instrument
//!   to query balance for.
//! * `paymentManagerArn` (PaymentManagerArn, len 66..2048, pattern
//!   ^arn:(aws|aws-[a-z0-9-]+):bedrock-agentcore:[a-z0-9-]+:[0-9]{12}:payment-manager/[a-z0-9]([a-z0-9-]{0,47}[a-z0-9])?-[a-z
//!   …) **required** — The ARN of the payment manager that owns this payment instrument.
//! * `token` (InstrumentBalanceToken, one of: USDC) **required** — The token to query balance
//!   for. Only tokens supported for X402 payments are returned.
//! * `userId` (UserId, len ..120) — The user ID associated with this payment instrument.
//!
//! ## Output
//!
//! * `paymentInstrumentId` (PaymentInstrumentId, len 34..34, pattern
//!   ^payment-instrument-[0-9a-zA-Z-]{15}$) **required** — The ID of the payment instrument.
//! * `tokenBalance` (TokenBalance) **required** — The balance of the supported token on the
//!   requested chain.
//!
//! ## Errors
//!
//! * `AccessDeniedException` (HTTP 403) — The exception that occurs when you do not have
//!   sufficient permissions to perform an action. Verify that your IAM policy includes the
//!   necessary permissions for the operation you are trying to perform.
//! * `InternalServerException` (HTTP 500) — The exception that occurs when the service
//!   encounters an unexpected internal error. This is a temporary condition that will resolve
//!   itself with retries. We recommend implementing exponential backoff retry logic in your
//!   application.
//! * `ResourceNotFoundException` (HTTP 404) — The exception that occurs when the specified
//!   resource does not exist. This can happen when using an invalid identifier or when trying
//!   to access a resource that has been deleted.
//! * `ThrottlingException` (HTTP 429) — The exception that occurs when the request was denied
//!   due to request throttling. This happens when you exceed the allowed request rate for an
//!   operation. Reduce the frequency of requests or implement exponential backoff retry logic
//!   in your application.
//! * `ValidationException` (HTTP 400) — The exception that occurs when the input fails to
//!   satisfy the constraints specified by the service. Check the error message for details
//!   about which input parameter is invalid and correct your request.

#[allow(unused_imports)]
use super::types::*;

// `#[operation_error]` below expands to an invocation of the LOCAL declarative
// `smithy!` macro, which this line is what emits into the module. Without it the
// expansion fails with `cannot find macro 'smithy' in this scope` and the
// `GetPaymentInstrumentBalanceError` enum is never produced.
smithy_macros::smithy_model!("smithy-model/com-amazonaws-bedrockagentcore-amazonbedrockagentcore.json");

// The operation's MODELED errors. `#[operation_error]` accepts only variants the
// model declares for this operation, so the scaffold's `NotImplemented` cannot live
// here — hence the `GetPaymentInstrumentBalanceError` alias below. An operation that models no errors
// generates an UNINHABITED enum here, which is correct and expected: there is nothing
// to construct until the model says otherwise.
#[smithy_macros::operation_error("com.amazonaws.bedrockagentcore#GetPaymentInstrumentBalance")]
#[derive(Debug)]
pub enum GetPaymentInstrumentBalanceErrorModeled {
    AccessDeniedException(AccessDeniedException),
    InternalServerException(InternalServerException),
    ResourceNotFoundException(ResourceNotFoundException),
    ThrottlingException(ThrottlingException),
    ValidationException(ValidationException),
}

/// This operation's error channel, as the generated `impl Operation` names it
/// (`crate::ops::get_payment_instrument_balance::GetPaymentInstrumentBalanceError`). Wrapping the modeled enum is what
/// lets a scaffolded operation answer 501 for one whose model declares no errors at all.
pub type GetPaymentInstrumentBalanceError = crate::scaffolded::Scaffolded<GetPaymentInstrumentBalanceErrorModeled>;

/// Lets `?` and `.into()` lift a modeled failure into the error channel, so an
/// implemented handler writes `Err(SomeModeledError.into())` rather than naming the
/// wrapper variant. See `crate::scaffolded` for how to drop the wrapper entirely once
/// this operation is implemented.
impl From<GetPaymentInstrumentBalanceErrorModeled> for GetPaymentInstrumentBalanceError {
    fn from(modeled: GetPaymentInstrumentBalanceErrorModeled) -> Self {
        crate::scaffolded::Scaffolded::Modeled(modeled)
    }
}

/// The modelled server error for an engine that does not carry this service's state, which
/// is the only way the store can be out of reach: this operation writes nothing in that
/// case, because it writes nothing at all.
fn missing_state() -> GetPaymentInstrumentBalanceError {
    GetPaymentInstrumentBalanceErrorModeled::InternalServerException(InternalServerException {
        message: Some("the shared engine does not carry this service's state".to_string()),
    })
    .into()
}

/// The `GetPaymentInstrumentBalance` operation.
///
/// Owns the shared engine (the constructor seam) and implements
/// [`smithy_server_runtime::Operation`]. Generic over the engine type `Eng`, so this
/// crate names no concrete engine type: a migrated service that needs state picks a
/// concrete engine where it mounts the service, not here.
pub struct GetPaymentInstrumentBalance<Eng> {
    engine: ::std::sync::Arc<Eng>,
}

impl<Eng> GetPaymentInstrumentBalance<Eng> {
    /// Construct the operation from the shared engine. INFALLIBLE — the engine is a
    /// construction-time dependency, so engine access is guaranteed by the time any
    /// request runs. Called by the generated `EmulatedService::new(engine)` constructor.
    pub fn new(engine: ::std::sync::Arc<Eng>) -> Self {
        Self { engine }
    }
}

impl<Eng: ::std::marker::Send + ::std::marker::Sync + 'static> smithy_server_runtime::Operation
    for GetPaymentInstrumentBalance<Eng>
{
    type Input = GetPaymentInstrumentBalanceInput;
    type Output = GetPaymentInstrumentBalanceOutput;
    type Error = GetPaymentInstrumentBalanceError;

    const NAME: &'static str = "GetPaymentInstrumentBalance";
    const INPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::GET_PAYMENT_INSTRUMENT_BALANCE_INPUT_SCHEMA;
    const OUTPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::GET_PAYMENT_INSTRUMENT_BALANCE_OUTPUT_SCHEMA;
    const SUCCESS_STATUS: u16 = 200u16;

    async fn handle(
        &self,
        input: Self::Input,
        ctx: &smithy_server_runtime::OperationContext<'_>,
    ) -> Result<Self::Output, Self::Error> {
        // Every member this operation reads is bound into `input` by the centralized request
        // walk, the two `@httpHeader` members included.
        let _ = ctx;
        // The payment manager is resolved FIRST, against the component that owns it: a
        // manager the account does not hold — one a delete has already carried out included
        // — is the plane's own denial, so no instrument of it is looked up and the refusal
        // discloses nothing about what the id named.
        crate::state::payment_manager_resolved(&*self.engine, &input.payment_manager_arn).map_err(
            |denial| match denial {
                Some(message) => GetPaymentInstrumentBalanceErrorModeled::AccessDeniedException(
                    AccessDeniedException {
                        message: Some(message.to_string()),
                    },
                )
                .into(),
                None => missing_state(),
            },
        )?;

        let state = crate::state::service_state(&*self.engine).ok_or_else(missing_state)?;
        let store = state.lock();
        // The instrument the request addressed, under the manager that owns it and on the
        // connector it draws on: an id naming none of this manager's instruments addresses
        // nothing to report a balance of.
        let instrument = store
            .payment_instrument(
                &input.payment_manager_arn,
                &input.payment_instrument_id,
                Some(&input.payment_connector_id),
            )
            .ok_or_else(|| {
                GetPaymentInstrumentBalanceErrorModeled::ResourceNotFoundException(
                    ResourceNotFoundException {
                        message: Some(crate::state::payment_instrument_not_found(
                            &input.payment_instrument_id,
                        )),
                    },
                )
            })?;

        // The balance of that instrument in the token asked for, on the chain asked for.
        // Both are modelled enums the request boundary has already held, so a value with no
        // balance to report cannot reach here; the refusal states which member would have to
        // change if one ever did.
        let token_balance = instrument
            .token_balance(&input.chain, &input.token)
            .ok_or_else(|| {
                crate::scaffolded::Scaffolded::validation(format!(
                    "no balance is reported for token {} on chain {}",
                    input.token, input.chain
                ))
            })?;

        Ok(GetPaymentInstrumentBalanceOutput {
            payment_instrument_id: instrument.payment_instrument_id.clone(),
            token_balance,
        })
    }
}
