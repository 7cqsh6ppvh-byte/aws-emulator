// SPDX-License-Identifier: CC0-1.0

//! The billing periods an `UpdateCustomLineItem` may put an item into, end to end over
//! the wire: `CreateBillingGroup` -> `CreateCustomLineItem` -> `UpdateCustomLineItem` ->
//! `ListCustomLineItems` / `ListCustomLineItemVersions` / `GetBillingGroupCostReport`.
//!
//! RULE: a write that re-states a billing-period-scoped resource over a range takes
//! effect no earlier than the first billing period the resource already applies in,
//! because it existed in no period before that one and a closed bill never acquires a
//! resource that was not in it — so a range reaching further back is applied from that
//! first period on, and a range that ends at or before it names no period the write may
//! act in and is refused with the modelled 400 `ValidationException`, leaving the stored
//! resource exactly as it was. How far FORWARD the range reaches is the request's own to
//! choose, exactly as an absent end (the open future) is.
//!
//! `tests/all/custom_line_item_creation_billing_period.rs` asserts the same bound for the
//! CREATE, which states it through the same span helper; this suite asserts it for the
//! update, where the item is already stored and a read of an earlier period must keep
//! answering with nothing at all.
//!
//! The rows span what the rule generalises over rather than one recorded call: the
//! periods the item was created into (the current one, the current one alone, the previous
//! one), how far back the update's range reaches and how it is bounded (open ended,
//! bounded inside the item's life, bounded at the item's first period, bounded before it),
//! how the month is spelled (zero-padded / one-digit), the charge kind of the item (flat /
//! percentage) and which operation does the reading (the item listing, the version
//! history, the cost report).

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_billingconductor_awsbillingconductor::{
    ComAmazonawsBillingconductorAwsbillingconductorState as BillingConductorState, EmulatedService,
};
use smithy_server_runtime::MultiServiceRouter;
use std::sync::Arc;

/// An AWS-managed pricing plan every billing group here computes with: the
/// `PricingPlanFullArn` pattern enumerates it, so no plan has to be created first
/// (`smithy_query(query="shape",shape="PricingPlanFullArn")`).
const MANAGED_PRICING_PLAN: &str = "arn:aws:billingconductor::aws:pricingplan/BasicPricingPlan";

/// The `Name` every item here is created with — the value a refused update may not have
/// replaced, and the one a period before the update's reach must keep reporting.
const CREATED_NAME: &str = "as_created";

/// The `Name` an accepted update leaves.
const UPDATED_NAME: &str = "restated";

/// The flat charge value every flat item here carries, so a bill that prices the item is
/// recognisable from one that prices nothing.
const FLAT_CHARGE_VALUE: f64 = 10.0;

/// How far two reported amounts may differ and still be the same amount.
const TOLERANCE: f64 = 1e-6;

/// The `BillingPeriod` `months` after the CURRENT billing period (negative for earlier),
/// in the zero-padded spelling the modelled `BillingPeriod` pattern
/// `^\d{4}-(0?[1-9]|1[012])$` allows.
///
/// Which month is the current billing period the wall clock decides, so every period here
/// is named as an offset from it rather than as a fixed month.
fn period(months: i64) -> String {
    let current =
        service_com_amazonaws_billingconductor_awsbillingconductor::state::current_billing_period();
    let (year, month) = current
        .split_once('-')
        .expect("the current billing period is spelled YYYY-MM");
    let total = year.parse::<i64>().expect("a four-digit year") * 12
        + month.parse::<i64>().expect("a month")
        - 1
        + months;
    format!("{:04}-{:02}", total.div_euclid(12), total.rem_euclid(12) + 1)
}

/// The same billing period with its month spelled without a leading zero — the other
/// spelling the modelled `BillingPeriod` pattern allows. A month from October on has only
/// the one spelling, so for those this is the value it was given.
fn one_digit_month(billing_period: &str) -> String {
    let (year, month) = billing_period
        .split_once('-')
        .expect("a billing period is spelled YYYY-MM");
    format!("{year}-{}", month.trim_start_matches('0'))
}

/// The one canonical spelling of the month a billing period names, so two spellings of one
/// month compare equal and the periods of a month order by it.
fn canonical(billing_period: &str) -> String {
    service_com_amazonaws_billingconductor_awsbillingconductor::state::canonical_billing_period(
        billing_period,
    )
}

