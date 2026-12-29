// The distributed backend and native companion must select the same policy.
// Debug builds retain the full research model unless testing the release path.
fn main() {
    println!("cargo:rustc-check-cfg=cfg(fleetworks_distilled)");
    println!("cargo:rerun-if-env-changed=FLEETWORKS_TEST_DISTILLED");
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("PROFILE").as_deref() == Ok("release")
        || std::env::var("FLEETWORKS_TEST_DISTILLED").as_deref() == Ok("1")
    {
        println!("cargo:rustc-cfg=fleetworks_distilled");
    }
}
