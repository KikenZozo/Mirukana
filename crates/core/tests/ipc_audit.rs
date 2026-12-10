//! CA7 — no IPC command may return raw bytes, and none may take/return a `Vec<u8>`/`Bytes`.
//! The audit reads the source of the Tauri commands and fails on any byte-buffer in a signature.

use std::path::PathBuf;

fn commands_source() -> String {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../app-tauri/src/commands.rs");
    std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("cannot read {}: {e}", p.display()))
}

/// Signatures of every `#[tauri::command]` function.
fn command_signatures(src: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = src;
    while let Some(i) = rest.find("#[tauri::command]") {
        rest = &rest[i + "#[tauri::command]".len()..];
        let end = rest.find('{').expect("command without body");
        out.push(rest[..end].to_string());
    }
    out
}

#[test]
fn there_are_commands_to_audit() {
    assert!(command_signatures(&commands_source()).len() >= 4, "the shell exposes `invoke` plus the native-only commands");
}

#[test]
fn no_command_exposes_a_byte_buffer() {
    // the shell's signatures and the whole command layer
    let layer = std::fs::read_to_string(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../commands/src/lib.rs")).unwrap();
    for forbidden in ["Vec<u8>", "tauri::ipc::Response", "InvokeResponseBody"] {
        assert!(!layer.contains(forbidden), "the command layer must not return `{forbidden}`");
    }
    assert!(layer.contains("MAX_IPC_PAYLOAD"), "the command layer enforces the 1 MiB answer limit");
    for sig in command_signatures(&commands_source()) {
        for forbidden in ["Vec<u8>", "Bytes", "&[u8]", "tauri::ipc::Response", "InvokeResponseBody"] {
            assert!(!sig.contains(forbidden), "command signature exposes `{forbidden}`:\n{sig}");
        }
    }
}

#[test]
fn every_command_answers_through_the_size_guard_or_nothing() {
    // All commands return `Res` (= Result<serde_json::Value, String>): small JSON, never a stream.
    for sig in command_signatures(&commands_source()) {
        assert!(sig.contains("-> Res"), "command must return `Res`:\n{sig}");
    }
}
