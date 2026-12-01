// SPDX-License-Identifier: CC0-1.0

//! The Amazon Location Service resources a stack declares, end to end: each one exists in
//! that service itself under the name the declaration states, the identifier the stack
//! publishes resolves there, deleting the stack takes it away — and a declaration Amazon
//! Location REFUSES fails the resource and rolls the stack back.
//!
//! RULE: a resource type whose name is a CLIENT-SUPPLIED, required property is DEPLOYED by
//! calling the service that owns the type with exactly that name, so the resource's physical
//! id — what `{"Ref": "<logical id>"}` resolves to — is the declared name and that service's
//! own read finds the resource under it; what the create ANSWERS (the ARN that service built,
//! the instant it recorded) is what the stack publishes beside it; and what that service
//! REFUSES is a FAILED RESOURCE whose reason carries the provider's own message, never a
//! stack that completes while nothing was created. The `Template format error: Unrecognized
//! resource types: [<types>]` refusal is reserved for a type CloudFormation does NOT know,
//! which the misspelling table below pins.
//!
//! The deploy rows differ along what the rule generalises over: WHICH of the six named types
//! the template declares (so: which create is called, which property names the resource and
//! which ARN member the answer carries), the name itself, which optional properties the
//! declaration states (a description, a data provider, a map style, a position-filtering
//! mode, an API key's restrictions and expiry), whether it carries the type's own `Tags`,
//! which published return value each output reads (`Ref`, the conventional `Arn`, the type's
//! own `<Noun>Arn`, `CreateTime`), and the template spelling (JSON with long-form intrinsics,
//! YAML with the short-form tags).
//! The refusal rows differ along the type, the MEMBER the refusal is about (an unsupported
//! data provider, a KMS key identifier that resolves to nothing) and which service worded it.
//!
//! Everything goes over the wire each service speaks through the one router `harness.rs`
//! builds — the CloudFormation calls over its awsQuery wire, the Amazon Location calls over
//! that service's own `restJson1` wire — so what is asserted is what a client that deploys the
//! template and then calls Amazon Location observes.
//!
//! Nothing here is asserted about elapsed time: what is waited for is the stack reaching a
//! TERMINAL status and the failed resource's event being recorded, each looked at again under
//! the harness's own generous deadlines, so a loaded host cannot decide an outcome.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_cloudformation_cloudformation::state::resource_types::{
    is_published, is_recognized, AWS_RESOURCE_TYPES,
};
use service_com_amazonaws_cloudformation_cloudformation::state::template::{
    composite_identity_properties, identity_is_service_assigned, LOCATION_API_KEY,
    LOCATION_GEOFENCE_COLLECTION, LOCATION_MAP, LOCATION_PLACE_INDEX, LOCATION_ROUTE_CALCULATOR,
    LOCATION_TRACKER, LOCATION_TRACKER_CONSUMER, LOCATION_TRACKER_CONSUMER_IDENTITY,
};

use crate::harness::{
    assert_sdk_diagnostic_with_attempts, call, create_stack, failed_resource_reason, member,
    quoted_and_class, router, settled_stack_status, stack_event_reasons, xml_text, REGION,
};
use crate::stack_lifecycle::{describe_stack, form_encode, output_value};

/// The name Amazon Location's own SDK carries for the service, which the diagnostic it appends
/// to a refused call names it by (that model's own `sdkId`), and its signing name.
const LOCATION_SDK_NAME: &str = "Location";
const LOCATION_SIGNING_NAME: &str = "geo";

/// The account this emulator serves, which every ARN it mints carries.
const ACCOUNT: &str = ::engine::EMULATOR_ACCOUNT_ID;

/// The error code Amazon Location answers for a resource it does not hold, and the status that
/// refusal carries (the modelled 404 of every one of its reads).
const RESOURCE_NOT_FOUND: &str = "ResourceNotFoundException";
const NOT_FOUND_STATUS: u16 = 404;

/// The status a refusal of the REQUEST carries, and the `HandlerErrorCode` class
/// CloudFormation reports such a refusal under.
const REFUSED_REQUEST_STATUS: u16 = 400;
const INVALID_REQUEST: &str = "InvalidRequest";

/// The opener the resource-provider plugin these providers are written against puts an
/// invalid-request refusal's message in.
const INVALID_REQUEST_PROVIDED: &str = "Invalid request provided: ";

/// The fixed text CloudFormation refuses a template declaring a type it does NOT know with,
/// which no deploy assertion here may ever see.
const UNRECOGNIZED_TYPES: &str = "Unrecognized resource types";

/// The output keys every deploy row publishes the resource's handles under.
const REF_OUTPUT: &str = "ResourceRef";
const ARN_OUTPUT: &str = "ResourceArn";
const CREATE_TIME_OUTPUT: &str = "ResourceCreateTime";

/// One Amazon Location call over the `restJson1` wire its model declares, on the method and
/// URI that operation's own `@http` binding names, signed for `geo` — that model's own
/// `sigv4Name` — in the Region the stack's resources live in.
async fn location(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<&Value>,
) -> (u16, Value) {
    let payload = body.map(ToString::to_string).unwrap_or_default();
    let request = http::Request::builder()
        .method(method)
        .uri(format!(
            "https://{LOCATION_SIGNING_NAME}.{REGION}.amazonaws.com{uri}"
        ))
        .header(
            "host",
            format!("{LOCATION_SIGNING_NAME}.{REGION}.amazonaws.com"),
        )
        .header("content-type", "application/json")
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/\
                 {LOCATION_SIGNING_NAME}/aws4_request, SignedHeaders=host, \
                 Signature=0123456789abcdef"
            ),
        )
        .body(bytes::Bytes::from(payload))
        .expect("a well-formed Amazon Location request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let raw = response.into_body();
    let parsed = if raw.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&raw).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// That service's own read of one resource of `plane`, by the name the stack created it under.
