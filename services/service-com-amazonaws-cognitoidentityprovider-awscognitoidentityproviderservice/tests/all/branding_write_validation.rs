// SPDX-License-Identifier: CC0-1.0

//! What a BRANDING write has to carry, driven through the router exactly as an
//! SDK drives it (`POST /` with
//! `X-Amz-Target: AWSCognitoIdentityProviderService.<Op>`).
//!
//! Three rules, each asserted over a table that spans the class it generalises
//! over rather than the one value a recording carried:
//!
//! * An asset's `Extension` is "the file type of the image file" and `Bytes` is
//!   "the image file, in Base64-encoded binary" (`AssetType` in this service's
//!   model), so the two describe ONE file: bytes whose own signature identifies
//!   a file type have to be of the type the extension beside them names.
//! * An asset `Category` whose name states the file type its role is served in —
//!   the favicon a browser fetches as `favicon.ico` and the one it fetches as an
//!   SVG, which `AssetCategoryType` carries as separate categories — takes a file
//!   of that type and no other.
//! * A branding option whose values are a closed set of tokens takes one of that
//!   set, so a `Settings` document that gives one another token is refused. Both
//!   writers of a style — the create and the update — apply all three rules, and
//!   a refused write stores nothing.
//!
//! And the classic hosted UI logo is bounded by the size that branding is
//! published with: `SetUICustomization` takes a file of up to 100 KB and refuses
//! one above it, whatever `ImageFileType`'s own modelled length admits.

use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::attribute_write_value_rules::{
    call, error_code, error_message, ok, pool, router, INVALID_PARAMETER,
};

/// The largest classic hosted UI logo the service takes, the published 100 KB
/// ceiling counted over the file's own bytes.
const MAX_LOGO_BYTES: usize = 100 * 1024;

/// A PNG file's own signature (the eight bytes every PNG begins with).
const PNG_BYTES: &[u8] = b"\x89PNG\r\n\x1a\n rest of the file";

/// A JPEG file's own signature.
const JPEG_BYTES: &[u8] = b"\xff\xd8\xff\xe0\x00\x10JFIF\x00 rest of the file";

/// A WebP file's own signature: the RIFF container naming the WEBP form.
const WEBP_BYTES: &[u8] = b"RIFF\x24\x00\x00\x00WEBPVP8 rest of the file";

/// An ICO file's own signature.
const ICO_BYTES: &[u8] = b"\x00\x00\x01\x00\x01\x00 rest of the file";

/// An SVG file: an XML document, which carries no binary signature.
const SVG_BYTES: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>";

/// An app client of `user_pool_id` a branding style can be assigned to, and its
/// minted `ClientId`.
async fn branding_client(router: &MultiServiceRouter, user_pool_id: &str, name: &str) -> String {
    ok(
        router,
        "CreateUserPoolClient",
        &json!({ "UserPoolId": user_pool_id, "ClientName": name }),
    )
    .await["UserPoolClient"]["ClientId"]
        .as_str()
        .expect("a minted client id")
        .to_string()
}

/// One image file as the wire carries it: `Bytes` is a blob, so it travels
/// base64-encoded.
fn asset(category: &str, color_mode: &str, extension: &str, bytes: &[u8]) -> Value {
    json!({
        "Category": category,
        "ColorMode": color_mode,
        "Extension": extension,
        "Bytes": ::aws_smithy_types::base64::encode(bytes),
    })
}

/// One row of the asset table: the file a style supplies and whether the style
/// may hold it.
struct AssetRow {
    case: &'static str,
    category: &'static str,
    extension: &'static str,
    bytes: &'static [u8],
    /// The `errorMessage` the refusal reports for this file, or `None` for a file
    /// the style holds.
    finding: Option<&'static str>,
}

