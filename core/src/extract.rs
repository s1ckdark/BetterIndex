use crate::text::{extract_text_content, is_text_indexable_path, normalize_nfc};
use quick_xml::escape::resolve_xml_entity;
use quick_xml::events::{BytesRef, Event};
use quick_xml::{Reader, XmlVersion};
use std::fs::{self, File};
use std::io::Read;
use std::path::Path;
#[cfg(target_os = "macos")]
use std::sync::Mutex;
use zip::ZipArchive;

/// Maximum PDF pages to scan per document so huge multi-thousand-page PDFs stay fast.
const MAX_PDF_PAGES: usize = 150;

/// Maximum single XML entry size read out of a ZIP container (guard against zip bombs).
const MAX_ZIP_ENTRY_BYTES: u64 = 16 * 1024 * 1024; // 16 MB

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocumentKind {
    PlainText,
    Pdf,
    Docx,
    Xlsx,
    Pptx,
    Hwpx,
    OpenDocument,
    Rtf,
}

impl DocumentKind {
    /// Rich binary/container documents allow larger on-disk file sizes (e.g. embedded images)
    /// while capping the extracted text stored in SQLite FTS5.
    pub fn is_rich_document(&self) -> bool {
        !matches!(self, DocumentKind::PlainText)
    }
}

/// Classify whether a file path is eligible for content extraction (plain text/code OR rich documents).
pub fn classify_document(path: &Path) -> Option<DocumentKind> {
    if let Some(ext) = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
    {
        match ext.as_str() {
            "pdf" => return Some(DocumentKind::Pdf),
            "docx" => return Some(DocumentKind::Docx),
            "xlsx" => return Some(DocumentKind::Xlsx),
            "pptx" => return Some(DocumentKind::Pptx),
            "hwpx" => return Some(DocumentKind::Hwpx),
            "odt" | "ods" | "odp" => return Some(DocumentKind::OpenDocument),
            "rtf" => return Some(DocumentKind::Rtf),
            _ => {}
        }
    }

    if is_text_indexable_path(path) {
        Some(DocumentKind::PlainText)
    } else {
        None
    }
}

/// Extract normalized UTF-8 plain text from plain text/code files or rich documents
/// (`.pdf`, `.docx`, `.xlsx`, `.pptx`, `.hwpx`, `.odt`/`.ods`/`.odp`, `.rtf`),
/// truncating extracted output safely to `max_output_bytes`.
pub fn extract_document_text(
    path: &Path,
    kind: DocumentKind,
    max_output_bytes: usize,
) -> Option<String> {
    if max_output_bytes == 0 {
        return None;
    }

    let raw = match kind {
        DocumentKind::PlainText => {
            let bytes = fs::read(path).ok()?;
            extract_text_content(&bytes)?
        }
        DocumentKind::Pdf => extract_pdf_text(path, max_output_bytes)?,
        DocumentKind::Docx => extract_docx_text(path, max_output_bytes)?,
        DocumentKind::Xlsx => extract_xlsx_text(path, max_output_bytes)?,
        DocumentKind::Pptx => extract_pptx_text(path, max_output_bytes)?,
        DocumentKind::Hwpx => extract_hwpx_text(path, max_output_bytes)?,
        DocumentKind::OpenDocument => extract_odf_text(path, max_output_bytes)?,
        DocumentKind::Rtf => extract_rtf_text(path, max_output_bytes)?,
    };

    let normalized = normalize_nfc(&raw);
    let cleaned = collapse_excess_whitespace(&normalized, max_output_bytes);
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned)
    }
}

// ============================================================================
// 1. PDF Extraction
//    - macOS: Native PDFKit (CoreGraphics/Quartz)
//    - Linux/other: Poppler `pdftotext` (handles Korean CIDFont/CMap cleanly)
//      with a safe built-in literal PDF text fallback if `pdftotext` is absent
// ============================================================================

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn betterindex_extract_pdf_text(
        path_utf8: *const std::ffi::c_char,
        max_bytes: usize,
        max_pages: usize,
    ) -> *mut std::ffi::c_char;
    fn betterindex_free_string(ptr: *mut std::ffi::c_char);
}