async fn described(router: &MultiServiceRouter, plane: &Plane, name: &str) -> (u16, Value) {
    location(
        router,
        "GET",
        &format!("{}/{}", plane.path, form_encode(name)),
        None,
    )
    .await
}

/// The error code one refused Amazon Location answer carries, read off the `x-amzn-errortype`
/// header's value as a client's own SDK reads it — the shape name, with nothing beside it.
async fn refused_code(router: &MultiServiceRouter, plane: &Plane, name: &str) -> String {
    let request = http::Request::builder()
        .method("GET")
        .uri(format!(
            "https://{LOCATION_SIGNING_NAME}.{REGION}.amazonaws.com{}/{}",
            plane.path,
            form_encode(name)
        ))
        .header(
            "host",
            format!("{LOCATION_SIGNING_NAME}.{REGION}.amazonaws.com"),
        )
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/\
                 {LOCATION_SIGNING_NAME}/aws4_request, SignedHeaders=host, \
                 Signature=0123456789abcdef"
            ),
        )
        .body(bytes::Bytes::new())
        .expect("a well-formed Amazon Location request");
    let response = router.dispatch(request).await;
    response
        .headers()
        .get("x-amzn-errortype")
        .map(|value| value.to_str().unwrap_or_default().to_string())
        .unwrap_or_default()
}

/// One resource plane under test: where Amazon Location binds its resources, which property
/// the declaration names one by, and which member the ARN of one is reported in.
struct Plane {
    resource_type: &'static str,
    path: &'static str,
    name_member: &'static str,
    arn_member: &'static str,
    /// The resource path the ARN that service builds carries before the resource's own name.
    arn_path: &'static str,
}

/// Every one of the six NAMED planes, with the bindings and the ARN form each publishes.
///
/// Sources: each create's `@http` binding and its answer's ARN member in Amazon Location's own
/// model (`smithy_query(operation="CreateGeofenceCollection,CreateMap,CreatePlaceIndex,
/// CreateRouteCalculator,CreateTracker,CreateKey")`), and the ARN format each answer's member
/// documents ("Format example: arn:aws:geo:region:account-id:place-index/ExamplePlaceIndex").
const PLANES: &[Plane] = &[
    Plane {
        resource_type: LOCATION_GEOFENCE_COLLECTION,
        path: "/geofencing/v0/collections",
        name_member: "CollectionName",
        arn_member: "CollectionArn",
        arn_path: "geofence-collection",
    },
    Plane {
        resource_type: LOCATION_MAP,
        path: "/maps/v0/maps",
        name_member: "MapName",
        arn_member: "MapArn",
        arn_path: "map",
    },
    Plane {
        resource_type: LOCATION_PLACE_INDEX,
        path: "/places/v0/indexes",
        name_member: "IndexName",
        arn_member: "IndexArn",
        arn_path: "place-index",
    },
    Plane {
        resource_type: LOCATION_ROUTE_CALCULATOR,
        path: "/routes/v0/calculators",
        name_member: "CalculatorName",
        arn_member: "CalculatorArn",
        arn_path: "route-calculator",
    },
    Plane {
        resource_type: LOCATION_TRACKER,
        path: "/tracking/v0/trackers",
        name_member: "TrackerName",
        arn_member: "TrackerArn",
        arn_path: "tracker",
    },
    Plane {
        resource_type: LOCATION_API_KEY,
        path: "/metadata/v0/keys",
        name_member: "KeyName",
        arn_member: "KeyArn",
        arn_path: "key",
    },
];

/// The plane of `resource_type`.
fn plane_of(resource_type: &str) -> &'static Plane {
    PLANES
        .iter()
        .find(|plane| plane.resource_type == resource_type)
        .unwrap_or_else(|| panic!("no plane for {resource_type}"))
}

/// How many characters of a `date-time` instant spell the WHOLE SECOND it falls in
/// (`YYYY-MM-DDThh:mm:ss`), which is the part two renderings of one instant share whatever
/// fractional width each carries.
const WHOLE_SECOND_CHARACTERS: usize = 19;

/// Whether `published` is an instant in the form these types' return values document — "in
/// ISO 8601 format: `YYYY-MM-DDThh:mm:ss.sssZ`" — a date, the `T`, a time, exactly three
/// fractional digits and the UTC designator.
fn is_documented_instant(published: &str) -> bool {
    let Some((date, time)) = published.split_once('T') else {
        return false;
    };
    let Some(time) = time.strip_suffix('Z') else {
        return false;
    };
    let Some((clock, fraction)) = time.split_once('.') else {
        return false;
    };
    let fields = |text: &str, separator: char, widths: &[usize]| {
        let parts: Vec<&str> = text.split(separator).collect();
        parts.len() == widths.len()
            && parts.iter().zip(widths).all(|(part, width)| {
                part.len() == *width && part.chars().all(|digit| digit.is_ascii_digit())
            })
    };
    fields(date, '-', &[4, 2, 2])
        && fields(clock, ':', &[2, 2, 2])
        && fraction.len() == 3
        && fraction.chars().all(|digit| digit.is_ascii_digit())
}

