use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

pub const ENOCMP_MAGIC: &[u8; 8] = b"ENOCMP01";
pub const ENOCMP_TRAILER_LEN: u64 = 28; // 8 (magic) + 8 (offset) + 8 (len) + 4 (crc32)

pub const COMPRESSION_NONE: u8 = 0;
pub const COMPRESSION_LZ4: u8 = 1;
pub const COMPRESSION_DEFLATE: u8 = 2;

pub const ENTRY_KIND_CODE: u8 = 0;
pub const ENTRY_KIND_CONFIG: u8 = 1;
pub const ENTRY_KIND_ASSET: u8 = 2;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct VfsEntry {
    pub virtual_path: String,
    pub offset: u64,
    pub compressed_size: u64,
    pub raw_size: u64,
    pub compression: u8,
    pub mime_type: String,
    pub hash_sha256: String,
    pub kind: u8,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct VfsManifest {
    pub version: u32,
    pub entry_point: String,
    pub entries: Vec<VfsEntry>,
}

#[derive(Debug)]
pub struct EnoVfs {
    archive_path: PathBuf,
    vfs_offset: u64,
    manifest: VfsManifest,
    by_path: HashMap<String, usize>,
}

static GLOBAL_VFS: OnceLock<Arc<EnoVfs>> = OnceLock::new();

pub fn init_global_vfs(vfs: Arc<EnoVfs>) -> Result<(), Arc<EnoVfs>> {
    GLOBAL_VFS.set(vfs)
}

pub fn global_vfs() -> Option<&'static Arc<EnoVfs>> {
    GLOBAL_VFS.get()
}

pub fn is_vfs_boot() -> bool {
    GLOBAL_VFS.get().is_some()
}

pub fn normalize_vfs_path(path: &str) -> String {
    let stripped = path.strip_prefix("eno-vfs://").unwrap_or(path);
    let binding = stripped.replace('\\', "/");
    let mut parts: Vec<&str> = Vec::new();
    for seg in binding.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    format!("/{}", parts.join("/"))
}

impl EnoVfs {
    pub fn try_from_current_exe() -> io::Result<Option<Arc<Self>>> {
        let exe = std::env::current_exe()?;
        Self::try_from_file(&exe)
    }

