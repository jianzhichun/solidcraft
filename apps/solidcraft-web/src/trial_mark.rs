//! The mark a trial puts on what leaves the page as a file (an export downloaded, saved to the computer's disk, or written
//! to a path of an embedding host's computer): `setExportMark` sets it, from the host's license (SolidZ asks its
//! product's lifecycle service), and `flush` stamps every export with it. Each format carries it where its readers keep it
//! and ignore it: a STEP comment, an IGES start line, an STL header, an OBJ or a DXF comment, the title of a 3MF model, a
//! PNG text chunk, a GIF comment, an XML comment. A design file is the user's own work and is not an export: it is left as
//! it is, and so is anything this build keeps for itself.
//!
//! The stamping is plain Rust and tested natively; only the mark's keeping is per page.
#![cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]

use std::cell::RefCell;
use std::io::{Cursor, Read, Write};

thread_local! {
    static MARK: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// Sets the mark a trial puts on exports, or takes it away (`None`, or nothing but spaces).
pub fn set(mark: Option<String>) {
    let mark = mark.map(|m| m.trim().chars().take(64).collect::<String>()).filter(|m| !m.is_empty());
    MARK.with(|cell| *cell.borrow_mut() = mark);
}

/// The mark exports carry now.
pub fn current() -> Option<String> {
    MARK.with(|cell| cell.borrow().clone())
}

/// `bytes`, written to `path`, as a trial exports them: stamped when the path is an export this module knows; anything
/// else (a design, a format it does not know) as it was.
pub fn stamp(path: &str, bytes: Vec<u8>, mark: &str) -> Vec<u8> {
    let ext = path.rsplit(['/', '\\']).next().and_then(|name| name.rsplit_once('.')).map(|(_, e)| e.to_ascii_lowercase());
    let ascii = ascii(mark);
    let stamped = match ext.as_deref() {
        Some("step" | "stp") => after_first_line(&bytes, format!("/* {} */\n", mark.replace("*/", "* /")).as_bytes()),
        Some("iges" | "igs") => iges(&bytes, &ascii),
        Some("stl" | "stla") => Some(stl(bytes.clone(), &ascii)),
        Some("obj") => Some([format!("# {mark}\n").into_bytes(), bytes.clone()].concat()),
        Some("dxf") => Some([format!("999\n{ascii}\n").into_bytes(), bytes.clone()].concat()),
        Some("3mf") => three_mf(&bytes, mark),
        Some("png") => png(&bytes, mark),
        Some("gif") => gif(&bytes, &ascii),
        Some("urdf" | "xml" | "dae" | "sdf") => xml(&bytes, mark),
        _ => None,
    };
    stamped.unwrap_or(bytes)
}

/// The mark in the letters a format of plain ASCII text keeps: the others dropped, runs of spaces made one.
fn ascii(mark: &str) -> String {
    let kept: String = mark.chars().map(|c| if c.is_ascii_graphic() { c } else { ' ' }).collect();
    let words: Vec<&str> = kept.split_whitespace().collect();
    if words.is_empty() { "TRIAL".to_string() } else { words.join(" ") }
}

fn after_first_line(bytes: &[u8], insert: &[u8]) -> Option<Vec<u8>> {
    let end = bytes.iter().position(|b| *b == b'\n')? + 1;
    Some([&bytes[..end], insert, &bytes[end..]].concat())
}

/// An IGES file is fixed 80-column records: a start line goes after the others, and the terminate record's count of start
/// lines follows.
fn iges(bytes: &[u8], mark: &str) -> Option<Vec<u8>> {
    let text = std::str::from_utf8(bytes).ok()?;
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    let section = |line: &str| line.as_bytes().get(72).copied();
    let starts = lines.iter().take_while(|l| section(l) == Some(b'S')).count();
    let terminate = lines.iter().position(|l| section(l) == Some(b'T'))?;
    let text: String = mark.chars().take(72).collect();
    lines.insert(starts, format!("{text:<72}S{:>7}", starts + 1));
    let t = &lines[terminate + 1];
    let count = t.get(1..8)?.trim().parse::<usize>().ok()?;
    lines[terminate + 1] = format!("S{:>7}{}", count + 1, t.get(8..)?);
    Some((lines.join(newline) + newline).into_bytes())
}

/// An STL file's mark: in a binary one's 80-byte header (never starting "solid", which would read as text), in a text one's
/// name.
fn stl(mut bytes: Vec<u8>, mark: &str) -> Vec<u8> {
    let text = bytes.starts_with(b"solid") && bytes.windows(5).take(4096).any(|w| w == b"facet");
    if text {
        return after_first_line(&bytes, b"").map_or(bytes.clone(), |_| {
            let end = bytes.iter().position(|b| *b == b'\n').unwrap_or(bytes.len());
            let first = String::from_utf8_lossy(&bytes[..end]).trim_end().to_string();
            [format!("{first} [{mark}]").into_bytes(), bytes[end..].to_vec()].concat()
        });
    }
    if bytes.len() >= 84 {
        let mut header = [b' '; 80];
        let text = format!("{mark} ").into_bytes();
        let n = text.len().min(80);
        header[..n].copy_from_slice(&text[..n]);
        bytes[..80].copy_from_slice(&header);
    }
    bytes
}

/// A 3MF package's model with a Title metadata naming the mark, every other part as it was.
fn three_mf(bytes: &[u8], mark: &str) -> Option<Vec<u8>> {
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).ok()?;
    let mut out = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    let mut stamped = false;
    for i in 0..zip.len() {
        let mut file = zip.by_index(i).ok()?;
        let name = file.name().ok()?.into_owned();
        let mut data = Vec::new();
        file.read_to_end(&mut data).ok()?;
        if !stamped && name.to_ascii_lowercase().ends_with(".model") {
            let text = String::from_utf8(data.clone()).ok()?;
            let open = text.find("<model")?;
            let close = open + text[open..].find('>')? + 1;
            let meta = format!("<metadata name=\"Title\">{}</metadata>", escape_xml(mark));
            data = format!("{}{}{}", &text[..close], meta, &text[close..]).into_bytes();
            stamped = true;
        }
        out.start_file(name, options).ok()?;
        out.write_all(&data).ok()?;
    }
    stamped.then_some(())?;
    Some(out.finish().ok()?.into_inner())
}