/// One deploy row: the type, the name its declaration states, the properties beside the name,
/// the template body and what the row says the resource must report back.
struct Row {
    case: &'static str,
    resource_type: &'static str,
    stack_name: &'static str,
    /// The name the declaration states, which must be the identifier the stack publishes.
    declared_name: &'static str,
    /// The template body, which publishes the resource's `Ref` and its `Arn` as outputs.
    template: String,
    /// The members the resource's own read must report back, as (member, value) — the
    /// properties the declaration stated, read back through that service's own API.
    reported: Vec<(&'static str, Value)>,
}

/// The rows: one per named plane, spanning the optional properties each type publishes and
/// both template spellings.
fn deploy_rows() -> Vec<Row> {
    vec![
        Row {
            case: "a place index with a data provider, a description and tags",
            resource_type: LOCATION_PLACE_INDEX,
            stack_name: "loc-place-index",
            declared_name: "sim2real-loc-idx-01",
            template: format!(
                r#"{{"AWSTemplateFormatVersion": "2010-09-09",
                     "Resources": {{"Index": {{"Type": "{LOCATION_PLACE_INDEX}",
                       "Properties": {{"IndexName": "sim2real-loc-idx-01",
                         "DataSource": "Esri",
                         "Description": "the index the stack declared",
                         "Tags": [{{"Key": "owner", "Value": "geo"}}]}}}}}},
                     "Outputs": {{
                       "{REF_OUTPUT}": {{"Value": {{"Ref": "Index"}}}},
                       "{ARN_OUTPUT}": {{"Value": {{"Fn::GetAtt": ["Index", "Arn"]}}}},
                       "{CREATE_TIME_OUTPUT}": {{
                         "Value": {{"Fn::GetAtt": ["Index", "CreateTime"]}}}}}}}}"#
            ),
            reported: vec![
                ("DataSource", json!("Esri")),
                ("Description", json!("the index the stack declared")),
                ("Tags", json!({"owner": "geo"})),
            ],
        },
        Row {
            case: "a route calculator in the YAML spelling, read through Fn::GetAtt",
            resource_type: LOCATION_ROUTE_CALCULATOR,
            stack_name: "loc-route-calculator",
            declared_name: "sim2real-loc-calc-01",
            template: format!(
                "\
Resources:
  Calculator:
    Type: {LOCATION_ROUTE_CALCULATOR}
    Properties:
      CalculatorName: sim2real-loc-calc-01
      DataSource: Here
      Description: the calculator the stack declared
Outputs:
  {REF_OUTPUT}:
    Value: !Ref Calculator
  {ARN_OUTPUT}:
    Value: !GetAtt Calculator.Arn
  {CREATE_TIME_OUTPUT}:
    Value: !GetAtt Calculator.CreateTime
"
            ),
            reported: vec![
                ("DataSource", json!("Here")),
                (
                    "Description",
                    json!("the calculator the stack declared"),
                ),
            ],
        },
        Row {
            case: "a geofence collection with a description and the tag map spelling",
            resource_type: LOCATION_GEOFENCE_COLLECTION,
            stack_name: "loc-geofence-collection",
            declared_name: "sim2real-loc-coll-01",
            template: format!(
                r#"{{"Resources": {{"Collection": {{"Type": "{LOCATION_GEOFENCE_COLLECTION}",
                       "Properties": {{"CollectionName": "sim2real-loc-coll-01",
                         "Description": "the collection the stack declared",
                         "Tags": {{"tier": "geofencing"}}}}}}}},
                     "Outputs": {{
                       "{REF_OUTPUT}": {{"Value": {{"Ref": "Collection"}}}},
                       "{ARN_OUTPUT}": {{"Value": {{"Fn::GetAtt": ["Collection", "CollectionArn"]}}}},
                       "{CREATE_TIME_OUTPUT}": {{
                         "Value": {{"Fn::GetAtt": ["Collection", "CreateTime"]}}}}}}}}"#
            ),
            reported: vec![
                (
                    "Description",
                    json!("the collection the stack declared"),
                ),
                ("Tags", json!({"tier": "geofencing"})),
            ],
        },
        Row {
            case: "a map with the configuration structure its create takes",
            resource_type: LOCATION_MAP,
            stack_name: "loc-map",
            declared_name: "sim2real-loc-map-01",
            template: format!(
                r#"{{"Resources": {{"Map": {{"Type": "{LOCATION_MAP}",
                       "Properties": {{"MapName": "sim2real-loc-map-01",
                         "Configuration": {{"Style": "VectorEsriStreets"}},
                         "Description": "the map the stack declared"}}}}}},
                     "Outputs": {{
                       "{REF_OUTPUT}": {{"Value": {{"Ref": "Map"}}}},
                       "{ARN_OUTPUT}": {{"Value": {{"Fn::GetAtt": ["Map", "MapArn"]}}}},
                       "{CREATE_TIME_OUTPUT}": {{
                         "Value": {{"Fn::GetAtt": ["Map", "CreateTime"]}}}}}}}}"#
            ),
            reported: vec![
                ("Configuration", json!({"Style": "VectorEsriStreets"})),
                ("Description", json!("the map the stack declared")),
            ],
        },
        Row {
            case: "a tracker with a position-filtering mode",
            resource_type: LOCATION_TRACKER,
            stack_name: "loc-tracker",
            declared_name: "sim2real-loc-tracker-01",
            template: format!(
                r#"{{"Resources": {{"Tracker": {{"Type": "{LOCATION_TRACKER}",
                       "Properties": {{"TrackerName": "sim2real-loc-tracker-01",
                         "PositionFiltering": "DistanceBased",
                         "Description": "the tracker the stack declared"}}}}}},
                     "Outputs": {{
                       "{REF_OUTPUT}": {{"Value": {{"Ref": "Tracker"}}}},
                       "{ARN_OUTPUT}": {{"Value": {{"Fn::GetAtt": ["Tracker", "TrackerArn"]}}}},
                       "{CREATE_TIME_OUTPUT}": {{
                         "Value": {{"Fn::GetAtt": ["Tracker", "CreateTime"]}}}}}}}}"#
            ),
            reported: vec![
                ("PositionFiltering", json!("DistanceBased")),
                ("Description", json!("the tracker the stack declared")),
            ],
        },
        Row {
            case: "an API key restricted to one map, with no expiry",
            resource_type: LOCATION_API_KEY,
            stack_name: "loc-api-key",
            declared_name: "sim2real-loc-key-01",
            template: format!(
                r#"{{"Resources": {{
                       "Map": {{"Type": "{LOCATION_MAP}",
                         "Properties": {{"MapName": "sim2real-loc-keymap-01",
                           "Configuration": {{"Style": "VectorEsriNavigation"}}}}}},
                       "Key": {{"Type": "{LOCATION_API_KEY}",
                         "Properties": {{"KeyName": "sim2real-loc-key-01",
                           "NoExpiry": true,
                           "Description": "the key the stack declared",
                           "Restrictions": {{
                             "AllowActions": ["geo:GetMap*"],
                             "AllowResources": [
                               {{"Fn::GetAtt": ["Map", "MapArn"]}}]}}}}}}}},
                     "Outputs": {{
                       "{REF_OUTPUT}": {{"Value": {{"Ref": "Key"}}}},
                       "{ARN_OUTPUT}": {{"Value": {{"Fn::GetAtt": ["Key", "KeyArn"]}}}},
                       "{CREATE_TIME_OUTPUT}": {{
                         "Value": {{"Fn::GetAtt": ["Key", "CreateTime"]}}}}}}}}"#
            ),
            reported: vec![
                ("Description", json!("the key the stack declared")),
                (
                    "Restrictions",
                    json!({
                        "AllowActions": ["geo:GetMap*"],
                        "AllowResources": [format!(
                            "arn:aws:geo:{REGION}:{ACCOUNT}:map/sim2real-loc-keymap-01"
                        )],
                    }),
                ),
            ],
        },
    ]
}

