//! Minimal ZIP container, enough for 3MF packages (OPC).
//!
//! Writer: entries compressed with deflate, fixed timestamp (1980-01-01,
//! so the same input gives the same bytes), no ZIP64 (an entry or the
//! archive above 4 GiB is refused).
//!
//! Reader: stored and deflated entries, ZIP64 sizes and offsets, CRC-32
//! checked. Encryption and multi-disk archives are not supported.

use std::io;

const LOCAL_HEADER: u32 = 0x0403_4b50;
const CENTRAL_HEADER: u32 = 0x0201_4b50;
const END_OF_CENTRAL: u32 = 0x0605_4b50;
const ZIP64_END_OF_CENTRAL: u32 = 0x0606_4b50;
const ZIP64_LOCATOR: u32 = 0x0706_4b50;
const ZIP64_EXTRA: u16 = 0x0001;

const STORED: u16 = 0;
const DEFLATED: u16 = 8;
/// MS-DOS date of 1980-01-01 (the earliest one the format can hold).
const DOS_DATE: u16 = (1 << 5) | 1;
/// Version 2.0: deflate.
const VERSION: u16 = 20;
/// Largest entry accepted when reading (decompressed), against zip bombs.
const MAX_ENTRY_SIZE: usize = 4 << 30;

/// Builds a ZIP archive in memory.
#[derive(Default)]
pub struct ZipWriter {
    out: Vec<u8>,
    central: Vec<u8>,
    entries: u16,
}

impl ZipWriter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a file, deflated with the default level.
    pub fn add(&mut self, name: &str, data: &[u8]) -> io::Result<()> {
        let compressed = miniz_oxide::deflate::compress_to_vec(data, 6);
        let crc = crc32fast::hash(data);
        let too_big = || io::Error::other("ZIP entry too large (ZIP64 is not supported)");
        let size = u32::try_from(data.len()).map_err(|_| too_big())?;
        let packed = u32::try_from(compressed.len()).map_err(|_| too_big())?;
        let offset = u32::try_from(self.out.len()).map_err(|_| too_big())?;
        let name_len = u16::try_from(name.len()).map_err(|_| io::Error::other("name too long"))?;
        self.entries = self
            .entries
            .checked_add(1)
            .ok_or_else(|| io::Error::other("too many ZIP entries"))?;

        let o = &mut self.out;
        put32(o, LOCAL_HEADER);
        put16(o, VERSION);
        put16(o, 0); // flags
        put16(o, DEFLATED);
        put16(o, 0); // time
        put16(o, DOS_DATE);
        put32(o, crc);
        put32(o, packed);
        put32(o, size);
        put16(o, name_len);
        put16(o, 0); // extra length
        o.extend_from_slice(name.as_bytes());
        o.extend_from_slice(&compressed);

        let c = &mut self.central;
        put32(c, CENTRAL_HEADER);
        put16(c, VERSION); // made by (MS-DOS)
        put16(c, VERSION);
        put16(c, 0);
        put16(c, DEFLATED);
        put16(c, 0);
        put16(c, DOS_DATE);
        put32(c, crc);
        put32(c, packed);
        put32(c, size);
        put16(c, name_len);
        put16(c, 0); // extra length
        put16(c, 0); // comment length
        put16(c, 0); // disk
        put16(c, 0); // internal attributes
        put32(c, 0); // external attributes
        put32(c, offset);
        c.extend_from_slice(name.as_bytes());
        Ok(())
    }

    /// Appends the central directory and returns the archive.
    pub fn finish(mut self) -> io::Result<Vec<u8>> {
        let too_big = || io::Error::other("ZIP archive too large (ZIP64 is not supported)");
        let offset = u32::try_from(self.out.len()).map_err(|_| too_big())?;
        let size = u32::try_from(self.central.len()).map_err(|_| too_big())?;
        self.out.append(&mut self.central);
        let o = &mut self.out;
        put32(o, END_OF_CENTRAL);
        put16(o, 0); // this disk
        put16(o, 0); // disk with the central directory
        put16(o, self.entries);
        put16(o, self.entries);
        put32(o, size);
        put32(o, offset);
        put16(o, 0); // comment length
        Ok(self.out)
    }
}

