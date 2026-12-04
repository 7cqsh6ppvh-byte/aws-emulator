// SPDX-License-Identifier: CC0-1.0

//! Splitting a credit into new credits of the same account: what the split
//! changes in this store, the lineage that counts a credit and every credit
//! split from it toward one limit, and the record of a completed split a
//! replayed request is answered from.
//!
//! `SplitCredit` "splits the available balance of a credit into 2 to 99 new
//! credits in the same account, and cancels the original credit. The new
//! credits keep the original credit's end date and applicable products." So
//! [`ComAmazonawsBillingAwsbillingState::split_credit`] is ONE change to this
//! ledger: it mints a credit per portion, each owned by the account that owns
//! the credit being split, and leaves the original cancelled — recording
//! [`super::CREDIT_STATUS_DISABLED`], the status of a credit that participates
//! in no billing run, so the credit-application pass applies it to no further
//! charge. What it reserved for a bill that isn't finalized "still applies to
//! that bill", so that one application is still finalized by the pass when the
//! bill is (see the `credit_application` module).
//!
//! The balance follows the same sentences. "The available balance is the
//! remaining balance minus any amount reserved for a bill that isn't
//! finalized", the portions "must add up to exactly the available balance",
//! and "a reserved amount stays on the original credit and still applies to
//! that bill" — so the original keeps exactly the reserved amount as its
//! unused balance and has no available balance left, which is also what makes
//! "after a split, you can't split or transfer the original credit" true of
//! every later reader of it.
//!
//! "A credit and every credit split from it count toward a limit of 100
//! credits", so the credits of one split family have to be countable: each
//! credit a split mints records the family it belongs to in
//! [`ComAmazonawsBillingAwsbillingState::credit_split_lineage`], under the
//! same root as the credit it was split from, and so does the credit that was
//! split — which is additionally marked as split, the record that refuses a
//! second split of it. An entry is written only beside a credit this ledger
//! holds, so the map stays no larger than the ledger [`MAX_CREDITS`] bounds.
//!
//! A split is also idempotent in the `clientToken` the request carries: "if
//! you retry a successful request with the same client token and parameters,
//! the retry completes without performing any further actions". A completed
//! split is therefore remembered under its token as a [`CreditSplit`] — the
//! parameters it was performed with and the credits it reported — so the retry
//! answers with it rather than splitting a credit again, and a token reused
//! for a DIFFERENT credit or different portions is recognised as the reuse the
//! same doc refuses.

use std::time::SystemTime;

use super::{
    amount, amount_minor, canonical_credit_id, ComAmazonawsBillingAwsbillingState, Credit,
    CreditAmount, CREDIT_STATUS_DISABLED, MAX_CREDITS, MINOR_UNITS_PER_UNIT,
};

/// The fewest minor units one portion of a split may be: "each portion must be
/// at least 100.00 in the currency of the credit. For example, if the credit is
/// in USD, the amount must be at least USD $100.00" (the modeled
/// `SplitPortion$amount`).
pub const MIN_SPLIT_PORTION_MINOR: i64 = 100 * MINOR_UNITS_PER_UNIT;

/// The most credits one split family may hold: "a credit and every credit split
/// from it count toward a limit of 100 credits", which the modeled
/// `SplitPortions` restates — "the limit of 100 credits includes the credit
/// that you split, so a credit with no earlier splits can take at most 99
/// portions".
pub const MAX_CREDITS_PER_SPLIT_FAMILY: usize = 100;

/// The `quotaCode` the modeled `ServiceQuotaExceededException` reports for that
/// limit.
///
/// Synthesised in the same shape as [`super::BILLING_VIEWS_QUOTA_CODE`]: the
/// real service's quota code for this limit is not published or modelled, so a
/// later fix can replace the string without re-deriving anything else here.
pub const SPLIT_FAMILY_QUOTA_CODE: &str = "CreditsPerSplitFamily";

/// The most characters a description a split GENERATES may carry: "a generated
/// name is at most 93 characters. If it would be longer, the name keeps only
/// the beginning of the original description" (the modeled
/// `SplitPortion$description`).
pub const GENERATED_SPLIT_DESCRIPTION_MAX_CHARS: usize = 93;

