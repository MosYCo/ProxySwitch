use std::env;
use std::fs;
use std::path::PathBuf;

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    for byte in bytes {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn generate_dev_helper(out_dir: &PathBuf, manifest_dir: &PathBuf) {
    println!("cargo:rerun-if-env-changed=BACKSWITCH_DEV_HELPER_BIN");
    println!(
        "cargo:rerun-if-changed={}",
        manifest_dir.join("binaries").display()
    );
    let generated = out_dir.join("dev_helper_blob.rs");
    let candidate = env::var_os("BACKSWITCH_DEV_HELPER_BIN")
        .map(PathBuf::from)
        .or_else(|| {
            Some(
                manifest_dir
                    .join("binaries")
                    .join("backswitch-dev-helper-x86_64-unknown-linux-gnu"),
            )
        });
    let is_windows = env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows");
    if is_windows {
        if let Some(path) = candidate {
            println!("cargo:rerun-if-changed={}", path.display());
            if let Ok(bytes) = fs::read(&path) {
                if !bytes.is_empty() {
                    fs::write(out_dir.join("dev-helper.bin"), &bytes)
                        .expect("failed to stage embedded dev helper");
                    let build_id =
                        format!("{}-{:016x}", env!("CARGO_PKG_VERSION"), fnv1a64(&bytes));
                    let source = format!(
                        "const EMBEDDED_HELPER: Option<HelperBlob> = Some(HelperBlob {{ bytes: include_bytes!(concat!(env!(\"OUT_DIR\"), \"/dev-helper.bin\")), build_id: \"{build_id}\" }});\n"
                    );
                    fs::write(&generated, source).expect("failed to generate dev helper blob");
                    return;
                }
            }
        }
    }
    fs::write(
        &generated,
        "const EMBEDDED_HELPER: Option<HelperBlob> = None;\n",
    )
    .expect("failed to generate empty dev helper blob");
}

fn main() {
    println!("cargo:rerun-if-changed=assets/icons/icon.ico");
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR is set by cargo"));
    let manifest_dir =
        PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR is set by cargo"));
    generate_dev_helper(&out_dir, &manifest_dir);
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut resource = winresource::WindowsResource::new();
    resource.set_icon("assets/icons/icon.ico");
    resource
        .compile()
        .expect("failed to embed Windows executable resources");
}
