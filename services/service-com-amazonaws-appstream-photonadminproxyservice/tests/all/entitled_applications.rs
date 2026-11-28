// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the applications an AppStream entitlement entitles, over the wire.
//!
//! Every case drives the real awsJson1_1 front door through the shared
//! [`Emulator`](crate::stack_fleet_lifecycle::Emulator) harness, so what is exercised is
//! the dispatch → deserialize → handle → serialize walk.
//!
//! The rules under test, each asserted over a TABLE of inputs rather than over one
//! recorded request:
//!
//! * `AssociateApplicationToEntitlement` records the
//!   `(StackName, EntitlementName, ApplicationIdentifier)` edge and
//!   `ListEntitledApplications` reports it, so a read answers from the stored edges;
//! * an edge names the application the identifier ADDRESSES, so either form of one
//!   application's identifier — its name or its ARN — entitles that application exactly
//!   once, under the ARN that addresses it;
//! * both endpoints have to exist: a stack this account holds none of and an entitlement
//!   the stack holds none of are refused, as is an identifier that addresses no
//!   application of this account — and a refused request records nothing;
//! * `DisassociateApplicationFromEntitlement` removes exactly the edge it names, under
//!   either identifier form, and leaves the entitlement's other edges alone;
//! * an entitlement's edges belong to it: they do not outlive the entitlement, nor the
//!   stack the entitlement is associated with;
//! * `ListEntitledApplications` pages the edges of one entitlement exactly once at every
//!   page size, and refuses a page smaller than one record;
//! * the edges of two entitlements are separate sets, whether the entitlements belong to
//!   one stack or to two.

use std::collections::BTreeSet;

use serde_json::{json, Value};

use crate::application_fleet_associations::{create_app_block, create_application};
use crate::entitlements::{attributes, NOT_FOUND_SENTENCE, STACK_KIND};
use crate::refusal_messages::{not_found_sentence, refusal};
use crate::stack_fleet_lifecycle::Emulator;

/// The resource word AWS's refusal sentences use for an application, as the crate states
/// it (`crate::state::APPLICATION_KIND`).
const APPLICATION_KIND: &str = "application";

/// The stack every case below creates its entitlements in.
const STACK: &str = "entitled-apps-stack";

/// The entitlement every case associates applications to.
const ENTITLEMENT: &str = "entitled-apps";

/// The operating system the applications below support, one of the `PlatformType` values
/// the model admits (`smithy_query(query="shape", shape="PlatformType")`).
const PLATFORM: &str = "WINDOWS_SERVER_2019";

/// The applications every case creates, so a row can entitle one, several or none of them.
const APPLICATIONS: [&str; 3] = ["calc", "editor.v2", "Reader-9"];

/// How one row of the tables below names an application: the label of the form, and how
/// the identifier is read out of a stored application.
type IdentifierForm = (&'static str, fn(&Application) -> String);

/// How a request names an application to an entitlement: `ApplicationIdentifier` is "the
/// identifier of the application"
/// (`smithy_query(query="operation", operation="AssociateApplicationToEntitlement")`),
/// which addresses one either by the ARN it carries or by the name it was created under.
/// Both forms are rows of every case below.
const IDENTIFIER_FORMS: [IdentifierForm; 2] = [
    ("by name", |application| application.name.clone()),
    ("by ARN", |application| application.arn.clone()),
];

/// One application this account holds: the name it was created under and the ARN it
/// carries, the two forms an `ApplicationIdentifier` can take.
struct Application {
    name: String,
    arn: String,
}

/// An emulator holding one stack, one entitlement of that stack, and the applications
/// above — the fixtures every case below entitles from.
async fn emulator_with_entitlement(case: &str) -> (Emulator, Vec<Application>) {
    let emulator = Emulator::new();
    emulator
        .ok(case, "CreateStack", json!({ "Name": STACK }))
        .await;
    create_entitlement(&emulator, case, STACK, ENTITLEMENT).await;
    let applications = create_applications(&emulator, case).await;
    (emulator, applications)
}

/// Create the applications the cases entitle, each from the one app block of this
/// emulator.
async fn create_applications(emulator: &Emulator, case: &str) -> Vec<Application> {
    let app_block = create_app_block(emulator, case).await;
    let mut applications = Vec::new();
    for name in APPLICATIONS {
        let arn = create_application(emulator, case, name, &[PLATFORM], &app_block).await;
        applications.push(Application {
            name: name.to_string(),
            arn,
        });
    }
    applications
}

/// Create one entitlement of `stack`.
async fn create_entitlement(emulator: &Emulator, case: &str, stack: &str, name: &str) {
    emulator
        .ok(
            case,
            "CreateEntitlement",
            json!({
                "Name": name,
                "StackName": stack,
                "AppVisibility": "ASSOCIATED",
                "Attributes": attributes(1),
            }),
        )
        .await;
}

/// Associate `identifier` with the entitlement, which must succeed.
async fn associate(emulator: &Emulator, case: &str, entitlement: &str, identifier: &str) {
    emulator
        .ok(
            case,
            "AssociateApplicationToEntitlement",
            json!({
                "StackName": STACK,
                "EntitlementName": entitlement,
                "ApplicationIdentifier": identifier,
            }),
        )
        .await;
}

/// The `ApplicationIdentifier`s of a `ListEntitledApplications` body.
fn entitled(case: &str, payload: &Value) -> Vec<String> {
    payload
        .get("EntitledApplications")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case:?}: expected EntitledApplications, got {payload}"))
        .iter()
        .map(|application| {
            application
                .get("ApplicationIdentifier")
                .and_then(Value::as_str)
                .unwrap_or_else(|| {
                    panic!("case {case:?}: expected an ApplicationIdentifier, got {application}")
                })
                .to_string()
        })
        .collect()
}

