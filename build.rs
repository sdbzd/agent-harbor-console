#[path = "src/build_identity.rs"]
mod identity;

fn main() {
    for key in ["HARBOR_BUILD_TAG", "GITHUB_ACTIONS", "GITHUB_REF_TYPE", "GITHUB_REF_NAME", "GITHUB_RUN_ID", "GITHUB_RUN_ATTEMPT", "GITHUB_SHA"] {
        println!("cargo:rerun-if-env-changed={key}");
    }
    let read = |key| std::env::var(key).ok();
    let package = std::env::var("CARGO_PKG_VERSION").expect("Cargo version");
    let explicit = read("HARBOR_BUILD_TAG");
    let ref_type = read("GITHUB_REF_TYPE");
    let ref_name = read("GITHUB_REF_NAME");
    let run = read("GITHUB_RUN_ID");
    let attempt = read("GITHUB_RUN_ATTEMPT");
    let sha = read("GITHUB_SHA");
    let ci = read("GITHUB_ACTIONS").as_deref() == Some("true");
    let (label, sha) = identity::resolve(&package, explicit.as_deref(), (ref_type.as_deref(), ref_name.as_deref()), ci.then_some((run.as_deref(), attempt.as_deref())), sha.as_deref())
        .unwrap_or_else(|e| panic!("invalid Console build identity: {e}"));
    println!("cargo:rustc-env=HARBOR_CONSOLE_BUILD_VERSION={label}");
    println!("cargo:rustc-env=HARBOR_CONSOLE_BUILD_SHA={sha}");
}
