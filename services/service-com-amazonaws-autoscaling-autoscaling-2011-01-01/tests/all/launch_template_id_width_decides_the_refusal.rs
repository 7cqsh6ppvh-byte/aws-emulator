// SPDX-License-Identifier: CC0-1.0

//! WHICH of the two refusals a `LaunchTemplateId` that resolves to no launch template earns,
//! swept over the one dimension that decides it: the WIDTH the value is printed at.
//!
//! RULE under test: the service that OWNS launch templates screens the member against its own
//! mint before anything is looked up, and it has an identifier to screen only where the value
//! is printed as that mint prints an id — a prefix, a `-` and an identifier of one of the two
//! widths that service prints (8 or 17 characters). A value printed at one of those widths
//! whose identifier its mint never issued is reported as a value it cannot READ (`Malformed
//! launch template Id: <id>`); a value printed at any other width carries no identifier of
//! that mint, so nothing is screened and the reference is resolved by LOOKING THE VALUE UP,
//! which reports it as a template that does not exist (`The specified launch template, with
//! template ID <id>, does not exist.`). Amazon EC2 Auto Scaling resolves a group's reference
//! through that service, so a caller configuring a group is answered that service's own
//! sentence for whichever verdict the value earns.
//!
//! Both verdicts arrive under HTTP 400 and this service's one client-error code,
//! `ValidationError`, so the MESSAGE is the whole of what tells the caller which rule it broke:
//! an id to stop referencing, because no mint of it ever produced such a value, versus a
//! template to re-create.
//!
//! SOURCE of the two widths: the published id forms of the service that owns launch templates —
//! `<prefix>-` followed by 8 or 17 digits, as the patterns the model does publish for its id
//! kinds read (`^vpc-([0-9a-f]{8}|[0-9a-f]{17})$`;
//! `smithy_query(query="shape",shape="LaunchTemplateId")` is a bare string).
//!
//! The rows sweep the width from one digit to one past the long form, so every row differs from
//! its neighbours only in how wide the identifier is printed — the two published widths among
//! them — and the sweep is closed by the id the mint really issued, which resolves and is
//! launched from.
//!
//! Auto Scaling and Amazon EC2 are mounted on ONE engine and driven over their own wire
//! protocols — awsQuery and ec2Query — so the template the served row resolves against is one a
//! client created.

use crate::support::{
    borrowed, create_launch_template, emulator, group_exists, p, query,
    reported_launch_template_id, seed_subnets, tag_value, xml_unescape,
};

/// The code this service answers every client error under.
const VALIDATION_ERROR: &str = "ValidationError";

/// The prefix the owning service mints a launch template id under.
const PREFIX: &str = "lt-";

/// The two widths that service prints an identifier at.
const SHORT_WIDTH: usize = 8;
const LONG_WIDTH: usize = 17;

/// The widths the sweep states, from one digit to one past the long form.
const SWEPT_WIDTHS: &[usize] = &[1, 2, 3, 7, 8, 9, 16, 17, 18];

/// The hexadecimal digits every swept identifier is built from, cycled to the width the row
/// states.
const SWEPT_DIGITS: &str = "123456789abcdef12";

/// The group the suite creates its rows under, and the one every row's update drives.
const GROUP: &str = "lt-width-sweep";

/// The launch template the account holds, which the group under test launches from.
const HELD_TEMPLATE_NAME: &str = "lt-width-sweep-held";

/// An identifier of `width` hexadecimal digits that no mint of the owning service can have
/// reached: the digits are taken from [`SWEPT_DIGITS`], whose leading digit is above zero —
/// the long printed form carries a spare bit, so every identifier that mint prints at that
/// width reads `0…` — and which is never the all-zero placeholder.
fn id_of_width(width: usize) -> String {
    let digits: String = SWEPT_DIGITS.chars().cycle().take(width).collect();
    format!("{PREFIX}{digits}")
}

/// The sentence AWS answers a value printed at one of the owning service's own id widths whose
/// identifier its mint never issued with: fixed text and the one value the request stated.
fn unreadable_message(id: &str) -> String {
    format!("Malformed launch template Id: {id}")
}

/// The sentence AWS answers a reference that resolves to no launch template with.
fn absent_message(id: &str) -> String {
    format!("The specified launch template, with template ID {id}, does not exist.")
}