/// The identifiers one entitlement entitles, read in one page (the cases below store far
/// fewer records than a page holds) and answered as a set, since the read publishes no
/// order the caller may rely on.
async fn entitled_set(
    emulator: &Emulator,
    case: &str,
    stack: &str,
    entitlement: &str,
) -> BTreeSet<String> {
    let read = emulator
        .ok(
            case,
            "ListEntitledApplications",
            json!({ "StackName": stack, "EntitlementName": entitlement }),
        )
        .await;
    assert_eq!(
        read.get("NextToken"),
        None,
        "case {case:?}: a page that holds every record carries no NextToken, got {read}"
    );
    let listed = entitled(case, &read);
    let unique: BTreeSet<String> = listed.iter().cloned().collect();
    assert_eq!(
        unique.len(),
        listed.len(),
        "case {case:?}: every entitled application is reported once, got {listed:?}"
    );
    unique
}

#[tokio::test]
async fn an_associated_application_is_reported_under_the_arn_of_the_application_it_addresses() {
    for (form, identifier_of) in IDENTIFIER_FORMS {
        let (emulator, applications) = emulator_with_entitlement(form).await;

        let mut expected: BTreeSet<String> = BTreeSet::new();
        for application in &applications {
            let identifier = identifier_of(application);
            let case = format!("{form}: {identifier}");
            associate(&emulator, &case, ENTITLEMENT, &identifier).await;
            // The application the identifier ADDRESSES is what the edge names, so the read
            // reports that application's ARN whichever form the request used.
            expected.insert(application.arn.clone());

            // Every associate so far is reported, so the read answers from the stored
            // edges rather than from the last request.
            let listed = entitled_set(&emulator, &case, STACK, ENTITLEMENT).await;
            assert_eq!(
                listed, expected,
                "case {case:?}: expected the entitled applications {expected:?}, got {listed:?}"
            );
        }

        // Reading twice reports the same set, so no read moves anything.
        for attempt in 1..=2 {
            let case = format!("{form} read {attempt}");
            let listed = entitled_set(&emulator, &case, STACK, ENTITLEMENT).await;
            assert_eq!(
                listed, expected,
                "case {case:?}: expected the entitled applications {expected:?}, got {listed:?}"
            );
        }
    }
}

#[tokio::test]
async fn associating_one_application_twice_entitles_it_once() {
    // Rows: the pairs of identifier forms a caller can associate one application with — the
    // same form twice and each form after the other — since both forms address the same
    // application and so the same entitled application.
    for (first, first_of) in IDENTIFIER_FORMS {
        for (second, second_of) in IDENTIFIER_FORMS {
            let row = format!("{first} then {second}");
            let (emulator, applications) = emulator_with_entitlement(&row).await;

            for application in &applications {
                let case = format!("{row}: {}", application.name);
                associate(&emulator, &case, ENTITLEMENT, &first_of(application)).await;
                associate(&emulator, &case, ENTITLEMENT, &second_of(application)).await;
                let listed = entitled_set(&emulator, &case, STACK, ENTITLEMENT).await;
                assert!(
                    listed.contains(&application.arn),
                    "case {case:?}: expected {:?} among {listed:?}",
                    application.arn
                );
            }

            // One record per application, however many times and under whichever form each
            // was associated.
            let expected: BTreeSet<String> = applications
                .iter()
                .map(|application| application.arn.clone())
                .collect();
            let listed = entitled_set(&emulator, &row, STACK, ENTITLEMENT).await;
            assert_eq!(
                listed, expected,
                "case {row:?}: expected the entitled applications {expected:?}, got {listed:?}"
            );
        }
    }
}

