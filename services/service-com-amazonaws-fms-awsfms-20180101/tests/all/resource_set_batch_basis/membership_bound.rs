// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the BOUND on how many resources ONE resource set holds,
//! the other half of what `BatchAssociateResource` weighs a batch against once
//! it has read the stored set's basis (the parent suite's subject).
//!
//! Every test drives the service the way a client does — an awsJson1_1 `POST /`
//! through the router, reusing the request harness in
//! [`crate::policy_lifecycle`] — so the assertions are about the WIRE response,
//! and the membership each call left is read back through the modelled reader
//! (`ListResourceSetResources`), every page of it.
//!
//! The rule under test is one sentence: the membership bound is weighed against
//! the membership the call would LEAVE — which, the membership being a SET, is
//! what the set already holds plus the DISTINCT URIs the request names that it
//! does not hold yet, however many times the request names each of them — so the
//! modelled `LimitExceededException` refuses exactly the call whose membership
//! would cross the bound, and refuses it without changing anything.
//!
//! The table in [`cases`] is the class that rule ranges over: the rows differ in
//! how much room is left before the bound (none, one slot, two, three, the whole
//! bound), in how many times one URI is named (once, twice, four times, ten
//! times), in where the repeats sit in the list, in whether a named URI is one
//! the set already holds, in how many DISTINCT new URIs are named (none, one,
//! two, three, four) and in whether the batch also carries items no set can hold
//! — so both outcomes, accepted and refused, are reached from several
//! directions, and each from a list with and without repeats.
//!
//! The bound itself is the handler's own [`MAX_RESOURCES_PER_RESOURCE_SET`], so
//! these rows are weighed against the number the service applies rather than
//! against a second copy of it.

use std::collections::BTreeSet;
use std::time::SystemTime;

use serde_json::{json, Value};
use service_com_amazonaws_fms_awsfms_20180101::ops::batch_associate_resource::MAX_RESOURCES_PER_RESOURCE_SET;
use service_com_amazonaws_fms_awsfms_20180101::state;
use smithy_server_runtime::MultiServiceRouter;

// The parent suite owns the resource-set seam these rows drive — the item ARN
// form, the second Region an item can name and the set creator — so this suite
// reaches them through it rather than growing a second copy of either.
use super::{create_set, instance, reported_failures, OTHER_REGION};
use crate::administrator_gated_operations::{associate_admin, error_message, with_store};
use crate::policy_lifecycle::{call, emulator_with_engine, error_code, ACCOUNT};

/// A URI that is not an ARN at all, so no resource set can hold it.
const NOT_AN_ARN: &str = "this-is-not-an-arn-at-all";

/// One element of the request's `Items`, named relative to the membership the
/// set holds before the call rather than by an absolute URI, so one row reads
/// the same at every distance from the bound.
#[derive(Debug, Clone, Copy)]
enum Item {
    /// The `n`-th URI the set ALREADY holds: associating it again adds nothing.
    Held(usize),
    /// The `n`-th URI the set does NOT hold: naming it adds one member, however
    /// many times the request names it.
    NotHeld(usize),
    /// A URI that is not an ARN, which no set can hold (`NOT_VALID_ARN`), so it
    /// adds nothing whatever the membership is.
    NotAnArn,
    /// The `n`-th EC2 instance ARN of ANOTHER Region, which a set of the
    /// request's Region cannot hold (`NOT_VALID_REGION`).
    OtherRegion(usize),
}

impl Item {
    /// The URI the request carries for this element, for a set holding `holding`
    /// members — the first `holding` of the ARNs [`instance`] generates, so
    /// `NotHeld(n)` is the one after them.
    fn uri(self, holding: usize) -> String {
        match self {
            Item::Held(index) => instance(index),
            Item::NotHeld(index) => instance(holding + index),
            Item::NotAnArn => NOT_AN_ARN.to_string(),
            Item::OtherRegion(index) => {
                format!("arn:aws:ec2:{OTHER_REGION}:{ACCOUNT}:instance/i-{index:017x}")
            }
        }
    }

    /// Whether a resource set of the request's Region can hold this item at all.
    fn associable(self) -> bool {
        matches!(self, Item::Held(_) | Item::NotHeld(_))
    }
}

