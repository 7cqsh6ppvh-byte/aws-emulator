// SPDX-License-Identifier: CC0-1.0

//! What ONE planned stack-refactor action SAYS IT WILL DO, end to end over the awsQuery wire:
//! the `Description` the plan worked out for that action, and the tags the action assigns to
//! and removes from the resource it moves.
//!
//! **The rule every case here holds the service to: a planned action's `Description` is what
//! the plan concluded about THAT action — never the label `CreateStackRefactor` was given — and
//! a planned MOVE carries the records CloudFormation keeps of a resource's place in its stack
//! as the DESTINATION stack will keep them (`TagResources`: "assigns one or more tags to
//! specified resources"), with those same keys to be removed (`UntagResources`: "removes one or
//! more tags to specified resources") because the values the resource carries are the stack it
//! is leaving. An action on a STACK moves no resource, so it plans no tagging at all.**
//!
//! The table spans the class the rule generalises over rather than one recorded case: a
//! destination named by its name and the same destination named by its stack id, a move that
//! renames the resource inside the one stack that holds it, two moves into one stack, a
//! destination the refactor has to create (which has no id of its own yet), and a refactor
//! created with a label and one created without.

use service_com_amazonaws_cloudformation_cloudformation::state::stack_refactor_actions::action;
use smithy_server_runtime::MultiServiceRouter;

use crate::generated_templates::deploy;
use crate::harness::{call, member, router, wait_for_the_transition, xml_text};
use crate::stack_refactor_actions::wire_actions;
use crate::stack_refactors::{NO_RESOURCES, ONE_TOPIC, TOPIC_AND_BUCKET};

/// The `Description` a planned MOVE carries: what CloudFormation worked out about that one
/// action. A refactor moves the instance a stack already holds, so what the plan has to say
/// about a move is that the resource's configuration is not changed by it.
const NO_CONFIGURATION_CHANGES: &str = "No configuration changes detected.";

/// The keys CloudFormation records a resource's place in its stack under, in the order a
/// planned move reports them.
///
/// Source: `Tag$Key` — "tags owned by Amazon Web Services have the reserved prefix: `aws:`" —
/// and the records a stack keeps on every resource it provisions, which are what a resource
/// moving between stacks has reassigned.
const MANAGED_TAG_KEYS: [&str; 3] = [
    "aws:cloudformation:stack-name",
    "aws:cloudformation:logical-id",
    "aws:cloudformation:stack-id",
];

/// The final state of a stack that is to end up holding one topic under a NEW logical id, for
/// the row that renames a resource inside the stack that holds it.
const RENAMED_TOPIC: &str = r#"{"Resources":{"Renamed":{"Type":"AWS::SNS::Topic"}}}"#;

/// How a row's request spells the stack a move's destination is in.
///
/// `ResourceLocation$StackName` is "the name associated with the stack", which CloudFormation
/// takes as a stack's name or as its id — so two requests naming one stack the two ways
/// describe the same move, and the tag the destination stack assigns is its own NAME either
/// way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Spelling {
    Name,
    Id,
}

/// One move a row's request names: where the resource is now, and where it is to end up.
type PlannedMove = ((&'static str, &'static str), (&'static str, &'static str));

/// One row of the table.
struct PlanCase {
    case: &'static str,
    /// The stacks deployed before the refactor, one `(name, template)` each.
    stacks: &'static [(&'static str, &'static str)],
    /// The label the create is given, which no action may report.
    label: Option<&'static str>,
    enable_stack_creation: bool,
    /// The final state each definition submits: `(stack name, template)`.
    definitions: &'static [(&'static str, &'static str)],
    moves: &'static [PlannedMove],
    /// How the request spells the stack at the destination of every move.
    destination_spelling: Spelling,
    /// The stacks the plan has to CREATE, which hold no resource and plan no tagging.
    creates: &'static [&'static str],
}

