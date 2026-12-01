//! The images on a project's canvas. Each one is a copy under `projects/<id>/assets/`, named
//! after its number.
//!
//! [`check_image`] looks only at an image's headers. It comes before anything decodes the image,
//! so a small file can't fill the memory.

use crate::{Store, StoreError, projects::key};

pub const MOST_BYTES: usize = 20_000_000;
/// The longest side that graphics cards and browsers are sure to draw.
const MOST_SIDE: u32 = 8192;
/// In all frames together. Decoded, that's 200 MB.
const MOST_PIXELS: u64 = 50_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageKind {
    Png,
    Jpeg,
    Gif,
    Webp,
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum ImageError {
    #[error("This isn't a PNG, JPEG, GIF or WebP image")]
    Kind,
    #[error("This image file is larger than 20 MB")]
    Bytes,
    #[error("This image has too many pixels")]
    Pixels,
}

/// What kind of image this is, by its contents, if it's small enough to be decoded.
pub fn check_image(bytes: &[u8]) -> Result<ImageKind, ImageError> {
    if bytes.len() > MOST_BYTES {
        return Err(ImageError::Bytes);
    }
    let (kind, pixels) = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        (ImageKind::Png, png(bytes))
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        (ImageKind::Jpeg, jpeg(bytes))
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        (ImageKind::Gif, gif(bytes))
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        (ImageKind::Webp, webp(bytes))
    } else {
        return Err(ImageError::Kind);
    };
    match pixels {
        None => Err(ImageError::Kind),
        Some(pixels) if pixels > MOST_PIXELS => Err(ImageError::Pixels),
        Some(_) => Ok(kind),
    }
}

/// The pixels of one frame: too many if a side is too long, and `None` if there are none.
fn frame(width: u32, height: u32) -> Option<u64> {
    match width.max(height) {
        _ if width.min(height) == 0 => None,
        0..=MOST_SIDE => Some(u64::from(width) * u64::from(height)),
        _ => Some(u64::MAX),
    }
}

/// The big-endian number in these bytes.
fn big(bytes: &[u8], at: usize, length: usize) -> Option<u32> {
    let bytes = bytes.get(at..at.checked_add(length)?)?;
    Some(bytes.iter().fold(0, |n, byte| n << 8 | u32::from(*byte)))
}

/// The little-endian number in these bytes.
fn little(bytes: &[u8], at: usize, length: usize) -> Option<u32> {
    let bytes = bytes.get(at..at.checked_add(length)?)?;
    let bytes = bytes.iter().rev();
    Some(bytes.fold(0, |n, byte| n << 8 | u32::from(*byte)))
}

fn png(bytes: &[u8]) -> Option<u64> {
    let header = bytes.get(12..16) == Some(b"IHDR");
    frame(big(bytes, 16, 4)?, big(bytes, 20, 4)?).filter(|_| header)
}

/// The largest size in the file. Decoders don't all skip the same bytes between segments, so
/// following the segments could lead to another size than theirs.
fn jpeg(bytes: &[u8]) -> Option<u64> {
    let sizes = bytes.windows(10).filter(|header| {
        let length = 8 + 3 * u32::from(header[9]);
        matches!(header, [0xff, 0xc0..=0xc2, ..]) && big(header, 2, 2) == Some(length)
    });
    let sizes = sizes.filter_map(|header| frame(big(header, 7, 2)?, big(header, 5, 2)?));
    sizes.max()
}

/// Every frame is decoded at the image's full size, or its own if that's bigger.
fn gif(bytes: &[u8]) -> Option<u64> {
    // The size of the color table that these flags say comes next.
    let colors = |flags: u8| match flags & 0x80 {
        0 => 0,
        _ => 3 << ((flags & 7) + 1),
    };
    let skip_blocks = |mut at: usize| loop {
        match *bytes.get(at)? {
            0 => return Some(at + 1),
            length => at += 1 + usize::from(length),
        }
    };
    let full = frame(little(bytes, 6, 2)?, little(bytes, 8, 2)?)?;
    let mut at = 13 + colors(*bytes.get(10)?);
    let mut pixels = 0_u64;
    loop {
        match bytes.get(at) {
            Some(0x21) => at = skip_blocks(at + 2)?,
            Some(0x2c) => {
                let own = frame(little(bytes, at + 5, 2)?, little(bytes, at + 7, 2)?)?;
                pixels = pixels.saturating_add(full.max(own));
                at = skip_blocks(at + 11 + colors(*bytes.get(at + 9)?))?;
            }
            Some(0x3b) => return (pixels > 0).then_some(pixels),
            _ => return None,
        }
    }
}

