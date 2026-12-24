//! Rejects damaged MP4/MOV and Matroska/WebM files before Symphonia parses them.
//!
//! Symphonia allocates whatever a size or count field asks for. A failed
//! allocation aborts the whole app, so such fields are checked against the file
//! first. Everything else that is wrong with a file is left to Symphonia.

use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;

pub(crate) const DAMAGED_MEDIA_MESSAGE: &str = "The media file is damaged and cannot be read.";

/// Largest metadata field that is loaded into memory at once (cover art and such).
const MAX_METADATA_BYTES: u64 = 256 * 1024 * 1024;
const MAX_ATOM_DEPTH: u32 = 16;
/// Uncompressed audio normally has one frame per packet.
const MAX_PCM_FRAMES_PER_PACKET: u32 = 65_536;

/// Whether every media block is checked, or only what probing reads.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Depth {
    Headers,
    Blocks,
}

enum Stop {
    Damaged,
    /// The file ended or became unreadable; Symphonia reports that itself.
    EndOfFile,
}

impl From<std::io::Error> for Stop {
    fn from(_: std::io::Error) -> Self {
        Self::EndOfFile
    }
}

type Check = Result<(), Stop>;

pub(crate) fn check_media_file(path: &Path, depth: Depth) -> Result<(), String> {
    let file = File::open(path).map_err(|error| format!("Failed to open media file: {error}"))?;
    let len = file
        .metadata()
        .map_err(|error| format!("Failed to read file metadata: {error}"))?
        .len();
    match check_media(BufReader::new(file), len, depth) {
        Err(Stop::Damaged) => Err(DAMAGED_MEDIA_MESSAGE.to_string()),
        Ok(()) | Err(Stop::EndOfFile) => Ok(()),
    }
}

fn check_media<R: Read + Seek>(inner: R, len: u64, depth: Depth) -> Check {
    let mut input = Input { inner: BufReader::new(inner), pos: 0, len };
    let start: [u8; 8] = input.array()?;
    if start[..4] == EBML_ID.to_be_bytes() {
        input.seek(0)?;
        check_matroska(&mut input, depth)
    } else if matches!(&start[4..], b"ftyp" | b"moov" | b"mdat" | b"wide" | b"free" | b"skip") {
        check_atoms(&mut input, 0, len, *b"root", 0)
    } else {
        Ok(())
    }
}

struct Input<R: Read + Seek> {
    inner: BufReader<R>,
    pos: u64,
    len: u64,
}

impl<R: Read + Seek> Input<R> {
    fn array<const N: usize>(&mut self) -> Result<[u8; N], Stop> {
        let mut bytes = [0; N];
        self.inner.read_exact(&mut bytes)?;
        self.pos += N as u64;
        Ok(bytes)
    }

    fn u8(&mut self) -> Result<u8, Stop> {
        Ok(self.array::<1>()?[0])
    }

    fn u32(&mut self) -> Result<u32, Stop> {
        Ok(u32::from_be_bytes(self.array()?))
    }

    fn seek(&mut self, pos: u64) -> Check {
        if pos > self.len {
            return Err(Stop::EndOfFile);
        }
        // Short hops stay inside the buffer.
        match i64::try_from(pos as i128 - self.pos as i128) {
            Ok(offset) => self.inner.seek_relative(offset)?,
            Err(_) => {
                self.inner.seek(SeekFrom::Start(pos))?;
            }
        }
        self.pos = pos;
        Ok(())
    }
}

// ---- MP4 / MOV

