//! File services. Writes keep a shadow copy of the previous
//! content (A5: every agent-modified file is restorable), stored
//! content-addressed by timestamp under the device data dir.

use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

pub async fn read_file(path: &str) -> Result<String> {
    let bytes = tokio::fs::read(path)
        .await
        .with_context(|| format!("read {path}"))?;
    decode_text(&bytes).with_context(|| format!("read {path}"))
}

/// Decode file bytes as text. UTF-8 passes through unchanged.
/// UTF-16LE / UTF-16BE are detected by BOM, or by the null-byte
/// pattern when no BOM is present (PowerShell's Out-File writes
/// UTF-16LE with a BOM, but not every producer does), and decoded
/// to UTF-8 text. Anything else is an error that names the reason
/// instead of the old bare "read <path>" failure (B1).
pub fn decode_text(bytes: &[u8]) -> Result<String> {
    if bytes.starts_with(&[0xFF, 0xFE]) {
        return decode_utf16(&bytes[2..], true, "UTF-16LE");
    }
    if bytes.starts_with(&[0xFE, 0xFF]) {
        return decode_utf16(&bytes[2..], false, "UTF-16BE");
    }
    // NUL bytes never appear in real UTF-8 text, but UTF-16LE
    // ASCII text is full of them AND is itself valid UTF-8 byte
    // by byte, so content containing NULs must try the UTF-16
    // null-byte pattern BEFORE the UTF-8 accept below. In
    // UTF-16LE text the high byte of each ASCII-heavy unit is 0
    // (nulls at odd offsets); in UTF-16BE, at even offsets.
    if !bytes.contains(&0) {
        if let Ok(s) = std::str::from_utf8(bytes) {
            return Ok(s.to_string());
        }
    }
    if bytes.len() >= 4 && bytes.len() % 2 == 0 {
        let pairs = bytes.len() / 2;
        let odd_nulls = (0..pairs).filter(|&i| bytes[2 * i + 1] == 0).count();
        let even_nulls = (0..pairs).filter(|&i| bytes[2 * i] == 0).count();
        if odd_nulls * 3 > pairs && even_nulls == 0 {
            return decode_utf16(bytes, true, "UTF-16LE (no BOM)");
        }
        if even_nulls * 3 > pairs && odd_nulls == 0 {
            return decode_utf16(bytes, false, "UTF-16BE (no BOM)");
        }
    }
    // Last resort: valid UTF-8 that merely contains a stray NUL
    // and matches neither UTF-16 pattern keeps the old behavior.
    if let Ok(s) = std::str::from_utf8(bytes) {
        return Ok(s.to_string());
    }
    anyhow::bail!(
        "file is not valid UTF-8 text and does not look like UTF-16 \
         (first bytes {:02x?}); treating it as binary and refusing to decode",
        &bytes[..bytes.len().min(8)]
    )
}

fn decode_utf16(bytes: &[u8], little_endian: bool, label: &str) -> Result<String> {
    if bytes.len() % 2 != 0 {
        anyhow::bail!("{label} content has an odd byte count ({})", bytes.len());
    }
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|c| {
            if little_endian {
                u16::from_le_bytes([c[0], c[1]])
            } else {
                u16::from_be_bytes([c[0], c[1]])
            }
        })
        .collect();
    // A stray BOM unit can survive when the caller sliced by a
    // different BOM; drop one leading U+FEFF.
    let units: &[u16] = match units.first() {
        Some(0xFEFF) => &units[1..],
        _ => &units,
    };
    String::from_utf16(units)
        .map_err(|_| anyhow::anyhow!("{label} content contains unpaired surrogates"))
}

