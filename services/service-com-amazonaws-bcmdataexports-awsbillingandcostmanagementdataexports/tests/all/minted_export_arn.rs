// SPDX-License-Identifier: CC0-1.0

//! The identity the server-minted `ExportArn` carries, over the awsJson1_1 wire.
//!
//! The rule under test: the ARN this service mints for an export carries a SERVER-GENERATED
//! unique id after the caller's `Export.Name`, joined to it by a single `-` inside the ONE
//! resource segment that follows `export/`, so the ARN is not a function of the name and
//! every created export — including the one that takes a name a deleted export held — is
//! addressed by an ARN of its own, which is never reused and which every reader echoes
//! unchanged. The caller's name is unique only among the exports a region currently holds;
//! the ARN identifies the export itself.
//!
//! What a client does with that: it correlates, caches and deduplicates by ARN. An ARN
//! recomputed from the name would make a recreated export indistinguishable from the one
//! that was deleted, so a stale ARN would silently address the new resource.
//!
//! It is asserted over a TABLE whose rows differ along what the rule generalises over: the
//! name's length (one glyph, several, and the longest the model allows) and its glyph
//! classes (digits, upper and lower case, `-`, `_`), the region the create is signed for
//! (differing in length and hyphen count — none of which the minted ARN carries, because
//! this control plane is region-pinned), and how many times the name is created, deleted
//! and created again. The ids themselves are compared ACROSS rows, so no two exports of the
//! whole table may share one.
//!
//! The ARN's SHAPE is asserted beside its identity: the name and the generated id are ONE
//! resource segment after `export/`, joined by a single `-`, which is what a client parses
//! to recover the export name and what an IAM resource pattern is written against. Names
//! that are one another's prefixes at that separator are in the table too, because the ARN
//! is then no index of the name.

use serde_json::{json, Value};

use crate::export_lifecycle::{
    cases, error_code, generated_export_id, is_uuid_shaped, Case, Client, NOT_FOUND_STATUS,
    PINNED_REGION,
};

/// `Export.Name` is `length 1..128`, `pattern ^[0-9A-Za-z\-_]+$` (smithy_query shape
/// `Export`, member `Name`): the rows below span those glyph classes, `-` included, which
/// is the character the generated id is joined to the name by inside one resource segment.
const NAME_MAX_LEN: usize = 128;

/// One row of the table.
struct Row {
    label: String,
    /// The `Export.Name` the row creates under.
    name: String,
    /// The region the row's calls are SIGNED for, which the ARN's region segment does not
    /// follow.
    region: &'static str,
    /// How many times the row creates the name, deletes it and creates it again.
    rounds: usize,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            label: "a one-glyph name".to_string(),
            name: "a".to_string(),
            region: "us-east-1",
            rounds: 3,
        },
        Row {
            label: "a name of digits only".to_string(),
            name: "0123456789".to_string(),
            region: "eu-west-1",
            rounds: 2,
        },
        Row {
            label: "a name carrying both punctuation classes and both cases".to_string(),
            name: "Mixed-Name_01".to_string(),
            region: "ap-southeast-2",
            rounds: 2,
        },
        Row {
            label: "the longest name the model allows".to_string(),
            name: format!("long_{}{}", "A1-b".repeat((NAME_MAX_LEN - 8) / 4), "x_9"),
            region: "cn-north-1",
            rounds: 2,
        },
        Row {
            label: "a region with no hyphen".to_string(),
            name: "local_region_export".to_string(),
            region: "local",
            rounds: 2,
        },
    ]
}

/// The row's `CreateExport` request: a definition from the lifecycle table under this row's
/// name, so the definition is one the service really accepts and only the name varies.
fn create_request(row: &Row) -> Value {
    create_request_named(&row.label, &row.name)
}

/// A `CreateExport` request under `name`, from the same lifecycle definition, so a suite
/// that varies only the name states the definition nowhere.
fn create_request_named(label: &str, name: &str) -> Value {
    assert!(
        (1..=NAME_MAX_LEN).contains(&name.len()),
        "case {label:?}: the name must satisfy the modelled length 1..{NAME_MAX_LEN}, got {}",
        name.len()
    );
    let mut case: Case = cases().remove(0);
    case.set_name(name);
    case.create_request()
}

/// Call `operation` in `region`, requiring HTTP 200.
async fn ok_in(client: &Client, label: &str, region: &str, operation: &str, body: &Value) -> Value {
    let (status, parsed) = client.call_in_region(region, operation, body).await;
    assert_eq!(
        status, 200,
        "case {label:?}: {operation} must be served, got {status} with {parsed}"
    );
    parsed
}

