// SPDX-License-Identifier: CC0-1.0

//! The Kubernetes NODE-IMAGE namespaces of AWS's published `/aws/service` hierarchy, end to
//! end over the front door.
//!
//! RULE under test: a namespace AWS publishes a recommended image in resolves for every
//! variant it publishes one for — so a read of such a name answers a `String`/`text`
//! parameter whose value is the id of an image Amazon EC2 itself describes, with the
//! architecture the path names, and a name in that namespace nothing is published under is
//! the ordinary miss. This is the rule the container-host hierarchies already follow
//! (`public_image_metadata_hierarchies`), read over the namespaces a KUBERNETES cluster
//! resolves its node image from: the EKS-optimized Amazon Linux 2023 builds and the
//! Bottlerocket builds, which are the two a managed node group, a launch template or a node
//! group module picks an AMI through.
//!
//! The rows differ along what the rule generalises over: the publishing namespace and the
//! path form it uses, the Kubernetes minor, the architecture, and the accelerator variant the
//! build carries drivers for. The path forms come from each publisher's own documentation —
//! Amazon EKS User Guide, "Retrieve recommended Amazon Linux AMI IDs"
//! (`/aws/service/eks/optimized-ami/<minor>/amazon-linux-2023/<architecture>/<variant>/recommended`,
//! whose `image_id` leaf names the AMI and whose path resolves to the manifest of its leaves)
//! and the Bottlerocket "Finding an AMI" instructions
//! (`/aws/service/bottlerocket/aws-k8s-<minor>[-<accelerator>]/<architecture>/latest/image_id`) —
//! while WHICH minors and builds are published is service-published data no model describes.
//!
//! Every case goes through the wire a client uses: `POST /` with
//! `X-Amz-Target: AmazonSSM.<Operation>` and an `awsJson1_1` body for Parameter Store, and an
//! `ec2Query` form POST for the Amazon EC2 read. Nothing reaches into a state struct.

use std::collections::BTreeSet;

use serde_json::{json, Value};

use crate::parameter_store::{call, error_code};
use crate::public_parameter_catalog::{
    describe_image, element, emulator, is_ami_id, names, read_published, recursive_listing,
    PUBLISHED_DATA_TYPE, PUBLISHED_TYPE,
};

/// The namespace Amazon EKS publishes its recommended node images in.
const EKS_OPTIMIZED_NAMESPACE: &str = "/aws/service/eks/optimized-ami";

/// The namespace the Bottlerocket builds are published in.
const BOTTLEROCKET_NAMESPACE: &str = "/aws/service/bottlerocket";

/// The variant level of a Bottlerocket path that names a Kubernetes node image, as that
/// project spells it; its Amazon ECS variant is published under the same namespace and is not
/// a node image of a cluster.
const BOTTLEROCKET_KUBERNETES_PREFIX: &str = "aws-k8s-";

/// The leaf an image's id is published under in a metadata hierarchy.
const IMAGE_ID_LEAF: &str = "image_id";

/// The leaf the image's own name is published under.
const IMAGE_NAME_LEAF: &str = "image_name";

/// The member of a manifest that carries a number rather than the string its leaf publishes:
/// the schema version of the document itself.
const SCHEMA_VERSION_LEAF: &str = "schema_version";

/// One published node-image hierarchy under test.
struct NodeImage {
    case: &'static str,
    /// The path the hierarchy is published at, as a client writes it.
    path: &'static str,
    /// The `Image$Architecture` Amazon EC2 reports for the image it resolves to — the
    /// architecture the path itself names.
    architecture: &'static str,
    /// Whether the path itself resolves to the JSON manifest of the leaves published under
    /// it, which is how the publisher's documentation has a client read it.
    publishes_manifest: bool,
}