    pub fn try_from_file(path: &Path) -> io::Result<Option<Arc<Self>>> {
        let mut f = File::open(path)?;
        let total_len = f.metadata()?.len();
        if total_len < ENOCMP_TRAILER_LEN {
            return Ok(None);
        }

        f.seek(SeekFrom::End(-(ENOCMP_TRAILER_LEN as i64)))?;
        let mut trailer = [0u8; 28];
        f.read_exact(&mut trailer)?;

        if &trailer[0..8] != ENOCMP_MAGIC {
            return Ok(None);
        }

        let vfs_offset = u64::from_le_bytes(trailer[8..16].try_into().unwrap());
        let vfs_len = u64::from_le_bytes(trailer[16..24].try_into().unwrap());
        let expected_crc = u32::from_le_bytes(trailer[24..28].try_into().unwrap());

        if vfs_offset
            .checked_add(vfs_len)
            .and_then(|end| end.checked_add(ENOCMP_TRAILER_LEN))
            != Some(total_len)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "ENOCMP01 trailer bounds mismatch",
            ));
        }
        if vfs_len < 8 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "ENOCMP01 payload too small",
            ));
        }

        // Verify CRC32 over the entire VFS payload in 64 KiB chunks.
        f.seek(SeekFrom::Start(vfs_offset))?;
        let mut hasher = crc32fast::Hasher::new();
        let mut remaining = vfs_len;
        let mut buf = [0u8; 65536];
        while remaining > 0 {
            let to_read = remaining.min(buf.len() as u64) as usize;
            f.read_exact(&mut buf[..to_read])?;
            hasher.update(&buf[..to_read]);
            remaining -= to_read as u64;
        }
        let actual_crc = hasher.finalize();
        if actual_crc != expected_crc {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("ENOCMP01 CRC32 mismatch: expected {expected_crc:#x}, got {actual_crc:#x}"),
            ));
        }

        // Read trailing 8-byte manifest length at end of VFS payload.
        let len_pos = vfs_offset
            .checked_add(vfs_len - 8)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "ENOCMP01 offset overflow"))?;
        f.seek(SeekFrom::Start(len_pos))?;
        let mut len_buf = [0u8; 8];
        f.read_exact(&mut len_buf)?;
        let manifest_len = u64::from_le_bytes(len_buf);
        if manifest_len.checked_add(8).is_none_or(|total| total > vfs_len) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "ENOCMP01 manifest length out of bounds",
            ));
        }

        let manifest_offset = vfs_offset + (vfs_len - 8 - manifest_len);
        f.seek(SeekFrom::Start(manifest_offset))?;
        let mut manifest_bytes = vec![0u8; manifest_len as usize];
        f.read_exact(&mut manifest_bytes)?;

        let manifest: VfsManifest = serde_json::from_slice(&manifest_bytes).map_err(|e| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("Invalid ENOCMP01 manifest: {e}"),
            )
        })?;

        let mut by_path = HashMap::with_capacity(manifest.entries.len());
        for (idx, entry) in manifest.entries.iter().enumerate() {
            by_path.insert(normalize_vfs_path(&entry.virtual_path), idx);
        }

        Ok(Some(Arc::new(Self {
            archive_path: path.to_path_buf(),
            vfs_offset,
            manifest,
            by_path,
        })))
    }

    pub fn entry_point(&self) -> &str {
        &self.manifest.entry_point
    }

    pub fn entries(&self) -> &[VfsEntry] {
        &self.manifest.entries
    }

    pub fn get_entry(&self, virtual_path: &str) -> Option<&VfsEntry> {
        let norm = normalize_vfs_path(virtual_path);
        self.by_path.get(&norm).map(|&idx| &self.manifest.entries[idx])
    }

    pub fn exists(&self, virtual_path: &str) -> bool {
        self.get_entry(virtual_path).is_some()
    }

    pub fn read_bytes(&self, virtual_path: &str) -> io::Result<Vec<u8>> {
        let entry = self.get_entry(virtual_path).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!("Embedded VFS entry not found: {virtual_path}"),
            )
        })?;

        let entry_pos = self
            .vfs_offset
            .checked_add(entry.offset)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "ENOCMP01 entry offset overflow"))?;
        let mut f = File::open(&self.archive_path)?;
        f.seek(SeekFrom::Start(entry_pos))?;
        let mut compressed = vec![0u8; entry.compressed_size as usize];
        f.read_exact(&mut compressed)?;

        match entry.compression {
            COMPRESSION_NONE => Ok(compressed),
            COMPRESSION_LZ4 => lz4_flex::decompress(&compressed, entry.raw_size as usize)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("LZ4 decompress: {e}"))),
            COMPRESSION_DEFLATE => {
                let dec = flate2::read::DeflateDecoder::new(&compressed[..]);
                let limit = entry.raw_size.saturating_add(1);
                let mut out = Vec::with_capacity(entry.raw_size.min(16 * 1024 * 1024) as usize);
                dec.take(limit).read_to_end(&mut out)?;
                if out.len() as u64 > entry.raw_size {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "ENOCMP01 deflate output exceeded declared raw_size",
                    ));
                }
                Ok(out)
            }
            other => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("Unsupported VFS compression kind: {other}"),
            )),
        }
    }

    pub fn read_slice(&self, virtual_path: &str, start: u64, end: u64) -> io::Result<Vec<u8>> {
        let entry = self.get_entry(virtual_path).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!("Embedded VFS entry not found: {virtual_path}"),
            )
        })?;
        let clamped_start = start.min(entry.raw_size);
        let clamped_end = end.min(entry.raw_size).max(clamped_start);
        let len = (clamped_end - clamped_start) as usize;
        if len == 0 {
            return Ok(Vec::new());
        }

        // Fast path for uncompressed media: seek & read exact byte range without loading whole file.
        if entry.compression == COMPRESSION_NONE {
            let mut f = File::open(&self.archive_path)?;
            f.seek(SeekFrom::Start(self.vfs_offset + entry.offset + clamped_start))?;
            let mut out = vec![0u8; len];
            f.read_exact(&mut out)?;
            return Ok(out);
        }

        let full = self.read_bytes(virtual_path)?;
        Ok(full[clamped_start as usize..clamped_end as usize].to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn roundtrip_vfs_trailer_and_lz4_entry() {
        let tmp = std::env::temp_dir().join(format!("eno_vfs_test_{}.bin", std::process::id()));
        let mut out = File::create(&tmp).unwrap();
        // Fake stub prefix
        out.write_all(b"ELF_STUB_PREFIX_1234").unwrap();
        let vfs_offset = out.stream_position().unwrap();

        let raw_text = b"export const hello = 'world';\n".repeat(10);
        let compressed = lz4_flex::compress(&raw_text);
        let media = vec![0x89, b'P', b'N', b'G', 1, 2, 3, 4];

        let mut payload = Vec::new();
        let entry0_off = payload.len() as u64;
        payload.extend_from_slice(&compressed);
        let entry1_off = payload.len() as u64;
        payload.extend_from_slice(&media);

        let manifest = VfsManifest {
            version: 1,
            entry_point: "/main.js".into(),
            entries: vec![
                VfsEntry {
                    virtual_path: "/main.js".into(),
                    offset: entry0_off,
                    compressed_size: compressed.len() as u64,
                    raw_size: raw_text.len() as u64,
                    compression: COMPRESSION_LZ4,
                    mime_type: "application/javascript".into(),
                    hash_sha256: "abc".into(),
                    kind: ENTRY_KIND_CODE,
                },
                VfsEntry {
                    virtual_path: "/logo.png".into(),
                    offset: entry1_off,
                    compressed_size: media.len() as u64,
                    raw_size: media.len() as u64,
                    compression: COMPRESSION_NONE,
                    mime_type: "image/png".into(),
                    hash_sha256: "def".into(),
                    kind: ENTRY_KIND_ASSET,
                },
            ],
        };
        let manifest_bytes = serde_json::to_vec(&manifest).unwrap();
        payload.extend_from_slice(&manifest_bytes);
        payload.extend_from_slice(&(manifest_bytes.len() as u64).to_le_bytes());

        let mut hasher = crc32fast::Hasher::new();
        hasher.update(&payload);
        let crc = hasher.finalize();

        out.write_all(&payload).unwrap();
        out.write_all(ENOCMP_MAGIC).unwrap();
        out.write_all(&vfs_offset.to_le_bytes()).unwrap();
        out.write_all(&(payload.len() as u64).to_le_bytes()).unwrap();
        out.write_all(&crc.to_le_bytes()).unwrap();
        out.flush().unwrap();

        let vfs = EnoVfs::try_from_file(&tmp).unwrap().expect("should load vfs");
        assert_eq!(vfs.entry_point(), "/main.js");
        assert_eq!(vfs.read_bytes("/main.js").unwrap(), raw_text);
        assert_eq!(vfs.read_slice("/logo.png", 1, 4).unwrap(), vec![b'P', b'N', b'G']);

        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn rejects_corrupt_trailer_bounds() {
        use std::io::Write;
        let tmp = std::env::temp_dir().join(format!("eno_vfs_bad_{}.bin", std::process::id()));
        let mut out = File::create(&tmp).unwrap();
        out.write_all(b"stub").unwrap();
        out.write_all(b"payload").unwrap();
        out.write_all(ENOCMP_MAGIC).unwrap();
        out.write_all(&u64::MAX.to_le_bytes()).unwrap();
        out.write_all(&100u64.to_le_bytes()).unwrap();
        out.write_all(&0u32.to_le_bytes()).unwrap();
        out.flush().unwrap();

        assert!(EnoVfs::try_from_file(&tmp).is_err());
        let _ = std::fs::remove_file(&tmp);
    }
}
