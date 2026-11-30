// SPDX-License-Identifier: CC0-1.0

//! The PAYMENTS plane's traditional-commerce state: the payment INTENTS this service holds,
//! their buyer approvals and their captures.
//!
//! A payment intent is MINTED by `CreatePaymentIntent` — the call that opens it names the
//! payment manager that owns it, the connector it will be paid through, the checkout details
//! being bought and the capture timing the agent asked for, and this emulator mints the
//! `paymentIntentId` it is addressed by ([`mint_payment_intent_id`]). Every later call of the
//! family addresses that record: `CreateBuyerApprovalUrl` issues the URL the buyer approves
//! the current version through, `InitiatePaymentIntent` opens the partner-side session,
//! `AuthorizePaymentIntent` completes the provider authorization, `CapturePaymentIntent`
//! settles held funds, `CancelPaymentIntent` abandons or voids the intent and
//! `GetPaymentIntent` reports the record, its captures included.
//!
//! WHAT THE STATUS MEANS is the model's own `PaymentIntentStatus` ladder, and the stored
//! status is the only thing that decides whether a call is admitted
//! ([`PaymentIntentRecord::requires_status`]): `CREATED` after the create, `INITIATED` once a
//! partner session exists, `AUTHORIZED` once the provider holds the funds,
//! `PARTIALLY_CAPTURED` while some of them are settled, `CAPTURED` when all of them are, and
//! `CANCELLED` for an intent abandoned before authorization or whose authorization was
//! voided. `SAVE_PENDING` / `SAVED` are the same ladder for the `SETUP` (save-and-reuse)
//! strategy, which charges a saved method rather than funds held at authorization.
//!
//! BUYER APPROVAL is collected OUTSIDE this API: `CreateBuyerApprovalUrl` hands out the URL
//! the buyer opens, and `InitiatePaymentIntent` is documented to open a partner session
//! "only after Buyer Approval is confirmed for the current PaymentIntent version". No
//! modelled operation confirms it, so the confirmation the issued URL collects is a change
//! the CLOCK owes this store: it comes due [`BUYER_APPROVAL_CONFIRMATION_SPAN`] after the URL
//! is issued and is materialised by whichever call of the family next reaches the intent
//! ([`PaymentIntentRecord::settle_buyer_approval_as_of`]), so a caller that initiates
//! immediately still sees the in-progress state and its refusal.
//!
//! A manager is created by the AgentCore CONTROL plane, so whether the account holds the one
//! a request names is resolved against the component that owns it
//! ([`super::payment_manager_resolved`]) — the same pre-condition every other call of this
//! plane keeps.
//!
//! The plane has an explicit ceiling: `CreatePaymentIntent` is its growth site and a caller
//! chooses both the manager it creates under and the `clientToken` each insert is recorded
//! with, so it is bounded by [`MAX_PAYMENT_INTENTS`] and
//! [`MAX_PAYMENT_INTENT_IDEMPOTENCY_RECORDS`], each evicting its least recently written
//! record once that maximum is passed.

use std::time::{Duration, SystemTime};

use bigdecimal::BigDecimal;

use crate::ops::types::{
    Capture, PaymentIntent, PaymentIntentAmount, PaymentIntentCheckoutDetails,
};

use super::ComAmazonawsBedrockagentcoreAmazonbedrockagentcoreState;

/// The most payment intents this emulator retains; the least recently created one is evicted
/// once the store passes it.
///
/// An EMULATOR ceiling, not an AWS quota: every `CreatePaymentIntent` appends a record, so
/// without one a caller looping on the create would grow the process heap without end.
pub const MAX_PAYMENT_INTENTS: usize = 256;

/// The most `CreatePaymentIntent` `clientToken` records this emulator retains.
pub const MAX_PAYMENT_INTENT_IDEMPOTENCY_RECORDS: usize = 1_000;

/// The most captures one payment intent carries: `PaymentIntent$captures` targets
/// `CaptureList`, whose `@length` is `max 100` (source: smithy_query query="shape"
/// shape="PaymentIntent"), so an intent cannot hold more than that many and a capture past it
/// is refused rather than stored.
pub const MAX_CAPTURES_PER_PAYMENT_INTENT: usize = 100;

/// The prefix every `paymentIntentId` carries, fixed by `PaymentIntentId`'s pattern
/// `^payment-intent-[0-9a-zA-Z-]{15}$` (source: smithy_query query="shape"
/// shape="PaymentIntentId").
pub const PAYMENT_INTENT_ID_PREFIX: &str = "payment-intent-";

/// The prefix every `captureId` carries, fixed by `CaptureId`'s pattern
/// `^capture-[0-9a-zA-Z-]{15}$` (source: smithy_query query="shape" shape="CaptureId").
pub const CAPTURE_ID_PREFIX: &str = "capture-";

/// `PaymentIntentStatus` for an intent the create has just opened (source: smithy_query
/// query="shape" shape="PaymentIntentStatus"; the values below are from that one enum).
pub const PAYMENT_INTENT_CREATED: &str = "CREATED";

/// `PaymentIntentStatus` for an intent a partner-side session has been opened for.
pub const PAYMENT_INTENT_INITIATED: &str = "INITIATED";

