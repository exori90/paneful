//! The browser starts this helper for the Paneful extension (native messaging) and
//! hands it the open windows and tabs on stdin. It saves them to
//! `%LOCALAPPDATA%\paneful\tabs\<browser>.json`, where Paneful reads them.
//!
//! A program of its own because the browser starts it with pipes for stdin and
//! stdout, which Windows refuses for paneful.exe (it asks for uiAccess).

use std::io::{Read, Write};
use std::path::PathBuf;

/// Browser messages are capped at 64 MiB; a tab list is far smaller.
const MAX: usize = 64 << 20;

fn main() {
    let mut stdin = std::io::stdin().lock();
    let mut stdout = std::io::stdout().lock();
    // The browser may send several messages before it closes the pipe.
    while let Some(message) = read_message(&mut stdin) {
        let reply = match save(&message) {
            Ok(()) => r#"{"ok":true}"#.to_string(),
            Err(e) => serde_json::json!({ "ok": false, "error": e }).to_string(),
        };
        if write_message(&mut stdout, reply.as_bytes()).is_err() {
            break;
        }
    }
}

fn read_message(r: &mut impl Read) -> Option<Vec<u8>> {
    let mut len = [0u8; 4];
    r.read_exact(&mut len).ok()?;
    let len = u32::from_ne_bytes(len) as usize;
    if len > MAX {
        return None;
    }
    let mut buf = vec![0u8; len];
    r.read_exact(&mut buf).ok()?;
    Some(buf)
}

fn write_message(w: &mut impl Write, body: &[u8]) -> std::io::Result<()> {
    w.write_all(&(body.len() as u32).to_ne_bytes())?;
    w.write_all(body)?;
    w.flush()
}

fn save(message: &[u8]) -> Result<(), String> {
    let value: serde_json::Value = serde_json::from_slice(message).map_err(|e| e.to_string())?;
    let browser = value.get("browser").and_then(|b| b.as_str()).unwrap_or_default();
    // A plain file name only: it becomes part of a path.
    if browser.is_empty() || !browser.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_') || browser.starts_with('.') {
        return Err("bad browser name".into());
    }
    let dir = tabs_dir().ok_or("no local app data folder")?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join(format!("{browser}.json"));
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, message).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| e.to_string())
}

fn tabs_dir() -> Option<PathBuf> {
    dirs::data_local_dir().map(|d| d.join("paneful").join("tabs"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_round_trip() {
        let mut out = Vec::new();
        write_message(&mut out, b"{\"a\":1}").unwrap();
        let mut input = std::io::Cursor::new(out);
        assert_eq!(read_message(&mut input).unwrap(), b"{\"a\":1}");
        assert!(read_message(&mut input).is_none());
    }
}