/// A PNG with an `iTXt` comment chunk (UTF-8) after its header.
fn png(bytes: &[u8], mark: &str) -> Option<Vec<u8>> {
    const SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
    if !bytes.starts_with(SIGNATURE) || bytes.get(12..16) != Some(b"IHDR") {
        return None;
    }
    let ihdr_end = 8 + 4 + 4 + u32::from_be_bytes(bytes.get(8..12)?.try_into().ok()?) as usize + 4;
    let mut body = b"iTXt".to_vec();
    body.extend_from_slice(b"Comment\0\0\0\0\0");
    body.extend_from_slice(mark.as_bytes());
    let mut chunk = ((body.len() - 4) as u32).to_be_bytes().to_vec();
    chunk.extend_from_slice(&body);
    chunk.extend_from_slice(&crc32(&body).to_be_bytes());
    Some([bytes.get(..ihdr_end)?, &chunk, bytes.get(ihdr_end..)?].concat())
}

/// A GIF with a comment extension after its screen descriptor and global colour table.
fn gif(bytes: &[u8], mark: &str) -> Option<Vec<u8>> {
    if !(bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")) || bytes.len() < 13 {
        return None;
    }
    let flags = bytes[10];
    let table = if flags & 0x80 != 0 { 3 * (1usize << ((flags & 0x07) + 1)) } else { 0 };
    let at = 13 + table;
    let text: Vec<u8> = mark.bytes().take(255).collect();
    let mut comment = vec![0x21, 0xFE, text.len() as u8];
    comment.extend_from_slice(&text);
    comment.push(0);
    let mut out = [bytes.get(..at)?, &comment, bytes.get(at..)?].concat();
    out[..6].copy_from_slice(b"GIF89a");
    Some(out)
}

/// An XML file (a robot description, its meshes' Collada) with a comment after its declaration.
fn xml(bytes: &[u8], mark: &str) -> Option<Vec<u8>> {
    let comment = format!("<!-- {} -->\n", mark.replace("--", "- -"));
    if bytes.starts_with(b"<?xml") {
        let end = bytes.windows(2).position(|w| w == b"?>")? + 2;
        let rest = bytes[end..].strip_prefix(b"\n").unwrap_or(&bytes[end..]);
        return Some([&bytes[..end], b"\n", comment.as_bytes(), rest].concat());
    }
    Some([comment.as_bytes(), bytes].concat())
}

