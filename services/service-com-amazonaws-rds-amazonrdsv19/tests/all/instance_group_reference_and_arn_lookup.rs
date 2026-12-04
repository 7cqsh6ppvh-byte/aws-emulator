// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the REFERENCES a DB instance call resolves: the groups
//! `ModifyDBInstance` attaches, and the identifier `DescribeDBInstances` reads an instance by.
//!
//! Two rules are under test.
//!
//! * Every group a modification names has to exist before the modification is accepted. The
//!   model declares both faults for this operation (`smithy_query(query="operation",
//!   operation="ModifyDBInstance")`: `DBParameterGroupNotFoundFault`, `errorKind` client,
//!   `httpError` 404, `awsQueryError` code `DBParameterGroupNotFound`; and
//!   `OptionGroupNotFoundFault`, client, 404, code `OptionGroupNotFoundFault`), so a name that
//!   resolves to no group is refused with that fault — "DBParameterGroup not found: `<name>`"
//!   and "Specified OptionGroupName: `<name>` not found." — and the instance keeps the groups
//!   it had. A reference the service cannot resolve must never be attached: a later read would
//!   report a group nothing created.
//! * `DescribeDBInstancesMessage$DBInstanceIdentifier` is "The user-supplied instance
//!   identifier or the Amazon Resource Name (ARN) of the DB instance … This parameter isn't
//!   case-sensitive", so either form of an instance this Region holds returns that one
//!   instance, and `DBInstanceNotFoundFault` is for an identifier that matches none.
//!
//! The rows span what each rule generalises over: for the groups, which member names the
//! missing group and the shapes a name can take (plain, digit-bearing, mixed case), against
//! the groups that DO resolve (one the account created and the default group RDS provides);
//! for the identifier, the forms that address one instance (as created, in another case, its
//! own ARN, that ARN with the identifier in another case) and the ones that address none (an
//! identifier nothing created, an ARN of another Region, an ARN naming another instance).
//!
//! Every call goes over the wire through the one mounting helper this test target has, and
//! every assertion reads the XML the emulator answered with. Nothing here waits on the clock:
//! a transition this service owes is waited out by polling a REPORTING call through
//! `crate::lifecycle_poll_loops::poll_until`, so what ends a wait is the CONDITION.

use smithy_server_runtime::MultiServiceRouter;

use crate::db_instances::{
    call, call_in, emulator, expect_error, expect_ok, subtrees, text, texts, the_instance, REGION,
};
use crate::lifecycle_poll_loops::{poll_until, read_instance};

/// The engine every instance below runs, and the class it runs on: the subject here is the
/// references a call resolves, which neither of them changes.
const ENGINE: &str = "mysql";
const CLASS: &str = "db.t3.micro";

/// The account id every generated emulator presents, which the instance ARNs below are read
/// against.
const ACCOUNT: &str = "000000000000";

/// A second Region of the partition, for the row whose ARN names a Region this request is not
/// signed for: Amazon RDS is regional, so an ARN of one Region addresses nothing in another.
const OTHER_REGION: &str = "us-east-1";

/// `arn:aws:rds:<region>:<account>:db:<identifier>`, the ARN form a DB instance publishes as
/// `DBInstance$DBInstanceArn`.
fn instance_arn(region: &str, identifier: &str) -> String {
    format!("arn:aws:rds:{region}:{ACCOUNT}:db:{identifier}")
}

/// Create an instance and poll a REPORTING call until it reports `available`, which is the
/// state a modification is accepted in; answer the settled `<DBInstance>`.
async fn available_instance(
    router: &MultiServiceRouter,
    case: &str,
    identifier: &str,
) -> String {
    expect_ok(
        case,
        call(
            router,
            "CreateDBInstance",
            &[
                ("DBInstanceIdentifier", identifier),
                ("Engine", ENGINE),
                ("DBInstanceClass", CLASS),
            ],
        )
        .await,
    );
    let (body, _polls) = poll_until(
        case,
        &format!("{identifier} reaching available"),
        || read_instance(router, identifier),
        |status, body| {
            status == 200 && text(&the_instance(case, body), "DBInstanceStatus") == "available"
        },
    )
    .await;
    the_instance(case, &body)
}

/// The `(DBParameterGroupName, ParameterApplyStatus)` of every DB parameter group an instance
/// envelope reports, and the one `OptionGroupName` it runs under.
fn groups_of(instance: &str) -> (Vec<(String, String)>, Vec<String>) {
    let parameter_groups = subtrees(instance, "DBParameterGroup")
        .iter()
        .map(|group| {
            (
                text(group, "DBParameterGroupName"),
                text(group, "ParameterApplyStatus"),
            )
        })
        .collect();
    let option_groups = subtrees(instance, "OptionGroupMembership")
        .iter()
        .map(|membership| text(membership, "OptionGroupName"))
        .collect();
    (parameter_groups, option_groups)
}