/// The rows of the table.
fn plan_cases() -> Vec<PlanCase> {
    vec![
        PlanCase {
            case: "a destination named by its name",
            stacks: &[
                ("plan-named-source", ONE_TOPIC),
                ("plan-named-target", NO_RESOURCES),
            ],
            label: Some("a label of the caller's own"),
            enable_stack_creation: false,
            definitions: &[
                ("plan-named-source", NO_RESOURCES),
                ("plan-named-target", ONE_TOPIC),
            ],
            moves: &[(("plan-named-source", "Topic"), ("plan-named-target", "Topic"))],
            destination_spelling: Spelling::Name,
            creates: &[],
        },
        PlanCase {
            case: "the same destination named by its stack id",
            stacks: &[
                ("plan-byid-source", ONE_TOPIC),
                ("plan-byid-target", NO_RESOURCES),
            ],
            label: None,
            enable_stack_creation: false,
            definitions: &[
                ("plan-byid-source", NO_RESOURCES),
                ("plan-byid-target", ONE_TOPIC),
            ],
            moves: &[(("plan-byid-source", "Topic"), ("plan-byid-target", "Topic"))],
            destination_spelling: Spelling::Id,
            creates: &[],
        },
        PlanCase {
            case: "a resource renamed inside the stack that holds it",
            stacks: &[("plan-rename", ONE_TOPIC)],
            label: Some("rename the topic"),
            enable_stack_creation: false,
            definitions: &[("plan-rename", RENAMED_TOPIC)],
            moves: &[(("plan-rename", "Topic"), ("plan-rename", "Renamed"))],
            destination_spelling: Spelling::Name,
            creates: &[],
        },
        PlanCase {
            case: "two moves into one stack",
            stacks: &[
                ("plan-pair", TOPIC_AND_BUCKET),
                ("plan-split", NO_RESOURCES),
            ],
            label: Some("split the pair"),
            enable_stack_creation: false,
            definitions: &[
                ("plan-pair", NO_RESOURCES),
                ("plan-split", TOPIC_AND_BUCKET),
            ],
            moves: &[
                (("plan-pair", "Alpha"), ("plan-split", "Alpha")),
                (("plan-pair", "Bucket"), ("plan-split", "Bucket")),
            ],
            destination_spelling: Spelling::Name,
            creates: &[],
        },
        PlanCase {
            // "Determines if a new stack is created with the refactor": the destination does
            // not exist yet, so it has no id of its own for the plan to assign.
            case: "a destination the refactor has to create",
            stacks: &[("plan-mover", ONE_TOPIC)],
            label: None,
            enable_stack_creation: true,
            definitions: &[
                ("plan-mover", NO_RESOURCES),
                ("plan-brand-new", ONE_TOPIC),
            ],
            moves: &[(("plan-mover", "Topic"), ("plan-brand-new", "Topic"))],
            destination_spelling: Spelling::Name,
            creates: &["plan-brand-new"],
        },
    ]
}

