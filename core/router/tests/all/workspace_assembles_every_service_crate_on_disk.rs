// SPDX-License-Identifier: CC0-1.0

//! Every service crate rooted on disk is wired into the workspace the release build resolves.
//!
//! A service crate reaches the emulator through three declarations, each in a file every
//! service addition rewrites: the root manifest's `members` array, which puts it in the
//! resolve cargo computes; `core/router/Cargo.toml`, which makes it a dependency of the
//! assembled router; and `core/router/src/lib.rs`, which registers its `EmulatedService`.
//! A crate on disk missing any one of them is half-wired, and each state is its own failure:
//! a crate the `members` array does not name is outside the resolve, so the committed
//! `Cargo.lock` carries no `[[package]]` for it and a `--locked` build stops with
//! `cannot update the lock file ... because --locked was passed` the moment the router's
//! manifest does name it; a crate the router's manifest omits cannot be registered at all;
//! and a crate nothing registers is compiled and never serves a request.
//!
//! The `workspace_lockfile_*` suites pair the lock with the crates these two manifests
//! declare — by name, by version, by edge, and by the directories on disk. They say nothing
//! about the declarations THEMSELVES, which is the half of the wiring that decides what the
//! resolve contains: this suite pairs the crate directories with the three declarations, so a
//! service crate landed without all of them fails in the workspace's own tests instead of in
//! a platform build nobody can rerun locally.
//!
//! It reads the committed files and the directory names only; it resolves nothing, spawns
//! nothing and reaches no network. The manifests come through the readers
//! `workspace_lockfile_covers_every_manifest` owns — `crate_manifests_under` for the one walk
//! of a crate-holding directory, `package_name` for a manifest's crate, `workspace_members`
//! for the root array and `dependencies_in` for a dependency table — so this suite adds no
//! second reader of either format. The check itself is a function over those records, driven
//! once over the committed tree and once over synthetic ones, so it is known to REPORT what it
//! is here to catch rather than only to pass on the tree as it stands.

use std::collections::BTreeSet;
use std::fs;

use crate::workspace_lockfile_covers_every_manifest::{
    crate_manifests_under, dependencies_in, is_member_dependency_table, package_name,
    workspace_members, workspace_root,
};

/// The prefix of the directory the generator roots an emulated service's crate in, one per
/// service. The shared crates beside them — `services/common`, and the helper crates a single
/// service links — are rooted in a directory without it: they are path dependencies of a
/// member rather than services the router assembles, so they are not paired with the three
/// declarations here.
const SERVICE_DIRECTORY_PREFIX: &str = "services/service-";

/// How many service crates a walk of `services/` must find before a check over them means
/// anything: this repository holds one per emulated service, so a smaller number is a walk
/// that stopped early rather than a tree that is in order.
const LEAST_EXPECTED_SERVICE_CRATES: usize = 400;

/// A service crate as the tree roots it: the directory under `services/` it lives in, and the
/// crate its manifest names.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ServiceCrate {
    directory: String,
    name: String,
}

/// Every service crate rooted under `services/`, in directory order.
///
/// A directory holding no `Cargo.toml` roots no crate and is left out by the shared walk; a
/// crate rooted outside [`SERVICE_DIRECTORY_PREFIX`] is a shared crate rather than a service
/// and is left out here.
fn service_crates_on_disk() -> Vec<ServiceCrate> {
    crate_manifests_under("services")
        .into_iter()
        .filter_map(|(manifest_path, manifest)| {
            let directory = manifest_path.strip_suffix("/Cargo.toml")?.to_string();
            if !directory.starts_with(SERVICE_DIRECTORY_PREFIX) {
                return None;
            }
            let name = package_name(&manifest)?;
            Some(ServiceCrate { directory, name })
        })
        .collect()
}

/// The module path a crate is reached by in Rust source: cargo replaces each `-` of a crate
/// name with `_`.
fn module_path(crate_name: &str) -> String {
    crate_name.replace('-', "_")
}

/// The crates whose `EmulatedService` the router registers, as the module paths the source
/// names them by.
///
/// A registration is read off the `<module path>::EmulatedService` that names the service's
/// type, so a call spread over several lines reads the same as a call on one line.
fn registered_modules(router_source: &str) -> BTreeSet<String> {
    router_source
        .match_indices("::EmulatedService")
        .map(|(end, _)| {
            let path: String = router_source[..end]
                .chars()
                .rev()
                .take_while(|character| character.is_alphanumeric() || *character == '_')
                .collect();
            path.chars().rev().collect()
        })
        .filter(|path: &String| !path.is_empty())
        .collect()
}

/// The dependencies a manifest declares, under the names it declares them by.
fn declared_dependencies(manifest: &str) -> BTreeSet<String> {
    dependencies_in(manifest, is_member_dependency_table)
        .into_iter()
        .map(|(_table, dependency, _spec)| dependency)
        .collect()
}