/// RULE (the deploy half): the resource exists in Amazon Location under the name the
/// declaration states, the identifier the stack publishes IS that name, the ARN it publishes
/// is the one that service reported, the properties the declaration stated are the ones that
/// service holds — and deleting the stack takes the resource away.
#[tokio::test]
async fn a_declared_location_resource_is_created_under_its_declared_name() {
    for row in deploy_rows() {
        let router = router();
        let plane = plane_of(row.resource_type);
        let (status, body) = create_stack(&router, row.stack_name, &row.template, &[]).await;
        assert!(
            !body.contains(UNRECOGNIZED_TYPES),
            "case {:?}: expected a type Amazon Web Services publishes to be recognised, got \
             {body}",
            row.case
        );
        assert_eq!(
            status, 200,
            "case {:?}: expected HTTP 200 from CreateStack, got {status} with {body}",
            row.case
        );
        let stack_id = xml_text(&body, "StackId").unwrap_or_default();
        assert!(
            stack_id.contains(":stack/"),
            "case {:?}: expected CreateStack to answer a stack id, got {body}",
            row.case
        );

        // Polled by STACK ID, which resolves the stack whatever status it settles in — so a
        // row whose resource failed reports what the stack recorded rather than vanishing.
        let settled = settled_stack_status(row.case, &router, REGION, &stack_id).await;
        assert_eq!(
            settled,
            "CREATE_COMPLETE",
            "case {:?}: expected the stack to complete, got {settled:?}; the stack recorded {:?}",
            row.case,
            stack_event_reasons(&router, REGION, &stack_id).await
        );

        // The identifier the stack publishes is the name the declaration asked for — never a
        // `<stack>-<logical id>-<suffix>` name CloudFormation generated for it.
        let (_, described_stack) = describe_stack(&router, row.stack_name).await;
        let published = output_value(&described_stack, REF_OUTPUT).unwrap_or_default();
        assert_eq!(
            published, row.declared_name,
            "case {:?}: expected Ref to resolve to the declared name, got {published:?}",
            row.case
        );

        // ...and that name resolves in Amazon Location itself.
        let (code, reported) = described(&router, plane, row.declared_name).await;
        assert_eq!(
            code, 200,
            "case {:?}: expected Amazon Location to hold {:?}, got {code} with {reported}",
            row.case, row.declared_name
        );
        assert_eq!(
            reported.get(plane.name_member).and_then(Value::as_str),
            Some(row.declared_name),
            "case {:?}: expected the resource to be held under the declared name, got \
             {reported}",
            row.case
        );
        for (member, expected) in &row.reported {
            assert_eq!(
                reported.get(member),
                Some(expected),
                "case {:?}: expected {member} to be {expected}, got {reported}",
                row.case
            );
        }

        // The ARN the stack published is the one that service built for the resource, in the
        // form its own answer documents.
        let service_arn = reported
            .get(plane.arn_member)
            .and_then(Value::as_str)
            .unwrap_or_default();
        let expected_arn = format!(
            "arn:aws:{LOCATION_SIGNING_NAME}:{REGION}:{ACCOUNT}:{}/{}",
            plane.arn_path, row.declared_name
        );
        assert_eq!(
            service_arn, expected_arn,
            "case {:?}: expected {expected_arn:?} from Amazon Location, got {service_arn:?}",
            row.case
        );
        let published_arn = output_value(&described_stack, ARN_OUTPUT).unwrap_or_default();
        assert_eq!(
            published_arn, service_arn,
            "case {:?}: expected the stack to publish the ARN that service reported, got \
             {published_arn:?}",
            row.case
        );

        // The instant the stack publishes is the one that service recorded, rendered in the
        // ISO 8601 `YYYY-MM-DDThh:mm:ss.sssZ` form the type's own return values document —
        // whatever width that service's own answer happened to carry for it.
        let published_instant =
            output_value(&described_stack, CREATE_TIME_OUTPUT).unwrap_or_default();
        let reported_instant = reported
            .get("CreateTime")
            .and_then(Value::as_str)
            .unwrap_or_default();
        assert!(
            is_documented_instant(&published_instant),
            "case {:?}: expected the published instant in the documented \
             YYYY-MM-DDThh:mm:ss.sssZ form, got {published_instant:?}",
            row.case
        );
        assert_eq!(
            published_instant.get(..WHOLE_SECOND_CHARACTERS),
            reported_instant.get(..WHOLE_SECOND_CHARACTERS),
            "case {:?}: expected the instant Amazon Location reported ({reported_instant:?}), \
             got {published_instant:?}",
            row.case
        );

        // Deleting the stack takes the resource away, so the name resolves nothing afterwards.
        let (code, body) = call(
            &router,
            "DeleteStack",
            &[member("StackName", row.stack_name)],
        )
        .await;
        assert_eq!(
            code, 200,
            "case {:?}: expected HTTP 200 from DeleteStack, got {code} with {body}",
            row.case
        );
        let settled = settled_stack_status(row.case, &router, REGION, &stack_id).await;
        assert!(
            settled.is_empty() || settled == "DELETE_COMPLETE",
            "case {:?}: expected the stack's deletion to complete, got {settled:?}",
            row.case
        );
        let (code, body) = described(&router, plane, row.declared_name).await;
        assert_eq!(
            code, NOT_FOUND_STATUS,
            "case {:?}: expected the resource to be gone from Amazon Location, got {code} with \
             {body}",
            row.case
        );
        let code = refused_code(&router, plane, row.declared_name).await;
        assert_eq!(
            code, RESOURCE_NOT_FOUND,
            "case {:?}: expected {RESOURCE_NOT_FOUND}, got {code:?}",
            row.case
        );
    }
}

