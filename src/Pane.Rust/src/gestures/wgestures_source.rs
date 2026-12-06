use flate2::bufread::DeflateDecoder;
use std::{
    fs::{self, File},
    io::{self, BufReader, Read},
    path::Path,
};

pub(super) struct Source {
    pub(super) gestures: Vec<u8>,
    pub(super) config: Option<Vec<u8>>,
}

impl Source {
    pub(super) fn read(path: &Path) -> io::Result<Self> {
        if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("wgb"))
        {
            return read_archive(File::open(path)?).map_err(|error| {
                io::Error::new(error.kind(), format!("{}: {error}", path.display()))
            });
        }
        let gestures = fs::read(path)?;
        let config = match fs::read(path.with_file_name("config.plist")) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        Ok(Self { gestures, config })
    }
}

// Reuse the managed importer's 32 MiB per-record bound. The archive is user input
// and DEFLATE can expand a small compressed record beyond available memory.
const MAX_BLOCK_SIZE: usize = 32 * 1024 * 1024;

fn read_archive(file: File) -> io::Result<Source> {
    let mut remaining = file.metadata()?.len();
    let mut reader = BufReader::new(file);
    let mut gestures = None;
    let mut config = None;
    while remaining != 0 {
        let mut length = [0; 2];
        reader.read_exact(&mut length)?;
        let mut index = vec![0; usize::from(u16::from_le_bytes(length))];
        reader.read_exact(&mut index)?;
        let (name, compressed_len) = read_index(&index).ok_or_else(invalid_archive)?;
        remaining = remaining
            .checked_sub(2 + index.len() as u64 + compressed_len as u64)
            .ok_or_else(invalid_archive)?;
        if !(1..=MAX_BLOCK_SIZE).contains(&compressed_len) {
            return Err(invalid_archive());
        }

        let basename = name.rsplit(['/', '\\']).next().unwrap_or(name);
        let entry = match basename.to_ascii_lowercase().as_str() {
            "gestures.wg2" | "gestures.wg" | "gestures.json" => &mut gestures,
            "config.plist" => &mut config,
            _ => {
                if io::copy(
                    &mut reader.by_ref().take(compressed_len as u64),
                    &mut io::sink(),
                )? != compressed_len as u64
                {
                    return Err(invalid_archive());
                }
                continue;
            }
        };
        if entry.is_some() {
            return Err(invalid_archive());
        }
        let mut compressed = vec![0; compressed_len];
        reader.read_exact(&mut compressed)?;
        let mut decoder = DeflateDecoder::new(compressed.as_slice());
        let mut payload = Vec::new();
        decoder
            .by_ref()
            .take(MAX_BLOCK_SIZE as u64 + 1)
            .read_to_end(&mut payload)?;
        if payload.len() > MAX_BLOCK_SIZE || decoder.total_in() != compressed_len as u64 {
            return Err(invalid_archive());
        }
        *entry = Some(read_payload(&payload).ok_or_else(invalid_archive)?.to_vec());
    }
    Ok(Source {
        gestures: gestures.ok_or_else(invalid_archive)?,
        config,
    })
}

fn invalid_archive() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "Invalid WGestures archive")
}

// The .NET reader is unavailable in the Rust app. The general-purpose nrbf
// crate materializes arbitrary nested object graphs and a Value per byte.
// WGestures writes exactly two flat NRBF class shapes. Read those records
// directly, with all lengths checked against the input before slicing.
fn read_index(bytes: &[u8]) -> Option<(&str, usize)> {
    let mut r = Record(bytes);
    r.class("RawIndex", &["N", "L"], &[1, 0, 8])?;
    let name = r.object_string()?;
    let length = usize::try_from(r.int()?).ok()?;
    (r.0 == [11]).then_some((name, length))
}

fn read_payload(bytes: &[u8]) -> Option<&[u8]> {
    let mut r = Record(bytes);
    r.class(
        "ArchiveFile",
        &[
            "<Path>k__BackingField",
            "<Name>k__BackingField",
            "<OriginalFileName>k__BackingField",
            "<Created>k__BackingField",
            "<Modified>k__BackingField",
            "<Archived>k__BackingField",
            "<OriginalFileLength>k__BackingField",
            "<FileData>k__BackingField",
        ],
        &[1, 1, 1, 0, 0, 0, 0, 7, 13, 13, 13, 8, 2],
    )?;
    for _ in 0..3 {
        r.object_string()?;
    }
    r.take(3 * 8)?; // Three NRBF DateTime values.
    let length = usize::try_from(r.int()?).ok()?;
    r.expect(&[9])?; // MemberReference to the byte array.
    let reference = r.int()?;
    r.expect(&[15])?; // ArraySinglePrimitive.
    if r.int()? != reference || usize::try_from(r.int()?).ok()? != length {
        return None;
    }
    r.expect(&[2])?; // PrimitiveType.Byte.
    let data = r.take(length)?;
    (r.0 == [11]).then_some(data)
}

struct Record<'a>(&'a [u8]);

impl<'a> Record<'a> {
    fn take(&mut self, length: usize) -> Option<&'a [u8]> {
        let (value, rest) = self.0.split_at_checked(length)?;
        self.0 = rest;
        Some(value)
    }

    fn expect(&mut self, bytes: &[u8]) -> Option<()> {
        self.0 = self.0.strip_prefix(bytes)?;
        Some(())
    }

    fn int(&mut self) -> Option<i32> {
        Some(i32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }

    fn string(&mut self) -> Option<&'a str> {
        let mut length = 0u32;
        // BinaryWriter writes a nonnegative Int32 length in 7-bit groups.
        for shift in (0..=28).step_by(7) {
            let byte = self.take(1)?[0];
            if shift == 28 && byte > 7 {
                return None;
            }
            length |= u32::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return str::from_utf8(self.take(length as usize)?).ok();
            }
        }
        None
    }

    fn object_string(&mut self) -> Option<&'a str> {
        self.expect(&[6])?; // BinaryObjectString.
        self.int()?;
        self.string()
    }

    fn class(&mut self, name: &str, fields: &[&str], types: &[u8]) -> Option<()> {
        self.expect(&[0])?; // SerializedStreamHeader.
        let root = self.int()?;
        self.expect(&[255, 255, 255, 255, 1, 0, 0, 0, 0, 0, 0, 0, 12])?;
        let library = self.int()?;
        let assembly = self.string()?;
        self.expect(&[5])?; // ClassWithMembersAndTypes.
        if assembly.split(',').next()? != "NativeMultiFileArchiveLib"
            || self.int()? != root
            || self.string()?.strip_prefix("NativeMultiFileArchiveLib.")? != name
            || usize::try_from(self.int()?).ok()? != fields.len()
        {
            return None;
        }
        for field in fields {
            if self.string()? != *field {
                return None;
            }
        }
        self.expect(types)?;
        (self.int()? == library).then_some(())
    }
}
