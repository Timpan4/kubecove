//! The tar format, as far as a transfer needs it: one header for an upload, and a check of the
//! headers in a downloaded archive. `KubeCove` never unpacks an archive.

pub(super) const BLOCK: usize = 512;
/// Longest extended header that is read for a name. A longer one is skipped and counted unsafe.
const MAX_EXTENDED_BYTES: u64 = 64 * 1024;

/// A ustar header for one regular file. `name` is chosen by `KubeCove` and short.
pub(super) fn file_header(name: &str, size: u64, mode: u32, modified: u64) -> [u8; BLOCK] {
    let mut header = [0_u8; BLOCK];
    let mut put = |offset: usize, value: &[u8]| {
        header[offset..offset + value.len()].copy_from_slice(value);
    };
    put(0, name.as_bytes());
    put(100, format!("{:07o}", mode & 0o777).as_bytes());
    put(108, b"0000000");
    put(116, b"0000000");
    put(124, format!("{size:011o}").as_bytes());
    put(136, format!("{modified:011o}").as_bytes());
    put(148, b"        ");
    put(156, b"0");
    put(257, b"ustar\x0000");
    let sum: u32 = header.iter().map(|byte| u32::from(*byte)).sum();
    header[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
    header
}

/// Zeros that fill the last block of `size` bytes, and the two empty blocks that end an archive.
pub(super) fn trailer(size: u64) -> Vec<u8> {
    let used = (size % BLOCK as u64) as usize;
    vec![0; (BLOCK - used) % BLOCK + 2 * BLOCK]
}

enum Extended {
    /// A GNU long name or link name.
    Name,
    /// Pax records.
    Pax,
}

/// Follows the headers of an archive as it streams by, without keeping its contents.
#[derive(Default)]
pub(super) struct ArchiveCheck {
    block: Vec<u8>,
    /// Bytes left of the current entry, with its padding.
    skip: u64,
    extended: Option<(Extended, u64, Vec<u8>)>,
    /// The next entry was already judged by its extended header.
    next_unsafe: bool,
    unsafe_entries: u64,
    ended: bool,
    damaged: bool,
}

impl ArchiveCheck {
    pub(super) fn update(&mut self, mut bytes: &[u8]) {
        while !bytes.is_empty() && !self.ended && !self.damaged {
            if self.skip > 0 {
                let taken = self.skip.min(bytes.len() as u64) as usize;
                if let Some((_, left, kept)) = &mut self.extended {
                    let wanted = (*left).min(taken as u64) as usize;
                    kept.extend_from_slice(&bytes[..wanted]);
                    *left -= wanted as u64;
                }
                self.skip -= taken as u64;
                bytes = &bytes[taken..];
                if self.skip == 0 {
                    self.finish_extended();
                }
                continue;
            }
            let taken = (BLOCK - self.block.len()).min(bytes.len());
            self.block.extend_from_slice(&bytes[..taken]);
            bytes = &bytes[taken..];
            if self.block.len() == BLOCK {
                let block = std::mem::take(&mut self.block);
                self.header(&block);
            }
        }
    }

    /// `None` when the archive is cut off or damaged. Otherwise the entries whose path or link
    /// leaves the directory they would be unpacked in.
    pub(super) fn finish(&self) -> Option<u64> {
        (self.ended && !self.damaged).then_some(self.unsafe_entries)
    }

    fn header(&mut self, block: &[u8]) {
        if block.iter().all(|byte| *byte == 0) {
            self.ended = true;
            return;
        }
        let sum: u64 = block
            .iter()
            .enumerate()
            .map(|(index, byte)| {
                u64::from(if (148..156).contains(&index) {
                    b' '
                } else {
                    *byte
                })
            })
            .sum();
        let (Some(expected), Some(size)) = (number(&block[148..156]), number(&block[124..136]))
        else {
            self.damaged = true;
            return;
        };
        let Some(padded) = size
            .checked_next_multiple_of(BLOCK as u64)
            .filter(|_| sum == expected)
        else {
            self.damaged = true;
            return;
        };
        let kind = block[156];
        // Only these kinds carry data. A link can state the size of the file it points to.
        self.skip = if matches!(kind, b'1'..=b'6') {
            0
        } else {
            padded
        };
        match kind {
            b'L' | b'K' | b'x' | b'g' if size > MAX_EXTENDED_BYTES => self.next_unsafe = true,
            b'L' | b'K' => self.extended = Some((Extended::Name, size, Vec::new())),
            b'x' | b'g' => self.extended = Some((Extended::Pax, size, Vec::new())),
            _ => {
                let prefix = text(&block[345..500]);
                let name = text(&block[..100]);
                let link = matches!(kind, b'1' | b'2') && leaves(text(&block[157..257]));
                let ustar = block[257..].starts_with(b"ustar\0");
                if self.next_unsafe || link || leaves(name) || ustar && leaves(prefix) {
                    self.unsafe_entries += 1;
                }
                self.next_unsafe = false;
            }
        }
    }

    fn finish_extended(&mut self) {
        let Some((kind, _, value)) = self.extended.take() else {
            return;
        };
        self.next_unsafe |= match kind {
            Extended::Name => leaves(text(&value)),
            Extended::Pax => pax_records(&value).any(misleads),
        };
    }
}

fn text(field: &[u8]) -> &[u8] {
    field.split(|byte| *byte == 0).next().unwrap_or_default()
}

/// An octal field, or the binary form GNU tar uses for large values.
fn number(field: &[u8]) -> Option<u64> {
    if field[0] & 0x80 != 0 {
        let mut value = u64::from(field[0] & 0x7f);
        for byte in &field[1..] {
            value = value.checked_mul(256)?.checked_add(u64::from(*byte))?;
        }
        return Some(value);
    }
    let digits = std::str::from_utf8(field).ok()?.trim_matches(['\0', ' ']);
    if digits.is_empty() {
        return Some(0);
    }
    u64::from_str_radix(digits, 8).ok()
}

/// An absolute path, a `..` part, or either of them in the form Windows reads.
fn leaves(path: &[u8]) -> bool {
    let separator = |byte: &u8| matches!(byte, b'/' | b'\\');
    path.first().is_some_and(separator)
        || path.get(1) == Some(&b':')
        || path.split(separator).any(|part| part == b"..")
}

/// A path that leaves the directory, or a size that replaces the one in the next header. With another
/// size, a tool finds entries in what this check skips as contents. An honest archive needs such a
/// record only for a file above 8 GiB.
fn misleads(record: &[u8]) -> bool {
    record.starts_with(b"size=")
        || [&b"path="[..], b"linkpath=", b"GNU.sparse.name="]
            .iter()
            .filter_map(|key| record.strip_prefix(*key))
            .any(leaves)
}

/// The `key=value` parts of `length key=value\n` records.
fn pax_records(records: &[u8]) -> impl Iterator<Item = &[u8]> {
    let mut rest = records;
    std::iter::from_fn(move || {
        let space = rest.iter().position(|byte| *byte == b' ')?;
        let length: usize = std::str::from_utf8(&rest[..space]).ok()?.parse().ok()?;
        let record = rest.get(space + 1..length)?;
        rest = &rest[length..];
        Some(record.strip_suffix(b"\n").unwrap_or(record))
    })
}