/// Serialize PDFKit calls across parallel worker threads for rock-solid CoreGraphics stability.
#[cfg(target_os = "macos")]
static PDFKIT_LOCK: Mutex<()> = Mutex::new(());

fn has_pdf_magic_header(path: &Path) -> bool {
    let Ok(mut f) = File::open(path) else {
        return false;
    };
    let mut header = [0u8; 1024];
    let Ok(n) = f.read(&mut header) else {
        return false;
    };
    n >= 8 && header[..n].windows(5).any(|w| w == b"%PDF-")
}

fn extract_pdf_text(path: &Path, max_output_bytes: usize) -> Option<String> {
    if !has_pdf_magic_header(path) {
        return None;
    }

    #[cfg(target_os = "macos")]
    {
        use std::ffi::{CStr, CString};

        let path_str = path.to_str()?;
        let c_path = CString::new(path_str).ok()?;

        let _guard = PDFKIT_LOCK.lock().ok()?;
        let raw_ptr = unsafe {
            betterindex_extract_pdf_text(c_path.as_ptr(), max_output_bytes, MAX_PDF_PAGES)
        };
        if raw_ptr.is_null() {
            return None;
        }
        let text = unsafe { CStr::from_ptr(raw_ptr).to_string_lossy().into_owned() };
        unsafe { betterindex_free_string(raw_ptr) };
        Some(text)
    }

    #[cfg(not(target_os = "macos"))]
    {
        extract_pdf_text_linux(path, max_output_bytes)
    }
}

#[cfg(not(target_os = "macos"))]
fn extract_pdf_text_linux(path: &Path, max_output_bytes: usize) -> Option<String> {
    use std::io::ErrorKind;
    use std::process::{Command, Stdio};

    let page_limit = MAX_PDF_PAGES.to_string();
    let safe_path = if path.to_str().map(|s| s.starts_with('-')).unwrap_or(false) {
        Path::new(".").join(path)
    } else {
        path.to_path_buf()
    };

    // 1. Primary: Poppler `pdftotext` (standard on Ubuntu via `poppler-utils`, excellent Korean CIDFont support)
    let spawn_res = Command::new("pdftotext")
        .args(["-f", "1", "-l", &page_limit, "-enc", "UTF-8", "-nopgbrk"])
        .arg(&safe_path)
        .arg("-")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();

    match spawn_res {
        Ok(mut child) => {
            let cap = max_output_bytes.saturating_add(4096) as u64;
            let mut buf = Vec::new();
            let mut truncated = false;
            if let Some(stdout) = child.stdout.take() {
                let mut reader = stdout.take(cap);
                let _ = reader.read_to_end(&mut buf);
                if buf.len() as u64 >= cap {
                    truncated = true;
                }
            }
            if truncated {
                let _ = child.kill();
                let _ = child.wait();
            } else {
                let Ok(status) = child.wait() else {
                    return None;
                };
                if !status.success() {
                    return None;
                }
            }

            if buf.is_empty() {
                return None;
            }
            let text = String::from_utf8_lossy(&buf).into_owned();
            if text.trim().is_empty() {
                None
            } else {
                Some(text)
            }
        }
        Err(err) if err.kind() == ErrorKind::NotFound => {
            // 2. Fallback when `poppler-utils` is not installed: lightweight literal text stream parser
            extract_pdf_literal_fallback(path, max_output_bytes)
        }
        Err(_) => None,
    }
}

