//! Looks one key up in a LevelDB folder, read only. It goes through every log
//! and table file, and the write with the highest sequence number is the one
//! that counts, be it a value or a deletion.
//!
//! Nothing in the files is trusted: lengths are checked before they are used,
//! and what can't be made sense of is reported and passed over.

use std::fs;
use std::io;
use std::path::Path;

const LOG_BLOCK: usize = 32 * 1024;
const FOOTER: usize = 48;
const TABLE_MAGIC: [u8; 8] = 0xdb47_7524_8b80_fb57_u64.to_le_bytes();
/// No block of localStorage comes near this.
const MAX_BLOCK: usize = 64 << 20;

#[derive(Debug, Default)]
pub(super) struct Found {
    pub value: Option<Vec<u8>>,
    /// The files that could not be read through, for the log.
    pub damage: Vec<String>,
}

pub(super) fn find(dir: &Path, key: &[u8]) -> io::Result<Found> {
    let mut newest = Newest {
        key,
        sequence: 0,
        value: None,
    };
    let mut damage = Vec::new();
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        let read = match path.extension().and_then(|e| e.to_str()) {
            Some("log") => read_log(&fs::read(&path)?, &mut newest),
            Some("ldb" | "sst") => read_table(&fs::read(&path)?, &mut newest),
            _ => continue,
        };
        if read.is_none() {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            damage.push(format!("{name} is damaged, read what could be"));
        }
    }
    damage.sort();
    Ok(Found {
        value: newest.value,
        damage,
    })
}

struct Newest<'a> {
    key: &'a [u8],
    sequence: u64,
    value: Option<Vec<u8>>,
}

impl Newest<'_> {
    /// `value` is None for a deletion.
    fn see(&mut self, key: &[u8], sequence: u64, value: Option<&[u8]>) {
        if key == self.key && sequence >= self.sequence {
            self.sequence = sequence;
            self.value = value.map(<[u8]>::to_vec);
        }
    }
}

/// The write-ahead log: records in 32 KiB blocks, a long one split over
/// several. None if any of it is damaged. A record cut off at the end is not
/// damage, it is what a killed app leaves.
fn read_log(file: &[u8], newest: &mut Newest) -> Option<()> {
    let mut intact = true;
    let mut batch = Vec::new();
    // Whether `batch` holds the start of a record that goes on.
    let mut open = false;
    for block in file.chunks(LOG_BLOCK) {
        let mut rest = block;
        while rest.len() >= 7 {
            let checksum = u32::from_le_bytes(rest[..4].try_into().ok()?);
            let length = usize::from(u16::from_le_bytes([rest[4], rest[5]]));
            let kind = rest[6];
            // Zeros are space set aside and never written.
            if kind == 0 && length == 0 {
                break;
            }
            let Some(checked) = rest.get(6..7 + length) else {
                // Too long for a whole block is damage, too long for the file
                // is a cut.
                intact &= block.len() < LOG_BLOCK && (1..=4).contains(&kind);
                break;
            };
            rest = &rest[7 + length..];
            if masked_crc32c(checked) != checksum || !(1..=4).contains(&kind) {
                intact = false;
                open = false;
                break;
            }
            // 1 is a whole record; 2, 3 and 4 its first, middle and last part.
            if kind <= 2 {
                batch.clear();
            } else if !open {
                intact = false;
                continue;
            }
            batch.extend_from_slice(&checked[1..]);
            open = kind == 2 || kind == 3;
            if !open {
                intact &= read_batch(&batch, newest).is_some();
            }
        }
    }
    intact.then_some(())
}

/// One write: the first sequence number, a count, then that many puts and
/// deletions.
fn read_batch(batch: &[u8], newest: &mut Newest) -> Option<()> {
    let mut rest = batch;
    let sequence = u64::from_le_bytes(take(&mut rest, 8)?.try_into().ok()?);
    let count = u32::from_le_bytes(take(&mut rest, 4)?.try_into().ok()?);
    for i in 0..u64::from(count) {
        let kind = take(&mut rest, 1)?[0];
        let key = prefixed(&mut rest)?;
        let value = match kind {
            0 => None,
            1 => Some(prefixed(&mut rest)?),
            _ => return None,
        };
        newest.see(key, sequence.checked_add(i)?, value);
    }
    Some(())
}

