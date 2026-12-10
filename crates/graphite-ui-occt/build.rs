//! Compiles the C++ shim against a prebuilt Open CASCADE and links its DLLs.
//! Cargo never downloads or builds OCCT; it is found through `OCCT_ROOT` or
//! a vcpkg tree, and a missing or different version stops the build here.
use std::path::{Path, PathBuf};

const VERSION: (u32, u32) = (8, 0);
const LIBS: [&str; 15] = [
    "TKernel",
    "TKMath",
    "TKG2d",
    "TKG3d",
    "TKGeomBase",
    "TKBRep",
    "TKGeomAlgo",
    "TKTopAlgo",
    "TKPrim",
    "TKBO",
    "TKShHealing",
    "TKMesh",
    "TKXSBase",
    "TKDE",
    "TKDESTEP",
];
const HELP: &str = "graphite-ui-occt needs a prebuilt Open CASCADE 8.0 (LGPL-2.1). \
Run scripts/occt.ps1 -Install, or set OCCT_ROOT to a folder holding inc/ and \
win64/vc14/lib/ (the official release) or include/opencascade/ and lib/ (vcpkg). \
See docs/guides/viewport-3d-brep.md.";

struct Occt {
    include: PathBuf,
    lib: PathBuf,
}

fn layout(root: &Path) -> Option<Occt> {
    [
        ("inc", "win64/vc14/lib"),
        ("include/opencascade", "lib"),
        (
            "installed/x64-windows/include/opencascade",
            "installed/x64-windows/lib",
        ),
    ]
    .into_iter()
    .map(|(include, lib)| Occt {
        include: root.join(include),
        lib: root.join(lib),
    })
    .find(|occt| occt.include.join("Standard_Version.hxx").is_file() && occt.lib.is_dir())
}

fn version(include: &Path) -> Option<(u32, u32)> {
    let header = std::fs::read_to_string(include.join("Standard_Version.hxx")).ok()?;
    let read = |name: &str| {
        header.lines().find_map(|line| {
            let rest = line.trim().strip_prefix("#define")?.trim();
            rest.strip_prefix(name)?.trim().parse().ok()
        })
    };
    Some((read("OCC_VERSION_MAJOR")?, read("OCC_VERSION_MINOR")?))
}

fn main() {
    for var in ["OCCT_ROOT", "VCPKG_ROOT"] {
        println!("cargo:rerun-if-env-changed={var}");
    }
    for file in ["src/ffi.rs", "cpp/shim.h", "cpp/shim.cpp"] {
        println!("cargo:rerun-if-changed={file}");
    }
    let roots = ["OCCT_ROOT", "VCPKG_ROOT"]
        .iter()
        .filter_map(|var| std::env::var_os(var).map(PathBuf::from));
    let Some(occt) = roots.into_iter().find_map(|root| layout(&root)) else {
        panic!("{HELP}");
    };
    match version(&occt.include) {
        Some(found) if found == VERSION => {}
        found => panic!(
            "found Open CASCADE {found:?} in {}, but the shim is pinned to {VERSION:?}. {HELP}",
            occt.include.display()
        ),
    }
    cxx_build::bridge("src/ffi.rs")
        .file("cpp/shim.cpp")
        .include(&occt.include)
        .std("c++17")
        .flag_if_supported("/EHsc")
        .flag_if_supported("/utf-8")
        .define("_USE_MATH_DEFINES", None)
        .warnings(false)
        .compile("graphite_occt_shim");
    println!("cargo:rustc-link-search=native={}", occt.lib.display());
    for lib in LIBS {
        println!("cargo:rustc-link-lib=dylib={lib}");
    }
}