/// Lightweight fallback parser for uncompressed PDF `BT ... ET` text objects (`(...) Tj` / `[...] TJ`).
/// Only used on non-macOS systems where `pdftotext` (`poppler-utils`) is not installed.
#[cfg(not(target_os = "macos"))]
fn extract_pdf_literal_fallback(path: &Path, max_output_bytes: usize) -> Option<String> {
    let f = File::open(path).ok()?;
    let mut raw = Vec::new();
    f.take(8 * 1024 * 1024).read_to_end(&mut raw).ok()?;
    if !raw.windows(4).any(|w| w == b"xref") && !raw.windows(5).any(|w| w == b"%%EOF") {
        return None;
    }

    let mut out = String::new();
    let mut i = 0usize;
    let len = raw.len();

    while i + 2 < len && out.len() < max_output_bytes {
        // Find "BT" operator token
        if raw[i] == b'B'
            && raw[i + 1] == b'T'
            && (i == 0 || raw[i - 1].is_ascii_whitespace())
            && raw[i + 2].is_ascii_whitespace()
        {
            i += 2;
            while i + 1 < len && out.len() < max_output_bytes {
                if raw[i] == b'E'
                    && raw[i + 1] == b'T'
                    && raw[i - 1].is_ascii_whitespace()
                    && (i + 2 == len || raw[i + 2].is_ascii_whitespace())
                {
                    i += 2;
                    if !out.ends_with('\n') && !out.is_empty() {
                        out.push('\n');
                    }
                    break;
                }
                if raw[i] == b'(' {
                    i += 1;
                    let mut depth = 1usize;
                    let mut chunk = Vec::new();
                    while i < len && depth > 0 {
                        let b = raw[i];
                        if b == b'\\' && i + 1 < len {
                            i += 1;
                            match raw[i] {
                                b'n' => chunk.push(b'\n'),
                                b'r' => chunk.push(b'\r'),
                                b't' => chunk.push(b'\t'),
                                other => chunk.push(other),
                            }
                            i += 1;
                            continue;
                        }
                        if b == b'(' {
                            depth += 1;
                            chunk.push(b);
                        } else if b == b')' {
                            depth -= 1;
                            if depth > 0 {
                                chunk.push(b);
                            }
                        } else {
                            chunk.push(b);
                        }
                        i += 1;
                    }
                    let decoded = String::from_utf8_lossy(&chunk);
                    if !decoded.trim().is_empty() {
                        if !out.is_empty() && !out.ends_with([' ', '\n']) {
                            out.push(' ');
                        }
                        out.push_str(&decoded);
                    }
                } else {
                    i += 1;
                }
            }
        } else {
            i += 1;
        }
    }

    if out.trim().is_empty() {
        None
    } else {
        Some(out)
    }
}

// ============================================================================
// 2. ZIP-XML Container Extractors (DOCX, XLSX, PPTX, HWPX, ODF)
// ============================================================================

fn read_zip_entry_limited(archive: &mut ZipArchive<File>, name: &str) -> Option<Vec<u8>> {
    let entry = archive.by_name(name).ok()?;
    let mut limited = entry.take(MAX_ZIP_ENTRY_BYTES);
    let mut buf = Vec::new();
    limited.read_to_end(&mut buf).ok()?;
    Some(buf)
}

