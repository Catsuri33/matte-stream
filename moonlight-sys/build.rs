//! Builds moonlight-common-c, its enet and nanors, expat and libopus, with
//! the flags of their own builds, into static libraries. OpenSSL comes from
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

    // libopus decodes the PC's sound. Its own lists of sources (the *.mk
    // files its autotools build reads), floating point, with no CPU
    // specific code (no run-time detection either): a TV decodes one
    // stereo stream, plain C is plenty. Always optimised: Opus is very
    // slow otherwise, and says so at every file.
    let opus = root.join("opus");
    println!("cargo:rerun-if-changed=opus/src");
    let mut opus_sources = Vec::new();
    for (list, vars) in [
        ("opus_sources.mk", &["OPUS_SOURCES", "OPUS_SOURCES_FLOAT"][..]),
        ("celt_sources.mk", &["CELT_SOURCES"]),
        ("silk_sources.mk", &["SILK_SOURCES", "SILK_SOURCES_FLOAT"]),
    ] {
        for var in vars {
            opus_sources.extend(make_list(&opus.join(list), var).into_iter().map(|f| opus.join(f)));
        }
    }
    cc::Build::new()
        .files(opus_sources)
        .include(opus.join("include"))
        .include(opus.join("celt"))
        .include(opus.join("silk"))
        .include(opus.join("silk/float"))
        .define("OPUS_BUILD", None)
        .define("USE_ALLOCA", None)
        .define("HAVE_LRINT", "1")
        .define("HAVE_LRINTF", "1")
        .opt_level(2)
        .warnings(false)
        .compile("opus");

    println!("cargo:include={}", common.join("src").display());
}

/// The files of `var` in a Makefile fragment: `VAR = \` then one per line,
/// each but the last ending in `\`.
fn make_list(file: &Path, var: &str) -> Vec<String> {
    let text = std::fs::read_to_string(file).unwrap_or_else(|e| panic!("{}: {e} (git submodule update --init --recursive)", file.display()));
    let mut lines = text.lines().skip_while(|l| l.split('=').next().map(str::trim) != Some(var));
    let first = lines.next().unwrap_or_else(|| panic!("{}: no {var}", file.display()));
    let mut files = Vec::new();
    let mut more = first.trim_end().ends_with('\\');
    for line in lines {
        if !more {
            break;
        }
        more = line.trim_end().ends_with('\\');
        let name = line.trim().trim_end_matches('\\').trim();
        if !name.is_empty() {
            files.push(name.to_string());
        }
    }
    assert!(!files.is_empty(), "{}: {var} is empty", file.display());
    files
}