/// The rows span every file type `AssetExtensionType` admits, the two categories
/// whose name states a file type and one that states none, bytes that identify
/// no file type at all, and the empty blob the model's own minimum admits.
const ASSET_ROWS: &[AssetRow] = &[
    AssetRow {
        case: "a PNG file declared PNG",
        category: "PAGE_FOOTER_LOGO",
        extension: "PNG",
        bytes: PNG_BYTES,
        finding: None,
    },
    AssetRow {
        case: "an SVG file declared PNG",
        category: "PAGE_FOOTER_LOGO",
        extension: "PNG",
        bytes: SVG_BYTES,
        finding: Some(
            "Provided Extension does not match detected Extension. Detected extension: SVG; \
             Provided extension: PNG",
        ),
    },
    AssetRow {
        case: "a PNG file declared JPEG",
        category: "FORM_LOGO",
        extension: "JPEG",
        bytes: PNG_BYTES,
        finding: Some(
            "Provided Extension does not match detected Extension. Detected extension: PNG; \
             Provided extension: JPEG",
        ),
    },
    AssetRow {
        case: "a JPEG file declared JPEG",
        category: "FORM_LOGO",
        extension: "JPEG",
        bytes: JPEG_BYTES,
        finding: None,
    },
    AssetRow {
        case: "a WebP file declared WEBP",
        category: "PAGE_BACKGROUND",
        extension: "WEBP",
        bytes: WEBP_BYTES,
        finding: None,
    },
    AssetRow {
        case: "a WebP file declared SVG",
        category: "PAGE_BACKGROUND",
        extension: "SVG",
        bytes: WEBP_BYTES,
        finding: Some(
            "Provided Extension does not match detected Extension. Detected extension: WEBP; \
             Provided extension: SVG",
        ),
    },
    AssetRow {
        case: "an ICO file for the category that names ICO",
        category: "FAVICON_ICO",
        extension: "ICO",
        bytes: ICO_BYTES,
        finding: None,
    },
    AssetRow {
        case: "a PNG file for the category that names ICO",
        category: "FAVICON_ICO",
        extension: "PNG",
        bytes: PNG_BYTES,
        finding: Some("FAVICON_ICO extension type must be one of [ICO]."),
    },
    AssetRow {
        case: "an SVG file for the category that names SVG",
        category: "FAVICON_SVG",
        extension: "SVG",
        bytes: SVG_BYTES,
        finding: None,
    },
    AssetRow {
        case: "a PNG file for the category that names SVG",
        category: "FAVICON_SVG",
        extension: "PNG",
        bytes: PNG_BYTES,
        finding: Some("FAVICON_SVG extension type must be one of [SVG]."),
    },
    AssetRow {
        case: "bytes that identify no file type at all",
        category: "PAGE_HEADER_LOGO",
        extension: "PNG",
        bytes: b"\x07\x07 not a file of any type",
        finding: None,
    },
    AssetRow {
        case: "the empty blob, the modelled AssetBytesType minimum",
        category: "IDP_BUTTON_ICON",
        extension: "WEBP",
        bytes: b"",
        finding: None,
    },
];

/// The whole sentence a refused asset carries, from the finding reported for it.
fn asset_refusal(row: &AssetRow, finding: &str) -> String {
    format!(
        "Invalid assets provided. Validation errors: [{{category: {}, extension: {}, \
         colorMode: DARK, errorMessage: \"{finding}\"}}]",
        row.category, row.extension
    )
}

#[tokio::test]
async fn an_assets_bytes_and_category_decide_the_file_type_a_style_may_hold() {
    let router = router();
    let user_pool_id = pool(&router, "asset-validation", json!({})).await;

    for (index, row) in ASSET_ROWS.iter().enumerate() {
        let case = row.case;
        let client_id = branding_client(&router, &user_pool_id, &format!("asset-{index}")).await;
        let file = asset(row.category, "DARK", row.extension, row.bytes);
        let (status, payload) = call(
            &router,
            "CreateManagedLoginBranding",
            &json!({
                "UserPoolId": user_pool_id.clone(),
                "ClientId": client_id.clone(),
                "Assets": [file.clone()],
            }),
        )
        .await;

        match row.finding {
            None => {
                assert_eq!(
                    status, 200,
                    "case {case:?}: a file the style may hold is stored, got {status} with \
                     {payload}"
                );
                let stored = &payload["ManagedLoginBranding"]["Assets"];
                assert_eq!(
                    stored[0]["Extension"],
                    json!(row.extension),
                    "case {case:?}: the stored file keeps the type it was declared with, got \
                     {stored}"
                );
            }
            Some(finding) => {
                let expected = asset_refusal(row, finding);
                assert_eq!(
                    (status, error_code(&payload), error_message(&payload)),
                    (400, INVALID_PARAMETER, expected.as_str()),
                    "case {case:?}: expected the asset refusal, got {status} with {payload}"
                );
                // Nothing was stored for the app client the refused create named.
                let (read_status, read_body) = call(
                    &router,
                    "DescribeManagedLoginBrandingByClient",
                    &json!({ "UserPoolId": user_pool_id.clone(), "ClientId": client_id.clone() }),
                )
                .await;
                assert_eq!(
                    (read_status, error_code(&read_body)),
                    (400, "ResourceNotFoundException"),
                    "case {case:?}: a refused create must store no style, got {read_status} \
                     with {read_body}"
                );
            }
        }
    }
}

