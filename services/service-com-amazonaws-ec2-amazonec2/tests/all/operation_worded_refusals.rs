// SPDX-License-Identifier: CC0-1.0

//! What a refusal SAYS and which class it carries, for the operations whose refusal is worded
//! or classified by the operation rather than by the resource kind — driven over the wire the
//! service actually speaks, `ec2Query`, through the crate's shared [`super::ec2_query`]
//! harness.
//!
//! The rules under test, one per section:
//!
//! 1. A refusal whose AWS sentence carries NO variable part is that sentence and nothing else:
//!    `CopyVolumes` states the rule a copy smaller than its source breaks and what to do about
//!    it, naming neither the size asked for nor the source's, so every request that breaks it
//!    reads identically.
//! 2. A refusal about a resource named by a PAIR names both sides of it: a duplicate static
//!    route of a transit gateway names the destination the request sent and the route table it
//!    addressed.
//! 3. An id a delete can READ that the account holds nothing under is the
//!    not-found class, and a value it cannot read is the malformed one —
//!    `DeleteFpgaImage` decodes EC2's obfuscated LONG id form before any lookup, so only a
//!    long-form value its own mint could have handed out is readable, while the SHORT form,
//!    whose eight hexadecimal digits ARE the identifier, reaches the lookup.
//! 4. One code is worded one way: a Capacity Reservation Fleet id that resolves to nothing
//!    reads the same whichever operation answers it.
//! 5. WHICH sentence an operation words a code with is that operation's own: the acceptance of
//!    VPC endpoint connections names the id form its `ServiceId` expected and the character
//!    rule behind it, where the other validators of that id space answer the shorter template.
//! 6. The two input faults of one member stay two classes: `EnableVolumeIO` reads `volumeId`
//!    as a request PARAMETER, so a value outside the volume id space is a parameter refusal
//!    and a value inside it that resolves to no volume is the internal error that operation
//!    answers.
//! 7. The ORDER those classes are asked in is the operation's: `ProvisionByoipCidr` reads the
//!    FORM of the range it was sent, then the authorization document it was not given, then
//!    the bounds a provisionable range meets.
//!
//! Each section's rows differ along what its rule generalises over — the volume type and the
//! sizes either side of the bound, the address family and prefix of a destination and which of
//! two route tables holds it, which published id form an unresolved id is written in and which
//! way a value falls outside it, which id a Fleet request names, the SHAPE of a value that is
//! no service id, and which range a provision carries — so no row is the specification.

use ec2::state::{
    INVALID_FPGA_IMAGE_ID_MALFORMED, INVALID_FPGA_IMAGE_ID_NOT_FOUND,
    INVALID_VPC_ENDPOINT_SERVICE_ID_MALFORMED, MAX_ECHOED_RESOURCE_ID_CHARS,
    VOLUME_ID_PREFIX, VPC_ENDPOINT_SERVICE_ID_PREFIX,
};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, element, emulator, error_code, error_message, indexed};
use super::fpga_image_tasks_and_volume_io::seed_fpga_image;
use super::wire::param;

/// The Region every call here is signed for.
const REGION: &str = "us-west-2";

/// The HTTP status EC2 answers a refusal about the request with.
const REFUSAL: u16 = 400;

/// The HTTP status EC2 answers `InternalError` with, and the code itself.
const INTERNAL_ERROR_STATUS: u16 = 500;
const INTERNAL_ERROR: &str = "InternalError";

/// `InvalidParameterValue`, EC2's code for a parameter value an operation cannot take.
const INVALID_PARAMETER_VALUE: &str = "InvalidParameterValue";

/// `MissingParameter`, EC2's code for a parameter the request left out.
const MISSING_PARAMETER: &str = "MissingParameter";

/// `RouteAlreadyExists`, EC2's code for a destination a route table already routes.
const ROUTE_ALREADY_EXISTS: &str = "RouteAlreadyExists";

/// `InvalidCapacityReservationFleetId.NotFound`, EC2's code for a Fleet id that resolves to no
/// Capacity Reservation Fleet of the account.
const INVALID_FLEET_ID_NOT_FOUND: &str = "InvalidCapacityReservationFleetId.NotFound";

