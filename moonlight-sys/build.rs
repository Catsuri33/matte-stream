//! Builds moonlight-common-c, its enet and nanors, and expat, with the
//! flags of their CMake builds, into static libraries. OpenSSL comes from
//! openssl-sys (vendored): its headers here, libcrypto linked by it.

use std::env;
use std::path::{Path, PathBuf};

fn sources(dir: &Path, names: &[&str]) -> Vec<PathBuf> {
    names.iter().map(|n| dir.join(n)).collect()
}

fn c_files(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("{}: {e} (git submodule update --init --recursive)", dir.display()))
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "c"))
        .collect();
    files.sort();
    files
}

fn main() {
    let root = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let common = root.join("moonlight-common-c");
    let enet = common.join("enet");
    let nanors = common.join("nanors");
    let expat = root.join("libexpat/expat/lib");
    let openssl = env::var("DEP_OPENSSL_INCLUDE").expect("openssl-sys gives its include directory");
    println!("cargo:rerun-if-changed=expat/expat_config.h");
    println!("cargo:rerun-if-changed=moonlight-common-c/src");
    println!("cargo:rerun-if-changed=libexpat/expat/lib");

    // cc emits each library as it builds it, and a static link needs a
    // library before the ones it uses: moonlight-common-c, enet, expat.
    // libcrypto follows, from openssl-sys.
    cc::Build::new()
        .files(c_files(&common.join("src")))
        .files([nanors.join("rs.c"), nanors.join("deps/obl/oblas_common.c"), nanors.join("deps/obl/oblas_lite.c")])
        // CMake's C_STANDARD 11 means gnu11: strdup and the like.
        .std("gnu11")
        .include(common.join("src"))
        .include(enet.join("include"))
        .include(&nanors)
        .include(nanors.join("deps"))
        .include(nanors.join("deps/obl"))
        .include(&expat)
        .include(openssl)
        .define("NDEBUG", None)
        .define("HAS_SOCKLEN_T", None)
        .define("XML_STATIC", None)
        .flag_if_supported("-Wno-unused-parameter")
        .flag_if_supported("-Wno-maybe-uninitialized")
        .compile("moonlight-common-c");

    cc::Build::new()
        .files(sources(&enet, &["callbacks.c", "compress.c", "host.c", "list.c", "packet.c", "peer.c", "protocol.c", "unix.c"]))
        .include(enet.join("include"))
        .define("HAS_FCNTL", "1")
        .define("HAS_IOCTL", "1")
        .define("HAS_POLL", "1")
        .define("HAS_GETADDRINFO", "1")
        .define("HAS_GETNAMEINFO", "1")
        .define("HAS_GETHOSTBYNAME_R", "1")
        .define("HAS_GETHOSTBYADDR_R", "1")
        .define("HAS_INET_PTON", "1")
        .define("HAS_INET_NTOP", "1")
        .define("HAS_MSGHDR_FLAGS", "1")
        .define("HAS_SOCKLEN_T", "1")
        .warnings(false)
        .compile("enet");

    cc::Build::new()
        // expat's CMakeLists.txt (_EXPAT_C_SOURCES), for the configuration
        // in expat/expat_config.h: getrandom, then /dev/urandom.
        .files(sources(&expat, &["xcs.c", "xmlparse.c", "xmlrole.c", "xmltok.c", "random_getrandom.c", "random_dev_urandom.c"]))
        .include(root.join("expat"))
        .include(&expat)
        .define("HAVE_EXPAT_CONFIG_H", None)
        .define("XML_STATIC", None)
        .define("XML_ENABLE_VISIBILITY", "0")
        .warnings(false)
        .compile("expat");

    println!("cargo:include={}", common.join("src").display());
}