/// How many completed splits this store remembers by `clientToken`.
///
/// A split is remembered so that a retry of it performs nothing, and the record
/// is per token, so the store needs a ceiling for the same reason
/// [`MAX_CREDITS`] gives the ledger one: nothing a caller sends may grow the
/// process without bound. One remembered split per credit the ledger can hold
/// is as many as the family's credits can have been split. This is an emulator
/// resource bound, not a published AWS quota.
pub const MAX_CREDIT_SPLITS: usize = MAX_CREDITS;

/// How many fraction digits a modeled `DecimalAmountString` carries: "the
/// amount, as a decimal string with at most six decimal places".
const MICRO_FRACTION_DIGITS: usize = 6;

/// One whole unit of a currency on that scale.
const MICRO_UNITS_PER_UNIT: i128 = 1_000_000;

/// How many of those finest units make up one minor unit of the currency
/// ([`MINOR_UNITS_PER_UNIT`]), the scale a stored `Amount$currencyAmount` is
/// held on.
const MICRO_UNITS_PER_MINOR_UNIT: i128 = MICRO_UNITS_PER_UNIT / MINOR_UNITS_PER_UNIT as i128;

/// The amount a modeled `DecimalAmountString` states, on the finest scale that
/// shape can carry ([`MICRO_FRACTION_DIGITS`] fraction digits); `None` for a
/// value that states no such amount.
///
/// A `DecimalAmountString` admits a finer fraction than the minor unit a credit's
/// balance is held in, and up to 25 whole digits, so a portion is read HERE
/// rather than by [`amount_minor`]: the sum of the portions is then compared
/// with the available balance exactly, whatever precision the request wrote the
/// portions with, and no value is rounded on the way in.
pub fn decimal_amount_micros(text: &str) -> Option<i128> {
    let (whole, fraction) = match text.split_once('.') {
        Some((whole, fraction)) => (whole, fraction),
        None => (text, ""),
    };
    if whole.is_empty()
        || fraction.len() > MICRO_FRACTION_DIGITS
        || !whole
            .bytes()
            .chain(fraction.bytes())
            .all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    // A shorter fraction states the coarser part of the unit ("1.5" is half of
    // one), so it is scaled up rather than read as written.
    let scale =
        10_i128.checked_pow(u32::try_from(MICRO_FRACTION_DIGITS - fraction.len()).ok()?)?;
    whole
        .parse::<i128>()
        .ok()?
        .checked_mul(MICRO_UNITS_PER_UNIT)?
        .checked_add(fraction.parse::<i128>().unwrap_or_default().checked_mul(scale)?)
}

/// An amount of minor units on that same finest scale — the inverse of
/// [`minor_units_of_micros`], so an available balance and a requested portion
/// compare on one scale.
pub fn micros_of_minor_units(minor: i64) -> i128 {
    i128::from(minor) * MICRO_UNITS_PER_MINOR_UNIT
}

/// `micros` as the minor units a credit's balance is held in; `None` for an
/// amount finer than one minor unit of the currency, or outside the range that
/// scale holds.
///
/// A credit's balance is an `Amount$currencyAmount` — "the amount as a decimal
/// string (for example, `"743.21"`)" — so a credit of a FINER amount than the
/// currency's minor unit is not a credit this ledger (or a bill computed from
/// it) can carry, and a caller is refused rather than having its amount rounded
/// into one.
pub fn minor_units_of_micros(micros: i128) -> Option<i64> {
    if micros % MICRO_UNITS_PER_MINOR_UNIT != 0 {
        return None;
    }
    i64::try_from(micros / MICRO_UNITS_PER_MINOR_UNIT).ok()
}

/// The description a split gives a portion that carries none: "the new credit
/// gets the original credit's description followed by its position in the
/// request, for example `MAP credit - 1/3`", and "a generated name is at most 93
/// characters. If it would be longer, the name keeps only the beginning of the
/// original description".
///
/// `position` is 1-based, as the example's `1/3` is. The original description is
/// shortened by characters rather than bytes, the unit the sentence counts in,
/// and the position is never dropped — it is what tells one new credit from
/// another. A credit split again extends the name by itself: the name generated
/// here is the description of the credit the next split reads.
pub fn split_child_description(
    parent_description: &str,
    position: usize,
    count: usize,
) -> String {
    let suffix = format!(" - {position}/{count}");
    let room = GENERATED_SPLIT_DESCRIPTION_MAX_CHARS.saturating_sub(suffix.chars().count());
    let kept: String = parent_description.chars().take(room).collect();
    format!("{kept}{suffix}")
}