#[tokio::test]
async fn an_entitlement_entitles_an_application_of_a_stack_that_exists() {
    // Rows: the stacks a request can name that this account holds none of — an absent
    // one, one differing from the stored stack only in case, and one of digits.
    for absent in ["absent-stack", "Entitled-Apps-Stack", "0123456789"] {
        let (emulator, applications) = emulator_with_entitlement(absent).await;
        let expected = not_found_sentence(STACK_KIND, absent);
        let identifier = applications[0].name.clone();

        for operation in [
            "AssociateApplicationToEntitlement",
            "ListEntitledApplications",
            "DisassociateApplicationFromEntitlement",
        ] {
            let case = format!("{operation} for {absent:?}");
            let message = refusal(
                &emulator,
                &case,
                operation,
                json!({
                    "StackName": absent,
                    "EntitlementName": ENTITLEMENT,
                    "ApplicationIdentifier": identifier,
                }),
                400,
                "ResourceNotFoundException",
            )
            .await;
            assert_eq!(
                message, expected,
                "case {case:?}: expected message {expected:?}, got {message:?}"
            );
        }

        // Nothing was recorded for the stack the account does not hold, so the entitlement
        // it does hold still entitles nothing.
        let listed = entitled_set(&emulator, absent, STACK, ENTITLEMENT).await;
        assert!(
            listed.is_empty(),
            "case {absent:?}: a refused request must persist nothing, got {listed:?}"
        );
    }
}

#[tokio::test]
async fn a_name_the_stack_holds_no_entitlement_under_is_refused_as_not_found() {
    // Rows: an absent name, the stored name in another case, and a name stored in another
    // stack — none of them is an entitlement of this stack.
    let other_stack = "other-entitled-apps-stack";
    let elsewhere = "entitlement-elsewhere";
    let (emulator, applications) = emulator_with_entitlement("an unknown entitlement").await;
    emulator
        .ok("setup", "CreateStack", json!({ "Name": other_stack }))
        .await;
    create_entitlement(&emulator, "setup", other_stack, elsewhere).await;
    let identifier = applications[0].arn.clone();

    for absent in ["absent", "Entitled-Apps", elsewhere] {
        for operation in [
            "AssociateApplicationToEntitlement",
            "ListEntitledApplications",
            "DisassociateApplicationFromEntitlement",
        ] {
            let case = format!("{operation} for {absent:?}");
            let message = refusal(
                &emulator,
                &case,
                operation,
                json!({
                    "StackName": STACK,
                    "EntitlementName": absent,
                    "ApplicationIdentifier": identifier,
                }),
                400,
                "EntitlementNotFoundException",
            )
            .await;
            assert_eq!(
                message, NOT_FOUND_SENTENCE,
                "case {case:?}: expected message {NOT_FOUND_SENTENCE:?}, got {message:?}"
            );
        }
    }

    // The entitlement of the other stack was not written to either.
    let listed = entitled_set(&emulator, "elsewhere", other_stack, elsewhere).await;
    assert!(
        listed.is_empty(),
        "case {elsewhere:?}: a refused associate must persist nothing, got {listed:?}"
    );
}

