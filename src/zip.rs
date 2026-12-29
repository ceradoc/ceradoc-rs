//! Minimal ZIP container reader/writer for the ODT and DOCX package
//! formats (the OPC ZIP container).
//!
//! Reader: walks the central directory and inflates stored (0) or
//! raw-deflate (8) entries in memory — the same subset the Ruby ODT
//! `Ceradoc::Odt::Package` reads. Writer: deterministic (fixed DOS
//! timestamp, deflated entries) so a serialized DOCX is reproducible
//! byte for byte.

use std::io::{Read, Write};

use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use flate2::{Compression, Crc};

const EOCD_SIGNATURE: &[u8; 4] = b"PK\x05\x06";
const CD_SIGNATURE: &[u8; 4] = b"PK\x01\x02";
const LOCAL_SIGNATURE: &[u8; 4] = b"PK\x03\x04";

/// A ZIP container failure. `Encrypted` mirrors the Ruby
/// `Package::PasswordError`; `Format` mirrors `Package::FormatError`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ZipError {
    Encrypted(String),
    Format(String),
}

impl std::fmt::Display for ZipError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ZipError::Encrypted(message) | ZipError::Format(message) => f.write_str(message),
        }
    }
}

#[derive(Debug, Clone)]
struct Entry {
    name: String,
    compression: u16,
    compressed_size: usize,
    offset: usize,
    flags: u16,
}

/// The parsed entries of a ZIP container (central directory only).
#[derive(Debug, Clone)]
pub struct Archive<'a> {
    bytes: &'a [u8],
    entries: Vec<Entry>,
}

fn le_u16(bytes: &[u8], at: usize) -> Option<u16> {
    let slice = bytes.get(at..at + 2)?;
    Some(u16::from_le_bytes([slice[0], slice[1]]))
}