/// RULE (the association): a type whose identity is the PAIR it binds is deployed by making
/// that binding in the owning service, so the tracker really holds the geofence collection the
/// template associated with it, the identifier the stack publishes is the pair, and deleting
/// the stack unbinds it.
#[tokio::test]
async fn a_declared_tracker_consumer_associates_the_collection_with_the_tracker() {
    let router = router();
    let stack_name = "loc-tracker-consumer";
    let tracker = "sim2real-loc-tracker-02";
    let collection = "sim2real-loc-coll-02";
    let collection_arn =
        format!("arn:aws:{LOCATION_SIGNING_NAME}:{REGION}:{ACCOUNT}:geofence-collection/{collection}");
    let template = format!(
        r#"{{"Resources": {{
               "Tracker": {{"Type": "{LOCATION_TRACKER}",
                 "Properties": {{"TrackerName": "{tracker}"}}}},
               "Collection": {{"Type": "{LOCATION_GEOFENCE_COLLECTION}",
                 "Properties": {{"CollectionName": "{collection}"}}}},
               "Consumer": {{"Type": "{LOCATION_TRACKER_CONSUMER}",
                 "Properties": {{"TrackerName": {{"Ref": "Tracker"}},
                   "ConsumerArn": {{"Fn::GetAtt": ["Collection", "CollectionArn"]}}}}}}}},
             "Outputs": {{
               "{REF_OUTPUT}": {{"Value": {{"Ref": "Consumer"}}}}}}}}"#
    );
    let case = "a tracker consumer binding a declared collection to a declared tracker";
    let (status, body) = create_stack(&router, stack_name, &template, &[]).await;
    assert!(
        !body.contains(UNRECOGNIZED_TYPES),
        "case {case:?}: expected the association's type to be recognised, got {body}"
    );
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from CreateStack, got {status} with {body}"
    );
    let stack_id = xml_text(&body, "StackId").unwrap_or_default();
    assert!(
        stack_id.contains(":stack/"),
        "case {case:?}: expected CreateStack to answer a stack id, got {body}"
    );
    // Polled by STACK ID, which resolves the stack whatever status it settles in — a name
    // resolves only a LIVE stack, so a completed deletion would answer nothing for one.
    let settled = settled_stack_status(case, &router, REGION, &stack_id).await;
    assert_eq!(
        settled,
        "CREATE_COMPLETE",
        "case {case:?}: expected the stack to complete, got {settled:?}; the stack recorded {:?}",
        stack_event_reasons(&router, REGION, &stack_id).await
    );

    // Amazon Location really holds the association.
    let (code, listed) = location(
        &router,
        "POST",
        &format!("/tracking/v0/trackers/{}/list-consumers", form_encode(tracker)),
        Some(&json!({})),
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: expected ListTrackerConsumers to answer 200, got {code} with {listed}"
    );
    let held: Vec<&str> = listed
        .get("ConsumerArns")
        .and_then(Value::as_array)
        .map(|arns| arns.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    assert_eq!(
        held,
        vec![collection_arn.as_str()],
        "case {case:?}: expected the tracker to hold the declared collection, got {held:?}"
    );

    // The identifier the stack publishes is the pair the association binds.
    let (_, described_stack) = describe_stack(&router, stack_name).await;
    let published = output_value(&described_stack, REF_OUTPUT).unwrap_or_default();
    assert_eq!(
        published,
        format!("{tracker}|{collection_arn}"),
        "case {case:?}: expected Ref to resolve to the pair the association binds, got \
         {published:?}"
    );

    // Deleting the stack unbinds it, and takes the tracker with it.
    let (code, body) = call(&router, "DeleteStack", &[member("StackName", stack_name)]).await;
    assert_eq!(
        code, 200,
        "case {case:?}: expected HTTP 200 from DeleteStack, got {code} with {body}"
    );
    let settled = settled_stack_status(case, &router, REGION, &stack_id).await;
    assert!(
        settled.is_empty() || settled == "DELETE_COMPLETE",
        "case {case:?}: expected the stack's deletion to complete, got {settled:?}"
    );
    let (code, body) = described(&router, plane_of(LOCATION_TRACKER), tracker).await;
    assert_eq!(
        code, NOT_FOUND_STATUS,
        "case {case:?}: expected the tracker to be gone from Amazon Location, got {code} with \
         {body}"
    );
}