#[tokio::test]
async fn an_identifier_that_addresses_no_application_is_refused_as_not_found() {
    let case = "an unknown application";
    let (emulator, applications) = emulator_with_entitlement(case).await;

    // Rows: the two forms an identifier takes, each addressing no application of this
    // account — a name nothing was created under, a stored name in another case, and the
    // ARN form of both. The ARN rows are refused under the kind and name the ARN carries,
    // the bare rows under the name the request asked for.
    let stored_arn = applications[0].arn.clone();
    let stored_name = applications[0].name.clone();
    let arn_of = |name: &str| stored_arn.replace(&stored_name, name);
    let rows: Vec<(String, String)> = ["absent-app", "Calc", "0"]
        .iter()
        .flat_map(|name| {
            [
                ((*name).to_string(), (*name).to_string()),
                (arn_of(name), (*name).to_string()),
            ]
        })
        .collect();

    for (identifier, named) in rows {
        let case = format!("{case}: {identifier:?}");
        let expected = not_found_sentence(APPLICATION_KIND, &named);
        let message = refusal(
            &emulator,
            &case,
            "AssociateApplicationToEntitlement",
            json!({
                "StackName": STACK,
                "EntitlementName": ENTITLEMENT,
                "ApplicationIdentifier": identifier,
            }),
            400,
            "ResourceNotFoundException",
        )
        .await;
        assert_eq!(
            message, expected,
            "case {case:?}: expected message {expected:?}, got {message:?}"
        );
    }

    // Every associate above was refused, so the entitlement entitles nothing.
    let listed = entitled_set(&emulator, case, STACK, ENTITLEMENT).await;
    assert!(
        listed.is_empty(),
        "case {case:?}: a refused associate must persist nothing, got {listed:?}"
    );
}

#[tokio::test]
async fn a_disassociate_removes_exactly_the_application_it_names() {
    // Rows: the form the associate named each application by, and the form the disassociate
    // names it by — both address the same application, so either form clears the edge
    // whichever form wrote it.
    for (associated, associated_of) in IDENTIFIER_FORMS {
        for (disassociated, disassociated_of) in IDENTIFIER_FORMS {
            let row = format!("associated {associated}, disassociated {disassociated}");
            let (emulator, applications) = emulator_with_entitlement(&row).await;
            for application in &applications {
                associate(&emulator, &row, ENTITLEMENT, &associated_of(application)).await;
            }

            let mut remaining: BTreeSet<String> = applications
                .iter()
                .map(|application| application.arn.clone())
                .collect();
            for application in &applications {
                let identifier = disassociated_of(application);
                let case = format!("{row}: disassociate {identifier}");
                // A second disassociate of the same application asks for an outcome that
                // already holds, so it is answered the same way and removes nothing else.
                for attempt in 1..=2 {
                    emulator
                        .ok(
                            &format!("{case} #{attempt}"),
                            "DisassociateApplicationFromEntitlement",
                            json!({
                                "StackName": STACK,
                                "EntitlementName": ENTITLEMENT,
                                "ApplicationIdentifier": identifier,
                            }),
                        )
                        .await;
                }
                remaining.remove(&application.arn);
                let listed = entitled_set(&emulator, &case, STACK, ENTITLEMENT).await;
                assert_eq!(
                    listed, remaining,
                    "case {case:?}: expected the remaining applications {remaining:?}, \
                     got {listed:?}"
                );
            }
        }
    }
}

#[tokio::test]
async fn entitled_applications_do_not_outlive_the_entitlement_or_its_stack() {
    // Rows: what removes the entitlement the edges hang off — the delete of the
    // entitlement itself, and the delete of the stack it is associated with.
    for removal in ["DeleteEntitlement", "DeleteStack"] {
        let (emulator, applications) = emulator_with_entitlement(removal).await;
        for application in &applications {
            associate(&emulator, removal, ENTITLEMENT, &application.name).await;
        }

        match removal {
            "DeleteEntitlement" => {
                emulator
                    .ok(
                        removal,
                        "DeleteEntitlement",
                        json!({ "StackName": STACK, "Name": ENTITLEMENT }),
                    )
                    .await;
            }
            _ => {
                emulator
                    .ok(removal, "DeleteStack", json!({ "Name": STACK }))
                    .await;
                emulator
                    .ok(removal, "CreateStack", json!({ "Name": STACK }))
                    .await;
            }
        }

        // An entitlement created again under the same identity entitles nothing: the
        // edges of the removed one are gone rather than inherited.
        create_entitlement(&emulator, removal, STACK, ENTITLEMENT).await;
        let listed = entitled_set(&emulator, removal, STACK, ENTITLEMENT).await;
        assert!(
            listed.is_empty(),
            "case {removal:?}: the removed entitlement's applications must be gone, \
             got {listed:?}"
        );
    }
}

