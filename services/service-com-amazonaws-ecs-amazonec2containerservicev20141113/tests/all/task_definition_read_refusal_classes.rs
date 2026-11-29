// SPDX-License-Identifier: CC0-1.0

//! Which of the two modelled 400s a task-definition READ answers, and on what.
//!
//! The rule under test, over a TABLE of inputs rather than one request:
//!
//! > A `taskDefinition` reference is judged as a PARAMETER before it is resolved: when it is
//! > an ARN whose Region segment is not the Region the request was addressed to, the request
//! > itself is what is wrong with the call, so it is refused HTTP 400
//! > `InvalidParameterException` with the sentence naming the member and the foreign segment
//! > — "Invalid task definition: Invalid Region in ARN" — whatever this endpoint's store
//! > holds; and only a reference of THIS endpoint's own Region that resolves to no revision
//! > is the missing-resource refusal, HTTP 400 `ClientException` "Unable to describe task
//! > definition.".
//!
//! That boundary is what a client branches on: `InvalidParameterException` means "you are
//! pointed at the wrong Region", `ClientException` means "register it again". Each of the two
//! halves is pinned on its own elsewhere (`crate::task_definition_reference_region_scope` for
//! the foreign-ARN refusal over every operation that resolves such a reference,
//! `crate::region_scoped_ecs_state` for what an endpoint holds of another Region's); this
//! suite pins the LINE between them for the read, across Region pairs and across what each
//! endpoint happens to hold.
//!
//! What the rows span: the Region pair the ARN and the endpoint disagree on (the pairs of
//! `crate::region_scoped_ecs_state`, five pairs across three partitions), whether the far
//! endpoint holds a revision of the SAME family and the same revision number, whether the
//! revision the foreign ARN names exists in its own Region at all, and — for the contrast
//! class — the three reference forms the member documents (a family, a `family:revision` and
//! a full ARN) naming no revision this endpoint holds.
//!
//! Every case goes through the wire front door with the SigV4 credential scope of the Region
//! it is addressed to, the same place a handler reads the Region from, so nothing here reaches
//! into the state struct.

use serde_json::json;

use crate::ecs_wire::{service, string};
use crate::region_scoped_ecs_state::{ok_in, refusal_in, register_definition_in, REGION_PAIRS};

/// The error code a reference that is an ARN of another Region earns: what is wrong is the
/// parameter the request carried.
const INVALID_PARAMETER: &str = "InvalidParameterException";

/// The whole sentence that refusal carries — fixed text, naming the member the foreign
/// identifier was supplied in and then the segment of the ARN that is not this endpoint's.
const INVALID_REGION_IN_ARN: &str = "Invalid task definition: Invalid Region in ARN";

/// The error code a well-formed reference of this endpoint's own Region that names no revision
/// earns: the identifier is one this endpoint could resolve and resolves to nothing.
const CLIENT_EXCEPTION: &str = "ClientException";

/// The whole sentence THAT refusal carries
/// (`state::TASK_DEFINITION_NOT_FOUND_MESSAGE`).
const UNABLE_TO_DESCRIBE: &str = "Unable to describe task definition.";

/// A revision number no row registers, for the rows about a reference that names no revision.
/// Asserted to differ from the revision each registration actually minted, so such a row
/// cannot quietly name a revision that exists.
const ABSENT_REVISION: &str = "999";

/// Read `reference` through `region`'s endpoint and answer the error code and message it was
/// refused with.
async fn describe_refusal(
    router: &smithy_server_runtime::MultiServiceRouter,
    region: &str,
    reference: &str,
    case: &str,
) -> (String, String) {
    refusal_in(
        router,
        region,
        "DescribeTaskDefinition",
        json!({ "taskDefinition": reference }),
        case,
    )
    .await
}

/// The same reference with its revision part replaced, so a row can name a revision that
/// exists and one that does not through the same ARN.
fn with_revision(arn: &str, revision: &str) -> String {
    let (head, _) = arn
        .rsplit_once(':')
        .expect("a task-definition ARN ends in its revision");
    format!("{head}:{revision}")
}

/// The revision number an ARN carries — read off the ARN the registration ANSWERED rather
/// than assumed, so a row naming the revision this endpoint holds names the one it minted.
fn revision_of(arn: &str) -> &str {
    arn.rsplit_once(':')
        .expect("a task-definition ARN ends in its revision")
        .1
}