/// One refusal row: the declaration Amazon Location refuses, and the fixed text its message
/// carries.
struct Refused {
    case: &'static str,
    resource_type: &'static str,
    stack_name: &'static str,
    /// The logical id of the resource that must fail, and the name it declared.
    logical_id: &'static str,
    declared_name: &'static str,
    template: String,
    /// The fixed text the provider's quoted message must carry, which is that service's own
    /// sentence about the member it refused.
    sentence: String,
}

/// The rows: two members, two types each, so the rule is asserted over the CLASS of refusal
/// rather than over one declaration.
fn refused_rows() -> Vec<Refused> {
    // The data providers each of those two members publishes, in the order their own docs
    // list them (`CreateRouteCalculatorRequest$DataSource`,
    // `CreatePlaceIndexRequest$DataSource`): the set a refusal names, and `Bing` is outside it.
    let providers = "Esri, Grab, Here";
    // An alias this account holds no key under, which is what Amazon Location's own key
    // lookup declines the create on.
    let absent_alias = "alias/sim2real-loc-absent-key";
    let alias_arn = format!("arn:aws:kms:{REGION}:{ACCOUNT}:{absent_alias}");
    vec![
        Refused {
            case: "a route calculator whose data provider is outside the published set",
            resource_type: LOCATION_ROUTE_CALCULATOR,
            stack_name: "loc-calc-bad-source",
            logical_id: "Calculator",
            declared_name: "sim2real-loc-calc-bad",
            template: format!(
                r#"{{"Resources": {{"Calculator": {{"Type": "{LOCATION_ROUTE_CALCULATOR}",
                       "Properties": {{"CalculatorName": "sim2real-loc-calc-bad",
                         "DataSource": "Bing"}}}}}}}}"#
            ),
            sentence: format!("'DataSource' must be one of {providers}."),
        },
        Refused {
            case: "a place index whose data provider is outside the published set",
            resource_type: LOCATION_PLACE_INDEX,
            stack_name: "loc-index-bad-source",
            logical_id: "Index",
            declared_name: "sim2real-loc-idx-bad",
            template: format!(
                r#"{{"Resources": {{"Index": {{"Type": "{LOCATION_PLACE_INDEX}",
                       "Properties": {{"IndexName": "sim2real-loc-idx-bad",
                         "DataSource": "Bing"}}}}}}}}"#
            ),
            sentence: format!("'DataSource' must be one of {providers}."),
        },
        Refused {
            case: "a geofence collection whose KmsKeyId names no key",
            resource_type: LOCATION_GEOFENCE_COLLECTION,
            stack_name: "loc-coll-bad-key",
            logical_id: "Collection",
            declared_name: "sim2real-loc-coll-bad",
            template: format!(
                r#"{{"Resources": {{"Collection": {{"Type": "{LOCATION_GEOFENCE_COLLECTION}",
                       "Properties": {{"CollectionName": "sim2real-loc-coll-bad",
                         "KmsKeyId": "{absent_alias}"}}}}}}}}"#
            ),
            sentence: format!("NotFoundException: Alias {alias_arn} is not found."),
        },
        Refused {
            case: "a tracker whose KmsKeyId names no key",
            resource_type: LOCATION_TRACKER,
            stack_name: "loc-tracker-bad-key",
            logical_id: "Tracker",
            declared_name: "sim2real-loc-tracker-bad",
            template: format!(
                r#"{{"Resources": {{"Tracker": {{"Type": "{LOCATION_TRACKER}",
                       "Properties": {{"TrackerName": "sim2real-loc-tracker-bad",
                         "KmsKeyId": "{absent_alias}"}}}}}}}}"#
            ),
            sentence: format!("NotFoundException: Alias {alias_arn} is not found."),
        },
    ]
}

/// RULE (the refusal half): a declaration the owning service REFUSES fails the resource — its
/// `CREATE_FAILED` event quoting the provider's own message, which carries that service's
/// sentence and its SDK's diagnostic of the refused call, under the `InvalidRequest` class —
/// and the stack rolls back, leaving nothing behind in Amazon Location.
#[tokio::test]
async fn a_refused_location_declaration_fails_the_resource_and_rolls_the_stack_back() {
    for row in refused_rows() {
        let router = router();
        let plane = plane_of(row.resource_type);
        let (status, body) = create_stack(&router, row.stack_name, &row.template, &[]).await;
        assert!(
            !body.contains(UNRECOGNIZED_TYPES),
            "case {:?}: expected the type to be recognised, got {body}",
            row.case
        );
        assert_eq!(
            status, 200,
            "case {:?}: expected HTTP 200 from CreateStack, got {status} with {body}",
            row.case
        );

        let settled = settled_stack_status(row.case, &router, REGION, row.stack_name).await;
        assert_eq!(
            settled, "ROLLBACK_COMPLETE",
            "case {:?}: expected the stack to roll back, got {settled:?}",
            row.case
        );

        let reason = failed_resource_reason(
            row.case,
            &router,
            REGION,
            row.stack_name,
            row.logical_id,
            "CREATE_FAILED",
        )
        .await;
        let (quoted, class) = quoted_and_class(row.case, &reason);
        assert_eq!(
            class, INVALID_REQUEST,
            "case {:?}: expected the refusal to be classified as a refused request, got \
             {class:?} in {reason:?}",
            row.case
        );
        assert!(
            quoted.starts_with(INVALID_REQUEST_PROVIDED),
            "case {:?}: expected the provider's own opener, got {quoted:?}",
            row.case
        );
        assert!(
            quoted.contains(&row.sentence),
            "case {:?}: expected the message to carry {:?}, got {quoted:?}",
            row.case,
            row.sentence
        );
        // The diagnostic that service's own SDK appends: its name, the status it answered and
        // the id of the call, then how many attempts were made.
        assert_sdk_diagnostic_with_attempts(
            row.case,
            &quoted,
            LOCATION_SDK_NAME,
            REFUSED_REQUEST_STATUS,
        );

        // Nothing was left behind: the name the declaration asked for resolves nothing.
        let (code, body) = described(&router, plane, row.declared_name).await;
        assert_eq!(
            code, NOT_FOUND_STATUS,
            "case {:?}: expected nothing to be held under the declared name, got {code} with \
             {body}",
            row.case
        );
    }
}

