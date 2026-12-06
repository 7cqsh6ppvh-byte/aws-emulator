// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for the VM Import/Export SERVICE ROLE the import and export operations run
//! under, with EC2 and the service that OWNS roles mounted on ONE engine, exactly as the
//! assembled router mounts them. Driven over each service's own wire (`ec2Query` for EC2,
//! `awsQuery` for IAM) through the crate's shared [`super::ec2_query`] harness.
//!
//! The rule under test: a VM Import/Export call runs UNDER the account's import/export service
//! role — "the name of the role to use when not using the default role, 'vmimport'"
//! (`ImportSnapshotRequest$RoleName`, `ImportImageRequest$RoleName`) and "the name of the role
//! that grants VM Import/Export permission to export images to your Amazon S3 bucket. If this
//! parameter is not specified, the default role is named 'vmimport'"
//! (`ExportImageRequest$RoleName`) — so a call whose role this account's IAM holds nothing
//! under, or whose role carries a trust policy that does not let VM Import/Export assume it, is
//! refused HTTP 400 `InvalidParameter` with "The service role <role-name> provided does not
//! exist or does not have sufficient permissions." BEFORE any task is created: the inventory
//! read that follows reports none.
//!
//! The rows differ along what the rule generalises over: which of the three operations is
//! called, whether the request names a role or leaves it to the default, whether the name is
//! sent empty, where IAM holds the role (the account root and a path), what its trust policy
//! admits (VM Import/Export alone, it among several services, another service only), and HOW the
//! named role is missing (nothing created at all, another name held, a name that is a prefix of
//! a held one). No row is the specification.
//!
//! The last test is the other side of the rule: a refusal has to be grounded in what IAM
//! ANSWERED, so an emulator with no IAM to ask refuses nothing.

use std::sync::Arc;

use ec2::ops::types::DISK_IMAGE_FORMAT_VALUES;
use ec2::state::{ComAmazonawsEc2Amazonec2State as Ec2State, ImageSpec};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, element, elements, error_code, error_message, query_call_as};

/// The Region every call here is signed for. None of these tasks carries a Region member, so
/// the Region only selects the ec2Query envelope and addresses the account's IAM records.
const REGION: &str = "us-east-1";

/// IAM's own API version, and the access key id every call here is presented as signed by.
const IAM_API_VERSION: &str = "2010-05-08";
const ACCOUNT_KEY_ID: &str = "AKIAIOSFODNN7EXAMPLE";

/// The role a request that names none runs under: "the default role is named 'vmimport'"
/// (`ExportImageRequest$RoleName`).
const DEFAULT_SERVICE_ROLE: &str = "vmimport";

/// The service principal VM Import/Export assumes the service role as, which the trust policy
/// of a usable import role names.
const VM_IMPORT_PRINCIPAL: &str = "vmie.amazonaws.com";

/// The class and status a call whose service role cannot be acted under is refused with.
const REFUSAL_CODE: &str = "InvalidParameter";
const REFUSAL_STATUS: u16 = 400;

/// AWS's sentence for a service role an import or export cannot run under, written out here
/// rather than read from the crate so the wording is pinned against the service and not against
/// the handler's own formatter. The role is named; nothing else of the request is quoted back.
fn unusable_role_sentence(role_name: &str) -> String {
    format!(
        "The service role {role_name} provided does not exist or does not have sufficient \
         permissions."
    )
}

/// One request's form parameters, as the ec2Query harness takes them.
type Params = Vec<(String, String)>;

/// A `(key, value)` request parameter.
fn p(key: &str, value: impl Into<String>) -> (String, String) {
    (key.to_string(), value.into())
}

/// EC2 and IAM over one shared engine, as the assembled router mounts them.
fn emulator() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // Signature verification is the emulator's own concern and is exercised elsewhere; these
    // cases are about these services' behaviour.
    router.set_request_authentication(false);
    router.register_service(ec2::EmulatedService::new(Arc::clone(&engine)));
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    (router, engine)
}