/// Which split family a credit belongs to, and whether it has itself been
/// split.
#[derive(Debug, Clone)]
pub struct CreditSplitLineage {
    /// The credit at the top of this credit's split family: the one credit of
    /// the family that was split from nothing. "A credit and every credit split
    /// from it count toward a limit of 100 credits", so this is what makes that
    /// family countable.
    pub family_root_credit_id: String,
    /// Whether this credit has been split, and so was cancelled by that split:
    /// "after a split, you can't split or transfer the original credit".
    pub split: bool,
}

/// One portion of a split as the request stated it — what the `clientToken`
/// record compares a retry's parameters against.
#[derive(Debug, Clone)]
pub struct CreditSplitPortion {
    /// The modeled `SplitPortion$amount`, in the spelling the request used.
    pub amount: String,
    /// The modeled `SplitPortion$description`, or `None` where the request
    /// omitted it and the split generated one.
    pub description: Option<String>,
}

impl CreditSplitPortion {
    /// Whether `other` states the same portion as this one.
    ///
    /// The amount is compared as the AMOUNT it states rather than as text, so a
    /// retry writing the same amount with a different number of decimal places
    /// ("100" and "100.00") is the same request — the reading
    /// [`decimal_amount_micros`] gives every portion of a split.
    pub fn states_the_same_as(&self, other: &Self) -> bool {
        let same_amount = match (
            decimal_amount_micros(&self.amount),
            decimal_amount_micros(&other.amount),
        ) {
            (Some(mine), Some(theirs)) => mine == theirs,
            // Neither states an amount this service can read, so the only
            // reading left is the text itself.
            _ => self.amount == other.amount,
        };
        same_amount && self.description == other.description
    }
}

/// One credit a split created, as the answer reports it: the modeled
/// `ChildCredit`.
#[derive(Debug, Clone)]
pub struct CreditSplitChild {
    /// The `creditId` the new credit is stored under.
    pub credit_id: String,
    /// Its amount, as the modeled `DecimalAmountString` states it.
    pub amount: String,
}

/// What one completed split did, remembered under the `clientToken` that
/// performed it: the credit that was split, the portions it was asked for, and
/// the credits it reported.
///
/// This is the answer a retry carrying the same token and parameters is given,
/// so it holds the whole of that split's outcome: the retry "completes without
/// performing any further actions", which includes minting no further credit.
#[derive(Debug, Clone)]
pub struct CreditSplit {
    /// The credit that was split, in the spelling the ledger holds it under.
    pub parent_credit_id: String,
    /// The portions that split was performed with — the parameters a retry must
    /// carry to be a retry of it.
    pub portions: Vec<CreditSplitPortion>,
    /// The credits it created, in the order of those portions.
    pub children: Vec<CreditSplitChild>,
}

impl CreditSplit {
    /// Whether a request naming `credit_id` and `portions` is a retry of the
    /// split this record was made by, i.e. carries the same parameters.
    ///
    /// A `creditId` is the number its digits denote (see
    /// [`canonical_credit_id`]), so a retry that spells the same credit with
    /// leading zeros names the same credit; the portions are an ORDERED list —
    /// "the new credits follow the order of this list" — so the same amounts in
    /// another order are another request.
    pub fn was_made_by(&self, credit_id: &str, portions: &[CreditSplitPortion]) -> bool {
        canonical_credit_id(credit_id) == canonical_credit_id(&self.parent_credit_id)
            && self.portions.len() == portions.len()
            && self
                .portions
                .iter()
                .zip(portions)
                .all(|(mine, theirs)| mine.states_the_same_as(theirs))
    }
}

/// One new credit a split is to mint, as the handler decided it: the amount in
/// the minor units this service's money arithmetic works on, and the
/// description the new credit carries (the request's own, or the one
/// [`split_child_description`] generated).
#[derive(Debug, Clone)]
pub struct SplitPortionPlan {
    pub amount_minor: i64,
    pub description: String,
}

impl ComAmazonawsBillingAwsbillingState {
    /// The split `client_token` has already completed, or `None` when this
    /// store remembers none under that token.
    pub fn credit_split_of_token(&self, client_token: &str) -> Option<&CreditSplit> {
        self.credit_splits.get(client_token)
    }