fn check_atoms<R: Read + Seek>(
    input: &mut Input<R>,
    start: u64,
    end: u64,
    parent: [u8; 4],
    depth: u32,
) -> Check {
    if depth > MAX_ATOM_DEPTH {
        return Err(Stop::Damaged);
    }
    let mut pos = start;
    while end.saturating_sub(pos) >= 8 {
        input.seek(pos)?;
        let size = u64::from(input.u32()?);
        let kind: [u8; 4] = input.array()?;
        let (atom_end, header) = match size {
            0 => (Some(end), 8),
            1 => (pos.checked_add(u64::from_be_bytes(input.array()?)), 16),
            _ => (pos.checked_add(size), 8),
        };
        let data = pos + header;
        let atom_end = match atom_end {
            Some(atom_end) if atom_end >= data => atom_end,
            Some(_) => return Ok(()), // not an atom; Symphonia stops here too
            None => return Err(Stop::Damaged),
        };
        if atom_end > end {
            // Media data may be cut short, as in an interrupted download. Only
            // the atoms listed here are loaded from the top level.
            let is_loaded = depth > 0
                || matches!(&kind, b"ftyp" | b"moov" | b"moof" | b"sidx" | b"meta" | b"udta");
            return if is_loaded { Err(Stop::Damaged) } else { Ok(()) };
        }
        check_atom(input, kind, parent, data, atom_end, depth)?;
        pos = atom_end;
    }
    Ok(())
}

fn check_atom<R: Read + Seek>(
    input: &mut Input<R>,
    kind: [u8; 4],
    parent: [u8; 4],
    data: u64,
    end: u64,
    depth: u32,
) -> Check {
    let children = match &kind {
        b"moov" | b"trak" | b"mdia" | b"minf" | b"stbl" | b"udta" | b"ilst" | b"moof"
        | b"traf" | b"mvex" | b"wave" | b"edts" => Some(data),
        // Elsewhere Symphonia skips it, and QuickTime's own layout differs there.
        b"meta" if matches!(&parent, b"root" | b"udta") => Some(data + 4),
        b"stsd" => Some(data + 8),
        _ if &parent == b"ilst" => Some(data),
        // Sample entries of audio tracks. Video entries have a zero here too, and
        // their further fields are not atoms, so only known audio is entered.
        b"mp4a" | b"fLaC" | b"Opus" | b"alac" | b".mp3" | b"lpcm" | b"sowt" | b"twos"
        | b"in24" | b"in32" | b"fl32" | b"fl64" | b"raw " | b"alaw" | b"ulaw"
            if &parent == b"stsd" =>
        {
            input.seek(data + 8)?;
            let version = u16::from_be_bytes(input.array()?);
            if version == 2 {
                input.seek(data + 60)?;
                if input.u32()? > MAX_PCM_FRAMES_PER_PACKET {
                    return Err(Stop::Damaged);
                }
            }
            Some(data + 28 + match version { 1 => 16, 2 => 36, _ => 0 })
        }
        _ => None,
    };
    if let Some(children) = children {
        return check_atoms(input, children, end, kind, depth + 1);
    }
    if depth > 0 && end - data > MAX_METADATA_BYTES {
        return Err(Stop::Damaged);
    }

    let file_len = input.len;
    let table_fits = |count: u32, header: u64, entry: u64| {
        if u64::from(count) * entry > (end - data).saturating_sub(header) {
            Err(Stop::Damaged)
        } else {
            Ok(())
        }
    };
    let sample_fits = |size: u32| {
        if u64::from(size) > file_len { Err(Stop::Damaged) } else { Ok(()) }
    };
    match &kind {
        b"stco" | b"co64" | b"stts" | b"stsc" => {
            input.seek(data + 4)?;
            let entry = match &kind { b"stco" => 4, b"stsc" => 12, _ => 8 };
            table_fits(input.u32()?, 8, entry)?;
        }
        b"elst" => {
            input.seek(data)?;
            let entry = if input.u8()? == 1 { 20 } else { 12 };
            input.seek(data + 4)?;
            table_fits(input.u32()?, 8, entry)?;
        }
        b"stsz" => {
            input.seek(data + 4)?;
            let (size, count) = (input.u32()?, input.u32()?);
            if size != 0 {
                return sample_fits(size);
            }
            table_fits(count, 12, 4)?;
            for _ in 0..count {
                sample_fits(input.u32()?)?;
            }
        }
        b"trex" => {
            input.seek(data + 16)?;
            sample_fits(input.u32()?)?;
        }
        b"tfhd" => {
            input.seek(data)?;
            let flags = input.u32()?;
            if flags & 0x10 != 0 {
                let before = [(0x1, 8), (0x2, 4), (0x8, 4)];
                let skipped: u64 =
                    before.iter().filter(|(flag, _)| flags & flag != 0).map(|(_, size)| size).sum();
                input.seek(data + 8 + skipped)?;
                sample_fits(input.u32()?)?;
            }
        }
        b"trun" => {
            input.seek(data)?;
            let (flags, count) = (input.u32()?, input.u32()?);
            let header = 8 + 4 * u64::from((flags & 0x5).count_ones());
            let entry = 4 * u64::from((flags & 0xf00).count_ones());
            table_fits(count, header, entry)?;
            if flags & 0x200 != 0 {
                let size_at = if flags & 0x100 != 0 { 4 } else { 0 };
                for index in 0..u64::from(count) {
                    input.seek(data + header + index * entry + size_at)?;
                    sample_fits(input.u32()?)?;
                }
            }
        }
        _ => {}
    }
    Ok(())
}