/// A trust policy admitting exactly `principals` to assume the role it is attached to.
fn trust_policy(principals: &[&str]) -> String {
    let services = principals
        .iter()
        .map(|principal| format!("\"{principal}\""))
        .collect::<Vec<String>>()
        .join(",");
    format!(
        "{{\"Version\":\"2012-10-17\",\"Statement\":[{{\"Effect\":\"Allow\",\
         \"Principal\":{{\"Service\":[{services}]}},\"Action\":\"sts:AssumeRole\"}}]}}"
    )
}

/// One role of THIS account, created through IAM's own `CreateRole` so the role the task would
/// run under is one that service really holds.
async fn given_role(
    router: &MultiServiceRouter,
    case: &str,
    role_name: &str,
    path: Option<&str>,
    trusts: &[&str],
) {
    let document = trust_policy(trusts);
    let mut params = vec![
        ("RoleName", role_name),
        ("AssumeRolePolicyDocument", document.as_str()),
    ];
    if let Some(path) = path {
        params.push(("Path", path));
    }
    let (status, body) = query_call_as(
        router,
        REGION,
        "iam",
        IAM_API_VERSION,
        ACCOUNT_KEY_ID,
        "CreateRole",
        &params,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateRole({role_name:?}) must answer HTTP 200, got {status} with body \
         {body}"
    );
}

/// Write one AMI of the calling account into the store, the way a register operation would, and
/// report the id it was given: an export names an image the account can see, so no id is
/// invented here.
fn seed_image(engine: &engine::InMemoryEngine) -> String {
    let state = engine.state::<Ec2State>();
    let mut guard = state.lock();
    guard.insert_image(ImageSpec {
        name: "vm-import-role-suite".to_string(),
        ..ImageSpec::default()
    })
}

/// The three operations that take a VM Import/Export service role.
#[derive(Debug, Clone, Copy)]
enum Task {
    ImportSnapshot,
    ImportImage,
    ExportImage,
}

impl Task {
    /// Every operation the rule covers, so each table row is driven through all of them.
    const EVERY: [Task; 3] = [Task::ImportSnapshot, Task::ImportImage, Task::ExportImage];

    /// The ec2Query action this operation is called by.
    fn action(self) -> &'static str {
        match self {
            Task::ImportSnapshot => "ImportSnapshot",
            Task::ImportImage => "ImportImage",
            Task::ExportImage => "ExportImage",
        }
    }

    /// The describe that reports the tasks this operation creates.
    fn inventory(self) -> &'static str {
        match self {
            Task::ImportSnapshot => "DescribeImportSnapshotTasks",
            Task::ImportImage => "DescribeImportImageTasks",
            Task::ExportImage => "DescribeExportImageTasks",
        }
    }

    /// The element one created task is identified by, in this operation's own answer and in the
    /// describe above.
    fn id_element(self) -> &'static str {
        match self {
            Task::ImportSnapshot | Task::ImportImage => "importTaskId",
            Task::ExportImage => "exportImageTaskId",
        }
    }

    /// A request that would succeed but for the service role: the disk image an import reads,
    /// or the AMI and destination an export writes, plus the `RoleName` the row names (none at
    /// all where the row leaves it to the default).
    fn params(self, role_name: Option<&str>, image_id: &str) -> Params {
        let mut params = match self {
            Task::ImportSnapshot => vec![
                p("DiskContainer.Format", "VMDK"),
                p("DiskContainer.Url", "s3://disk-images/appliance.vmdk"),
            ],
            Task::ImportImage => vec![
                p("DiskContainer.1.Format", "VMDK"),
                p("DiskContainer.1.Url", "s3://disk-images/appliance.vmdk"),
            ],
            Task::ExportImage => vec![
                p("ImageId", image_id),
                p("DiskImageFormat", DISK_IMAGE_FORMAT_VALUES[0]),
                p("S3ExportLocation.S3Bucket", "exported-disk-images"),
            ],
        };
        if let Some(role_name) = role_name {
            params.push(p("RoleName", role_name));
        }
        params
    }
}

