use std::{
    fs::File,
    io::{self, BufRead, BufReader, ErrorKind, Read},
    path::Path,
};

use ruzstd::decoding::{
    BlockDecodingStrategy, FrameDecoder,
    errors::{FrameDecoderError, ReadFrameHeaderError},
};

pub(super) fn open(path: &Path) -> io::Result<impl BufRead> {
    let mut source = BufReader::new(File::open(path)?);
    if source.fill_buf()?.is_empty() {
        return Err(ErrorKind::UnexpectedEof.into());
    }
    Ok(BufReader::new(ArchiveReader {
        source,
        frame: FrameDecoder::new(),
        decoded: 0,
    }))
}

// A JSONL line can span multiple Zstandard frames. Only report EOF to the
// transcript scanner after the last frame has been drained and checked.
struct ArchiveReader {
    source: BufReader<File>,
    frame: FrameDecoder,
    decoded: u64,
}

impl Read for ArchiveReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        while !buf.is_empty() && self.frame.can_collect() == 0 {
            if self.frame.is_finished() {
                self.verify_frame()?;
                if !self.next_frame()? {
                    return Ok(0);
                }
            }
            self.frame
                .decode_blocks(&mut self.source, BlockDecodingStrategy::UptoBlocks(1))
                .map_err(|error| io::Error::new(ErrorKind::InvalidData, error))?;
        }
        let count = self.frame.read(buf)?;
        self.decoded += count as u64;
        Ok(count)
    }
}

impl ArchiveReader {
    fn verify_frame(&self) -> io::Result<()> {
        // ruzstd reports zero when the frame omits its uncompressed size.
        let expected = self.frame.content_size();
        if expected != 0 && expected != self.decoded {
            return Err(io::Error::new(ErrorKind::InvalidData, "Zstd size mismatch"));
        }
        if let Some(checksum) = self.frame.get_checksum_from_data()
            && self.frame.get_calculated_checksum() != Some(checksum)
        {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                "Zstd checksum mismatch",
            ));
        }
        Ok(())
    }

    fn next_frame(&mut self) -> io::Result<bool> {
        while !self.source.fill_buf()?.is_empty() {
            match self.frame.reset(&mut self.source) {
                Ok(()) => {
                    self.decoded = 0;
                    return Ok(true);
                }
                Err(FrameDecoderError::ReadFrameHeaderError(ReadFrameHeaderError::SkipFrame {
                    length,
                    ..
                })) => {
                    let length = u64::from(length);
                    let mut metadata = self.source.by_ref().take(length);
                    if io::copy(&mut metadata, &mut io::sink())? != length {
                        return Err(ErrorKind::UnexpectedEof.into());
                    }
                }
                Err(error) => return Err(io::Error::new(ErrorKind::InvalidData, error)),
            }
        }
        Ok(false)
    }
}