/// `PaymentIntentStatus` for an intent whose funds the provider holds but has not captured.
pub const PAYMENT_INTENT_AUTHORIZED: &str = "AUTHORIZED";

/// `PaymentIntentStatus` for an intent part of whose authorized funds has been captured.
pub const PAYMENT_INTENT_PARTIALLY_CAPTURED: &str = "PARTIALLY_CAPTURED";

/// `PaymentIntentStatus` for an intent whose funds have been captured.
pub const PAYMENT_INTENT_CAPTURED: &str = "CAPTURED";

/// `PaymentIntentStatus` for an intent abandoned before authorization, or whose
/// authorization has been voided.
pub const PAYMENT_INTENT_CANCELLED: &str = "CANCELLED";

/// `PaymentIntentStatus` for a `SETUP` intent whose hosted save is waiting for the buyer.
pub const PAYMENT_INTENT_SAVE_PENDING: &str = "SAVE_PENDING";

/// `PaymentIntentStatus` for a `SETUP` intent with a payment method saved for later
/// off-session charges.
pub const PAYMENT_INTENT_SAVED: &str = "SAVED";

/// `CaptureStatus` for funds the provider has captured (source: smithy_query query="shape"
/// shape="CaptureStatus", values CAPTURE_PENDING | CAPTURED | FAILED).
pub const CAPTURE_CAPTURED: &str = "CAPTURED";

/// `CaptureStrategy` that captures funds at authorization (source: smithy_query
/// query="shape" shape="CaptureStrategy", values INSTANT | FUTURE | SETUP).
pub const CAPTURE_STRATEGY_INSTANT: &str = "INSTANT";

/// `CaptureStrategy` that holds funds for a later `CapturePaymentIntent`.
pub const CAPTURE_STRATEGY_FUTURE: &str = "FUTURE";

/// `CaptureStrategy` that saves a payment method with no charge (save-and-reuse).
pub const CAPTURE_STRATEGY_SETUP: &str = "SETUP";

/// `BuyerApprovalStatus` for a version no approval URL has been issued for yet (source:
/// smithy_query query="shape" shape="BuyerApprovalStatus").
pub const BUYER_APPROVAL_REQUIRED: &str = "BUYER_APPROVAL_REQUIRED";

/// `BuyerApprovalStatus` while an issued URL is waiting to be redeemed by the buyer.
pub const BUYER_APPROVAL_IN_PROGRESS: &str = "BUYER_APPROVAL_IN_PROGRESS";

/// `BuyerApprovalStatus` once the buyer has approved the current version.
pub const BUYER_APPROVAL_CONFIRMED: &str = "BUYER_APPROVAL_CONFIRMED";

/// `AmountMode` that treats `totalAmount` as a ceiling rather than an exact charge (source:
/// smithy_query query="shape" shape="AmountMode", values EXACT | UPTO).
pub const AMOUNT_MODE_UPTO: &str = "UPTO";

/// How long after a buyer approval URL is issued the approval it collects comes due.
///
/// A CHOSEN span, not a published one: the approval is a buyer's act on a surface outside this
/// API and no modelled operation reports or confirms it, so this emulator owes the
/// confirmation a short while after the URL that collects it is handed out. It is never zero,
/// so a caller that initiates straight after creating the URL still observes
/// [`BUYER_APPROVAL_IN_PROGRESS`] and the refusal that goes with it.
pub const BUYER_APPROVAL_CONFIRMATION_SPAN: Duration = Duration::from_secs(3);

/// How long an issued buyer approval URL may be redeemed in — `expiresAt` is documented as
/// the "deadline for the first redemption of this URL" and AWS publishes no value for it, so
/// this window is the EMULATOR's own.
pub const BUYER_APPROVAL_URL_VALIDITY: Duration = Duration::from_secs(900);

/// How long after a `SETUP` intent is initiated the buyer's saving of a payment method on the
/// hosted surface comes due.
///
/// A CHOSEN span, for the same reason [`BUYER_APPROVAL_CONFIRMATION_SPAN`] is one: the save
/// happens on a surface outside this API and no modelled operation reports or confirms it.
/// It is never zero, so a caller that tries to charge the saved method straight after
/// initiating still observes [`PAYMENT_INTENT_SAVE_PENDING`] and the refusal that goes with
/// it.
pub const HOSTED_SAVE_SPAN: Duration = Duration::from_secs(3);

/// How this service words the `ResourceNotFoundException` a payment-intent call is refused
/// with when the manager holds no intent of that id: the service's own not-found sentence for
/// the resource that did not resolve ([`super::resource_not_found_message`]), whose only
/// variable part is the `paymentIntentId` the REQUEST named.
pub fn payment_intent_not_found_message(payment_intent_id: &str) -> String {
    super::resource_not_found_message(super::NotFoundResource::PaymentIntent, payment_intent_id)
}

/// How this service words the refusal of a call the intent's current status does not admit:
/// the operation, the statuses it requires and the status the intent is actually in.
///
/// One sentence for every operation of the family, so the same condition cannot be worded two
/// ways, and it carries nothing but the rule and the stored status.
pub fn payment_intent_status_conflict_message(
    operation: &str,
    required: &[&str],
    actual: &str,
) -> String {
    format!(
        "{operation} requires a payment intent in {} status, not {actual}",
        joined_with_or(required)
    )
}