/// One `action` call signed for the Region above.
async fn invoke(
    router: &MultiServiceRouter,
    action: &str,
    params: &[(String, String)],
) -> (u16, String) {
    call(router, REGION, action, params).await
}

/// Assert that `action` refuses `params` with `status`, `code` and `message`.
async fn assert_refusal(
    case: &str,
    router: &MultiServiceRouter,
    action: &str,
    params: &[(String, String)],
    status: u16,
    code: &str,
    message: &str,
) {
    let (answered, body) = invoke(router, action, params).await;
    assert_eq!(
        answered, status,
        "case {case:?}: expected HTTP {status} from {action}, got {answered} with body {body}"
    );
    let answered_code = error_code(&body);
    assert_eq!(
        answered_code, code,
        "case {case:?}: expected the code {code:?} from {action}, got {answered_code:?} in \
         {body}"
    );
    let answered_message = error_message(&body);
    assert_eq!(
        answered_message, message,
        "case {case:?}: expected the message {message:?} from {action}, got \
         {answered_message:?}"
    );
}

// ---------------------------------------------------------------------------
// RULE 1: a fixed sentence carries no value from the request
// ---------------------------------------------------------------------------

/// The sentence AWS refuses a volume copy smaller than its source with. Written out here,
/// independently of the service, so the suite pins the refusal and not the code that composes
/// it.
const COPY_SMALLER_THAN_SOURCE: &str =
    "The size of the volume copy must be greater than or equal to the source volume. Specify a \
     larger volume size and try again.";

/// The Region's first Availability Zone, read off `DescribeAvailabilityZones` rather than
/// written here.
async fn first_zone(router: &MultiServiceRouter) -> String {
    let (status, body) = invoke(router, "DescribeAvailabilityZones", &[]).await;
    assert_eq!(
        status, 200,
        "the Region must report its zones, got {status} with body {body}"
    );
    element(&body, "zoneName").unwrap_or_else(|| panic!("a Region reports zones: {body}"))
}

/// One source volume of `volume_type` at `size` GiB, as the id it was minted with.
async fn source_volume(
    router: &MultiServiceRouter,
    case: &str,
    volume_type: &str,
    size: i64,
) -> String {
    let zone = first_zone(router).await;
    let mut params = vec![
        param("AvailabilityZone", &zone),
        param("VolumeType", volume_type),
        param("Size", &size.to_string()),
    ];
    // "Required for io1 and io2 volumes" (`CreateVolumeRequest$Iops`).
    if volume_type.starts_with("io") {
        params.push(param("Iops", "100"));
    }
    let (status, body) = invoke(router, "CreateVolume", &params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the source volume must be created, got {status} with body {body}"
    );
    element(&body, "volumeId")
        .unwrap_or_else(|| panic!("case {case:?}: a created volume reports its id: {body}"))
}

