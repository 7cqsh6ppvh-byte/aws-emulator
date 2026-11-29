// SPDX-License-Identifier: CC0-1.0

//! The label a cluster's Kubernetes API server puts on every namespace it writes:
//! `kubernetes.io/metadata.name`, carrying that namespace's own `metadata.name`.
//!
//! The RULE under test: the label is the API SERVER's member, not the client's — the
//! namespace registry writes the namespace's own name under that key on every write
//! of a Namespace, so every namespace this address serves carries it, whether the
//! cluster was created with the namespace or a client created it afterwards, and
//! whatever the manifest carried under that key. It is how a client selects a
//! namespace BY NAME where only a label selector can be stated (a `NetworkPolicy`'s
//! `namespaceSelector`, a pod affinity's namespace selector), so the rows below
//! check the label both as a MEMBER a read reports and as a label a
//! `labelSelector` matches on.
//!
//! The rows differ along what the rule generalises over: the FORM of the namespace
//! name (one word, hyphenated, holding digits, the longest name a label value may
//! carry) and what the manifest carried beside the label (nothing, labels of its
//! own, and a value for the server's own key).
//!
//! The client is the kubeconfig-built one the `kubernetes_api` suite dials with, so
//! every request is a real one to the address the cluster published.

use serde_json::json;
use service_com_amazonaws_eks_awswesleyfrontend::state::kubernetes_objects::{
    INITIAL_NAMESPACES, NAMESPACE_NAME_LABEL,
};

use crate::certificate_authority::{create_cluster, REGION};
use crate::kubernetes_api::{dial, kubeconfig_of, poll_until_active, ApiAnswer, Kubeconfig};
use crate::wire::emulator;

/// A cluster that has finished provisioning, with the kubeconfig members a client
/// builds its connection from.
async fn published_cluster(name: &str) -> Kubeconfig {
    let router = emulator();
    let created = create_cluster(&router, REGION, name).await;
    assert_eq!(
        created.status, 200,
        "setup: the cluster {name:?} must be created, got {created:?}"
    );
    let described = poll_until_active(&router, REGION, name).await;
    kubeconfig_of(name, &described)
}

/// `selector` as a client sends it: a label selector carries characters a query
/// string escapes (`=` between a key and its value, `/` inside the key), so it
/// travels percent-encoded.
fn encoded(selector: &str) -> String {
    selector
        .bytes()
        .map(|byte| {
            if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
                (byte as char).to_string()
            } else {
                format!("%{byte:02X}")
            }
        })
        .collect()
}