/// Generic streaming XML text extractor matching specified local tag names (e.g. `t` for `w:t`, `a:t`, `hp:t`).
fn extract_xml_text_by_tags(
    xml_bytes: &[u8],
    text_tags: &[&[u8]],
    break_tags: &[&[u8]],
    out: &mut String,
    max_bytes: usize,
) {
    let mut reader = Reader::from_reader(xml_bytes);
    reader.config_mut().trim_text(false);
    // A stray `&` must not abort extraction of the rest of the document.
    reader.config_mut().allow_dangling_amp = true;
    let mut buf = Vec::with_capacity(1024);
    let mut inside_text_depth: usize = 0;

    loop {
        if out.len() >= max_bytes {
            break;
        }
        buf.clear();
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => {
                let local = e.local_name();
                if text_tags.iter().any(|t| *t == local.as_ref()) {
                    inside_text_depth += 1;
                }
            }
            Ok(Event::End(ref e)) => {
                let local = e.local_name();
                if text_tags.iter().any(|t| *t == local.as_ref()) {
                    inside_text_depth = inside_text_depth.saturating_sub(1);
                }
                if break_tags.iter().any(|t| *t == local.as_ref())
                    && !out.ends_with('\n')
                    && !out.is_empty()
                {
                    out.push('\n');
                }
            }
            Ok(Event::Empty(ref e)) => {
                let local = e.local_name();
                if local.as_ref() == b"tab" {
                    out.push(' ');
                } else if local.as_ref() == b"br" || local.as_ref() == b"cr" {
                    out.push('\n');
                }
            }
            Ok(Event::Text(ref e)) => {
                if inside_text_depth > 0 {
                    if let Ok(decoded) = e.decode() {
                        append_truncated(out, &decoded, max_bytes);
                    }
                }
            }
            Ok(Event::GeneralRef(ref e)) => {
                if inside_text_depth > 0 {
                    append_xml_reference(out, e, max_bytes);
                }
            }
            Ok(Event::CData(ref e)) => {
                if inside_text_depth > 0 {
                    if let Ok(s) = std::str::from_utf8(e.as_ref()) {
                        append_truncated(out, s, max_bytes);
                    }
                }
            }
            Ok(Event::Eof) => break,
            Err(_) => break,
            _ => {}
        }
    }
}

/// Microsoft Word `.docx` (`word/document.xml`, headers, footers, footnotes, comments).
fn extract_docx_text(path: &Path, max_bytes: usize) -> Option<String> {
    let file = File::open(path).ok()?;
    let mut archive = ZipArchive::new(file).ok()?;

    let mut targets: Vec<String> = Vec::new();
    let mut has_main = false;
    for i in 0..archive.len() {
        if let Ok(entry) = archive.by_index(i) {
            let Ok(name) = entry.name() else { continue };
            if name == "word/document.xml" {
                has_main = true;
            } else if (name.starts_with("word/header")
                || name.starts_with("word/footer")
                || name == "word/footnotes.xml"
                || name == "word/endnotes.xml"
                || name == "word/comments.xml")
                && name.ends_with(".xml")
            {
                targets.push(name.to_string());
            }
        }
    }
    targets.sort();
    if has_main {
        targets.insert(0, "word/document.xml".to_string());
    }

    let mut out = String::new();
    for entry_name in targets {
        if out.len() >= max_bytes {
            break;
        }
        if let Some(xml) = read_zip_entry_limited(&mut archive, &entry_name) {
            extract_xml_text_by_tags(&xml, &[b"t"], &[b"p", b"tr"], &mut out, max_bytes);
            if !out.is_empty() && !out.ends_with('\n') {
                out.push('\n');
            }
        }
    }
    Some(out)
}