/// RULE, first half: every minted ARN is `…:export/<Name>-<generated id>`, the id is the
/// server's own, no two exports share one, and every reader echoes the same ARN.
#[tokio::test]
async fn a_minted_export_arn_carries_a_per_export_generated_id() {
    let client = Client::new();
    let mut ids: Vec<(String, String)> = Vec::new();

    for row in rows() {
        let label = row.label.clone();
        let created = ok_in(
            &client,
            &label,
            row.region,
            "CreateExport",
            &create_request(&row),
        )
        .await;
        let arn = created["ExportArn"]
            .as_str()
            .unwrap_or_else(|| panic!("case {label:?}: CreateExport returns an ExportArn: {created}"))
            .to_string();

        // The resource portion is `export/` followed by ONE segment: the export name, a
        // `-`, and the generated id, which is the server's and not anything the request
        // carried.
        let id = generated_export_id(&label, &arn, &row.name).to_string();
        assert!(
            is_uuid_shaped(&id),
            "case {label:?}: expected a UUID-shaped generated id, got {id:?}"
        );
        assert_eq!(
            arn.split(':').nth(3),
            Some(PINNED_REGION),
            "case {label:?}: the ARN must carry this service's pinned region whatever region \
             the call was signed for, got {arn:?}"
        );

        // Every reader reports the ARN the create minted, unchanged — and reading it twice
        // reports the same one, so no read re-mints an identity.
        let fetched = ok_in(
            &client,
            &label,
            row.region,
            "GetExport",
            &json!({ "ExportArn": arn }),
        )
        .await;
        assert_eq!(
            fetched["Export"]["ExportArn"].as_str(),
            Some(arn.as_str()),
            "case {label:?}: GetExport must report the minted ARN, got {fetched}"
        );
        assert_eq!(
            fetched["Export"]["Name"].as_str(),
            Some(row.name.as_str()),
            "case {label:?}: GetExport must report the created name, got {fetched}"
        );
        let again = ok_in(
            &client,
            &label,
            row.region,
            "GetExport",
            &json!({ "ExportArn": arn }),
        )
        .await;
        assert_eq!(
            again["Export"]["ExportArn"], fetched["Export"]["ExportArn"],
            "case {label:?}: a second read must report the same ARN, got {again}"
        );
        let listed = ok_in(&client, &label, row.region, "ListExports", &json!({})).await;
        let listed_arns: Vec<&str> = listed["Exports"]
            .as_array()
            .unwrap_or_else(|| panic!("case {label:?}: ListExports returns Exports: {listed}"))
            .iter()
            .filter_map(|reference| reference["ExportArn"].as_str())
            .collect();
        assert!(
            listed_arns.contains(&arn.as_str()),
            "case {label:?}: ListExports must carry the minted ARN, got {listed_arns:?}"
        );

        // An update replaces the definition, not the identity: the export keeps the ARN it
        // was addressed by, generated id and all.
        let mut updated_case: Case = cases().remove(0);
        updated_case.set_name(&row.name);
        let updated = ok_in(
            &client,
            &label,
            row.region,
            "UpdateExport",
            &json!({ "ExportArn": arn, "Export": updated_case.update_export() }),
        )
        .await;
        assert_eq!(
            updated["ExportArn"].as_str(),
            Some(arn.as_str()),
            "case {label:?}: UpdateExport must report the ARN it updated, got {updated}"
        );

        ids.push((label, id));
    }

    // The id is PER EXPORT: no two exports of the table share one, however alike their
    // names, regions or definitions.
    for (index, (label, id)) in ids.iter().enumerate() {
        let shared = ids
            .iter()
            .enumerate()
            .find(|(other, (_, candidate))| *other != index && candidate == id);
        assert!(
            shared.is_none(),
            "case {label:?}: the generated id {id:?} is shared with {:?}",
            shared.map(|(_, (other, _))| other)
        );
    }
}