/// How this service words the refusal of a call that needs the buyer to have approved the
/// intent's current version: the rule, and the approval status the intent is actually in.
pub fn buyer_approval_required_message(operation: &str, actual: &str) -> String {
    format!(
        "{operation} requires buyer approval of the current payment intent version, and its \
         buyerApprovalStatus is {actual}"
    )
}

/// `A`, `A or B`, `A, B or C` — how a refusal lists the statuses it requires.
fn joined_with_or(values: &[&str]) -> String {
    match values {
        [] => String::new(),
        [only] => (*only).to_string(),
        [head @ .., last] => format!("{} or {last}", head.join(", ")),
    }
}

/// One capture of a payment intent: what the call that created it persisted, which is what
/// every later read of the intent reports.
#[derive(Debug, Clone)]
pub struct CaptureRecord {
    /// Minted by [`mint_capture_id`]; never client-supplied.
    pub capture_id: String,
    /// What was captured, in the currency the intent is denominated in.
    pub amount: PaymentIntentAmount,
    /// `CaptureStatus`: [`CAPTURE_CAPTURED`] for a capture this emulator settled.
    pub status: String,
    /// The provider reference for this capture, minted by the connector stand-in
    /// ([`mint_partner_reference`]).
    pub partner_capture_reference: String,
    pub created_at: SystemTime,
    pub updated_at: SystemTime,
    /// The `clientToken` the call that created this capture carried, or `None` when it
    /// carried none. An intent may be captured more than once, so the token is what tells a
    /// retry of one capture from a request for another.
    pub client_token: Option<String>,
}

impl CaptureRecord {
    /// This capture as the modelled `Capture`, which is what the capture, the authorization
    /// that created it and every read of the intent report.
    pub fn capture(&self) -> Capture {
        Capture {
            capture_id: self.capture_id.clone(),
            capture_amount: self.amount.clone(),
            status: self.status.clone(),
            partner_capture_reference: Some(self.partner_capture_reference.clone()),
            created_at: ::aws_smithy_types::DateTime::from(self.created_at),
            updated_at: ::aws_smithy_types::DateTime::from(self.updated_at),
        }
    }
}

/// The buyer approval URL issued for one version of a payment intent, and the window it may
/// be redeemed in.
#[derive(Debug, Clone)]
pub struct BuyerApprovalRecord {
    /// The intent version this URL collects approval of.
    pub version: i32,
    /// The one origin permitted to embed the widget, as the issuing request named it.
    pub parent_origin: String,
    /// The URL handed out, signed against this emulator by the operation that issued it.
    pub url: String,
    pub issued_at: SystemTime,
    /// The deadline for the first redemption of this URL.
    pub expires_at: SystemTime,
    /// When the confirmation this URL collects comes due
    /// ([`BUYER_APPROVAL_CONFIRMATION_SPAN`]).
    pub confirmed_due_at: SystemTime,
    /// The `clientToken` the issuing request carried, which is what lets a replay of it
    /// answer with the URL it already created rather than a second one.
    pub client_token: Option<String>,
}

/// One payment intent: what the create persisted plus every change the calls of the family
/// made to it, which is what every read of the intent reports.
#[derive(Debug, Clone)]
pub struct PaymentIntentRecord {
    /// Minted by [`mint_payment_intent_id`]; never client-supplied.
    pub payment_intent_id: String,
    /// The manager that owns this intent, as the creating request spelled it.
    pub payment_manager_arn: String,
    /// The single connector selected when this intent was created.
    pub payment_connector_id: String,
    /// The user the creating request named, kept because the member is documented as the
    /// user "associated with this payment intent".
    pub user_id: Option<String>,
    /// The agent the creating request named, kept because the member is documented as
    /// carrying the agent "associated with this request, used for observability".
    pub agent_name: Option<String>,
    /// What is being bought, as the creating request stated it.
    pub checkout_details: PaymentIntentCheckoutDetails,
    /// `CaptureStrategy`, set at the create and never changed afterwards.
    pub capture_strategy: String,
    /// `PaymentIntentStatus`, as the last call that changed this intent left it.
    pub status: String,
    /// The immutable business version this record represents. The create opens version 1 and
    /// no modelled operation of this family changes the checkout details a buyer approves, so
    /// nothing here supersedes it.
    pub version: i32,
    /// `BuyerApprovalStatus` for [`Self::version`].
    pub buyer_approval_status: String,
    /// The approval URL issued for the current version, or `None` while none has been.
    pub buyer_approval: Option<BuyerApprovalRecord>,
    /// For a `SETUP` (save-and-reuse) intent, when the buyer's saving of a payment method on
    /// the hosted surface comes due ([`HOSTED_SAVE_SPAN`]); `None` for every other capture
    /// strategy, and until the intent is initiated.
    pub save_due_at: Option<SystemTime>,
    /// What the provider holds, set at authorization.
    pub authorized_amount: Option<PaymentIntentAmount>,
    /// The partner-side session reference, set when the intent is initiated.
    pub partner_intent_reference: Option<String>,
    /// For a `SETUP` (save-and-reuse) intent, the hosted URL the buyer opens to save a
    /// payment method with no charge, signed against this emulator when the intent was
    /// initiated. `None` for every other capture strategy, which charges at authorization
    /// instead of saving a method.
    pub partner_setup_checkout_url: Option<String>,
    /// The provider authorization reference, set at authorization and consumed by a capture
    /// or a cancel.
    pub partner_authorization_reference: Option<String>,
    /// The captures created against this intent, oldest first.
    pub captures: Vec<CaptureRecord>,
    pub created_at: SystemTime,
    /// When this intent was last changed by a call: its creation instant until one does.
    pub updated_at: SystemTime,
    /// The value [`ComAmazonawsBedrockagentcoreAmazonbedrockagentcoreState::next_seq`] handed
    /// this intent: its eviction order, and what keeps two intents created in the same
    /// millisecond apart.
    pub seq: u64,
}

