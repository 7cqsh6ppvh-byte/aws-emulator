// SPDX-License-Identifier: CC0-1.0

//! The two refusal-WORDING rules this service follows, pinned over a SET of
//! inputs rather than over the one request an issue happened to record:
//!
//! 1. An absent resource is stated in the form the service words THAT resource's
//!    absence in, naming the identifier the REQUEST supplied for it — whatever
//!    form that identifier takes (a raw id, an `externalId:` label, a stream
//!    alias, a workspace name) and whichever operation did the lookup. Most
//!    resources share one form, the kind followed by the identifier; the
//!    families with their own sentence are a resource addressed by ARN (where
//!    the ARN is the dimension the request named), a HIERARCHY (worded as a
//!    hierarchy that "doesn't exist" by the operations that look one up to act on
//!    the association it holds — the removal and the listing; the forward
//!    association states instead that the hierarchy the request names is not one
//!    the asset has, which is a statement about the request rather than an absent
//!    resource), an ASSET
//!    addressed by the `externalId:` selector (reported as an external id that
//!    does not exist, by the bare external id), a COMPOSITE MODEL of an asset
//!    model (which names the asset model it was looked for in), a PROPERTY at the
//!    service's DATA endpoint — addressed either by the `(assetId, propertyId)`
//!    pair or by the `propertyAlias`, each resolved there as ONE property lookup,
//!    so the absence is stated as a property that was not found and names the
//!    dimension the request addressed it by (both ids, or the alias) — a time
//!    series addressed by its `alias` on the CONTROL plane, where the stream is a
//!    resource of its own (reported as a `dataAlias` absent from the
//!    account the lookup ran in) and a GATEWAY (whose read and whose update are
//!    worded differently) — the families the companion suite next door drives
//!    through every operation that addresses one.
//! 2. A uniqueness collision names the DIMENSION of the request that collided
//!    (`externalId`, `ID`, `name`) rather than an identifier the rejected request
//!    would have minted, and points its `resourceId` at the resource that already
//!    holds that dimension.
//! 3. Every other refusal is worded as the SERVICE words it, never as this
//!    emulator or a library it embeds would: a quota refusal states the quota and
//!    nothing of the request that met it; a request-validation clause about a
//!    COLLECTION names the member and the requirement and quotes no value, because
//!    a map and a list have no scalar rendering for a clause to quote (the
//!    `data_endpoint_refusals` suite next door pins the contrast — a clause about a
//!    SCALAR at the data endpoint does quote the value); a rule the SHAPE cannot
//!    express (which identifiers name one time series) is stated in the service's
//!    own fixed sentence; a statement the query language cannot be read as is
//!    diagnosed by that language, with none of the reader's own diagnostic text,
//!    token names or line/column scheme; a claim held by an EXTERNALLY owned
//!    thing names that thing rather than the request member that carried its
//!    name; a BATCH handed more entries than its documented per-request cap
//!    states the limit it reached and nothing of the request, so the submitted
//!    count never appears, and each batch states the cap that is its own; and a
//!    request-level requirement a filter carries (an asset model, when every
//!    asset is listed) is stated in the service's own fixed sentence, the
//!    service's spelling of the member included; and a member over a ceiling the
//!    service documents but the shape does not carry is reported by the frontend
//!    that READ that member — in the SAME request-validation report a modelled
//!    bound is reported in where the model binds it to the URI's query string,
//!    naming the member, the requirement it broke and the value the request sent,
//!    and in the service's own single-parameter sentence where the request carried
//!    it in the body; and a
//!    batch read handed an `entries` list that
//!    names NOTHING states the validation framework's size-constraint sentence
//!    about that collection — the collection, the constraint class and the
//!    minimum it must satisfy, and nothing of the request — in every reader of
//!    the family.
//!
//! The expected strings below are written out BY HAND from those rules, as an
//! independent oracle: the suite never calls the crate's message helpers, so a
//! handler that drifts back to a template of its own cannot agree with itself.
//! Rule 1's `<Kind> with ID <identifier> not found` and rule 2's
//! `Another <resource> is already using the same <dimension>` are the forms AWS
//! was recorded answering for this service's asset and asset-model paths.
//!
//! Everything is driven over HTTP through the same `MultiServiceRouter` the
//! emulator boots with, so every assertion is about the wire behaviour a client
//! sees.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::asset_lifecycle::{call, error_code, router, REGION};
// The not-found/uniqueness suite next door already exposes the two create
// helpers in the form these rows need (the whole request body, so a row can
// carry an `assetExternalId` or a chosen id) and the error-message reader, so
// this suite reuses them rather than growing a second copy.
use super::hierarchies_etags_and_refusals::{create_asset, create_model, error_message};
// Rule 3's rows reach the three suites that already drive these routes: the
// tagging steps, the synchronous query path and the asynchronous one.
use super::execute_query::query;
use super::resource_tags::{create_resource, generated_pairs, tag_resource, tags_json};
use super::workspace_queries::{create_workspace, start_in};
// The clock helper the data-plane suites share, for the `timestamp` a batch write
// entry carries.
use super::support::now_seconds;

/// A well-formed `ID` / `CustomID` UUID nothing in this suite is ever stored
/// under.
const UNKNOWN_ID: &str = "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee";

/// A second one, so a row can be wrong in two places at once.
const OTHER_UNKNOWN_ID: &str = "11111111-2222-4333-8444-555555555555";

/// A `PropertyAlias` no stream in this suite stands under.
const UNKNOWN_ALIAS: &str = "/company/windfarm/9/turbine/9/no-such";

/// A `WorkspaceName` no workspace answers to.
const UNKNOWN_WORKSPACE: &str = "shop-floor";

/// The `@httpQuery`-bound timestamps the aggregate readers require, as the
/// ISO-8601 `date-time` form a query parameter carries them in.
const WINDOW: &str = "startDate=2026-01-01T00:00:00Z&endDate=2026-01-02T00:00:00Z";

/// One row of the not-found table: the case name, the HTTP method, the URI, the
/// request body, and the message the rule produces for it.
type NotFoundRow = (&'static str, &'static str, String, Option<Value>, String);

/// The sentence a time series addressed by its `alias` is reported absent with,
/// written out by hand here as the oracle: the account the alias was resolved in
/// — the one every ARN this emulator mints carries — and the alias from the
/// request.
fn data_alias_absence(alias: &str) -> String {
    format!(
        "dataAlias with accountId AwsAccountId{{value={}}}, \
         alias PropertyAlias(super=PropertyAlias{{value={alias}}}) not found",
        engine::EMULATOR_ACCOUNT_ID
    )
}

/// The sentence a property addressed by the `(assetId, propertyId)` pair is
/// reported absent with at the DATA endpoint, written out by hand as the oracle:
/// the pair is one property lookup, so both ids are named and neither half is
/// reported as a missing asset.
fn property_absence(asset_id: &str, property_id: &str) -> String {
    format!("Property not found (Property Id = {property_id}, Asset Id = {asset_id})")
}

/// The sentence a property addressed by its `propertyAlias` is reported absent
/// with at the DATA endpoint, written out by hand as the oracle: the same family
/// as the pair form above, naming the dimension the request addressed the
/// property by — the alias, echoed exactly as sent.
fn alias_property_absence(alias: &str) -> String {
    format!("Property not found (Property Alias = {alias})")
}

