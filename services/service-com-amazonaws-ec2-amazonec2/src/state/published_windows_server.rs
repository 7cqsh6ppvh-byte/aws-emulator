// SPDX-License-Identifier: CC0-1.0

//! The Windows Server images Amazon publishes, and the public Systems Manager parameter name
//! each one's id is published under.
//!
//! ONE ROW PER PUBLISHED FAMILY. Amazon publishes a parameter under
//! [`WINDOWS_ALIAS_NAMESPACE`] for every Windows AMI family it publishes an image of — the
//! Windows Server release, the locale and the installation option the family is built with —
//! and a client that cannot hardcode a per-Region AMI id discovers an image by enumerating
//! that hierarchy (`Image$PublicSsmParameterName`: "the name of the public Systems Manager
//! parameter that resolves to this AMI, under the `aws/service/` namespace"). The alias
//! namespace is therefore the POPULATION of this table, the way
//! [`super::published_amazon_linux`] is of the Amazon Linux one: a family with no row here is
//! a name a client enumerating the hierarchy never sees, and a row with no image behind it is
//! an alias that resolves to nothing.
//!
//! WHICH releases and installation options Amazon publishes is service-published data that no
//! model describes: it is recorded behaviour, so the table carries what AWS publishes rather
//! than anything derived. The name form is Amazon's own (Amazon EC2 User Guide, "Find a
//! Windows AMI", and the `/aws/service/ami-windows-latest/` names it lists):
//!
//! ```text
//! [TPM-]Windows_Server-<release>-English-<Full|Core>-Base-<build date>
//! ```
//!
//! and an alias is that name with the build date dropped out of it. Every one of them is a
//! Windows image, so each carries the one platform word an image reports for that
//! ([`super::IMAGE_PLATFORM_WINDOWS`]), the Windows billing pair and the root device a Windows
//! build boots from.

use super::images_and_zone_facts::published_amazon_image;
use super::{
    ImageSpec, BOOT_MODE_UEFI, BOOT_MODE_UEFI_PREFERRED, IMAGE_PLATFORM_WINDOWS,
    IMAGE_TPM_SUPPORT_V2, PLATFORM_DETAILS_WINDOWS, USAGE_OPERATION_WINDOWS,
    WINDOWS_ROOT_DEVICE_NAME, WINDOWS_ROOT_VOLUME_SIZE,
};

/// The level of the public `aws/service/` namespace Amazon publishes its Windows AMI aliases
/// at.
pub const WINDOWS_ALIAS_NAMESPACE: &str = "/aws/service/ami-windows-latest";

/// The build date every Windows Server row of the catalog was published on, carried by its
/// name — `Windows_Server-…-Base-<YYYY.MM.DD>` — as well as by its `CreationDate`, so the two
/// cannot disagree.
const WINDOWS_BUILD_DATE: &str = "2024.11.13";

/// That same day, as the date part of the `CreationDate` each row reports.
const WINDOWS_BUILD_DAY: &str = "2024-11-13";

/// The locale every row of this table is built for: Amazon publishes a parameter per locale,
/// and the English ones are the families this catalog holds.
const WINDOWS_LOCALE: &str = "English";

/// The installation option of a build that carries the Desktop Experience, as its name and
/// its description spell it.
const WINDOWS_OPTION_FULL: &str = "Full";

/// The installation option of a build with no desktop — Windows Server Core.
const WINDOWS_OPTION_CORE: &str = "Core";

/// The name prefix of the NitroTPM-preconfigured build of a family: Amazon publishes one per
/// Windows AMI family under this prefix, "configured for NitroTPM support", which is the AMI
/// a client launches to use the virtual trusted platform module ("NitroTPM", Amazon EC2 User
/// Guide).
const WINDOWS_TPM_PREFIX: &str = "TPM-";

