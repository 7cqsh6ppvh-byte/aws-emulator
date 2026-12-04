// SPDX-License-Identifier: CC0-1.0

//! The PUBLISHED FACTS this mirror is decided from: the repositories the Docker Official
//! Images catalogue lists, and the releases and declared program of the few of them this
//! emulator holds an entry for.
//!
//! Nothing here is computed from a request and no tag is invented: each list is the gallery's
//! own listing of that repository. What is DECIDED from them is the parent module's
//! ([`super`]), which is also where the shape of an entry is stated
//! ([`super::PublishedRepository`]).

use super::*;

/// The tags the gallery's mirror of the BusyBox official image publishes.
///
/// The image's own release tags (its `1.x` versions, each also reachable under the version
/// family it leads), the moving `latest`/`stable`/`unstable` channels, and the libc variants
/// that image documents (`glibc`, `musl`, `uclibc`), alone and on a channel.
pub(super) const BUSYBOX_TAGS: &[&str] = &[
    "latest",
    "stable",
    "unstable",
    "1",
    "1.36",
    "1.36.1",
    "1.37",
    "1.37.0",
    "glibc",
    "musl",
    "uclibc",
    "stable-glibc",
    "stable-musl",
    "stable-uclibc",
    "unstable-glibc",
    "unstable-musl",
    "unstable-uclibc",
];

/// The tags the gallery's mirror of the nginx official image publishes: its `1.x` release
/// families, the two branches that image names (`mainline`, `stable`), the Alpine-based
/// variants of each and the `perl` build, plus `latest`.
///
/// SOURCE: that repository's own published tag list, which carries one family tag per RELEASE
/// BRANCH of the server — and the server's branches advance. nginx's own release scheme names
/// two of them at a time ("there are two versions of nginx: mainline and stable", the project's
/// download page): a stable branch under an EVEN minor, cut from the mainline that preceded it,
/// and the mainline branch that carries on under the next ODD minor. So the families below run
/// from the oldest branch the mirror still carries up to the current pair, and a release of a
/// branch cut after this list was written is published too — a family left out here is a release
/// of the image that the gallery serves and this emulator would answer for with no image.
pub(super) const NGINX_TAGS: &[&str] = &[
    "latest",
    "mainline",
    "stable",
    "alpine",
    "alpine-slim",
    "mainline-alpine",
    "stable-alpine",
    "perl",
    "1",
    "1.26",
    "1.26-alpine",
    "1.27",
    "1.27-alpine",
    "1.28",
    "1.28-alpine",
    "1.29",
    "1.29-alpine",
    "1.30",
    "1.30-alpine",
    "1.31",
    "1.31-alpine",
];

/// The tags the gallery's mirror of the Apache HTTP Server official image publishes: its
/// `2.4` release family, the Alpine-based variant of it, and `latest`.
pub(super) const HTTPD_TAGS: &[&str] = &["latest", "alpine", "2", "2.4", "2.4-alpine"];

/// The repositories of the gallery's mirror whose RELEASES and declared program this emulator
/// holds — the entries that refine what the mirror's own catalogue already decides (see the
/// module docs), so a tag one of them publishes no release under names no image.
///
/// Every one is a Docker Official Image, published in the gallery under the `docker` alias with
/// the `library/` path those images carry, and every one is an image whose own PROGRAM a
/// container of this emulator performs: the multi-call binary a small image's command invokes
/// its applets through, and the two web servers an image ships
/// (`::service_com_amazonaws_ecs_amazonec2containerservicev20141113::state::container_servers`
/// holds that reading, which is also where the repositories each server's image is published
/// under are listed). An entry is what states that program, and holding one costs the
/// repository the general answer: its tag list then decides every reference into it, so an
/// entry belongs only to a repository whose published tags are known — every other repository
/// the mirror lists is served without one.
pub const PUBLISHED_REPOSITORIES: &[PublishedRepository] = &[
    PublishedRepository {
        registry_alias: DOCKER_OFFICIAL_IMAGES_ALIAS,
        repository_name: "library/busybox",
        image_tags: BUSYBOX_TAGS,
        // The BusyBox official image's own default command is the SHELL that multi-call
        // binary provides, which is what a container of it runs when its client names no
        // program: the image's documented command, and the one a `docker run` of it drops
        // into.
        image_program: &["sh"],
    },
    PublishedRepository {
        registry_alias: DOCKER_OFFICIAL_IMAGES_ALIAS,
        repository_name: "library/nginx",
        image_tags: NGINX_TAGS,
        // The command the nginx official image documents for its own container: the server in
        // the foreground, which is how that image runs it.
        image_program: &["nginx", "-g", "daemon off;"],
    },
    PublishedRepository {
        registry_alias: DOCKER_OFFICIAL_IMAGES_ALIAS,
        repository_name: "library/httpd",
        image_tags: HTTPD_TAGS,
        // The Apache HTTP Server official image's own command, which its documentation names
        // as the foreground wrapper the image ships.
        image_program: &["httpd-foreground"],
    },
];