// ---- Matroska / WebM

const EBML_ID: u32 = 0x1A45_DFA3;
const CLUSTER_ID: u32 = 0x1F43_B675;
const SIMPLE_BLOCK_ID: u32 = 0xA3;
const BLOCK_ID: u32 = 0xA1;

/// Elements that contain other elements, as Symphonia knows them.
const MASTER_IDS: &[u32] = &[
    EBML_ID, 0x1853_8067, 0x114D_9B74, 0x4DBB, 0x1549_A966, CLUSTER_ID, 0xA0, 0x75A1, 0xA6,
    0x1654_AE6B, 0xAE, 0xE0, 0xE1, 0x6D80, 0x6240, 0x5035, 0x47E7, 0x55B0, 0x55D0, 0x1C53_BB6B,
    0xBB, 0xB7, 0x1043_A770, 0x45B9, 0xB6, 0x80, 0x1254_C367, 0x7373, 0x63C0, 0x67C8,
];
/// Where Symphonia continues after unreadable bytes.
const RESYNC_IDS: &[u32] =
    &[CLUSTER_ID, 0x1C53_BB6B, 0x1549_A966, 0x114D_9B74, 0x1254_C367, 0x1654_AE6B];

/// Walks all elements in file order: a parent's end does not matter here.
fn check_matroska<R: Read + Seek>(input: &mut Input<R>, depth: Depth) -> Check {
    loop {
        let id = read_element_id(input)?;
        let (size, _) = read_vint(input)?;
        let data = input.pos;
        let fits = size.is_some_and(|size| size <= input.len - data);
        if MASTER_IDS.contains(&id) {
            if id == CLUSTER_ID && depth == Depth::Headers && fits {
                input.seek(data + size.unwrap_or_default())?;
            }
            continue;
        }
        // An unknown size counts as empty, which is how Symphonia reads it.
        let size = size.unwrap_or(0);
        let is_block = matches!(id, SIMPLE_BLOCK_ID | BLOCK_ID);
        let limit = if is_block { input.len } else { input.len.min(MAX_METADATA_BYTES) };
        // Padding and attachments are skipped, not loaded.
        if size > limit && !matches!(id, 0xEC | 0x1941_A469) {
            return Err(Stop::Damaged);
        }
        let end = data.saturating_add(size);
        if is_block && depth == Depth::Blocks {
            check_block_lacing(input, size)?;
        }
        input.seek(end)?;
    }
}

fn read_element_id<R: Read + Seek>(input: &mut Input<R>) -> Result<u32, Stop> {
    let first = input.u8()?;
    if first.leading_zeros() <= 3 {
        let mut id = u32::from(first);
        for _ in 0..first.leading_zeros() {
            id = id << 8 | u32::from(input.u8()?);
        }
        return Ok(id);
    }
    let mut id = 0_u32;
    while !RESYNC_IDS.contains(&id) {
        id = id << 8 | u32::from(input.u8()?);
    }
    Ok(id)
}