/// The node images under test: both namespaces, each Kubernetes minor this catalog publishes,
/// both architectures and each accelerator variant — so no row of the grid is the only one
/// that passes.
const NODE_IMAGES: &[NodeImage] = &[
    NodeImage {
        case: "the EKS-optimized standard build of the newest minor on x86",
        path: "/aws/service/eks/optimized-ami/1.34/amazon-linux-2023/x86_64/standard/recommended",
        architecture: "x86_64",
        publishes_manifest: true,
    },
    NodeImage {
        case: "the same build on 64-bit Arm",
        path: "/aws/service/eks/optimized-ami/1.34/amazon-linux-2023/arm64/standard/recommended",
        architecture: "arm64",
        publishes_manifest: true,
    },
    NodeImage {
        case: "an EKS-optimized accelerator build of an older minor",
        path: "/aws/service/eks/optimized-ami/1.33/amazon-linux-2023/x86_64/nvidia/recommended",
        architecture: "x86_64",
        publishes_manifest: true,
    },
    NodeImage {
        case: "an EKS-optimized Arm build of the oldest minor published",
        path: "/aws/service/eks/optimized-ami/1.32/amazon-linux-2023/arm64/standard/recommended",
        architecture: "arm64",
        publishes_manifest: true,
    },
    NodeImage {
        case: "the EKS-optimized build carrying the Neuron drivers",
        path: "/aws/service/eks/optimized-ami/1.32/amazon-linux-2023/x86_64/neuron/recommended",
        architecture: "x86_64",
        publishes_manifest: true,
    },
    NodeImage {
        case: "the Bottlerocket build of the newest minor on x86",
        path: "/aws/service/bottlerocket/aws-k8s-1.34/x86_64/latest",
        architecture: "x86_64",
        publishes_manifest: false,
    },
    NodeImage {
        case: "the same Bottlerocket build on 64-bit Arm",
        path: "/aws/service/bottlerocket/aws-k8s-1.34/arm64/latest",
        architecture: "arm64",
        publishes_manifest: false,
    },
    NodeImage {
        case: "a Bottlerocket accelerator build of an older minor",
        path: "/aws/service/bottlerocket/aws-k8s-1.33-nvidia/x86_64/latest",
        architecture: "x86_64",
        publishes_manifest: false,
    },
    NodeImage {
        case: "the Bottlerocket build of the oldest minor published",
        path: "/aws/service/bottlerocket/aws-k8s-1.32/arm64/latest",
        architecture: "arm64",
        publishes_manifest: false,
    },
];

/// The Kubernetes minor a published node-image name is for, or `None` when the name is no
/// node image of a cluster.
///
/// Read off the name itself, which is how a client that enumerates a namespace discovers which
/// minors it can give nodes to: the level below `optimized-ami` in the EKS-optimized namespace,
/// and the Kubernetes variant level of a Bottlerocket path, whose accelerator suffix is not
/// part of the minor.
fn kubernetes_minor(name: &str) -> Option<String> {
    let levels: Vec<&str> = name.trim_start_matches('/').split('/').collect();
    if let Some(rest) = name.strip_prefix(&format!("{EKS_OPTIMIZED_NAMESPACE}/")) {
        return rest.split('/').next().map(|minor| minor.to_string());
    }
    if name.starts_with(&format!("{BOTTLEROCKET_NAMESPACE}/")) {
        let variant = levels.get(3)?.strip_prefix(BOTTLEROCKET_KUBERNETES_PREFIX)?;
        let minor = variant.split_once('-').map_or(variant, |(minor, _acc)| minor);
        return Some(minor.to_string());
    }
    None
}

/// RULE: every published node-image hierarchy resolves its `image_id` leaf to an image Amazon
/// EC2 describes, of the architecture the path names — reported as the published parameter
/// every name of this catalog is.
#[tokio::test]
async fn every_node_image_parameter_resolves_to_an_ami_ec2_describes() {
    let router = emulator();

    for node_image in NODE_IMAGES {
        let case = node_image.case;
        let name = format!("{}/{IMAGE_ID_LEAF}", node_image.path);
        let parameter = read_published(&router, &name).await;
        assert_eq!(
            parameter["Type"].as_str(),
            Some(PUBLISHED_TYPE),
            "case {case:?} ({name}): expected Type {PUBLISHED_TYPE}, got {parameter}"
        );
        assert_eq!(
            parameter["DataType"].as_str(),
            Some(PUBLISHED_DATA_TYPE),
            "case {case:?} ({name}): expected DataType {PUBLISHED_DATA_TYPE}, got {parameter}"
        );
        assert_eq!(
            parameter["Name"].as_str(),
            Some(name.as_str()),
            "case {case:?}: expected the read to echo the requested name, got {parameter}"
        );
        let image_id = parameter["Value"].as_str().unwrap_or_default().to_string();
        assert!(
            is_ami_id(&image_id),
            "case {case:?} ({name}): expected an AMI id, got {image_id:?}"
        );

        let (status, body) = describe_image(&router, &image_id).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from DescribeImages for {image_id}, got {status} \
             with {body}"
        );
        assert_eq!(
            element(&body, "imageId"),
            Some(image_id.clone()),
            "case {case:?}: expected DescribeImages to report {image_id}, got {body}"
        );
        assert_eq!(
            element(&body, "architecture").as_deref(),
            Some(node_image.architecture),
            "case {case:?}: expected a {} image, got {body}",
            node_image.architecture
        );
    }
}