fn put16(out: &mut Vec<u8>, v: u16) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn put32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}

/// One file of an archive, located but not yet decompressed.
#[derive(Debug, Clone)]
pub struct ZipEntry {
    pub name: String,
    method: u16,
    crc: u32,
    packed: u64,
    size: u64,
    local_offset: u64,
}

/// A ZIP archive read from memory.
pub struct ZipArchive<'a> {
    bytes: &'a [u8],
    pub entries: Vec<ZipEntry>,
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

fn get16(b: &[u8], at: usize) -> io::Result<u16> {
    b.get(at..at + 2)
        .map(|s| u16::from_le_bytes([s[0], s[1]]))
        .ok_or_else(|| invalid("truncated ZIP archive"))
}

fn get32(b: &[u8], at: usize) -> io::Result<u32> {
    b.get(at..at + 4)
        .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
        .ok_or_else(|| invalid("truncated ZIP archive"))
}

fn get64(b: &[u8], at: usize) -> io::Result<u64> {
    Ok(u64::from(get32(b, at)?) | (u64::from(get32(b, at + 4)?) << 32))
}

fn to_usize(v: u64) -> io::Result<usize> {
    usize::try_from(v).map_err(|_| invalid("ZIP offset out of range"))
}

impl<'a> ZipArchive<'a> {
    /// Reads the central directory.
    pub fn new(bytes: &'a [u8]) -> io::Result<Self> {
        // The end record is the last 22 bytes, plus a comment of up to 64 KiB.
        let lowest = bytes.len().saturating_sub(22 + 0xFFFF);
        let end = (lowest..=bytes.len().saturating_sub(22))
            .rev()
            .find(|&i| get32(bytes, i).ok() == Some(END_OF_CENTRAL))
            .ok_or_else(|| invalid("not a ZIP archive"))?;
        let mut count = u64::from(get16(bytes, end + 10)?);
        let mut offset = u64::from(get32(bytes, end + 16)?);
        if count == 0xFFFF || offset == 0xFFFF_FFFF {
            // ZIP64: the locator just before the end record points to the
            // ZIP64 end record, which holds the real values.
            let locator = end
                .checked_sub(20)
                .filter(|&l| get32(bytes, l).ok() == Some(ZIP64_LOCATOR))
                .ok_or_else(|| invalid("missing ZIP64 locator"))?;
            let record = to_usize(get64(bytes, locator + 8)?)?;
            if get32(bytes, record)? != ZIP64_END_OF_CENTRAL {
                return Err(invalid("invalid ZIP64 end record"));
            }
            count = get64(bytes, record + 32)?;
            offset = get64(bytes, record + 48)?;
        }
        let mut at = to_usize(offset)?;
        let mut entries = Vec::new();
        for _ in 0..count {
            if get32(bytes, at)? != CENTRAL_HEADER {
                return Err(invalid("invalid ZIP central directory"));
            }
            if get16(bytes, at + 8)? & 1 != 0 {
                return Err(invalid("encrypted ZIP entries are not supported"));
            }
            let method = get16(bytes, at + 10)?;
            let crc = get32(bytes, at + 16)?;
            let mut packed = u64::from(get32(bytes, at + 20)?);
            let mut size = u64::from(get32(bytes, at + 24)?);
            let name_len = usize::from(get16(bytes, at + 28)?);
            let extra_len = usize::from(get16(bytes, at + 30)?);
            let comment_len = usize::from(get16(bytes, at + 32)?);
            let mut local_offset = u64::from(get32(bytes, at + 42)?);
            let name_bytes = bytes
                .get(at + 46..at + 46 + name_len)
                .ok_or_else(|| invalid("truncated ZIP archive"))?;
            let name = String::from_utf8_lossy(name_bytes).into_owned();
            // ZIP64 extra field: only the values saturated in the header
            // are present, in this order.
            let extra_start = at + 46 + name_len;
            let mut e = extra_start;
            while e + 4 <= extra_start + extra_len {
                let id = get16(bytes, e)?;
                let len = usize::from(get16(bytes, e + 2)?);
                if id == ZIP64_EXTRA {
                    let mut v = e + 4;
                    for field in [&mut size, &mut packed, &mut local_offset] {
                        if *field == 0xFFFF_FFFF && v + 8 <= e + 4 + len {
                            *field = get64(bytes, v)?;
                            v += 8;
                        }
                    }
                }
                e += 4 + len;
            }
            entries.push(ZipEntry {
                name,
                method,
                crc,
                packed,
                size,
                local_offset,
            });
            at = extra_start + extra_len + comment_len;
        }
        Ok(Self { bytes, entries })
    }

