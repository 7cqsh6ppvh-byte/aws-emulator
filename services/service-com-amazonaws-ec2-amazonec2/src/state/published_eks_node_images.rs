// SPDX-License-Identifier: CC0-1.0

//! The NODE images Amazon EKS publishes a metadata hierarchy about: the EKS-optimized Amazon
//! Linux 2023 builds a cluster's node group resolves its AMI from.
//!
//! A service that recommends an image for its own workload publishes a HIERARCHY about it
//! rather than one alias ([`super::published_image_metadata`], which holds the rows of the
//! services that publish a container-host image and the machinery every such hierarchy is
//! projected through). Amazon EKS publishes one per node-image VARIANT it recommends —
//! `/aws/service/eks/optimized-ami/<Kubernetes minor>/amazon-linux-2023/<architecture>/<accelerator
//! variant>/recommended` — whose `image_id` leaf names the AMI, whose `image_name` and
//! `release_version` leaves carry the build beside it, and whose path itself resolves to the
//! JSON manifest of those very leaves (Amazon EKS User Guide, "Retrieve recommended Amazon
//! Linux AMI IDs": a client reads `.../recommended/image_id`, or the `recommended` path and
//! then its `image_id` member). That is how a managed node group, a launch template or a
//! node-group module picks a node image without naming a per-Region id.
//!
//! ONE ROW PER PUBLISHED VARIANT, as in the module beside this one: the rows below are the
//! population of the namespace, so a variant with no row is a path a client reading the
//! namespace never sees. The grid is (Kubernetes minor, architecture, accelerator variant) —
//! the three choices a node group makes — over the Kubernetes minors this catalog publishes a
//! node image for ([`PUBLISHED_KUBERNETES_MINORS`]), which is the SAME set the Bottlerocket
//! node-image rows of the module beside this one publish, since a cluster of a given minor
//! resolves its node image from either namespace.
//!
//! One source of truth, as for every other published image: the `image_id` leaf is the
//! `Image$PublicSsmParameterName` of an image of the published catalog
//! ([`super::published_image_metadata_specs`] builds the row), so the id a read reports names
//! an AMI `DescribeImages` reports and an account can launch, and `image_name` is that image's
//! own `Image$Name`. Only the facts no image attribute holds are written here, and they are
//! service-published data that no model describes.

use super::published_image_metadata::{
    ImageMetadataHierarchy, PublishedImage, SCHEMA_VERSION_LEAF,
};
use super::{BOOT_MODE_UEFI, BOOT_MODE_UEFI_PREFERRED};

/// The Kubernetes minor versions this catalog publishes a node image for.
///
/// A cluster resolves its node image by minor, so the minors a node-image namespace publishes
/// are what decides which clusters can be given nodes at all. The set is the minors Amazon EKS
/// serves at the instant this catalog was taken, and both node-image namespaces publish it:
/// the EKS-optimized rows below and the Bottlerocket `aws-k8s-<minor>` rows of
/// [`super::published_image_metadata`].
pub const PUBLISHED_KUBERNETES_MINORS: &[&str] = &["1.32", "1.33", "1.34"];

/// The leaf a node image's release version is published under — the build of the AMI, which is
/// what a node group records as the version it is running.
const RELEASE_VERSION_LEAF: &str = "release_version";

/// The schema version the EKS node-image hierarchies are published under, carried as a member
/// of the manifest as well as as a leaf of its own.
const EKS_SCHEMA_VERSION: &str = "1";

/// The `CreationDate` of every EKS-optimized build this catalog publishes: one publication of
/// the recommended builds, so two hierarchies cannot report two different publication
/// instants.
const EKS_NODE_CREATION_DATE: &str = "2025-11-04T09:12:37.000Z";

/// The build of Kubernetes 1.32 this catalog publishes a node image of: the patch level the
/// build runs and the date it was published, which its `release_version` leaf carries.
const EKS_1_32_RELEASE_VERSION: &str = "1.32.11-20251104";

/// The description every 1.32 node image of that build carries, naming the Kubernetes patch
/// level and the container runtime the build ships — the facts no leaf of the hierarchy
/// publishes.
const EKS_1_32_DESCRIPTION: &str =
    "EKS Kubernetes Worker AMI with AmazonLinux2023 image, (k8s: 1.32.11, containerd: 1.7.27)";

/// See [`EKS_1_32_RELEASE_VERSION`].
const EKS_1_33_RELEASE_VERSION: &str = "1.33.7-20251104";

/// See [`EKS_1_32_DESCRIPTION`].
const EKS_1_33_DESCRIPTION: &str =
    "EKS Kubernetes Worker AMI with AmazonLinux2023 image, (k8s: 1.33.7, containerd: 2.0.5)";

/// See [`EKS_1_32_RELEASE_VERSION`].
const EKS_1_34_RELEASE_VERSION: &str = "1.34.3-20251104";

