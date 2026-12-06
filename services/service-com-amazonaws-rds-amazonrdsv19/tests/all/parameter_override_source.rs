// SPDX-License-Identifier: CC0-1.0

//! WHO a parameter group's value came from: what `Parameter$Source` reports for a parameter a
//! modification has set.
//!
//! RULE: a parameter group is a delta over the values its family publishes, and `Parameter$Source`
//! is "the source of the parameter value" out of the closed list its own documentation publishes
//! ("Valid Values: engine-default | system | user"). So a modification the service ACCEPTED is
//! recorded against the group and read back as the customer's own: `DescribeDBClusterParameters`
//! and `DescribeDBParameters` report that parameter with `Source` `user`, its `ParameterValue` the
//! submitted value and its `ApplyMethod` the one the request asked for — whichever apply method
//! that was, and including a value that happens to be the very value the engine publishes as that
//! parameter's default, because what decides the source is who set the value and not what the
//! value is. A parameter nobody has set keeps reporting under the source its published value comes
//! from (`engine-default`), and a report narrowed to the customer's source carries only the
//! parameters a modification wrote.
//!
//! The rows differ along what the rule generalises over: both parameter-group levels of this one
//! front door (`ModifyDBClusterParameterGroup` / `ModifyDBParameterGroup`, each read back through
//! its own describe), several engine vocabularies at each level, the apply method asked for
//! (`pending-reboot`, and `immediate` for a parameter the engine applies dynamically), the data
//! type of the parameter (a boolean switch and a parameter of another type), and — the axis the
//! rule turns on — whether the submitted value EQUALS the value the family publishes as that
//! parameter's default or differs from it. Every expected value is read from the family's own
//! published catalog rather than written out, so no row can pass on a value baked into the test.

use service_com_amazonaws_rds_amazonrdsv19::state::{
    family_parameters, published_cluster_parameters, published_db_parameters,
    published_spec_for_family, ClusterParameterSpec, APPLY_METHOD_IMMEDIATE,
    APPLY_METHOD_PENDING_REBOOT, APPLY_TYPE_DYNAMIC, DATA_TYPE_BOOLEAN,
    PARAMETER_SOURCE_ENGINE_DEFAULT, PARAMETER_SOURCE_USER,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::db_instances::{call, emulator, expect_ok, optional_text, subtrees, text};

/// Which parameter-group level a row drives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Level {
    /// A DB CLUSTER parameter group.
    Cluster,
    /// A DB (instance) parameter group.
    Instance,
}

impl Level {
    /// The create, modify and describe operations of this level, and the member every one of them
    /// names the group by.
    fn operations(self) -> (&'static str, &'static str, &'static str, &'static str) {
        match self {
            Level::Cluster => (
                "CreateDBClusterParameterGroup",
                "ModifyDBClusterParameterGroup",
                "DescribeDBClusterParameters",
                "DBClusterParameterGroupName",
            ),
            Level::Instance => (
                "CreateDBParameterGroup",
                "ModifyDBParameterGroup",
                "DescribeDBParameters",
                "DBParameterGroupName",
            ),
        }
    }

    /// The catalog this level publishes for `family`.
    fn catalog(self, family: &str) -> Option<&'static [ClusterParameterSpec]> {
        match self {
            Level::Cluster => published_cluster_parameters(family),
            Level::Instance => published_db_parameters(family),
        }
    }
}

/// The parameters of `family` at `level` a caller may set, as that family publishes them: a
/// parameter the engine protects is refused before its value is read at all, which is its own
/// rule.
fn modifiable(level: Level, family: &str) -> Vec<ClusterParameterSpec> {
    let Some(catalog) = level.catalog(family) else {
        return Vec::new();
    };
    family_parameters(family, catalog)
        .into_iter()
        // A parameter whose own published domain does not admit its published default could not
        // be set to that default at all, so the rows are drawn from the ones that can.
        .filter(|spec| spec.is_modifiable && !spec.default_value.is_empty())
        .map(|spec| published_spec_for_family(family, spec))
        .filter(|spec| spec.admits(spec.default_value))
        .collect()
}