/// A table file: data blocks, an index of them, and a footer that says where
/// the index is.
fn read_table(file: &[u8], newest: &mut Newest) -> Option<()> {
    let footer = file.get(file.len().checked_sub(FOOTER)?..)?;
    if footer[FOOTER - 8..] != TABLE_MAGIC {
        return None;
    }
    let mut handles = footer;
    let _metaindex = (varint(&mut handles)?, varint(&mut handles)?);
    let index = read_block(file, &mut handles)?;

    let mut intact = true;
    let index_read = entries(&index, |_, mut handle| {
        let block = read_block(file, &mut handle);
        let read = block.and_then(|block| {
            entries(&block, |key, value| {
                // A table's key ends in the sequence number and the kind.
                let Some(split) = key.len().checked_sub(8) else {
                    intact = false;
                    return;
                };
                let (key, tag) = key.split_at(split);
                let tag = u64::from_le_bytes(tag.try_into().unwrap_or_default());
                let value = (tag & 0xff == 1).then_some(value);
                newest.see(key, tag >> 8, value);
            })
        });
        intact &= read.is_some();
    });
    (index_read.is_some() && intact).then_some(())
}

/// The block that the handle (offset and size) points at, checked and
/// unpacked. A byte for the compression and a checksum follow each block.
fn read_block(file: &[u8], handle: &mut &[u8]) -> Option<Vec<u8>> {
    let offset = usize::try_from(varint(handle)?).ok()?;
    let size = usize::try_from(varint(handle)?).ok()?;
    let mut rest = file.get(offset..)?;
    let checked = take(&mut rest, size.checked_add(1)?)?;
    let checksum = u32::from_le_bytes(take(&mut rest, 4)?.try_into().ok()?);
    if masked_crc32c(checked) != checksum {
        return None;
    }
    let (data, compression) = checked.split_at(size);
    match compression[0] {
        0 => Some(data.to_vec()),
        1 => {
            if snap::raw::decompress_len(data).ok()? > MAX_BLOCK {
                return None;
            }
            snap::raw::Decoder::new().decompress_vec(data).ok()
        }
        _ => None,
    }
}

/// Goes through a block's entries. Each key shares its start with the one
/// before; the list of restart points at the end is not needed for that.
fn entries(block: &[u8], mut each: impl FnMut(&[u8], &[u8])) -> Option<()> {
    let count_at = block.len().checked_sub(4)?;
    let restarts = u32::from_le_bytes(block[count_at..].try_into().ok()?);
    let restarts_size = usize::try_from(restarts).ok()?.checked_mul(4)?;
    let mut rest = &block[..count_at.checked_sub(restarts_size)?];
    let mut key = Vec::new();
    while !rest.is_empty() {
        let shared = usize::try_from(varint(&mut rest)?).ok()?;
        let unshared = usize::try_from(varint(&mut rest)?).ok()?;
        let value_size = usize::try_from(varint(&mut rest)?).ok()?;
        if shared > key.len() {
            return None;
        }
        key.truncate(shared);
        key.extend_from_slice(take(&mut rest, unshared)?);
        each(&key, take(&mut rest, value_size)?);
    }
    Some(())
}

fn take<'a>(rest: &mut &'a [u8], count: usize) -> Option<&'a [u8]> {
    let (taken, left) = (rest.get(..count)?, rest.get(count..)?);
    *rest = left;
    Some(taken)
}

fn varint(rest: &mut &[u8]) -> Option<u64> {
    let mut value = 0;
    for shift in (0..64).step_by(7) {
        let byte = take(rest, 1)?[0];
        value |= u64::from(byte & 0x7f) << shift;
        if byte < 0x80 {
            return Some(value);
        }
    }
    None
}