impl PaymentIntentRecord {
    /// An intent as the call that creates it leaves it: the checkout, the connector and the
    /// capture timing that call asked for, at version 1, in [`PAYMENT_INTENT_CREATED`] with
    /// the buyer's approval of that version still to be collected.
    #[allow(clippy::too_many_arguments)]
    pub fn created(
        seq: u64,
        payment_manager_arn: String,
        payment_connector_id: String,
        user_id: Option<String>,
        agent_name: Option<String>,
        checkout_details: PaymentIntentCheckoutDetails,
        capture_strategy: String,
        created_at: SystemTime,
    ) -> Self {
        Self {
            payment_intent_id: mint_payment_intent_id(created_at, seq),
            payment_manager_arn,
            payment_connector_id,
            user_id,
            agent_name,
            checkout_details,
            capture_strategy,
            status: PAYMENT_INTENT_CREATED.to_string(),
            version: 1,
            buyer_approval_status: BUYER_APPROVAL_REQUIRED.to_string(),
            buyer_approval: None,
            authorized_amount: None,
            partner_intent_reference: None,
            partner_setup_checkout_url: None,
            save_due_at: None,
            partner_authorization_reference: None,
            captures: Vec::new(),
            created_at,
            // Nothing has changed this intent yet, so the last instant it changed is the
            // instant it came into being.
            updated_at: created_at,
            seq,
        }
    }

    /// Whether this intent is one the payment manager `payment_manager_arn` owns.
    ///
    /// The ARN is compared WHOLE, the way the manager's own existence is resolved: it names
    /// the partition, region and account the manager lives in, so an ARN that agrees only on
    /// the id addresses a manager somewhere else, whose intents are not these.
    pub fn owned_by(&self, payment_manager_arn: &str) -> bool {
        self.payment_manager_arn == payment_manager_arn
    }

    /// The currency this intent is denominated in: the one its `totalAmount` carries, which
    /// every amount of it has to agree with.
    pub fn currency(&self) -> &str {
        self.checkout_details.total_amount.currency.as_str()
    }

    /// Materialise the buyer's approval of the current version when the clock has already
    /// made it due, and say whether anything changed.
    ///
    /// This is the ONLY change any reporting call of the family writes: the confirmation was
    /// owed at [`BuyerApprovalRecord::confirmed_due_at`] whether or not anybody called, so the
    /// instant it is recorded at is that due instant and not the instant it was noticed.
    pub fn settle_buyer_approval_as_of(&mut self, now: SystemTime) -> bool {
        if self.buyer_approval_status != BUYER_APPROVAL_IN_PROGRESS {
            return false;
        }
        let Some(approval) = self.buyer_approval.as_ref() else {
            return false;
        };
        if now < approval.confirmed_due_at {
            return false;
        }
        let due = approval.confirmed_due_at;
        self.buyer_approval_status = BUYER_APPROVAL_CONFIRMED.to_string();
        self.updated_at = self.updated_at.max(due);
        true
    }

    /// Materialise every change the clock has already made due to this intent, and say
    /// whether anything changed: the buyer's approval of the current version
    /// ([`Self::settle_buyer_approval_as_of`]) and, for a `SETUP` intent, the buyer's saving
    /// of a payment method on the hosted surface ([`Self::settle_hosted_save_as_of`]).
    pub fn settle_as_of(&mut self, now: SystemTime) -> bool {
        let approved = self.settle_buyer_approval_as_of(now);
        let saved = self.settle_hosted_save_as_of(now);
        approved || saved
    }

    /// Materialise the buyer's SAVING of a payment method for a `SETUP` intent when the clock
    /// has already made it due, and say whether anything changed.
    ///
    /// Owed at [`Self::save_due_at`] whether or not anybody called, so the instant it is
    /// recorded at is that due instant.
    pub fn settle_hosted_save_as_of(&mut self, now: SystemTime) -> bool {
        if self.status != PAYMENT_INTENT_SAVE_PENDING {
            return false;
        }
        let Some(due) = self.save_due_at else {
            return false;
        };
        if now < due {
            return false;
        }
        self.status = PAYMENT_INTENT_SAVED.to_string();
        self.updated_at = self.updated_at.max(due);
        true
    }

    /// `Ok(())` when this intent's status is one of `required`, else the sentence the family
    /// words that conflict with ([`payment_intent_status_conflict_message`]).
    pub fn requires_status(&self, operation: &str, required: &[&str]) -> Result<(), String> {
        if required.contains(&self.status.as_str()) {
            return Ok(());
        }
        Err(payment_intent_status_conflict_message(
            operation,
            required,
            &self.status,
        ))
    }