#[tokio::test]
async fn an_absent_resource_is_stated_as_its_kind_and_the_requested_identifier() {
    let router = router();
    let model_id = create_model(
        &router,
        json!({
            "assetModelName": "Boiler",
            "assetModelProperties": [],
            "assetModelExternalId": "boiler_model"
        }),
    )
    .await;
    let asset_id = create_asset(
        &router,
        json!({ "assetName": "Boiler1", "assetModelId": model_id }),
    )
    .await;
    let account = engine::EMULATOR_ACCOUNT_ID;
    let unknown_arn = format!("arn:aws:iotsitewise:{REGION}:{account}:asset/{UNKNOWN_ID}");

    // Rows span the operations that look a resource up, every resource KIND this
    // service refuses an absence of, and every identifier FORM the models admit
    // for one. The expected message is built from the row's own identifier, so no
    // row can pass by matching a hard-coded id.
    let rows: Vec<NotFoundRow> = vec![
        (
            "UpdateAsset, a raw id",
            "PUT",
            format!("/assets/{UNKNOWN_ID}"),
            Some(json!({ "assetName": "Whatever" })),
            format!("Asset with ID {UNKNOWN_ID} not found"),
        ),
        (
            "UpdateAsset, an externalId label",
            "PUT",
            "/assets/externalId:no_such_asset".to_string(),
            Some(json!({ "assetName": "Whatever" })),
            "asset with externalId: no_such_asset doesn't exist.".to_string(),
        ),
        (
            "UpdateAssetProperty, a raw id",
            "PUT",
            format!("/assets/{UNKNOWN_ID}/properties/{OTHER_UNKNOWN_ID}"),
            Some(json!({})),
            format!("Asset with ID {UNKNOWN_ID} not found"),
        ),
        (
            "UpdateAssetProperty, an externalId label",
            "PUT",
            format!("/assets/externalId:no_such_asset/properties/{OTHER_UNKNOWN_ID}"),
            Some(json!({})),
            "asset with externalId: no_such_asset doesn't exist.".to_string(),
        ),
        (
            "DisassociateTimeSeriesFromAssetProperty, a raw id",
            "POST",
            format!(
                "/timeseries/disassociate?alias={UNKNOWN_ALIAS}&assetId={UNKNOWN_ID}\
                 &propertyId={OTHER_UNKNOWN_ID}"
            ),
            None,
            format!("Asset with ID {UNKNOWN_ID} not found"),
        ),
        (
            "AssociateAssets, an absent parent asset",
            "POST",
            format!("/assets/{UNKNOWN_ID}/associate"),
            Some(json!({ "hierarchyId": OTHER_UNKNOWN_ID, "childAssetId": asset_id })),
            format!("Asset with ID {UNKNOWN_ID} not found"),
        ),
        (
            "AssociateAssets, an absent child asset",
            "POST",
            format!("/assets/{asset_id}/associate"),
            Some(json!({ "hierarchyId": OTHER_UNKNOWN_ID, "childAssetId": UNKNOWN_ID })),
            format!("Asset with ID {UNKNOWN_ID} not found"),
        ),
        (
            "ListAssetModelProperties, a raw id",
            "GET",
            format!("/asset-models/{UNKNOWN_ID}/properties"),
            None,
            format!("Asset Model with ID {UNKNOWN_ID} not found"),
        ),
        (
            "ListAssetModelProperties, an externalId label",
            "GET",
            "/asset-models/externalId:no_such_model/properties".to_string(),
            None,
            "Asset Model with ID externalId:no_such_model not found".to_string(),
        ),
        (
            "DescribeAssetModelCompositeModel, an absent asset model",
            "GET",
            format!("/asset-models/{UNKNOWN_ID}/composite-models/{OTHER_UNKNOWN_ID}"),
            None,
            format!("Asset Model with ID {UNKNOWN_ID} not found"),
        ),
        (
            "DescribeAssetModelCompositeModel, an absent composite model",
            "GET",
            format!("/asset-models/{model_id}/composite-models/{UNKNOWN_ID}"),
            None,
            format!("CompositeModel: {UNKNOWN_ID} not found for AssetModel: {model_id}"),
        ),
        (
            "DescribeAssetModelCompositeModel, an absent composite model by label",
            "GET",
            format!("/asset-models/{model_id}/composite-models/externalId:no_such_composite"),
            None,
            format!(
                "CompositeModel: externalId:no_such_composite not found for \
                 AssetModel: {model_id}"
            ),
        ),
        (
            "CreateAssetModelCompositeModel, an absent asset model",
            "POST",
            format!("/asset-models/{UNKNOWN_ID}/composite-models"),
            Some(json!({
                "assetModelCompositeModelName": "Orphan",
                "assetModelCompositeModelType": "CUSTOM"
            })),
            format!("Asset Model with ID {UNKNOWN_ID} not found"),
        ),
        (
            "DescribeGateway, a raw id",
            "GET",
            format!("/20200301/gateways/{UNKNOWN_ID}"),
            None,
            format!(
                "No gateway with ID {UNKNOWN_ID} was found. Please verify that you supplied \
                 the correct gateway ID and try again."
            ),
        ),
        (
            "DescribeTimeSeries, an alias",
            "GET",
            format!("/timeseries/describe?alias={UNKNOWN_ALIAS}"),
            None,
            data_alias_absence(UNKNOWN_ALIAS),
        ),
        (
            "DeleteTimeSeries, an alias",
            "POST",
            format!("/timeseries/delete?alias={UNKNOWN_ALIAS}"),
            None,
            data_alias_absence(UNKNOWN_ALIAS),
        ),
        (
            "DeleteTimeSeries, an asset id",
            "POST",
            format!("/timeseries/delete?assetId={UNKNOWN_ID}&propertyId={OTHER_UNKNOWN_ID}"),
            None,
            format!("Asset with ID {UNKNOWN_ID} not found"),
        ),
        (
            "GetAssetPropertyValue, an alias",
            "GET",
            format!("/properties/latest?propertyAlias={UNKNOWN_ALIAS}"),
            None,
            alias_property_absence(UNKNOWN_ALIAS),
        ),
        (
            "GetAssetPropertyValueHistory, an alias",
            "GET",
            format!("/properties/history?propertyAlias={UNKNOWN_ALIAS}"),
            None,
            alias_property_absence(UNKNOWN_ALIAS),
        ),
        (
            "GetAssetPropertyValueHistory, an asset id",
            "GET",
            format!("/properties/history?assetId={UNKNOWN_ID}&propertyId={OTHER_UNKNOWN_ID}"),
            None,
            property_absence(UNKNOWN_ID, OTHER_UNKNOWN_ID),
        ),
        (
            "GetAssetPropertyAggregates, an asset id",
            "GET",
            format!(
                "/properties/aggregates?assetId={UNKNOWN_ID}&propertyId={OTHER_UNKNOWN_ID}\
                 &aggregateTypes=COUNT&resolution=1m&{WINDOW}"
            ),
            None,
            property_absence(UNKNOWN_ID, OTHER_UNKNOWN_ID),
        ),
        (
            "GetAssetPropertyAggregates, an alias",
            "GET",
            format!(
                "/properties/aggregates?propertyAlias={UNKNOWN_ALIAS}\
                 &aggregateTypes=COUNT&resolution=1m&{WINDOW}"
            ),
            None,
            alias_property_absence(UNKNOWN_ALIAS),
        ),
        (
            "GetInterpolatedAssetPropertyValues, an asset id",
            "GET",
            format!(
                "/properties/interpolated?assetId={UNKNOWN_ID}&propertyId={OTHER_UNKNOWN_ID}\
                 &startTimeInSeconds=1000&endTimeInSeconds=1100&intervalInSeconds=10\
                 &quality=GOOD&type=LINEAR_INTERPOLATION"
            ),
            None,
            property_absence(UNKNOWN_ID, OTHER_UNKNOWN_ID),
        ),
        (
            "GetInterpolatedAssetPropertyValues, an alias",
            "GET",
            format!(
                "/properties/interpolated?propertyAlias={UNKNOWN_ALIAS}\
                 &startTimeInSeconds=1000&endTimeInSeconds=1100&intervalInSeconds=10\
                 &quality=GOOD&type=LINEAR_INTERPOLATION"
            ),
            None,
            alias_property_absence(UNKNOWN_ALIAS),
        ),
        (
            "ListTimeSeries, a workspace name",
            "GET",
            format!("/timeseries?workspaceName={UNKNOWN_WORKSPACE}"),
            None,
            format!("Workspace with ID {UNKNOWN_WORKSPACE} not found"),
        ),
        (
            "DeleteTimeSeries, a workspace name",
            "POST",
            format!("/timeseries/delete?workspaceName={UNKNOWN_WORKSPACE}&alias={UNKNOWN_ALIAS}"),
            None,
            format!("Workspace with ID {UNKNOWN_WORKSPACE} not found"),
        ),
        (
            "ListTagsForResource, an ARN",
            "GET",
            format!("/tags?resourceArn={unknown_arn}"),
            None,
            format!("Resource with ARN {unknown_arn} not found"),
        ),
        (
            "TagResource, an ARN",
            "POST",
            format!("/tags?resourceArn={unknown_arn}"),
            Some(json!({ "tags": { "Stage": "test" } })),
            format!("Resource with ARN {unknown_arn} not found"),
        ),
        (
            "UntagResource, an ARN",
            "DELETE",
            format!("/tags?resourceArn={unknown_arn}&tagKeys=Stage"),
            None,
            format!("Resource with ARN {unknown_arn} not found"),
        ),
    ];

    for (case, method, uri, body, expected) in &rows {
        let (status, answered) = call(&router, method, uri, body.clone()).await;
        assert_eq!(
            status, 404,
            "case {case:?}: an absent resource is a 404, got {status} {answered}"
        );
        assert_eq!(
            error_code(&answered),
            "ResourceNotFoundException",
            "case {case:?}: expected ResourceNotFoundException, got {answered}"
        );
        assert_eq!(
            error_message(&answered),
            expected,
            "case {case:?}: expected {expected:?}, got {:?}",
            error_message(&answered)
        );
    }
}

