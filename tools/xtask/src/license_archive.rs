use crate::util;
use anyhow::{Context, Result};
use flate2::write::DeflateEncoder;
use flate2::Compression;
use std::fs;
use std::io::Write;
use std::path::Path;

fn collect_license_files(root: &Path, relative: &str, paths: &mut Vec<String>) -> Result<()> {
    let directory = root.join(relative);
    for entry in
        fs::read_dir(&directory).with_context(|| format!("无法读取目录 {}", directory.display()))?
    {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let child = format!("{relative}/{name}");
        let file_type = entry.file_type()?;
        if file_type.is_dir() {
            collect_license_files(root, &child, paths)?;
        } else if file_type.is_file() {
            paths.push(child);
        }
    }
    Ok(())
}

fn set_u16(bytes: &mut [u8], offset: usize, value: u16) {
    bytes[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
}

fn set_u32(bytes: &mut [u8], offset: usize, value: u32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

pub fn write_license_archive(root: &Path, output: &Path) -> Result<()> {
    let mut paths: Vec<String> = vec!["LICENSE".to_string(), "THIRD_PARTY_NOTICES.md".to_string()];
    collect_license_files(root, "licenses", &mut paths)?;
    paths.sort();

    let mut local: Vec<u8> = Vec::new();
    let mut central: Vec<u8> = Vec::new();
    let mut offset: u32 = 0;

    for path in &paths {
        let bytes = util::read_file(&root.join(path))?;
        let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(&bytes)?;
        let compressed = encoder.finish()?;
        let name = path.as_bytes();
        let checksum = crc32fast::hash(&bytes);
        let compressed_len = u32::try_from(compressed.len()).context("许可证压缩包过大")?;
        let original_len = u32::try_from(bytes.len()).context("许可证文件过大")?;
        let name_len = u16::try_from(name.len()).context("许可证文件路径过长")?;

        let mut header = vec![0u8; 30];
        set_u32(&mut header, 0, 0x0403_4b50);
        set_u16(&mut header, 4, 20);
        set_u16(&mut header, 6, 0x800);
        set_u16(&mut header, 8, 8);
        set_u16(&mut header, 12, 33);
        set_u32(&mut header, 14, checksum);
        set_u32(&mut header, 18, compressed_len);
        set_u32(&mut header, 22, original_len);
        set_u16(&mut header, 26, name_len);
        local.extend_from_slice(&header);
        local.extend_from_slice(name);
        local.extend_from_slice(&compressed);

        let mut directory = vec![0u8; 46];
        set_u32(&mut directory, 0, 0x0201_4b50);
        set_u16(&mut directory, 4, 20);
        set_u16(&mut directory, 6, 20);
        set_u16(&mut directory, 8, 0x800);
        set_u16(&mut directory, 10, 8);
        set_u16(&mut directory, 14, 33);
        set_u32(&mut directory, 16, checksum);
        set_u32(&mut directory, 20, compressed_len);
        set_u32(&mut directory, 24, original_len);
        set_u16(&mut directory, 28, name_len);
        set_u32(&mut directory, 42, offset);
        central.extend_from_slice(&directory);
        central.extend_from_slice(name);

        offset = offset
            .checked_add(30 + name.len() as u32 + compressed_len)
            .context("许可证压缩包偏移溢出")?;
    }

    let count = u16::try_from(paths.len()).context("许可证文件数量过多")?;
    let central_len = u32::try_from(central.len()).context("许可证目录过大")?;
    let mut end = vec![0u8; 22];
    set_u32(&mut end, 0, 0x0605_4b50);
    set_u16(&mut end, 8, count);
    set_u16(&mut end, 10, count);
    set_u32(&mut end, 12, central_len);
    set_u32(&mut end, 16, offset);

    let mut archive = Vec::with_capacity(local.len() + central.len() + end.len());
    archive.extend_from_slice(&local);
    archive.extend_from_slice(&central);
    archive.extend_from_slice(&end);
    fs::write(output, archive).with_context(|| format!("无法写入 {}", output.display()))?;
    Ok(())
}
