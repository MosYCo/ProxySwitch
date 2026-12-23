use anyhow::{bail, Context, Result};
use flate2::read::DeflateDecoder;
use std::io::Read;

#[derive(Debug, Clone)]
struct CentralEntry {
    name: String,
    method: u16,
    compressed_size: u32,
    uncompressed_size: u32,
    local_header_offset: u32,
}

fn read_u16(bytes: &[u8], offset: usize) -> Result<u16> {
    let slice = bytes
        .get(offset..offset + 2)
        .context("ZIP: truncated 16-bit field")?;
    Ok(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_u32(bytes: &[u8], offset: usize) -> Result<u32> {
    let slice = bytes
        .get(offset..offset + 4)
        .context("ZIP: truncated 32-bit field")?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn find_eocd(bytes: &[u8]) -> Result<usize> {
    if bytes.len() < 22 {
        bail!("ZIP: End of Central Directory not found");
    }
    let maximum = bytes.len() - 22;
    let minimum = bytes.len().saturating_sub(65_557);
    for position in (minimum..=maximum).rev() {
        if read_u32(bytes, position)? == 0x0605_4b50 {
            return Ok(position);
        }
    }
    bail!("ZIP: End of Central Directory not found")
}

fn central_entries(bytes: &[u8]) -> Result<Vec<CentralEntry>> {
    let eocd = find_eocd(bytes)?;
    let directory_size = read_u32(bytes, eocd + 12)? as usize;
    let directory_offset = read_u32(bytes, eocd + 16)? as usize;
    let directory_end = directory_offset
        .checked_add(directory_size)
        .context("ZIP: Central Directory extends past archive end")?;
    if directory_end > bytes.len() {
        bail!("ZIP: Central Directory extends past archive end");
    }
    let mut position = directory_offset;
    let mut entries = Vec::new();
    while position < directory_end {
        if read_u32(bytes, position)? != 0x0201_4b50 {
            bail!("ZIP: bad Central Directory entry");
        }
        if position + 46 > bytes.len() {
            bail!("ZIP: truncated Central Directory entry");
        }
        let method = read_u16(bytes, position + 10)?;
        let compressed_size = read_u32(bytes, position + 20)?;
        let uncompressed_size = read_u32(bytes, position + 24)?;
        let name_length = read_u16(bytes, position + 28)? as usize;
        let extra_length = read_u16(bytes, position + 30)? as usize;
        let comment_length = read_u16(bytes, position + 32)? as usize;
        let local_header_offset = read_u32(bytes, position + 42)?;
        let name_start = position + 46;
        let name_end = name_start
            .checked_add(name_length)
            .context("ZIP: invalid entry name length")?;
        let name_bytes = bytes
            .get(name_start..name_end)
            .context("ZIP: truncated entry name")?;
        let name = String::from_utf8_lossy(name_bytes).into_owned();
        entries.push(CentralEntry {
            name,
            method,
            compressed_size,
            uncompressed_size,
            local_header_offset,
        });
        position = name_end
            .checked_add(extra_length)
            .and_then(|value| value.checked_add(comment_length))
            .context("ZIP: invalid Central Directory entry length")?;
    }
    Ok(entries)
}

fn entry_data(bytes: &[u8], entry: &CentralEntry) -> Result<Vec<u8>> {
    let local = entry.local_header_offset as usize;
    if local + 30 > bytes.len() {
        bail!("ZIP: truncated Local File Header");
    }
    if read_u32(bytes, local)? != 0x0403_4b50 {
        bail!("ZIP: bad Local File Header");
    }
    let local_method = read_u16(bytes, local + 8)?;
    if local_method != entry.method {
        bail!("ZIP: Local File Header and Central Directory compression methods differ");
    }
    let name_length = read_u16(bytes, local + 26)? as usize;
    let extra_length = read_u16(bytes, local + 28)? as usize;
    let data_offset = local
        .checked_add(30)
        .and_then(|value| value.checked_add(name_length))
        .and_then(|value| value.checked_add(extra_length))
        .context("ZIP: invalid Local File Header length")?;
    let data_end = data_offset
        .checked_add(entry.compressed_size as usize)
        .context("ZIP: compressed data extends past archive end")?;
    let compressed = bytes
        .get(data_offset..data_end)
        .context("ZIP: compressed data extends past archive end")?;

    match entry.method {
        0 => Ok(compressed.to_vec()),
        8 => {
            let mut decoder = DeflateDecoder::new(compressed);
            let mut inflated = Vec::new();
            decoder
                .read_to_end(&mut inflated)
                .context("ZIP: invalid deflated data")?;
            if inflated.len() != entry.uncompressed_size as usize {
                bail!("ZIP: extracted size mismatch for \"{}\"", entry.name);
            }
            Ok(inflated)
        }
        method => bail!("ZIP: unsupported compression method {method}"),
    }
}

pub fn extract_zip_entry(bytes: &[u8], target_name: &str) -> Result<Vec<u8>> {
    let entries = central_entries(bytes)?;
    let entry = entries
        .into_iter()
        .find(|entry| {
            entry.name == target_name
                || entry.name.ends_with(&format!("/{target_name}"))
                || entry.name.ends_with(&format!("\\{target_name}"))
        })
        .with_context(|| format!("ZIP: \"{target_name}\" not found in archive"))?;
    if entry.compressed_size == u32::MAX || entry.uncompressed_size == u32::MAX {
        bail!("ZIP: \"{}\" uses ZIP64, which is not supported", entry.name);
    }
    entry_data(bytes, &entry)
}

/// Return every regular file in a ZIP archive, sorted by name.
pub fn zip_entries(bytes: &[u8]) -> Result<Vec<(String, Vec<u8>)>> {
    let mut files = Vec::new();
    for entry in central_entries(bytes)? {
        if entry.name.ends_with('/') {
            continue;
        }
        if entry.compressed_size == u32::MAX || entry.uncompressed_size == u32::MAX {
            bail!("ZIP: \"{}\" uses ZIP64, which is not supported", entry.name);
        }
        let data = entry_data(bytes, &entry)?;
        files.push((entry.name.clone(), data));
    }
    files.sort_by(|left, right| left.0.cmp(&right.0));
    Ok(files)
}