    /// `Ok(())` when the buyer has approved the current version, else the sentence that
    /// states the rule ([`buyer_approval_required_message`]).
    pub fn requires_buyer_approval(&self, operation: &str) -> Result<(), String> {
        if self.buyer_approval_status == BUYER_APPROVAL_CONFIRMED {
            return Ok(());
        }
        Err(buyer_approval_required_message(
            operation,
            &self.buyer_approval_status,
        ))
    }

    /// What this intent has captured so far: the sum of its settled captures, or `None` when
    /// none of them has settled — the modelled member is the "cumulative amount captured
    /// across all captures (aggregate roll-up)", and a capture the provider has not settled
    /// is documented as not counted in it.
    pub fn captured_amount(&self) -> Option<PaymentIntentAmount> {
        let mut total: Option<BigDecimal> = None;
        for capture in &self.captures {
            if capture.status != CAPTURE_CAPTURED {
                continue;
            }
            let Some(value) = decimal(&capture.amount.value) else {
                continue;
            };
            total = Some(total.map_or(value.clone(), |running| running + value));
        }
        total.map(|value| amount_of(&value, self.currency()))
    }

    /// The most this intent may have captured against it: what the provider holds once it is
    /// authorized, and the checkout total for a `SETUP` intent, whose `totalAmount` is the
    /// UPTO ceiling later off-session charges accumulate to.
    pub fn capture_ceiling(&self) -> Option<BigDecimal> {
        match self.authorized_amount.as_ref() {
            Some(authorized) => decimal(&authorized.value),
            None => decimal(&self.checkout_details.total_amount.value),
        }
    }

    /// How much of that ceiling is still uncaptured: the ceiling, less what has settled
    /// against it.
    pub fn remaining_capturable(&self) -> Option<BigDecimal> {
        let ceiling = self.capture_ceiling()?;
        let captured = self
            .captured_amount()
            .and_then(|amount| decimal(&amount.value))
            .unwrap_or_else(|| BigDecimal::from(0));
        Some(ceiling - captured)
    }

    /// What a capture that names no amount settles: everything still uncaptured, as the
    /// modelled amount — "omit to capture the remaining authorized amount". `None` when
    /// nothing is left to capture.
    pub fn remaining_capture_amount(&self) -> Option<PaymentIntentAmount> {
        let remaining = self.remaining_capturable()?;
        is_more_than_zero(&remaining).then(|| amount_of(&remaining, self.currency()))
    }

    /// Whether nothing is left uncaptured on this intent, which is what decides between the
    /// `CAPTURED` and `PARTIALLY_CAPTURED` status after a capture settles.
    pub fn fully_captured(&self) -> bool {
        self.remaining_capturable()
            .is_some_and(|left| !is_more_than_zero(&left))
    }

    /// The capture this `clientToken` already created against this intent, or `None` when it
    /// has created none: "reuse the same clientToken when retrying the same capture (the
    /// original result is returned and the provider is not charged again)".
    pub fn capture_for_token(&self, client_token: &str) -> Option<&CaptureRecord> {
        self.captures
            .iter()
            .find(|held| held.client_token.as_deref() == Some(client_token))
    }

    /// What the partner-side session this intent was initiated with carries, as the modelled
    /// `partnerIntentData` document: "structured JSON document from the partner", which a
    /// frontend renders the checkout from.
    ///
    /// No external payment provider runs here — the connector a payment manager names is
    /// served by this emulator itself — so the document is composed from the intent's OWN
    /// stored state: the reference the session is addressed by, the intent and connector it
    /// belongs to, the capture timing it was opened with, the amount being charged, and, for
    /// a `SETUP` intent, the hosted URL the buyer saves a payment method at. It carries no
    /// secret: nothing in this emulator holds a buyer-facing provider credential, and a
    /// credential an operation hands out is minted by the credential store rather than
    /// composed here.
    ///
    /// `None` until the intent has been initiated, which is the call that opens that session.
    pub fn partner_intent_data(&self) -> Option<::aws_smithy_types::Document> {
        use ::aws_smithy_types::Document;
        let reference = self.partner_intent_reference.as_ref()?;
        let mut members = ::std::collections::HashMap::from([
            (
                "partnerIntentReference".to_string(),
                Document::String(reference.clone()),
            ),
            (
                "paymentIntentId".to_string(),
                Document::String(self.payment_intent_id.clone()),
            ),
            (
                "paymentConnectorId".to_string(),
                Document::String(self.payment_connector_id.clone()),
            ),
            (
                "captureStrategy".to_string(),
                Document::String(self.capture_strategy.clone()),
            ),
            (
                "amount".to_string(),
                Document::Object(::std::collections::HashMap::from([
                    (
                        "value".to_string(),
                        Document::String(self.checkout_details.total_amount.value.clone()),
                    ),
                    (
                        "currency".to_string(),
                        Document::String(self.checkout_details.total_amount.currency.clone()),
                    ),
                ])),
            ),
        ]);
        if let Some(url) = self.partner_setup_checkout_url.as_ref() {
            members.insert("checkoutUrl".to_string(), Document::String(url.clone()));
        }
        Some(Document::Object(members))
    }

