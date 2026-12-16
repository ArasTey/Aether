//! Guards the Android entry points against losing `#[no_mangle]`.
//!
//! A missing attribute still compiles, links and loads; only the device throws
//! `UnsatisfiedLinkError` when the Kotlin side calls the function. Read the source so the
//! check runs on every desktop test run, where the Android module is not compiled.

use std::fs;

#[test]
fn every_jni_entry_point_has_no_mangle() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/src/android.rs");
    let source = fs::read_to_string(path).expect("android.rs should be readable");
    let lines: Vec<&str> = source.lines().collect();
    let mut entry_points = 0;

    for (index, line) in lines.iter().enumerate() {
        if !line.contains("extern \"system\" fn Java_") {
            continue;
        }
        entry_points += 1;
        let previous = index
            .checked_sub(1)
            .map(|before| lines[before].trim())
            .unwrap_or("");
        assert_eq!(
            previous,
            "#[no_mangle]",
            "{} must carry #[no_mangle]",
            line.trim()
        );
        assert!(
            line.trim_start().starts_with("pub extern \"system\" fn Java_"),
            "{} should be a public JNI entry point",
            line.trim()
        );
    }

    assert!(
        entry_points >= 4,
        "expected the AetherVpnNative entry points in android.rs, found {entry_points}"
    );
}