    /// Whether this store has room to remember a split under `client_token`,
    /// i.e. whether [`Self::record_credit_split`] would keep one rather than
    /// refuse it. Read-only, so a handler can refuse BEFORE it splits a credit
    /// it could not then answer a retry for.
    ///
    /// A token this store already remembers takes the slot it is already using,
    /// and a request carrying no token is remembered under none, so neither
    /// needs room.
    pub fn has_room_for_a_credit_split(&self, client_token: Option<&str>) -> bool {
        match client_token {
            Some(token) => {
                self.credit_splits.contains_key(token)
                    || self.credit_splits.len() < MAX_CREDIT_SPLITS
            }
            None => true,
        }
    }

    /// Remember `split` as what the request carrying `client_token` performed,
    /// replacing a record already held under that token.
    ///
    /// Answers `false` without keeping anything when the store is already at
    /// [`MAX_CREDIT_SPLITS`] — the predicate
    /// [`Self::has_room_for_a_credit_split`] decides, so a caller that asked it
    /// first is never refused here.
    pub fn record_credit_split(&mut self, client_token: String, split: CreditSplit) -> bool {
        if !self.credit_splits.contains_key(&client_token)
            && self.credit_splits.len() >= MAX_CREDIT_SPLITS
        {
            return false;
        }
        self.credit_splits.insert(client_token, split);
        true
    }

    /// The credit at the top of the split family the credit `credit_id` names
    /// belongs to; `None` when this store holds no credit under that id.
    ///
    /// A credit no split created is the root of its own family, which is what
    /// makes the family of a credit with no recorded lineage just itself.
    pub fn split_family_root_credit_id(&self, credit_id: &str) -> Option<String> {
        let key = self.credit_of_id(credit_id)?.credit_id.clone();
        Some(
            self.credit_split_lineage
                .get(&key)
                .map(|lineage| lineage.family_root_credit_id.clone())
                .unwrap_or(key),
        )
    }

    /// How many credits the split family of `credit_id` holds — "a credit and
    /// every credit split from it", the credit that was split included — and
    /// `0` when this store holds no credit under that id.
    ///
    /// Every credit of the family but its root records the root
    /// ([`CreditSplitLineage::family_root_credit_id`]), so the count is that
    /// many plus the root itself. A credit a split CANCELLED is still a credit
    /// of the family: the limit counts the credits a split family has produced,
    /// not the ones still worth something.
    pub fn split_family_credit_count(&self, credit_id: &str) -> usize {
        let Some(root) = self.split_family_root_credit_id(credit_id) else {
            return 0;
        };
        1 + self
            .credit_split_lineage
            .iter()
            .filter(|(id, lineage)| {
                lineage.family_root_credit_id == root && id.as_str() != root.as_str()
            })
            .count()
    }

    /// Whether the credit `credit_id` names has itself been split — the credit
    /// a split cancelled, which "you can't split or transfer" afterwards.
    pub fn is_split_credit(&self, credit_id: &str) -> bool {
        let Some(credit) = self.credit_of_id(credit_id) else {
            return false;
        };
        self.credit_split_lineage
            .get(&credit.credit_id)
            .is_some_and(|lineage| lineage.split)
    }

