// SPDX-License-Identifier: CC0-1.0

//! The SEQUENCE a report enumerates the scanned components in, driven end-to-end over the
//! same router the emulator serves with.
//!
//! RULE: every per-component list of one report is sequenced by the component's position in
//! the walk of the submitted document — the order the report's own `components[]` are in and
//! the position each assigned ref spells — so one response enumerates the components in ONE
//! sequence, whatever the number of components, their nesting, which advisory each carries
//! and how the advisory ids themselves sort.
//!
//! The rows differ along what the rule generalises over: how many components the document
//! carries (ten, twelve, twenty-one), where the vulnerable ones sit (first, last, straddling
//! the tenth), how deep they sit (top level, and below two assemblies), how many advisories
//! the report carries, and whether two components share one advisory. Every row carries at
//! least ten components, because that is where the position a ref spells stops agreeing with
//! the ref read as a string.
//!
//! Every coordinate and every expected advisory comes from `src/state.rs::seed_vulnerability_db`.

use serde_json::{json, Value};
use std::collections::BTreeMap;

use super::scan_sbom::{bom, component, emulator, post_scan};

/// One component of a case: its coordinate, and the advisory a scan of it must report — or
/// `None` for a coordinate the seeded advisory data holds no rule for, which the scan draws
/// no conclusion about and reports as a `messages[]` entry.
struct Node {
    name: String,
    version: String,
    purl: String,
    cve: Option<&'static str>,
    /// The components nested below this one (a CycloneDX assembly), walked after it.
    children: Vec<Node>,
}

/// A coordinate the seeded advisory data rules on, with the advisory it must be reported
/// under. Source: `src/state.rs::seed_vulnerability_db`.
fn vulnerable(name: &str, version: &str, purl: &str, cve: &'static str) -> Node {
    Node {
        name: name.to_string(),
        version: version.to_string(),
        purl: purl.to_string(),
        cve: Some(cve),
        children: Vec::new(),
    }
}

/// A coordinate the seeded advisory data holds no rule for at all, used as filler so a case
/// can put its vulnerable components at chosen positions.
fn clean(index: usize) -> Node {
    Node {
        name: format!("filler-{index}"),
        version: "1.0.0".to_string(),
        purl: format!("pkg:npm/filler-{index}@1.0.0"),
        cve: None,
        children: Vec::new(),
    }
}

/// `node` with `children` nested below it — the CycloneDX assembly form.
fn assembly(mut node: Node, children: Vec<Node>) -> Node {
    node.children = children;
    node
}

/// One case: the submitted component tree.
struct Row {
    case: &'static str,
    nodes: Vec<Node>,
}

