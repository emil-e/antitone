//! Decide which developer owns the file before either parses camera metadata.
use std::{
    fs::File,
    io::{self, BufReader, Read, Seek},
    path::Path,
};

/// DNG declares DNGVersion in TIFF IFD0. Its presence selects SDK validation;
/// malformed values must not redirect a rejected DNG to another developer.
pub fn declares_dng(path: &Path) -> io::Result<bool> {
    match probe(File::open(path)?) {
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => Ok(false),
        result => result,
    }
}

fn probe(input: impl Read + Seek) -> io::Result<bool> {
    let mut input = BufReader::new(input);
    // Match dng_info::Parse and ParseIFD. Only inspect the fixed-width directory
    // entries; never follow tag data, subdirectories or vendor metadata.
    let mut magic = [0; 4];
    input.read_exact(&mut magic)?;
    let (little, big_tiff) = match &magic {
        b"II*\0" => (true, false),
        b"MM\0*" => (false, false),
        b"II+\0" => (true, true),
        b"MM\0+" => (false, true),
        _ => return Ok(false),
    };
    let uint = |bytes: &[u8]| {
        let mut word = [0; 8];
        if little {
            word[..bytes.len()].copy_from_slice(bytes);
            u64::from_le_bytes(word)
        } else {
            word[8 - bytes.len()..].copy_from_slice(bytes);
            u64::from_be_bytes(word)
        }
    };
    let mut field = [0; 8];
    let (offset_size, count_size, stride) = if big_tiff {
        input.read_exact(&mut field[..4])?;
        if uint(&field[..2]) != 8 || field[2..4] != [0; 2] {
            return Ok(false);
        }
        (8, 8, 20)
    } else {
        (4, 2, 12)
    };
    input.read_exact(&mut field[..offset_size])?;
    let offset = uint(&field[..offset_size]);
    let header_size = if big_tiff { 16 } else { 8 };
    if !(header_size..=i64::MAX as u64).contains(&offset) {
        return Ok(false);
    }
    // Most camera directories are already in the buffer that supplied the header.
    input.seek_relative((offset - header_size) as i64)?;
    input.read_exact(&mut field[..count_size])?;
    let count = uint(&field[..count_size]);

    // Even in BigTIFF, tag identifiers are 16-bit. Do not let a corrupt
    // directory count cause an unbounded scan or allocation.
    let mut entry = [0; 20];
    for _ in 0..count.min(1 << 16) {
        input.read_exact(&mut entry[..2])?;
        if uint(&entry[..2]) == 50706 {
            return Ok(true);
        }
        input.read_exact(&mut entry[2..stride])?;
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn malformed_offsets_and_counts_cannot_invent_a_declaration() {
        let mut bytes = b"II+\0\x08\0\0\0".to_vec();
        bytes.extend(u64::MAX.to_le_bytes());
        assert!(!probe(Cursor::new(&bytes)).unwrap());
        bytes[8..].copy_from_slice(&16_u64.to_le_bytes());
        bytes.extend(u64::MAX.to_le_bytes());
        assert_eq!(
            probe(Cursor::new(&bytes)).unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof
        );
        bytes.extend(50706_u16.to_le_bytes());
        assert!(
            probe(Cursor::new(&bytes)).unwrap(),
            "the SDK must reject a truncated DNG entry"
        );
        bytes[4] = 4;
        assert!(!probe(Cursor::new(&bytes)).unwrap());
    }

    #[test]
    fn both_byte_orders_and_directory_widths_route_only_ifd_zero_declarations() {
        for little in [true, false] {
            for big in [true, false] {
                let bytes = |n: u64, size: usize| {
                    let mut b = n.to_le_bytes()[..size].to_vec();
                    if !little {
                        b.reverse();
                    }
                    b
                };
                let mut file = if little { b"II" } else { b"MM" }.to_vec();
                file.extend(bytes(if big { 43 } else { 42 }, 2));
                if big {
                    file.extend(bytes(8, 2));
                    file.extend(bytes(0, 2));
                }
                file.extend(bytes(48, if big { 8 } else { 4 }));
                file.resize(48, 0);
                file.extend(bytes(2, if big { 8 } else { 2 }));
                let stride = if big { 20 } else { 12 };
                let first = file.len();
                file.resize(first + stride * 2 + 8, 0);
                file[first + 8..first + 10].copy_from_slice(&bytes(50706, 2));
                assert!(!probe(Cursor::new(&file)).unwrap(), "not a tag ID");
                let second = first + stride;
                file[second..second + 2].copy_from_slice(&bytes(50706, 2));
                assert!(probe(Cursor::new(&file)).unwrap());
            }
        }
    }
}