/// The alias the gallery publishes its mirror of the Docker Official Images under, which is
/// the registry every entry above belongs to.
pub(super) const DOCKER_OFFICIAL_IMAGES_ALIAS: &str = "docker";

/// The namespace a Docker Official Image's own repository carries on the registry the gallery
/// mirrors it from: "Docker Official Images" live under `library`, which is why the gallery
/// spells each of them `library/<name>` under its [`DOCKER_OFFICIAL_IMAGES_ALIAS`] and why a
/// reference that names the bare `<name>` addresses the same repository.
pub(super) const OFFICIAL_IMAGES_NAMESPACE: &str = "library";

/// The names the Docker Official Images catalogue publishes a repository under, which is the
/// repository list of the namespace the gallery's [`DOCKER_OFFICIAL_IMAGES_ALIAS`] mirrors
/// ([`OFFICIAL_IMAGES_NAMESPACE`]).
///
/// SOURCE: that namespace's own published catalogue — the `library/` image definitions of the
/// Docker Official Images, which is the list the gallery's mirror of them carries and the list
/// a container runtime resolves a bare reference against. The entries this emulator holds an
/// IMAGE of are a few of these ([`PUBLISHED_REPOSITORIES`]); the rest are repositories that
/// exist and whose releases are not held here, which is why a reference into one of them is
/// left undecided rather than answered.
///
/// ABSENCE from this list is the only thing decided from it, so a name too many only leaves a
/// reference undecided, exactly as before.
pub(super) const OFFICIAL_IMAGE_NAMES: &[&str] = &[
    "adminer",
    "aerospike",
    "almalinux",
    "alpine",
    "alt",
    "amazoncorretto",
    "amazonlinux",
    "api-firewall",
    "arangodb",
    "archlinux",
    "backdrop",
    "bash",
    "bonita",
    "buildpack-deps",
    "busybox",
    "caddy",
    "cassandra",
    "chronograf",
    "cirros",
    "clearlinux",
    "clefos",
    "clickhouse",
    "clojure",
    "composer",
    "convertigo",
    "couchbase",
    "couchdb",
    "crate",
    "dart",
    "debian",
    "docker",
    "drupal",
    "eclipse-mosquitto",
    "eclipse-temurin",
    "eggdrop",
    "elasticsearch",
    "elixir",
    "emqx",
    "erlang",
    "fedora",
    "flink",
    "fluentd",
    "friendica",
    "gazebo",
    "gcc",
    "geonetwork",
    "ghost",
    "golang",
    "gradle",
    "groovy",
    "haproxy",
    "haskell",
    "haxe",
    "hello-world",
    "hitch",
    "httpd",
    "hylang",
    "ibm-semeru-runtimes",
    "ibmjava",
    "influxdb",
    "irssi",
    "jetty",
    "joomla",
    "jruby",
    "julia",
    "kapacitor",
    "kibana",
    "kong",
    "krakend",
    "lightstreamer",
    "logstash",
    "mageia",
    "mariadb",
    "matomo",
    "maven",
    "mediawiki",
    "memcached",
    "mongo",
    "mongo-express",
    "monica",
    "mono",
    "mysql",
    "nats",
    "neo4j",
    "neurodebian",
    "nextcloud",
    "nginx",
    "node",
    "notary",
    "odoo",
    "open-liberty",
    "openjdk",
    "oraclelinux",
    "orientdb",
    "percona",
    "perl",
    "photon",
    "php",
    "phpmyadmin",
    "plone",
    "postfixadmin",
    "postgres",
    "pypy",
    "python",
    "r-base",
    "rabbitmq",
    "rakudo-star",
    "redis",
    "redmine",
    "registry",
    "rethinkdb",
    "rocket.chat",
    "rockylinux",
    "ros",
    "ruby",
    "rust",
    "sapmachine",
    "satosa",
    "scratch",
    "silverpeas",
    "solr",
    "sonarqube",
    "spark",
    "spiped",
    "storm",
    "swift",
    "swipl",
    "teamspeak",
    "telegraf",
    "tomcat",
    "tomee",
    "traefik",
    "ubuntu",
    "unit",
    "varnish",
    "websphere-liberty",
    "wordpress",
    "xwiki",
    "yourls",
    "znc",
    "zookeeper",
];