/// The cases, each carrying ten or more components in total.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "ten components, the vulnerable ones second and tenth",
            nodes: vec![
                clean(1),
                vulnerable(
                    "lodash",
                    "4.17.20",
                    "pkg:npm/lodash@4.17.20",
                    "CVE-2021-23337",
                ),
                clean(3),
                clean(4),
                clean(5),
                clean(6),
                clean(7),
                clean(8),
                clean(9),
                vulnerable(
                    "minimist",
                    "1.2.5",
                    "pkg:npm/minimist@1.2.5",
                    "CVE-2021-44906",
                ),
            ],
        },
        Row {
            case: "twelve components, the vulnerable ones first, eleventh and twelfth",
            nodes: vec![
                vulnerable("glibc", "2.37", "pkg:rpm/redhat/glibc@2.37", "CVE-2023-4911"),
                clean(2),
                clean(3),
                clean(4),
                clean(5),
                clean(6),
                clean(7),
                clean(8),
                clean(9),
                clean(10),
                vulnerable(
                    "log4j-core",
                    "2.12.1",
                    "pkg:maven/org.apache.logging.log4j/log4j-core@2.12.1",
                    "CVE-2021-44228",
                ),
                vulnerable(
                    "commons-collections",
                    "3.2.1",
                    "pkg:maven/commons-collections/commons-collections@3.2.1",
                    "CVE-2015-7501",
                ),
            ],
        },
        Row {
            case: "twenty-one components, six vulnerable, their ids out of position order",
            nodes: vec![
                clean(1),
                vulnerable("urllib3", "1.26.4", "pkg:pypi/urllib3@1.26.4", "CVE-2021-33503"),
                vulnerable("pyyaml", "5.3.1", "pkg:pypi/pyyaml@5.3.1", "CVE-2020-14343"),
                clean(4),
                clean(5),
                clean(6),
                clean(7),
                clean(8),
                vulnerable(
                    "gin",
                    "v1.7.0",
                    "pkg:golang/github.com/gin-gonic/gin@v1.7.0",
                    "CVE-2020-28483",
                ),
                vulnerable(
                    "jackson-databind",
                    "2.9.10",
                    "pkg:maven/com.fasterxml.jackson.core/jackson-databind@2.9.10",
                    "CVE-2020-36518",
                ),
                clean(11),
                clean(12),
                clean(13),
                clean(14),
                clean(15),
                clean(16),
                clean(17),
                clean(18),
                clean(19),
                vulnerable(
                    "openssl",
                    "3.0.5",
                    "pkg:deb/debian/openssl@3.0.5",
                    "CVE-2022-3602",
                ),
                vulnerable("glibc", "2.37", "pkg:rpm/redhat/glibc@2.37", "CVE-2023-4911"),
            ],
        },
        Row {
            case: "ten components, every one of them vulnerable",
            nodes: vec![
                vulnerable(
                    "lodash",
                    "4.17.20",
                    "pkg:npm/lodash@4.17.20",
                    "CVE-2021-23337",
                ),
                vulnerable(
                    "minimist",
                    "1.2.5",
                    "pkg:npm/minimist@1.2.5",
                    "CVE-2021-44906",
                ),
                vulnerable("urllib3", "1.26.4", "pkg:pypi/urllib3@1.26.4", "CVE-2021-33503"),
                vulnerable("pyyaml", "5.3.1", "pkg:pypi/pyyaml@5.3.1", "CVE-2020-14343"),
                vulnerable(
                    "log4j-core",
                    "2.12.1",
                    "pkg:maven/org.apache.logging.log4j/log4j-core@2.12.1",
                    "CVE-2021-44228",
                ),
                vulnerable(
                    "commons-collections",
                    "3.2.1",
                    "pkg:maven/commons-collections/commons-collections@3.2.1",
                    "CVE-2015-7501",
                ),
                vulnerable(
                    "jackson-databind",
                    "2.9.10",
                    "pkg:maven/com.fasterxml.jackson.core/jackson-databind@2.9.10",
                    "CVE-2020-36518",
                ),
                vulnerable(
                    "gin",
                    "v1.7.0",
                    "pkg:golang/github.com/gin-gonic/gin@v1.7.0",
                    "CVE-2020-28483",
                ),
                vulnerable(
                    "openssl",
                    "3.0.5",
                    "pkg:deb/debian/openssl@3.0.5",
                    "CVE-2022-3602",
                ),
                vulnerable("glibc", "2.37", "pkg:rpm/redhat/glibc@2.37", "CVE-2023-4911"),
            ],
        },
        Row {
            case: "thirteen components below two assemblies, the vulnerable ones nested",
            nodes: vec![
                assembly(
                    clean(1),
                    vec![
                        clean(2),
                        vulnerable(
                            "minimist",
                            "1.2.5",
                            "pkg:npm/minimist@1.2.5",
                            "CVE-2021-44906",
                        ),
                        clean(4),
                        clean(5),
                    ],
                ),
                clean(6),
                assembly(
                    clean(7),
                    vec![
                        clean(8),
                        clean(9),
                        assembly(
                            clean(10),
                            vec![vulnerable(
                                "lodash",
                                "4.17.20",
                                "pkg:npm/lodash@4.17.20",
                                "CVE-2021-23337",
                            )],
                        ),
                        clean(12),
                    ],
                ),
                clean(13),
            ],
        },
    ]
}

/// The components of `nodes` in the order the scan walks them: each node, then the components
/// nested below it, then its next sibling.
fn walk<'n>(nodes: &'n [Node], out: &mut Vec<&'n Node>) {
    for node in nodes {
        out.push(node);
        walk(&node.children, out);
    }
}

