use std::{
    io::{self, Cursor, Write},
    num::NonZeroU32,
    path::PathBuf,
    sync::Arc,
};

use clipboard_win::{Clipboard, formats, get, raw};
use ice::client::MAX_ATTACHMENT_BYTES;
use image::{DynamicImage, ImageDecoder, ImageFormat, Limits, codecs::bmp::BmpDecoder};

use super::DraftFile;
pub fn write_text(text: &str, html: Option<&str>) -> io::Result<()> {
    let _clipboard = Clipboard::new_attempts(10).map_err(io::Error::other)?;
    raw::set_string(text).map_err(io::Error::other)?;
    if let Some(html) = html {
        let format = raw::register_format("HTML Format").ok_or_else(io::Error::last_os_error)?;
        raw::set_html(format.get(), html).map_err(io::Error::other)?;
    }
    Ok(())
}

pub fn write_image(image: &image::RgbImage) -> io::Result<()> {
    let mut png = Cursor::new(Vec::new());
    let mut bmp = Cursor::new(Vec::new());
    image
        .write_to(&mut png, ImageFormat::Png)
        .map_err(io::Error::other)?;
    image
        .write_to(&mut bmp, ImageFormat::Bmp)
        .map_err(io::Error::other)?;
    let format = raw::register_format("PNG").ok_or_else(io::Error::last_os_error)?;
    let _clipboard = Clipboard::new_attempts(10).map_err(io::Error::other)?;
    raw::empty().map_err(io::Error::other)?;
    raw::set_without_clear(format.get(), png.get_ref()).map_err(io::Error::other)?;
    // Windows applications that cannot paste PNG expect a headerless BMP.
    raw::set_without_clear(formats::CF_DIB, &bmp.get_ref()[14..]).map_err(io::Error::other)
}

#[derive(Clone, Copy, Debug)]
pub struct Source {
    format: u32,
    sequence: Option<NonZeroU32>,
}

impl Source {
    pub fn available() -> Option<Self> {
        let sequence = raw::seq_num();
        let format = [
            Some(formats::CF_HDROP),
            raw::register_format("PNG").map(NonZeroU32::get),
            Some(formats::CF_DIBV5),
            Some(formats::CF_DIB),
        ]
        .into_iter()
        .flatten()
        .find(|format| raw::is_format_avail(*format))?;
        Some(Self { format, sequence })
    }

    pub fn read(self) -> io::Result<Vec<DraftFile>> {
        let clipboard = Clipboard::new_attempts(10).map_err(io::Error::other)?;
        if raw::seq_num() != self.sequence {
            return Err(io::Error::other("Clipboard changed. Paste again."));
        }
        if self.format == formats::CF_HDROP {
            let files: Vec<PathBuf> = get(formats::FileList).map_err(io::Error::other)?;
            return Ok(files.into_iter().map(DraftFile::Selected).collect());
        }
        let dib = matches!(self.format, formats::CF_DIB | formats::CF_DIBV5);
        // A DIB stores uncompressed pixels. The attachment limit applies to its encoded PNG.
        let max_input = if dib {
            128 * 1024 * 1024
        } else {
            MAX_ATTACHMENT_BYTES
        };
        if raw::size(self.format).is_some_and(|n| n.get() as u64 > max_input) {
            return Err(io::Error::other("Clipboard image is too large."));
        }
        let bytes: Vec<u8> = get(formats::RawData(self.format)).map_err(io::Error::other)?;
        drop(clipboard);
        let file = store_image(&bytes, dib)?;
        Ok(vec![DraftFile::Pasted(Arc::new(file))])
    }
}

fn store_image(bytes: &[u8], dib: bool) -> io::Result<tempfile::TempPath> {
    let mut file = tempfile::Builder::new()
        .prefix("pasted-")
        .suffix(".png")
        .tempfile()?;
    if dib {
        let mut decoder =
            BmpDecoder::new_without_file_header(Cursor::new(bytes)).map_err(io::Error::other)?;
        let mut limits = Limits::default();
        limits.max_image_width = Some(8192);
        limits.max_image_height = Some(8192);
        limits.max_alloc = Some(128 * 1024 * 1024);
        decoder.set_limits(limits).map_err(io::Error::other)?;
        DynamicImage::from_decoder(decoder)
            .and_then(|pixels| pixels.write_to(file.as_file_mut(), ImageFormat::Png))
            .map_err(io::Error::other)?;
    } else {
        file.write_all(bytes)?;
    }
    if file.as_file().metadata()?.len() > MAX_ATTACHMENT_BYTES {
        return Err(io::Error::other("Clipboard image exceeds 16 MiB."));
    }
    Ok(file.into_temp_path())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clipboard_png_and_windows_dib_become_sendable_draft_files()
    -> Result<(), Box<dyn std::error::Error>> {
        let pixels = image::RgbImage::from_pixel(3, 2, image::Rgb([17, 129, 241]));
        for format in [ImageFormat::Bmp, ImageFormat::Png] {
            let mut encoded = Cursor::new(Vec::new());
            pixels.write_to(&mut encoded, format)?;
            // CF_DIB is a BMP without its 14-byte BITMAPFILEHEADER.
            let bytes = encoded.into_inner();
            let file = match format {
                ImageFormat::Bmp => store_image(&bytes[14..], true)?,
                _ => store_image(&bytes, false)?,
            };
            let file = DraftFile::Pasted(Arc::new(file));
            let path = file.path().to_owned();
            let pending_send = file.clone();
            drop(file);
            assert_eq!(image::open(pending_send.path())?.to_rgb8(), pixels);
            drop(pending_send);
            assert!(!path.exists());
        }
        Ok(())
    }
}