/// RULE: a hierarchy whose publisher publishes it as a manifest resolves its own path to the
/// JSON document of the very leaves published under it — so a client that reads the manifest
/// and one that reads a leaf cannot be told two different things.
#[tokio::test]
async fn the_node_image_manifest_carries_the_leaves_published_under_it() {
    let router = emulator();

    for node_image in NODE_IMAGES
        .iter()
        .filter(|node_image| node_image.publishes_manifest)
    {
        let case = node_image.case;
        let document = read_published(&router, node_image.path).await["Value"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let manifest: Value = serde_json::from_str(&document)
            .unwrap_or_else(|error| panic!("case {case:?}: expected JSON, got {document}: {error}"));

        let leaves = names(&recursive_listing(&router, case, node_image.path).await);
        let published: BTreeSet<String> = leaves
            .iter()
            .map(|name| {
                name.rsplit_once('/')
                    .map_or(name.clone(), |(_path, leaf)| leaf.to_string())
            })
            .collect();
        let members: BTreeSet<String> = manifest
            .as_object()
            .unwrap_or_else(|| panic!("case {case:?}: expected a JSON object, got {document}"))
            .keys()
            .cloned()
            .collect();
        assert_eq!(
            members, published,
            "case {case:?}: expected the manifest to carry one member per published leaf, got \
             {document}"
        );

        for leaf in &published {
            let name = format!("{}/{leaf}", node_image.path);
            let value = read_published(&router, &name).await["Value"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            // The schema version of the document itself is a number in it; every other member
            // carries the string its own leaf publishes.
            let member = &manifest[leaf.as_str()];
            let reported = if leaf == SCHEMA_VERSION_LEAF {
                member.as_i64().map(|number| number.to_string())
            } else {
                member.as_str().map(|text| text.to_string())
            };
            assert_eq!(
                reported.as_deref(),
                Some(value.as_str()),
                "case {case:?}: expected manifest member {leaf} to carry the leaf's own value \
                 {value:?}, got {member}"
            );
        }

        // The id in the manifest is the id of an image, and the name beside it is that very
        // image's own name — the backed outcome, read through Amazon EC2's own front door.
        let image_id = manifest[IMAGE_ID_LEAF].as_str().unwrap_or_default();
        let (status, body) = describe_image(&router, image_id).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from DescribeImages for {image_id}, got {status} \
             with {body}"
        );
        assert_eq!(
            element(&body, "name").as_deref(),
            manifest[IMAGE_NAME_LEAF].as_str(),
            "case {case:?}: expected the manifest's image name to be the image's own, got {body}"
        );
    }
}

/// RULE: a cluster resolves its node image by Kubernetes minor, so both node-image namespaces
/// publish an image for the same minors — discovered from the catalog itself rather than
/// written out here.
#[tokio::test]
async fn both_node_image_namespaces_publish_the_same_kubernetes_minors() {
    let router = emulator();

    let minors = |published: &[String]| -> BTreeSet<String> {
        published
            .iter()
            .filter(|name| name.ends_with(&format!("/{IMAGE_ID_LEAF}")))
            .filter_map(|name| kubernetes_minor(name))
            .collect()
    };
    let eks = minors(&names(
        &recursive_listing(&router, "the EKS-optimized namespace", EKS_OPTIMIZED_NAMESPACE).await,
    ));
    let bottlerocket = minors(&names(
        &recursive_listing(&router, "the Bottlerocket namespace", BOTTLEROCKET_NAMESPACE).await,
    ));

    assert!(
        !eks.is_empty(),
        "case {EKS_OPTIMIZED_NAMESPACE:?}: expected the namespace to publish a node image for \
         at least one Kubernetes minor, got none"
    );
    assert_eq!(
        eks, bottlerocket,
        "case \"both node-image namespaces\": expected the same Kubernetes minors, got \
         {eks:?} and {bottlerocket:?}"
    );
}

/// RULE: the namespace being SERVED is not the same as every name in it being published — a
/// name inside one of these namespaces that nothing is published under is the ordinary miss,
/// reported as `ParameterNotFound` rather than as a denial of the reserved hierarchy.
#[tokio::test]
async fn a_node_image_name_nothing_publishes_is_an_ordinary_miss() {
    let router = emulator();

    // (case, the name nothing publishes)
    let rows: &[(&str, &str)] = &[
        (
            "a Kubernetes minor this catalog does not publish",
            "/aws/service/eks/optimized-ami/1.21/amazon-linux-2023/x86_64/standard/recommended/\
             image_id",
        ),
        (
            "an architecture no node image is built for",
            "/aws/service/eks/optimized-ami/1.34/amazon-linux-2023/sparc64/standard/recommended/\
             image_id",
        ),
        (
            "a leaf the hierarchy does not publish",
            "/aws/service/eks/optimized-ami/1.34/amazon-linux-2023/x86_64/standard/recommended/\
             no_such_leaf",
        ),
        (
            "a Bottlerocket variant nothing is built for",
            "/aws/service/bottlerocket/aws-k8s-1.21/x86_64/latest/image_id",
        ),
    ];

    for (case, name) in rows {
        let (status, response) = call(&router, "GetParameter", &json!({ "Name": name })).await;
        assert_eq!(
            status, 400,
            "case {case:?} ({name}): expected HTTP 400, got {status} with {response}"
        );
        assert_eq!(
            error_code(&response),
            "ParameterNotFound",
            "case {case:?} ({name}): expected ParameterNotFound, got {response}"
        );
    }
}