/// A task-definition ARN naming another Region is refused for its Region, whatever the
/// endpoint it is presented to holds and whether or not the revision it names exists where it
/// was registered.
#[tokio::test]
async fn a_foreign_region_arn_is_refused_as_a_parameter_whatever_the_endpoint_holds() {
    let router = service();

    for (index, (home, far)) in REGION_PAIRS.into_iter().enumerate() {
        let case = format!("a revision registered in {home}, read from {far}");
        let family = format!("homeread{index}");
        let home_arn = register_definition_in(&router, home, &family, &case).await;
        // The FAR endpoint holds a revision of the SAME family and the same revision number,
        // registered against ITS own endpoint: so the far Region could resolve the family and
        // the revision this ARN names, and the refusal is about the ARN rather than about what
        // could be found.
        let far_arn = register_definition_in(&router, far, &family, &case).await;
        assert_ne!(
            home_arn, far_arn,
            "case {case:?}: each Region must mint its own ARN for the family it registered, \
             got {home_arn} from both"
        );
        assert_ne!(
            revision_of(&home_arn),
            ABSENT_REVISION,
            "case {case:?}: the revision the rows below name as held by no Region must be one \
             no registration minted, got {home_arn}"
        );

        // What the foreign ARN names varies: the revision that exists in its own Region, one
        // that exists in neither, and a family neither Region registered.
        let references = [
            ("the revision its own Region holds", home_arn.clone()),
            (
                "a revision no Region holds",
                with_revision(&home_arn, ABSENT_REVISION),
            ),

            (
                "a family no Region registered",
                home_arn.replace(&family, &format!("{family}absent")),
            ),
        ];
        for (what, reference) in references {
            let case = format!("{case}, {what}: {reference}");
            let (code, message) = describe_refusal(&router, far, &reference, &case).await;
            assert_eq!(
                (code.as_str(), message.as_str()),
                (INVALID_PARAMETER, INVALID_REGION_IN_ARN),
                "case {case:?}: expected the ARN-Region refusal, got {code} with {message:?}"
            );
        }

        // The HOME endpoint serves that same ARN: the refusal above is about the Region the
        // ARN carries and not about the ARN form.
        let body = ok_in(
            &router,
            home,
            "DescribeTaskDefinition",
            json!({ "taskDefinition": home_arn.clone() }),
            &case,
        )
        .await;
        assert_eq!(
            string(&body["taskDefinition"], "taskDefinitionArn", &case),
            home_arn,
            "case {case:?}: expected {home} to serve its own revision, got {body}"
        );
    }
}

/// A reference of the endpoint's OWN Region that resolves to no revision keeps the
/// missing-resource class, in each of the three forms the member documents.
#[tokio::test]
async fn an_own_region_reference_that_names_no_revision_keeps_the_not_found_class() {
    let router = service();

    for (index, (home, _)) in REGION_PAIRS.into_iter().enumerate() {
        let case = format!("a reference of {home}'s own that names no revision");
        let family = format!("ownread{index}");
        let arn = register_definition_in(&router, home, &family, &case).await;
        let absent_family = format!("{family}absent");
        assert_ne!(
            revision_of(&arn),
            ABSENT_REVISION,
            "case {case:?}: the revision the rows below name must be one no registration \
             minted, got {arn}"
        );

        // The three forms the member documents — "The family for the latest ACTIVE revision,
        // family and revision (family:revision) for a specific revision in the family, or full
        // Amazon Resource Name (ARN) of the task definition" — each naming something this
        // endpoint holds no revision of: a family it never registered, a revision number the
        // family never reached, and this Region's own ARN for both of those.
        let references = [
            ("a family never registered", absent_family.clone()),
            (
                "a revision the family never reached",
                format!("{family}:{ABSENT_REVISION}"),
            ),
            (
                "this Region's ARN for a revision the family never reached",
                with_revision(&arn, ABSENT_REVISION),
            ),
            (
                "this Region's ARN for a family never registered",
                arn.replace(&family, &absent_family),
            ),
        ];
        for (what, reference) in references {
            let case = format!("{case}, {what}: {reference}");
            let (code, message) = describe_refusal(&router, home, &reference, &case).await;
            assert_eq!(
                (code.as_str(), message.as_str()),
                (CLIENT_EXCEPTION, UNABLE_TO_DESCRIBE),
                "case {case:?}: expected the missing-revision refusal, got {code} with \
                 {message:?}"
            );
        }

        // And the revision the family DOES hold is served through each of the same three
        // forms, so the rows above fail on what they name and not on the form they name it in.
        for reference in [
            family.clone(),
            format!("{family}:{}", revision_of(&arn)),
            arn.clone(),
        ] {
            let case = format!("{case}, the revision {home} holds: {reference}");
            let body = ok_in(
                &router,
                home,
                "DescribeTaskDefinition",
                json!({ "taskDefinition": reference }),
                &case,
            )
            .await;
            assert_eq!(
                string(&body["taskDefinition"], "taskDefinitionArn", &case),
                arn,
                "case {case:?}: expected the revision this Region holds, got {body}"
            );
        }
    }
}
