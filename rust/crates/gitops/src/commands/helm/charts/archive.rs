//! The checks of a chart archive before anything unpacks it.
use super::failure::Failure;
use crate::commands::helpers::sha256_hex;
use flate2::read::MultiGzDecoder;
use std::io::{self, Read};

pub(super) const MAX_ARCHIVE_BYTES: usize = 20 * 1024 * 1024;
pub(super) const ARCHIVE_TOO_LARGE: &str = "The chart archive is larger than 20 MiB.";
const MAX_UNPACKED_BYTES: u64 = 64 * 1024 * 1024;
const MAX_FILES: usize = 10_000;
const TAR_BLOCK: usize = 512;
const UNREADABLE: Failure = Failure::Unreadable("The file is not a packaged chart (.tgz).");

/// An archive inside the limits, with the digest that names it.
pub(super) struct Archive {
    pub(super) bytes: Vec<u8>,
    pub(super) digest: String,
}

impl Archive {
    /// `published` is the SHA-256 that the source gives for the archive, in lowercase hex.
    pub(super) async fn check(bytes: Vec<u8>, published: Option<String>) -> Result<Self, Failure> {
        tokio::task::spawn_blocking(move || {
            let digest = sha256_hex(&bytes);
            if published.is_some_and(|published| published != digest) {
                return Err(Failure::DigestMismatch);
            }
            check_contents(&bytes)?;
            Ok(Self { bytes, digest })
        })
        .await
        .map_err(|_| UNREADABLE)?
    }
}

/// Reads `sha256:<hex>` or, as older chart indexes have it, only the hex.
pub(super) fn parse_digest(text: &str) -> Result<String, Failure> {
    let hex = text.strip_prefix("sha256:").unwrap_or(text);
    if hex.len() == 64 && hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        Ok(hex.to_ascii_lowercase())
    } else {
        Err(Failure::Unreadable(
            "The published digest of the chart is not a SHA-256.",
        ))
    }
}

/// Unpacks into nothing, so a small archive with a huge content costs time but no memory.
fn check_contents(bytes: &[u8]) -> Result<(), Failure> {
    let mut reader = MultiGzDecoder::new(bytes).take(MAX_UNPACKED_BYTES + 1);
    let walked = walk(&mut reader);
    // At the limit the walk fails with a truncated file, but the size is the reason.
    if reader.limit() == 0 {
        return Err(Failure::TooLarge(
            "The chart is larger than 64 MiB when it is unpacked.",
        ));
    }
    walked
}

fn walk(reader: &mut impl Read) -> Result<(), Failure> {
    let mut files = 0;
    let mut header = [0; TAR_BLOCK];
    while read_header(reader, &mut header)? {
        files += 1;
        if files > MAX_FILES {
            return Err(Failure::TooLarge("The chart has more than 10,000 files."));
        }
        let size = entry_size(&header).ok_or(UNREADABLE)?;
        let padded = size
            .checked_next_multiple_of(TAR_BLOCK as u64)
            .ok_or(UNREADABLE)?;
        if skip(reader, padded)? != padded {
            return Err(UNREADABLE);
        }
    }
    if files == 0 {
        return Err(UNREADABLE);
    }
    // Helm stops here. The rest only counts towards the size limit.
    let _ = skip(reader, u64::MAX);
    Ok(())
}

/// False at the end of the archive, which is an empty block or simply the end of the data.
fn read_header(reader: &mut impl Read, header: &mut [u8; TAR_BLOCK]) -> Result<bool, Failure> {
    let mut filled = 0;
    while filled < TAR_BLOCK {
        match reader.read(&mut header[filled..]) {
            Ok(0) if filled == 0 => return Ok(false),
            Ok(0) => return Err(UNREADABLE),
            Ok(count) => filled += count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => return Err(UNREADABLE),
        }
    }
    Ok(header.iter().any(|byte| *byte != 0))
}

/// The octal size field. The binary form is for files over 8 GiB, so it is never valid here.
fn entry_size(header: &[u8; TAR_BLOCK]) -> Option<u64> {
    let field = std::str::from_utf8(&header[124..136]).ok()?;
    let digits = field.trim_matches(['\0', ' ']);
    if digits.is_empty() {
        return Some(0);
    }
    if !digits.bytes().all(|byte| matches!(byte, b'0'..=b'7')) {
        return None;
    }
    u64::from_str_radix(digits, 8).ok()
}

fn skip(reader: &mut impl Read, count: u64) -> Result<u64, Failure> {
    io::copy(&mut reader.take(count), &mut io::sink()).map_err(|_| UNREADABLE)
}