/// The billing period as a cost report NAMES it in a breakdown attribute: the month by
/// name and the four-digit year. `tests/all/billing_group_cost_report_period_attribute.rs`
/// owns that rule; here it is only how the row a bill is read off names its period.
fn period_as_reported(billing_period: &str) -> String {
    service_com_amazonaws_billingconductor_awsbillingconductor::state::reported_billing_period(
        billing_period,
    )
}

/// A `CustomLineItemBillingPeriodRange`, as the model shapes it
/// (`smithy_query(query="shape",shape="CustomLineItemBillingPeriodRange")`: `@required
/// InclusiveStartBillingPeriod`, optional `ExclusiveEndBillingPeriod`).
fn range(inclusive_start: &str, exclusive_end: Option<&str>) -> Value {
    let mut value = json!({ "InclusiveStartBillingPeriod": inclusive_start });
    if let Some(end) = exclusive_end {
        value["ExclusiveEndBillingPeriod"] = json!(end);
    }
    value
}

/// A FLAT charge of [`FLAT_CHARGE_VALUE`], the kind most rows use.
fn flat_charge() -> Value {
    json!({ "Type": "FEE", "Flat": { "ChargeValue": FLAT_CHARGE_VALUE } })
}

/// A PERCENTAGE charge, the other kind a custom line item can be.
fn percentage_charge() -> Value {
    json!({ "Type": "CREDIT", "Percentage": { "PercentageValue": 12.5 } })
}

/// A live emulator holding only this service.
struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    /// A router over ONE shared engine, with the emulated account designated the
    /// organization's PAYER account — the world in which this service's control plane is
    /// reachable at all (`tests/all/payer_account_gate.rs` owns the denial every other
    /// caller gets).
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        engine
            .state::<BillingConductorState>()
            .lock()
            .payer_account_id = Some(::engine::emulator_account_id().to_string());
        let mut router = MultiServiceRouter::new();
        router.register_service(EmulatedService::new(engine));
        Self { router }
    }

    /// Send a JSON body to one of this service's routes and return the status and the
    /// parsed body.
    async fn send(&self, path: &str, body: &Value) -> (u16, Value) {
        let request = http::Request::builder()
            .method("POST")
            .uri(format!(
                "https://billingconductor.us-east-1.amazonaws.com{path}"
            ))
            .header("host", "billingconductor.us-east-1.amazonaws.com")
            .header("content-type", "application/json")
            .header(
                "authorization",
                "AWS4-HMAC-SHA256 \
                 Credential=AKIDEXAMPLE/20260101/us-east-1/billingconductor/aws4_request, \
                 SignedHeaders=host, Signature=00",
            )
            .body(Bytes::from(
                serde_json::to_vec(body).expect("serialize the request body"),
            ))
            .expect("build the request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let parsed = if response.body().is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(response.body()).unwrap_or(Value::Null)
        };
        (status, parsed)
    }

    /// Create a billing group and return its ARN.
    async fn billing_group(&self, name: &str) -> String {
        let (status, body) = self
            .send(
                "/create-billing-group",
                &json!({
                    "Name": name,
                    "AccountGrouping": { "LinkedAccountIds": [] },
                    "ComputationPreference": { "PricingPlanArn": MANAGED_PRICING_PLAN },
                }),
            )
            .await;
        assert_eq!(
            status, 200,
            "case billing group {name:?}: expected HTTP 200, got {status} with {body}"
        );
        member_str(&body, "Arn", &format!("billing group {name:?}"))
    }

    /// Create a custom line item of `charge`, applying over `create_range` — or, where the
    /// row names none, over whatever the create itself decides — and return its ARN.
    async fn custom_line_item(
        &self,
        case: &str,
        group: &str,
        charge: &Value,
        create_range: Option<&Value>,
    ) -> String {
        let mut body = json!({
            "Name": CREATED_NAME,
            "Description": "the item the backdating bound is tested with",
            "BillingGroupArn": group,
            "ChargeDetails": charge,
        });
        if let Some(create_range) = create_range {
            body["BillingPeriodRange"] = create_range.clone();
        }
        let (status, response) = self.send("/create-custom-line-item", &body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the create to answer HTTP 200, got {status} with {response}"
        );
        member_str(&response, "Arn", case)
    }

    /// `UpdateCustomLineItem` on `arn` with the members `request` carries.
    async fn update(&self, arn: &str, request: &Value) -> (u16, Value) {
        let mut body = json!({ "Arn": arn });
        for (member, value) in request.as_object().cloned().unwrap_or_default() {
            body[member] = value;
        }
        self.send("/update-custom-line-item", &body).await
    }

    /// The `Name` the item carries in `billing_period`, or `None` when
    /// `ListCustomLineItems` reports no such item there at all.
    async fn name_in(&self, case: &str, arn: &str, billing_period: &str) -> Option<String> {
        let (status, body) = self
            .send(
                "/list-custom-line-items",
                &json!({ "BillingPeriod": billing_period, "Filters": { "Arns": [arn] } }),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the read for {billing_period} to answer HTTP 200, got \
             {status} with {body}"
        );
        body.get("CustomLineItems")
            .and_then(Value::as_array)
            .and_then(|elements| elements.first().cloned())
            .map(|item| member_str(&item, "Name", case))
    }

    /// The `StartBillingPeriod` of every generation `ListCustomLineItemVersions` reports
    /// for the item, oldest first.
    async fn version_starts(&self, case: &str, arn: &str) -> Vec<String> {
        let (status, body) = self
            .send("/list-custom-line-item-versions", &json!({ "Arn": arn }))
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the version history to answer HTTP 200, got {status} with \
             {body}"
        );
        body.get("CustomLineItemVersions")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|version| member_str(version, "StartBillingPeriod", case))
            .collect()
    }

    /// The pro forma cost of each billing period a cost report over `[start, end)` covers,
    /// keyed by the period the report names it for.
    async fn proforma_by_period(
        &self,
        case: &str,
        group: &str,
        start: &str,
        end: &str,
    ) -> Vec<(String, f64)> {
        let (status, body) = self
            .send(
                "/get-billing-group-cost-report",
                &json!({
                    "Arn": group,
                    "BillingPeriodRange": {
                        "InclusiveStartBillingPeriod": start,
                        "ExclusiveEndBillingPeriod": end,
                    },
                    "GroupBy": ["BILLING_PERIOD"],
                }),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the cost report to answer HTTP 200, got {status} with {body}"
        );
        body.get("BillingGroupCostReportResults")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|row| {
                let billing_period = row
                    .pointer("/Attributes/0/Value")
                    .and_then(Value::as_str)
                    .unwrap_or_else(|| {
                        panic!("case {case:?}: expected a BILLING_PERIOD attribute, got {row}")
                    })
                    .to_string();
                let proforma = row
                    .get("ProformaCost")
                    .and_then(Value::as_str)
                    .and_then(|amount| amount.parse::<f64>().ok())
                    .unwrap_or_else(|| {
                        panic!("case {case:?}: expected a decimal ProformaCost, got {row}")
                    });
                (billing_period, proforma)
            })
            .collect()
    }
}