/// One report per declaration the service crate `service` is missing: the root manifest's
/// `members` entry for its directory, which is what puts it in the resolve; the router
/// manifest's dependency on it; and the router's registration of its `EmulatedService`.
fn wiring_reports(
    service: &ServiceCrate,
    members: &BTreeSet<String>,
    router_dependencies: &BTreeSet<String>,
    registered: &BTreeSet<String>,
) -> Vec<String> {
    let ServiceCrate { directory, name } = service;
    let mut reports = Vec::new();
    if !members.contains(directory) {
        reports.push(format!(
            "case {directory:?}: expected the root manifest's `members` array to name the \
             directory of the service crate {name:?}, got none, so the crate is outside the \
             resolve the committed Cargo.lock records"
        ));
    }
    if !router_dependencies.contains(name) {
        reports.push(format!(
            "case {directory:?}: expected core/router/Cargo.toml to declare the service crate \
             {name:?} as a dependency, got none among its {} declarations, so the assembled \
             router cannot reach it",
            router_dependencies.len()
        ));
    }
    let path = module_path(name);
    if !registered.contains(&path) {
        reports.push(format!(
            "case {directory:?}: expected core/router/src/lib.rs to register \
             {path}::EmulatedService, got none among the {} it registers, so the service is \
             compiled and serves no request",
            registered.len()
        ));
    }
    reports
}

/// The three committed files the declarations are read from: the root manifest, the router's
/// manifest and the router's source.
fn committed_wiring() -> (BTreeSet<String>, BTreeSet<String>, BTreeSet<String>) {
    let root = workspace_root();
    let read = |path: &str| {
        fs::read_to_string(root.join(path)).unwrap_or_else(|error| panic!("read {path}: {error}"))
    };
    let members = workspace_members(&read("Cargo.toml")).into_iter().collect();
    let router_dependencies = declared_dependencies(&read("core/router/Cargo.toml"));
    let registered = registered_modules(&read("core/router/src/lib.rs"));
    (members, router_dependencies, registered)
}

#[test]
fn every_service_crate_on_disk_is_a_member_a_router_dependency_and_registered() {
    // The cases are the service crates of this repository, read from the DIRECTORIES rather
    // than from either declaration, so a crate missing from one of them is a case rather than
    // a case that is never built.
    let services = service_crates_on_disk();
    assert!(
        services.len() > LEAST_EXPECTED_SERVICE_CRATES,
        "expected one crate per emulated service under services/, read {} of them",
        services.len()
    );
    let (members, router_dependencies, registered) = committed_wiring();
    let mut reports = Vec::new();
    for service in &services {
        reports.extend(wiring_reports(
            service,
            &members,
            &router_dependencies,
            &registered,
        ));
    }
    assert!(
        reports.is_empty(),
        "expected every service crate on disk to be a workspace member, a router dependency \
         and registered by the router, got {} declarations that are missing: {reports:#?}",
        reports.len()
    );
}

#[test]
fn a_service_crate_missing_any_of_the_three_declarations_is_reported() {
    let members = BTreeSet::from(["services/service-wired".to_string()]);
    let router_dependencies = BTreeSet::from(["service-wired".to_string()]);
    let registered = BTreeSet::from(["service_wired".to_string()]);
    // The two ends of the range: a crate carrying all three declarations, and one carrying
    // none of them. The three states between them — each declaration dropped on its own —
    // follow below.
    let cases = [("service-wired", 0), ("service-absent", 3)];
    for (name, expected) in cases {
        let service = ServiceCrate {
            directory: format!("services/{name}"),
            name: name.to_string(),
        };
        let reports = wiring_reports(&service, &members, &router_dependencies, &registered);
        assert_eq!(
            reports.len(),
            expected,
            "case {name:?}: expected {expected} report(s), got {reports:#?}"
        );
    }
    let service = ServiceCrate {
        directory: "services/service-wired".to_string(),
        name: "service-wired".to_string(),
    };
    // One row per declaration dropped on its own, so a check that stopped reading after the
    // first is reported rather than passing on the other two.
    let dropped = [
        (
            "the members entry",
            wiring_reports(
                &service,
                &BTreeSet::new(),
                &router_dependencies,
                &registered,
            ),
            "`members`",
        ),
        (
            "the router dependency",
            wiring_reports(&service, &members, &BTreeSet::new(), &registered),
            "core/router/Cargo.toml",
        ),
        (
            "the router registration",
            wiring_reports(&service, &members, &router_dependencies, &BTreeSet::new()),
            "core/router/src/lib.rs",
        ),
    ];
    for (case, reports, names) in dropped {
        assert_eq!(
            reports.len(),
            1,
            "case {case:?}: expected the one dropped declaration to be reported, got {reports:#?}"
        );
        assert!(
            reports[0].contains(names) && reports[0].contains("service-wired"),
            "case {case:?}: expected the report to name the file it is about and the crate, got \
             {:?}",
            reports[0]
        );
    }
}

#[test]
fn the_registration_reader_reads_a_call_however_it_is_written() {
    let source = "\
        router.register_service(service_one::EmulatedService::new(engine.clone()));\n\
        router.register_service(\n    service_two::EmulatedService::new(\n        \
        Arc::clone(&engine),\n    ),\n);\n\
        // service_three is not registered yet\n\
        let _ = crate::service_four::EmulatedService::new(engine);\n";
    let read = registered_modules(source);
    // Rows differ along how the call is written: on one line, wrapped over several, behind a
    // path prefix, and a crate named only in a comment, which registers nothing.
    let cases = [
        ("a call on one line", "service_one", true),
        ("a call wrapped over several lines", "service_two", true),
        ("a crate named only in a comment", "service_three", false),
        ("a call behind a path prefix", "service_four", true),
    ];
    for (case, path, expected) in cases {
        assert_eq!(
            read.contains(path),
            expected,
            "case {case:?}: expected {path:?} to be read as registered: {expected}, got {read:?}"
        );
    }
    assert_eq!(
        module_path("service-com-amazonaws-assurance-assurance"),
        "service_com_amazonaws_assurance_assurance",
        "case a service crate name: expected the module path cargo gives it"
    );
}
