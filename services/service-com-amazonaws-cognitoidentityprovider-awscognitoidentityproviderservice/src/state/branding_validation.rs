// SPDX-License-Identifier: CC0-1.0

//! What a BRANDING write has to carry: the size the classic hosted UI logo may
//! be, and the image files and option values a managed login style admits.
//!
//! Each rule below holds over the style a request would leave the pool with
//! rather than over one member in isolation, so the operations that write a
//! style — `CreateManagedLoginBranding` and `UpdateManagedLoginBranding` — ask
//! the same question of the same values and answer it with the same sentence.

/// The most bytes the classic hosted UI logo may carry.
///
/// `SetUICustomization.ImageFile` is "the image that you want to set as your
/// login in the classic hosted UI, as a Base64-formatted binary object" (this
/// service's model), and the Amazon Cognito Developer Guide's hosted UI
/// customization states the ceiling for that file as 100 KB: a larger file is
/// one Amazon Cognito will not take, whatever the member's own modelled length
/// admits. Counted over the DECODED bytes, which is the file itself rather than
/// the encoding it travelled in.
pub const MAX_UI_CUSTOMIZATION_IMAGE_BYTES: usize = 100 * 1024;

/// The message a `SetUICustomization` carrying a logo past
/// [`MAX_UI_CUSTOMIZATION_IMAGE_BYTES`] is refused with: the ceiling the file
/// missed, in the units the limit is published in, and nothing about the file
/// itself — a file past a maximum is larger than the maximum, so quoting it
/// would answer a request with the request.
pub const UI_CUSTOMIZATION_IMAGE_TOO_LARGE_MESSAGE: &str =
    "Image file size exceeds maximum allowed size of 100KB";

/// The refusal the logo of a classic hosted UI customization earns, or `None`
/// for a file the level may hold — including a request that carries no file at
/// all, which customizes no logo.
#[must_use]
pub fn ui_customization_image_refusal(image_file: Option<&[u8]>) -> Option<String> {
    image_file
        .filter(|bytes| bytes.len() > MAX_UI_CUSTOMIZATION_IMAGE_BYTES)
        .map(|_| UI_CUSTOMIZATION_IMAGE_TOO_LARGE_MESSAGE.to_string())
}

/// The refusal an `Assets` list earns, or `None` where every image file in it is
/// one a managed login style may hold.
///
/// Two rules, each from what an `AssetType` member states:
///
/// * `Category` is "the category that the image corresponds to in your managed
///   login configuration" and two of those categories NAME the file type their
///   role is served in — a browser asks for a site's `favicon.ico` as an ICO
///   file and for its SVG favicon as an SVG one, which is why
///   `AssetCategoryType` carries the two as separate categories — so a file
///   supplied for such a category carries the type its category names
///   ([`category_extension`]).
/// * `Extension` is "the file type of the image file" and `Bytes` is "the image
///   file, in Base64-encoded binary" (this service's model), so the two describe
///   ONE file: bytes whose own signature identifies a file type have to be of
///   the type the `Extension` beside them names ([`detected_extension`]). Bytes
///   that identify no file type at all name no type to disagree with it.
///
/// The judged list is bounded by `AssetListType`'s own maximum
/// ([`MAX_BRANDING_ASSETS`]), and each file costs one signature read of its own
/// bytes.
#[must_use]
pub fn branding_asset_refusal(assets: &[crate::ops::types::AssetType]) -> Option<String> {
    assets.iter().find_map(|asset| {
        let finding = asset_finding(asset)?;
        Some(format!(
            "Invalid assets provided. Validation errors: [{{category: {}, extension: {}, \
             colorMode: {}, errorMessage: \"{finding}\"}}]",
            asset.category, asset.extension, asset.color_mode
        ))
    })
}

