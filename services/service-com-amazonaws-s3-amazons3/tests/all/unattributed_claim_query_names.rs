// SPDX-License-Identifier: CC0-1.0

//! The catalog of sub-resource query names this service claims an UNATTRIBUTED request by,
//! held against the model it is read from.
//!
//! `service::unattributed_claim::SUBRESOURCE_QUERY_NAMES` is what tells an address only this
//! API could have named from one every other REST service's routes also bind: every
//! sub-resource of a bucket and of an object is selected by a query parameter this model's own
//! `@http` URI templates name. The generated routing table carries each operation's routing key
//! and not its URI template, so the templates cannot be walked when the claim is taken — which
//! is why the list is a catalog in the source and is re-derived HERE, from the model itself, so
//! a model that adds a sub-resource cannot quietly leave the claim behind.

use std::collections::BTreeSet;

use service_com_amazonaws_s3_amazons3::service::unattributed_claim::{
    ADMINISTRATIVE_QUERY_NAMES, SUBRESOURCE_QUERY_NAMES,
};

#[test]
fn the_subresource_query_catalog_matches_the_model() {
    let model_path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/smithy-model/com-amazonaws-s3-amazons3.json"
    );
    let model: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(model_path).expect("the service's Smithy model must be readable"),
    )
    .expect("the Smithy model must parse as JSON");
    let shapes = model["shapes"]
        .as_object()
        .expect("the model must carry a shapes object");

    // Every query parameter NAME an operation's `@http` URI template carries: the part after
    // the template's `?`, split on `&`, each parameter read up to its `=` — so a template that
    // fixes a value (`?list-type=2`) contributes its parameter and not the value.
    let modelled: BTreeSet<String> = shapes
        .iter()
        .filter(|(_, shape)| shape["type"] == "operation")
        .filter_map(|(_, shape)| shape["traits"]["smithy.api#http"]["uri"].as_str())
        .filter_map(|uri| uri.split_once('?'))
        .flat_map(|(_, query)| query.split('&'))
        .map(|parameter| {
            parameter
                .split_once('=')
                .map_or(parameter, |(name, _)| name)
                .to_string()
        })
        .collect();

    let catalog: BTreeSet<String> = SUBRESOURCE_QUERY_NAMES
        .iter()
        .map(|name| (*name).to_string())
        .collect();

    let missing: Vec<&String> = modelled.difference(&catalog).collect();
    assert!(
        missing.is_empty(),
        "every query name this model's route templates carry must be in the claim catalog, \
         missing {missing:?}"
    );
    let extra: Vec<&String> = catalog.difference(&modelled).collect();
    assert!(
        extra.is_empty(),
        "the claim catalog must name only this model's own route query parameters, \
         got {extra:?} which no template carries"
    );

    // The administrative half is a SUBSET of the same catalog: it withholds the
    // credential-less claim from selectors this model declares, and cannot name one it does
    // not.
    let administrative: BTreeSet<String> = ADMINISTRATIVE_QUERY_NAMES
        .iter()
        .map(|name| (*name).to_string())
        .collect();
    let unknown: Vec<&String> = administrative.difference(&modelled).collect();
    assert!(
        unknown.is_empty(),
        "every administrative selector must be one this model's route templates carry, \
         got {unknown:?}"
    );
}