/// See [`EKS_1_32_DESCRIPTION`].
const EKS_1_34_DESCRIPTION: &str =
    "EKS Kubernetes Worker AMI with AmazonLinux2023 image, (k8s: 1.34.3, containerd: 2.0.5)";

/// The facts an EKS node-image hierarchy publishes beside its image: the release the build is
/// of, and the schema version of the hierarchy itself.
const fn eks_node_facts(release_version: &'static str) -> [(&'static str, &'static str); 2] {
    [
        (RELEASE_VERSION_LEAF, release_version),
        (SCHEMA_VERSION_LEAF, EKS_SCHEMA_VERSION),
    ]
}

/// The facts every 1.32 node-image hierarchy publishes.
const EKS_1_32_FACTS: &[(&str, &str)] = &eks_node_facts(EKS_1_32_RELEASE_VERSION);

/// See [`EKS_1_32_FACTS`].
const EKS_1_33_FACTS: &[(&str, &str)] = &eks_node_facts(EKS_1_33_RELEASE_VERSION);

/// See [`EKS_1_32_FACTS`].
const EKS_1_34_FACTS: &[(&str, &str)] = &eks_node_facts(EKS_1_34_RELEASE_VERSION);

/// One row of [`PUBLISHED_EKS_NODE_IMAGE_METADATA`]: the hierarchy published for the
/// `$variant` build of Kubernetes `$minor` on `$architecture`.
///
/// The path and the image's name are composed from the SAME three tokens — the minor, the
/// architecture and the accelerator variant — because a build's name carries exactly what the
/// path it is published under names (`amazon-eks-node-al2023-<architecture>-<variant>-<minor>-v<build
/// date>`), so the two cannot drift apart. Everything one publication fixes is written once
/// here: the build date the names carry, the instant it was published, and that every build
/// requires IMDSv2 and publishes both its own name and its manifest.
macro_rules! eks_node_image {
    (
        $minor:literal,
        $architecture:literal,
        $variant:literal,
        $description:expr,
        $boot_mode:expr,
        $facts:expr
    ) => {
        ImageMetadataHierarchy {
            path: concat!(
                "/aws/service/eks/optimized-ami/",
                $minor,
                "/amazon-linux-2023/",
                $architecture,
                "/",
                $variant,
                "/recommended"
            ),
            image: PublishedImage {
                name: concat!(
                    "amazon-eks-node-al2023-",
                    $architecture,
                    "-",
                    $variant,
                    "-",
                    $minor,
                    "-v20251104"
                ),
                description: $description,
                architecture: $architecture,
                creation_date: EKS_NODE_CREATION_DATE,
                boot_mode: $boot_mode,
                requires_imdsv2: true,
            },
            publishes_image_name: true,
            publishes_manifest: true,
            facts: $facts,
        }
    };
}