/// What one image file fails the two rules above on, or `None` for a file a
/// style may hold.
///
/// The category's own rule is judged first: a file supplied for a category that
/// names a file type is the wrong file whatever its bytes are.
fn asset_finding(asset: &crate::ops::types::AssetType) -> Option<String> {
    if let Some(expected) =
        category_extension(&asset.category).filter(|named| *named != asset.extension)
    {
        return Some(format!(
            "{} extension type must be one of [{expected}].",
            asset.category
        ));
    }
    let detected = asset
        .bytes
        .as_deref()
        .and_then(detected_extension)
        .filter(|detected| *detected != asset.extension)?;
    Some(format!(
        "Provided Extension does not match detected Extension. Detected extension: {detected}; \
         Provided extension: {}",
        asset.extension
    ))
}

/// The `AssetExtensionType` value the category `category` names, or `None` for a
/// category that names no file type and so takes artwork in any of them.
///
/// The ONE statement of that mapping for this service: the catalogue of files
/// the service provides serves each of these categories in the type its name
/// states ([`default_branding_assets`]), and a file a CALLER supplies for the
/// same category is the same artwork in the same type.
#[must_use]
pub fn category_extension(category: &str) -> Option<&'static str> {
    FILE_TYPE_NAMING_CATEGORIES
        .iter()
        .find(|(named, _)| *named == category)
        .map(|(_, extension)| *extension)
}

/// The asset categories whose NAME states the file type their role is served
/// in, as `(the AssetCategoryType value, the AssetExtensionType value it
/// names)`.
///
/// The favicons a browser fetches are the two: `FAVICON_ICO` is fetched as an
/// ICO file and `FAVICON_SVG` as an SVG one, which is why `AssetCategoryType`
/// carries them as separate categories
/// (`smithy_query(query="shape",shape="AssetCategoryType,AssetExtensionType")`).
/// Every other category is artwork the page scales, in any file type the
/// enumeration admits.
const FILE_TYPE_NAMING_CATEGORIES: [(&str, &str); 2] =
    [("FAVICON_ICO", "ICO"), ("FAVICON_SVG", "SVG")];

/// The `AssetExtensionType` value the file type of `bytes` is, or `None` where
/// the bytes identify no file type at all.
///
/// A file's type is read from the bytes themselves — their own signature, by
/// `infer`, the crate this workspace identifies file types with — so what is
/// compared against an `Extension` is the file that was supplied rather than
/// anything the request said about it. A signature of a type no
/// `AssetExtensionType` value names is reported under that type's own name, so
/// it agrees with no declared extension. A file with no binary signature is
/// read as the vector format that has none: SVG is an XML document
/// ([`is_xml_document`]), not a binary image.
#[must_use]
pub fn detected_extension(bytes: &[u8]) -> Option<String> {
    if let Some(kind) = ::infer::get(bytes) {
        return Some(match kind.extension() {
            "png" => "PNG".to_string(),
            "jpg" => "JPEG".to_string(),
            "webp" => "WEBP".to_string(),
            "ico" => "ICO".to_string(),
            other => other.to_uppercase(),
        });
    }
    is_xml_document(bytes).then(|| "SVG".to_string())
}

/// Whether `bytes` are an XML document: the text begins — past any leading
/// whitespace and a UTF-8 byte-order mark — with an XML declaration or an
/// element. SVG is XML, so a file that carries no binary signature and does
/// begin that way is the one vector type `AssetExtensionType` names.
fn is_xml_document(bytes: &[u8]) -> bool {
    let text = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    let Ok(text) = ::std::str::from_utf8(text) else {
        return false;
    };
    text.trim_start().starts_with('<')
}

