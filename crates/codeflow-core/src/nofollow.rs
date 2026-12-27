//! Reads of an already opened file with a size limit.

use std::io::Read;

/// Read the whole of `file`, but never more than `limit` bytes into memory.
///
/// It reads at most `limit + 1` bytes, so a file of exactly `limit` bytes
/// passes and a larger one is refused without being read to its end.
///
/// # Errors
/// Returns the error kind `InvalidData` with the text "the file is larger
/// than `<limit>` bytes" when the file holds more than `limit` bytes, and
/// any error of the read itself.
pub fn read_at_most(file: &mut std::fs::File, limit: u64) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    Read::take(&mut *file, limit.saturating_add(1)).read_to_end(&mut bytes)?;
    if u64::try_from(bytes.len()).map_or(true, |read| read > limit) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("the file is larger than {limit} bytes"),
        ));
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::read_at_most;
    use std::io::Write;

    fn file_of(size: usize) -> std::fs::File {
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(&vec![b'x'; size]).unwrap();
        std::io::Seek::rewind(&mut file).unwrap();
        file
    }

    #[test]
    fn a_file_of_the_limit_is_read_whole() {
        assert_eq!(read_at_most(&mut file_of(16), 16).unwrap().len(), 16);
        assert_eq!(read_at_most(&mut file_of(0), 16).unwrap().len(), 0);
    }

    #[test]
    fn a_larger_file_is_refused_as_invalid_data() {
        let error = read_at_most(&mut file_of(17), 16).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
        assert_eq!(error.to_string(), "the file is larger than 16 bytes");
    }
}