/// RULE (an API key's own declaration): an `AWS::Location::APIKey` is created with the
/// restrictions the declaration states whichever way it states the resources they scope the
/// key to and whichever way it states the key's expiry — including stating none at all.
///
/// The rows differ along what the rule generalises over: how the declaration names the map
/// the key is restricted to (the conventional `Arn` attribute, the type's own `MapArn`, an
/// `Fn::Sub` over the map's `Ref`), which expiry form it states (`ExpireTime`, `NoExpiry`,
/// neither), whether it carries the type's own `Tags`, and whether it carries the
/// update-only `ForceUpdate` flag beside them.
#[tokio::test]
async fn an_api_key_is_created_however_its_declaration_states_its_scope_and_expiry() {
    let variants: &[(&str, &str)] = &[
        (
            "tags and NoExpiry, the map named by the conventional Arn attribute",
            r#""NoExpiry": true, "Tags": [{"Key": "env", "Value": "staging"}],
               "Restrictions": {"AllowActions": ["geo:GetMap*"],
                 "AllowResources": [{"Fn::GetAtt": ["Map", "Arn"]}]}"#,
        ),
        (
            "no expiry member at all, the map named by its own MapArn",
            r#""Restrictions": {"AllowActions": ["geo:GetMap*"],
                 "AllowResources": [{"Fn::GetAtt": ["Map", "MapArn"]}]}"#,
        ),
        (
            "an ExpireTime instant",
            r#""ExpireTime": "2031-01-02T03:04:05.678Z",
               "Restrictions": {"AllowActions": ["geo:GetMap*"],
                 "AllowResources": [{"Fn::GetAtt": ["Map", "MapArn"]}]}"#,
        ),
        (
            "the update-only ForceUpdate flag beside NoExpiry",
            r#""NoExpiry": true, "ForceUpdate": false,
               "Restrictions": {"AllowActions": ["geo:GetMap*"],
                 "AllowResources": [{"Fn::GetAtt": ["Map", "MapArn"]}]}"#,
        ),
        (
            "the map named by an Fn::Sub over its Ref",
            r#""NoExpiry": true,
               "Restrictions": {"AllowActions": ["geo:GetMap*"],
                 "AllowResources": [{"Fn::Sub": "arn:aws:geo:${AWS::Region}:${AWS::AccountId}:map/${Map}"}]}"#,
        ),
    ];
    let plane = plane_of(LOCATION_API_KEY);
    for (index, (case, properties)) in variants.iter().enumerate() {
        let router = router();
        let stack_name = format!("loc-api-key-{index}");
        let key_name = format!("sim2real-loc-key-{index}");
        let map_name = format!("sim2real-loc-keymap-{index}");
        let template = format!(
            r#"{{"Resources": {{
                   "Map": {{"Type": "{LOCATION_MAP}",
                     "Properties": {{"MapName": "{map_name}",
                       "Configuration": {{"Style": "VectorEsriNavigation"}}}}}},
                   "Key": {{"Type": "{LOCATION_API_KEY}",
                     "Properties": {{"KeyName": "{key_name}", {properties}}}}}}}}}"#
        );
        let (status, body) = create_stack(&router, &stack_name, &template, &[]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from CreateStack, got {status} with {body}"
        );
        let stack_id = xml_text(&body, "StackId").unwrap_or_default();
        let settled = settled_stack_status(case, &router, REGION, &stack_id).await;
        assert_eq!(
            settled,
            "CREATE_COMPLETE",
            "case {case:?}: expected the stack to complete, got {settled:?}; the stack \
             recorded {:?}",
            stack_event_reasons(&router, REGION, &stack_id).await
        );
        // The key really exists in Amazon Location, restricted to the map the declaration
        // named — whichever way it named it.
        let (code, reported) = described(&router, plane, &key_name).await;
        assert_eq!(
            code, 200,
            "case {case:?}: expected Amazon Location to hold the key, got {code} with \
             {reported}"
        );
        let scoped = reported
            .get("Restrictions")
            .and_then(|restrictions| restrictions.get("AllowResources"))
            .and_then(Value::as_array)
            .map(|resources| {
                resources
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect::<Vec<String>>()
            })
            .unwrap_or_default();
        assert_eq!(
            scoped,
            vec![format!(
                "arn:aws:{LOCATION_SIGNING_NAME}:{REGION}:{ACCOUNT}:map/{map_name}"
            )],
            "case {case:?}: expected the key to be restricted to the declared map, got \
             {scoped:?}"
        );
    }
}