/// Which member of the modification names a group that does not exist.
#[derive(Debug, Clone, Copy)]
enum Named {
    /// `DBParameterGroupName`.
    ParameterGroup,
    /// `OptionGroupName`.
    OptionGroup,
}

impl Named {
    /// The request member this row sets.
    fn member(self) -> &'static str {
        match self {
            Self::ParameterGroup => "DBParameterGroupName",
            Self::OptionGroup => "OptionGroupName",
        }
    }

    /// The wire error `<Code>` the model binds this member's not-found fault to.
    fn code(self) -> &'static str {
        match self {
            Self::ParameterGroup => "DBParameterGroupNotFound",
            Self::OptionGroup => "OptionGroupNotFoundFault",
        }
    }

    /// How Amazon RDS words that fault for `named`.
    fn message(self, named: &str) -> String {
        match self {
            Self::ParameterGroup => format!("DBParameterGroup not found: {named}"),
            Self::OptionGroup => format!("Specified OptionGroupName: {named} not found."),
        }
    }
}

/// One row of the missing-group table.
struct MissingGroupRow {
    case: &'static str,
    named: Named,
    /// The group name the modification asks for, which nothing created.
    group: &'static str,
}

/// RULE: a modification naming a group that does not exist is refused with that group's
/// modelled not-found fault, and the instance keeps the groups it had.
#[tokio::test]
async fn a_modification_naming_a_group_that_does_not_exist_is_refused() {
    let router = emulator();
    let identifier = "emu-grpref-instance";
    let created = available_instance(&router, "the instance under modification", identifier).await;
    let (parameter_groups, option_groups) = groups_of(&created);
    assert!(
        !parameter_groups.is_empty() && !option_groups.is_empty(),
        "the instance must come up in the groups RDS provides, got {parameter_groups:?} and \
         {option_groups:?}"
    );

    // The rows span the member that names the missing group and the shapes such a name takes.
    let rows: &[MissingGroupRow] = &[
        MissingGroupRow {
            case: "a parameter group nothing created",
            named: Named::ParameterGroup,
            group: "emu-grpref-no-such-pg",
        },
        MissingGroupRow {
            case: "a parameter group whose name carries digits",
            named: Named::ParameterGroup,
            group: "emu-grpref-pg-9000",
        },
        MissingGroupRow {
            case: "a parameter group named in mixed case",
            named: Named::ParameterGroup,
            group: "Emu-GrpRef-No-Such-PG",
        },
        MissingGroupRow {
            case: "an option group nothing created",
            named: Named::OptionGroup,
            group: "emu-grpref-no-such-og",
        },
        MissingGroupRow {
            case: "an option group whose name carries digits",
            named: Named::OptionGroup,
            group: "emu-grpref-og-9000",
        },
        MissingGroupRow {
            case: "an option group named in mixed case",
            named: Named::OptionGroup,
            group: "Emu-GrpRef-No-Such-OG",
        },
    ];
    for row in rows {
        let refused = expect_error(
            row.case,
            call(
                &router,
                "ModifyDBInstance",
                &[
                    ("DBInstanceIdentifier", identifier),
                    (row.named.member(), row.group),
                    ("ApplyImmediately", "true"),
                ],
            )
            .await,
            404,
            row.named.code(),
        );
        let message = text(&refused, "Message");
        let expected = row.named.message(row.group);
        assert_eq!(
            message, expected,
            "case {:?}: expected {expected:?}, got {message:?}",
            row.case
        );
        // Nothing was written: the instance still runs under the groups it came up in, and is
        // not reported as modifying a reference nothing could resolve.
        let read_back = the_instance(
            row.case,
            &expect_ok(row.case, read_instance(&router, identifier).await),
        );
        assert_eq!(
            groups_of(&read_back),
            (parameter_groups.clone(), option_groups.clone()),
            "case {:?}: the refused modification must leave the instance's groups alone, got \
             {read_back}",
            row.case
        );
        assert_eq!(
            text(&read_back, "DBInstanceStatus"),
            "available",
            "case {:?}: a refused modification does not move the instance's status: \
             {read_back}",
            row.case
        );
    }

    // The contrast: a group that DOES resolve is attached. Both kinds are rows — one the
    // account created, and the default group RDS provides for the engine version, which no
    // request creates.
    let default_parameter_group = parameter_groups[0].0.clone();
    let family = default_parameter_group
        .strip_prefix("default.")
        .expect("the default group RDS provides is named for its family")
        .to_string();
    let own_parameter_group = "emu-grpref-own-pg";
    expect_ok(
        "create a parameter group of the instance's own family",
        call(
            &router,
            "CreateDBParameterGroup",
            &[
                ("DBParameterGroupName", own_parameter_group),
                ("DBParameterGroupFamily", family.as_str()),
                ("Description", "the group the modification attaches"),
            ],
        )
        .await,
    );
    for (case, named) in [
        ("a parameter group the account created", own_parameter_group),
        (
            "the default parameter group RDS provides",
            default_parameter_group.as_str(),
        ),
    ] {
        let modified = expect_ok(
            case,
            call(
                &router,
                "ModifyDBInstance",
                &[
                    ("DBInstanceIdentifier", identifier),
                    ("DBParameterGroupName", named),
                    ("ApplyImmediately", "true"),
                ],
            )
            .await,
        );
        let reported: Vec<String> = groups_of(&the_instance(case, &modified))
            .0
            .into_iter()
            .map(|(name, _)| name)
            .collect();
        assert_eq!(
            reported,
            vec![named.to_string()],
            "case {case:?}: a group that resolves is the one the instance reports, got \
             {reported:?}"
        );
    }
}