/// One row of the table: a name for the assertion messages, how much room is
/// left before the bound, and the `Items` one `BatchAssociateResource` call
/// carries, in the order the request writes them.
struct Case {
    name: &'static str,
    /// Free slots before the call: the set holds `MAX_RESOURCES_PER_RESOURCE_SET
    /// - room` resources when it runs.
    room: usize,
    items: &'static [Item],
}

impl Case {
    /// How many resources the set holds before the call.
    fn holding(&self) -> usize {
        MAX_RESOURCES_PER_RESOURCE_SET - self.room
    }

    /// The membership the set holds before the call.
    fn held(&self) -> BTreeSet<String> {
        (0..self.holding()).map(instance).collect()
    }

    /// The `Items` list the request sends.
    fn items(&self) -> Vec<String> {
        let holding = self.holding();
        self.items.iter().map(|item| item.uri(holding)).collect()
    }

    /// The DISTINCT URIs this call would add: the ones it names that the set can
    /// hold and does not hold yet, counted once however often they are named.
    fn added(&self) -> BTreeSet<String> {
        let holding = self.holding();
        self.items
            .iter()
            .filter(|item| matches!(item, Item::NotHeld(_)))
            .map(|item| item.uri(holding))
            .collect()
    }

    /// The distinct URIs the call names that no set can hold, which `FailedItems`
    /// must report.
    fn unholdable(&self) -> BTreeSet<String> {
        let holding = self.holding();
        self.items
            .iter()
            .filter(|item| !item.associable())
            .map(|item| item.uri(holding))
            .collect()
    }

    /// Whether the membership this call would leave fits the bound — the rule's
    /// own arithmetic, over DISTINCT additions.
    fn accepted(&self) -> bool {
        self.holding() + self.added().len() <= MAX_RESOURCES_PER_RESOURCE_SET
    }

    /// The membership the set must hold after the call, in ascending URI order:
    /// what it held plus the distinct additions when the call is accepted, and
    /// exactly what it held when it is refused.
    fn expected_membership(&self) -> Vec<String> {
        let mut membership = self.held();
        if self.accepted() {
            membership.extend(self.added());
        }
        membership.into_iter().collect()
    }
}