/// Every task id the operation's own inventory read reports for the account.
async fn inventory_ids(router: &MultiServiceRouter, case: &str, task: Task) -> Vec<String> {
    let (status, body) = call(router, REGION, task.inventory(), &[]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: {} must answer HTTP 200, got {status} with body {body}",
        task.inventory()
    );
    elements(&body, task.id_element())
}

/// One row of the served table: how IAM holds the role, and what the request names.
struct ServedRow {
    case: &'static str,
    /// The role created in IAM: its name, its path and the principals its trust policy admits.
    held: (&'static str, Option<&'static str>, &'static [&'static str]),
    /// The `RoleName` the request carries — `None` for a request that names none at all.
    named: Option<&'static str>,
}

/// A call whose service role this account holds and VM Import/Export can assume is SERVED, and
/// the task it creates is the one the inventory then reports.
#[tokio::test]
async fn a_service_role_this_account_holds_and_vm_import_can_assume_is_served() {
    let rows = [
        ServedRow {
            case: "the default role at the account root, named by no request member",
            held: (DEFAULT_SERVICE_ROLE, None, &[VM_IMPORT_PRINCIPAL]),
            named: None,
        },
        ServedRow {
            case: "the default role, named explicitly by the request",
            held: (DEFAULT_SERVICE_ROLE, None, &[VM_IMPORT_PRINCIPAL]),
            named: Some(DEFAULT_SERVICE_ROLE),
        },
        ServedRow {
            case: "a role under another name, named by the request",
            held: ("vm-import-export", None, &[VM_IMPORT_PRINCIPAL]),
            named: Some("vm-import-export"),
        },
        ServedRow {
            // IAM holds a role under a PATH by its name, which is what the member carries.
            case: "a role IAM holds under a path",
            held: ("import-under-path", Some("/service-role/"), &[VM_IMPORT_PRINCIPAL]),
            named: Some("import-under-path"),
        },
        ServedRow {
            case: "a role trusting VM Import/Export among several services",
            held: (
                "shared-import-role",
                None,
                &["ec2.amazonaws.com", VM_IMPORT_PRINCIPAL],
            ),
            named: Some("shared-import-role"),
        },
        ServedRow {
            // An empty member names no role, exactly as a request that left it out, so the
            // default role is the one the task runs under.
            case: "an empty RoleName with the default role held",
            held: (DEFAULT_SERVICE_ROLE, None, &[VM_IMPORT_PRINCIPAL]),
            named: Some(""),
        },
    ];

    for row in &rows {
        let (router, engine) = emulator();
        let image_id = seed_image(&engine);
        let (role_name, path, trusts) = row.held;
        given_role(&router, row.case, role_name, path, trusts).await;

        for task in Task::EVERY {
            let case = format!("{} \u{2014} {}", task.action(), row.case);
            let (status, body) =
                call(&router, REGION, task.action(), &task.params(row.named, &image_id)).await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected HTTP 200, got {status} with body {body}"
            );
            let id = element(&body, task.id_element()).unwrap_or_else(|| {
                panic!("case {case:?}: no <{}> in {body}", task.id_element())
            });

            // ROUND TRIP: the task the account holds is the one this call created.
            let reported = inventory_ids(&router, &case, task).await;
            assert!(
                reported.contains(&id),
                "case {case:?}: expected {} to report the task {id:?}, got {reported:?}",
                task.inventory()
            );
        }
    }
}

/// One row of the refusal table: which role IAM holds (if any), and what the request names.
struct RefusedRow {
    case: &'static str,
    /// The role created in IAM before the call, if the row holds one at all.
    held: Option<(&'static str, Option<&'static str>, &'static [&'static str])>,
    /// The `RoleName` the request carries — `None` for a request that names none at all.
    named: Option<&'static str>,
    /// The role the refusal must name: the one the request named, or the default.
    refused_role: &'static str,
}