/// RULE, second half: a name freed by a delete is reusable, and the export that takes it is
/// a NEW export with a new ARN — while a name a live export holds cannot be created again.
#[tokio::test]
async fn a_name_created_again_after_a_delete_is_a_new_export_with_a_new_arn() {
    for row in rows() {
        // One client per row, so each row's region and name start from an empty store.
        let client = Client::new();
        let mut minted: Vec<String> = Vec::new();

        for round in 0..row.rounds {
            let label = format!("{} round {round}", row.label);
            let created = ok_in(
                &client,
                &label,
                row.region,
                "CreateExport",
                &create_request(&row),
            )
            .await;
            let arn = created["ExportArn"]
                .as_str()
                .unwrap_or_else(|| panic!("case {label:?}: CreateExport returns an ExportArn"))
                .to_string();
            generated_export_id(&label, &arn, &row.name);
            assert!(
                !minted.contains(&arn),
                "case {label:?}: the ARN {arn:?} was already minted for an earlier export"
            );

            // While this export holds the name, the name is taken: the refusal is by NAME,
            // so it does not depend on the generated id in the ARN just minted.
            let (status, body) = client
                .call_in_region(row.region, "CreateExport", &create_request(&row))
                .await;
            assert_eq!(
                (status, error_code(&body).as_str()),
                (400, "ValidationException"),
                "case {label:?}: a name a live export holds must be refused, got {body}"
            );

            // Each earlier ARN stays dead: it was never reused, so it addresses nothing.
            for earlier in &minted {
                let (status, body) = client
                    .call_in_region(row.region, "GetExport", &json!({ "ExportArn": earlier }))
                    .await;
                assert_eq!(
                    (status, error_code(&body).as_str()),
                    (NOT_FOUND_STATUS, "ResourceNotFoundException"),
                    "case {label:?}: the ARN {earlier:?} of a deleted export must name \
                     nothing, got {body}"
                );
            }

            ok_in(
                &client,
                &label,
                row.region,
                "DeleteExport",
                &json!({ "ExportArn": arn }),
            )
            .await;
            minted.push(arn);
        }

        assert_eq!(
            minted.len(),
            row.rounds,
            "case {:?}: every round must have minted an ARN of its own, got {minted:?}",
            row.label
        );
    }
}

/// How many hyphen-separated groups a generated export id is laid out in: the 8-4-4-4-12 of
/// a version 4 UUID (`state::new_export_id`, asserted by [`is_uuid_shaped`]). It is what a
/// client drops from the END of the one resource segment to recover the export name.
const GENERATED_ID_GROUPS: usize = 5;

/// The resource-ARN prefix every export of this service is named under (`state`'s
/// `EXPORT_RESOURCE_PREFIX`), and the only `/` a minted export ARN's resource portion
/// carries.
///
/// Stated here rather than imported from the crate under test ON PURPOSE: it is the form
/// the recorded wire value carries, so a reader must not "deduplicate" it into the minter's
/// own constant, which would make the assertion re-state whatever the minter happens to
/// carry instead of what AWS answered.
const EXPORT_RESOURCE_PREFIX: &str = "export/";

/// The export name a client recovers from `arn` the way the published form lets it: the ONE
/// resource segment after `export/`, up to the hyphen groups the generated id is laid out
/// in. Panics unless that segment really is one segment.
fn name_parsed_from(case: &str, arn: &str) -> String {
    let resource = arn
        .splitn(6, ':')
        .nth(5)
        .unwrap_or_else(|| panic!("case {case:?}: {arn:?} carries no ARN resource portion"));
    let segment = resource
        .strip_prefix(EXPORT_RESOURCE_PREFIX)
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: expected a resource under {EXPORT_RESOURCE_PREFIX}, got \
                 {resource:?}"
            )
        });
    assert!(
        !segment.contains('/'),
        "case {case:?}: the name and the generated id are ONE resource segment, got \
         {resource:?}"
    );
    segment
        .rsplitn(GENERATED_ID_GROUPS + 1, '-')
        .nth(GENERATED_ID_GROUPS)
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: {segment:?} carries no name ahead of the generated id's \
                 {GENERATED_ID_GROUPS} groups"
            )
        })
        .to_string()
}

/// The names the shape table creates, each with the case it stands for. They differ along
/// what the rule generalises over: how many `-` groups the name itself carries, whether
/// another row's name is its prefix UP TO that separator (in both orders of creation),
/// whether the name itself ends in a UUID-shaped tail, and the length extremes
/// `Export.Name`'s `@length(1, 128)` admits.
fn shape_names() -> Vec<(&'static str, String)> {
    vec![
        ("a name with no hyphen", "plain".to_string()),
        (
            "a name that extends an earlier row's name past the separator",
            "plain-2".to_string(),
        ),
        ("a name of many hyphen groups", "a-b-c-d-e-f".to_string()),
        (
            "a name an earlier row's name extends past the separator",
            "a-b-c".to_string(),
        ),
        (
            "a name that itself ends in a UUID-shaped tail",
            "tail-00000000-0000-4000-8000-000000000000".to_string(),
        ),
        ("a one-glyph name", "x".to_string()),
        (
            "the longest name the model allows",
            format!("{}-end", "n".repeat(NAME_MAX_LEN - 4)),
        ),
    ]
}