/// RULE 1: every copy smaller than the volume it copies is refused `InvalidParameterValue`
/// with ONE sentence — the rows move the source's type and size and how far below it the
/// request asks, and each of them reads the same, because the sentence carries no value from
/// the request at all.
#[tokio::test]
async fn a_copy_smaller_than_its_source_is_refused_in_one_fixed_sentence() {
    // (the source's type, the source's size, how many GiB below it the copy asks for)
    let rows: [(&str, i64, i64); 6] = [
        ("gp3", 8, 1),
        ("gp3", 100, 99),
        ("gp2", 16, 8),
        ("io1", 400, 396),
        ("st1", 125, 1),
        ("standard", 64, 63),
    ];

    for (volume_type, size, below) in rows {
        let requested = size - below;
        let case = format!("a {volume_type} source of {size} GiB copied at {requested} GiB");
        let (router, _engine) = emulator();
        let source_id = source_volume(&router, &case, volume_type, size).await;
        let params = vec![
            param("SourceVolumeId", &source_id),
            param("Size", &requested.to_string()),
        ];
        assert_refusal(
            &case,
            &router,
            "CopyVolumes",
            &params,
            REFUSAL,
            INVALID_PARAMETER_VALUE,
            COPY_SMALLER_THAN_SOURCE,
        )
        .await;

        // The refused copy stored nothing: the source is still the only volume the account
        // holds.
        let (status, body) = invoke(&router, "DescribeVolumes", &[]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: DescribeVolumes must answer, got {status} with body {body}"
        );
        let reported = super::ec2_query::elements(&body, "volumeId");
        assert_eq!(
            reported,
            vec![source_id.clone()],
            "case {case:?}: a refused copy stores nothing, got {reported:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// RULE 2: a duplicate transit gateway route names the destination AND the table
// ---------------------------------------------------------------------------

/// The route tables of one freshly created transit gateway: its default association table and
/// one more created beside it, so a row can hold the same destination in either.
async fn route_tables(router: &MultiServiceRouter) -> (String, String) {
    let (status, body) = invoke(router, "CreateTransitGateway", &[]).await;
    assert_eq!(
        status, 200,
        "CreateTransitGateway must succeed, got {status} with body {body}"
    );
    let default_table = element(&body, "associationDefaultRouteTableId")
        .unwrap_or_else(|| panic!("a created gateway reports its association table: {body}"));
    let transit_gateway_id = element(&body, "transitGatewayId")
        .unwrap_or_else(|| panic!("a created gateway reports its own id: {body}"));
    let (status, body) = invoke(
        router,
        "CreateTransitGatewayRouteTable",
        &[param("TransitGatewayId", &transit_gateway_id)],
    )
    .await;
    assert_eq!(
        status, 200,
        "CreateTransitGatewayRouteTable must succeed, got {status} with body {body}"
    );
    let additional_table = element(&body, "transitGatewayRouteTableId")
        .unwrap_or_else(|| panic!("a created route table reports its own id: {body}"));
    (default_table, additional_table)
}

/// RULE 2: a second static route for a destination a transit gateway route table already
/// routes is refused `RouteAlreadyExists`, and the sentence names BOTH sides of the conflict —
/// the destination the request sent and the route table it addressed.
///
/// The rows move the address family and the prefix length of the destination, and each is
/// asked of BOTH route tables, so the table named in the sentence is the one the request
/// addressed rather than one the suite happened to create first.
#[tokio::test]
async fn a_duplicate_transit_gateway_route_names_the_destination_and_its_route_table() {
    let destinations: [(&str, &str); 4] = [
        ("an IPv4 /24", "10.137.0.0/24"),
        ("an IPv4 /16", "172.20.0.0/16"),
        ("an IPv4 host route", "192.0.2.7/32"),
        ("an IPv6 /64", "2001:db8:1::/64"),
    ];

    let (router, _engine) = emulator();
    let (default_table, additional_table) = route_tables(&router).await;

    for (family, destination) in destinations {
        for (which, route_table_id) in [
            ("the default association table", &default_table),
            ("a route table created beside it", &additional_table),
        ] {
            let case = format!("{family} in {which}");
            let params = vec![
                param("TransitGatewayRouteTableId", route_table_id),
                param("DestinationCidrBlock", destination),
                param("Blackhole", "true"),
            ];
            let (status, body) = invoke(&router, "CreateTransitGatewayRoute", &params).await;
            assert_eq!(
                status, 200,
                "case {case:?}: the first create must succeed, got {status} with body {body}"
            );

            assert_refusal(
                &case,
                &router,
                "CreateTransitGatewayRoute",
                &params,
                REFUSAL,
                ROUTE_ALREADY_EXISTS,
                &format!(
                    "Route {destination} already exists in Transit Gateway Route Table \
                     {route_table_id}."
                ),
            )
            .await;
        }
    }

    // Each table still holds exactly the destinations it was given once: the refusals wrote
    // nothing.
    for (which, route_table_id) in [
        ("the default association table", &default_table),
        ("a route table created beside it", &additional_table),
    ] {
        let mut params = vec![param("TransitGatewayRouteTableId", route_table_id)];
        params.extend(super::ec2_query::filters(&[("type", &["static"])]));
        let (status, body) = invoke(&router, "SearchTransitGatewayRoutes", &params).await;
        assert_eq!(
            status, 200,
            "case {which:?}: the search must answer, got {status} with body {body}"
        );
        let reported = super::ec2_query::elements(&body, "destinationCidrBlock");
        assert_eq!(
            reported.len(),
            destinations.len(),
            "case {which:?}: expected {} routes, got {reported:?}",
            destinations.len()
        );
    }
}

// ---------------------------------------------------------------------------
// RULE 3: the AFI delete decodes the id it reads
// ---------------------------------------------------------------------------

/// RULE 3: `DeleteFpgaImage` answers an AFI id it can READ that the
/// account holds no image under with the not-found class and that operation's own sentence,
/// and a value it cannot read with the malformed class — so a client that retries a
/// not-found never loops on input it should have been told is unreadable. What it can read is
/// the SHORT published form, whose eight hexadecimal digits are the identifier itself, and a
/// LONG-form value its own mint could have issued, that form being an obfuscated identifier
/// the service decodes before any lookup.
///
/// The rows move which published form an unresolved id is written in and which way a value
/// falls outside what the delete can read (the prefix alone, another kind's prefix, a digit
/// count between the forms, a non-hexadecimal digit, upper case, the all-zero placeholder, a
/// hand-written long form), and the delete of a
/// stored AFI at the end shows that the table refused the IDS it named rather than the
/// operation.
#[tokio::test]
async fn an_unassigned_afi_id_of_the_published_form_is_not_found_rather_than_malformed() {
    let (router, engine) = emulator();
    let (stored_id, _) = seed_fpga_image(&engine, "operation-worded-refusals");

    // (case, the id, the code, the sentence)
    let long_echo = format!("afi-{}", "a".repeat(MAX_ECHOED_RESOURCE_ID_CHARS * 2));
    let rows: Vec<(&str, String, &str, String)> = vec![
        (
            "the short id form, which nothing is stored under",
            "afi-12345678".to_string(),
            INVALID_FPGA_IMAGE_ID_NOT_FOUND,
            "Image ID 'afi-12345678' not found.".to_string(),
        ),
        (
            "a hand-written long-form id the mint never issued",
            "afi-0123456789abcdef0".to_string(),
            INVALID_FPGA_IMAGE_ID_MALFORMED,
            "Image ID 'afi-0123456789abcdef0' is invalid.".to_string(),
        ),
        (
            "a long-form id whose leading digit is above zero",
            "afi-1234567890abcdef0".to_string(),
            INVALID_FPGA_IMAGE_ID_MALFORMED,
            "Image ID 'afi-1234567890abcdef0' is invalid.".to_string(),
        ),
        (
            "the prefix alone",
            "afi-".to_string(),
            INVALID_FPGA_IMAGE_ID_MALFORMED,
            "Image ID 'afi-' is invalid.".to_string(),
        ),
        (
            "another resource kind's prefix",
            "ami-0123456789abcdef0".to_string(),
            INVALID_FPGA_IMAGE_ID_MALFORMED,
            "Image ID 'ami-0123456789abcdef0' is invalid.".to_string(),
        ),
        (
            "a digit count between the two published forms",
            "afi-0123456789".to_string(),
            INVALID_FPGA_IMAGE_ID_MALFORMED,
            "Image ID 'afi-0123456789' is invalid.".to_string(),
        ),
        (
            "a digit outside lowercase hexadecimal",
            "afi-0123456789abcdefg".to_string(),
            INVALID_FPGA_IMAGE_ID_MALFORMED,
            "Image ID 'afi-0123456789abcdefg' is invalid.".to_string(),
        ),
        (
            "an upper-case suffix",
            "afi-0123456789ABCDEF0".to_string(),
            INVALID_FPGA_IMAGE_ID_MALFORMED,
            "Image ID 'afi-0123456789ABCDEF0' is invalid.".to_string(),
        ),
        (
            // The placeholder every client reaches for, which the mint counting from one can
            // never produce.
            "the all-zero placeholder",
            format!("afi-{}", "0".repeat(17)),
            INVALID_FPGA_IMAGE_ID_MALFORMED,
            format!("Image ID 'afi-{}' is invalid.", "0".repeat(17)),
        ),
        (
            // Far longer than any id EC2 issues: the sentence names the leading
            // `MAX_ECHOED_RESOURCE_ID_CHARS` characters of it and no more.
            "a value longer than the sentence repeats back",
            long_echo.clone(),
            INVALID_FPGA_IMAGE_ID_MALFORMED,
            format!(
                "Image ID '{}' is invalid.",
                long_echo
                    .chars()
                    .take(MAX_ECHOED_RESOURCE_ID_CHARS)
                    .collect::<String>()
            ),
        ),
    ];

    for (case, fpga_image_id, code, message) in rows {
        assert_refusal(
            case,
            &router,
            "DeleteFpgaImage",
            &[param("FpgaImageId", &fpga_image_id)],
            REFUSAL,
            code,
            &message,
        )
        .await;
    }

    // The refusals were about the ids: the AFI the account DOES hold is deleted, and its own
    // id then answers the same not-found sentence.
    let (status, body) = invoke(
        &router,
        "DeleteFpgaImage",
        &[param("FpgaImageId", &stored_id)],
    )
    .await;
    assert_eq!(
        status, 200,
        "the stored AFI {stored_id:?} must be deleted, got {status} with body {body}"
    );
    assert_refusal(
        "the stored AFI after its delete",
        &router,
        "DeleteFpgaImage",
        &[param("FpgaImageId", &stored_id)],
        REFUSAL,
        INVALID_FPGA_IMAGE_ID_NOT_FOUND,
        &format!("Image ID '{stored_id}' not found."),
    )
    .await;
}

// ---------------------------------------------------------------------------
// RULE 4: one wording for a Fleet id that resolves to nothing
// ---------------------------------------------------------------------------

/// RULE 4: a Capacity Reservation Fleet id the account holds no Fleet under is answered
/// `InvalidCapacityReservationFleetId.NotFound` with AWS's one sentence for that code, by the
/// cancel and by the describe alike — the rows move the id the request names, and both
/// operations are asked each id, so no operation words one cause its own way.
#[tokio::test]
async fn a_fleet_id_that_resolves_to_nothing_reads_the_same_everywhere() {
    let (router, _engine) = emulator();

    let fleet_ids = [
        "crf-0a1b2c3d4e5f60718",
        "crf-00000000000000001",
        "crf-0ffffffffffffffff",
    ];

    for fleet_id in fleet_ids {
        let message = format!("Capacity Reservation Fleet ID '{fleet_id}' is not found");
        for action in [
            "CancelCapacityReservationFleets",
            "DescribeCapacityReservationFleets",
        ] {
            let params = indexed("CapacityReservationFleetId", &[fleet_id]);
            assert_refusal(
                &format!("{action} naming {fleet_id}"),
                &router,
                action,
                &params,
                REFUSAL,
                INVALID_FLEET_ID_NOT_FOUND,
                &message,
            )
            .await;
        }
    }
}

// ---------------------------------------------------------------------------
// RULE 5: the acceptance names the id form its ServiceId expected
// ---------------------------------------------------------------------------

/// RULE 5: a `ServiceId` the acceptance of VPC endpoint connections cannot read is refused
/// `InvalidVpcEndpointServiceId.Malformed` with that operation's own sentence, which names the
/// form it expected and the character rule behind it.
///
/// The rows move the SHAPE of the value — a word that is no id at all, the prefix without its
/// suffix, another kind's prefix, upper case, a value carrying the characters that are
/// significant in the XML envelope the sentence comes back inside, and one far longer than any
/// id EC2 issues, which the sentence names the leading `MAX_ECHOED_RESOURCE_ID_CHARS`
/// characters of.
#[tokio::test]
async fn an_unreadable_endpoint_service_id_names_the_form_the_acceptance_expected() {
    let (router, _engine) = emulator();

    let long_value = format!("{VPC_ENDPOINT_SERVICE_ID_PREFIX}-{}", "a".repeat(300));
    let values: Vec<(&str, String)> = vec![
        ("a word that is no id at all", "__NOT_A_SERVICE_ID__".to_string()),
        ("the prefix without a suffix", format!("{VPC_ENDPOINT_SERVICE_ID_PREFIX}-")),
        (
            "the endpoint id space rather than the service's",
            "vpce-0123456789abcdef0".to_string(),
        ),
        (
            "an upper-case suffix",
            format!("{VPC_ENDPOINT_SERVICE_ID_PREFIX}-0123456789ABCDEF0"),
        ),
        (
            "a value carrying XML metacharacters",
            format!("{VPC_ENDPOINT_SERVICE_ID_PREFIX}-<&'\"0a1b"),
        ),
        ("a value longer than the sentence repeats back", long_value),
    ];

    for (case, value) in values {
        let echoed: String = value.chars().take(MAX_ECHOED_RESOURCE_ID_CHARS).collect();
        let expected = format!(
            "Invalid Id: '{echoed}' (expecting '{VPC_ENDPOINT_SERVICE_ID_PREFIX}-...; the Id may \
             only contain lowercase alphanumeric characters and two dashes')"
        );
        let mut params = vec![param("ServiceId", &value)];
        params.extend(indexed("VpcEndpointId", &["vpce-0123456789abcdef0"]));
        assert_refusal(
            case,
            &router,
            "AcceptVpcEndpointConnections",
            &params,
            REFUSAL,
            INVALID_VPC_ENDPOINT_SERVICE_ID_MALFORMED,
            &expected,
        )
        .await;
    }
}

// ---------------------------------------------------------------------------
// RULE 6: EnableVolumeIO's two input faults are two classes
// ---------------------------------------------------------------------------

/// RULE 6: `EnableVolumeIO` reads `volumeId` as a request PARAMETER, so a value outside the
/// volume id space is `InvalidParameterValue` naming the member and the form it expected,
/// while a value INSIDE that space which resolves to no volume of the account is the internal
/// error this operation answers that cause with — two faults a caller can tell apart.
///
/// The rows move which way a value falls outside the id space (no prefix, another kind's
/// prefix, upper case, a digit count between the published forms) and which way one inside it
/// resolves to nothing (either published form, the all-zero placeholder, an identifier the
/// mint never reached).
#[tokio::test]
async fn enable_volume_io_tells_an_unreadable_volume_id_from_one_that_resolves_to_nothing() {
    let (router, _engine) = emulator();

    let unreadable: [(&str, &str); 5] = [
        ("a word that is no id at all", "not-a-real-volume-id"),
        ("no prefix at all", "0123456789abcdef0"),
        ("another resource kind's prefix", "snap-0123456789abcdef0"),
        ("an upper-case suffix", "vol-0123456789ABCDEF0"),
        ("a digit count between the published forms", "vol-0123456789"),
    ];
    for (case, volume_id) in unreadable {
        assert_refusal(
            case,
            &router,
            "EnableVolumeIO",
            &[param("VolumeId", volume_id)],
            REFUSAL,
            INVALID_PARAMETER_VALUE,
            &format!(
                "Value ({volume_id}) for parameter volumeId is invalid. Expected: \
                 '{VOLUME_ID_PREFIX}-...'."
            ),
        )
        .await;
    }

    let unresolved: [(&str, String); 4] = [
        (
            "the long id form, which nothing is stored under",
            "vol-0123456789abcdef0".to_string(),
        ),
        (
            "the short id form, which nothing is stored under",
            "vol-0abc1234".to_string(),
        ),
        (
            "the all-zero placeholder",
            format!("vol-{}", "0".repeat(17)),
        ),
        (
            "a long-form identifier the mint never reached",
            "vol-00000000000000999".to_string(),
        ),
    ];
    for (case, volume_id) in unresolved {
        assert_refusal(
            case,
            &router,
            "EnableVolumeIO",
            &[param("VolumeId", &volume_id)],
            INTERNAL_ERROR_STATUS,
            INTERNAL_ERROR,
            "An internal error has occurred",
        )
        .await;
    }

    // The refusals are about the VALUE and not the operation: the volume the account holds is
    // resolved, and answered for its own state instead ("Enables I/O operations for a volume
    // that had I/O operations DISABLED" — a volume whose I/O is on has nothing to enable).
    let case = "the volume the account holds";
    let volume_id = source_volume(&router, case, "gp3", 8).await;
    let (status, body) = invoke(
        &router,
        "EnableVolumeIO",
        &[param("VolumeId", &volume_id)],
    )
    .await;
    assert_eq!(
        status, REFUSAL,
        "case {case:?}: expected HTTP {REFUSAL}, got {status} with body {body}"
    );
    let code = error_code(&body);
    assert_eq!(
        code, "IncorrectState",
        "case {case:?}: expected the volume's own state to decide, got {code:?} in {body}"
    );
}

// ---------------------------------------------------------------------------
// RULE 7: the provision's three classes, in the order it asks them
// ---------------------------------------------------------------------------

/// The form fields of one `ProvisionByoipCidr` call for `cidr`, carrying the authorization
/// document when `authorized` — "a signed document that proves that you are authorized to
/// bring the specified IP address range to Amazon using BYOIP"
/// (`ProvisionByoipCidrRequest$CidrAuthorizationContext`), whose contents are a credential no
/// emulator can check.
fn provision_params(cidr: &str, authorized: bool) -> Vec<(String, String)> {
    let mut params = vec![param("Cidr", cidr)];
    if authorized {
        params.push(param(
            "CidrAuthorizationContext.Message",
            "1|aws|000000000000|81.2.69.0/24|20991231|SHA256|RSAPSS",
        ));
        params.push(param(
            "CidrAuthorizationContext.Signature",
            "signed-authorization-message",
        ));
    }
    params
}

/// RULE 7: `ProvisionByoipCidr` reads the FORM of the range it was sent before the
/// authorization document it was not given, and holds the range to the published bounds only
/// once that document is in hand — so a value that is no address range, a request that proves
/// nothing, and a range outside what a provision admits are three classes.
///
/// The rows move the way a value fails to read as a range (no separator, an octet past 255, a
/// prefix length past the address size, an address with no prefix at all) beside the ranges
/// that DO read, so the order holds for every shape of input rather than for one recorded
/// value.
#[tokio::test]
async fn the_provision_reads_the_range_then_the_document_then_the_published_bounds() {
    let (router, _engine) = emulator();

    // A value that is no address range at all: answered for its FORM whether the document is
    // there or not, because there is nothing the document could prove about it.
    let unreadable = [
        "not-a-cidr",
        "999.999.999.0/24",
        "81.2.69.0/33",
        "81.2.69.0",
        "2001:db8::/129",
    ];
    for cidr in unreadable {
        for authorized in [false, true] {
            let case = format!("{cidr:?} with authorized={authorized}");
            assert_refusal(
                &case,
                &router,
                "ProvisionByoipCidr",
                &provision_params(cidr, authorized),
                REFUSAL,
                INVALID_PARAMETER_VALUE,
                &format!("The CIDR ({cidr}) is not valid."),
            )
            .await;
        }
    }

    // A range that DOES read, carrying no document: the parameter the request left out is what
    // it is told about, whatever else is true of the range.
    let readable = [
        "81.2.69.0/24",
        // Reserved space, and more specific than a provision admits: both are properties of
        // the range the document proves nothing about yet, so neither is reported first.
        "203.0.113.0/24",
        "81.2.69.0/25",
        "2001:db8::/48",
    ];
    for cidr in readable {
        assert_refusal(
            &format!("{cidr:?} with no authorization document"),
            &router,
            "ProvisionByoipCidr",
            &provision_params(cidr, false),
            REFUSAL,
            MISSING_PARAMETER,
            "You must provide a CidrAuthorizationContext parameter.",
        )
        .await;
    }

    // With the document in hand, the range's own eligibility decides: the public range is
    // brought, and the two the published bounds exclude are refused for those bounds.
    let (status, body) = invoke(
        &router,
        "ProvisionByoipCidr",
        &provision_params("81.2.69.0/24", true),
    )
    .await;
    assert_eq!(
        status, 200,
        "a public range with the document must be brought, got {status} with body {body}"
    );
    assert_eq!(
        element(&body, "cidr").as_deref(),
        Some("81.2.69.0/24"),
        "the range is brought as the request named it, got {body}"
    );

    for (case, cidr, message) in [
        (
            "a range outside public space",
            "203.0.113.0/24",
            "Value (203.0.113.0/24) for parameter cidr is invalid. Only a public address range \
             can be provisioned.",
        ),
        (
            "a range more specific than the family admits",
            "81.2.69.0/25",
            "Value (81.2.69.0/25) for parameter cidr is invalid. The most specific prefix that \
             can be provisioned is /24.",
        ),
    ] {
        assert_refusal(
            case,
            &router,
            "ProvisionByoipCidr",
            &provision_params(cidr, true),
            REFUSAL,
            INVALID_PARAMETER_VALUE,
            message,
        )
        .await;
    }
}