/// RULE (an API key's expiry): the instant a declaration states for a key is the instant
/// RFC 3339 says its text names, whichever zone form that text carries — so a declaration
/// written the way a client renders an instant deploys, and a declaration that states no
/// expiry at all creates a key that never expires.
///
/// The rows differ along what the rule generalises over: the zone form and the precision of
/// the stated instant (`Z`, a numeric UTC offset, sub-second digits), a declaration that
/// states no expiry member at all, and whether the key's name is the declaration's own or
/// one CloudFormation generated for it.
#[tokio::test]
async fn an_api_key_takes_the_expiry_its_declaration_states_in_any_rfc3339_form() {
    let variants: &[(&str, &str, bool)] = &[
        (
            "an expiry carrying a UTC offset, as a client renders one",
            r#""ExpireTime": "2031-01-02T03:04:05.678901+00:00","#,
            false,
        ),
        (
            "an expiry carrying sub-second digits and a Z",
            r#""ExpireTime": "2031-01-02T03:04:05.678901Z","#,
            false,
        ),
        ("no expiry member at all, with a generated name", "", true),
        (
            "no expiry member at all, with the declaration's own name",
            "",
            false,
        ),
    ];
    for (index, (case, expiry, generated_name)) in variants.iter().enumerate() {
        let router = router();
        let stack_name = format!("loc-api-key-expiry-{index}");
        let named = match generated_name {
            true => String::new(),
            false => format!(r#""KeyName": "sim2real-loc-expiry-{index}","#),
        };
        let template = format!(
            r#"{{"Resources": {{
                   "Map": {{"Type": "{LOCATION_MAP}",
                     "Properties": {{"MapName": "sim2real-loc-expirymap-{index}",
                       "Configuration": {{"Style": "VectorEsriNavigation"}}}}}},
                   "Key": {{"Type": "{LOCATION_API_KEY}",
                     "Properties": {{{named} {expiry}
                       "Restrictions": {{"AllowActions": ["geo:GetMap*"],
                         "AllowResources": [{{"Fn::GetAtt": ["Map", "Arn"]}}]}}}}}}}},
                 "Outputs": {{
                   "{REF_OUTPUT}": {{"Value": {{"Ref": "Key"}}}}}}}}"#
        );
        let (status, body) = create_stack(&router, &stack_name, &template, &[]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from CreateStack, got {status} with {body}"
        );
        let stack_id = xml_text(&body, "StackId").unwrap_or_default();
        let settled = settled_stack_status(case, &router, REGION, &stack_id).await;
        assert_eq!(
            settled,
            "CREATE_COMPLETE",
            "case {case:?}: expected the stack to complete, got {settled:?}; the stack \
             recorded {:?}",
            stack_event_reasons(&router, REGION, &stack_id).await
        );
        // The key really exists in Amazon Location under the identifier the stack
        // published, whether that is the declared name or the generated one.
        let (_, described_stack) = describe_stack(&router, &stack_id).await;
        let published = output_value(&described_stack, REF_OUTPUT).unwrap_or_default();
        let (code, reported) = described(&router, plane_of(LOCATION_API_KEY), &published).await;
        assert_eq!(
            code, 200,
            "case {case:?}: expected Amazon Location to hold the key the stack published \
             ({published:?}), got {code} with {reported}"
        );
    }
}

/// The catalogue entries the rule rests on: every one of the seven types is published and
/// recognised, a near-miss spelling of one still is not, the identity of each NAMED type is
/// the name its declaration states (so none of them is service-assigned), and the
/// association's identity is the pair it binds.
///
/// WHICH property each name is read from is asserted end to end instead, by the deploy rows
/// above: a type whose name property this service did not register would publish a generated
/// `<stack>-<logical id>-<suffix>` identifier rather than the declared name.
#[test]
fn the_catalogue_publishes_every_location_type_and_what_names_it() {
    let named: &[&str] = &[
        LOCATION_GEOFENCE_COLLECTION,
        LOCATION_MAP,
        LOCATION_PLACE_INDEX,
        LOCATION_ROUTE_CALCULATOR,
        LOCATION_TRACKER,
        LOCATION_API_KEY,
    ];
    for resource_type in named {
        assert!(
            AWS_RESOURCE_TYPES.contains(resource_type),
            "expected {resource_type:?} in the published catalogue, it is absent"
        );
        assert!(
            is_published(resource_type) && is_recognized(resource_type),
            "expected {resource_type:?} to be a type a template may declare, it is not"
        );
        // Every one of these names its resource with a required, client-supplied property, so
        // the identifier in force is that name rather than one the owning service assigns.
        assert!(
            !identity_is_service_assigned(resource_type),
            "expected {resource_type:?} to be identified by the name its declaration states"
        );
    }
    assert!(
        AWS_RESOURCE_TYPES.contains(&LOCATION_TRACKER_CONSUMER)
            && is_recognized(LOCATION_TRACKER_CONSUMER),
        "expected {LOCATION_TRACKER_CONSUMER:?} to be a type a template may declare, it is not"
    );
    assert_eq!(
        composite_identity_properties(LOCATION_TRACKER_CONSUMER),
        LOCATION_TRACKER_CONSUMER_IDENTITY,
        "expected the association to be identified by the pair it binds, got {:?}",
        composite_identity_properties(LOCATION_TRACKER_CONSUMER)
    );
    // The catalogue is a list of names, not a shape test: a name it does not carry stays
    // unrecognised however close it is to one it does.
    for misspelled in [
        "AWS::Location::ApiKey",
        "AWS::Location::PlaceIndexes",
        "AWS::Location::GeofenceCollections",
        "AWS::Location::Consumer",
    ] {
        assert!(
            !is_recognized(misspelled),
            "expected {misspelled:?} to stay unrecognised, it is recognised"
        );
    }
}