/// The stack id the deploy of `stack_name` answered, where the row deployed that stack.
fn deployed_id(deployed: &[(&'static str, String)], stack_name: &str) -> Option<String> {
    deployed
        .iter()
        .find(|(name, _)| *name == stack_name)
        .map(|(_, stack_id)| stack_id.clone())
}

/// The stack a move's destination names, spelled as the row asks: a stack id is a value only
/// the deploy that created the stack knows, so the members are built at call time.
fn spelled(row: &PlanCase, deployed: &[(&'static str, String)], stack_name: &str) -> String {
    match row.destination_spelling {
        Spelling::Name => stack_name.to_string(),
        Spelling::Id => deployed_id(deployed, stack_name).unwrap_or_else(|| stack_name.to_string()),
    }
}

/// The form members of one `CreateStackRefactor`, in the awsQuery list spelling an SDK sends.
fn refactor_members(row: &PlanCase, deployed: &[(&'static str, String)]) -> Vec<(String, String)> {
    let mut members = vec![member(
        "EnableStackCreation",
        &row.enable_stack_creation.to_string(),
    )];
    if let Some(label) = row.label {
        members.push(member("Description", label));
    }
    for (index, (stack_name, template)) in row.definitions.iter().enumerate() {
        let at = format!("StackDefinitions.member.{}", index + 1);
        members.push(member(&format!("{at}.StackName"), stack_name));
        members.push(member(&format!("{at}.TemplateBody"), template));
    }
    for (index, (source, destination)) in row.moves.iter().enumerate() {
        let at = format!("ResourceMappings.member.{}", index + 1);
        members.push(member(&format!("{at}.Source.StackName"), source.0));
        members.push(member(&format!("{at}.Source.LogicalResourceId"), source.1));
        members.push(member(
            &format!("{at}.Destination.StackName"),
            &spelled(row, deployed, destination.0),
        ));
        members.push(member(
            &format!("{at}.Destination.LogicalResourceId"),
            destination.1,
        ));
    }
    members
}

/// Deploy a row's stacks, create its refactor and wait past the instant its creation's
/// conclusion falls due: a plan exists once the creation has concluded.
async fn plan(
    router: &MultiServiceRouter,
    row: &PlanCase,
) -> (String, Vec<(&'static str, String)>) {
    let mut deployed: Vec<(&'static str, String)> = Vec::new();
    for (stack_name, template) in row.stacks {
        deployed.push((stack_name, deploy(router, stack_name, template).await));
    }
    let (status_code, body) = call(
        router,
        "CreateStackRefactor",
        &refactor_members(row, &deployed),
    )
    .await;
    assert_eq!(
        status_code, 200,
        "case {:?}: expected CreateStackRefactor to succeed, got {status_code} {body}",
        row.case
    );
    let stack_refactor_id = xml_text(&body, "StackRefactorId")
        .unwrap_or_else(|| panic!("case {:?}: expected a StackRefactorId, got {body}", row.case));
    wait_for_the_transition().await;
    (stack_refactor_id, deployed)
}

/// Every planned action describes ITSELF, and a planned move carries the tag plan the stack it
/// moves the resource into applies to it.
#[tokio::test]
async fn a_planned_action_describes_itself_and_plans_the_destination_tags() {
    for row in plan_cases() {
        let case = row.case;
        let router = router();
        let (stack_refactor_id, deployed) = plan(&router, &row).await;

        let (status_code, body) = call(
            &router,
            "ListStackRefactorActions",
            &[member("StackRefactorId", &stack_refactor_id)],
        )
        .await;
        assert_eq!(
            status_code, 200,
            "case {case:?}: expected ListStackRefactorActions to succeed, got {status_code} \
             {body}"
        );
        let reported = wire_actions(&body);

        let moved: Vec<_> = reported
            .iter()
            .filter(|answered| answered.action.as_deref() == Some(action::MOVE))
            .collect();
        assert_eq!(
            moved.len(),
            row.moves.len(),
            "case {case:?}: expected {} move(s), got {reported:?}",
            row.moves.len()
        );

        for (index, (planned, answered)) in row.moves.iter().zip(&moved).enumerate() {
            let (_, destination) = planned;
            // What the plan worked out about THIS action...
            assert_eq!(
                answered.description.as_deref(),
                Some(NO_CONFIGURATION_CHANGES),
                "case {case:?}: expected move {index} to describe itself, got {answered:?}"
            );
            // ...which is never the label the refactor itself was created with.
            assert_ne!(
                answered.description.as_deref(),
                row.label,
                "case {case:?}: expected move {index} not to report the caller's label, got \
                 {answered:?}"
            );
            // The tags the DESTINATION stack keeps on the resource once it holds it: that
            // stack's own name whichever spelling the request used for it, the logical id the
            // resource arrives under, and that stack's id where it has one yet.
            let mut planned_tags: Vec<(String, String)> = vec![
                (MANAGED_TAG_KEYS[0].to_string(), destination.0.to_string()),
                (MANAGED_TAG_KEYS[1].to_string(), destination.1.to_string()),
            ];
            if let Some(stack_id) = deployed_id(&deployed, destination.0) {
                planned_tags.push((MANAGED_TAG_KEYS[2].to_string(), stack_id));
            }
            assert_eq!(
                answered.tag_resources, planned_tags,
                "case {case:?}: expected move {index} to assign the destination stack's own \
                 records, got {answered:?}"
            );
            // Every one of those keys is removed, because the values the resource carries are
            // the stack it is leaving.
            assert_eq!(
                answered.untag_resources,
                MANAGED_TAG_KEYS.map(str::to_string).to_vec(),
                "case {case:?}: expected move {index} to remove the source stack's own \
                 records, got {answered:?}"
            );
        }

        // An action on a stack moves no resource: it plans no tagging, and the plan says
        // nothing about a resource's configuration for it.
        let created: Vec<_> = reported
            .iter()
            .filter(|answered| answered.action.as_deref() == Some(action::CREATE))
            .collect();
        assert_eq!(
            created.len(),
            row.creates.len(),
            "case {case:?}: expected {} stack(s) to be created, got {reported:?}",
            row.creates.len()
        );
        for answered in &created {
            assert_eq!(
                (
                    answered.description.as_deref(),
                    answered.tag_resources.as_slice(),
                    answered.untag_resources.as_slice()
                ),
                (None, [].as_slice(), [].as_slice()),
                "case {case:?}: expected a stack action to plan no tagging, got {answered:?}"
            );
        }
    }
}