/// The submitted `components[]` array for `nodes`, carrying the caller's own `bom-ref` on
/// every entry (the scan assigns its own regardless).
fn submitted_components(nodes: &[Node]) -> Vec<Value> {
    nodes
        .iter()
        .map(|node| {
            let mut entry = component(
                &format!("submitted-{}", node.purl),
                &node.name,
                &node.version,
                &node.purl,
            );
            if !node.children.is_empty() {
                entry["components"] = Value::Array(submitted_components(&node.children));
            }
            entry
        })
        .collect()
}

/// The 1-based position the ref `comp-<n>` spells.
fn ref_position(case: &str, bom_ref: &str) -> usize {
    bom_ref
        .strip_prefix("comp-")
        .and_then(|digits| digits.parse::<usize>().ok())
        .unwrap_or_else(|| panic!("case {case:?}: expected a comp-<n> ref, got {bom_ref:?}"))
}

/// The component refs each vulnerability node of a report names, node by node: the
/// `affects[].ref` of the CycloneDX form, the `vulnerablePackages[].bomRef` of the two
/// Inspector-native forms.
fn node_refs(case: &str, response: &Value) -> Vec<Vec<String>> {
    response["sbom"]["vulnerabilities"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|node| {
            let refs: Vec<String> = node["affects"]
                .as_array()
                .map(|affected| {
                    affected
                        .iter()
                        .filter_map(|entry| entry["ref"].as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            if !refs.is_empty() {
                return refs;
            }
            node["vulnerablePackages"]
                .as_array()
                .map(|packages| {
                    packages
                        .iter()
                        .filter_map(|entry| entry["bomRef"].as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_else(|| {
                    panic!(
                        "case {case:?}: every vulnerability node must name the components it \
                         affects, got {node}"
                    )
                })
        })
        .collect()
}

/// The advisory ids a report lists, node by node.
fn node_ids(response: &Value) -> Vec<String> {
    response["sbom"]["vulnerabilities"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|node| node["id"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// Both report forms that carry one node per MATCH list their matches in the report's
/// component order: the walk positions the nodes name run strictly upwards, and the advisory
/// each names is the one its component carries — never the tenth component's finding before
/// the second's.
#[tokio::test]
async fn findings_are_listed_in_the_reports_component_order() {
    let (_engine, router) = emulator();
    // The two forms that report one node per match: the Inspector-native default and the
    // CycloneDX document. `INSPECTOR_ALT` groups its nodes by advisory and is pinned below.
    for format in ["INSPECTOR", "CYCLONE_DX_1_5"] {
        for row in rows() {
            let mut walked = Vec::new();
            walk(&row.nodes, &mut walked);
            let expected: Vec<(usize, &str)> = walked
                .iter()
                .enumerate()
                .filter_map(|(index, node)| node.cve.map(|cve| (index + 1, cve)))
                .collect();

            let request = json!({
                "sbom": bom(submitted_components(&row.nodes)),
                "outputFormat": format,
            });
            let (status, response) = post_scan(&router, &request).await;
            assert_eq!(
                status, 200,
                "case {:?} in {format}: expected HTTP 200, got {status}: {response}",
                row.case
            );

            let refs = node_refs(row.case, &response);
            let actual: Vec<(usize, String)> = refs
                .iter()
                .zip(node_ids(&response))
                .map(|(node, id)| {
                    assert_eq!(
                        node.len(),
                        1,
                        "case {:?} in {format}: a per-match node names one component, got \
                         {node:?}",
                        row.case
                    );
                    (ref_position(row.case, &node[0]), id)
                })
                .collect();
            let expected_pairs: Vec<(usize, String)> = expected
                .iter()
                .map(|(position, cve)| (*position, (*cve).to_string()))
                .collect();
            assert_eq!(
                actual, expected_pairs,
                "case {:?} in {format}: expected the findings in the report's component \
                 order, got {actual:?}",
                row.case
            );
        }
    }
}

/// The two component-keyed lists of ONE response agree: the components the scan ruled
/// vulnerable and the components it drew no conclusion about are both enumerated in the
/// walk's order, so a client reading both reads one sequence.
#[tokio::test]
async fn findings_and_messages_enumerate_components_in_one_sequence() {
    let (_engine, router) = emulator();
    for row in rows() {
        let mut walked = Vec::new();
        walk(&row.nodes, &mut walked);
        // The purl names the component a `messages[]` entry is about, so it maps the entry
        // back to its position in the walk.
        let position_of: BTreeMap<&str, usize> = walked
            .iter()
            .enumerate()
            .map(|(index, node)| (node.purl.as_str(), index + 1))
            .collect();

        let request = json!({
            "sbom": bom(submitted_components(&row.nodes)),
            "outputFormat": "INSPECTOR",
        });
        let (status, response) = post_scan(&router, &request).await;
        assert_eq!(
            status, 200,
            "case {:?}: expected HTTP 200, got {status}: {response}",
            row.case
        );

        let finding_positions: Vec<usize> = node_refs(row.case, &response)
            .iter()
            .flatten()
            .map(|bom_ref| ref_position(row.case, bom_ref))
            .collect();
        let message_positions: Vec<usize> = response["sbom"]["messages"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|message| {
                let purl = message["purl"].as_str().unwrap_or_else(|| {
                    panic!(
                        "case {:?}: a skipped component is named by its purl, got {message}",
                        row.case
                    )
                });
                *position_of.get(purl).unwrap_or_else(|| {
                    panic!(
                        "case {:?}: {purl} is not a component of the submitted document",
                        row.case
                    )
                })
            })
            .collect();

        let mut ascending = finding_positions.clone();
        ascending.sort_unstable();
        assert_eq!(
            finding_positions, ascending,
            "case {:?}: the findings must follow the walk's order, got {finding_positions:?}",
            row.case
        );
        let mut ascending = message_positions.clone();
        ascending.sort_unstable();
        assert_eq!(
            message_positions, ascending,
            "case {:?}: the messages must follow the walk's order, got {message_positions:?}",
            row.case
        );

        // Together the two lists account for every component of the document exactly once:
        // one ruled on, the other not, and both in the one sequence.
        let mut accounted: Vec<usize> = finding_positions
            .iter()
            .chain(message_positions.iter())
            .copied()
            .collect();
        accounted.sort_unstable();
        let all: Vec<usize> = (1..=walked.len()).collect();
        assert_eq!(
            accounted, all,
            "case {:?}: expected every component either ruled on or reported skipped, got \
             findings {finding_positions:?} and messages {message_positions:?}",
            row.case
        );
    }
}

/// A node of the `INSPECTOR_ALT` form lists the components ONE advisory affects, and that
/// list is in the report's component order too: two releases of one package at positions
/// straddling the tenth are listed second-then-tenth.
#[tokio::test]
async fn an_alt_node_lists_its_components_in_the_reports_order() {
    let (_engine, router) = emulator();
    // Both releases fall inside the advisory's affected range (before 4.17.21), so one
    // advisory affects both components. Source: `src/state.rs::seed_vulnerability_db`.
    let mut nodes = vec![
        clean(1),
        vulnerable(
            "lodash",
            "4.17.19",
            "pkg:npm/lodash@4.17.19",
            "CVE-2021-23337",
        ),
    ];
    for index in 3..=9 {
        nodes.push(clean(index));
    }
    nodes.push(vulnerable(
        "lodash",
        "4.17.20",
        "pkg:npm/lodash@4.17.20",
        "CVE-2021-23337",
    ));
    let case = "two affected releases of one package, second and tenth";

    let request = json!({
        "sbom": bom(submitted_components(&nodes)),
        "outputFormat": "INSPECTOR_ALT",
    });
    let (status, response) = post_scan(&router, &request).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200, got {status}: {response}"
    );

    let refs = node_refs(case, &response);
    assert_eq!(
        refs.len(),
        1,
        "case {case:?}: one advisory affecting two components reports one node, got {}",
        response["sbom"]["vulnerabilities"]
    );
    let positions: Vec<usize> = refs[0]
        .iter()
        .map(|bom_ref| ref_position(case, bom_ref))
        .collect();
    assert_eq!(
        positions,
        vec![2, 10],
        "case {case:?}: expected the node's components in the report's order, got \
         {positions:?} from {refs:?}"
    );
}