/// A call whose service role this account cannot hand VM Import/Export is REFUSED, and creates
/// no task at all.
#[tokio::test]
async fn a_service_role_this_account_cannot_hand_vm_import_is_refused_and_creates_no_task() {
    let rows = [
        RefusedRow {
            case: "an account holding no role at all, with the request naming none",
            held: None,
            named: None,
            refused_role: DEFAULT_SERVICE_ROLE,
        },
        RefusedRow {
            case: "an account holding another role, with the request naming none",
            held: Some(("unrelated-role", None, &[VM_IMPORT_PRINCIPAL])),
            named: None,
            refused_role: DEFAULT_SERVICE_ROLE,
        },
        RefusedRow {
            case: "a named role IAM holds nothing under",
            held: Some((DEFAULT_SERVICE_ROLE, None, &[VM_IMPORT_PRINCIPAL])),
            named: Some("absent-import-role"),
            refused_role: "absent-import-role",
        },
        RefusedRow {
            case: "a named role that is a prefix of one IAM holds",
            held: Some(("import-role", None, &[VM_IMPORT_PRINCIPAL])),
            named: Some("import-rol"),
            refused_role: "import-rol",
        },
        RefusedRow {
            case: "the default role trusting another service instead",
            held: Some((DEFAULT_SERVICE_ROLE, None, &["ec2.amazonaws.com"])),
            named: None,
            refused_role: DEFAULT_SERVICE_ROLE,
        },
        RefusedRow {
            case: "a named role trusting another service instead",
            held: Some(("wrongly-trusted", None, &["lambda.amazonaws.com"])),
            named: Some("wrongly-trusted"),
            refused_role: "wrongly-trusted",
        },
    ];

    for row in &rows {
        let (router, engine) = emulator();
        let image_id = seed_image(&engine);
        if let Some((role_name, path, trusts)) = row.held {
            given_role(&router, row.case, role_name, path, trusts).await;
        }

        for task in Task::EVERY {
            let case = format!("{} \u{2014} {}", task.action(), row.case);
            let (status, body) =
                call(&router, REGION, task.action(), &task.params(row.named, &image_id)).await;
            assert_eq!(
                status, REFUSAL_STATUS,
                "case {case:?}: expected HTTP {REFUSAL_STATUS}, got {status} with body {body}"
            );
            assert_eq!(
                error_code(&body),
                REFUSAL_CODE,
                "case {case:?}: expected the {REFUSAL_CODE} class, got {body}"
            );
            assert_eq!(
                error_message(&body),
                unusable_role_sentence(row.refused_role),
                "case {case:?}: unexpected refusal sentence in {body}"
            );
            assert!(
                element(&body, task.id_element()).is_none(),
                "case {case:?}: a refused call must mint no task id, got {body}"
            );

            // The task that should never have existed is reported by nothing.
            let reported = inventory_ids(&router, &case, task).await;
            assert!(
                reported.is_empty(),
                "case {case:?}: a refused call must create no task, got {reported:?}"
            );
        }
    }
}

/// The other side of the rule: a refusal rests on what IAM ANSWERED, so an emulator with no IAM
/// to ask refuses nothing — the same line the crate draws for an instance profile and for a
/// volume's encryption key.
#[tokio::test]
async fn an_emulator_with_no_iam_to_ask_refuses_no_service_role() {
    // The rows differ along what the request names: nothing (the default role), a role name
    // nothing anywhere holds, and an empty member.
    for named in [None, Some("never-created-role"), Some("")] {
        let (router, engine) = super::ec2_query::emulator();
        let image_id = seed_image(&engine);

        for task in Task::EVERY {
            let case = format!("{} \u{2014} RoleName {named:?} with no IAM mounted", task.action());
            let (status, body) =
                call(&router, REGION, task.action(), &task.params(named, &image_id)).await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected HTTP 200, got {status} with body {body}"
            );
            assert!(
                element(&body, task.id_element()).is_some(),
                "case {case:?}: expected a task id in {body}"
            );
        }
    }
}