#[tokio::test]
async fn the_batch_readers_word_an_absent_resource_the_same_way_per_entry() {
    let router = router();

    // Each pair is (entry for the latest-value batch, entry for the aggregate
    // batch, the message the rule produces), spanning both identifier forms an
    // entry may carry.
    let rows: Vec<(&str, Value, Value, String)> = vec![
        (
            "an asset id nothing is stored under",
            json!({
                "entryId": "unknownasset",
                "assetId": UNKNOWN_ID,
                "propertyId": OTHER_UNKNOWN_ID
            }),
            json!({
                "entryId": "unknownasset",
                "assetId": UNKNOWN_ID,
                "propertyId": OTHER_UNKNOWN_ID,
                "aggregateTypes": ["COUNT"],
                "resolution": "1m",
                "startDate": 1_767_225_600,
                "endDate": 1_767_312_000
            }),
            property_absence(UNKNOWN_ID, OTHER_UNKNOWN_ID),
        ),
        (
            "an alias no stream stands under",
            json!({ "entryId": "unknownalias", "propertyAlias": UNKNOWN_ALIAS }),
            json!({
                "entryId": "unknownalias",
                "propertyAlias": UNKNOWN_ALIAS,
                "aggregateTypes": ["COUNT"],
                "resolution": "1m",
                "startDate": 1_767_225_600,
                "endDate": 1_767_312_000
            }),
            alias_property_absence(UNKNOWN_ALIAS),
        ),
    ];

    let batches = [
        (
            "BatchGetAssetPropertyValue",
            "/properties/batch/latest",
            0usize,
        ),
        (
            "BatchGetAssetPropertyAggregates",
            "/properties/batch/aggregates",
            1usize,
        ),
    ];

    for (operation, uri, which) in batches {
        let entries: Vec<Value> = rows
            .iter()
            .map(|(_, latest, aggregates, _)| {
                if which == 0 {
                    latest.clone()
                } else {
                    aggregates.clone()
                }
            })
            .collect();
        let (status, answered) =
            call(&router, "POST", uri, Some(json!({ "entries": entries }))).await;
        assert_eq!(
            status, 200,
            "{operation}: a per-entry failure is reported in the body, got {status} {answered}"
        );
        for (case, latest, _, expected) in &rows {
            let entry_id = latest["entryId"].as_str().expect("an entryId");
            let reported = answered["errorEntries"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .find(|reported| reported["entryId"] == entry_id)
                .unwrap_or_else(|| {
                    panic!("{operation} case {case:?}: no error entry for {entry_id} in {answered}")
                });
            assert_eq!(
                reported["errorCode"].as_str().unwrap_or(""),
                "ResourceNotFoundException",
                "{operation} case {case:?}: expected the not-found code, got {reported}"
            );
            assert_eq!(
                reported["errorMessage"].as_str().unwrap_or(""),
                expected,
                "{operation} case {case:?}: expected {expected:?}, got {reported}"
            );
        }
    }
}

#[tokio::test]
async fn the_alias_addressed_write_path_words_an_absent_stream_the_same_way() {
    let router = router();
    let model_id = create_model(
        &router,
        json!({
            "assetModelName": "Turbine",
            "assetModelProperties": [
                {"name": "Temperature", "dataType": "DOUBLE", "type": {"measurement": {}}}
            ]
        }),
    )
    .await;
    let asset_id = create_asset(
        &router,
        json!({ "assetName": "Turbine1", "assetModelId": model_id }),
    )
    .await;
    let (status, described) = call(&router, "GET", &format!("/assets/{asset_id}"), None).await;
    assert_eq!(status, 200, "DescribeAsset: got {status} {described}");
    let property_id = described["assetProperties"][0]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("no materialised property in {described}"))
        .to_string();

    // `AssociateTimeSeriesToAssetProperty` BINDS an existing stream rather than
    // creating one, so an alias that names none is the same absence the readers
    // answer — and the asset and the property both resolve here, so the alias is
    // the only thing missing.
    let aliases = [
        ("a slash-separated alias", UNKNOWN_ALIAS.to_string()),
        (
            "an opc-ua style alias",
            "nsu=http://example.com;s=NoSuch".to_string(),
        ),
    ];
    for (case, alias) in &aliases {
        let expected = data_alias_absence(alias);
        let (status, answered) = call(
            &router,
            "POST",
            &format!(
                "/timeseries/associate?alias={alias}&assetId={asset_id}\
                 &propertyId={property_id}"
            ),
            None,
        )
        .await;
        assert_eq!(
            status, 404,
            "case {case:?}: an absent stream is a 404, got {status} {answered}"
        );
        assert_eq!(
            error_code(&answered),
            "ResourceNotFoundException",
            "case {case:?}: expected ResourceNotFoundException, got {answered}"
        );
        assert_eq!(
            error_message(&answered),
            expected,
            "case {case:?}: expected {expected:?}, got {:?}",
            error_message(&answered)
        );
    }
}

#[tokio::test]
async fn each_association_operation_words_an_absent_hierarchy_as_the_fact_it_reports() {
    let router = router();
    let model_id = create_model(
        &router,
        json!({ "assetModelName": "Boiler", "assetModelProperties": [] }),
    )
    .await;
    let parent = create_asset(
        &router,
        json!({ "assetName": "Parent", "assetModelId": model_id }),
    )
    .await;
    let child = create_asset(
        &router,
        json!({ "assetName": "Child", "assetModelId": model_id }),
    )
    .await;

    // Both label forms a `hierarchyId` may take, on both operations. The two
    // operations report DIFFERENT facts about the same request, so they word it
    // differently: the forward operation says the hierarchy the request names is
    // not one the asset has (a statement about the request, 400), while the
    // removal says there is no such hierarchy to remove a child from (404).
    let labels = [
        ("a raw id", UNKNOWN_ID.to_string()),
        ("an externalId label", "externalId:no_such_hierarchy".to_string()),
    ];
    for (case, hierarchy) in &labels {
        let (status, answered) = call(
            &router,
            "POST",
            &format!("/assets/{parent}/associate"),
            Some(json!({ "hierarchyId": hierarchy, "childAssetId": child })),
        )
        .await;
        let expected = format!("Given HierarchyId {hierarchy} not present in the Asset {parent}");
        assert_eq!(
            status, 400,
            "case {case:?} on associate: a hierarchy the asset has not got is a 400, \
             got {status} {answered}"
        );
        assert_eq!(
            error_message(&answered),
            expected,
            "case {case:?} on associate: expected {expected:?}, got {:?}",
            error_message(&answered)
        );

        let (status, answered) = call(
            &router,
            "POST",
            &format!("/assets/{parent}/disassociate"),
            Some(json!({ "hierarchyId": hierarchy, "childAssetId": child })),
        )
        .await;
        let expected = format!("A hierarchy with ID {hierarchy} doesn't exist");
        assert_eq!(
            status, 404,
            "case {case:?} on disassociate: an absent hierarchy is a 404, \
             got {status} {answered}"
        );
        assert_eq!(
            error_message(&answered),
            expected,
            "case {case:?} on disassociate: expected {expected:?}, got {:?}",
            error_message(&answered)
        );
    }
}

#[tokio::test]
async fn a_uniqueness_collision_names_the_dimension_that_collided() {
    let router = router();
    let model_id = create_model(
        &router,
        json!({ "assetModelName": "Boiler", "assetModelProperties": [] }),
    )
    .await;
    let holder = create_asset(
        &router,
        json!({
            "assetName": "Boiler1",
            "assetModelId": model_id,
            "assetExternalId": "boiler_one"
        }),
    )
    .await;
    let other = create_asset(
        &router,
        json!({ "assetName": "Boiler2", "assetModelId": model_id }),
    )
    .await;
    let composite_model = create_model(
        &router,
        json!({ "assetModelName": "Composites", "assetModelProperties": [] }),
    )
    .await;
    let taken_composite_id = "12345678-1234-4234-8234-123456789abc";
    let (status, created) = call(
        &router,
        "POST",
        &format!("/asset-models/{composite_model}/composite-models"),
        Some(json!({
            "assetModelCompositeModelName": "Taken",
            "assetModelCompositeModelType": "CUSTOM",
            "assetModelCompositeModelId": taken_composite_id
        })),
    )
    .await;
    assert_eq!(
        status, 202,
        "the first composite model: got {status} {created}"
    );
    // A second asset model, so one row can collide with a composite-model id held
    // by a DIFFERENT model: the id has to be unique across every stored model.
    let stranger_model = create_model(
        &router,
        json!({ "assetModelName": "OtherComposites", "assetModelProperties": [] }),
    )
    .await;
    let (status, gateway) = call(
        &router,
        "POST",
        "/20200301/gateways",
        Some(json!({
            "gatewayName": "the-one-gateway",
            "gatewayPlatform": { "greengrassV2": { "coreDeviceThingName": "core-device-one" } }
        })),
    )
    .await;
    assert_eq!(status, 201, "the first gateway: got {status} {gateway}");
    let gateway_id = gateway["gatewayId"].as_str().unwrap_or("").to_string();

    // Rows differ in the resource, the DIMENSION that collided and the operation
    // that refused: the wording follows the dimension, not the operation.
    // (case, method, uri, body, expected message, the resource the refusal points at)
    let rows: Vec<(&str, &str, String, Value, String, String)> = vec![
        (
            "UpdateAsset reassigning an externalId another asset holds",
            "PUT",
            format!("/assets/{other}"),
            json!({ "assetName": "Boiler2", "assetExternalId": "boiler_one" }),
            "Another asset is already using the same externalId".to_string(),
            holder.clone(),
        ),
        (
            "CreateAsset claiming an externalId another asset holds",
            "POST",
            "/assets".to_string(),
            json!({
                "assetName": "Boiler3",
                "assetModelId": model_id,
                "assetExternalId": "boiler_one"
            }),
            "Another asset is already using the same externalId".to_string(),
            holder.clone(),
        ),
        (
            "CreateAsset claiming an assetId another asset holds",
            "POST",
            "/assets".to_string(),
            json!({ "assetName": "Boiler4", "assetModelId": model_id, "assetId": holder }),
            "Another asset is already using the same ID".to_string(),
            holder.clone(),
        ),
        (
            "CreateGateway claiming a gatewayName another gateway holds",
            "POST",
            "/20200301/gateways".to_string(),
            json!({
                "gatewayName": "the-one-gateway",
                "gatewayPlatform": { "greengrassV2": { "coreDeviceThingName": "core-device-two" } }
            }),
            "Another gateway is already using the same name".to_string(),
            gateway_id.clone(),
        ),
        (
            "CreateAssetModelCompositeModel claiming an id another composite model holds",
            "POST",
            format!("/asset-models/{composite_model}/composite-models"),
            json!({
                "assetModelCompositeModelName": "Second",
                "assetModelCompositeModelType": "CUSTOM",
                "assetModelCompositeModelId": taken_composite_id
            }),
            "Another composite model is already using the same ID".to_string(),
            // A composite model carries no ARN of its own, so this refusal points at
            // the asset model the request addressed, which is also the model holding
            // the taken id here.
            composite_model.clone(),
        ),
        (
            "CreateAssetModelCompositeModel claiming an id another model's composite model holds",
            "POST",
            format!("/asset-models/{stranger_model}/composite-models"),
            json!({
                "assetModelCompositeModelName": "Third",
                "assetModelCompositeModelType": "CUSTOM",
                "assetModelCompositeModelId": taken_composite_id
            }),
            "Another composite model is already using the same ID".to_string(),
            // The holder is another asset model this time, and the refusal still
            // points at the asset model the request addressed — the only one it can
            // name an ARN for — so this row distinguishes the two.
            stranger_model.clone(),
        ),
        (
            "CreateAssetModel claiming an assetModelName another asset model holds",
            "POST",
            "/asset-models".to_string(),
            json!({ "assetModelName": "Boiler", "assetModelProperties": [] }),
            "Another asset model is already using the same name".to_string(),
            model_id.clone(),
        ),
        (
            "UpdateAssetModel renaming onto a name another asset model holds",
            "PUT",
            format!("/asset-models/{stranger_model}"),
            json!({ "assetModelName": "Boiler" }),
            "Another asset model is already using the same name".to_string(),
            model_id.clone(),
        ),
    ];

    for (case, method, uri, body, expected, points_at) in &rows {
        let (status, answered) = call(&router, method, uri, Some(body.clone())).await;
        assert_eq!(
            status, 409,
            "case {case:?}: a uniqueness collision is a 409, got {status} {answered}"
        );
        assert_eq!(
            error_code(&answered),
            "ResourceAlreadyExistsException",
            "case {case:?}: expected ResourceAlreadyExistsException, got {answered}"
        );
        assert_eq!(
            error_message(&answered),
            expected,
            "case {case:?}: expected {expected:?}, got {:?}",
            error_message(&answered)
        );
        assert_eq!(
            answered["resourceId"].as_str().unwrap_or(""),
            points_at,
            "case {case:?}: the refusal must point at the resource that already holds the \
             dimension, got {answered}"
        );
    }

    // The refused update wrote nothing: the asset that collided still carries no
    // external id, so the wording above is a refusal and not a report.
    let (status, described) = call(&router, "GET", &format!("/assets/{other}"), None).await;
    assert_eq!(status, 200, "DescribeAsset: got {status} {described}");
    assert_eq!(
        described.get("assetExternalId").and_then(Value::as_str),
        None,
        "a refused update must not assign the external id, got {described}"
    );
}