/// A string member a response is required to carry.
fn member_str(body: &Value, member: &str, case: &str) -> String {
    body.get(member)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: expected a {member} member, got {body}"))
        .to_string()
}

/// What the update under test must answer, and what every read must then report.
enum Outcome {
    /// The update is served: the periods that must report the restated item, the periods
    /// that must still report the item as it was created, and the periods that must report
    /// no item at all.
    Served {
        restated: Vec<String>,
        kept: Vec<String>,
        absent: Vec<String>,
    },
    /// The update names no billing period the item has ever applied in, so it is refused
    /// and nothing of the item changes.
    Refused,
}

/// One row of the backdating table.
struct Row {
    case: &'static str,
    /// The `ChargeDetails` the item is created with, which fix its charge kind.
    charge: Value,
    /// The `BillingPeriodRange` the create names, or `None` for a create that names none —
    /// an item that applies from the billing period of the create on.
    create_range: Option<Value>,
    /// The `BillingPeriodRange` the update names.
    update_range: Value,
    /// The FIRST billing period the item applies in, which no version of it may start
    /// before.
    first_period: String,
    outcome: Outcome,
}

/// THE RULE: an update's range is bounded below at the first billing period the item
/// applies in, so a range reaching further back restates the item from that period on and
/// no read of an earlier period reports a version of it or prices its charge; a range that
/// ends at or before that period names nothing the update may act in and is refused.
#[tokio::test]
async fn an_update_never_applies_an_item_before_the_period_it_first_applies_in() {
    let rows: Vec<Row> = vec![
        Row {
            case: "created with no range, backdated open-ended to the previous period",
            charge: flat_charge(),
            create_range: None,
            update_range: range(&period(-1), None),
            first_period: period(0),
            outcome: Outcome::Served {
                restated: vec![period(0), period(1), period(9)],
                kept: vec![],
                absent: vec![period(-1), period(-2)],
            },
        },
        Row {
            case: "created with no range, backdated with the month spelled one-digit",
            charge: flat_charge(),
            create_range: None,
            update_range: range(&one_digit_month(&period(-1)), None),
            first_period: period(0),
            outcome: Outcome::Served {
                restated: vec![period(0), one_digit_month(&period(0)), period(4)],
                kept: vec![],
                absent: vec![period(-1), one_digit_month(&period(-1))],
            },
        },
        Row {
            case: "created with no range, backdated and bounded two periods on",
            charge: flat_charge(),
            create_range: None,
            update_range: range(&period(-1), Some(&period(2))),
            first_period: period(0),
            outcome: Outcome::Served {
                restated: vec![period(0), period(1)],
                kept: vec![],
                // The range's exclusive end bounds the restated item above, as it does for
                // a range starting inside the item's life.
                absent: vec![period(-1), period(2), period(3)],
            },
        },
        Row {
            case: "created with no range, backdated and bounded to the current period alone",
            charge: flat_charge(),
            create_range: None,
            update_range: range(&period(-1), Some(&period(1))),
            first_period: period(0),
            outcome: Outcome::Served {
                restated: vec![period(0)],
                kept: vec![],
                absent: vec![period(-1), period(1)],
            },
        },
        Row {
            case: "a percentage item created with no range, backdated to the previous period",
            charge: percentage_charge(),
            create_range: None,
            update_range: range(&period(-1), None),
            first_period: period(0),
            outcome: Outcome::Served {
                restated: vec![period(0), period(7)],
                kept: vec![],
                absent: vec![period(-1)],
            },
        },
        Row {
            // The bound binds only where the item did NOT apply: an item the create put
            // into the previous billing period is restated there, since that is a period a
            // read already reported a version of it for.
            case: "created from the previous period, restated from the previous period",
            charge: flat_charge(),
            create_range: Some(range(&period(-1), None)),
            update_range: range(&period(-1), None),
            first_period: period(-1),
            outcome: Outcome::Served {
                restated: vec![period(-1), period(0), period(6)],
                kept: vec![],
                absent: vec![period(-2)],
            },
        },
        Row {
            // A range starting INSIDE the item's life leaves the periods before it to the
            // generation that held them, which the bound never touches.
            case: "created from the previous period, restated from the current one",
            charge: flat_charge(),
            create_range: Some(range(&period(-1), None)),
            update_range: range(&period(0), None),
            first_period: period(-1),
            outcome: Outcome::Served {
                restated: vec![period(0), period(3)],
                kept: vec![period(-1)],
                absent: vec![period(-2)],
            },
        },
        Row {
            case: "created with no range, a range ending at the item's first period",
            charge: flat_charge(),
            create_range: None,
            update_range: range(&period(-1), Some(&period(0))),
            first_period: period(0),
            outcome: Outcome::Refused,
        },
        Row {
            case: "created into the current period alone, a range in the previous one alone",
            charge: flat_charge(),
            create_range: Some(range(&period(0), Some(&period(1)))),
            update_range: range(&period(-1), Some(&period(0))),
            first_period: period(0),
            outcome: Outcome::Refused,
        },
        Row {
            case: "created with no range, a range ending at the item's first period, one-digit",
            charge: percentage_charge(),
            create_range: None,
            update_range: range(
                &one_digit_month(&period(-1)),
                Some(&one_digit_month(&period(0))),
            ),
            first_period: period(0),
            outcome: Outcome::Refused,
        },
    ];

    for row in rows {
        let case = row.case;
        let emulator = Emulator::new();
        let group = emulator.billing_group("payer").await;
        let item = emulator
            .custom_line_item(case, &group, &row.charge, row.create_range.as_ref())
            .await;

        let (status, body) = emulator
            .update(
                &item,
                &json!({
                    "Name": UPDATED_NAME,
                    "BillingPeriodRange": row.update_range.clone(),
                }),
            )
            .await;

        match row.outcome {
            Outcome::Served {
                restated,
                kept,
                absent,
            } => {
                assert_eq!(
                    status, 200,
                    "case {case:?}: expected HTTP 200, got {status} with {body}"
                );
                for probe in &restated {
                    assert_eq!(
                        emulator.name_in(case, &item, probe).await,
                        Some(UPDATED_NAME.to_string()),
                        "case {case:?}: expected {probe:?} to report the restated item"
                    );
                }
                for probe in &kept {
                    assert_eq!(
                        emulator.name_in(case, &item, probe).await,
                        Some(CREATED_NAME.to_string()),
                        "case {case:?}: expected {probe:?} to keep the version the item had \
                         there"
                    );
                }
                for probe in &absent {
                    assert_eq!(
                        emulator.name_in(case, &item, probe).await,
                        None,
                        "case {case:?}: expected no item at all for {probe:?}"
                    );
                }
            }
            Outcome::Refused => {
                assert_refused(case, status, &body);
                // NOTHING was written: the item still applies in exactly the periods it
                // did, carrying the values it did.
                assert_eq!(
                    emulator.name_in(case, &item, &row.first_period).await,
                    Some(CREATED_NAME.to_string()),
                    "case {case:?}: expected the refused update to leave the item as it was"
                );
                for probe in [period(-1), period(-2)] {
                    assert_eq!(
                        emulator.name_in(case, &item, &probe).await,
                        None,
                        "case {case:?}: expected the refused update to leave no item for \
                         {probe:?}"
                    );
                }
            }
        }

        // Whatever the update did, the history reports no generation starting before the
        // first billing period the item applies in: a version of the item is the item as
        // it stood while it was in effect, and it was in effect in no earlier period.
        let starts = emulator.version_starts(case, &item).await;
        assert!(
            !starts.is_empty(),
            "case {case:?}: expected the item to still have a version history"
        );
        let first = canonical(&row.first_period);
        for start in &starts {
            assert!(
                canonical(start) >= first,
                "case {case:?}: expected no version to start before {first}, got {starts:?}"
            );
        }
    }
}