/// Microsoft Excel `.xlsx` (sheet names + `xl/sharedStrings.xml` + worksheet inline strings & cell values).
fn extract_xlsx_text(path: &Path, max_bytes: usize) -> Option<String> {
    let file = File::open(path).ok()?;
    let mut archive = ZipArchive::new(file).ok()?;
    let mut out = String::new();

    // 1. Sheet tab names from xl/workbook.xml
    if let Some(wb_xml) = read_zip_entry_limited(&mut archive, "xl/workbook.xml") {
        let mut reader = Reader::from_reader(wb_xml.as_slice());
        let mut buf = Vec::new();
        loop {
            buf.clear();
            match reader.read_event_into(&mut buf) {
                Ok(Event::Empty(ref e)) | Ok(Event::Start(ref e))
                    if e.local_name().as_ref() == b"sheet" =>
                {
                    for attr in e.attributes().flatten() {
                        if attr.key.local_name().as_ref() == b"name" {
                            if let Ok(val) = attr.normalized_value(XmlVersion::Implicit1_0) {
                                append_truncated(&mut out, &val, max_bytes);
                                out.push(' ');
                            }
                        }
                    }
                }
                Ok(Event::Eof) | Err(_) => break,
                _ => {}
            }
        }
        if !out.is_empty() {
            out.push('\n');
        }
    }

    // 2. Shared string table (contains almost all text cells across the entire workbook)
    if let Some(ss_xml) = read_zip_entry_limited(&mut archive, "xl/sharedStrings.xml") {
        extract_xml_text_by_tags(&ss_xml, &[b"t"], &[b"si"], &mut out, max_bytes);
    }

    // 3. Worksheets: capture inline strings (<is><t>) and numeric/cached cell values (<v>) if room remains
    let mut sheet_entries: Vec<String> = Vec::new();
    for i in 0..archive.len() {
        if let Ok(entry) = archive.by_index(i) {
            let Ok(name) = entry.name() else { continue };
            if name.starts_with("xl/worksheets/sheet") && name.ends_with(".xml") {
                sheet_entries.push(name.to_string());
            }
        }
    }
    sheet_entries.sort();

    for sheet_name in sheet_entries {
        if out.len() >= max_bytes {
            break;
        }
        if let Some(xml) = read_zip_entry_limited(&mut archive, &sheet_name) {
            extract_xlsx_sheet_inline_and_numbers(&xml, &mut out, max_bytes);
        }
    }

    Some(out)
}