/// The rows: both levels, over engine vocabularies this front door publishes a catalog for.
const ROWS: [(&str, Level, &str); 6] = [
    ("an Aurora PostgreSQL cluster family", Level::Cluster, "aurora-postgresql16"),
    ("an Aurora MySQL cluster family", Level::Cluster, "aurora-mysql8.0"),
    ("an Amazon Neptune cluster family", Level::Cluster, "neptune1.4"),
    ("an RDS for PostgreSQL instance family", Level::Instance, "postgres17"),
    ("an RDS for MySQL instance family", Level::Instance, "mysql8.0"),
    ("an RDS for MariaDB instance family", Level::Instance, "mariadb10.11"),
];

/// Create a parameter group of `family` at `level`, answering the name the store keys it under
/// (every group name "is stored as a lowercase string").
async fn create_group(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    level: Level,
    family: &str,
) -> String {
    let (create, _, _, member) = level.operations();
    expect_ok(
        case,
        call(
            router,
            create,
            &[
                (member, name),
                ("DBParameterGroupFamily", family),
                ("Description", "a parameter source probe"),
            ],
        )
        .await,
    );
    name.to_ascii_lowercase()
}

/// Set one parameter on `group` at `level`, with the apply method the row asks for.
async fn modify(
    router: &MultiServiceRouter,
    level: Level,
    group: &str,
    name: &str,
    value: &str,
    apply_method: &str,
) -> (u16, String) {
    let (_, modify, _, member) = level.operations();
    call(
        router,
        modify,
        &[
            (member, group),
            ("Parameters.Parameter.1.ParameterName", name),
            ("Parameters.Parameter.1.ParameterValue", value),
            ("Parameters.Parameter.1.ApplyMethod", apply_method),
        ],
    )
    .await
}

/// One parameter as a report carries it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Reported {
    value: String,
    source: String,
    apply_method: Option<String>,
}

/// The parameter `name` as the report of `group` at `level` carries it, read WITHOUT a `Source` so
/// the report is the whole detailed list and the source each parameter is reported under is the
/// one the group decided. Paged to the end, since a family's list is longer than one page.
async fn reported(
    router: &MultiServiceRouter,
    level: Level,
    group: &str,
    name: &str,
) -> Option<Reported> {
    let (_, _, describe, member) = level.operations();
    let mut marker: Option<String> = None;
    // The longest catalog this service publishes is well inside twelve pages of 100; the loop is
    // bounded so a marker that never clears cannot hang the test.
    for _ in 0..12 {
        let mut params: Vec<(&str, String)> = vec![
            (member, group.to_string()),
            ("MaxRecords", "100".to_string()),
        ];
        if let Some(marker) = &marker {
            params.push(("Marker", marker.clone()));
        }
        let page = expect_ok(name, call(router, describe, &params).await);
        let found = subtrees(&page, "Parameter")
            .into_iter()
            .find(|parameter| text(parameter, "ParameterName") == name)
            .map(|parameter| Reported {
                value: text(&parameter, "ParameterValue"),
                source: text(&parameter, "Source"),
                apply_method: optional_text(&parameter, "ApplyMethod"),
            });
        if found.is_some() {
            return found;
        }
        marker = optional_text(&page, "Marker");
        marker.as_ref()?;
    }
    panic!("the parameter report of {group} never finished paging");
}

/// The names the report of `group` narrowed to the CUSTOMER's source carries.
async fn customer_sourced(router: &MultiServiceRouter, level: Level, group: &str) -> Vec<String> {
    let (_, _, describe, member) = level.operations();
    let body = expect_ok(
        group,
        call(
            router,
            describe,
            &[
                (member, group),
                ("Source", PARAMETER_SOURCE_USER),
            ],
        )
        .await,
    );
    subtrees(&body, "Parameter")
        .into_iter()
        .map(|parameter| text(&parameter, "ParameterName"))
        .collect()
}

