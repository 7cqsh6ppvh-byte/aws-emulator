// SPDX-License-Identifier: CC0-1.0

//! What a portfolio is SHARED WITH, and what its recipient has ACCEPTED.
//!
//! A portfolio share is one offer of one portfolio to one recipient: `CreatePortfolioShare`
//! makes the offer, the recipient takes it up with `AcceptPortfolioShare`, and
//! `ListAcceptedPortfolioShares` reports "all imported portfolios for which
//! account-to-account shares were accepted by this account". An offer that nobody accepted
//! is therefore stored but reported by neither of the two reads of accepted shares: the
//! acceptance is what makes the portfolio an IMPORTED one.
//!
//! An offer is addressed to an ACCOUNT, which is what keys a portfolio's shares here: an
//! offer to a recipient the portfolio is already shared with "will have no effect", so one
//! portfolio holds at most one share per account, and the acceptance belongs to the offer
//! rather than to the portfolio — a portfolio shared with two accounts is accepted by each
//! of them on its own.

use super::Portfolio;

/// The `PortfolioShareType` an account-to-account share reads as from the RECIPIENT's
/// side, and the value every operation that takes the member applies when a request names
/// none: "IMPORTED - List imported portfolios that have been accepted and shared through
/// account-to-account sharing" and "The default is to list imported portfolios"
/// (`smithy_query query="doc" shape="ListAcceptedPortfolioSharesInput"
/// member="PortfolioShareType"`).
pub const PORTFOLIO_SHARE_TYPE_IMPORTED: &str = "IMPORTED";

/// The `PortfolioShareType` of a share made through ORGANIZATIONAL sharing:
/// "AWS_ORGANIZATIONS - List portfolios accepted and shared via organizational sharing by
/// the management account or delegated administrator of your organization".
pub const PORTFOLIO_SHARE_TYPE_AWS_ORGANIZATIONS: &str = "AWS_ORGANIZATIONS";

/// The DEPRECATED `PortfolioShareType`: "AWS_SERVICECATALOG - Deprecated type" for the
/// list of accepted shares, and "AWS_SERVICECATALOG - Not supported. (Throws
/// ResourceNotFoundException.)" for the accept, so no stored share ever carries it.
pub const PORTFOLIO_SHARE_TYPE_AWS_SERVICECATALOG: &str = "AWS_SERVICECATALOG";

/// What a share to an ORGANIZATION NODE requires, in the words `CreatePortfolioShare`
/// documents it with: "AWSOrganizationsAccess must be enabled in order to create a
/// portfolio share to an organization node."
pub const ORGANIZATION_SHARE_REQUIRES_ORGANIZATIONS_ACCESS: &str =
    "AWSOrganizationsAccess must be enabled in order to create a portfolio share to an \
     organization node.";

/// The most accounts one portfolio can be shared with, which bounds every portfolio
/// record.
///
/// `CreatePortfolioShare` models `LimitExceededException` ("The current limits of the
/// service would have been exceeded by this operation") for a share past the quota. As
/// with the other `MAX_*` constants of this service this is the EMULATOR's bound, not a
/// quoted AWS figure — set at the scale of the one quota this service's state does cite
/// (100 portfolios per account) — and it is what keeps one portfolio's record from growing
/// without bound as fresh recipients are shared with.
pub const MAX_PORTFOLIO_SHARES_PER_PORTFOLIO: usize = 100;

/// One offer of one portfolio to one recipient — the record every portfolio-share
/// operation reads and writes.
#[derive(Debug, Clone)]
pub struct PortfolioShare {
    /// The `PortfolioShareType` the RECIPIENT reads this share under, which is decided by
    /// the sharing that made it: an account-to-account share is an
    /// [`PORTFOLIO_SHARE_TYPE_IMPORTED`] one, and a share made through an organization
    /// node an [`PORTFOLIO_SHARE_TYPE_AWS_ORGANIZATIONS`] one. Stored on the share, so a
    /// read that narrows by type answers from what the share IS rather than from which
    /// operation is asking.
    pub share_type: String,
    /// `ShareTagOptions`, as the request that made the offer declared it: whether the
    /// share carries the portfolio's TagOptions.
    pub share_tag_options: bool,
    /// `SharePrincipals`, as the request that made the offer declared it: whether the
    /// share carries the portfolio's principal-name associations.
    pub share_principals: bool,
    /// Whether the recipient has ACCEPTED the offer, which only `AcceptPortfolioShare`
    /// sets: an outstanding offer is not an imported portfolio, so it is reported by no
    /// read of accepted shares.
    pub accepted: bool,
}

impl Portfolio {
    /// The share of this portfolio addressed to `account_id`, accepted or still
    /// outstanding, or `None` for an account this portfolio was never shared with.
    pub fn share_with(&self, account_id: &str) -> Option<&PortfolioShare> {
        self.shares.get(account_id)
    }

    /// Whether `account_id` has ACCEPTED a share of this portfolio that reads under
    /// `share_type` — the question a list of accepted shares asks of every stored
    /// portfolio.
    pub fn is_accepted_share(&self, account_id: &str, share_type: &str) -> bool {
        self.share_with(account_id)
            .is_some_and(|share| share.accepted && share.share_type == share_type)
    }
}

/// The `PortfolioShareType` a request names, or the one that applies when it names none:
/// "The default is to list imported portfolios" (`ListAcceptedPortfolioShares`) and "The
/// default is to accept imported portfolios" (`AcceptPortfolioShare`) are the same
/// default, so both reach it through this one function.
pub fn requested_share_type(requested: Option<&str>) -> &str {
    requested
        .filter(|value| !value.is_empty())
        .unwrap_or(PORTFOLIO_SHARE_TYPE_IMPORTED)
}