/// The class the bound rule is asserted over.
///
/// Every associable item is an EC2 instance ARN of the request's own account and
/// Region, which the one declared resource type
/// (`state::RESOURCE_TYPE_EC2_INSTANCE`, an `AWS::EC2::Instance` of
/// `ResourceSet$ResourceTypeList`) admits, so what decides each row is the
/// arithmetic rather than the classification; the unholdable items are refused on
/// the two ARN fields the parent suite's table covers.
fn cases() -> Vec<Case> {
    vec![
        Case {
            // The defect's own shape: one new URI named TWICE with one slot left.
            // The write adds one member, so the call fits.
            name: "one-new-uri-named-twice-into-the-last-slot",
            room: 1,
            items: &[Item::NotHeld(0), Item::NotHeld(0)],
        },
        Case {
            // The contrast: the same call naming that URI once.
            name: "one-new-uri-named-once-into-the-last-slot",
            room: 1,
            items: &[Item::NotHeld(0)],
        },
        Case {
            // Repetition is not a quantity: ten occurrences are one member.
            name: "one-new-uri-named-ten-times-into-the-last-slot",
            room: 1,
            items: &[
                Item::NotHeld(0),
                Item::NotHeld(0),
                Item::NotHeld(0),
                Item::NotHeld(0),
                Item::NotHeld(0),
                Item::NotHeld(0),
                Item::NotHeld(0),
                Item::NotHeld(0),
                Item::NotHeld(0),
                Item::NotHeld(0),
            ],
        },
        Case {
            // Two DISTINCT new URIs into one slot really do not fit.
            name: "two-new-uris-into-the-last-slot",
            room: 1,
            items: &[Item::NotHeld(0), Item::NotHeld(1)],
        },
        Case {
            // Two distinct new URIs, each named twice: four occurrences, two
            // additions — still refused, and refused for two rather than four.
            name: "two-new-uris-each-named-twice-into-the-last-slot",
            room: 1,
            items: &[
                Item::NotHeld(0),
                Item::NotHeld(1),
                Item::NotHeld(0),
                Item::NotHeld(1),
            ],
        },
        Case {
            // The same four occurrences with two slots left: accepted, and the
            // membership lands exactly at the bound.
            name: "two-new-uris-each-named-twice-into-two-slots",
            room: 2,
            items: &[
                Item::NotHeld(0),
                Item::NotHeld(1),
                Item::NotHeld(0),
                Item::NotHeld(1),
            ],
        },
        Case {
            // Four distinct new URIs into three slots, one of them repeated: the
            // repeat does not save it, and the refusal counts four.
            name: "four-new-uris-into-three-slots",
            room: 3,
            items: &[
                Item::NotHeld(0),
                Item::NotHeld(1),
                Item::NotHeld(2),
                Item::NotHeld(3),
                Item::NotHeld(0),
            ],
        },
        Case {
            // At the bound, re-associating what the set holds adds nothing — even
            // named twice.
            name: "a-held-uri-named-twice-at-the-bound",
            room: 0,
            items: &[Item::Held(0), Item::Held(0)],
        },
        Case {
            // At the bound, one new URI is one too many.
            name: "one-new-uri-at-the-bound",
            room: 0,
            items: &[Item::NotHeld(0)],
        },
        Case {
            // Held URIs and repeats of one new URI, interleaved: one addition.
            name: "held-and-repeated-new-uris-interleaved-into-the-last-slot",
            room: 1,
            items: &[
                Item::Held(0),
                Item::NotHeld(0),
                Item::NotHeld(0),
                Item::Held(1),
                Item::NotHeld(0),
            ],
        },
        Case {
            // At the bound, a batch of items no set can hold adds nothing, so it
            // is a 200 carrying per-item failures rather than a refusal of the
            // call.
            name: "only-unholdable-items-at-the-bound",
            room: 0,
            items: &[Item::NotAnArn, Item::NotAnArn, Item::OtherRegion(0)],
        },
        Case {
            // An unholdable item beside the repeats of one new URI, with one slot
            // left: the failures are reported and the one addition fits.
            name: "a-repeated-new-uri-beside-unholdable-items-into-the-last-slot",
            room: 1,
            items: &[
                Item::NotHeld(0),
                Item::NotAnArn,
                Item::NotHeld(0),
                Item::OtherRegion(1),
            ],
        },
        Case {
            // The same arithmetic nowhere near the bound: five occurrences of
            // three distinct URIs leave three members.
            name: "repeats-of-three-new-uris-into-an-empty-set",
            room: MAX_RESOURCES_PER_RESOURCE_SET,
            items: &[
                Item::NotHeld(0),
                Item::NotHeld(0),
                Item::NotHeld(1),
                Item::NotHeld(2),
                Item::NotHeld(1),
            ],
        },
    ]
}

/// Every page of one resource set's membership, in ascending URI order, read
/// through the modelled reader by following its `NextToken`.
///
/// The crate's shared membership reader
/// ([`crate::resource_set_membership_last_update_time::reported_membership`],
/// which the parent suite uses) reads the FIRST page, which is all a membership
/// of a handful of members has. These rows hold a membership at the bound, which
/// is several pages long, and they are about counts a single page would hide — so
/// this one follows the token to the end instead, and is named for that rather
/// than shadowing the shared reader's name.
async fn every_reported_member(router: &MultiServiceRouter, case: &str, id: &str) -> Vec<String> {
    // A page holds at most `state::MAX_PAGE_SIZE` members and the stored
    // membership is bounded, so this many pages cover every membership the
    // service can hold, plus the last page that clears the token.
    let pages = MAX_RESOURCES_PER_RESOURCE_SET / state::MAX_PAGE_SIZE + 2;
    let mut members: Vec<String> = Vec::new();
    let mut next_token: Option<String> = None;
    for page in 0..pages {
        let mut request = json!({ "Identifier": id });
        if let Some(token) = next_token.as_deref() {
            request["NextToken"] = json!(token);
        }
        let (status, body) = call(router, "ListResourceSetResources", &request).await;
        assert_eq!(
            status, 200,
            "case {case}: page {page} of the membership must answer 200, got {status} with {body}"
        );
        let items = body["Items"].as_array().unwrap_or_else(|| {
            panic!("case {case}: page {page} must carry an Items array, got {body}")
        });
        members.extend(
            items
                .iter()
                .map(|item| item["URI"].as_str().unwrap_or_default().to_string()),
        );
        next_token = body
            .get("NextToken")
            .and_then(Value::as_str)
            .map(str::to_string);
        if next_token.is_none() {
            members.sort();
            return members;
        }
    }
    panic!(
        "case {case}: the membership listing never cleared its NextToken within {pages} pages, \
         having served {} members",
        members.len()
    )
}