pub async fn write_file(data_dir: &Path, path: &str, content: &str) -> Result<Option<String>> {
    let target = PathBuf::from(path);
    let mut shadow: Option<String> = None;
    if target.exists() {
        let prev = tokio::fs::read(&target).await?;
        let shadow_dir = data_dir.join("shadow");
        tokio::fs::create_dir_all(&shadow_dir).await?;
        let name = path.replace(['/', '\\', ':'], "_");
        let dest = shadow_dir.join(format!("{}-{}", crate::now_ms(), name));
        tokio::fs::write(&dest, &prev).await?;
        shadow = Some(dest.to_string_lossy().to_string());
    }
    if let Some(parent) = target.parent() {
        if !parent.as_os_str().is_empty() {
            tokio::fs::create_dir_all(parent).await?;
        }
    }
    tokio::fs::write(&target, content)
        .await
        .with_context(|| format!("write {path}"))?;
    Ok(shadow)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utf16_bytes(text: &str, little_endian: bool, bom: bool) -> Vec<u8> {
        let mut out = Vec::new();
        if bom {
            out.extend_from_slice(if little_endian { &[0xFF, 0xFE] } else { &[0xFE, 0xFF] });
        }
        for u in text.encode_utf16() {
            out.extend_from_slice(&if little_endian { u.to_le_bytes() } else { u.to_be_bytes() });
        }
        out
    }

    #[tokio::test]
    async fn read_file_decodes_utf16le_be_and_utf8_identically() {
        let text = "install_status: OK\nAngelo.exe present (café) ✓\n";
        let dir = std::env::temp_dir().join(format!("muse-b1-{}", crate::now_ms()));
        tokio::fs::create_dir_all(&dir).await.unwrap();
        let cases: [(&str, Vec<u8>); 5] = [
            ("utf8.txt", text.as_bytes().to_vec()),
            ("utf16le-bom.txt", utf16_bytes(text, true, true)),
            ("utf16be-bom.txt", utf16_bytes(text, false, true)),
            ("utf16le-nobom.txt", utf16_bytes(text, true, false)),
            ("utf16be-nobom.txt", utf16_bytes(text, false, false)),
        ];
        for (name, bytes) in &cases {
            let p = dir.join(name);
            tokio::fs::write(&p, bytes).await.unwrap();
            let got = read_file(p.to_str().unwrap()).await.unwrap();
            assert_eq!(got, text, "case {name} must read back byte-identical as text");
        }
        // Trap case: UTF-16LE text whose bytes are ALL < 0x80 is
        // itself valid UTF-8 byte by byte; it must still decode
        // as UTF-16, not pass through with embedded NULs.
        let trap = "plain ascii status: OK \u{2713}\n";
        let p = dir.join("utf16le-trap.txt");
        tokio::fs::write(&p, utf16_bytes(trap, true, false)).await.unwrap();
        let got = read_file(p.to_str().unwrap()).await.unwrap();
        assert_eq!(got, trap, "all-ASCII-byte UTF-16LE must decode as UTF-16");
        let _ = tokio::fs::remove_dir_all(&dir).await;
    }

    #[tokio::test]
    async fn read_file_binary_error_names_the_reason() {
        let dir = std::env::temp_dir().join(format!("muse-b1-bin-{}", crate::now_ms()));
        tokio::fs::create_dir_all(&dir).await.unwrap();
        let p = dir.join("blob.bin");
        tokio::fs::write(&p, [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0xFF, 0x10, 0x80])
            .await
            .unwrap();
        let err = read_file(p.to_str().unwrap()).await.unwrap_err();
        let msg = format!("{err:#}");
        assert!(msg.contains("not valid UTF-8"), "error must name the reason: {msg}");
        let _ = tokio::fs::remove_dir_all(&dir).await;
    }
}

pub async fn list_dir(path: &str) -> Result<Vec<String>> {
    let mut rd = tokio::fs::read_dir(path)
        .await
        .with_context(|| format!("list {path}"))?;
    let mut out = Vec::new();
    while let Some(entry) = rd.next_entry().await? {
        let mut name = entry.file_name().to_string_lossy().to_string();
        if entry.file_type().await.map(|t| t.is_dir()).unwrap_or(false) {
            name.push('/');
        }
        out.push(name);
    }
    out.sort();
    Ok(out)
}