/// The refusal a `Settings` document earns, or `None` where every option it
/// names carries a value that option takes.
///
/// `Settings` is "a JSON file, encoded as a `Document` type, with the
/// branding settings that you want to apply to your style"
/// (`CreateManagedLoginBranding` in this service's model): the options are the
/// ones the service publishes defaults for ([`default_branding_settings`]), and
/// an option whose values are a CLOSED SET of tokens
/// ([`ENUMERATED_BRANDING_SETTINGS`]) takes one of that set — a document that
/// gives one some other token asks for a style the branding configuration has no
/// value for. Every other option is left to the document: a style "preserves
/// existing style settings that you don't specify", so a document is a partial
/// one and the options it does not name say nothing.
///
/// Bounded by the catalogue rather than by the document: each enumerated option
/// is resolved once by its own path, so a document the caller chose the shape of
/// drives a fixed number of lookups.
#[must_use]
pub fn branding_settings_refusal(settings: Option<&::aws_smithy_types::Document>) -> Option<String> {
    let settings = settings?;
    ENUMERATED_BRANDING_SETTINGS.iter().find_map(|option| {
        let held = setting_at(settings, option.path)?;
        if option.admits(held) {
            return None;
        }
        // Amazon Cognito reports the OPTION that was given a value it does not
        // take, by its path in the document under the JSON-path root, and the
        // kind of finding it is — not the value the request carried.
        Some(format!(
            "Invalid settings provided. Validation errors: [{{property: $.{}, errorType: \
             InvalidValue}}]",
            option.path.join(".")
        ))
    })
}

/// One managed login branding option whose values are a closed set of tokens.
struct EnumeratedSetting {
    /// The member names, outermost first, the settings document holds the option
    /// at.
    path: &'static [&'static str],
    /// The tokens the option takes.
    values: &'static [&'static str],
    /// Whether the option takes a LIST of those tokens rather than one of them.
    repeated: bool,
}

impl EnumeratedSetting {
    /// Whether `held` is a value this option takes: one of its tokens, or a list
    /// of them where the option is a list.
    ///
    /// A value of any OTHER kind is no token of the set — a number, a boolean, a
    /// nested object, a list where one token is meant, or a token where a list is
    /// — so it is refused exactly as a token outside the set is: the option's
    /// values are closed, and the document names no value it admits.
    fn admits(&self, held: &::aws_smithy_types::Document) -> bool {
        let token = |held: &::aws_smithy_types::Document| match held {
            ::aws_smithy_types::Document::String(token) => {
                self.values.contains(&token.as_str())
            }
            _ => false,
        };
        match held {
            ::aws_smithy_types::Document::Array(items) if self.repeated => {
                items.iter().all(token)
            }
            held => !self.repeated && token(held),
        }
    }
}

/// The branding options whose values are a closed set of tokens, with the set
/// each one takes.
///
/// The option names and the service's own value for each of them are the
/// defaults this service publishes for a style that customizes nothing
/// ([`default_branding_settings`]); the SET each option admits is the choices
/// the managed login branding configuration offers for it — the display modes a
/// style is rendered in are the modelled `ColorSchemeModeType` values
/// (`smithy_query(query="shape",shape="ColorSchemeModeType")`), the favicon file
/// types are the types the two favicon categories name
/// ([`FILE_TYPE_NAMING_CATEGORIES`]), and the spacing density is the regular
/// layout or the condensed one.
const ENUMERATED_BRANDING_SETTINGS: [EnumeratedSetting; 3] = [
    EnumeratedSetting {
        path: &["categories", "global", "colorSchemeMode"],
        values: &["LIGHT", "DARK", "DYNAMIC"],
        repeated: false,
    },
    EnumeratedSetting {
        path: &["categories", "global", "spacingDensity"],
        values: &["REGULAR", "COMPACT"],
        repeated: false,
    },
    EnumeratedSetting {
        path: &["components", "favicon", "enabledTypes"],
        values: &["ICO", "SVG"],
        repeated: true,
    },
];

/// The value `settings` holds at `path`, or `None` where the document does not
/// name that option — which is every option a partial document leaves out.
///
/// One lookup per path segment, with no walk of the document's own shape: a
/// document the caller chose the depth of is not descended into beyond the
/// segments this path names.
fn setting_at<'settings>(
    settings: &'settings ::aws_smithy_types::Document,
    path: &[&str],
) -> Option<&'settings ::aws_smithy_types::Document> {
    let mut held = settings;
    for segment in path {
        let ::aws_smithy_types::Document::Object(members) = held else {
            return None;
        };
        held = members.get(*segment)?;
    }
    Some(held)
}