/// A length, then that many bytes.
fn prefixed<'a>(rest: &mut &'a [u8]) -> Option<&'a [u8]> {
    let size = usize::try_from(varint(rest)?).ok()?;
    take(rest, size)
}

/// CRC-32C as LevelDB stores it.
fn masked_crc32c(bytes: &[u8]) -> u32 {
    static TABLE: [u32; 256] = crc32c_table();
    let crc = !bytes.iter().fold(!0u32, |crc, &byte| {
        (crc >> 8) ^ TABLE[usize::from(crc as u8 ^ byte)]
    });
    crc.rotate_right(15).wrapping_add(0xa282_ead8)
}

const fn crc32c_table() -> [u32; 256] {
    let mut table = [0; 256];
    let mut i = 0;
    while i < 256 {
        let mut crc = i as u32;
        let mut bit = 0;
        while bit < 8 {
            crc = (crc >> 1) ^ (0x82f6_3b78 * (crc & 1));
            bit += 1;
        }
        table[i] = crc;
        i += 1;
    }
    table
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One record of a log, `kind` saying which part of a write it is.
    fn record(kind: u8, data: &[u8]) -> Vec<u8> {
        let mut checked = vec![kind];
        checked.extend(data);
        let mut record = masked_crc32c(&checked).to_le_bytes().to_vec();
        record.extend((data.len() as u16).to_le_bytes());
        record.extend(checked);
        record
    }

    /// A write of `value` to the key "k".
    fn put(sequence: u64, value: &[u8]) -> Vec<u8> {
        let mut batch = sequence.to_le_bytes().to_vec();
        batch.extend(1u32.to_le_bytes());
        batch.extend([1, 1, b'k']);
        let mut size = value.len();
        while size >= 0x80 {
            batch.push(size as u8 | 0x80);
            size >>= 7;
        }
        batch.push(size as u8);
        batch.extend(value);
        batch
    }

    fn read(log: &[u8]) -> (Option<Vec<u8>>, bool) {
        let mut newest = Newest {
            key: b"k",
            sequence: 0,
            value: None,
        };
        let intact = read_log(log, &mut newest).is_some();
        (newest.value, intact)
    }

    #[test]
    fn checksum_matches_the_published_one() {
        // CRC-32C of "123456789" is e3069283; LevelDB stores it rotated.
        let expected = 0xe306_9283u32.rotate_right(15).wrapping_add(0xa282_ead8);
        assert_eq!(masked_crc32c(b"123456789"), expected);
    }

    #[test]
    fn a_long_write_is_put_together_from_its_parts() {
        let value = vec![7; 70_000];
        let batch = put(1, &value);
        let (first, rest) = batch.split_at(LOG_BLOCK - 7);
        let (middle, last) = rest.split_at(LOG_BLOCK - 7);
        let log = [record(2, first), record(3, middle), record(4, last)].concat();
        assert_eq!(read(&log), (Some(value), true));
    }

    #[test]
    fn the_highest_sequence_number_wins_wherever_it_is() {
        let log = [record(1, &put(9, b"new")), record(1, &put(3, b"old"))].concat();
        assert_eq!(read(&log), (Some(b"new".to_vec()), true));
    }

    #[test]
    fn a_write_cut_off_at_the_end_is_not_damage() {
        let mut log = [record(1, &put(1, b"kept")), record(1, &put(2, b"lost"))].concat();
        log.truncate(log.len() - 2);
        assert_eq!(read(&log), (Some(b"kept".to_vec()), true));
    }

    #[test]
    fn a_damaged_block_does_not_hide_the_next() {
        let mut log = record(1, &put(1, b"first"));
        log[0] ^= 1;
        log.resize(LOG_BLOCK, 0);
        log.extend(record(1, &put(2, b"second")));
        assert_eq!(read(&log), (Some(b"second".to_vec()), false));
    }
}