fn escape_xml(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for b in bytes {
        crc ^= u32::from(*b);
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

#[cfg(test)]
mod tests {
    use super::*;

    const MARK: &str = "SolidZ 试用版 (trial)";

    #[test]
    fn text_formats_carry_the_mark_where_their_readers_ignore_it() {
        let step = stamp("/x/a.step", b"ISO-10303-21;\nHEADER;\n".to_vec(), MARK);
        assert_eq!(String::from_utf8(step).unwrap(), format!("ISO-10303-21;\n/* {MARK} */\nHEADER;\n"));
        assert!(String::from_utf8(stamp("a.obj", b"v 0 0 0\n".to_vec(), MARK)).unwrap().starts_with(&format!("# {MARK}\n")));
        assert!(String::from_utf8(stamp("a.dxf", b"0\nSECTION\n".to_vec(), MARK)).unwrap().starts_with("999\nSolidZ (trial)\n0\n"));
        let urdf = String::from_utf8(stamp("r.urdf", b"<?xml version=\"1.0\"?>\n<robot/>".to_vec(), MARK)).unwrap();
        assert_eq!(urdf, format!("<?xml version=\"1.0\"?>\n<!-- {MARK} -->\n<robot/>"));
        assert_eq!(stamp("d.sc", b"design".to_vec(), MARK), b"design", "a design is the user's own, not an export");
        assert_eq!(stamp("notes.txt", b"x".to_vec(), MARK), b"x");
    }

    #[test]
    fn an_iges_file_gets_a_start_line_and_its_terminate_count() {
        let rec = |text: &str, s: char, n: usize| format!("{text:<72}{s}{n:>7}");
        let file = [rec("made here", 'S', 1), rec("1H,,1H;;", 'G', 1), rec("S      1G      1D      0P      0", 'T', 1)].join("\n") + "\n";
        let out = String::from_utf8(stamp("p.igs", file.into_bytes(), MARK)).unwrap();
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines[1], rec("SolidZ (trial)", 'S', 2));
        assert!(lines[3].starts_with("S      2G      1"), "{}", lines[3]);
        assert!(lines.iter().all(|l| l.len() == 80));
    }

    #[test]
    fn an_stl_carries_it_in_its_header_or_its_name() {
        let mut binary = vec![0u8; 84];
        binary[..5].copy_from_slice(b"solid");
        let out = stamp("p.stl", binary, MARK);
        assert!(out.starts_with(b"SolidZ (trial) ") && out.len() == 84);
        let text = stamp("p.stl", b"solid part\n facet normal 0 0 1\nendsolid part\n".to_vec(), MARK);
        assert!(String::from_utf8(text).unwrap().starts_with("solid part [SolidZ (trial)]\n facet"));
    }

    #[test]
    fn a_3mf_names_its_model_and_keeps_every_part() {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let o = zip::write::SimpleFileOptions::default();
        zip.start_file("[Content_Types].xml", o).unwrap();
        zip.write_all(b"<Types/>").unwrap();
        zip.start_file("3D/3dmodel.model", o).unwrap();
        zip.write_all(b"<?xml version=\"1.0\"?><model unit=\"millimeter\"><resources/></model>").unwrap();
        let out = stamp("p.3mf", zip.finish().unwrap().into_inner(), MARK);
        let mut back = zip::ZipArchive::new(Cursor::new(out)).unwrap();
        assert_eq!(back.len(), 2);
        let mut model = String::new();
        back.by_name("3D/3dmodel.model").unwrap().read_to_string(&mut model).unwrap();
        assert!(model.contains(&format!("<model unit=\"millimeter\"><metadata name=\"Title\">{MARK}</metadata>")), "{model}");
    }

    #[test]
    fn a_png_and_a_gif_carry_a_comment_and_still_decode() {
        let mut png_bytes = Vec::new();
        {
            let mut enc = ::png::Encoder::new(&mut png_bytes, 2, 1);
            enc.set_color(::png::ColorType::Rgb);
            enc.write_header().unwrap().write_image_data(&[255, 0, 0, 0, 255, 0]).unwrap();
        }
        let out = stamp("shot.png", png_bytes, MARK);
        let decoder = ::png::Decoder::new(Cursor::new(out));
        let reader = decoder.read_info().unwrap();
        assert!(reader.info().utf8_text.iter().any(|t| t.keyword == "Comment" && t.get_text().unwrap() == MARK));
        let gif = b"GIF89a\x01\x00\x01\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff,\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x02D\x01\x00;".to_vec();
        let out = stamp("a.gif", gif.clone(), MARK);
        assert_eq!(&out[19..22], &[0x21, 0xFE, 14]);
        assert_eq!(out.len(), gif.len() + 3 + 14 + 1);
    }

    #[test]
    fn the_mark_is_trimmed_and_an_empty_one_is_none() {
        set(Some("  SolidZ 试用版  ".into()));
        assert_eq!(current().as_deref(), Some("SolidZ 试用版"));
        set(Some(" ".into()));
        assert_eq!(current(), None);
    }
}
