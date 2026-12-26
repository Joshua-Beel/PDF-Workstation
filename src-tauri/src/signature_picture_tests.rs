use super::*;
use image::{codecs::{jpeg::JpegEncoder, png::PngEncoder}, ExtendedColorType::{Rgb8, Rgba8}, ImageEncoder};

fn png(width: u32, height: u32, pixel: impl Fn(u32, u32) -> [u8; 4]) -> Vec<u8> {
    let pixels: Vec<u8> = (0..height).flat_map(|y| (0..width).map(move |x| (x, y))).flat_map(|(x, y)| pixel(x, y)).collect();
    let mut bytes = Vec::new(); PngEncoder::new(&mut bytes).write_image(&pixels, width, height, Rgba8).unwrap(); bytes
}
fn crc(bytes: &[u8]) -> u32 { !bytes.iter().fold(!0u32, |crc, byte| (0..8).fold(crc ^ u32::from(*byte), |crc, _| if crc & 1 == 1 { crc >> 1 ^ 0xedb8_8320 } else { crc >> 1 })) }
fn chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> { let body = [kind.as_slice(), data].concat(); [&(data.len() as u32).to_be_bytes(), body.as_slice(), &crc(&body).to_be_bytes()].concat() }
/// `png` with more chunks after its header.
fn with_chunks(png: &[u8], chunks: &[Vec<u8>]) -> Vec<u8> { [&png[..33], &chunks.concat(), &png[33..]].concat() }
fn pixels(image: &FillImage) -> (Vec<u8>, Option<Vec<u8>>) { let plain = |data: &[u8]| crate::fill_content::inflate(data, 8_000_000).unwrap(); (plain(image.rgb()), image.alpha().map(plain)) }
fn holds(bytes: &[u8], part: &[u8]) -> bool { bytes.windows(part.len()).any(|window| window == part) }

/// A-14: each limit, at and just over it, checked before the picture is decoded.
#[test]
fn only_a_whole_single_png_or_jpeg_within_the_limits_is_read() {
    let good = png(4, 2, |x, y| [x as u8 * 60, y as u8 * 90, 7, 255]);
    let (image, preview) = prepare(good.clone()).unwrap();
    assert_eq!(image.size(), (4, 2)); assert!(image.alpha().is_none() && preview.starts_with(b"\x89PNG"));
    let folder = tempfile::tempdir().unwrap(); let path = folder.path().join("Private Name.png");
    let pictures = SignaturePictures::default();
    let sized = |length: u64| { let file = std::fs::File::create(&path).unwrap(); file.set_len(length).unwrap(); pictures.choose(&path).unwrap_err() };
    assert!(sized(MAX_FILE_BYTES + 1).contains("10 MB") && !sized(MAX_FILE_BYTES).contains("10 MB"));
    for error in [pictures.choose(&folder.path().join("missing Private Name.png")).unwrap_err(), pictures.choose(folder.path()).unwrap_err()] { assert!(!error.contains("Private"), "{error}"); }

    // A small file that claims 60,000 by 60,000 pixels, and one just over 32 megapixels.
    let claim = |width: u32, height: u32| { let mut header = Vec::from(width.to_be_bytes()); header.extend(height.to_be_bytes()); header.extend([8, 6, 0, 0, 0]); [b"\x89PNG\r\n\x1a\n".as_slice(), &chunk(b"IHDR", &header), &chunk(b"IDAT", b"\x78\x9c\x03\x00\x00\x00\x00\x01"), &chunk(b"IEND", b"")].concat() };
    let started = std::time::Instant::now();
    for huge in [claim(60_000, 60_000), claim(8_000, 4_001)] { assert!(prepare(huge).is_err()); }
    assert!(started.elapsed() < std::time::Duration::from_secs(5));
    let animated = with_chunks(&good, &[chunk(b"acTL", &[0, 0, 0, 2, 0, 0, 0, 0])]);
    for (name, bytes) in [("cut short", good[..good.len() - 20].to_vec()), ("animated", animated), ("two pictures", [good.clone(), good.clone()].concat()), ("GIF", b"GIF89a\x01\x00\x01\x00\x00\x00\x00;".to_vec()), ("BMP", b"BM\x3a\x00\x00\x00".to_vec()), ("SVG", b"<svg/>".to_vec()), ("empty", Vec::new())] {
        assert!(prepare(bytes).is_err(), "{name}");
    }
    assert!(prepare(png(3, 3, |_, _| [9, 9, 9, 0])).err().unwrap().contains("transparent"));
}