/// THE RULE as a BILL reads it: the bill of a billing period that closed before the item
/// existed carries none of its charge, however far back a later update's range reached —
/// and the bills from the item's first period on carry it.
#[tokio::test]
async fn a_backdated_update_adds_the_charge_to_no_bill_before_the_item_existed() {
    let case = "a flat item created with no range and then restated from the previous period";
    let emulator = Emulator::new();
    let group = emulator.billing_group("payer").await;
    let item = emulator
        .custom_line_item(case, &group, &flat_charge(), None)
        .await;

    let (status, body) = emulator
        .update(
            &item,
            &json!({
                "Name": UPDATED_NAME,
                "BillingPeriodRange": range(&period(-1), None),
            }),
        )
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200, got {status} with {body}"
    );

    // (the billing period, the pro forma cost its bill must carry): the previous period
    // closed before the item existed, so its bill prices nothing; the item's own periods
    // price its flat charge.
    let expected = [
        (period(-1), 0.0),
        (period(0), FLAT_CHARGE_VALUE),
        (period(1), FLAT_CHARGE_VALUE),
    ];
    let reported = emulator
        .proforma_by_period(case, &group, &period(-1), &period(2))
        .await;
    assert_eq!(
        reported.len(),
        expected.len(),
        "case {case:?}: expected one row per billing period, got {reported:?}"
    );
    for ((billing_period, proforma), (expected_period, expected_proforma)) in
        reported.iter().zip(expected)
    {
        let named = period_as_reported(&expected_period);
        assert_eq!(
            billing_period.as_str(),
            named.as_str(),
            "case {case:?}: expected the {expected_period} row reported as {named:?}, got \
             {billing_period}"
        );
        assert!(
            (proforma - expected_proforma).abs() < TOLERANCE,
            "case {case:?}: expected the {expected_period} bill to be {expected_proforma}, got \
             {proforma}"
        );
    }
}