/// One row of the identifier-form table.
struct IdentifierRow {
    case: &'static str,
    /// Whether `DescribeDBInstances` must answer with the instance.
    resolves: bool,
}

/// RULE: `DescribeDBInstances` reads an instance by its identifier or by its own ARN, in
/// either case, and refuses only an identifier that matches no instance of the Region.
#[tokio::test]
async fn describe_db_instances_reads_an_instance_by_identifier_or_by_its_own_arn() {
    let router = emulator();
    let identifier = "emu-arnread-instance";
    let created = available_instance(&router, "the instance read back", identifier).await;
    let published_arn = text(&created, "DBInstanceArn");
    assert_eq!(
        published_arn,
        instance_arn(REGION, identifier),
        "the instance must publish the ARN this test reads it by, got {published_arn:?}"
    );
    // A second instance, so an ARN naming another instance is a row that must not resolve to
    // this one.
    let other = "emu-arnread-other";
    available_instance(&router, "the other instance", other).await;

    // Each row is a value for `DBInstanceIdentifier` and whether it addresses the instance.
    let rows: Vec<(IdentifierRow, String)> = vec![
        (
            IdentifierRow {
                case: "the identifier as created",
                resolves: true,
            },
            identifier.to_string(),
        ),
        (
            IdentifierRow {
                case: "the identifier in upper case",
                resolves: true,
            },
            identifier.to_ascii_uppercase(),
        ),
        (
            IdentifierRow {
                case: "the ARN the instance published",
                resolves: true,
            },
            published_arn.clone(),
        ),
        (
            IdentifierRow {
                case: "that ARN with the identifier in upper case",
                resolves: true,
            },
            instance_arn(REGION, &identifier.to_ascii_uppercase()),
        ),
        (
            IdentifierRow {
                case: "an identifier nothing created",
                resolves: false,
            },
            "emu-arnread-never-created".to_string(),
        ),
        (
            IdentifierRow {
                case: "an ARN of another Region",
                resolves: false,
            },
            instance_arn(OTHER_REGION, identifier),
        ),
    ];
    for (row, value) in &rows {
        let answered = call(
            &router,
            "DescribeDBInstances",
            &[("DBInstanceIdentifier", value.as_str())],
        )
        .await;
        if !row.resolves {
            expect_error(row.case, answered, 404, "DBInstanceNotFound");
            continue;
        }
        let body = expect_ok(row.case, answered);
        let reported = texts(&body, "DBInstanceIdentifier");
        assert_eq!(
            reported,
            vec![identifier.to_string()],
            "case {:?}: expected only {identifier:?}, got {reported:?}",
            row.case
        );
    }

    // And the ARN of the OTHER instance addresses that one, so the ARN is resolved to the
    // instance it names rather than to whichever one a read happens to hold.
    let body = expect_ok(
        "the other instance's own ARN",
        call(
            &router,
            "DescribeDBInstances",
            &[("DBInstanceIdentifier", instance_arn(REGION, other).as_str())],
        )
        .await,
    );
    let reported = texts(&body, "DBInstanceIdentifier");
    assert_eq!(
        reported,
        vec![other.to_string()],
        "an ARN addresses the instance it names, got {reported:?}"
    );

    // The ARN resolves in the Region it names and nowhere else: the same ARN read from a
    // request signed for another Region holds no instance.
    let elsewhere = call_in(
        &router,
        OTHER_REGION,
        "DescribeDBInstances",
        &[("DBInstanceIdentifier", published_arn.as_str())],
    )
    .await;
    expect_error(
        "the instance's ARN read from another Region",
        elsewhere,
        404,
        "DBInstanceNotFound",
    );
}