/// One row of the settings table: the document a style supplies and the option
/// path a refusal names, or `None` for a document the style may hold.
struct SettingsRow {
    case: &'static str,
    settings: fn() -> Value,
    refused_option: Option<&'static str>,
}

/// The rows span the enumerated options this service publishes a default for —
/// the display mode a style is rendered in, the spacing of its layout, and the
/// file types the favicon is served in, which is a LIST of tokens — each with a
/// value the option takes and one it does not, beside a document that names no
/// enumerated option at all and the value KINDS that are no token of a closed
/// set: a number, an object, a token where a list is meant and a list element
/// that is no token.
fn settings_rows() -> Vec<SettingsRow> {
    vec![
        SettingsRow {
            case: "the display mode the style is rendered in",
            settings: || json!({ "categories": { "global": { "colorSchemeMode": "DARK" } } }),
            refused_option: None,
        },
        SettingsRow {
            case: "a display mode the option does not take",
            settings: || json!({ "categories": { "global": { "colorSchemeMode": "SEPIA" } } }),
            refused_option: Some("categories.global.colorSchemeMode"),
        },
        SettingsRow {
            case: "the layout's spacing",
            settings: || json!({ "categories": { "global": { "spacingDensity": "COMPACT" } } }),
            refused_option: None,
        },
        SettingsRow {
            case: "a spacing the option does not take",
            settings: || json!({ "categories": { "global": { "spacingDensity": "ROOMY" } } }),
            refused_option: Some("categories.global.spacingDensity"),
        },
        SettingsRow {
            case: "the file types the favicon is served in",
            settings: || json!({ "components": { "favicon": { "enabledTypes": ["ICO", "SVG"] } } }),
            refused_option: None,
        },
        SettingsRow {
            case: "a favicon file type the option does not take",
            settings: || json!({ "components": { "favicon": { "enabledTypes": ["ICO", "GIF"] } } }),
            refused_option: Some("components.favicon.enabledTypes"),
        },
        SettingsRow {
            case: "a document that names no enumerated option",
            settings: || json!({ "components": { "form": { "borderRadius": 4 } } }),
            refused_option: None,
        },
        SettingsRow {
            case: "a number where an enumerated option takes a token",
            settings: || json!({ "categories": { "global": { "colorSchemeMode": 5 } } }),
            refused_option: Some("categories.global.colorSchemeMode"),
        },
        SettingsRow {
            case: "an object where an enumerated option takes a token",
            settings: || json!({ "categories": { "global": { "spacingDensity": {} } } }),
            refused_option: Some("categories.global.spacingDensity"),
        },
        SettingsRow {
            case: "a token where an enumerated option takes a list of them",
            settings: || json!({ "components": { "favicon": { "enabledTypes": "ICO" } } }),
            refused_option: Some("components.favicon.enabledTypes"),
        },
        SettingsRow {
            case: "a list element that is no token at all",
            settings: || json!({ "components": { "favicon": { "enabledTypes": [true] } } }),
            refused_option: Some("components.favicon.enabledTypes"),
        },
    ]
}

