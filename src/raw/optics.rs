//! Collect vendor tags during LibRaw open; retain only optics for the selected RAW.
use super::{nikon, panasonic, sony};
use std::{
    ffi::c_void,
    panic::{AssertUnwindSafe, catch_unwind},
    ptr::NonNull,
};

#[derive(Debug, Clone, Copy)]
pub(super) enum EmbeddedOptics {
    Sony(sony::SonyLensData),
    Panasonic(panasonic::LensData),
    Nikon(nikon::Optics),
}

#[repr(C)]
pub(super) struct NativeTag {
    encoded_id: i32,
    kind: i32,
    count: i32,
    order: u32,
    base: i64,
    position: i64,
    file_size: i64,
}

pub(super) type TagVisitor = unsafe extern "C" fn(*mut c_void, *const NativeTag, *mut c_void);

unsafe extern "C" {
    fn antitone_raw_read_tag(stream: *mut c_void, bytes: *mut u8, count: usize) -> i32;
}

/// This read capability never escapes the callback. Only copied bytes can be retained.
pub(super) struct Tag<'a> {
    entry: &'a NativeTag,
    stream: NonNull<c_void>,
}

impl Tag<'_> {
    pub(super) fn kind(&self) -> i32 {
        self.entry.kind
    }

    pub(super) fn count(&self) -> i32 {
        self.entry.count
    }

    pub(super) fn base(&self) -> i64 {
        self.entry.base
    }

    pub(super) fn read(&self, bytes: &mut [u8]) -> bool {
        let width = match self.kind() {
            1 | 2 | 6 | 7 => 1,
            3 | 8 => 2,
            4 | 9 | 11 | 13 => 4,
            5 | 10 | 12 => 8,
            _ => return false,
        };
        let Some(length) = usize::try_from(self.count())
            .ok()
            .and_then(|count| count.checked_mul(width))
        else {
            return false;
        };
        if bytes.is_empty() || bytes.len() > length {
            return false;
        }
        // LibRaw lends the stream until the synchronous callback returns. The bridge checks
        // file bounds and restores the position before returning.
        unsafe { antitone_raw_read_tag(self.stream.as_ptr(), bytes.as_mut_ptr(), bytes.len()) != 0 }
    }

    pub(super) fn array<const N: usize>(&self) -> Option<[u8; N]> {
        let mut bytes = [0; N];
        self.read(&mut bytes).then_some(bytes)
    }

    pub(super) fn word(&self, bytes: [u8; 2]) -> Option<u16> {
        match self.entry.order {
            0x4949 => Some(u16::from_le_bytes(bytes)),
            0x4d4d => Some(u16::from_be_bytes(bytes)),
            _ => None,
        }
    }

    fn unsigned(&self) -> Option<u32> {
        match self.kind() {
            3 => Some(u32::from(self.word(self.array()?)?)),
            4 => match self.entry.order {
                0x4949 => Some(u32::from_le_bytes(self.array()?)),
                0x4d4d => Some(u32::from_be_bytes(self.array()?)),
                _ => None,
            },
            _ => None,
        }
    }
}

#[derive(Default)]
struct Directory {
    data_offset: Option<i64>,
    photometric: u32,
    sony: sony::SonyLensData,
    nikon: nikon::NefInfoCapture,
}

impl Directory {
    fn visit(&mut self, id: u16, tag: &Tag<'_>) {
        match id {
            0x0106 if tag.count() == 1 => {
                if let Some(value) = tag.unsigned() {
                    self.photometric = value;
                }
            }
            0x0111 if tag.count() > 0 => {
                if let Some(offset) = tag.unsigned()
                    && tag.base() >= 0
                    && let Some(position) = tag.base().checked_add(i64::from(offset))
                    && position <= tag.entry.file_size
                {
                    self.data_offset = Some(position);
                }
            }
            0x0144 if tag.kind() == 4 && tag.count() > 0 => {
                // LibRaw identifies multi-tile images by the offset table, not its first tile.
                if tag.count() > 1 {
                    self.data_offset = (tag.entry.position >= 0).then_some(tag.entry.position);
                } else if let Some(offset) = tag.unsigned() {
                    self.data_offset = Some(i64::from(offset));
                }
            }
            _ => {
                self.sony.visit(id, tag);
                self.nikon.visit(id, tag);
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Capture {
    // LibRaw's ordinary TIFF callback encodes one-based directory numbers above bit 20.
    directories: [Directory; 10],
    panasonic: panasonic::Capture,
    pub(super) panicked: bool,
}

impl Capture {
    fn visit(&mut self, tag: Tag<'_>) {
        let encoded = tag.entry.encoded_id as u32;
        if encoded & 0xf0000 == 0 {
            if let Some(index) = (encoded >> 20).checked_sub(1)
                && let Some(directory) = self.directories.get_mut(index as usize)
            {
                directory.visit(encoded as u16, &tag);
            }
        } else {
            self.panasonic.visit(encoded, &tag);
        }
    }

    pub(super) fn resolve(&self, make: &str, raw_offset: i64) -> Option<EmbeddedOptics> {
        let cfa = 32803;
        let sony_ycbcr = 6;
        let mut matching = self.directories.iter().filter(|directory| {
            directory.data_offset == Some(raw_offset)
                && (directory.photometric == cfa
                    || (make == "Sony" && directory.photometric == sony_ycbcr))
        });
        match make {
            "Sony" => {
                let directory = matching.next()?;
                if matching.next().is_some() {
                    Some(EmbeddedOptics::Sony(sony::SonyLensData::ambiguous()))
                } else if directory.sony.is_empty() {
                    None
                } else {
                    Some(EmbeddedOptics::Sony(directory.sony))
                }
            }
            "Nikon" => {
                let directory = matching.next()?;
                if matching.next().is_some() {
                    return None;
                }
                directory.nikon.decode().map(EmbeddedOptics::Nikon)
            }
            "Panasonic" => self.panasonic.decode().map(EmbeddedOptics::Panasonic),
            _ => None,
        }
    }
}

pub(super) unsafe extern "C" fn visit(
    context: *mut c_void,
    entry: *const NativeTag,
    stream: *mut c_void,
) {
    // The native bridge borrows our exclusive capture and its event for this call only.
    let capture = unsafe { &mut *context.cast::<Capture>() };
    if !capture.panicked
        && let Some(stream) = NonNull::new(stream)
    {
        let tag = Tag {
            entry: unsafe { &*entry },
            stream,
        };
        capture.panicked = catch_unwind(AssertUnwindSafe(|| capture.visit(tag))).is_err();
    }
}
