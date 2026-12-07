use std::fs::File;
use std::io::{BufRead, BufReader, Cursor, Read};
use std::path::Path;

const ZSTD_MAGIC: u32 = 0xFD2F_B528;
const MAX_DECOMPRESSED_BYTES: usize = 256 * 1024 * 1024;
pub(super) const BUF_CAP: usize = 64 * 1024;

/// Scans concatenated zstd frames by header structure without decompressing,
/// skipping any torn trailing frame written by a live process.
pub(super) fn scan_zstd_frames(buf: &[u8]) -> (Vec<(usize, usize)>, Option<usize>) {
    let mut frames = Vec::new();
    let mut off = 0usize;
    while off < buf.len() {
        let start = off;
        if buf.len() - off < 5 || u32::from_le_bytes(buf[off..off + 4].try_into().unwrap()) != ZSTD_MAGIC {
            return (frames, Some(start));
        }
        let desc = buf[off + 4];
        off += 5;
        if desc & 0x18 != 0 {
            return (frames, Some(start));
        }
        let fcs = desc >> 6;
        let single = desc & 0x20 != 0;
        let checksum = desc & 0x04 != 0;
        let dict_flag = desc & 0x03;
        let dict_len = if dict_flag == 3 { 4 } else { usize::from(dict_flag) };
        let fcs_len = if fcs == 0 { usize::from(single) } else { 1usize << fcs };
        let header_rem = usize::from(!single) + dict_len + fcs_len;
        if buf.len() - off < header_rem {
            return (frames, Some(start));
        }
        off += header_rem;
        loop {
            if buf.len() - off < 3 {
                return (frames, Some(start));
            }
            let h = u32::from(buf[off]) | (u32::from(buf[off + 1]) << 8) | (u32::from(buf[off + 2]) << 16);
            off += 3;
            let btype = (h >> 1) & 0x03;
            if btype == 0x03 {
                return (frames, Some(start));
            }
            let payload = if btype == 0x01 { 1 } else { (h >> 3) as usize };
            if buf.len() - off < payload {
                return (frames, Some(start));
            }
            off += payload;
            if h & 1 != 0 {
                break;
            }
        }
        if checksum {
            if buf.len() - off < 4 {
                return (frames, Some(start));
            }
            off += 4;
        }
        frames.push((start, off));
    }
    (frames, None)
}

pub(super) fn is_zstd_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("zst") || e.eq_ignore_ascii_case("zstd"))
}

pub(super) fn read_zstd_bytes(path: &Path) -> Result<Vec<u8>, ()> {
    let raw = std::fs::read(path).map_err(|_| ())?;
    let (frames, _) = scan_zstd_frames(&raw);
    let mut output = Vec::new();
    for (start, end) in frames {
        let budget = MAX_DECOMPRESSED_BYTES.saturating_sub(output.len());
        if budget == 0 {
            break;
        }
        let mut decoder = zstd::stream::read::Decoder::new(&raw[start..end]).map_err(|_| ())?;
        (&mut decoder).take(budget as u64).read_to_end(&mut output).map_err(|_| ())?;
    }
    Ok(output)
}

pub(super) fn open_jsonl_reader(path: &Path) -> Result<Box<dyn BufRead>, ()> {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or_default();
    if ext.eq_ignore_ascii_case("zstd") {
        Ok(Box::new(BufReader::with_capacity(BUF_CAP, Cursor::new(read_zstd_bytes(path)?))))
    } else if ext.eq_ignore_ascii_case("zst") {
        let file = File::open(path).map_err(|_| ())?;
        let decoder = zstd::stream::read::Decoder::new(BufReader::with_capacity(BUF_CAP, file)).map_err(|_| ())?;
        Ok(Box::new(BufReader::with_capacity(BUF_CAP, decoder)))
    } else {
        let file = File::open(path).map_err(|_| ())?;
        Ok(Box::new(BufReader::with_capacity(BUF_CAP, file)))
    }
}