#[tokio::test]
async fn an_enumerated_branding_option_takes_only_the_values_it_admits() {
    let router = router();
    let user_pool_id = pool(&router, "settings-validation", json!({})).await;

    for (index, row) in settings_rows().into_iter().enumerate() {
        let case = row.case;
        let settings = (row.settings)();
        let client_id = branding_client(&router, &user_pool_id, &format!("settings-{index}")).await;
        let expected = row.refused_option.map(|option| {
            format!(
                "Invalid settings provided. Validation errors: [{{property: $.{option}, \
                 errorType: InvalidValue}}]"
            )
        });

        // The CREATE applies the rule.
        let (status, payload) = call(
            &router,
            "CreateManagedLoginBranding",
            &json!({
                "UserPoolId": user_pool_id.clone(),
                "ClientId": client_id.clone(),
                "Settings": settings.clone(),
            }),
        )
        .await;
        match &expected {
            None => assert_eq!(
                status, 200,
                "case {case:?}: a document the style may hold is stored, got {status} with \
                 {payload}"
            ),
            Some(expected) => assert_eq!(
                (status, error_code(&payload), error_message(&payload)),
                (400, INVALID_PARAMETER, expected.as_str()),
                "case {case:?}: expected the settings refusal, got {status} with {payload}"
            ),
        }

        // And so does the UPDATE, against a style that already exists.
        let stored_client =
            branding_client(&router, &user_pool_id, &format!("settings-update-{index}")).await;
        let created = ok(
            &router,
            "CreateManagedLoginBranding",
            &json!({
                "UserPoolId": user_pool_id.clone(),
                "ClientId": stored_client,
                "Settings": { "components": { "form": { "borderWidth": 1 } } },
            }),
        )
        .await;
        let branding_id = created["ManagedLoginBranding"]["ManagedLoginBrandingId"]
            .as_str()
            .expect("a minted branding id")
            .to_string();
        let (status, payload) = call(
            &router,
            "UpdateManagedLoginBranding",
            &json!({
                "UserPoolId": user_pool_id.clone(),
                "ManagedLoginBrandingId": branding_id.clone(),
                "Settings": settings.clone(),
            }),
        )
        .await;
        match &expected {
            None => assert_eq!(
                status, 200,
                "case {case:?}: the update stores a document the style may hold, got {status} \
                 with {payload}"
            ),
            Some(expected) => {
                assert_eq!(
                    (status, error_code(&payload), error_message(&payload)),
                    (400, INVALID_PARAMETER, expected.as_str()),
                    "case {case:?}: the update must state the same refusal, got {status} with \
                     {payload}"
                );
                // The refused update left the stored style exactly as it was.
                let read = ok(
                    &router,
                    "DescribeManagedLoginBranding",
                    &json!({
                        "UserPoolId": user_pool_id.clone(),
                        "ManagedLoginBrandingId": branding_id,
                    }),
                )
                .await;
                assert_eq!(
                    read["ManagedLoginBranding"]["Settings"],
                    json!({ "components": { "form": { "borderWidth": 1 } } }),
                    "case {case:?}: a refused update must not touch the stored style, got {read}"
                );
            }
        }
    }
}

/// One row of the logo table: how many bytes the logo carries and whether the
/// level takes it.
struct LogoRow {
    case: &'static str,
    bytes: usize,
    served: bool,
}

/// The rows sit on the published ceiling and one byte past it, beside the empty
/// file the modelled minimum admits.
const LOGO_ROWS: &[LogoRow] = &[
    LogoRow {
        case: "no bytes at all, the modelled ImageFileType minimum",
        bytes: 0,
        served: true,
    },
    LogoRow {
        case: "a logo one byte inside the ceiling",
        bytes: MAX_LOGO_BYTES - 1,
        served: true,
    },
    LogoRow {
        case: "a logo at the ceiling",
        bytes: MAX_LOGO_BYTES,
        served: true,
    },
    LogoRow {
        case: "a logo one byte past the ceiling",
        bytes: MAX_LOGO_BYTES + 1,
        served: false,
    },
];

#[tokio::test]
async fn the_classic_hosted_ui_logo_is_bounded_by_the_published_size() {
    let router = router();
    let user_pool_id = pool(&router, "logo-size", json!({})).await;

    for row in LOGO_ROWS {
        let case = row.case;
        // A PNG file of the row's size: the signature, then filler.
        let mut logo = PNG_BYTES[..PNG_BYTES.len().min(row.bytes)].to_vec();
        logo.resize(row.bytes, b'p');
        let mut body = Map::new();
        body.insert("UserPoolId".to_string(), json!(user_pool_id));
        body.insert(
            "ImageFile".to_string(),
            json!(::aws_smithy_types::base64::encode(logo.as_slice())),
        );
        let (status, payload) = call(&router, "SetUICustomization", &Value::Object(body)).await;

        if row.served {
            assert_eq!(
                status, 200,
                "case {case:?}: a logo the service takes is stored, got {status} with {payload}"
            );
            continue;
        }
        assert_eq!(
            (status, error_code(&payload), error_message(&payload)),
            (
                400,
                INVALID_PARAMETER,
                "Image file size exceeds maximum allowed size of 100KB",
            ),
            "case {case:?}: expected the size refusal, got {status} with {payload}"
        );
    }

    // The level still reports the last logo the service took, so the refusal
    // above stored nothing.
    let read = ok(
        &router,
        "GetUICustomization",
        &json!({ "UserPoolId": user_pool_id }),
    )
    .await;
    assert!(
        read["UICustomization"]["ImageUrl"].is_string(),
        "the level must still publish the logo it holds, got {read}"
    );
}
