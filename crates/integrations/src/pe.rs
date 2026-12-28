//! The link timestamp of a Windows executable.

use std::io::{self, Read, Seek, SeekFrom};

const MAX_SECTIONS: usize = 96;
const MAX_DEBUG_ENTRIES: u32 = 32;
/// Present when the linker replaced timestamps by a hash of the content.
const DEBUG_TYPE_REPRODUCIBLE: u32 = 16;

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

fn read_at(file: &mut (impl Read + Seek), at: u64, len: usize) -> io::Result<Vec<u8>> {
    file.seek(SeekFrom::Start(at))?;
    let mut buffer = vec![0; len];
    file.read_exact(&mut buffer)?;
    Ok(buffer)
}

/// Seconds since 1970 from the PE header. `None` for anything that is not a
/// well-formed executable, and for reproducible builds, whose field is a hash.
/// The caller still has to judge whether the value is plausible.
pub(crate) fn link_timestamp(file: &mut (impl Read + Seek)) -> Option<u32> {
    let dos = read_at(file, 0, 64).ok()?;
    if dos[..2] != *b"MZ" {
        return None;
    }
    let pe_at = u64::from(u32_at(&dos, 60)?);
    let coff = read_at(file, pe_at, 24).ok()?;
    if coff[..4] != *b"PE\0\0" {
        return None;
    }
    let sections = usize::from(u16_at(&coff, 6)?);
    let stamp = u32_at(&coff, 8)?;
    let optional_len = usize::from(u16_at(&coff, 20)?);
    if sections > MAX_SECTIONS || stamp == 0 {
        return None;
    }
    let optional = read_at(file, pe_at + 24, optional_len).ok()?;
    if is_reproducible(file, &optional, pe_at + 24 + optional_len as u64, sections) {
        return None;
    }
    Some(stamp)
}

fn is_reproducible(file: &mut (impl Read + Seek), optional: &[u8], table_at: u64, sections: usize) -> bool {
    // Data directory 6 is the debug directory; its place depends on the format.
    let directories = match u16_at(optional, 0) {
        Some(0x10B) => 96,
        Some(0x20B) => 112,
        _ => return false,
    };
    let (Some(address), Some(size)) = (u32_at(optional, directories + 48), u32_at(optional, directories + 52)) else {
        return false;
    };
    let Ok(table) = read_at(file, table_at, sections * 40) else { return false };
    let offset = table.as_chunks::<40>().0.iter().find_map(|section| {
        let (start, len) = (u32_at(section, 12)?, u32_at(section, 16)?);
        let within = address.checked_sub(start).filter(|w| *w < len)?;
        u32_at(section, 20)?.checked_add(within)
    });
    let Some(offset) = offset else { return false };
    (0..(size / 28).min(MAX_DEBUG_ENTRIES)).any(|index| {
        read_at(file, u64::from(offset) + u64::from(index) * 28, 28)
            .is_ok_and(|entry| u32_at(&entry, 12) == Some(DEBUG_TYPE_REPRODUCIBLE))
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use std::io::Cursor;

    use proptest::prelude::*;

    use super::*;

    /// A minimal PE32+ header with one section holding the debug directory.
    pub(crate) fn fake_exe(stamp: u32, debug_type: u32) -> Vec<u8> {
        let mut out = vec![0u8; 1024];
        out[..2].copy_from_slice(b"MZ");
        out[60..64].copy_from_slice(&64u32.to_le_bytes());
        out[64..68].copy_from_slice(b"PE\0\0");
        out[70..72].copy_from_slice(&1u16.to_le_bytes());
        out[72..76].copy_from_slice(&stamp.to_le_bytes());
        out[84..86].copy_from_slice(&240u16.to_le_bytes());
        out[88..90].copy_from_slice(&0x20Bu16.to_le_bytes());
        let debug = 88 + 112 + 48;
        out[debug..debug + 4].copy_from_slice(&0x1000u32.to_le_bytes());
        out[debug + 4..debug + 8].copy_from_slice(&28u32.to_le_bytes());
        let section = 88 + 240;
        out[section + 12..section + 16].copy_from_slice(&0x1000u32.to_le_bytes());
        out[section + 16..section + 20].copy_from_slice(&256u32.to_le_bytes());
        out[section + 20..section + 24].copy_from_slice(&512u32.to_le_bytes());
        out[524..528].copy_from_slice(&debug_type.to_le_bytes());
        out
    }

    #[test]
    fn reads_the_stamp_unless_the_build_is_reproducible() {
        assert_eq!(link_timestamp(&mut Cursor::new(fake_exe(1_700_000_000, 2))), Some(1_700_000_000));
        assert_eq!(link_timestamp(&mut Cursor::new(fake_exe(1_700_000_000, 16))), None);
        assert_eq!(link_timestamp(&mut Cursor::new(fake_exe(0, 2))), None);
        assert_eq!(link_timestamp(&mut Cursor::new(b"not an executable".to_vec())), None);
    }

    proptest! {
        #[test]
        fn never_panics_on_damaged_headers(edits in proptest::collection::vec((0usize..600, any::<u8>()), 1..40)) {
            let mut bytes = fake_exe(1_700_000_000, 2);
            for (at, value) in edits {
                bytes[at] = value;
            }
            let _ = link_timestamp(&mut Cursor::new(bytes));
        }
    }
}
