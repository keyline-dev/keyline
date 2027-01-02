//! The license text is the official one, and the plugin carries it.

// Test support: a panic is how a test reports failure.
#![allow(clippy::unwrap_used)]

use std::fs;

use keyline_mcp::store::sha256_hex;

fn read(path: &str) -> String {
    let path = format!("{}/{path}", env!("CARGO_MANIFEST_DIR"));
    // A Windows checkout may end its lines with \r\n.
    fs::read_to_string(path).unwrap().replace("\r\n", "\n")
}

/// The hash is of `https://polyformproject.org/licenses/shield/1.0.0.txt`.
#[test]
fn polyform_text_is_word_for_word() {
    assert_eq!(
        sha256_hex(read("LICENSE-SHIELD.md").as_bytes()),
        "67530f8e9adfcc5d2e9d72b804500cebb7472ff84c34a6729a80a2a9be901ee6"
    );
}

/// The plugin is installed from its own folder, so it holds copies.
#[test]
fn the_plugin_holds_the_same_license_files() {
    for file in ["LICENSE.md", "LICENSE-SHIELD.md"] {
        assert_eq!(read(file), read(&format!("plugin/{file}")), "{file}");
    }
}