    /// The entry with this name; names compare case-insensitively, as OPC
    /// part names do.
    pub fn find(&self, name: &str) -> Option<&ZipEntry> {
        self.entries
            .iter()
            .find(|e| e.name.eq_ignore_ascii_case(name))
    }

    /// Decompresses an entry and checks its CRC.
    pub fn read(&self, entry: &ZipEntry) -> io::Result<Vec<u8>> {
        let at = to_usize(entry.local_offset)?;
        if get32(self.bytes, at)? != LOCAL_HEADER {
            return Err(invalid(format!("invalid ZIP entry '{}'", entry.name)));
        }
        let start = at
            + 30
            + usize::from(get16(self.bytes, at + 26)?)
            + usize::from(get16(self.bytes, at + 28)?);
        let packed = self
            .bytes
            .get(start..start.saturating_add(to_usize(entry.packed)?))
            .ok_or_else(|| invalid("truncated ZIP archive"))?;
        let size = to_usize(entry.size)?;
        if size > MAX_ENTRY_SIZE {
            return Err(invalid(format!("ZIP entry '{}' is too large", entry.name)));
        }
        let data = match entry.method {
            STORED => packed.to_vec(),
            DEFLATED => miniz_oxide::inflate::decompress_to_vec_with_limit(packed, size.max(1))
                .map_err(|e| invalid(format!("corrupt ZIP entry '{}': {e:?}", entry.name)))?,
            m => {
                return Err(invalid(format!(
                    "unsupported ZIP compression method {m} in '{}'",
                    entry.name
                )));
            }
        };
        if data.len() != size || crc32fast::hash(&data) != entry.crc {
            return Err(invalid(format!("corrupt ZIP entry '{}'", entry.name)));
        }
        Ok(data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let mut zip = ZipWriter::new();
        let big = "vertex x=\"1\" ".repeat(1000);
        zip.add("3D/3dmodel.model", big.as_bytes()).unwrap();
        zip.add("[Content_Types].xml", b"<Types/>").unwrap();
        zip.add("empty", b"").unwrap();
        let bytes = zip.finish().unwrap();
        assert!(bytes.len() < big.len() / 10, "deflated: {}", bytes.len());

        let archive = ZipArchive::new(&bytes).unwrap();
        assert_eq!(archive.entries.len(), 3);
        let model = archive.find("3d/3DMODEL.model").unwrap();
        assert_eq!(archive.read(model).unwrap(), big.as_bytes());
        let types = archive.find("[Content_Types].xml").unwrap();
        assert_eq!(archive.read(types).unwrap(), b"<Types/>");
        assert_eq!(archive.read(archive.find("empty").unwrap()).unwrap(), b"");
    }

    #[test]
    fn same_input_same_bytes() {
        let make = || {
            let mut zip = ZipWriter::new();
            zip.add("a", b"hello").unwrap();
            zip.finish().unwrap()
        };
        assert_eq!(make(), make());
    }

    #[test]
    fn rejects_garbage_and_corruption() {
        assert!(ZipArchive::new(b"").is_err());
        assert!(ZipArchive::new(b"solid cube\nendsolid\n").is_err());
        let mut zip = ZipWriter::new();
        zip.add("a", b"hello hello hello").unwrap();
        let mut bytes = zip.finish().unwrap();
        // Flip a byte of the compressed data: inflate or the CRC must fail.
        bytes[32] ^= 0xFF;
        let archive = ZipArchive::new(&bytes).unwrap();
        assert!(archive.read(&archive.entries[0]).is_err());
    }
}