/// RULE: the resource portion of a minted `ExportArn` is `export/` followed by ONE segment —
/// the submitted `Export.Name`, a single `-`, and the server-generated id — so a client
/// recovers the name from that one segment, and the service resolves a name through the
/// definition it stored rather than through the ARN, whose segment a DIFFERENT name's ARN
/// can be a prefix of.
#[tokio::test]
async fn a_minted_export_arn_joins_the_name_and_the_generated_id_in_one_segment() {
    // One store holds every row at once, so the rows whose names are one another's prefixes
    // at the separator are live together.
    let client = Client::new();
    let mut minted: Vec<(String, String)> = Vec::new();

    for (label, name) in shape_names() {
        let created = client
            .ok("CreateExport", &create_request_named(label, &name))
            .await;
        let arn = created["ExportArn"]
            .as_str()
            .unwrap_or_else(|| panic!("case {label:?}: CreateExport returns an ExportArn: {created}"))
            .to_string();

        // `export/<name>-<generated id>`: one segment, the id UUID-shaped and the server's.
        let id = generated_export_id(label, &arn, &name).to_string();
        assert!(
            is_uuid_shaped(&id),
            "case {label:?}: expected a UUID-shaped generated id, got {id:?} in {arn:?}"
        );
        let expected_resource = format!("{EXPORT_RESOURCE_PREFIX}{name}-{id}");
        assert_eq!(
            arn.splitn(6, ':').nth(5),
            Some(expected_resource.as_str()),
            "case {label:?}: the resource must be the name and the id joined by one '-', \
             got {arn:?}"
        );
        assert_eq!(
            arn.matches('/').count(),
            1,
            "case {label:?}: the resource portion carries the one '/' of \
             {EXPORT_RESOURCE_PREFIX}, got {arn:?}"
        );

        // What a client parsing the ARN recovers is exactly the name it submitted.
        assert_eq!(
            name_parsed_from(label, &arn),
            name,
            "case {label:?}: the ARN {arn:?} must yield the submitted name"
        );

        // The service resolves the name through the stored definition: the export this ARN
        // addresses reports this row's name, and the name is taken while it holds it —
        // whichever neighbouring name the ARN's segment happens to extend.
        let fetched = client.ok("GetExport", &json!({ "ExportArn": &arn })).await;
        assert_eq!(
            fetched["Export"]["Name"].as_str(),
            Some(name.as_str()),
            "case {label:?}: GetExport of {arn:?} must report the created name, got {fetched}"
        );
        let (status, body) = client
            .call("CreateExport", &create_request_named(label, &name))
            .await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, "ValidationException"),
            "case {label:?}: a name a live export holds must be refused, got {status} with \
             {body}"
        );

        minted.push((name, arn));
    }

    // Every row was served, so no name was mistaken for a neighbour whose ARN segment it is
    // a prefix of, and every ARN is its export's own.
    assert_eq!(
        minted.len(),
        shape_names().len(),
        "every row must have been created, got {minted:?}"
    );
    for (index, (name, arn)) in minted.iter().enumerate() {
        let shared = minted
            .iter()
            .enumerate()
            .find(|(other, (_, candidate))| *other != index && candidate == arn);
        assert!(
            shared.is_none(),
            "case {name:?}: the ARN {arn:?} is shared with {:?}",
            shared.map(|(_, (other, _))| other)
        );
    }

    // Freeing ONE name leaves its neighbours alone: each still resolves to its own name, and
    // only the freed name is creatable again.
    let (freed_name, freed_arn) = minted.remove(0);
    client
        .ok("DeleteExport", &json!({ "ExportArn": &freed_arn }))
        .await;
    for (name, arn) in &minted {
        let fetched = client.ok("GetExport", &json!({ "ExportArn": arn })).await;
        assert_eq!(
            fetched["Export"]["Name"].as_str(),
            Some(name.as_str()),
            "case {name:?}: deleting {freed_name:?} must leave this export addressable, got \
             {fetched}"
        );
        let (status, body) = client
            .call("CreateExport", &create_request_named("neighbour", name))
            .await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, "ValidationException"),
            "case {name:?}: a name still held must stay refused, got {status} with {body}"
        );
    }
    let recreated = client
        .ok(
            "CreateExport",
            &create_request_named("the freed name", &freed_name),
        )
        .await;
    let recreated_arn = recreated["ExportArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {freed_name:?}: the freed name is creatable again"));
    assert_eq!(
        name_parsed_from("the freed name", recreated_arn),
        freed_name,
        "case {freed_name:?}: the ARN of the export that took the freed name must yield it"
    );
    assert_ne!(
        recreated_arn, freed_arn,
        "case {freed_name:?}: the export that took the freed name is a new one"
    );
}
