use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

pub fn duration_seconds(path: &Path) -> Option<f64> {
    let mut file = std::fs::File::open(path).ok()?;
    let end = file.metadata().ok()?.len();
    let movie = find_atom(&mut file, end, *b"moov").ok()??;
    let header = find_atom(&mut file, movie, *b"mvhd").ok()??;
    let remaining = header.checked_sub(file.stream_position().ok()?)?;
    let mut data = [0; 32];
    let length = remaining.min(data.len() as u64) as usize;
    file.read_exact(&mut data[..length]).ok()?;
    let (ticks, scale) = match data[0] {
        0 if length >= 20 => (
            u32::from_be_bytes(data[16..20].try_into().ok()?) as u64,
            u32::from_be_bytes(data[12..16].try_into().ok()?),
        ),
        1 if length >= 32 => (
            u64::from_be_bytes(data[24..32].try_into().ok()?),
            u32::from_be_bytes(data[20..24].try_into().ok()?),
        ),
        _ => return None,
    };
    (scale > 0 && ticks > 0).then(|| ticks as f64 / f64::from(scale))
}

fn find_atom(file: &mut (impl Read + Seek), end: u64, kind: [u8; 4]) -> io::Result<Option<u64>> {
    for _ in 0..1024 {
        let start = file.stream_position()?;
        if end.saturating_sub(start) < 8 {
            break;
        }
        let mut header = [0; 8];
        file.read_exact(&mut header)?;
        let size = match u32::from_be_bytes([header[0], header[1], header[2], header[3]]) {
            0 => end - start,
            1 if end - start >= 16 => {
                let mut extended = [0; 8];
                file.read_exact(&mut extended)?;
                u64::from_be_bytes(extended)
            }
            1 => break,
            size => u64::from(size),
        };
        let Some(next) = start.checked_add(size) else {
            break;
        };
        if next < file.stream_position()? || next > end {
            break;
        }
        if header[4..] == kind {
            return Ok(Some(next));
        }
        file.seek(SeekFrom::Start(next))?;
    }
    Ok(None)
}