/// The names the answer's `items` carry.
fn listed_names(case: &str, answered: &ApiAnswer) -> Vec<String> {
    answered.body["items"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: expected items, got {answered:?}"))
        .iter()
        .filter_map(|item| item["metadata"]["name"].as_str().map(str::to_string))
        .collect()
}

/// Assert that the namespace document `object` carries the server's label with its
/// own name as the value.
fn assert_carries_the_label(case: &str, source: &str, name: &str, object: &serde_json::Value) {
    assert_eq!(
        object["metadata"]["labels"][NAMESPACE_NAME_LABEL],
        json!(name),
        "case {case:?}: {source} must report the namespace with {NAMESPACE_NAME_LABEL} = \
         {name:?}, got {:?}",
        object["metadata"]
    );
}

/// What a namespace this suite creates asks for, and what it must read back.
struct NamespaceCase {
    case: &'static str,
    name: String,
    /// The labels the manifest carried, or `None` for a manifest naming none.
    submitted: Option<serde_json::Value>,
    /// The labels of the manifest that are the CLIENT's, which must survive beside
    /// the server's own: the submitted ones, less a value the client wrote under
    /// the server's own key.
    client_labels: Vec<(&'static str, &'static str)>,
}

/// The namespaces the rule is driven over.
fn namespace_cases() -> Vec<NamespaceCase> {
    // A namespace name is a DNS label, so 63 characters is the longest one — and a
    // label VALUE is held to the same length, which is what makes the longest name
    // the interesting bound for a label carrying it.
    let longest = format!("ns-{}", "a".repeat(60));
    vec![
        NamespaceCase {
            case: "a one-word name, with no labels of its own",
            name: "shop".to_string(),
            submitted: None,
            client_labels: Vec::new(),
        },
        NamespaceCase {
            case: "a hyphenated name",
            name: "payments-prod-east".to_string(),
            submitted: None,
            client_labels: Vec::new(),
        },
        NamespaceCase {
            case: "a name holding digits",
            name: "team9-ns2".to_string(),
            submitted: None,
            client_labels: Vec::new(),
        },
        NamespaceCase {
            case: "the longest name a namespace carries",
            name: longest,
            submitted: None,
            client_labels: Vec::new(),
        },
        NamespaceCase {
            case: "a manifest carrying labels of its own",
            name: "labelled-ns".to_string(),
            submitted: Some(json!({ "team": "payments", "tier": "web" })),
            client_labels: vec![("team", "payments"), ("tier", "web")],
        },
        NamespaceCase {
            case: "a manifest writing the server's own label key itself",
            name: "claimed-ns".to_string(),
            submitted: Some(json!({ NAMESPACE_NAME_LABEL: "someone-else", "team": "platform" })),
            client_labels: vec![("team", "platform")],
        },
    ]
}

// ---------------------------------------------------------------------------
// RULE: a namespace a client creates carries the server's own
// `kubernetes.io/metadata.name` label, whose value is the namespace's name — in
// the create's answer, in a later read and in a listing — whatever the manifest
// carried under that key.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_created_namespace_carries_its_name_as_the_servers_own_label() {
    let config = published_cluster("namespace-label-cluster").await;

    for case in &namespace_cases() {
        let label = case.case;
        let name = case.name.as_str();
        let mut metadata = json!({ "name": name });
        if let Some(submitted) = &case.submitted {
            metadata["labels"] = submitted.clone();
        }
        let created = dial(
            &config,
            label,
            "POST",
            "/api/v1/namespaces",
            Some(&json!({
                "apiVersion": "v1",
                "kind": "Namespace",
                "metadata": metadata,
            })),
        )
        .await;
        assert_eq!(
            created.status, 201,
            "case {label:?}: the namespace must be created, got {created:?}"
        );
        assert_carries_the_label(label, "the create", name, &created.body);
        // The client's own labels are still the client's: the server adds its label
        // beside them rather than replacing what the manifest carried.
        for (key, value) in &case.client_labels {
            assert_eq!(
                created.body["metadata"]["labels"][*key],
                json!(*value),
                "case {label:?}: the label {key:?} the manifest carried must read back as \
                 {value:?}, got {:?}",
                created.body["metadata"]["labels"]
            );
        }

        // ROUND TRIP: what the create stored is what a later caller reads.
        let read = dial(
            &config,
            label,
            "GET",
            &format!("/api/v1/namespaces/{name}"),
            None,
        )
        .await;
        assert_eq!(
            read.status, 200,
            "case {label:?}: the created namespace must be readable, got {read:?}"
        );
        assert_carries_the_label(label, "a later read", name, &read.body);
        assert_eq!(
            read.body["metadata"]["labels"], created.body["metadata"]["labels"],
            "case {label:?}: a later read reports the labels the create did, got {:?} after {:?}",
            read.body["metadata"]["labels"], created.body["metadata"]["labels"]
        );

        // And the label is a label: a selector on it asks for exactly this
        // namespace, which is how a client selects a namespace by name.
        let selector = encoded(&format!("{NAMESPACE_NAME_LABEL}={name}"));
        let selected = dial(
            &config,
            label,
            "GET",
            &format!("/api/v1/namespaces?labelSelector={selector}"),
            None,
        )
        .await;
        assert_eq!(
            selected.status, 200,
            "case {label:?}: a list under the selector must be served, got {selected:?}"
        );
        assert_eq!(
            listed_names(label, &selected),
            vec![name.to_string()],
            "case {label:?}: a selector on {NAMESPACE_NAME_LABEL} asks for exactly that \
             namespace, got {selected:?}"
        );
        let listed = dial(&config, label, "GET", "/api/v1/namespaces", None).await;
        let item = listed.body["items"]
            .as_array()
            .unwrap_or_else(|| panic!("case {label:?}: expected items, got {listed:?}"))
            .iter()
            .find(|item| item["metadata"]["name"] == json!(name))
            .cloned()
            .unwrap_or_else(|| panic!("case {label:?}: the namespace must be listed, got {listed:?}"));
        assert_carries_the_label(label, "the listing", name, &item);
    }
}

// ---------------------------------------------------------------------------
// RULE: the same holds for the namespaces the cluster was created with — the
// label is written by every write of a namespace, not by the create path alone.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn every_namespace_a_new_cluster_holds_carries_the_label() {
    let config = published_cluster("namespace-label-initial").await;

    for name in INITIAL_NAMESPACES {
        let read = dial(
            &config,
            name,
            "GET",
            &format!("/api/v1/namespaces/{name}"),
            None,
        )
        .await;
        assert_eq!(
            read.status, 200,
            "case {name:?}: a namespace the cluster was created with must be readable, got \
             {read:?}"
        );
        assert_carries_the_label(name, "a read", name, &read.body);

        let selector = encoded(&format!("{NAMESPACE_NAME_LABEL}={name}"));
        let selected = dial(
            &config,
            name,
            "GET",
            &format!("/api/v1/namespaces?labelSelector={selector}"),
            None,
        )
        .await;
        assert_eq!(
            selected.status, 200,
            "case {name:?}: a list under the selector must be served, got {selected:?}"
        );
        assert_eq!(
            listed_names(name, &selected),
            vec![name.to_string()],
            "case {name:?}: a selector on {NAMESPACE_NAME_LABEL} asks for exactly that \
             namespace, got {selected:?}"
        );
    }
}