/// The parameters of a create: `name`, placed in `subnet`, launching from the template `id`
/// names.
fn create_params(name: &str, subnet: &str, id: &str) -> Vec<(String, String)> {
    vec![
        p("AutoScalingGroupName", name),
        p("MinSize", "0"),
        p("MaxSize", "2"),
        p("DesiredCapacity", "0"),
        p("VPCZoneIdentifier", subnet),
        p("LaunchTemplate.LaunchTemplateId", id),
        p("LaunchTemplate.Version", "$Latest"),
    ]
}

/// Assert one refusal: HTTP 400 under [`VALIDATION_ERROR`], carrying exactly `expected`.
fn assert_refused(case: &str, operation: &str, status: u16, body: &str, expected: &str) {
    assert_eq!(
        status, 400,
        "case {case:?}/{operation}: expected HTTP 400, got {status}: {body}"
    );
    let code = tag_value(body, "Code");
    assert_eq!(
        code, VALIDATION_ERROR,
        "case {case:?}/{operation}: expected the {VALIDATION_ERROR} code, got {code:?} in {body}"
    );
    let answered = xml_unescape(&tag_value(body, "Message"));
    assert_eq!(
        answered, expected,
        "case {case:?}/{operation}: expected the message {expected:?}, got {answered:?}"
    );
}

#[tokio::test]
async fn the_width_an_unresolvable_launch_template_id_is_printed_at_decides_its_sentence() {
    let (router, engine) = emulator();
    let subnet = seed_subnets(&engine, 1)
        .first()
        .map(|subnet| subnet.id.clone())
        .expect("one subnet is seeded into the account's own Amazon EC2 store");
    let (held_id, _latest_version) = create_launch_template(&router, HELD_TEMPLATE_NAME).await;

    // The group every update row drives, created from the template the account holds.
    let params = create_params(GROUP, &subnet, &held_id);
    let (status, body) = query(&router, "CreateAutoScalingGroup", &borrowed(&params)).await;
    assert_eq!(
        status, 200,
        "the group every update row drives must be created, got {status}: {body}"
    );

    for width in SWEPT_WIDTHS {
        let id = id_of_width(*width);
        let case = format!("an identifier of {width} hexadecimal digits");
        // Only the two widths the owning service prints an identifier at reach its mint
        // screen; every other width is looked up as the caller wrote it.
        let expected = if matches!(*width, SHORT_WIDTH | LONG_WIDTH) {
            unreadable_message(&id)
        } else {
            absent_message(&id)
        };

        let created_name = format!("{GROUP}-{width}");
        let params = create_params(&created_name, &subnet, &id);
        let (status, body) = query(&router, "CreateAutoScalingGroup", &borrowed(&params)).await;
        assert_refused(&case, "CreateAutoScalingGroup", status, &body, &expected);

        let (status, body) = query(
            &router,
            "UpdateAutoScalingGroup",
            &[
                ("AutoScalingGroupName", GROUP),
                ("LaunchTemplate.LaunchTemplateId", id.as_str()),
            ],
        )
        .await;
        assert_refused(&case, "UpdateAutoScalingGroup", status, &body, &expected);

        // Neither refusal stored anything: no group holds the name the create stated, and the
        // group the update named still launches from the template it resolved.
        assert!(
            !group_exists(&router, &created_name).await,
            "case {case:?}: the refused create must leave no group under {created_name:?}"
        );
        let reported = reported_launch_template_id(&router, GROUP).await;
        assert_eq!(
            reported, held_id,
            "case {case:?}: the refused update must leave the group on the template it \
             resolved, got {reported:?}"
        );
    }

    // The other end of the sweep: the id the mint really issued, printed at the long width,
    // resolves and the group created from it reports it back.
    let case = "the identifier the mint issued, whose template the account holds";
    let served_name = format!("{GROUP}-served");
    let params = create_params(&served_name, &subnet, &held_id);
    let (status, body) = query(&router, "CreateAutoScalingGroup", &borrowed(&params)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: an id the owning service resolves must be served, got {status}: {body}"
    );
    let reported = reported_launch_template_id(&router, &served_name).await;
    assert_eq!(
        reported, held_id,
        "case {case:?}: the created group must launch from the template its reference named, \
         got {reported:?}"
    );
}