    /// This intent as the modelled `PaymentIntent`, which is what every operation of the
    /// family answers with.
    pub fn intent(&self) -> PaymentIntent {
        PaymentIntent {
            payment_intent_id: self.payment_intent_id.clone(),
            payment_manager_arn: self.payment_manager_arn.clone(),
            version: self.version,
            buyer_approval_status: self.buyer_approval_status.clone(),
            payment_connector_id: self.payment_connector_id.clone(),
            checkout_details: self.checkout_details.clone(),
            status: self.status.clone(),
            capture_strategy: Some(self.capture_strategy.clone()),
            authorized_amount: self.authorized_amount.clone(),
            captured_amount: self.captured_amount(),
            partner_intent_reference: self.partner_intent_reference.clone(),
            partner_authorization_reference: self.partner_authorization_reference.clone(),
            // "The captures created against this intent (populated on Get). Empty until
            // first capture", so an intent nothing has captured reports the empty list
            // rather than omitting the member.
            captures: Some(self.captures.iter().map(CaptureRecord::capture).collect()),
            created_at: ::aws_smithy_types::DateTime::from(self.created_at),
            updated_at: ::aws_smithy_types::DateTime::from(self.updated_at),
        }
    }

    /// The total order payment intents are held in: newest first, with the creation sequence
    /// breaking a tie between two intents created in the same millisecond.
    pub fn order_key(&self) -> (SystemTime, u64) {
        (self.created_at, self.seq)
    }
}

/// An exact decimal read off a modelled `AmountValue`, or `None` when the text is not one.
///
/// `AmountValue` is a decimal STRING of up to 18 integer and 18 fraction digits
/// (`^-?(0|[1-9][0-9]{0,17})(\.[0-9]{1,18})?$`), which no binary float and no fixed 96-bit
/// decimal holds exactly, so every sum and comparison of this plane runs on
/// [`BigDecimal`]. The boundary validator has already refused a value outside that pattern
/// before any handler runs, so `None` here is unreachable for a request member.
pub fn decimal(value: &str) -> Option<BigDecimal> {
    value.parse::<BigDecimal>().ok()
}

/// Whether `value` is more than zero, read off its SIGN: a decimal of this range carries one
/// already, so nothing is built to compare it with.
fn is_more_than_zero(value: &BigDecimal) -> bool {
    value.sign() == ::bigdecimal::num_bigint::Sign::Plus
}

/// Whether `value` is less than zero, read off its sign for the same reason.
fn is_less_than_zero(value: &BigDecimal) -> bool {
    value.sign() == ::bigdecimal::num_bigint::Sign::Minus
}

/// A decimal as the modelled `PaymentIntentAmount` in `currency`, rendered with the decimal
/// places the arithmetic produced, so no precision of a stated amount is lost on the way
/// back out.
pub fn amount_of(value: &BigDecimal, currency: &str) -> PaymentIntentAmount {
    PaymentIntentAmount {
        value: value.to_string(),
        currency: currency.to_string(),
    }
}

/// What the checkout's own parts add up to: the line items (`amount` × `quantity`) plus
/// `amountBreakdown.shipping` and `amountBreakdown.tax`, less `amountBreakdown.discount` —
/// or `None` when the checkout states no line items, in which case `totalAmount` is the only
/// statement of the total and there is nothing to agree with.
pub fn composed_total(checkout: &PaymentIntentCheckoutDetails) -> Option<BigDecimal> {
    let line_items = checkout.line_items.as_ref()?;
    let mut total = BigDecimal::from(0);
    for item in line_items {
        total += decimal(&item.amount.value)? * BigDecimal::from(item.quantity);
    }
    if let Some(breakdown) = checkout.amount_breakdown.as_ref() {
        if let Some(shipping) = breakdown.shipping.as_ref() {
            total += decimal(&shipping.value)?;
        }
        if let Some(tax) = breakdown.tax.as_ref() {
            total += decimal(&tax.value)?;
        }
        if let Some(discount) = breakdown.discount.as_ref() {
            total -= decimal(&discount.value)?;
        }
    }
    Some(total)
}

/// Every currency the checkout's own amounts are stated in, beside `totalAmount`'s.
pub fn checkout_currencies(checkout: &PaymentIntentCheckoutDetails) -> Vec<&str> {
    let mut stated: Vec<&str> = Vec::new();
    if let Some(line_items) = checkout.line_items.as_ref() {
        stated.extend(line_items.iter().map(|item| item.amount.currency.as_str()));
    }
    if let Some(breakdown) = checkout.amount_breakdown.as_ref() {
        stated.extend(
            [
                breakdown.shipping.as_ref(),
                breakdown.tax.as_ref(),
                breakdown.discount.as_ref(),
            ]
            .into_iter()
            .flatten()
            .map(|amount| amount.currency.as_str()),
        );
    }
    stated
}