fn extract_xlsx_sheet_inline_and_numbers(xml_bytes: &[u8], out: &mut String, max_bytes: usize) {
    let mut reader = Reader::from_reader(xml_bytes);
    reader.config_mut().allow_dangling_amp = true;
    let mut buf = Vec::with_capacity(1024);
    let mut cell_is_shared_str = false;
    let mut in_inline_t = false;
    let mut in_value_v = false;

    loop {
        if out.len() >= max_bytes {
            break;
        }
        buf.clear();
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => {
                let local = e.local_name();
                match local.as_ref() {
                    b"c" => {
                        cell_is_shared_str = false;
                        for attr in e.attributes().flatten() {
                            if attr.key.local_name().as_ref() == b"t" && attr.value.as_ref() == b"s"
                            {
                                cell_is_shared_str = true;
                            }
                        }
                    }
                    b"t" => in_inline_t = true,
                    b"v" if !cell_is_shared_str => in_value_v = true,
                    _ => {}
                }
            }
            Ok(Event::End(ref e)) => {
                let local = e.local_name();
                match local.as_ref() {
                    b"c" => {
                        cell_is_shared_str = false;
                        in_inline_t = false;
                        in_value_v = false;
                    }
                    b"t" => {
                        in_inline_t = false;
                        out.push(' ');
                    }
                    b"v" => {
                        if in_value_v {
                            out.push(' ');
                        }
                        in_value_v = false;
                    }
                    b"row" => {
                        if !out.ends_with('\n') && !out.is_empty() {
                            out.push('\n');
                        }
                    }
                    _ => {}
                }
            }
            Ok(Event::Text(ref e)) if in_inline_t || in_value_v => {
                if let Ok(decoded) = e.decode() {
                    append_truncated(out, &decoded, max_bytes);
                }
            }
            Ok(Event::GeneralRef(ref e)) if in_inline_t || in_value_v => {
                append_xml_reference(out, e, max_bytes);
            }
            Ok(Event::CData(ref e)) if in_inline_t || in_value_v => {
                if let Ok(decoded) = e.decode() {
                    append_truncated(out, &decoded, max_bytes);
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
}

/// Microsoft PowerPoint `.pptx` (`ppt/slides/slide*.xml` and `ppt/notesSlides/notesSlide*.xml`).
fn extract_pptx_text(path: &Path, max_bytes: usize) -> Option<String> {
    let file = File::open(path).ok()?;
    let mut archive = ZipArchive::new(file).ok()?;

    let mut targets: Vec<String> = Vec::new();
    for i in 0..archive.len() {
        if let Ok(entry) = archive.by_index(i) {
            let Ok(name) = entry.name() else { continue };
            if (name.starts_with("ppt/slides/slide")
                || name.starts_with("ppt/notesSlides/notesSlide"))
                && name.ends_with(".xml")
            {
                targets.push(name.to_string());
            }
        }
    }
    targets.sort();

    let mut out = String::new();
    for name in targets {
        if out.len() >= max_bytes {
            break;
        }
        if let Some(xml) = read_zip_entry_limited(&mut archive, &name) {
            extract_xml_text_by_tags(&xml, &[b"t"], &[b"p"], &mut out, max_bytes);
            if !out.is_empty() && !out.ends_with('\n') {
                out.push('\n');
            }
        }
    }
    Some(out)
}

/// Hancom Hangul `.hwpx` (KS X 6101 OWPML ZIP container: `Contents/section*.xml`, `Contents/header.xml`).
fn extract_hwpx_text(path: &Path, max_bytes: usize) -> Option<String> {
    let file = File::open(path).ok()?;
    let mut archive = ZipArchive::new(file).ok()?;

    let mut sections: Vec<String> = Vec::new();
    for i in 0..archive.len() {
        if let Ok(entry) = archive.by_index(i) {
            let Ok(name) = entry.name() else { continue };
            let lower = name.to_ascii_lowercase();
            if (lower.starts_with("contents/section") || lower.starts_with("contents/masterpage"))
                && lower.ends_with(".xml")
            {
                sections.push(name.to_string());
            }
        }
    }
    sections.sort();

    let mut out = String::new();
    for sec in sections {
        if out.len() >= max_bytes {
            break;
        }
        if let Some(xml) = read_zip_entry_limited(&mut archive, &sec) {
            // In OWPML/HWPX, text lives inside <hp:t> and paragraphs end at <hp:p>, cells at <hp:tc>, rows at <hp:tr>
            extract_xml_text_by_tags(&xml, &[b"t"], &[b"p", b"tr", b"tc"], &mut out, max_bytes);
            if !out.is_empty() && !out.ends_with('\n') {
                out.push('\n');
            }
        }
    }
    Some(out)
}

/// OpenDocument `.odt`, `.ods`, `.odp` (`content.xml`).
fn extract_odf_text(path: &Path, max_bytes: usize) -> Option<String> {
    let file = File::open(path).ok()?;
    let mut archive = ZipArchive::new(file).ok()?;
    let xml = read_zip_entry_limited(&mut archive, "content.xml")?;
    let mut out = String::new();
    extract_xml_text_by_tags(
        &xml,
        &[b"p", b"h", b"span"],
        &[b"p", b"h", b"table-row"],
        &mut out,
        max_bytes,
    );
    Some(out)
}

/// Lightweight RTF plain-text extractor (strips control words, handles `\uN` Unicode escapes).
fn extract_rtf_text(path: &Path, max_bytes: usize) -> Option<String> {
    let bytes = fs::read(path).ok()?;
    let raw = String::from_utf8_lossy(&bytes);
    let mut out = String::new();
    let chars: Vec<char> = raw.chars().collect();
    let mut i = 0;
    let mut skip_depth: usize = 0;
    let mut brace_depth: usize = 0;

    while i < chars.len() && out.len() < max_bytes {
        match chars[i] {
            '{' => {
                brace_depth += 1;
                i += 1;
            }
            '}' => {
                if skip_depth > 0 && brace_depth <= skip_depth {
                    skip_depth = 0;
                }
                brace_depth = brace_depth.saturating_sub(1);
                i += 1;
            }
            '\\' => {
                i += 1;
                if i >= chars.len() {
                    break;
                }
                let next = chars[i];
                if next == '\\' || next == '{' || next == '}' {
                    if skip_depth == 0 {
                        out.push(next);
                    }
                    i += 1;
                } else if next == '*' {
                    // Ignorable destination group like {\*\...}
                    if skip_depth == 0 {
                        skip_depth = brace_depth;
                    }
                    i += 1;
                } else if next == '\'' {
                    // Hex escape \'xx (skip 2 hex digits)
                    i = (i + 3).min(chars.len());
                } else if next.is_ascii_alphabetic() {
                    let start = i;
                    while i < chars.len() && chars[i].is_ascii_alphabetic() {
                        i += 1;
                    }
                    let word: String = chars[start..i].iter().collect();
                    let num_start = i;
                    if i < chars.len() && chars[i] == '-' {
                        i += 1;
                    }
                    while i < chars.len() && chars[i].is_ascii_digit() {
                        i += 1;
                    }
                    let num_str: String = chars[num_start..i].iter().collect();
                    if i < chars.len() && chars[i] == ' ' {
                        i += 1;
                    }

                    if matches!(
                        word.as_str(),
                        "fonttbl"
                            | "colortbl"
                            | "stylesheet"
                            | "info"
                            | "pict"
                            | "header"
                            | "footer"
                    ) {
                        if skip_depth == 0 {
                            skip_depth = brace_depth;
                        }
                    } else if skip_depth == 0 {
                        if word == "par" || word == "line" {
                            out.push('\n');
                        } else if word == "tab" {
                            out.push(' ');
                        } else if word == "u" {
                            if let Ok(code_i32) = num_str.parse::<i32>() {
                                let code_u16 = if code_i32 < 0 {
                                    (code_i32 + 65536) as u32
                                } else {
                                    code_i32 as u32
                                };
                                if let Some(ch) = char::from_u32(code_u16) {
                                    out.push(ch);
                                }
                                // Skip replacement char (usually '?')
                                if i < chars.len() && chars[i] == '?' {
                                    i += 1;
                                }
                            }
                        }
                    }
                } else {
                    i += 1;
                }
            }
            '\r' | '\n' => {
                i += 1;
            }
            ch => {
                if skip_depth == 0 {
                    out.push(ch);
                }
                i += 1;
            }
        }
    }

    Some(out)
}

/// Append a `&name;` / `&#N;` reference, which quick-xml reports separately from the text around it.
/// References that cannot be resolved are kept verbatim so the sentence stays intact.
fn append_xml_reference(out: &mut String, reference: &BytesRef<'_>, max_bytes: usize) {
    if let Ok(Some(ch)) = reference.resolve_char_ref() {
        append_truncated(out, ch.encode_utf8(&mut [0; 4]), max_bytes);
    } else if let Ok(name) = reference.decode() {
        match resolve_xml_entity(&name) {
            Some(resolved) => append_truncated(out, resolved, max_bytes),
            None => append_truncated(out, &format!("&{name};"), max_bytes),
        }
    }
}

fn append_truncated(out: &mut String, piece: &str, max_bytes: usize) {
    if out.len() >= max_bytes {
        return;
    }
    let remaining = max_bytes - out.len();
    if piece.len() <= remaining {
        out.push_str(piece);
    } else {
        let mut end = remaining;
        while end > 0 && !piece.is_char_boundary(end) {
            end -= 1;
        }
        out.push_str(&piece[..end]);
    }
}

fn collapse_excess_whitespace(input: &str, max_bytes: usize) -> String {
    let mut out = String::with_capacity(input.len().min(max_bytes));
    let mut prev_newline = false;
    let mut prev_space = false;

    for ch in input.chars() {
        if out.len() >= max_bytes {
            break;
        }
        if ch == '\r' {
            continue;
        }
        if ch == '\n' {
            if !prev_newline && !out.is_empty() {
                out.push('\n');
                prev_newline = true;
                prev_space = false;
            }
        } else if ch.is_whitespace() {
            if !prev_space && !prev_newline && !out.is_empty() {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(ch);
            prev_newline = false;
            prev_space = false;
        }
    }
    out.trim().to_string()
}
