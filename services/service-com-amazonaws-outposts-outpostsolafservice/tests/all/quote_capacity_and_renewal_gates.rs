// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for three PRECONDITIONS this API states as sentences of its own,
//! and for what a renewal-pricing read reports, driven over the wire through the same
//! front door as [`crate::site_and_outpost_lifecycle`] (whose harness this suite
//! reuses).
//!
//! The rules under test, each stated once and then exercised over a SET of inputs:
//!
//! 1. A quote is for an Outposts CONFIGURATION, and such a configuration is the EC2
//!    compute hardware it carries — the modelled `QuoteCapacityType`'s storage values
//!    are capacity provisioned on that hardware — so requested capacity naming no EC2
//!    instance capacity type describes nothing that could be configured or ordered: the
//!    request is refused 400 `ValidationException` with AWS's sentence, and nothing is
//!    minted or written. It holds wherever this API takes a quote's requested
//!    capacities: `CreateQuote` and `UpdateQuote`.
//! 2. Private connectivity "establishes a service link VPN connection between the
//!    Outpost and its home Amazon Web Services Region using a VPC and subnet that you
//!    specify", so the `VpcId` the request names has to be a VPC the ACCOUNT holds —
//!    which is a fact of the service that owns a VPC, not of AWS Outposts. One that
//!    names none is 404 `NotFoundException` naming the id as supplied, with nothing
//!    configured; one the account holds is served and reads back.
//! 3. A renewal CONTRACT extends the subscription on hardware that was delivered, and
//!    the one thing that delivers hardware is an order of it being completed, so an
//!    Outpost with no completed order is refused 400 `ValidationException` with AWS's
//!    sentence and nothing is recorded.
//! 4. `GetRenewalPricing`'s `PricingResult` is the outcome of the pricing request: it
//!    is `PRICED` unless the Outpost holds hardware under subscription this service
//!    publishes no price for — the one request it could not price — and the options
//!    beside it are the figures it could state, which the modelled `PricingOptionList`
//!    (`length(min: 0)`) allows to be none for an Outpost with no renewal to price.
//!
//! The rows differ along what each rule generalises over: which modelled capacity types
//! the requested capacity names and in which order, whether the EC2 entry asks for
//! instances the catalog publishes a figure for, whether the quote is created or
//! updated with them, the form and length of the `VpcId` and whether the account holds
//! it, which identifier form names the Outpost, and how many orders an Outpost holds —
//! none, one delivered, one cancelled, one of hardware the catalog publishes nothing
//! for, and a cancelled one beside a delivered one.

use serde_json::{json, Value};

use service_com_amazonaws_outposts_outpostsolafservice::state::{
    PRICING_RESULT_PRICED, PRICING_RESULT_UNABLE_TO_PRICE,
};

use crate::private_connectivity::{
    config_of, request as pc_request, route as pc_route, vpc_information,
};
use crate::quote_lifecycle::{get_quote, request as quote_request};
use crate::renewal_pricing::{
    cancelled, order, place_orders, published_catalog, route as pricing_route, OrderSpec,
    UNPUBLISHED_SKU,
};
use crate::site_and_outpost_lifecycle::{
    deliver_orders, register_vpc, segment, text, Outposts, OUTPOST_ARN_PREFIX,
};

/// The sentence AWS refuses a quote that asks for no EC2 instance capacity with:
/// wholly fixed text, with no variable part.
const QUOTE_WITHOUT_EC2_CAPACITY: &str =
    "Your quote must contain at least one EC2 instance capacity type.";

/// The sentence AWS refuses a renewal of an Outpost no order has delivered hardware to
/// with: wholly fixed text, naming neither the Outpost nor the orders it does hold.
const RENEWAL_WITHOUT_COMPLETED_ORDER: &str = "This Outpost does not have any completed \
     orders. You cannot renew an Outpost without a completed order.";

/// The route `CreateQuote` binds (`POST /quotes`), and the list over the same resource.
const QUOTES: &str = "/quotes";

/// The route `CreateRenewal` binds (`POST /renewals`).
const RENEWALS: &str = "/renewals";

/// The modelled `VpcId` maximum length (`@length(min: 1, max: 25)`), from
/// `smithy_query(query="shape", shape="VpcInformation")`.
const MAX_VPC_ID_LENGTH: usize = 25;