/// Why this checkout cannot be accepted, or `None` when it can.
///
/// The RULE is the model's own: `lineItems` is documented so that, "when present, the
/// service requires the sum of `amount` × `quantity` across them, plus
/// `amountBreakdown.shipping` and `amountBreakdown.tax`, minus `amountBreakdown.discount`, to
/// equal `totalAmount`, or, for a SETUP intent whose `totalAmount` is an UPTO ceiling, not to
/// exceed it", and `amountBreakdown` so that each of its amounts "is optional, must be zero
/// or more, and must be in the same currency as `totalAmount`" (source: smithy_query
/// query="doc" shape="PaymentIntentCheckoutDetails" member="lineItems" / member
/// "amountBreakdown"). A checkout stating no line items states its total once, in
/// `totalAmount`, so there is nothing for it to agree with.
///
/// Every sentence states the rule and names the member at fault; the values it carries are
/// the REQUEST's own.
pub fn checkout_refusal(checkout: &PaymentIntentCheckoutDetails) -> Option<String> {
    let currency = checkout.total_amount.currency.as_str();
    if let Some(other) = checkout_currencies(checkout)
        .into_iter()
        .find(|stated| *stated != currency)
    {
        return Some(format!(
            "every amount in checkoutDetails must be in the same currency as \
             checkoutDetails.totalAmount, {currency}, and one of them is in {other}"
        ));
    }
    if let Some(breakdown) = checkout.amount_breakdown.as_ref() {
        let negative = [
            ("shipping", breakdown.shipping.as_ref()),
            ("tax", breakdown.tax.as_ref()),
            ("discount", breakdown.discount.as_ref()),
        ]
        .into_iter()
        .filter_map(|(member, amount)| amount.map(|amount| (member, amount)))
        .find(|(_, amount)| {
            decimal(&amount.value).is_some_and(|value| is_less_than_zero(&value))
        });
        if let Some((member, amount)) = negative {
            return Some(format!(
                "checkoutDetails.amountBreakdown.{member} must be zero or more, and it is {}",
                amount.value
            ));
        }
    }
    let composed = composed_total(checkout)?;
    let total = decimal(&checkout.total_amount.value)?;
    if checkout.amount_mode.as_deref() == Some(AMOUNT_MODE_UPTO) {
        if composed > total {
            return Some(format!(
                "checkoutDetails.lineItems with checkoutDetails.amountBreakdown total \
                 {composed}, which must not exceed the checkoutDetails.totalAmount ceiling \
                 of {total}"
            ));
        }
        return None;
    }
    if composed != total {
        return Some(format!(
            "checkoutDetails.lineItems with checkoutDetails.amountBreakdown total \
             {composed}, which must equal checkoutDetails.totalAmount of {total}"
        ));
    }
    None
}

/// Why no further capture can be created against this intent, or `None` when one can: the
/// modelled `CaptureList` holds at most [`MAX_CAPTURES_PER_PAYMENT_INTENT`] of them.
pub fn capture_capacity_refusal(record: &PaymentIntentRecord) -> Option<String> {
    (record.captures.len() >= MAX_CAPTURES_PER_PAYMENT_INTENT).then(|| {
        format!("a payment intent carries at most {MAX_CAPTURES_PER_PAYMENT_INTENT} captures")
    })
}

/// Why a capture of `requested` cannot be settled against `record`, or `None` when it can.
///
/// The RULE is the model's: `captureAmount` is "the amount to capture. Omit to capture the
/// remaining authorized amount", a capture settles what the provider HOLDS, and the roll-up
/// `capturedAmount` is cumulative across captures — so a capture may not take the settled
/// total above what was authorized (for a `SETUP` intent, above the UPTO ceiling the checkout
/// total states), and it is in the currency the intent is denominated in.
pub fn capture_amount_refusal(
    record: &PaymentIntentRecord,
    requested: &PaymentIntentAmount,
) -> Option<String> {
    if requested.currency != record.currency() {
        return Some(format!(
            "captureAmount must be in the currency of the payment intent, {}, and it is in {}",
            record.currency(),
            requested.currency
        ));
    }
    let amount = decimal(&requested.value)?;
    if !is_more_than_zero(&amount) {
        return Some(format!(
            "captureAmount must be more than zero, and it is {}",
            requested.value
        ));
    }
    let remaining = record.remaining_capturable()?;
    if amount > remaining {
        return Some(format!(
            "captureAmount of {} must not exceed the {remaining} still uncaptured on the \
             payment intent",
            requested.value
        ));
    }
    None
}

/// Mint a `paymentIntentId` for an intent created at `created_at`.
/// `PaymentIntentId` is `^payment-intent-[0-9a-zA-Z-]{15}$` with length exactly 30, so the id
/// is the prefix the shape fixes followed by fifteen characters: the creation instant in epoch
/// milliseconds (its low 32 bits, eight lowercase hex digits) and the engine-wide sequence
/// (its low 28 bits, seven more), which keeps two intents created inside the same millisecond
/// apart.
pub fn mint_payment_intent_id(created_at: SystemTime, seq: u64) -> String {
    format!(
        "{PAYMENT_INTENT_ID_PREFIX}{}",
        instant_suffix(created_at, seq)
    )
}

/// Mint a `captureId` for a capture created at `created_at`.
///
/// `CaptureId` is `^capture-[0-9a-zA-Z-]{15}$` with length exactly 23, so the id is built the
/// same way as a `paymentIntentId` behind its own prefix.
pub fn mint_capture_id(created_at: SystemTime, seq: u64) -> String {
    format!("{CAPTURE_ID_PREFIX}{}", instant_suffix(created_at, seq))
}

