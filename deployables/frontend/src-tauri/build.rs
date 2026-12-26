fn main() {
    set_api_url();
    tauri_build::build()
}

/// Bakes `AIME_API_URL` into the app, from the environment or from deployables/frontend/.env
fn set_api_url() {
    const ENV_FILE: &str = "../.env";
    const KEY: &str = "AIME_API_URL";

    println!("cargo:rerun-if-env-changed={KEY}");
    // a missing file would count as changed on every build
    if std::path::Path::new(ENV_FILE).exists() {
        println!("cargo:rerun-if-changed={ENV_FILE}");
    }

    let from_file = || {
        dotenvy::from_path_iter(ENV_FILE)
            .ok()?
            .flatten()
            .find_map(|(key, value)| (key == KEY).then_some(value))
    };
    match std::env::var(KEY).ok().or_else(from_file) {
        Some(url) if !url.is_empty() => println!("cargo:rustc-env={KEY}={url}"),
        _ if std::env::var("PROFILE").as_deref() == Ok("release") => {
            println!("cargo:warning={KEY} is not set, this build talks to http://localhost:8080")
        }
        _ => {}
    }
}