/// Every value the modelled `QuoteCapacityType` enum declares that is NOT EC2 instance
/// capacity, with the unit it is measured in.
///
/// Source: `smithy_query(query="shape", shape="QuoteCapacity")` — "the type of capacity.
/// Valid values are `EC2`, `EBS`, and `S3`", whose unit is "the storage unit (for
/// example, `TiB` for tebibytes)" for the two storage types.
const STORAGE_TYPES: [&str; 2] = ["EBS", "S3"];

/// One capacity entry of `capacity_type`, measured in `unit`, asking for `quantity`.
fn capacity(capacity_type: &str, unit: &str, quantity: f64) -> Value {
    json!({ "QuoteCapacityType": capacity_type, "Unit": unit, "Quantity": quantity })
}

/// One storage capacity entry of the modelled type `capacity_type`.
fn storage(capacity_type: &str, quantity: f64) -> Value {
    capacity(capacity_type, "TiB", quantity)
}

/// One EC2 instance capacity entry for `instance_type`.
fn instances(instance_type: &str, quantity: f64) -> Value {
    capacity("EC2", instance_type, quantity)
}

/// How many quotes this endpoint holds, read over the wire: what a refused create must
/// leave unchanged.
async fn quotes_held(outposts: &Outposts) -> usize {
    outposts
        .ok("GET", &format!("{QUOTES}?MaxResults=1000"), None)
        .await["Quotes"]
        .as_array()
        .map(Vec::len)
        .unwrap_or_default()
}

/// Rule 1: the requested capacity of a quote has to name EC2 instance capacity, on the
/// create and on the update alike.
#[tokio::test]
async fn a_quote_must_ask_for_ec2_instance_capacity() {
    let outposts = Outposts::new();
    // An instance type the catalog publishes a vCPU figure for, so a row can ask for
    // capacity this service can price as well as capacity it cannot.
    let priceable = "c5.24xlarge";

    // (case, the RequestedCapacities the row sends, whether the request is served)
    let mut cases: Vec<(String, Value, bool)> = vec![
        (
            "no capacity at all, which the modelled length(min: 0) admits".to_string(),
            json!([]),
            false,
        ),
        (
            "both storage types and no instances".to_string(),
            json!([storage("EBS", 2.0), storage("S3", 48.0)]),
            false,
        ),
        (
            "one EC2 instance capacity alone".to_string(),
            json!([instances(priceable, 2.0)]),
            true,
        ),
        (
            "EC2 instances of a type the catalog publishes no figure for".to_string(),
            json!([instances("unpublished.type", 2.0)]),
            true,
        ),
        (
            "an EC2 entry asking for no instances at all".to_string(),
            json!([instances(priceable, 0.0)]),
            true,
        ),
        (
            "storage first and the EC2 entry last".to_string(),
            json!([
                storage("EBS", 1.0),
                storage("S3", 24.0),
                instances(priceable, 1.0),
            ]),
            true,
        ),
    ];
    // Each storage type on its own: neither is instance capacity, so neither carries a
    // quote by itself.
    for capacity_type in STORAGE_TYPES {
        cases.push((
            format!("{capacity_type} capacity alone"),
            json!([storage(capacity_type, 4.0)]),
            false,
        ));
    }

    // One quote every update row is applied to, created with the capacity a quote must
    // carry: an update that is refused must leave it exactly as it was.
    let base = outposts
        .ok(
            "POST",
            QUOTES,
            Some(&quote_request(
                "US",
                json!([instances(priceable, 1.0)]),
                json!({}),
            )),
        )
        .await["Quote"]
        .clone();
    let base_id = text(&base, "QuoteId");

    for (case, capacities, served) in &cases {
        let held = quotes_held(&outposts).await;
        let body = quote_request("US", capacities.clone(), json!({}));
        let reply = outposts.call("POST", QUOTES, Some(&body)).await;
        let before = get_quote(&outposts, &base_id).await;

        if *served {
            assert_eq!(
                reply.status, 200,
                "case {case:?}: the quote asks for EC2 instance capacity, so it is created, \
                 got {} {}",
                reply.status, reply.body
            );
            assert_eq!(
                reply.body["Quote"].get("RequestedCapacities"),
                Some(capacities),
                "case {case:?}: the quote reports the capacity it was asked for, got {}",
                reply.body
            );
            // The create is the only thing that minted a quote.
            assert_eq!(
                quotes_held(&outposts).await,
                held + 1,
                "case {case:?}: the served create persisted exactly one quote"
            );
        } else {
            assert_eq!(
                (reply.status, reply.error_code.as_str()),
                (400, "ValidationException"),
                "case {case:?}: a quote asking for no EC2 instance capacity is refused, \
                 got {} {} {}",
                reply.status,
                reply.error_code,
                reply.body
            );
            assert_eq!(
                reply.errortype_header, "ValidationException",
                "case {case:?}: the refusal names its error shape in the header, got {:?}",
                reply.errortype_header
            );
            assert_eq!(
                text(&reply.body, "Message"),
                QUOTE_WITHOUT_EC2_CAPACITY,
                "case {case:?}: the refusal states the precondition, got {}",
                reply.body
            );
            assert_eq!(
                quotes_held(&outposts).await,
                held,
                "case {case:?}: a refused create mints nothing"
            );
        }

        // The same rule on the update: the quote it would leave behind has to ask for
        // EC2 instance capacity too.
        let patch = json!({ "RequestedCapacities": capacities });
        let patched = outposts
            .call(
                "PATCH",
                &format!("{QUOTES}/{}", segment(&base_id)),
                Some(&patch),
            )
            .await;
        let after = get_quote(&outposts, &base_id).await;
        if *served {
            assert_eq!(
                patched.status, 200,
                "case {case:?}: the update asks for EC2 instance capacity, so it is applied, \
                 got {} {}",
                patched.status, patched.body
            );
            assert_eq!(
                after.get("RequestedCapacities"),
                Some(capacities),
                "case {case:?}: the updated quote reports the capacity it was given, got {after}"
            );
            // Put the quote back the way the next row expects it.
            outposts
                .ok(
                    "PATCH",
                    &format!("{QUOTES}/{}", segment(&base_id)),
                    Some(&json!({ "RequestedCapacities": [instances(priceable, 1.0)] })),
                )
                .await;
        } else {
            assert_eq!(
                (patched.status, patched.error_code.as_str()),
                (400, "ValidationException"),
                "case {case:?}: an update leaving the quote without EC2 instance capacity is \
                 refused, got {} {} {}",
                patched.status,
                patched.error_code,
                patched.body
            );
            assert_eq!(
                text(&patched.body, "Message"),
                QUOTE_WITHOUT_EC2_CAPACITY,
                "case {case:?}: the refused update states the precondition, got {}",
                patched.body
            );
            assert_eq!(
                after, before,
                "case {case:?}: a refused update writes nothing, got {after}"
            );
        }
    }
}

