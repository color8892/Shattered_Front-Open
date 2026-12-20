fn main() {
    // Win32 runs the event loop on the initial thread. Reserve virtual stack
    // space for the expanded simulation and render snapshots during startup.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc")
    {
        println!("cargo:rustc-link-arg-bin=voxel_client=/STACK:16777216");
    }
}