    /// Split the credit `credit_id` names into one new credit per entry of
    /// `portions`, and hand back the credits that were created, in that order.
    ///
    /// `at` is the instant the split happens: the new credits become applicable
    /// then, and it is the instant the original credit's balance "reached zero"
    /// where the split leaves nothing reserved on it
    /// (`CreditData$exhaustDate`).
    ///
    /// Each new credit is owned by the account that owns the credit being split
    /// — "2 to 99 new credits in the same account" — and "the new credits keep
    /// the original credit's end date and applicable products". It keeps the
    /// original's credit type, its place in bill computation and its purchase
    /// type restrictions as well: the new credits are the same money under the
    /// same terms. They record no sharing configuration of their own, which is
    /// the owner's or the payer's to set per credit, and no console
    /// configuration.
    ///
    /// The original credit is left cancelled: it records
    /// [`CREDIT_STATUS_DISABLED`], and its unused balance is exactly the amount
    /// that was reserved for a bill that isn't finalized, which "stays on the
    /// original credit and still applies to that bill". It therefore has no
    /// available balance left, so no later split or transfer of it is possible.
    ///
    /// `None` — changing nothing — when this store holds no credit under
    /// `credit_id`, when its balance is not an amount this service's money
    /// arithmetic can read, or when the ledger has no room for that many
    /// credits ([`Self::has_room_for_credits`], which a handler asks first so it
    /// can refuse with the modelled error).
    pub fn split_credit(
        &mut self,
        credit_id: &str,
        portions: &[SplitPortionPlan],
        at: SystemTime,
    ) -> Option<Vec<CreditSplitChild>> {
        let parent = self.credit_of_id(credit_id)?.clone();
        let available_minor = parent.available_balance_minor()?;
        let remaining_minor = amount_minor(&parent.remaining_amount.currency_amount)?;
        let root = self.split_family_root_credit_id(&parent.credit_id)?;
        if !self.has_room_for_credits(portions.len()) {
            return None;
        }
        let currency_code = parent.remaining_amount.currency_code.clone();

        let mut children = Vec::with_capacity(portions.len());
        for portion in portions {
            let amount_text = amount(portion.amount_minor);
            let money = CreditAmount {
                currency_code: currency_code.clone(),
                currency_amount: amount_text.clone(),
            };
            let child_id = self.mint_credit_id();
            let stored = self.insert_credit(Credit {
                credit_id: child_id.clone(),
                // "2 to 99 new credits in the same account."
                account_id: parent.account_id.clone(),
                credit_type: parent.credit_type.clone(),
                // The new credit's whole amount is its portion, and nothing has
                // been applied to a bill out of it yet; `estimatedAmount`
                // counts in-flight bills and `exhaustDate` is the date the
                // balance reached zero, neither of which has happened to a
                // credit just created.
                initial_amount: money.clone(),
                remaining_amount: money,
                estimated_amount: None,
                // "The new credits keep the original credit's end date and
                // applicable products."
                applicable_product_names: parent.applicable_product_names.clone(),
                description: portion.description.clone(),
                start_date: at,
                end_date: parent.end_date,
                exhaust_date: None,
                application_type: parent.application_type.clone(),
                shareable_accounts: Vec::new(),
                account_has_credit_sharing_enabled: None,
                credit_console_visibility: None,
                credit_sharing_type: None,
                cost_category_arn: None,
                rule_name: None,
                credit_status: parent.credit_status.clone(),
                purchase_type_applications: parent.purchase_type_applications.clone(),
            });
            // The insert cannot report `false` here: the capacity guard above
            // decided the same predicate under the same borrow, so nothing can
            // have filled the ledger in between.
            debug_assert!(
                stored,
                "a ledger with room for a split's credits must store the one it minted"
            );
            self.credit_split_lineage.insert(
                child_id.clone(),
                CreditSplitLineage {
                    family_root_credit_id: root.clone(),
                    split: false,
                },
            );
            children.push(CreditSplitChild {
                credit_id: child_id,
                amount: amount_text,
            });
        }

        // "A reserved amount stays on the original credit and still applies to
        // that bill": the available balance went to the new credits, so what is
        // left of the original's unused balance is exactly what was reserved,
        // and it has no available balance of its own any more.
        let reserved_minor = remaining_minor.saturating_sub(available_minor).max(0);
        let parent_key = parent.credit_id.clone();
        if let Some(stored) = self.credits.get_mut(&parent_key) {
            stored.remaining_amount.currency_amount = amount(reserved_minor);
            stored.estimated_amount = (reserved_minor > 0).then(|| CreditAmount {
                currency_code: currency_code.clone(),
                currency_amount: amount(0),
            });
            if reserved_minor == 0 && stored.exhaust_date.is_none() {
                stored.exhaust_date = Some(at);
            }
            // "Cancels the original credit": a cancelled credit participates in
            // no billing run, so the credit-application pass applies it to no
            // further charge — and still finalizes the application of the
            // reserved amount that "still applies to that bill" once the bill
            // is finalized.
            stored.credit_status = Some(CREDIT_STATUS_DISABLED.to_string());
        }
        self.credit_split_lineage.insert(
            parent_key,
            CreditSplitLineage {
                family_root_credit_id: root,
                split: true,
            },
        );
        Some(children)
    }
}