/// Rule 2: the VPC a private connectivity configuration is established over has to be
/// one the account holds.
#[tokio::test]
async fn private_connectivity_resolves_the_vpc_against_the_account() {
    let outposts = Outposts::new();

    // (case, the VpcId the entry names — absent for `None`, whether the account holds
    // it, whether the Outpost is named by its ARN)
    let cases: Vec<(String, Option<String>, bool, bool)> = vec![
        (
            "a VPC the account holds, by bare Outpost id".to_string(),
            Some("vpc-0a1b2c3d".to_string()),
            true,
            false,
        ),
        (
            "a VPC the account holds, by Outpost ARN".to_string(),
            Some("vpc-11112222".to_string()),
            true,
            true,
        ),
        (
            "a VPC id nothing in the account names".to_string(),
            Some("vpc-0123456789abcdef0".to_string()),
            false,
            false,
        ),
        (
            "another unheld VPC id, by Outpost ARN".to_string(),
            Some("vpc-deadbeef".to_string()),
            false,
            true,
        ),
        (
            "an id at the modelled length maximum the account holds".to_string(),
            Some("v".repeat(MAX_VPC_ID_LENGTH)),
            true,
            false,
        ),
        (
            "an id at the modelled length maximum the account does not hold".to_string(),
            Some("w".repeat(MAX_VPC_ID_LENGTH)),
            false,
            false,
        ),
        (
            "an id of the modelled minimum length the account holds".to_string(),
            Some("v".to_string()),
            true,
            false,
        ),
        (
            "an id of the modelled minimum length the account does not hold".to_string(),
            Some("w".to_string()),
            false,
            false,
        ),
        (
            "an entry naming no VPC at all, which the shape allows".to_string(),
            None,
            false,
            false,
        ),
    ];

    for (case, vpc_id, held, by_arn) in &cases {
        let (outpost_id, outpost_arn) = outposts.site_and_outpost("vpc-gate").await;
        let identifier = match by_arn {
            true => outpost_arn.clone(),
            false => outpost_id.clone(),
        };
        if *held {
            if let Some(vpc_id) = vpc_id {
                register_vpc(&outposts, vpc_id);
            }
        }
        let payload = pc_request(vpc_information(vpc_id.as_deref(), Some(1), None));
        let reply = outposts
            .call("POST", &pc_route(&identifier), Some(&payload))
            .await;

        // A request naming no VPC has nothing to resolve, so it is served exactly as one
        // naming a VPC the account holds.
        if *held || vpc_id.is_none() {
            assert_eq!(
                reply.status, 200,
                "case {case:?}: the VPC is the account's own, so the configuration is created, \
                 got {} {}",
                reply.status, reply.body
            );
            // Read back through the implemented reader: the configuration is what was
            // stored for this Outpost.
            let stored = config_of(&outposts.ok("GET", &pc_route(&outpost_id), None).await);
            assert_eq!(
                stored.get("VpcInformationList"),
                payload.get("VpcInformationList"),
                "case {case:?}: the stored configuration is the VPC information sent, got {stored}"
            );
            continue;
        }

        let unknown = vpc_id.clone().unwrap_or_default();
        assert_eq!(
            (reply.status, reply.error_code.as_str()),
            (404, "NotFoundException"),
            "case {case:?}: a VpcId naming no VPC of the account is not found, got {} {} {}",
            reply.status,
            reply.error_code,
            reply.body
        );
        assert_eq!(
            reply.errortype_header, "NotFoundException",
            "case {case:?}: the refusal names its error shape in the header, got {:?}",
            reply.errortype_header
        );
        assert_eq!(
            text(&reply.body, "Message"),
            format!("VPC {unknown} could not be found"),
            "case {case:?}: the refusal names the VPC id as supplied, got {}",
            reply.body
        );
        // Nothing was configured, and the identical request is served once the account
        // does hold that VPC — so what refused it was the VPC and nothing else.
        assert_eq!(
            config_of(&outposts.ok("GET", &pc_route(&outpost_id), None).await),
            json!({}),
            "case {case:?}: a refused create configures nothing, so the Outpost's \
             configuration is still unfilled"
        );
        register_vpc(&outposts, &unknown);
        let served = outposts
            .ok("POST", &pc_route(&identifier), Some(&payload))
            .await;
        assert_eq!(
            config_of(&served).get("VpcInformationList"),
            payload.get("VpcInformationList"),
            "case {case:?}: once the account holds the VPC the same request is served, got {served}"
        );
    }
}