/// Every frame is decoded at the image's full size.
fn webp(bytes: &[u8]) -> Option<u64> {
    let (mut at, mut frames, mut largest) = (12_usize, 0_u64, None);
    // A chunk's length can be almost as big as `usize` is in browsers.
    while let Some(name) = at.checked_add(4).and_then(|end| bytes.get(at..end)) {
        let data = at + 8;
        let one_more = |number: Option<u32>| Some(number? + 1);
        let size = match name {
            b"VP8X" => Some((
                one_more(little(bytes, data + 4, 3))?,
                one_more(little(bytes, data + 7, 3))?,
            )),
            b"VP8 " => Some((
                little(bytes, data + 6, 2)? & 0x3fff,
                little(bytes, data + 8, 2)? & 0x3fff,
            )),
            b"VP8L" => {
                let sides = little(bytes, data + 1, 4)?;
                Some(((sides & 0x3fff) + 1, (sides >> 14 & 0x3fff) + 1))
            }
            b"ANMF" => {
                frames += 1;
                Some((
                    one_more(little(bytes, data + 6, 3))?,
                    one_more(little(bytes, data + 9, 3))?,
                ))
            }
            _ => None,
        };
        if let Some((width, height)) = size {
            largest = largest.max(Some(frame(width, height)?));
        }
        // Chunks start at even places.
        let length = little(bytes, at + 4, 4)? as usize;
        at = data.checked_add(length)?.checked_add(length % 2)?;
    }
    Some(largest?.saturating_mul(frames.max(1)))
}

fn image_key(id: &str, number: u64) -> String {
    key(id, &format!("assets/{number}"))
}

impl Store {
    /// Keeps a copy of an image in the project, and returns its number. Numbers aren't used
    /// again, because undoing an image doesn't delete its file, so redo can bring it back.
    pub async fn add_image(&self, id: &str, bytes: &[u8]) -> Result<u64, StoreError> {
        let _lock = self.lock.lock().await;
        self.check_exists(id).await?;
        let folder = key(id, "assets/");
        let files = self.cache.keys(&folder).await?;
        let numbers = files
            .iter()
            .filter_map(|file| file[folder.len()..].parse().ok());
        let last: u64 = numbers.filter(|n| *n < u64::MAX / 2).max().unwrap_or(0);
        self.cache.put(&image_key(id, last + 1), bytes).await?;
        Ok(last + 1)
    }

    /// An image of the project, if its file is there. It may have been changed, so check it.
    pub async fn read_image(&self, id: &str, number: u64) -> Result<Option<Vec<u8>>, StoreError> {
        self.cache.get(&image_key(id, number)).await
    }
}

#[cfg(test)]
mod tests {
    use pollster::block_on;

    use super::*;
    use crate::projects::tests::with_paper;

