//! A picture of a signature, from the file the user chose to plain pixels (SM7 A-14, A-16). Only the pixels are kept:
//! no name, path, colour profile or other metadata. The picture stays in this process until another is chosen, it is
//! put away, or the app closes; it is never written anywhere on its own (A-21). No message here names the file.
use crate::fill_items::{FillImage, MAX_IMAGE_PIXELS, MAX_IMAGE_SIDE};
use serde::Serialize;
use std::{fs::File, io::Read, path::Path, sync::{Arc, Mutex, PoisonError}};

pub(crate) const MAX_FILE_BYTES: u64 = 10 * 1024 * 1024;
/// What a picture is reduced to: 400 dots per inch for a signature three inches wide. Every edit writes all pictures
/// to the recovery record, so a larger one would only make editing slower.
const SIDE: u32 = 1_200;
const PIXELS: u64 = 600_000;
const _: () = assert!(SIDE <= MAX_IMAGE_SIDE && PIXELS <= MAX_IMAGE_PIXELS);

/// The chosen picture: its name for `place_mark`, and its size in pixels.
#[derive(Clone, Debug, Serialize)]
pub struct SignaturePicture { pub picture: String, pub width: u32, pub height: u32 }

struct Held { name: String, image: Arc<FillImage>, preview: Vec<u8> }
#[derive(Default)]
pub struct SignaturePictures(Mutex<Option<Held>>);

impl SignaturePictures {
    fn held(&self) -> std::sync::MutexGuard<'_, Option<Held>> { self.0.lock().unwrap_or_else(PoisonError::into_inner) }
    /// Reads the picture at `path` and holds it in place of the one before.
    pub(crate) fn choose(&self, path: &Path) -> Result<SignaturePicture, String> {
        let (image, preview) = read(path)?;
        let (width, height) = image.size();
        let name = crate::comments::new_id()?;
        *self.held() = Some(Held { name: name.clone(), image: Arc::new(image), preview });
        Ok(SignaturePicture { picture: name, width, height })
    }
    pub(crate) fn get(&self, name: &str) -> Result<Arc<FillImage>, String> { self.with(name, |held| held.image.clone()) }
    /// The picture as a PNG, for the window to show.
    pub(crate) fn preview(&self, name: &str) -> Result<Vec<u8>, String> { self.with(name, |held| held.preview.clone()) }
    fn with<T>(&self, name: &str, take: impl FnOnce(&Held) -> T) -> Result<T, String> { self.held().as_ref().filter(|held| held.name == name).map(take).ok_or_else(|| "Choose the signature picture again.".into()) }
    pub(crate) fn forget(&self) { self.held().take(); }
}

fn read(path: &Path) -> Result<(FillImage, Vec<u8>), String> {
    let unreadable = |_| "The picture could not be read.".to_owned();
    let file = File::open(path).map_err(unreadable)?;
    if !file.metadata().map_err(unreadable)?.is_file() { return Err("The picture could not be read.".into()); }
    let mut bytes = Vec::new();
    file.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes).map_err(unreadable)?;
    if bytes.len() as u64 > MAX_FILE_BYTES { return Err("The picture is larger than 10 MB. Choose a smaller one.".into()); }
    prepare(bytes)
}

/// The stored picture and its preview from a PNG or JPEG file's bytes. Its kind, frames and dimensions are checked
/// before it is decoded.
fn prepare(bytes: Vec<u8>) -> Result<(FillImage, Vec<u8>), String> {
    let source = crate::image_pdf::decode(bytes)?.into_rgba8();
    let mut limit = (SIDE, PIXELS);
    loop {
        let (width, height) = reduced(source.dimensions(), limit);
        let pixels = scaled(source.as_raw(), source.dimensions(), (width, height));
        if pixels.chunks_exact(4).all(|pixel| pixel[3] == 0) { return Err("The picture is empty: every part of it is transparent.".into()); }
        match FillImage::from_rgba(width, height, &pixels) {
            Ok(image) => {
                let mut preview = Vec::new();
                image::ImageEncoder::write_image(image::codecs::png::PngEncoder::new(&mut preview), &pixels, width, height, image::ExtendedColorType::Rgba8).map_err(|_| "The picture could not be shown.")?;
                return Ok((image, preview));
            }
            // Noise barely compresses: a photograph can need fewer pixels than the limit to fit.
            Err(_) if width.max(height) > 200 => limit = (width.max(height) * 3 / 4, PIXELS),
            Err(error) => return Err(error),
        }
    }
}

/// The largest size with the same proportions within the limits; never larger than the source.
fn reduced((width, height): (u32, u32), (side, pixels): (u32, u64)) -> (u32, u32) {
    let (w, h) = (f64::from(width), f64::from(height));
    let scale = (f64::from(side) / w.max(h)).min((pixels as f64 / (w * h)).sqrt()).min(1.0);
    (((w * scale) as u32).max(1), ((h * scale) as u32).max(1))
}

/// Each new pixel is the average of the pixels it covers, weighted by their opacity, so the colour under a clear pixel
/// does not leave an edge around the ink.
fn scaled(source: &[u8], (width, height): (u32, u32), (to_width, to_height): (u32, u32)) -> Vec<u8> {
    if (width, height) == (to_width, to_height) { return source.to_vec(); }
    let span = |index: u32, from: u32, to: u32| { let at = |index: u32| (u64::from(index) * u64::from(from) / u64::from(to)) as usize; let start = at(index); start..at(index + 1).max(start + 1) };
    let mut output = Vec::with_capacity(to_width as usize * to_height as usize * 4);
    for y in 0..to_height {
        for x in 0..to_width {
            let (mut sums, mut opacity, mut count) = ([0u64; 3], 0u64, 0u64);
            for row in span(y, height, to_height) {
                for column in span(x, width, to_width) {
                    let at = (row * width as usize + column) * 4;
                    let alpha = u64::from(source[at + 3]);
                    for (sum, value) in sums.iter_mut().zip(&source[at..at + 3]) { *sum += u64::from(*value) * alpha; }
                    opacity += alpha; count += 1;
                }
            }
            output.extend(sums.map(|sum| (sum + opacity / 2).checked_div(opacity).unwrap_or(255) as u8));
            output.push(((opacity + count / 2) / count) as u8);
        }
    }
    output
}

#[cfg(test)]
#[path = "signature_picture_tests.rs"]
mod tests;