/// Value and byte count of a variable-size integer; `None` is the unknown size.
fn read_vint<R: Read + Seek>(input: &mut Input<R>) -> Result<(Option<u64>, u32), Stop> {
    let first = input.u8()?;
    if first == 0xFF {
        return Ok((None, 1));
    }
    let extra = first.leading_zeros();
    if extra > 7 {
        return Err(Stop::Damaged);
    }
    let mut value = u64::from(first) & !(0x80 >> extra);
    for _ in 0..extra {
        value = value << 8 | u64::from(input.u8()?);
    }
    Ok((Some(value), extra + 1))
}

/// Frame sizes inside a block with EBML lacing must fit the block.
fn check_block_lacing<R: Read + Seek>(input: &mut Input<R>, block_len: u64) -> Check {
    read_vint(input)?; // track number
    let [_, _, flags] = input.array()?;
    if flags & 0x06 != 0x06 {
        return Ok(());
    }
    let frames = u32::from(input.u8()?) + 1;
    let mut size = 0_i64;
    for index in 0..frames - 1 {
        let (value, bytes) = read_vint(input)?;
        let value = value.and_then(|value| i64::try_from(value).ok()).ok_or(Stop::Damaged)?;
        // The first size is absolute, the others are differences around zero.
        size = if index == 0 { value } else { size + value - ((1 << (bytes * 7 - 1)) - 1) };
        if size < 0 || size as u64 > block_len {
            return Err(Stop::Damaged);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::container::test_helpers::build_synthetic_mp4;
    use super::*;
    use std::io::Cursor;

    fn is_damaged(bytes: &[u8], depth: Depth) -> bool {
        let result = check_media(Cursor::new(bytes), bytes.len() as u64, depth);
        matches!(result, Err(Stop::Damaged))
    }

    fn patch(bytes: &[u8], fourcc: &[u8; 4], offset: usize, value: u32) -> Vec<u8> {
        let mut bytes = bytes.to_vec();
        let at = bytes.windows(4).rposition(|window| window == fourcc).unwrap();
        let at = (at as isize + offset as isize) as usize;
        bytes[at..at + 4].copy_from_slice(&value.to_be_bytes());
        bytes
    }

    #[test]
    fn mp4_with_impossible_sizes_or_counts_is_damaged() {
        let good = build_synthetic_mp4(Some(&[1; 1_600]));
        assert!(!is_damaged(&good, Depth::Blocks));
        // After the type come 4 bytes of version and flags, then the count.
        for table in [b"stco", b"stts", b"stsc"] {
            assert!(is_damaged(&patch(&good, table, 8, u32::MAX), Depth::Headers));
        }
        // Fixed sample size, then a size table that is not there.
        assert!(is_damaged(&patch(&good, b"stsz", 8, u32::MAX), Depth::Headers));
        assert!(is_damaged(&patch(&good, b"stsz", 8, 0), Depth::Headers));

        let mut oversized = good.clone();
        let at = oversized.windows(4).rposition(|window| window == b"hdlr").unwrap() - 4;
        oversized[at..at + 4].copy_from_slice(&0x7fff_ffff_u32.to_be_bytes());
        assert!(is_damaged(&oversized, Depth::Headers));
    }

    #[test]
    fn mp4_cut_short_inside_its_media_data_is_left_to_the_decoder() {
        let good = build_synthetic_mp4(Some(&[1; 1_600]));
        assert!(!is_damaged(&good[..200], Depth::Blocks));
    }

    fn atom(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
        [&(data.len() as u32 + 8).to_be_bytes(), kind.as_slice(), data].concat()
    }

    fn movie_with(track: &[u8]) -> Vec<u8> {
        [atom(b"ftyp", b"qt  "), atom(b"moov", track)].concat()
    }

    #[test]
    fn quicktime_metadata_without_version_bytes_passes() {
        // As iPhones write it: the first atom follows directly.
        let meta = atom(b"meta", &[atom(b"hdlr", &[0; 25]), atom(b"keys", &[0; 8])].concat());
        assert!(!is_damaged(&movie_with(&meta), Depth::Headers));
        assert!(!is_damaged(&movie_with(&atom(b"trak", &meta)), Depth::Headers));
    }

    #[test]
    fn mp4_edit_list_must_fit_its_atom() {
        let with_count = |version: u8, count: u32, entries: usize| {
            let list = [&[version, 0, 0, 0], &count.to_be_bytes()[..], &vec![0; entries]].concat();
            movie_with(&atom(b"trak", &atom(b"edts", &atom(b"elst", &list))))
        };
        assert!(!is_damaged(&with_count(0, 2, 24), Depth::Headers));
        assert!(!is_damaged(&with_count(1, 1, 20), Depth::Headers));
        assert!(is_damaged(&with_count(1, 2, 24), Depth::Headers));
        assert!(is_damaged(&with_count(0, u32::MAX, 24), Depth::Headers));
    }

    #[test]
    fn pcm_with_an_impossible_packet_length_is_damaged() {
        let with_frames = |frames: u32| {
            let mut entry = vec![0; 64];
            entry[8..10].copy_from_slice(&2_u16.to_be_bytes());
            entry[60..].copy_from_slice(&frames.to_be_bytes());
            let stsd = [vec![0, 0, 0, 0, 0, 0, 0, 1], atom(b"lpcm", &entry)].concat();
            movie_with(&atom(b"stsd", &stsd))
        };
        assert!(!is_damaged(&with_frames(1), Depth::Headers));
        assert!(is_damaged(&with_frames(u32::MAX), Depth::Headers));
    }

    fn element(id: &[u8], data: &[u8]) -> Vec<u8> {
        let mut bytes = id.to_vec();
        bytes.extend_from_slice(&(0x0100_0000_0000_0000 | data.len() as u64).to_be_bytes());
        bytes.extend_from_slice(data);
        bytes
    }

    fn matroska(block: &[u8]) -> Vec<u8> {
        let cluster = element(&[0x1F, 0x43, 0xB6, 0x75], block);
        [element(&[0x1A, 0x45, 0xDF, 0xA3], &[]), element(&[0x18, 0x53, 0x80, 0x67], &cluster)]
            .concat()
    }

    #[test]
    fn matroska_with_impossible_sizes_is_damaged() {
        // Track 1, timestamp 0, EBML lacing of two frames, the first of 2 bytes.
        let laced = matroska(&element(&[0xA3], &[0x81, 0, 0, 0x06, 1, 0x82, 9, 9, 9]));
        assert!(!is_damaged(&laced, Depth::Blocks));
        let too_long = matroska(&element(&[0xA3], &[0x81, 0, 0, 0x06, 1, 0xFE, 9, 9, 9]));
        assert!(is_damaged(&too_long, Depth::Blocks));

        let mut huge_block = element(&[0xA3], &[0x81, 0, 0, 0]);
        huge_block[1..9].copy_from_slice(&0x01FF_FFFF_FFFF_FFF0_u64.to_be_bytes());
        assert!(is_damaged(&matroska(&huge_block), Depth::Blocks));
    }

    #[test]
    fn matroska_fixture_passes_and_every_flipped_byte_is_survived() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/tone_440hz_stereo_120ms.webm");
        assert!(check_media_file(&path, Depth::Blocks).is_ok());
        let good = std::fs::read(path).unwrap();
        for samples in [good.as_slice(), &build_synthetic_mp4(Some(&[1; 64]))] {
            for index in 0..samples.len().min(4_096) {
                for value in [0x00, 0x01, 0x7f, 0xff] {
                    let mut bytes = samples.to_vec();
                    bytes[index] = value;
                    is_damaged(&bytes, Depth::Blocks);
                }
            }
        }
    }
}