// =============================================================================
// 3. Every other refusal is worded as the SERVICE words it
// =============================================================================

/// The code this service answers a request that broke one of its own rules with
/// ("The request isn't valid …", `smithy_query(query="shape",
/// shape="InvalidRequestException")`).
const INVALID_REQUEST: &str = "InvalidRequestException";

/// The code a quota refusal of this service carries
/// (`smithy_query(query="operation", operation="TagResource")`: `httpError` 410).
const LIMIT_EXCEEDED: &str = "LimitExceededException";

/// The code an absent resource is answered with
/// (`smithy_query(query="shape", shape="ResourceNotFoundException")`:
/// `httpError` 404).
const NOT_FOUND: &str = "ResourceNotFoundException";

/// How this service answers `method uri body`: the status, the error code and the
/// message, so one row asserts all three.
async fn answered(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (u16, String, String) {
    let (status, answer) = call(router, method, uri, body).await;
    (
        status,
        error_code(&answer).to_string(),
        error_message(&answer).to_string(),
    )
}

/// The sentence a `TagResource` call that would carry a resource past the
/// per-resource tag quota is refused with, written out by hand as the oracle.
///
/// AWS states the QUOTA and nothing of the request that met it: the only number in
/// it is the ceiling itself — `TagMap`'s `@length` maximum in this service's model
/// (`smithy_query(query="shape", shape="TagMap")`), which is the per-resource
/// quota too — and no resulting count, resource, member or ARN appears.
const TAG_QUOTA_REFUSAL: &str = "Only 50 user tags are allowed on the resource";

#[tokio::test]
async fn the_tag_quota_refusal_states_the_quota_and_nothing_of_the_request() {
    let router = router();

    // (case, the kind of resource, the batches that fill it, how many keys the
    // refused call carries). The rows differ along what the rule generalises over:
    // which kind of resource holds the tags, HOW the quota was reached, and how
    // big the call that meets it is — none of which the sentence states.
    let rows: [(&str, &str, &[usize], usize); 4] = [
        ("an asset model filled in one call", "asset-model", &[50], 1),
        ("an asset filled in one call", "asset", &[50], 1),
        (
            "a gateway filled across three calls",
            "gateway",
            &[20, 20, 10],
            1,
        ),
        (
            "an asset model, then ten more keys at once",
            "asset-model",
            &[50],
            10,
        ),
    ];

    for (at, (case, kind, batches, overflow)) in rows.iter().enumerate() {
        let arn = create_resource(&router, kind, &format!("quota-{at}")).await;
        let total: usize = batches.iter().sum();
        let filled = generated_pairs(total);
        let mut written = 0;
        for size in batches.iter() {
            let (status, body) =
                tag_resource(&router, &arn, tags_json(&filled[written..written + size])).await;
            assert_eq!(
                status, 200,
                "case {case:?}: a batch of {size} tags must be accepted, got {status} {body}"
            );
            written += size;
        }

        // Every key here is one the resource does not hold, so the call is
        // well-formed — far inside `TagMap`'s own bound — and what it meets is the
        // resource's accumulated-count quota.
        let over: Vec<(String, String)> = (0..*overflow)
            .map(|at| (format!("over{at:03}"), "x".to_string()))
            .collect();
        let (status, body) = tag_resource(&router, &arn, tags_json(&over)).await;
        assert_eq!(
            (status, error_code(&body)),
            (410, LIMIT_EXCEEDED),
            "case {case:?}: a call past the quota is a 410 {LIMIT_EXCEEDED}, got {status} {body}"
        );
        assert_eq!(
            error_message(&body),
            TAG_QUOTA_REFUSAL,
            "case {case:?}: expected {TAG_QUOTA_REFUSAL:?}, got {:?}",
            error_message(&body)
        );
    }
}

/// The report AWS's request validation states for ONE broken constraint on a
/// COLLECTION member, written out by hand as the oracle: the envelope counts the
/// clause, the clause names the member and the requirement, and NO value is quoted
/// — a map and a list have no scalar rendering, so neither the entry count nor the
/// item count the walk could summarise them by belongs in it.
fn collection_length_report(member: &str, requirement: &str) -> String {
    format!(
        "1 validation error detected: Value at '{member}' failed to satisfy constraint: \
         {requirement}"
    )
}

/// The requirement a collection over its `@length` maximum broke.
fn at_most(max: usize) -> String {
    format!("Member must have length less than or equal to {max}")
}

/// The requirement a collection under its `@length` minimum broke.
fn at_least(min: usize) -> String {
    format!("Member must have length greater than or equal to {min}")
}

#[tokio::test]
async fn a_collection_length_refusal_names_the_member_and_quotes_no_value() {
    let router = router();
    let arn = create_resource(&router, "asset-model", "collection-bounds").await;
    let over_tags = tags_json(&generated_pairs(51));
    let over_keys: Vec<String> = generated_pairs(201)
        .into_iter()
        .map(|(key, _)| key)
        .collect();
    let over_tag_keys = over_keys
        .iter()
        .map(|key| format!("tagKeys={key}"))
        .collect::<Vec<String>>()
        .join("&");

    // The bounds are the model's own: `TagMap` is `@length(min: 1, max: 50)` and
    // `TagKeyList` `@length(min: 0, max: 200)` (`smithy_query(query="shape",
    // shape="TagMap,TagKeyList")`). The rows differ along the KIND of collection (a
    // map in the body, a list in the query string), WHICH bound it broke, and the
    // operation carrying it.
    let rows: Vec<(&str, &str, String, Option<Value>, String)> = vec![
        (
            "a map one entry over its maximum, on the tag write",
            "POST",
            format!("/tags?resourceArn={arn}"),
            Some(json!({ "tags": over_tags.clone() })),
            collection_length_report("tags", &at_most(50)),
        ),
        (
            "a map under its minimum, on the tag write",
            "POST",
            format!("/tags?resourceArn={arn}"),
            Some(json!({ "tags": {} })),
            collection_length_report("tags", &at_least(1)),
        ),
        (
            "a map over its maximum, on the asset-model create",
            "POST",
            "/asset-models".to_string(),
            Some(json!({ "assetModelName": "over-tagged", "tags": over_tags.clone() })),
            collection_length_report("tags", &at_most(50)),
        ),
        (
            "a map over its maximum, on the gateway create",
            "POST",
            "/20200301/gateways".to_string(),
            Some(json!({
                "gatewayName": "over-tagged",
                "gatewayPlatform": {
                    "greengrassV2": { "coreDeviceThingName": "over-tagged-core" }
                },
                "tags": over_tags.clone()
            })),
            collection_length_report("tags", &at_most(50)),
        ),
        (
            "a list one key over its maximum, on the tag removal",
            "DELETE",
            format!("/tags?resourceArn={arn}&{over_tag_keys}"),
            None,
            collection_length_report("tagKeys", &at_most(200)),
        ),
    ];

    for (case, method, uri, body, expected) in &rows {
        let (status, code, message) = answered(&router, method, uri, body.clone()).await;
        assert_eq!(
            (status, code.as_str()),
            (400, INVALID_REQUEST),
            "case {case:?}: a broken constraint is a 400 {INVALID_REQUEST}, got {status} \
             {code} {message:?}"
        );
        assert_eq!(
            &message, expected,
            "case {case:?}: expected {expected:?}, got {message:?}"
        );
    }
}

/// The sentence the operations that address a time series by its `alias` or by the
/// `(assetId, propertyId)` pair refuse a request naming neither form with, written
/// out by hand as the oracle: entirely fixed text, naming the three members the
/// model declares for the two forms and nothing of the request, with no trailing
/// stop.
const IDENTIFY_TIME_SERIES_REFUSAL: &str = "Please provide either alias or assetId and propertyId";

#[tokio::test]
async fn a_request_identifying_no_time_series_states_the_services_sentence() {
    let router = router();

    // All three identifying members are OPTIONAL `@httpQuery` members
    // (`smithy_query(query="operation", operation="DeleteTimeSeries")` and
    // `…="DescribeTimeSeries"`), so the shape admits every combination and the
    // handler enforces the rule. The rows differ along WHICH of them the request
    // carries: none, either half of the pair alone, both forms at once, and a
    // scope named with no identifier at all.
    let forms: Vec<(&str, String)> = vec![
        ("no identifier at all", String::new()),
        ("only the assetId", format!("assetId={UNKNOWN_ID}")),
        ("only the propertyId", format!("propertyId={OTHER_UNKNOWN_ID}")),
        (
            "the alias and half the pair",
            format!("alias={UNKNOWN_ALIAS}&assetId={UNKNOWN_ID}"),
        ),
        (
            "both forms at once",
            format!("alias={UNKNOWN_ALIAS}&assetId={UNKNOWN_ID}&propertyId={OTHER_UNKNOWN_ID}"),
        ),
        (
            "a workspace scope and no identifier",
            format!("workspaceName={UNKNOWN_WORKSPACE}"),
        ),
    ];

    for (operation, method, path) in [
        ("DeleteTimeSeries", "POST", "/timeseries/delete"),
        ("DescribeTimeSeries", "GET", "/timeseries/describe"),
    ] {
        for (case, carried) in &forms {
            let uri = if carried.is_empty() {
                path.to_string()
            } else {
                format!("{path}?{carried}")
            };
            let (status, code, message) = answered(&router, method, &uri, None).await;
            assert_eq!(
                (status, code.as_str()),
                (400, INVALID_REQUEST),
                "case {operation} with {case:?}: a request identifying no series is a 400 \
                 {INVALID_REQUEST}, got {status} {code} {message:?}"
            );
            assert_eq!(
                message, IDENTIFY_TIME_SERIES_REFUSAL,
                "case {operation} with {case:?}: expected \
                 {IDENTIFY_TIME_SERIES_REFUSAL:?}, got {message:?}"
            );
        }
    }
}

/// The workspace the asynchronous rows below start their statements in.
const QUERY_WORKSPACE: &str = "query-refusals";

/// The sentence a statement the query language cannot be READ as is refused with,
/// written out by hand as the oracle: the language the service names and the
/// offending input quoted. Nothing of the reader this emulator embeds belongs in
/// it — no library name, no token name, no line or column.
fn unreadable_statement_refusal(offending: &str) -> String {
    format!("Invalid SiteWiseQL Query statement: no viable alternative at input '{offending}'")
}

#[tokio::test]
async fn a_statement_the_query_language_cannot_read_states_the_services_sentence() {
    let router = router();
    create_workspace(&router, QUERY_WORKSPACE).await;

    // The rows differ along HOW the statement fails to read — a word that is no
    // keyword, a select list left out, a clause left open, an ordering with
    // nothing to order by, a string never closed (which the LEXER refuses, not the
    // parser), a bracket that closes nothing — and along the whitespace around it,
    // since the offending input quoted back is the statement itself.
    let statements: [(&str, &str); 8] = [
        ("a word that is no keyword", "SELEKT * FRUM asset WHERE"),
        ("a table name left out", "SELECT * FROM"),
        (
            "a comparison with no right-hand side",
            "SELECT * FROM asset WHERE 1 =",
        ),
        ("a where clause with no predicate", "SELECT * FROM asset WHERE"),
        (
            "an ordering with nothing to order by",
            "SELECT * FROM asset ORDER",
        ),
        (
            "a string that is never closed",
            "SELECT * FROM asset WHERE asset_name = 'boiler",
        ),
        ("a bracket that closes nothing", "SELECT * FROM asset)"),
        (
            "whitespace around a statement that is no statement",
            "   SELEKT * FRUM asset   ",
        ),
    ];

    for (case, statement) in statements {
        let expected = unreadable_statement_refusal(statement.trim());

        let (status, body) = query(&router, statement).await;
        assert_eq!(
            (status, error_code(&body)),
            (400, INVALID_REQUEST),
            "case {case:?}: ExecuteQuery must refuse it with a 400 {INVALID_REQUEST}, got \
             {status} {body}"
        );
        assert_eq!(
            error_message(&body),
            expected,
            "case {case:?}: ExecuteQuery: expected {expected:?}, got {:?}",
            error_message(&body)
        );

        // The other operation that reads a statement reads it through the one
        // query engine this service has, so it refuses it in the same words.
        let (status, body) = start_in(&router, QUERY_WORKSPACE, statement, None).await;
        assert_eq!(
            (status, error_code(&body)),
            (400, INVALID_REQUEST),
            "case {case:?}: StartQuery must refuse it with a 400 {INVALID_REQUEST}, got \
             {status} {body}"
        );
        assert_eq!(
            error_message(&body),
            expected,
            "case {case:?}: StartQuery: expected {expected:?}, got {:?}",
            error_message(&body)
        );
    }
}

/// The subject a refusal about a device that is an IoT Core thing names: a
/// Greengrass V2 Core Device and a Siemens Industrial Edge gateway are both
/// addressed by the name of the IoT Core thing standing for them, so the service
/// names the two together.
const CORE_DEVICE_SUBJECT: &str = "Core Device/IoT Core Thing";

/// The subject a refusal about a legacy Greengrass V1 platform's device names:
/// that platform addresses a Greengrass group rather than an IoT Core thing.
const GREENGRASS_GROUP_SUBJECT: &str = "Greengrass Group";

/// The sentence a gateway create naming a device another gateway already runs on
/// is refused with, written out by hand as the oracle: the subject is the
/// EXTERNALLY owned thing that holds the claim and the variable part is that
/// thing's identifier as the request carried it, so no request member path appears.
fn device_taken_refusal(subject: &str, device: &str) -> String {
    format!("{subject}: {device} is already associated with a SiteWise Gateway.")
}

#[tokio::test]
async fn a_claimed_gateway_device_refusal_names_the_device_that_holds_the_claim() {
    let router = router();
    let group_arn = format!(
        "arn:aws:greengrass:{REGION}:{}:/greengrass/groups/g-legacy",
        engine::EMULATOR_ACCOUNT_ID
    );

    // The rows differ along the platform the device is named by
    // (`smithy_query(query="shape", shape="GatewayPlatform")`: `greengrassV2`'s
    // `coreDeviceThingName`, `siemensIE`'s `iotCoreThingName` and the legacy
    // `greengrass` group ARN) and along the FORM of the identifier, which the
    // sentence takes from the request.
    let rows: Vec<(&str, Value, String)> = vec![
        (
            "a Greengrass V2 core device",
            json!({ "greengrassV2": { "coreDeviceThingName": "turbine-core-1" } }),
            device_taken_refusal(CORE_DEVICE_SUBJECT, "turbine-core-1"),
        ),
        (
            "a core device whose name carries a colon and an underscore",
            json!({ "greengrassV2": { "coreDeviceThingName": "site:north_core-2" } }),
            device_taken_refusal(CORE_DEVICE_SUBJECT, "site:north_core-2"),
        ),
        (
            "a Siemens Industrial Edge IoT Core thing",
            json!({ "siemensIE": { "iotCoreThingName": "edge-thing-3" } }),
            device_taken_refusal(CORE_DEVICE_SUBJECT, "edge-thing-3"),
        ),
        (
            "a legacy Greengrass group",
            json!({ "greengrass": { "groupArn": group_arn.clone() } }),
            device_taken_refusal(GREENGRASS_GROUP_SUBJECT, &group_arn),
        ),
    ];

    for (at, (case, platform, expected)) in rows.iter().enumerate() {
        let holder = json!({
            "gatewayName": format!("holder-{at}"),
            "gatewayPlatform": platform.clone()
        });
        let (status, created) = call(&router, "POST", "/20200301/gateways", Some(holder)).await;
        assert_eq!(
            status, 201,
            "case {case:?}: the first gateway must be created, got {status} {created}"
        );

        // A second gateway, under a name of its own, on the device the first one
        // already runs on: the collision is the DEVICE, not this gateway's name.
        let claimant = json!({
            "gatewayName": format!("claimant-{at}"),
            "gatewayPlatform": platform.clone()
        });
        let (status, code, message) =
            answered(&router, "POST", "/20200301/gateways", Some(claimant)).await;
        assert_eq!(
            (status, code.as_str()),
            (400, INVALID_REQUEST),
            "case {case:?}: a claimed device is a 400 {INVALID_REQUEST}, got {status} {code} \
             {message:?}"
        );
        assert_eq!(
            &message, expected,
            "case {case:?}: expected {expected:?}, got {message:?}"
        );
    }
}

/// One batch operation of the data endpoint: its name, where the model binds it,
/// the per-request entry cap its `entries` member documents, and how to build the
/// n-th entry of a request to it.
struct Batch {
    operation: &'static str,
    uri: &'static str,
    /// Source: the `entries` member's documentation —
    /// `smithy_query(query="operation", operation="<operation>")`: "up to 128
    /// entries per request" for the latest-value read, "up to 16" for the history
    /// and the aggregate read, "up to 10" for the write.
    cap: usize,
    entry: fn(usize) -> Value,
}

/// The four batch operations of the data endpoint, each with a cap of its own, so
/// no row can pass by matching a single hard-coded limit.
fn batches() -> Vec<Batch> {
    vec![
        Batch {
            operation: "BatchGetAssetPropertyValue",
            uri: "/properties/batch/latest",
            cap: 128,
            entry: |at| json!({ "entryId": format!("e{at}"), "propertyAlias": absent_alias(at) }),
        },
        Batch {
            operation: "BatchGetAssetPropertyValueHistory",
            uri: "/properties/batch/history",
            cap: 16,
            entry: |at| json!({ "entryId": format!("e{at}"), "propertyAlias": absent_alias(at) }),
        },
        Batch {
            operation: "BatchGetAssetPropertyAggregates",
            uri: "/properties/batch/aggregates",
            cap: 16,
            entry: |at| {
                json!({
                    "entryId": format!("e{at}"),
                    "propertyAlias": absent_alias(at),
                    "aggregateTypes": ["COUNT"],
                    "resolution": "1m",
                    "startDate": 1_767_225_600_i64,
                    "endDate": 1_767_312_000_i64,
                })
            },
        },
        Batch {
            operation: "BatchPutAssetPropertyValue",
            uri: "/properties",
            cap: 10,
            entry: |at| {
                json!({
                    "entryId": format!("e{at}"),
                    "propertyAlias": absent_alias(at),
                    "propertyValues": [{
                        "value": { "doubleValue": 1.5 },
                        "timestamp": { "timeInSeconds": now_seconds(), "offsetInNanos": 0 },
                    }],
                })
            },
        },
    ]
}

/// An alias nothing stands under, one per entry position of a batch.
fn absent_alias(at: usize) -> String {
    format!("/suite/absent/stream-{at}")
}

/// The sentence a batch over its entry cap is refused with, written out by hand
/// as the oracle: fixed text apart from the cap, which is the operation's own
/// documented per-request entry limit — never a count taken from the request.
fn limit_sentence(cap: usize) -> String {
    format!("Limit has been reached. Maximum allowed limit is {cap} entries per request.")
}

#[tokio::test]
async fn a_batch_over_its_entry_cap_states_the_services_limit_sentence() {
    let router = router();

    for batch in batches() {
        let expected = limit_sentence(batch.cap);
        // One past the cap, and well past it: the sentence is the same, and
        // neither count reaches the caller.
        for count in [batch.cap + 1, batch.cap * 2] {
            let entries: Vec<Value> = (0..count).map(batch.entry).collect();
            let case = format!("{} with {count} entries", batch.operation);
            let (status, refusal) = call(
                &router,
                "POST",
                batch.uri,
                Some(json!({ "entries": entries })),
            )
            .await;
            assert_eq!(
                (status, error_code(&refusal)),
                (400, INVALID_REQUEST),
                "case {case:?}: a batch over its cap is refused whole with a 400 \
                 {INVALID_REQUEST}, got {status} {refusal}"
            );
            assert_eq!(
                error_message(&refusal),
                expected,
                "case {case:?}: expected {expected:?}, got {:?}",
                error_message(&refusal)
            );
            assert!(
                !error_message(&refusal).contains(&count.to_string()),
                "case {case:?}: the sentence states the cap, not the submitted count, got {:?}",
                error_message(&refusal)
            );
            // Refused WHOLE: no entry of the request is reported in any form.
            for member in ["errorEntries", "successEntries", "skippedEntries"] {
                assert!(
                    refusal.get(member).is_none(),
                    "case {case:?}: a whole-batch refusal reports no {member}, got {refusal}"
                );
            }
        }

        // Exactly AT the cap is not that refusal: the request is answered, each of
        // its entries reported as what it resolves to.
        let entries: Vec<Value> = (0..batch.cap).map(batch.entry).collect();
        let case = format!("{} with {} entries", batch.operation, batch.cap);
        let (status, answer) = call(
            &router,
            "POST",
            batch.uri,
            Some(json!({ "entries": entries })),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: a batch AT its cap is answered, got {status} {answer}"
        );
    }
}

/// The sentence a batch read refuses an `entries` list naming NOTHING with,
/// written out by hand as the oracle: the validation framework's size-constraint
/// form over the collection — the collection, the constraint class and the
/// minimum one request must satisfy — and nothing of the request, since a list
/// that names nothing has no value for a clause to quote.
///
/// A different refusal from the cap sentence — a batch that asks for nothing has
/// reached no limit — and one sentence for every batch read, so the family cannot
/// answer an empty batch three ways.
const EMPTY_BATCH_REFUSAL: &str =
    "Entries size failed to satisfy constraint: Must be at least 1 entry per request.";

/// What a request to `operation` carries BESIDE the empty `entries` list, so the
/// rows below span the forms such a request takes rather than the one an issue
/// recorded: nothing else at all, a `nextToken` of the modelled form that no walk
/// of this service issued, and — for the readers that model one — a page size.
///
/// `maxResults` is bound by the history and the aggregate reader only; the
/// latest-value read binds no such member
/// (`smithy_query(query="operation", operation="BatchGetAssetPropertyValue")`),
/// so the rows carrying a page size are those two readers'.
///
/// Every row is refused by the same sentence: what the list itself must carry is
/// a requirement on the list, so nothing else the request holds changes it.
fn empty_batch_requests(operation: &str) -> Vec<(&'static str, Value)> {
    let mut rows = vec![
        ("nothing but the empty list", json!({ "entries": [] })),
        (
            "a token beside it",
            json!({ "entries": [], "nextToken": "QUFBQQ==" }),
        ),
    ];
    if operation != "BatchGetAssetPropertyValue" {
        rows.push((
            "the smallest page size beside it",
            json!({ "entries": [], "maxResults": 1 }),
        ));
        rows.push((
            "a large page size beside it",
            json!({ "entries": [], "maxResults": 1000 }),
        ));
    }
    rows
}

#[tokio::test]
async fn a_batch_read_naming_no_entry_states_the_collections_size_constraint() {
    let router = router();

    // The READS of the family: the write's entries are what it stores, so it is
    // not one of these rows.
    for batch in batches()
        .into_iter()
        .filter(|batch| batch.operation != "BatchPutAssetPropertyValue")
    {
        for (shape, body) in empty_batch_requests(batch.operation) {
            let case = format!("{} with no entry, {shape}", batch.operation);
            let (status, code, message) =
                answered(&router, "POST", batch.uri, Some(body)).await;
            assert_eq!(
                (status, code.as_str()),
                (400, INVALID_REQUEST),
                "case {case:?}: a batch naming no entry is a 400 {INVALID_REQUEST}, \
                 got {status} {code} {message:?}"
            );
            assert_eq!(
                message, EMPTY_BATCH_REFUSAL,
                "case {case:?}: expected {EMPTY_BATCH_REFUSAL:?}, got {message:?}"
            );
            assert_ne!(
                message,
                limit_sentence(batch.cap),
                "case {case:?}: an empty batch has reached no limit, got {message:?}"
            );
            assert!(
                !message.contains(&batch.cap.to_string()),
                "case {case:?}: the sentence states the minimum, not the operation's \
                 cap, got {message:?}"
            );
        }
    }
}

/// The aliases the rows below drive, spanning the FORMS the modelled
/// `PropertyAlias` admits (`smithy_query(query="shape", shape="PropertyAlias")`
/// bounds its length and nothing else): a slash-separated data-stream path, a
/// path carrying a dot, and the OPC-UA node form.
fn absent_aliases() -> Vec<(&'static str, &'static str)> {
    vec![
        ("a slash-separated path", "/plant/line-4/press/temp"),
        ("a path carrying a dot", "/plant/line-4/press.temp"),
        ("an opc-ua node form", "nsu=http://example.com;s=Missing"),
    ]
}

#[tokio::test]
async fn the_single_reads_word_an_unresolvable_alias_as_an_absent_property() {
    let router = router();

    for (form, alias) in absent_aliases() {
        let expected = alias_property_absence(alias);
        // Every read of the data endpoint that addresses a property by its alias.
        let reads: Vec<(&str, String)> = vec![
            (
                "GetAssetPropertyValue",
                format!("/properties/latest?propertyAlias={alias}"),
            ),
            (
                "GetAssetPropertyValueHistory",
                format!("/properties/history?propertyAlias={alias}"),
            ),
            (
                "GetAssetPropertyAggregates",
                format!(
                    "/properties/aggregates?propertyAlias={alias}\
                     &aggregateTypes=COUNT&resolution=1m&{WINDOW}"
                ),
            ),
            (
                "GetInterpolatedAssetPropertyValues",
                format!(
                    "/properties/interpolated?propertyAlias={alias}\
                     &startTimeInSeconds=1000&endTimeInSeconds=1100&intervalInSeconds=10\
                     &quality=GOOD&type=LINEAR_INTERPOLATION"
                ),
            ),
        ];
        for (operation, uri) in reads {
            let case = format!("{operation}, {form}");
            let (status, code, message) = answered(&router, "GET", &uri, None).await;
            assert_eq!(
                (status, code.as_str()),
                (404, NOT_FOUND),
                "case {case:?}: an alias that names no property is a 404 {NOT_FOUND}, \
                 got {status} {code} {message:?}"
            );
            assert_eq!(
                message, expected,
                "case {case:?}: expected {expected:?}, got {message:?}"
            );
        }
    }
}

#[tokio::test]
async fn every_batch_read_entry_words_an_unresolvable_alias_as_an_absent_property() {
    let router = router();

    for (form, alias) in absent_aliases() {
        let expected = alias_property_absence(alias);
        // The three batch READS, each with the one entry its shape requires, under
        // an entry id the answer has to echo back.
        let reads: Vec<(&str, &str, Value)> = vec![
            (
                "BatchGetAssetPropertyValue",
                "/properties/batch/latest",
                json!({ "entryId": "only-entry", "propertyAlias": alias }),
            ),
            (
                "BatchGetAssetPropertyValueHistory",
                "/properties/batch/history",
                json!({ "entryId": "only-entry", "propertyAlias": alias }),
            ),
            (
                "BatchGetAssetPropertyAggregates",
                "/properties/batch/aggregates",
                json!({
                    "entryId": "only-entry",
                    "propertyAlias": alias,
                    "aggregateTypes": ["COUNT"],
                    "resolution": "1m",
                    "startDate": 1_767_225_600_i64,
                    "endDate": 1_767_312_000_i64,
                }),
            ),
        ];
        for (operation, uri, entry) in reads {
            let case = format!("{operation}, {form}");
            let (status, answer) =
                call(&router, "POST", uri, Some(json!({ "entries": [entry] }))).await;
            assert_eq!(
                status, 200,
                "case {case:?}: a per-entry failure is reported in the body, \
                 got {status} {answer}"
            );
            let reported = answer["errorEntries"]
                .as_array()
                .and_then(|entries| entries.first().cloned())
                .unwrap_or_else(|| panic!("case {case:?}: no error entry in {answer}"));
            assert_eq!(
                reported["entryId"].as_str().unwrap_or(""),
                "only-entry",
                "case {case:?}: the entry's own id is echoed, got {reported}"
            );
            assert_eq!(
                reported["errorCode"].as_str().unwrap_or(""),
                NOT_FOUND,
                "case {case:?}: expected {NOT_FOUND}, got {reported}"
            );
            assert_eq!(
                reported["errorMessage"].as_str().unwrap_or(""),
                expected,
                "case {case:?}: expected {expected:?}, got {reported}"
            );
        }
    }
}

#[tokio::test]
async fn the_control_plane_keeps_its_own_sentence_for_the_same_alias() {
    let router = router();

    // The data endpoint's sentence is about the PROPERTY an alias stands for; the
    // control plane addresses the stream itself, as a `dataAlias` of the account
    // the lookup ran in, and goes on saying so.
    for (form, alias) in absent_aliases() {
        let expected = data_alias_absence(alias);
        let (status, code, message) = answered(
            &router,
            "GET",
            &format!("/timeseries/describe?alias={alias}"),
            None,
        )
        .await;
        assert_eq!(
            (status, code.as_str()),
            (404, NOT_FOUND),
            "case DescribeTimeSeries, {form}: got {status} {code} {message:?}"
        );
        assert_eq!(
            message, expected,
            "case DescribeTimeSeries, {form}: expected {expected:?}, got {message:?}"
        );
    }
}

/// The sentence a listing of ALL assets that names no asset model is refused
/// with, written out by hand as the oracle: entirely fixed text, with the
/// service's own spelling of the member and nothing of the request.
const ASSET_MODEL_ID_REQUIRED_REFUSAL: &str = "AssetModelID is required when listing ALL assets.";

/// The report a request parameter over a ceiling the SERVICE documents is refused
/// with where the request carried that parameter in its BODY, written out by hand as
/// the oracle: AWS's own parameter-constraint sentence, which names the parameter and
/// the limit it may not exceed — written as the decimal such a constraint carries —
/// and nothing of the value the request sent. A ceiling the model does not declare is
/// no part of the framework's request-validation report
/// (the `data_endpoint_refusals` suite next door pins that dialect over the
/// constraints the model DOES declare).
fn parameter_at_most(parameter: &str, maximum: i32) -> String {
    let limit = f64::from(maximum);
    format!("Input parameter {parameter} failed to satisfy constraint: Must be at most {limit:.1}.")
}

/// The report the same ceiling is refused with where the model has the request carry
/// the member in the URI's QUERY STRING, written out by hand as the oracle: the
/// frontend that parses the URI holds the value to the ceiling as though the model
/// declared it, so the refusal is the framework's own report — the envelope counting
/// its one clause, the value it rejected quoted at the member, and the bound stated as
/// a `@range` maximum is.
fn member_at_most(member: &str, maximum: i32, asked: i32) -> String {
    format!(
        "1 validation error detected: Value '{asked}' at '{member}' failed to satisfy \
         constraint: Member must have value less than or equal to {maximum}"
    )
}

#[tokio::test]
async fn a_max_results_over_a_documented_ceiling_states_the_report_of_the_frontend_that_read_it() {
    let router = router();

    // Every read that documents a `maxResults` ceiling of its own, the ceiling it
    // documents, and whether the model has the request carry `maxResults` in the
    // URI's query string. Source: each operation's `maxResults` member
    // (`smithy_query(query="operation", operation="<operation>")`) — "The maximum
    // value of maxResults is 20000" for the two history reads, 4000 for the batch
    // aggregate read and 2500 for the single one, each `@httpQuery`-bound on the
    // single reads and body-borne on the batch ones; the model carries only the
    // minimum, so the ceiling is the handler's to enforce.
    let readers: Vec<(&str, &str, &str, Option<Value>, i32)> = vec![
        (
            "BatchGetAssetPropertyValueHistory",
            "POST",
            "/properties/batch/history",
            Some(json!({
                "entries": [{ "entryId": "e0", "propertyAlias": absent_alias(0) }],
            })),
            20_000,
        ),
        (
            "BatchGetAssetPropertyAggregates",
            "POST",
            "/properties/batch/aggregates",
            Some(json!({
                "entries": [{
                    "entryId": "e0",
                    "propertyAlias": absent_alias(0),
                    "aggregateTypes": ["COUNT"],
                    "resolution": "1m",
                    "startDate": 1_767_225_600_i64,
                    "endDate": 1_767_312_000_i64,
                }],
            })),
            4_000,
        ),
        (
            "GetAssetPropertyValueHistory",
            "GET",
            "/properties/history",
            None,
            20_000,
        ),
        (
            "GetAssetPropertyAggregates",
            "GET",
            "/properties/aggregates",
            None,
            2_500,
        ),
    ];

    for (operation, method, path, body, ceiling) in readers {
        // The published bound, and one past it: at the ceiling the read is
        // answered, past it the report names the member and the ceiling — in the
        // dialect of the frontend that read the member, which is the one that
        // differs between the single reads (query-bound) and the batch ones.
        for (case, asked, refused) in [
            ("at the ceiling", ceiling, false),
            ("one past the ceiling", ceiling + 1, true),
            ("far past the ceiling", ceiling * 3, true),
        ] {
            let expected = match method {
                "GET" => member_at_most("maxResults", ceiling, asked),
                _ => parameter_at_most("maxResults", ceiling),
            };
            let case = format!("{operation}, {case}");
            // The single reads bind `maxResults` as a query member beside the alias
            // and the window; the batch reads carry it in the body beside their
            // entry, so only where it rides differs.
            let (uri, body) = match method {
                "GET" => (
                    format!(
                        "{path}?propertyAlias={}&aggregateTypes=COUNT&resolution=1m&{WINDOW}\
                         &maxResults={asked}",
                        absent_alias(0)
                    ),
                    None,
                ),
                _ => {
                    let mut asking = body.clone().expect("a batch body");
                    asking["maxResults"] = json!(asked);
                    (path.to_string(), Some(asking))
                }
            };
            let (status, code, message) = answered(&router, method, &uri, body).await;
            if refused {
                assert_eq!(
                    (status, code.as_str()),
                    (400, INVALID_REQUEST),
                    "case {case:?}: a maxResults past the ceiling is a 400 \
                     {INVALID_REQUEST}, got {status} {code} {message:?}"
                );
                assert_eq!(
                    message, expected,
                    "case {case:?}: expected {expected:?}, got {message:?}"
                );
            } else {
                // At the ceiling nothing is refused for `maxResults`: the only
                // failure left is the absent stream the row addresses, which the
                // single reads answer as a 404 and the batch reads report per entry.
                assert_ne!(
                    message, expected,
                    "case {case:?}: the ceiling itself is accepted, got {status} \
                     {code} {message:?}"
                );
                assert!(
                    status == 200 || (status == 404 && code == NOT_FOUND),
                    "case {case:?}: expected the read to be served or the stream to be \
                     absent, got {status} {code} {message:?}"
                );
            }
        }
    }
}

/// The report AWS's request validation states for a `maxResults` under the bound
/// the MODEL declares for it, written out by hand as the oracle: the framework's
/// envelope counts the clause, the clause names the member and the bound it broke,
/// and the DATA endpoint — the endpoint the batch reads are hosted on — quotes the
/// value it rejected. Source: each batch read's `maxResults` shape
/// (`smithy_query(query="shape", shape="BatchGetAssetPropertyValueHistoryMaxResults")`
/// and the aggregate read's) — `@range` minimum 1, no maximum.
///
/// The CONTRAST is what this oracle is for: a bound the model carries is reported
/// in this framework report, while a ceiling only the service DOCUMENTS for a member
/// the request carried in its BODY is reported in the service's own parameter
/// sentence ([`parameter_at_most`]). The two templates share a status and an error
/// code, so nothing but the words tells them apart.
fn modelled_minimum_report(asked: i32) -> String {
    format!(
        "1 validation error detected: Value '{asked}' at 'maxResults' failed to satisfy \
         constraint: Member must have value greater than or equal to 1"
    )
}

/// One read whose `maxResults` ceiling is DOCUMENTED rather than modelled and whose
/// request carries that member in its BODY: the operation, where the model binds it,
/// the body of a well-formed request to it (`maxResults` left for the row to set) and
/// the ceiling its documentation states.
///
/// Source: each operation's own `maxResults` member
/// (`smithy_query(query="doc", shape="<operation>Request", member="maxResults")`) —
/// "The maximum value of maxResults is 20000" for the batch history read, "is 4000"
/// for the batch aggregate read, "Maximum is 20000" for the query reader. Each
/// shape carries only the minimum, so no two rows can pass by matching one
/// hard-coded limit. The reads that carry `maxResults` in the URI's QUERY STRING are
/// reported by the frontend that parses it instead ([`member_at_most`]), and are
/// driven by the table above.
fn documented_ceilings() -> Vec<(&'static str, &'static str, Value, i32)> {
    vec![
        (
            "BatchGetAssetPropertyValueHistory",
            "/properties/batch/history",
            json!({ "entries": [{ "entryId": "e0", "propertyAlias": absent_alias(0) }] }),
            20_000,
        ),
        (
            "BatchGetAssetPropertyAggregates",
            "/properties/batch/aggregates",
            json!({
                "entries": [{
                    "entryId": "e0",
                    "propertyAlias": absent_alias(0),
                    "aggregateTypes": ["COUNT"],
                    "resolution": "1m",
                    "startDate": 1_767_225_600_i64,
                    "endDate": 1_767_312_000_i64,
                }],
            }),
            4_000,
        ),
        (
            "ExecuteQuery",
            "/queries/execution",
            json!({ "queryStatement": "SELECT asset_name FROM asset" }),
            20_000,
        ),
    ]
}

#[tokio::test]
async fn a_body_borne_ceiling_is_never_stated_in_the_frameworks_validation_report() {
    let router = router();

    for (operation, uri, body, ceiling) in documented_ceilings() {
        let expected = parameter_at_most("maxResults", ceiling);
        // The values a request can break the ceiling by, spread over the class the
        // rule generalises over: just past it, a little past it, several times past
        // it, and the largest value the member's integer carries. The sentence is the
        // same for every one of them, because it states the requirement rather than
        // reporting the request back.
        for asked in [
            ceiling + 1,
            ceiling + 9,
            ceiling.saturating_mul(3),
            i32::MAX,
        ] {
            let case = format!("{operation} with maxResults {asked}");
            let mut asking = body.clone();
            asking["maxResults"] = json!(asked);
            let (status, refusal) = call(&router, "POST", uri, Some(asking)).await;
            assert_eq!(
                (status, error_code(&refusal)),
                (400, INVALID_REQUEST),
                "case {case:?}: a parameter past a documented ceiling is a 400 \
                 {INVALID_REQUEST}, got {status} {refusal}"
            );
            let message = error_message(&refusal).to_string();
            assert_eq!(
                message, expected,
                "case {case:?}: expected {expected:?}, got {message:?}"
            );
            // The two things that told the service's sentence apart from the
            // framework's report: the report counts its clauses and quotes the value
            // the request sent, and the sentence does neither.
            assert!(
                !message.contains("validation error"),
                "case {case:?}: a ceiling the model does not declare is stated by the \
                 service, not in the framework's validation report, got {message:?}"
            );
            assert!(
                !message.contains(&asked.to_string()),
                "case {case:?}: the sentence states the ceiling and nothing of the value \
                 the request sent, got {message:?}"
            );
            // Refused WHOLE: no part of an answer — no entry of a batch, no row or
            // page of a query — reaches the caller.
            for member in [
                "successEntries",
                "errorEntries",
                "skippedEntries",
                "rows",
                "columns",
                "nextToken",
            ] {
                assert!(
                    refusal.get(member).is_none(),
                    "case {case:?}: a whole-request refusal reports no {member}, got {refusal}"
                );
            }
        }

        // AT the ceiling the parameter is accepted, so whatever the read answers is
        // not that refusal.
        let mut asking = body.clone();
        asking["maxResults"] = json!(ceiling);
        let (status, answer) = call(&router, "POST", uri, Some(asking)).await;
        assert_eq!(
            status, 200,
            "case {operation}, at the ceiling: the ceiling itself is accepted, got \
             {status} {answer}"
        );
        assert_ne!(
            error_message(&answer),
            expected,
            "case {operation}, at the ceiling: got {status} {answer}"
        );
    }
}

#[tokio::test]
async fn a_bound_the_model_declares_keeps_the_frameworks_validation_report() {
    let router = router();

    // The same two batch reads, now breaking the bound their `maxResults` shape
    // DOES declare — the minimum of 1 — so the refusal is the framework's report
    // over that bound rather than the service's ceiling sentence. Driven over every
    // value below the minimum an integer member can carry.
    for (operation, uri, body, ceiling) in documented_ceilings()
        .into_iter()
        .filter(|(operation, ..)| operation.starts_with("BatchGet"))
    {
        for asked in [0, -1, i32::MIN] {
            let case = format!("{operation} with maxResults {asked}");
            let expected = modelled_minimum_report(asked);
            let mut asking = body.clone();
            asking["maxResults"] = json!(asked);
            let (status, refusal) = call(&router, "POST", uri, Some(asking)).await;
            assert_eq!(
                (status, error_code(&refusal)),
                (400, INVALID_REQUEST),
                "case {case:?}: a value under the modelled minimum is a 400 \
                 {INVALID_REQUEST}, got {status} {refusal}"
            );
            let message = error_message(&refusal).to_string();
            assert_eq!(
                message, expected,
                "case {case:?}: expected {expected:?}, got {message:?}"
            );
            assert!(
                !message.contains(&parameter_at_most("maxResults", ceiling)),
                "case {case:?}: a bound the model declares is not stated as a documented \
                 ceiling, got {message:?}"
            );
        }
    }
}

#[tokio::test]
async fn listing_all_assets_without_an_asset_model_states_the_services_sentence() {
    let router = router();
    let model_id = create_model(
        &router,
        json!({
            "assetModelName": "Feeder",
            "assetModelProperties": [
                {"name": "Voltage", "dataType": "DOUBLE", "type": {"measurement": {}}}
            ]
        }),
    )
    .await;

    // The rows differ along HOW the request asks for ALL: by letting the default
    // stand, by naming the filter, and with a paging member beside either form.
    // Source for the filter values: `smithy_query(query="shape",
    // shape="ListAssetsFilter")` — ALL | TOP_LEVEL.
    for (case, uri) in [
        ("no query at all", "/assets".to_string()),
        ("the filter named", "/assets?filter=ALL".to_string()),
        (
            "the filter named beside maxResults",
            "/assets?filter=ALL&maxResults=10".to_string(),
        ),
        (
            "maxResults and the default filter",
            "/assets?maxResults=5".to_string(),
        ),
    ] {
        let (status, code, message) = answered(&router, "GET", &uri, None).await;
        assert_eq!(
            (status, code.as_str()),
            (400, INVALID_REQUEST),
            "case {case:?}: listing ALL with no asset model is a 400 {INVALID_REQUEST}, \
             got {status} {code} {message:?}"
        );
        assert_eq!(
            message, ASSET_MODEL_ID_REQUIRED_REFUSAL,
            "case {case:?}: expected {ASSET_MODEL_ID_REQUIRED_REFUSAL:?}, got {message:?}"
        );
    }

    // The requirement is the ALL filter's: the other filter asks for no model, and
    // a request that does name one is answered.
    for (case, uri) in [
        ("the other filter", "/assets?filter=TOP_LEVEL".to_string()),
        (
            "ALL with a model named",
            format!("/assets?filter=ALL&assetModelId={model_id}"),
        ),
    ] {
        let (status, answer) = call(&router, "GET", &uri, None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the listing to be answered, got {status} {answer}"
        );
    }

    // A model named but absent is the OTHER refusal: the requirement was met, the
    // lookup is what failed.
    let (status, code, message) = answered(
        &router,
        "GET",
        &format!("/assets?filter=ALL&assetModelId={UNKNOWN_ID}"),
        None,
    )
    .await;
    assert_eq!(
        (status, code.as_str()),
        (404, NOT_FOUND),
        "an absent asset model: expected a 404 {NOT_FOUND}, got {status} {code} {message:?}"
    );
}
