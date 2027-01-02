//! The license texts are the official ones, and the plugin carries them all.

// Test support: a panic is how a test reports failure.
#![allow(clippy::unwrap_used)]

use std::fs;

use keyline_mcp::store::sha256_hex;

fn read(path: &str) -> String {
    let path = format!("{}/{path}", env!("CARGO_MANIFEST_DIR"));
    // A Windows checkout may end its lines with \r\n.
    fs::read_to_string(path).unwrap().replace("\r\n", "\n")
}

/// The hashes are of `https://polyformproject.org/licenses/…/1.0.0.txt`.
#[test]
fn polyform_texts_are_word_for_word() {
    assert_eq!(
        sha256_hex(read("LICENSE-NONCOMMERCIAL.md").as_bytes()),
        "ffcca38841adb694b6f380647e15f17c446a4d1656fed51a1e2041d064c94cc8"
    );
    assert_eq!(
        sha256_hex(read("LICENSE-FREE-TRIAL.md").as_bytes()),
        "e32379b14bb013715dfad6f65f9c0d2515c5af63137ad2728b8aed1afb698df6"
    );
}

/// The plugin is installed from its own folder, so it holds copies.
#[test]
fn the_plugin_holds_the_same_license_files() {
    for file in [
        "LICENSE.md",
        "LICENSE-NONCOMMERCIAL.md",
        "LICENSE-FREE-TRIAL.md",
    ] {
        assert_eq!(read(file), read(&format!("plugin/{file}")), "{file}");
    }
}