/// A large picture is scaled down, keeping its proportions, and noise is scaled until it fits.
#[test]
fn a_large_picture_is_scaled_down() {
    let ink = |x: u32, y: u32| if (x / 50 + y / 50) % 2 == 0 { [10, 20, 120, 255] } else { [255, 0, 0, 0] };
    let (image, _) = prepare(png(3_000, 1_000, ink)).unwrap();
    assert_eq!(image.size(), (1_200, 400));
    let (colours, opacity) = pixels(&image);
    let opacity = opacity.unwrap();
    // The red under the clear parts must not tint the edges of the ink.
    for (colour, opacity) in colours.chunks_exact(3).zip(&opacity) { assert!(if *opacity == 0 { colour == [255; 3] } else { colour == [10, 20, 120] }, "{colour:?} {opacity}"); }
    assert_eq!(prepare(png(1_100, 1_000, ink)).unwrap().0.size(), (812, 738));
    let mut seed = 9u32; let noise: Vec<u8> = (0..1_500 * 1_200 * 3).map(|_| { seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5; (seed >> 8) as u8 }).collect();
    let mut bytes = Vec::new(); JpegEncoder::new_with_quality(&mut bytes, 90).write_image(&noise, 1_500, 1_200, Rgb8).unwrap();
    let (image, _) = prepare(bytes).unwrap(); assert!(image.stored_bytes() <= crate::fill_items::MAX_IMAGE_BYTES && image.size().0 >= 400, "{:?}", image.size());
    assert_eq!(scaled(&[0, 0, 0, 255, 200, 100, 50, 255], (2, 1), (1, 1)), [100, 50, 25, 255]);
}

/// A-16: nothing but the pixels is left of a picture with a description, a place, a colour profile and an editor's
/// data, in either format. A turned photograph is turned upright first.
#[test]
fn metadata_is_not_kept() {
    // EXIF: orientation 6 (turn clockwise) and a description.
    let mut exif = b"II*\0\x08\0\0\0\x02\0".to_vec();
    exif.extend(b"\x12\x01\x03\0\x01\0\0\0\x06\0\0\0"); exif.extend(b"\x0e\x01\x02\0\x0d\0\0\0\x26\0\0\0"); exif.extend(b"\0\0\0\0"); exif.extend(b"EXIF-SECRET \0");
    let segment = |marker: u8, data: &[u8]| [&[0xff, marker], ((data.len() + 2) as u16).to_be_bytes().as_slice(), data].concat();
    let mut jpeg = Vec::new(); JpegEncoder::new(&mut jpeg).write_image(&[200u8; 8 * 4 * 3], 8, 4, Rgb8).unwrap();
    let jpeg = [&jpeg[..2], &segment(0xe1, &[b"Exif\0\0".as_slice(), &exif].concat()), &segment(0xe1, b"http://ns.adobe.com/xap/1.0/\0<x>XMP-SECRET</x>"), &segment(0xe2, b"ICC_PROFILE\0\x01\x01ICC-SECRET"), &segment(0xfe, b"COMMENT-SECRET"), &jpeg[2..]].concat();
    let png = with_chunks(&png(8, 4, |_, _| [200, 200, 200, 255]), &[chunk(b"tEXt", b"Author\0TEXT-SECRET"), chunk(b"iTXt", b"XML:com.adobe.xmp\0\0\0\0\0XMP-SECRET"), chunk(b"eXIf", &exif)]);
    for (name, bytes, size) in [("jpeg", jpeg, (4, 8)), ("png", png, (4, 8))] {
        assert!(holds(&bytes, b"SECRET"));
        let (image, preview) = prepare(bytes).unwrap();
        let (colours, opacity) = pixels(&image);
        assert_eq!(image.size(), size, "{name}"); assert!(colours.iter().all(|value| value.abs_diff(200) < 4) && opacity.is_none());
        for part in [b"SECRET".as_slice(), b"eXIf", b"tEXt", b"iCCP", b"Exif"] { assert!(![image.rgb(), &preview, &colours].iter().any(|bytes| holds(bytes, part)), "{name}"); }
    }
}

/// A-21: one picture is held, by a name that says nothing, until another is chosen or it is put away.
#[test]
fn one_picture_is_held_and_can_be_put_away() {
    let folder = tempfile::tempdir().unwrap(); let path = folder.path().join("Private.png"); std::fs::write(&path, png(3, 2, |_, _| [1, 2, 3, 255])).unwrap();
    let pictures = SignaturePictures::default();
    let first = pictures.choose(&path).unwrap(); assert_eq!((first.width, first.height), (3, 2)); assert!(!format!("{first:?}").contains("Private"));
    let held = pictures.get(&first.picture).unwrap(); assert!(pictures.preview(&first.picture).unwrap().starts_with(b"\x89PNG"));
    let second = pictures.choose(&path).unwrap(); assert_ne!(first.picture, second.picture);
    assert!(pictures.get(&first.picture).is_err() && pictures.preview(&first.picture).is_err());
    std::fs::write(&path, b"no picture").unwrap(); assert!(pictures.choose(&path).is_err()); assert!(pictures.get(&second.picture).is_ok(), "a refused file leaves the chosen one");
    pictures.forget(); assert!(pictures.get(&second.picture).is_err()); assert_eq!(held.size(), (3, 2));
    assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 1);
}