/// Assert the refusal a range naming no billing period the item applies in earns: the
/// modelled 400 `ValidationException`, the `ValidationExceptionReason` the model
/// enumerates for a range that covers nothing to act on and the member at fault.
fn assert_refused(case: &str, status: u16, body: &Value) {
    assert_eq!(
        status, 400,
        "case {case:?}: expected HTTP 400, got {status} with {body}"
    );
    assert_eq!(
        body.get("__type").and_then(Value::as_str),
        Some("ValidationException"),
        "case {case:?}: expected the modelled ValidationException, got {body}"
    );
    assert!(
        !body
            .get("Message")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .is_empty(),
        "case {case:?}: the modelled @required Message must state the refusal, got {body}"
    );
    assert_eq!(
        body.get("Reason").and_then(Value::as_str),
        Some("ILLEGAL_BILLING_PERIOD_RANGE"),
        "case {case:?}: expected the Reason ILLEGAL_BILLING_PERIOD_RANGE, got {body}"
    );
    let named = body
        .get("Fields")
        .and_then(Value::as_array)
        .is_some_and(|fields| {
            fields
                .iter()
                .filter_map(|entry| entry.get("Name").and_then(Value::as_str))
                .any(|name| name == "BillingPeriodRange")
        });
    assert!(
        named,
        "case {case:?}: expected Fields to name BillingPeriodRange, got {body}"
    );
}
