// Copyright 2023 System76 <info@system76.com>
// SPDX-License-Identifier: GPL-3.0-only

//! Off-thread decoding and downscaling of screenshot images.
//!
//! Adapted from cosmic-files' `large_image.rs`: raster screenshots are decoded
//! to RGBA and downscaled to roughly the on-screen display size, so
//! the UI thread never decodes a multi-megapixel PNG mid-frame when the gallery
//! switches images.

use std::{io::Cursor, path::Path, sync::OnceLock, time::Duration};

use tokio::sync::Semaphore;

/// A server that is silent for this long must not keep the other pictures waiting
const TIMEOUT: Duration = Duration::from_secs(20);

/// One client for all pictures, so that they share connections and certificates
pub fn client() -> reqwest::Result<reqwest::Client> {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    if let Some(client) = CLIENT.get() {
        return Ok(client.clone());
    }
    let client = reqwest::Client::builder()
        .connect_timeout(TIMEOUT)
        .read_timeout(TIMEOUT)
        .build()?;
    Ok(CLIENT.get_or_init(|| client).clone())
}

/// Downloads of screenshots at the same time
pub static DOWNLOADS: Semaphore = Semaphore::const_new(2);

/// Screenshots that are decoded at the same time. Each takes several megabytes and a whole core.
pub static DECODERS: Semaphore = Semaphore::const_new(2);

/// Screenshots of an application that are loaded before the user looks for more
const FIRST: usize = 4;

/// The screenshots to load when the page of an application opens
pub fn first_wanted(count: usize) -> Vec<usize> {
    (0..count.min(FIRST)).collect()
}

/// The shown screenshot and its neighbours, which a swipe reaches in either direction
pub fn wanted_around(shown: usize, count: usize) -> Vec<usize> {
    if count == 0 {
        return Vec::new();
    }
    vec![shown, (shown + 1) % count, (shown + count - 1) % count]
}

/// Decode at up to this multiple of the display size, so the image still looks
/// crisp if the window grows a little or the GPU upscales slightly.
const DISPLAY_SCALE_FACTOR: f32 = 1.5;

fn calculate_target_dimensions(
    image_width: u32,
    image_height: u32,
    display_width: u32,
    display_height: u32,
) -> Option<(u32, u32)> {
    let target_width = (display_width as f32 * DISPLAY_SCALE_FACTOR) as u32;
    let target_height = (display_height as f32 * DISPLAY_SCALE_FACTOR) as u32;

    if target_width == 0 || target_height == 0 {
        return None;
    }
    if image_width <= target_width && image_height <= target_height {
        return None;
    }

    let image_aspect = image_width as f32 / image_height as f32;
    let target_aspect = target_width as f32 / target_height as f32;

    let (new_width, new_height) = if image_aspect > target_aspect {
        (target_width, (target_width as f32 / image_aspect) as u32)
    } else {
        ((target_height as f32 * image_aspect) as u32, target_height)
    };

    Some((new_width.max(1), new_height.max(1)))
}

pub fn decode_scaled(
    data: &[u8],
    display_width: u32,
    display_height: u32,
) -> Option<(u32, u32, Vec<u8>)> {
    let reader = image::ImageReader::new(Cursor::new(data))
        .with_guessed_format()
        .ok()?;
    let img = reader.decode().ok()?;
    let rgba = img.into_rgba8();
    let (orig_width, orig_height) = (rgba.width(), rgba.height());

    match calculate_target_dimensions(orig_width, orig_height, display_width, display_height) {
        Some((target_w, target_h)) => {
            // Lanczos3 for high-quality downsampling
            let resized = image::imageops::resize(
                &rgba,
                target_w,
                target_h,
                // Sharp enough, as it averages over all pixels and the reduction is small
                image::imageops::FilterType::Triangle,
            );
            let (w, h) = (resized.width(), resized.height());
            Some((w, h, resized.into_raw()))
        }
        None => Some((orig_width, orig_height, rgba.into_raw())),
    }
}

/// Decode an icon and make it as small as it is shown. `None` for a vector graphic or a broken file.
pub fn decode_icon(path: &Path, size: u32) -> Option<(u32, u32, Vec<u8>)> {
    let reader = image::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?;
    let mut rgba = reader.decode().ok()?.into_rgba8();
    let largest = rgba.width().max(rgba.height());
    if largest > size {
        // Transparent pixels have a color, too, which must not get into the edges
        for pixel in rgba.pixels_mut() {
            let alpha = u16::from(pixel[3]);
            for color in &mut pixel.0[..3] {
                *color = ((u16::from(*color) * alpha + 127) / 255) as u8;
            }
        }
        let part = |length: u32| (length * size / largest).max(1);
        let (width, height) = (part(rgba.width()), part(rgba.height()));
        rgba = image::imageops::resize(&rgba, width, height, image::imageops::FilterType::Lanczos3);
        for pixel in rgba.pixels_mut() {
            let alpha = u16::from(pixel[3]).max(1);
            for color in &mut pixel.0[..3] {
                *color = ((u16::from(*color) * 255 + alpha / 2) / alpha).min(255) as u8;
            }
        }
    }
    Some((rgba.width(), rgba.height(), rgba.into_raw()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wants_what_can_be_seen_next() {
        assert_eq!(first_wanted(2), [0, 1]);
        assert_eq!(first_wanted(20), [0, 1, 2, 3]);
        assert_eq!(wanted_around(0, 6), [0, 1, 5]);
        assert_eq!(wanted_around(5, 6), [5, 0, 4]);
        assert_eq!(wanted_around(0, 1), [0, 0, 0]);
        assert!(wanted_around(0, 0).is_empty());
    }

    #[test]
    fn decodes_in_the_size_of_the_display() {
        let mut png = Vec::new();
        image::RgbaImage::from_pixel(1200, 600, image::Rgba([10, 20, 30, 255]))
            .write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let (width, height, rgba) = decode_scaled(&png, 1280, 200).unwrap();
        assert_eq!((width, height), (600, 300));
        assert_eq!(rgba.len(), 600 * 300 * 4);
        assert_eq!(rgba[..4], [10, 20, 30, 255]);
        // Never enlarged
        assert_eq!(decode_scaled(&png, 1920, 1200).unwrap().0, 1200);
        assert!(decode_scaled(b"no picture", 100, 100).is_none());
    }

    #[test]
    fn icons_shrink_without_dark_edges() {
        let path = std::env::temp_dir().join(format!("store-icon-{}.png", std::process::id()));
        // The left half is white, the right half is transparent black
        let icon = image::RgbaImage::from_fn(128, 128, |x, _| {
            image::Rgba(if x < 61 { [255; 4] } else { [0; 4] })
        });
        icon.save(&path).unwrap();
        let (width, height, rgba) = decode_icon(&path, 96).unwrap();
        let same = decode_icon(&path, 256).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!((width, height), (96, 96));
        assert_eq!(rgba.len(), 96 * 96 * 4);
        for pixel in rgba.chunks_exact(4).filter(|x| x[3] > 16) {
            assert!(pixel[0] > 230, "dark edge: {pixel:?}");
        }
        assert_eq!(same, (128, 128, icon.into_raw()));
        assert!(decode_icon(&path, 96).is_none());
    }
}