/// Mint one of the partner-side references this plane hands back.
///
/// No external payment provider runs here: the connector a payment manager names is served by
/// this emulator itself, so the references it reports (`partnerIntentReference`,
/// `partnerAuthorizationReference`, `partnerCaptureReference`) are minted from the instant and
/// the sequence the call that produced them ran at, under a prefix that says which of the
/// three it is. `PartnerIntentReference` and its siblings are free-form strings of 1..512
/// characters, so the form is this emulator's own.
pub fn mint_partner_reference(kind: &str, at: SystemTime, seq: u64) -> String {
    format!("agentcore-{kind}-{}", instant_suffix(at, seq))
}

/// The fifteen characters every id of this family carries behind its prefix.
fn instant_suffix(at: SystemTime, seq: u64) -> String {
    let millis = at
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |since_epoch| since_epoch.as_millis());
    format!("{:08x}{:07x}", millis & 0xffff_ffff, seq & 0xfff_ffff)
}

impl ComAmazonawsBedrockagentcoreAmazonbedrockagentcoreState {
    /// Materialise every change the clock has already made due to this plane's intents, which
    /// today is each intent's owed buyer approval and hosted save
    /// ([`PaymentIntentRecord::settle_as_of`]).
    ///
    /// Run by EVERY call of the family before it reads or writes an intent, so what a report
    /// shows and what a write is admitted against are the same state.
    pub fn materialize_payment_intents(&mut self, now: SystemTime) {
        for intent in self.payment_intents.values_mut() {
            intent.settle_as_of(now);
        }
    }

    /// The payment intent this `CreatePaymentIntent` `clientToken` already opened under
    /// `payment_manager_arn`, or `None` when it has opened none this store still holds.
    ///
    /// A token is answered only for the manager it was used under: the same token replayed
    /// against another manager opens that manager's own intent.
    pub fn payment_intent_for_token(
        &self,
        payment_manager_arn: &str,
        client_token: &str,
    ) -> Option<&PaymentIntentRecord> {
        self.payment_intent_idempotency
            .get(&(
                payment_manager_arn.to_string(),
                client_token.to_string(),
            ))
            .and_then(|intent_id| self.payment_intents.get(intent_id))
            .filter(|held| held.owned_by(payment_manager_arn))
    }

    /// Store a created payment intent, recording `client_token` as the token that created it,
    /// and hold every bound this plane declares.
    pub fn insert_payment_intent(
        &mut self,
        record: PaymentIntentRecord,
        client_token: Option<String>,
    ) {
        if let Some(token) = client_token {
            self.payment_intent_idempotency.insert(
                (record.payment_manager_arn.clone(), token),
                record.payment_intent_id.clone(),
            );
        }
        self.payment_intents
            .insert(record.payment_intent_id.clone(), record);

        while self.payment_intents.len() > MAX_PAYMENT_INTENTS {
            // The least recently created intent gives way first; the intents a live
            // workflow just opened are the ones that stay readable.
            let Some(oldest) = self
                .payment_intents
                .values()
                .min_by_key(|held| held.seq)
                .map(|held| held.payment_intent_id.clone())
            else {
                break;
            };
            self.payment_intents.remove(&oldest);
            // The tokens that pointed at it go with it: a token whose intent is gone would
            // otherwise let a replayed create mint a SECOND intent instead of answering with
            // the one it already created.
            self.payment_intent_idempotency
                .retain(|_, held| held != &oldest);
        }
        while self.payment_intent_idempotency.len() > MAX_PAYMENT_INTENT_IDEMPOTENCY_RECORDS {
            // A token whose intent is already gone is of no use to a replay, so it gives way
            // before one that can still be answered.
            let Some(oldest) = self
                .payment_intent_idempotency
                .iter()
                .min_by_key(|(key, intent_id)| {
                    (
                        self.payment_intents
                            .get(*intent_id)
                            .map_or(0, |held| held.seq),
                        (*key).clone(),
                    )
                })
                .map(|(key, _)| key.clone())
            else {
                break;
            };
            self.payment_intent_idempotency.remove(&oldest);
        }
    }

    /// The payment intent a call addressed, or the sentence naming it as the missing resource
    /// ([`payment_intent_not_found_message`]).
    ///
    /// An intent is addressed WITHIN the manager that owns it, so an id another manager's
    /// intent carries is not found here for the same reason one that was never created is.
    pub fn resolve_payment_intent(
        &self,
        payment_manager_arn: &str,
        payment_intent_id: &str,
    ) -> Result<&PaymentIntentRecord, String> {
        self.payment_intents
            .get(payment_intent_id)
            .filter(|held| held.owned_by(payment_manager_arn))
            .ok_or_else(|| payment_intent_not_found_message(payment_intent_id))
    }

    /// [`Self::resolve_payment_intent`] for a call that goes on to CHANGE the intent.
    pub fn resolve_payment_intent_mut(
        &mut self,
        payment_manager_arn: &str,
        payment_intent_id: &str,
    ) -> Result<&mut PaymentIntentRecord, String> {
        self.payment_intents
            .get_mut(payment_intent_id)
            .filter(|held| held.owned_by(payment_manager_arn))
            .ok_or_else(|| payment_intent_not_found_message(payment_intent_id))
    }
}