/// RULE: an accepted modification is recorded against the group and read back with `Source`
/// `user`, the submitted value and the apply method asked for — the value that repeats the
/// family's published default included.
#[tokio::test]
async fn an_accepted_parameter_value_is_reported_as_the_customers_own() {
    let router = emulator();

    for (index, (case, level, family)) in ROWS.into_iter().enumerate() {
        let published = modifiable(level, family);
        // A boolean switch and a parameter of another type, so the rule is asserted beyond one
        // data type.
        let boolean = published
            .iter()
            .find(|spec| spec.data_type == DATA_TYPE_BOOLEAN)
            .cloned();
        let other_type = published
            .iter()
            .find(|spec| spec.data_type != DATA_TYPE_BOOLEAN)
            .cloned();
        let specs: Vec<ClusterParameterSpec> =
            boolean.into_iter().chain(other_type).collect();
        assert!(
            !specs.is_empty(),
            "case {case:?}: expected {family} to publish a modifiable parameter with a default"
        );

        let group = create_group(
            &router,
            case,
            &format!("emu-param-source-{index}"),
            level,
            family,
        )
        .await;

        // The parameter no row ever sets, which the control below reads: the first published
        // parameter that is not one of the ones this row modifies.
        let untouched = published
            .iter()
            .find(|spec| !specs.iter().any(|set| set.name == spec.name))
            .cloned();

        for spec in &specs {
            // The apply methods a change to this parameter may take: the reboot always, and the
            // immediate one where the engine applies the parameter dynamically ("you can use the
            // immediate value with dynamic parameters only").
            let mut methods: Vec<&str> = vec![APPLY_METHOD_PENDING_REBOOT];
            if spec.apply_type == APPLY_TYPE_DYNAMIC {
                methods.push(APPLY_METHOD_IMMEDIATE);
            }
            // The values this row submits: the family's own published default — the case the
            // rule turns on, since the value in force does not change — and, where the
            // parameter publishes a value list, one of the other values it admits.
            let mut values: Vec<String> = vec![spec.default_value.to_string()];
            if let Some(other) = spec
                .allowed_values
                .split(',')
                .map(str::trim)
                .filter(|value| !value.is_empty() && !value.contains('-'))
                .find(|value| *value != spec.default_value)
            {
                values.push(other.to_string());
            }

            for apply_method in &methods {
                for value in &values {
                    let case = format!(
                        "{case}: {family} {} = {value:?} ({apply_method})",
                        spec.name
                    );
                    expect_ok(
                        &case,
                        modify(&router, level, &group, spec.name, value, apply_method).await,
                    );
                    let read_back = reported(&router, level, &group, spec.name).await;
                    let expected = Reported {
                        value: value.clone(),
                        source: PARAMETER_SOURCE_USER.to_string(),
                        apply_method: Some((*apply_method).to_string()),
                    };
                    assert_eq!(
                        read_back.as_ref(),
                        Some(&expected),
                        "case {case:?}: expected the group to report the accepted value as the \
                         customer's own, got {read_back:?}"
                    );
                    // …and the report narrowed to the customer's source carries it, which is
                    // how a client lists the overrides a group holds.
                    let own = customer_sourced(&router, level, &group).await;
                    assert!(
                        own.contains(&spec.name.to_string()),
                        "case {case:?}: expected the customer-sourced report to carry {}, got \
                         {own:?}",
                        spec.name
                    );
                }
            }
        }

        // The control: a parameter nobody set still reports under the source its published value
        // comes from, and the customer-sourced report carries exactly the parameters this row
        // set — so `user` is a statement about who set the value and not about the report.
        if let Some(spec) = &untouched {
            let case = format!("{case}: {family} {} (untouched)", spec.name);
            let read_back = reported(&router, level, &group, spec.name).await;
            let Some(row) = read_back else {
                panic!("case {case:?}: expected the group's report to carry {}", spec.name);
            };
            assert_eq!(
                (row.source.as_str(), row.value.as_str()),
                (PARAMETER_SOURCE_ENGINE_DEFAULT, spec.default_value),
                "case {case:?}: expected a parameter nobody set to keep its published source \
                 and value, got {row:?}"
            );
        }
        let mut own = customer_sourced(&router, level, &group).await;
        own.sort();
        let mut set: Vec<String> = specs.iter().map(|spec| spec.name.to_string()).collect();
        set.sort();
        assert_eq!(
            own, set,
            "case {case:?}: expected the customer-sourced report to carry exactly the \
             parameters this group set"
        );
    }
}