/// One published Windows Server family: `(release the name carries, installation option,
/// whether it is the NitroTPM-preconfigured build, the time of day it was built)`.
///
/// The releases are the ones Amazon publishes an `ami-windows-latest` image of and whose
/// guests this emulator knows the platform of, each in both installation options Amazon
/// publishes a base image for; the NitroTPM builds are published for the releases that
/// support it. One family's builds are published minutes apart, which is what their times of
/// day carry — so "the newest `CreationDate` of the images matching a name pattern" picks the
/// same build on every run.
const WINDOWS_FAMILIES: &[(&str, &str, bool, &str)] = &[
    ("2025", WINDOWS_OPTION_FULL, false, "07:34:55"),
    ("2025", WINDOWS_OPTION_CORE, false, "07:29:41"),
    ("2025", WINDOWS_OPTION_FULL, true, "07:33:08"),
    ("2022", WINDOWS_OPTION_FULL, false, "07:36:19"),
    ("2022", WINDOWS_OPTION_CORE, false, "07:31:02"),
    ("2022", WINDOWS_OPTION_FULL, true, "07:36:19"),
    ("2019", WINDOWS_OPTION_FULL, false, "07:27:14"),
    ("2019", WINDOWS_OPTION_CORE, false, "07:22:50"),
    ("2016", WINDOWS_OPTION_FULL, false, "07:19:33"),
    ("2016", WINDOWS_OPTION_CORE, false, "07:15:08"),
];

/// The published name of one family's build: `[TPM-]Windows_Server-<release>-<locale>-<option>-Base-<build date>`.
fn windows_image_name(release: &str, option: &str, tpm: bool) -> String {
    let prefix = if tpm { WINDOWS_TPM_PREFIX } else { "" };
    format!("{prefix}{}-{WINDOWS_BUILD_DATE}", windows_family(release, option))
}

/// The family an image of `release` and `option` belongs to, which is its published name with
/// the build date dropped out of it — and the leaf its public parameter is published under.
fn windows_family(release: &str, option: &str) -> String {
    format!("Windows_Server-{release}-{WINDOWS_LOCALE}-{option}-Base")
}

/// The public parameter name a family's current build is published under:
/// `/aws/service/ami-windows-latest/[TPM-]Windows_Server-<release>-<locale>-<option>-Base`.
pub fn windows_ami_parameter_name(release: &str, option: &str, tpm: bool) -> String {
    let prefix = if tpm { WINDOWS_TPM_PREFIX } else { "" };
    format!(
        "{WINDOWS_ALIAS_NAMESPACE}/{prefix}{}",
        windows_family(release, option)
    )
}

/// Every Windows Server build of the published catalog, one per [`WINDOWS_FAMILIES`] row.
///
/// Each is a public, Amazon-owned image like every other row of
/// [`super::published_image_specs`], and carries what a LAUNCH of it has to satisfy rather
/// than only the name: the Windows billing pair ("the platform details associated with the
/// billing code of the AMI"), the root device a Windows build boots from and its size, and —
/// for a NitroTPM build — the `TpmSupport` value `TpmSupportValues` publishes together with
/// the `uefi` boot mode NitroTPM is offered to a UEFI-booting AMI only with.
pub fn published_windows_server_specs() -> Vec<ImageSpec> {
    WINDOWS_FAMILIES
        .iter()
        .map(|&(release, option, tpm, time_of_day)| {
            let desktop = if option == WINDOWS_OPTION_FULL {
                WINDOWS_OPTION_FULL
            } else {
                WINDOWS_OPTION_CORE
            };
            let nitro_tpm = if tpm { "with NitroTPM " } else { "" };
            ImageSpec {
                description: format!(
                    "Microsoft Windows Server {release} {desktop} Locale {WINDOWS_LOCALE} \
                     {nitro_tpm}AMI provided by Amazon"
                ),
                platform: Some(IMAGE_PLATFORM_WINDOWS.to_string()),
                platform_details: PLATFORM_DETAILS_WINDOWS.to_string(),
                usage_operation: USAGE_OPERATION_WINDOWS.to_string(),
                boot_mode: Some(
                    if tpm {
                        BOOT_MODE_UEFI
                    } else {
                        BOOT_MODE_UEFI_PREFERRED
                    }
                    .to_string(),
                ),
                tpm_support: tpm.then(|| IMAGE_TPM_SUPPORT_V2.to_string()),
                root_device_name: WINDOWS_ROOT_DEVICE_NAME.to_string(),
                root_volume_size: WINDOWS_ROOT_VOLUME_SIZE,
                public_ssm_parameter_name: Some(windows_ami_parameter_name(release, option, tpm)),
                ..published_amazon_image(
                    &windows_image_name(release, option, tpm),
                    "x86_64",
                    &format!("{WINDOWS_BUILD_DAY}T{time_of_day}.000Z"),
                )
            }
        })
        .collect()
}