fn le_u32(bytes: &[u8], at: usize) -> Option<u32> {
    let slice = bytes.get(at..at + 4)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn find_eocd(bytes: &[u8]) -> Option<usize> {
    if bytes.len() < 4 {
        return None;
    }
    (0..=bytes.len() - 4)
        .rev()
        .find(|&i| &bytes[i..i + 4] == EOCD_SIGNATURE)
}

impl<'a> Archive<'a> {
    /// Read the central directory of `bytes`.
    pub fn new(bytes: &'a [u8]) -> Result<Archive<'a>, ZipError> {
        let format = |message: String| ZipError::Format(message);
        let eocd = find_eocd(bytes)
            .ok_or_else(|| format("missing ZIP end-of-central-directory record".into()))?;
        let total_entries = le_u16(bytes, eocd + 10)
            .ok_or_else(|| format("truncated ZIP end-of-central-directory record".into()))?
            as usize;
        let cd_offset = le_u32(bytes, eocd + 16)
            .ok_or_else(|| format("truncated ZIP end-of-central-directory record".into()))?
            as usize;
        let mut entries = Vec::with_capacity(total_entries);
        let mut cursor = cd_offset;
        for _ in 0..total_entries {
            if bytes.get(cursor..cursor + 4) != Some(CD_SIGNATURE.as_slice()) {
                return Err(format("truncated ZIP central directory".into()));
            }
            let fields = bytes
                .get(cursor..cursor + 46)
                .ok_or_else(|| format("truncated ZIP central directory".into()))?;
            let flags = le_u16(fields, 8).unwrap_or(0);
            let compression = le_u16(fields, 10).unwrap_or(0);
            let compressed_size = le_u32(fields, 20).unwrap_or(0) as usize;
            let name_len = le_u16(fields, 28).unwrap_or(0) as usize;
            let extra_len = le_u16(fields, 30).unwrap_or(0) as usize;
            let comment_len = le_u16(fields, 32).unwrap_or(0) as usize;
            let offset = le_u32(fields, 42).unwrap_or(0) as usize;
            let name_bytes = bytes
                .get(cursor + 46..cursor + 46 + name_len)
                .ok_or_else(|| format("truncated ZIP central directory".into()))?;
            let name = String::from_utf8_lossy(name_bytes).into_owned();
            entries.push(Entry {
                name,
                compression,
                compressed_size,
                offset,
                flags,
            });
            cursor += 46 + name_len + extra_len + comment_len;
        }
        Ok(Archive { bytes, entries })
    }

    /// Whether any entry carries the general-purpose encryption bit.
    pub fn encrypted(&self) -> bool {
        self.entries.iter().any(|e| e.flags & 1 == 1)
    }

    fn entry(&self, name: &str) -> Option<&Entry> {
        let stripped = name.strip_prefix('/').unwrap_or(name);
        self.entries
            .iter()
            .find(|e| e.name == name || e.name == stripped)
    }

    /// Read and inflate the named entry; `Ok(None)` when the package
    /// does not carry it.
    pub fn read(&self, name: &str) -> Result<Option<Vec<u8>>, ZipError> {
        let Some(entry) = self.entry(name) else {
            return Ok(None);
        };
        if entry.flags & 1 == 1 {
            return Err(ZipError::Encrypted("encrypted ZIP entry".into()));
        }
        let data = self.entry_bytes(entry)?;
        match entry.compression {
            0 => Ok(Some(data.to_vec())),
            8 => {
                let mut out = Vec::new();
                DeflateDecoder::new(data)
                    .read_to_end(&mut out)
                    .map_err(|e| {
                        ZipError::Format(format!("corrupt ZIP entry {name}: {e}"))
                    })?;
                Ok(Some(out))
            }
            other => Err(ZipError::Format(format!(
                "unsupported ZIP compression method {other}"
            ))),
        }
    }

    fn entry_bytes(&self, entry: &Entry) -> Result<&'a [u8], ZipError> {
        if self.bytes.get(entry.offset..entry.offset + 4) != Some(LOCAL_SIGNATURE.as_slice()) {
            return Err(ZipError::Format(format!(
                "bad local header for {}",
                entry.name
            )));
        }
        let header = self
            .bytes
            .get(entry.offset..entry.offset + 30)
            .ok_or_else(|| ZipError::Format(format!("bad local header for {}", entry.name)))?;
        let name_len = le_u16(header, 26).unwrap_or(0) as usize;
        let extra_len = le_u16(header, 28).unwrap_or(0) as usize;
        let start = entry.offset + 30 + name_len + extra_len;
        self.bytes
            .get(start..start + entry.compressed_size)
            .ok_or_else(|| {
                ZipError::Format(format!("truncated ZIP entry {}", entry.name))
            })
    }
}

/// Write a deterministic ZIP archive: the fixed DOS epoch timestamp
/// (1980-01-01), UTF-8 names, deflated entries.
pub fn write_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    const DOS_TIME: u16 = 0;
    const DOS_DATE: u16 = 0x0021; // 1980-01-01
    const FLAGS: u16 = 0x0800; // UTF-8 names

    let mut out: Vec<u8> = Vec::new();
    let mut central: Vec<(Vec<u8>, u32, usize, usize, usize)> = Vec::new();

    for (name, data) in entries {
        let name_bytes = name.as_bytes().to_vec();
        let mut crc = Crc::new();
        crc.update(data);
        let checksum = crc.sum();
        let mut encoder = DeflateEncoder::new(Vec::new(), Compression::new(6));
        let _ = encoder.write_all(data);
        let compressed = encoder.finish().unwrap_or_default();
        let offset = out.len();

        out.extend_from_slice(LOCAL_SIGNATURE);
        out.extend_from_slice(&20u16.to_le_bytes()); // version needed
        out.extend_from_slice(&FLAGS.to_le_bytes());
        out.extend_from_slice(&8u16.to_le_bytes()); // deflate
        out.extend_from_slice(&DOS_TIME.to_le_bytes());
        out.extend_from_slice(&DOS_DATE.to_le_bytes());
        out.extend_from_slice(&checksum.to_le_bytes());
        out.extend_from_slice(&(compressed.len() as u32).to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // extra len
        out.extend_from_slice(&name_bytes);
        out.extend_from_slice(&compressed);

        central.push((
            name_bytes,
            checksum,
            compressed.len(),
            data.len(),
            offset,
        ));
    }

    let cd_start = out.len();
    for (name_bytes, checksum, csize, usize_, offset) in &central {
        out.extend_from_slice(CD_SIGNATURE);
        out.extend_from_slice(&20u16.to_le_bytes()); // version made by
        out.extend_from_slice(&20u16.to_le_bytes()); // version needed
        out.extend_from_slice(&FLAGS.to_le_bytes());
        out.extend_from_slice(&8u16.to_le_bytes());
        out.extend_from_slice(&DOS_TIME.to_le_bytes());
        out.extend_from_slice(&DOS_DATE.to_le_bytes());
        out.extend_from_slice(&checksum.to_le_bytes());
        out.extend_from_slice(&(*csize as u32).to_le_bytes());
        out.extend_from_slice(&(*usize_ as u32).to_le_bytes());
        out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // extra
        out.extend_from_slice(&0u16.to_le_bytes()); // comment
        out.extend_from_slice(&0u16.to_le_bytes()); // disk start
        out.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
        out.extend_from_slice(&0u32.to_le_bytes()); // external attrs
        out.extend_from_slice(&(*offset as u32).to_le_bytes());
        out.extend_from_slice(name_bytes);
    }
    let cd_size = out.len() - cd_start;

    out.extend_from_slice(EOCD_SIGNATURE);
    out.extend_from_slice(&0u16.to_le_bytes()); // disk
    out.extend_from_slice(&0u16.to_le_bytes()); // cd disk
    out.extend_from_slice(&(central.len() as u16).to_le_bytes());
    out.extend_from_slice(&(central.len() as u16).to_le_bytes());
    out.extend_from_slice(&(cd_size as u32).to_le_bytes());
    out.extend_from_slice(&(cd_start as u32).to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // comment len
    out
}