/// What one row of the renewal table orders on its Outpost, and what the two renewal
/// routes must then answer.
struct RenewalCase {
    /// The case name every assertion of the row names.
    case: &'static str,
    /// The orders placed on the Outpost.
    specs: Vec<OrderSpec>,
    /// Whether an order of the Outpost is carried to its completed status, which is what
    /// delivers the hardware a contract renews.
    delivered: bool,
    /// The `PricingResult` the pricing read must answer for the Outpost.
    pricing_result: &'static str,
    /// Whether this service publishes a capacity figure for the hardware under
    /// subscription, which is what the pricing OPTIONS are — and what a bought contract
    /// states a price from.
    priceable: bool,
}

/// Rules 3 + 4: what an Outpost's own orders leave the two renewal routes answering.
#[tokio::test]
async fn a_renewal_needs_a_completed_order_and_pricing_reports_the_subscription() {
    let outposts = Outposts::new();
    let catalog = published_catalog(&outposts).await;
    let (sku, vcpus) = catalog.first().cloned().expect("the catalog is not empty");
    assert!(
        vcpus > 0,
        "the published configuration this suite orders carries capacity, got {vcpus}"
    );

    let cases = [
        RenewalCase {
            case: "no order at all",
            specs: Vec::new(),
            delivered: false,
            // Nothing is under subscription, so there is no renewal to fail to price.
            pricing_result: PRICING_RESULT_PRICED,
            priceable: false,
        },
        RenewalCase {
            case: "the only order was cancelled",
            specs: vec![cancelled(order("ALL_UPFRONT", &[(sku.clone(), 1)]))],
            delivered: false,
            pricing_result: PRICING_RESULT_PRICED,
            priceable: false,
        },
        RenewalCase {
            case: "one order of a published configuration, delivered",
            specs: vec![order("ALL_UPFRONT", &[(sku.clone(), 1)])],
            delivered: true,
            pricing_result: PRICING_RESULT_PRICED,
            priceable: true,
        },
        RenewalCase {
            case: "an order of a catalog item this service publishes nothing for, delivered",
            specs: vec![order("NO_UPFRONT", &[(UNPUBLISHED_SKU.to_string(), 2)])],
            delivered: true,
            // Hardware IS under subscription here, and this service publishes no price
            // for it: the one request it could not price.
            pricing_result: PRICING_RESULT_UNABLE_TO_PRICE,
            priceable: false,
        },
        RenewalCase {
            case: "a cancelled order beside a delivered one",
            specs: vec![
                cancelled(order("NO_UPFRONT", &[(sku.clone(), 3)])),
                order("PARTIAL_UPFRONT", &[(sku.clone(), 1)]),
            ],
            delivered: true,
            pricing_result: PRICING_RESULT_PRICED,
            priceable: true,
        },
    ];

    for (index, row) in cases.iter().enumerate() {
        let case = row.case;
        let (outpost_id, outpost_arn) = outposts
            .site_and_active_outpost(&format!("renewal-gate-{index}"), "US")
            .await;
        place_orders(&outposts, &outpost_id, &row.specs, case).await;
        if row.delivered {
            // The steps an order owes the clock fall due over spans far longer than a
            // case may wait for, so their instants are moved and the next call
            // materialises the completion.
            deliver_orders(&outposts);
        }

        // Rule 4: the pricing read, through both identifier forms — a report, so it
        // answers the same thing twice.
        for identifier in [outpost_id.clone(), format!("{OUTPOST_ARN_PREFIX}{outpost_id}")] {
            let priced = outposts.ok("GET", &pricing_route(&identifier), None).await;
            let expected = row.pricing_result;
            assert_eq!(
                text(&priced, "PricingResult"),
                expected,
                "case {case:?} read by {identifier}: expected PricingResult {expected:?}, \
                 got {priced}"
            );
            let options = priced["PricingOptions"]
                .as_array()
                .map(Vec::len)
                .unwrap_or_default();
            match row.priceable {
                true => assert!(
                    options > 0,
                    "case {case:?} read by {identifier}: this service publishes a figure for \
                     the hardware under subscription, so it reports an option, got {priced}"
                ),
                false => assert_eq!(
                    options, 0,
                    "case {case:?} read by {identifier}: there is no published figure for this \
                     Outpost's hardware, so no option is reported, got {priced}"
                ),
            }
        }

        // Rule 3: the contract, bought by the ARN form so the row covers both.
        let body = json!({
            "OutpostIdentifier": outpost_arn,
            "PaymentOption": "ALL_UPFRONT",
            "PaymentTerm": "ONE_YEAR",
        });
        let reply = outposts.call("POST", RENEWALS, Some(&body)).await;
        if row.delivered {
            assert_eq!(
                reply.status, 200,
                "case {case:?}: an order of this Outpost delivered hardware, so the renewal is \
                 bought, got {} {}",
                reply.status, reply.body
            );
            assert_eq!(
                text(&reply.body, "OutpostId"),
                outpost_id,
                "case {case:?}: the contract names the Outpost's own bare id, got {}",
                reply.body
            );
            // A contract is bought on terms, and the figures are reported only where
            // this service publishes one for the hardware under subscription.
            assert_eq!(
                reply.body.get("MonthlyRecurringPrice").is_some(),
                row.priceable,
                "case {case:?}: the contract states a price exactly where this service \
                 publishes a figure for the hardware, got {}",
                reply.body
            );
            continue;
        }
        assert_eq!(
            (reply.status, reply.error_code.as_str()),
            (400, "ValidationException"),
            "case {case:?}: no order of this Outpost delivered hardware, so a renewal cannot be \
             bought, got {} {} {}",
            reply.status,
            reply.error_code,
            reply.body
        );
        assert_eq!(
            reply.errortype_header, "ValidationException",
            "case {case:?}: the refusal names its error shape in the header, got {:?}",
            reply.errortype_header
        );
        assert_eq!(
            text(&reply.body, "Message"),
            RENEWAL_WITHOUT_COMPLETED_ORDER,
            "case {case:?}: the refusal states the precondition, got {}",
            reply.body
        );
        // The refusal recorded nothing: the Outpost's billing report holds no renewal
        // subscription for it.
        let billing = outposts
            .ok(
                "GET",
                &format!("/outpost/{}/billing-information", segment(&outpost_id)),
                None,
            )
            .await;
        let renewals = billing["Subscriptions"]
            .as_array()
            .map(|subscriptions| {
                subscriptions
                    .iter()
                    .filter(|subscription| {
                        subscription.get("SubscriptionType").and_then(Value::as_str)
                            == Some("RENEWAL")
                    })
                    .count()
            })
            .unwrap_or_default();
        assert_eq!(
            renewals, 0,
            "case {case:?}: a refused renewal records no contract, got {billing}"
        );
    }
}