/// The membership bound is weighed against the membership the call would leave,
/// so what it counts is the DISTINCT new URIs the request names: a request naming
/// one URI several times, or naming URIs the set already holds, is weighed as the
/// write weighs it, and only a call whose membership would cross the bound is
/// refused — leaving the stored membership exactly as it was.
#[tokio::test]
async fn the_membership_bound_counts_the_distinct_uris_a_call_would_add() {
    for case in cases() {
        let (router, engine) = emulator_with_engine();
        associate_admin(&router).await;
        let (id, _) = create_set(&router, case.name, &[state::RESOURCE_TYPE_EC2_INSTANCE]).await;

        // The row's starting membership, written through the store's own
        // membership writer: filling it a bounded batch at a time would take one
        // call per hundred members and say nothing this row is about.
        with_store(&engine, |store| {
            state::write_resource_set_resources(store, &id, case.held(), SystemTime::now())
                .expect("the resource set just created is there to seed")
        });
        let holding = every_reported_member(&router, case.name, &id).await;
        assert_eq!(
            holding.len(),
            case.holding(),
            "case {:?}: expected the seed to leave {} members, got {}",
            case.name,
            case.holding(),
            holding.len()
        );

        let items = case.items();
        let (status, body) = call(
            &router,
            "BatchAssociateResource",
            &json!({ "ResourceSetIdentifier": id, "Items": items }),
        )
        .await;

        if case.accepted() {
            assert_eq!(
                status, 200,
                "case {:?}: {} distinct new URIs fit beside the {} the set holds, so the call \
                 must be accepted, got {status} with {body}",
                case.name,
                case.added().len(),
                case.holding()
            );
            assert_eq!(
                body["ResourceSetIdentifier"].as_str(),
                Some(id.as_str()),
                "case {:?}: the response must name the set that was changed, got {body}",
                case.name
            );
            let reported: BTreeSet<String> = reported_failures(&body)
                .into_iter()
                .map(|(uri, _)| uri)
                .collect();
            assert_eq!(
                reported,
                case.unholdable(),
                "case {:?}: expected FailedItems to report exactly the items no set can hold \
                 {:?}, got {body}",
                case.name,
                case.unholdable()
            );
        } else {
            assert_eq!(
                (status, error_code(&body).as_str()),
                (400, "LimitExceededException"),
                "case {:?}: {} distinct new URIs do not fit beside the {} the set holds, so the \
                 call must be refused with LimitExceededException, got {status} with {body}",
                case.name,
                case.added().len(),
                case.holding()
            );
            // The refusal says what the bound was weighed against: the members
            // the set holds, the bound, and the DISTINCT additions the call asked
            // for — not the number of occurrences it listed.
            let message = error_message(&body);
            let holds = format!(
                "holds {} of the maximum {MAX_RESOURCES_PER_RESOURCE_SET} resources",
                case.holding()
            );
            let more = format!("so {} more cannot be associated", case.added().len());
            assert!(
                message.contains(&holds) && message.contains(&more),
                "case {:?}: expected the refusal to name {holds:?} and {more:?}, got {message:?}",
                case.name
            );
        }

        let membership = every_reported_member(&router, case.name, &id).await;
        assert_eq!(
            membership,
            case.expected_membership(),
            "case {:?}: expected the call to leave {} members, got {}",
            case.name,
            case.expected_membership().len(),
            membership.len()
        );
    }
}