#[tokio::test]
async fn following_the_token_walks_every_entitled_application_exactly_once() {
    let case = "paging one entitlement's applications";
    let (emulator, applications) = emulator_with_entitlement(case).await;
    // Every application of the fixture, each named by a different identifier form, so the
    // store holds more records than the smallest page sizes under test carry.
    let mut stored: BTreeSet<String> = BTreeSet::new();
    for (index, application) in applications.iter().enumerate() {
        let (_, identifier_of) = IDENTIFIER_FORMS[index % IDENTIFIER_FORMS.len()];
        associate(&emulator, case, ENTITLEMENT, &identifier_of(application)).await;
        stored.insert(application.arn.clone());
    }

    // Rows: page sizes spanning one record per page up to more than the store holds.
    for max_results in [1_usize, 2, stored.len(), 50] {
        let case = format!("{case} at MaxResults {max_results}");
        let mut seen: Vec<String> = Vec::new();
        let mut next_token: Option<String> = None;
        // A page holds at least one record, so this terminates well inside the bound.
        for _ in 0..stored.len() + 1 {
            let mut body = json!({
                "StackName": STACK,
                "EntitlementName": ENTITLEMENT,
                "MaxResults": max_results,
            });
            if let Some(token) = &next_token {
                body["NextToken"] = json!(token);
            }
            let read = emulator
                .ok(&case, "ListEntitledApplications", body)
                .await;
            let page = entitled(&case, &read);
            assert!(
                !page.is_empty() && page.len() <= max_results,
                "case {case:?}: a page holds 1..={max_results} records, got {read}"
            );
            seen.extend(page);
            next_token = read
                .get("NextToken")
                .and_then(Value::as_str)
                .map(ToString::to_string);
            if next_token.is_none() {
                break;
            }
        }
        assert_eq!(
            next_token, None,
            "case {case:?}: the walk must end, got a further token {next_token:?}"
        );
        let unique: BTreeSet<String> = seen.iter().cloned().collect();
        assert_eq!(
            unique.len(),
            seen.len(),
            "case {case:?}: every record is reported once, got {seen:?}"
        );
        assert_eq!(
            unique, stored,
            "case {case:?}: expected every stored identifier, got {seen:?}"
        );
    }
}

#[tokio::test]
async fn a_page_smaller_than_one_record_is_refused() {
    let case = "MaxResults below the published floor";
    let (emulator, _) = emulator_with_entitlement(case).await;

    for max_results in [0_i64, -1, i64::from(i32::MIN)] {
        let case = format!("{case}: {max_results}");
        let message = refusal(
            &emulator,
            &case,
            "ListEntitledApplications",
            json!({
                "StackName": STACK,
                "EntitlementName": ENTITLEMENT,
                "MaxResults": max_results,
            }),
            400,
            "ValidationException",
        )
        .await;
        let expected = format!("MaxResults must be at least 1, was {max_results}");
        assert_eq!(
            message, expected,
            "case {case:?}: expected message {expected:?}, got {message:?}"
        );
    }
}

#[tokio::test]
async fn two_entitlements_entitle_their_own_applications() {
    let case = "two entitlements";
    let (emulator, applications) = emulator_with_entitlement(case).await;

    // Rows: a second entitlement of the SAME stack, and an entitlement of the same NAME in
    // another stack — neither shares the first entitlement's edges.
    let sibling = "sibling-entitlement";
    let other_stack = "other-entitled-apps-stack";
    create_entitlement(&emulator, case, STACK, sibling).await;
    emulator
        .ok(case, "CreateStack", json!({ "Name": other_stack }))
        .await;
    create_entitlement(&emulator, case, other_stack, ENTITLEMENT).await;

    // The first entitlement entitles the first application, its sibling the second.
    associate(&emulator, case, ENTITLEMENT, &applications[0].name).await;
    associate(&emulator, case, sibling, &applications[1].name).await;

    for (entitlement, expected) in [
        (ENTITLEMENT, vec![applications[0].arn.clone()]),
        (sibling, vec![applications[1].arn.clone()]),
    ] {
        let case = format!("{case}: {entitlement}");
        let listed = entitled_set(&emulator, &case, STACK, entitlement).await;
        let expected: BTreeSet<String> = expected.into_iter().collect();
        assert_eq!(
            listed, expected,
            "case {case:?}: expected {expected:?}, got {listed:?}"
        );
    }

    // The entitlement of the other stack carries the same name and entitles nothing, so
    // the edges are keyed by the stack as well as by the entitlement's name.
    let listed = entitled_set(&emulator, case, other_stack, ENTITLEMENT).await;
    assert!(
        listed.is_empty(),
        "case {case:?}: the other stack's entitlement entitles nothing, got {listed:?}"
    );
}