    fn png_of(width: u32, height: u32) -> Vec<u8> {
        let (width, height) = (width.to_be_bytes(), height.to_be_bytes());
        [b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR", &width[..], &height].concat()
    }

    /// Has `frames` frames, and each is 4 × 4 (if `own` is 4) in an image of this size.
    fn gif_of(width: u16, height: u16, own: u16, frames: usize) -> Vec<u8> {
        let (width, height, own) = (width.to_le_bytes(), height.to_le_bytes(), own.to_le_bytes());
        // Two colors, then an extension before each frame.
        let mut gif = [b"GIF89a", &width[..], &height, &[0x80, 0, 0], &[0; 6]].concat();
        for _ in 0..frames {
            gif.extend([0x21, 0xf9, 2, 0, 0, 0, 0x2c, 0, 0, 0, 0]);
            gif.extend([&own[..], &own, &[0, 2, 1, 0x3b, 0]].concat());
        }
        gif.push(0x3b);
        gif
    }

    fn webp_of(chunks: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
        let mut webp = b"RIFF\0\0\0\0WEBP".to_vec();
        for (name, data) in chunks {
            let length = (data.len() as u32).to_le_bytes();
            webp.extend([&name[..], &length, data].concat());
            webp.extend(vec![0; data.len() % 2]);
        }
        webp
    }

    #[test]
    fn images_are_known_by_their_contents_and_limited_before_decoding() {
        use ImageError::{Bytes, Kind, Pixels};
        assert_eq!(check_image(&png_of(8192, 6000)), Ok(ImageKind::Png));
        assert_eq!(check_image(&png_of(8193, 1)), Err(Pixels));
        assert_eq!(check_image(&png_of(8192, 8192)), Err(Pixels));
        assert_eq!(check_image(&png_of(0, 5)), Err(Kind));
        let mut large = png_of(1, 1);
        large.resize(MOST_BYTES + 1, 0);
        assert_eq!(check_image(&large), Err(Bytes));

        // Another segment comes first. After the height and the width, it has one component.
        let jpeg = |height: [u8; 2]| {
            let start = [
                0xff, 0xd8, 0xff, 0xe0, 0, 4, 0xff, 0xc0, 0xff, 0xff, 0xc2, 0, 11, 8,
            ];
            [&start[..], &height, &[0, 9, 1]].concat()
        };
        assert_eq!(check_image(&jpeg([0, 9])), Ok(ImageKind::Jpeg));
        assert_eq!(check_image(&jpeg([0xff, 0xff])), Err(Pixels));
        assert_eq!(check_image(&[0xff, 0xd8, 0xff, 0xda, 0, 0]), Err(Kind));

        assert_eq!(check_image(&gif_of(1000, 1000, 4, 50)), Ok(ImageKind::Gif));
        assert_eq!(check_image(&gif_of(1000, 1000, 4, 51)), Err(Pixels));
        assert_eq!(check_image(&gif_of(4, 4, 9000, 1)), Err(Pixels));
        assert_eq!(check_image(&gif_of(4, 4, 4, 0)), Err(Kind));

        // Each side in these is one less than its length: 1000 here.
        let full: &[u8] = &[2, 0, 0, 0, 0xe7, 3, 0, 0xe7, 3, 0];
        let animated = |frames| {
            let small = ("ANMF".as_bytes().try_into().unwrap(), &[0; 13][..]);
            let mut chunks = vec![(b"VP8X", full)];
            chunks.extend(vec![small; frames]);
            webp_of(&chunks)
        };
        assert_eq!(check_image(&animated(50)), Ok(ImageKind::Webp));
        assert_eq!(check_image(&animated(51)), Err(Pixels));
        let lossy = |side| webp_of(&[(b"VP8 ", &[0, 0, 0, 0x9d, 1, 0x2a, 1, 0, 1, side])]);
        assert_eq!(check_image(&lossy(0x1f)), Ok(ImageKind::Webp));
        assert_eq!(check_image(&lossy(0x3f)), Err(Pixels));
        let lossless = webp_of(&[(b"VP8L", &[0x2f, 0xff, 0x3f, 0, 0])]);
        assert_eq!(check_image(&lossless), Err(Pixels));

        // Whatever their name says. And a cut off file is never a panic.
        for other in [
            &b"<svg xmlns=\"\"/>"[..],
            b"<?xml?><svg/>",
            b"BM",
            b"%PDF",
            b"",
        ] {
            assert_eq!(check_image(other), Err(Kind));
        }
        for whole in [png_of(1, 1), jpeg([0, 1]), gif_of(4, 4, 4, 2), animated(2)] {
            for end in 0..whole.len() {
                check_image(&whole[..end]).ok();
            }
        }
    }

    #[test]
    fn a_jpegs_largest_size_counts_wherever_its_header_is() {
        // Its length, 8 bits per color, the height and the width, and one component.
        let size = |marker, side: u16| {
            let side = side.to_be_bytes();
            let start = [0xff, marker, 0, 11, 8];
            [&start[..], &side, &side, &[1, 1, 0x11, 0]].concat()
        };
        let jpeg = |parts: &[&[u8]]| [&[0xff, 0xd8][..], &parts.concat()].concat();
        // Decoders skip `FF 00`. Followed as a segment, it leads to the small header.
        let trick = |large: Vec<u8>| jpeg(&[&[0xff, 0, 0, 15], &large, &size(0xc0, 9)]);
        assert_eq!(
            check_image(&trick(size(0xc0, 9000))),
            Err(ImageError::Pixels)
        );
        for marker in [0xc0, 0xc1, 0xc2] {
            // Ordinary files, with an Exif thumbnail that has its own size.
            let exif = |side| [&[0xff, 0xe1, 0, 15][..], &size(0xc0, side)].concat();
            let photo = jpeg(&[&exif(160), &size(marker, 4000)]);
            assert_eq!(check_image(&photo), Ok(ImageKind::Jpeg));
            let photo = jpeg(&[&exif(160), &size(marker, 9000)]);
            assert_eq!(check_image(&photo), Err(ImageError::Pixels));
        }
        // Its length is for two components, but it has one.
        let mut invalid = size(0xc0, 9);
        invalid[3] = 14;
        assert_eq!(check_image(&jpeg(&[&invalid])), Err(ImageError::Kind));
    }

    #[test]
    fn an_image_is_numbered_once_and_belongs_to_the_project() {
        let (store, meta) = with_paper("images");
        block_on(async {
            let id = store.create_project(&meta, "", "", 5).await.unwrap();
            // The size is also in the project's details, which changes their own size once.
            store.refresh_size(&id).await.unwrap();
            let before = store.refresh_size(&id).await.unwrap().size.unwrap();
            assert_eq!(store.add_image(&id, b"one").await.unwrap(), 1);
            assert_eq!(store.add_image(&id, b"two").await.unwrap(), 2);
            let after = store.refresh_size(&id).await.unwrap().size.unwrap();
            assert_eq!(after, before + 6);

            let copy = store.duplicate_project(&id, 6).await.unwrap();
            let two = Some(b"two".to_vec());
            assert_eq!(store.read_image(&copy, 2).await.unwrap(), two);
            assert_eq!(store.add_image(&copy, b"three").await.unwrap(), 3);
            assert_eq!(store.read_image(&id, 3).await.unwrap(), None);

            let trashed = store.trash_project(&id).await.unwrap();
            assert_eq!(store.read_image(&id, 2).await.unwrap(), None);
            assert!(store.add_image(&id, b"late").await.is_err());
            store.restore_project(&trashed).await.unwrap();
            assert_eq!(store.read_image(&id, 2).await.unwrap(), two);
        });
        std::fs::remove_dir_all(store.cache().root()).unwrap();
    }
}
