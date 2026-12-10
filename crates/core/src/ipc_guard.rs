//! Guard for the IPC boundary: the webview and the backend only exchange small JSON documents.
//! **No video byte ever goes through the IPC** (media is read by the webview from an `asset://`
//! URL or from the addon's own URL), and a test audits the commands for that.

use serde::Serialize;

/// Hard cap on one IPC answer.
pub const MAX_IPC_PAYLOAD: usize = 1024 * 1024;

pub fn check_payload_size<T: Serialize>(value: &T) -> Result<(), String> {
    let n = serde_json::to_vec(value).map_err(|e| e.to_string())?.len();
    if n > MAX_IPC_PAYLOAD {
        return Err(format!("answer too large for the IPC ({n} bytes, limit {MAX_IPC_PAYLOAD})"));
    }
    Ok(())
}

/// Returns `value` if it is small enough to travel through the IPC.
pub fn guarded<T: Serialize>(value: T) -> Result<T, String> {
    check_payload_size(&value)?;
    Ok(value)
}