/// Every EKS node-image hierarchy this catalog publishes: one per (Kubernetes minor,
/// architecture, accelerator variant).
///
/// The variants are the accelerator builds Amazon EKS publishes a node image of — the standard
/// build of both architectures, the NVIDIA build of both, and the AWS Neuron build, which that
/// accelerator's instances are 64-bit x86 hosts of — and the boot mode of each is the one its
/// architecture's Amazon Linux 2023 build carries, as the container-host rows beside these
/// carry it.
pub(super) const PUBLISHED_EKS_NODE_IMAGE_METADATA: &[ImageMetadataHierarchy] = &[
    eks_node_image!(
        "1.32",
        "x86_64",
        "standard",
        EKS_1_32_DESCRIPTION,
        BOOT_MODE_UEFI_PREFERRED,
        EKS_1_32_FACTS
    ),
    eks_node_image!(
        "1.32",
        "arm64",
        "standard",
        EKS_1_32_DESCRIPTION,
        BOOT_MODE_UEFI,
        EKS_1_32_FACTS
    ),
    eks_node_image!(
        "1.32",
        "x86_64",
        "nvidia",
        EKS_1_32_DESCRIPTION,
        BOOT_MODE_UEFI_PREFERRED,
        EKS_1_32_FACTS
    ),
    eks_node_image!(
        "1.32",
        "arm64",
        "nvidia",
        EKS_1_32_DESCRIPTION,
        BOOT_MODE_UEFI,
        EKS_1_32_FACTS
    ),
    eks_node_image!(
        "1.32",
        "x86_64",
        "neuron",
        EKS_1_32_DESCRIPTION,
        BOOT_MODE_UEFI_PREFERRED,
        EKS_1_32_FACTS
    ),
    eks_node_image!(
        "1.33",
        "x86_64",
        "standard",
        EKS_1_33_DESCRIPTION,
        BOOT_MODE_UEFI_PREFERRED,
        EKS_1_33_FACTS
    ),
    eks_node_image!(
        "1.33",
        "arm64",
        "standard",
        EKS_1_33_DESCRIPTION,
        BOOT_MODE_UEFI,
        EKS_1_33_FACTS
    ),
    eks_node_image!(
        "1.33",
        "x86_64",
        "nvidia",
        EKS_1_33_DESCRIPTION,
        BOOT_MODE_UEFI_PREFERRED,
        EKS_1_33_FACTS
    ),
    eks_node_image!(
        "1.33",
        "arm64",
        "nvidia",
        EKS_1_33_DESCRIPTION,
        BOOT_MODE_UEFI,
        EKS_1_33_FACTS
    ),
    eks_node_image!(
        "1.33",
        "x86_64",
        "neuron",
        EKS_1_33_DESCRIPTION,
        BOOT_MODE_UEFI_PREFERRED,
        EKS_1_33_FACTS
    ),
    eks_node_image!(
        "1.34",
        "x86_64",
        "standard",
        EKS_1_34_DESCRIPTION,
        BOOT_MODE_UEFI_PREFERRED,
        EKS_1_34_FACTS
    ),
    eks_node_image!(
        "1.34",
        "arm64",
        "standard",
        EKS_1_34_DESCRIPTION,
        BOOT_MODE_UEFI,
        EKS_1_34_FACTS
    ),
    eks_node_image!(
        "1.34",
        "x86_64",
        "nvidia",
        EKS_1_34_DESCRIPTION,
        BOOT_MODE_UEFI_PREFERRED,
        EKS_1_34_FACTS
    ),
    eks_node_image!(
        "1.34",
        "arm64",
        "nvidia",
        EKS_1_34_DESCRIPTION,
        BOOT_MODE_UEFI,
        EKS_1_34_FACTS
    ),
    eks_node_image!(
        "1.34",
        "x86_64",
        "neuron",
        EKS_1_34_DESCRIPTION,
        BOOT_MODE_UEFI_PREFERRED,
        EKS_1_34_FACTS
    ),
];

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: both node-image namespaces publish a node image for every Kubernetes minor this
    /// catalog carries, so a cluster of that minor resolves one from either of them.
    ///
    /// The rows are the minors themselves, read from [`PUBLISHED_KUBERNETES_MINORS`] rather
    /// than written out again, and each is checked in both namespaces: the EKS-optimized
    /// hierarchy of the standard build of each architecture, and the Bottlerocket hierarchy of
    /// the same minor.
    #[test]
    fn every_published_kubernetes_minor_has_a_node_image_in_both_namespaces() {
        let eks: Vec<String> = PUBLISHED_EKS_NODE_IMAGE_METADATA
            .iter()
            .map(|hierarchy| hierarchy.image_id_parameter())
            .collect();
        let bottlerocket: Vec<String> =
            super::super::published_image_metadata::published_image_metadata_hierarchies()
                .map(|hierarchy| hierarchy.image_id_parameter())
                .filter(|name| name.starts_with("/aws/service/bottlerocket/aws-k8s-"))
                .collect();

        for minor in PUBLISHED_KUBERNETES_MINORS {
            for architecture in ["x86_64", "arm64"] {
                let wanted = format!(
                    "/aws/service/eks/optimized-ami/{minor}/amazon-linux-2023/{architecture}/\
                     standard/recommended/image_id"
                );
                assert!(
                    eks.contains(&wanted),
                    "case {minor} on {architecture}: expected the EKS-optimized namespace to \
                     publish {wanted}, got {eks:?}"
                );
            }
            let wanted = format!("/aws/service/bottlerocket/aws-k8s-{minor}/x86_64/latest/image_id");
            assert!(
                bottlerocket.contains(&wanted),
                "case {minor}: expected the Bottlerocket namespace to publish {wanted}, got \
                 {bottlerocket:?}"
            );
        }
    }

    /// RULE: a published name is the name of the image it names — the path and the build's own
    /// name carry the same minor, architecture and accelerator variant.
    #[test]
    fn each_hierarchy_names_the_build_its_path_describes() {
        for hierarchy in PUBLISHED_EKS_NODE_IMAGE_METADATA {
            let path = hierarchy.path;
            let name = hierarchy.image.name;
            let levels: Vec<&str> = path.trim_start_matches('/').split('/').collect();
            // `/aws/service/eks/optimized-ami/<minor>/amazon-linux-2023/<arch>/<variant>/recommended`
            let (minor, architecture, variant) = (levels[4], levels[6], levels[7]);
            assert_eq!(
                name,
                format!("amazon-eks-node-al2023-{architecture}-{variant}-{minor}-v20251104"),
                "case {path}: expected the build's name to carry the path's own tokens, got \
                 {name}"
            );
            assert_eq!(
                hierarchy.image.architecture, architecture,
                "case {path}: expected an {architecture} image, got {}",
                hierarchy.image.architecture
            );
        }
    }
}
