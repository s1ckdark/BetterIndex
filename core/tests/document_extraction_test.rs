use betterindex::config::Config;
use betterindex::db::IndexDb;
use betterindex::extract::{DocumentKind, classify_document, extract_document_text};
use betterindex::indexer::{ScanProgress, scan_all_tiers};
use betterindex::mcp::McpServer;
use betterindex::models::SearchQuery;
use serde_json::{Value, json};
use std::fs::{self, File};
use std::io::Write;
use std::path::Path;
use std::sync::{Arc, Mutex};
use tempfile::tempdir;
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

fn write_zip_entries(path: &Path, entries: &[(&str, &str)]) {
    let file = File::create(path).unwrap();
    let mut zip = ZipWriter::new(file);
    let opts = SimpleFileOptions::default();
    for (name, body) in entries {
        zip.start_file(*name, opts).unwrap();
        zip.write_all(body.as_bytes()).unwrap();
    }
    zip.finish().unwrap();
}

/// Build a valid single-page PDF 1.4 with embedded Helvetica text for macOS PDFKit verification.
fn write_minimal_pdf(path: &Path, text: &str) {
    let stream = format!("BT /F1 18 Tf 72 720 Td ({text}) Tj ET");
    let objs = [
        "1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n".to_string(),
        "2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n".to_string(),
        "3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>\nendobj\n".to_string(),
        "4 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj\n".to_string(),
        format!(
            "5 0 obj\n<< /Length {} >>\nstream\n{}\nendstream\nendobj\n",
            stream.len(),
            stream
        ),
    ];

    let mut pdf = String::from("%PDF-1.4\n");
    let mut offsets = Vec::new();
    for obj in &objs {
        offsets.push(pdf.len());
        pdf.push_str(obj);
    }
    let xref_pos = pdf.len();
    pdf.push_str(&format!(
        "xref\n0 {}\n0000000000 65535 f \n",
        objs.len() + 1
    ));
    for off in offsets {
        pdf.push_str(&format!("{off:010} 00000 n \n"));
    }
    pdf.push_str(&format!(
        "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{}\n%%EOF\n",
        objs.len() + 1,
        xref_pos
    ));
    fs::write(path, pdf.as_bytes()).unwrap();
}

#[test]
fn extracts_text_from_docx_xlsx_pptx_hwpx_odt_rtf_and_pdf() {
    let dir = tempdir().unwrap();

    // 1. DOCX
    let docx_path = dir.path().join("제안서.docx");
    write_zip_entries(
        &docx_path,
        &[(
            "word/document.xml",
            r#"<?xml version="1.0" encoding="UTF-8"?>
            <w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
              <w:body>
                <w:p><w:r><w:t>2026년 AI 검색 플랫폼 제안서</w:t></w:r></w:p>
                <w:p><w:r><w:t>핵심 키워드: BetterIndexDocxToken</w:t></w:r></w:p>
              </w:body>
            </w:document>"#,
        )],
    );
    assert_eq!(classify_document(&docx_path), Some(DocumentKind::Docx));
    let docx_txt = extract_document_text(&docx_path, DocumentKind::Docx, 65536).unwrap();
    assert!(docx_txt.contains("AI 검색 플랫폼 제안서"));
    assert!(docx_txt.contains("BetterIndexDocxToken"));

    // 2. XLSX
    let xlsx_path = dir.path().join("매출현황.xlsx");
    write_zip_entries(
        &xlsx_path,
        &[
            (
                "xl/workbook.xml",
                r#"<?xml version="1.0" encoding="UTF-8"?>
                <workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
                  <sheets><sheet name="분기실적시트" sheetId="1"/></sheets>
                </workbook>"#,
            ),
            (
                "xl/sharedStrings.xml",
                r#"<?xml version="1.0" encoding="UTF-8"?>
                <sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
                  <si><t>상반기 영업이익</t></si>
                  <si><t>BetterIndexXlsxMetric</t></si>
                </sst>"#,
            ),
            (
                "xl/worksheets/sheet1.xml",
                r#"<?xml version="1.0" encoding="UTF-8"?>
                <worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
                  <sheetData>
                    <row r="1">
                      <c r="A1" t="s"><v>0</v></c>
                      <c r="B1"><v>987654</v></c>
                      <c r="C1" t="inlineStr"><is><t>인라인메모셀</t></is></c>
                    </row>
                  </sheetData>
                </worksheet>"#,
            ),
        ],
    );
    assert_eq!(classify_document(&xlsx_path), Some(DocumentKind::Xlsx));
    let xlsx_txt = extract_document_text(&xlsx_path, DocumentKind::Xlsx, 65536).unwrap();
    assert!(xlsx_txt.contains("분기실적시트"));
    assert!(xlsx_txt.contains("상반기 영업이익"));
    assert!(xlsx_txt.contains("BetterIndexXlsxMetric"));
    assert!(xlsx_txt.contains("인라인메모셀"));
    assert!(xlsx_txt.contains("987654"));

    // 3. PPTX
    let pptx_path = dir.path().join("발표자료.pptx");
    write_zip_entries(
        &pptx_path,
        &[(
            "ppt/slides/slide1.xml",
            r#"<?xml version="1.0" encoding="UTF-8"?>
            <p:sld xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main">
              <p:cSld><p:spTree><p:sp><p:txBody>
                <a:p><a:r><a:t>아키텍처 발표 슬라이드 BetterIndexPptxDeck</a:t></a:r></a:p>
              </p:txBody></p:sp></p:spTree></p:cSld>
            </p:sld>"#,
        )],
    );
    let pptx_txt = extract_document_text(&pptx_path, DocumentKind::Pptx, 65536).unwrap();
    assert!(pptx_txt.contains("아키텍처 발표 슬라이드"));
    assert!(pptx_txt.contains("BetterIndexPptxDeck"));

    // 4. HWPX (Hancom Hangul OWPML standard)
    let hwpx_path = dir.path().join("용역계약서.hwpx");
    write_zip_entries(
        &hwpx_path,
        &[(
            "Contents/section0.xml",
            r#"<?xml version="1.0" encoding="UTF-8"?>
            <hs:sec xmlns:hs="http://www.hancom.co.kr/hwpml/2011/section"
                    xmlns:hp="http://www.hancom.co.kr/hwpml/2011/paragraph">
              <hp:p>
                <hp:run><hp:t>소프트웨어 개발 용역 표준계약서</hp:t></hp:run>
              </hp:p>
              <hp:p>
                <hp:run><hp:t>특약사항: BetterIndexHwpxClause 납품 검수 기준</hp:t></hp:run>
              </hp:p>
            </hs:sec>"#,
        )],
    );
    assert_eq!(classify_document(&hwpx_path), Some(DocumentKind::Hwpx));
    let hwpx_txt = extract_document_text(&hwpx_path, DocumentKind::Hwpx, 65536).unwrap();
    assert!(hwpx_txt.contains("소프트웨어 개발 용역 표준계약서"));
    assert!(hwpx_txt.contains("BetterIndexHwpxClause"));

    // 5. RTF (with Unicode escape for 한글 '가' = 44032)
    let rtf_path = dir.path().join("memo.rtf");
    fs::write(
        &rtf_path,
        r"{\rtf1\ansi{\fonttbl\f0 Helvetica;}Hello BetterIndexRtfToken \u44032?\par Second line}",
    )
    .unwrap();
    let rtf_txt = extract_document_text(&rtf_path, DocumentKind::Rtf, 65536).unwrap();
    assert!(rtf_txt.contains("BetterIndexRtfToken"));
    assert!(rtf_txt.contains("가"));

    // 6. PDF via native macOS PDFKit
    let pdf_path = dir.path().join("report.pdf");
    write_minimal_pdf(&pdf_path, "BetterIndexPdfKitExtractionSuccess 2026");
    assert_eq!(classify_document(&pdf_path), Some(DocumentKind::Pdf));
    let pdf_txt = extract_document_text(&pdf_path, DocumentKind::Pdf, 65536).unwrap();
    assert!(pdf_txt.contains("BetterIndexPdfKitExtractionSuccess"));

    // 7. Corrupt PDF must return None cleanly without panicking or crashing
    let bad_pdf = dir.path().join("corrupt.pdf");
    fs::write(&bad_pdf, b"%PDF-1.4\nnot valid binary junk").unwrap();
    assert_eq!(
        extract_document_text(&bad_pdf, DocumentKind::Pdf, 65536),
        None
    );
}

#[tokio::test]
async fn indexer_and_mcp_search_and_read_rich_documents_end_to_end() {
    let workspace = tempdir().unwrap();
    let data_dir = tempdir().unwrap();

    let hot_dir = workspace.path().join("hot_docs");
    let cold_dir = workspace.path().join("cold_docs");
    fs::create_dir_all(&hot_dir).unwrap();
    fs::create_dir_all(&cold_dir).unwrap();

    let hwpx_path = hot_dir.join("기밀계약서.hwpx");
    write_zip_entries(
        &hwpx_path,
        &[(
            "Contents/section0.xml",
            r#"<?xml version="1.0" encoding="UTF-8"?>
            <hs:sec xmlns:hs="http://www.hancom.co.kr/hwpml/2011/section"
                    xmlns:hp="http://www.hancom.co.kr/hwpml/2011/paragraph">
              <hp:p><hp:run><hp:t>제1조 비밀유지 의무 및 손해배상 조항</hp:t></hp:run></hp:p>
            </hs:sec>"#,
        )],
    );

    let pdf_path = hot_dir.join("architecture_spec.pdf");
    write_minimal_pdf(&pdf_path, "BetterIndex Native PDFKit FullText Search");

    // Cold tier DOCX (index_content = false, so on-demand MCP get_document_text must still work!)
    let cold_docx = cold_dir.join("archive_summary.docx");
    write_zip_entries(
        &cold_docx,
        &[(
            "word/document.xml",
            r#"<?xml version="1.0" encoding="UTF-8"?>
            <w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
              <w:body><w:p><w:r><w:t>콜드 아카이브 온디맨드 추출 테스트</w:t></w:r></w:p></w:body>
            </w:document>"#,
        )],
    );

    let mut cfg = Config::default();
    cfg.data_dir = Some(data_dir.path().to_path_buf());
    cfg.tiers.hot.roots = vec![hot_dir];
    cfg.tiers.warm.roots = Vec::new();
    cfg.tiers.cold.roots = vec![cold_dir];
    cfg.tiers.cold.index_content = false;
    let cfg_path = data_dir.path().join("config.toml");
    cfg.save(Some(&cfg_path)).unwrap();

    let db = Arc::new(Mutex::new(IndexDb::open(&cfg.db_path()).unwrap()));
    scan_all_tiers(&db, &cfg, false, &ScanProgress::default()).unwrap();

    // Direct FTS search inside HWPX and PDF
    {
        let guard = db.lock().unwrap();
        let hwpx_hits = guard.search(&SearchQuery::simple("손해배상")).unwrap();
        assert_eq!(hwpx_hits.hits.len(), 1);
        assert_eq!(hwpx_hits.hits[0].name, "기밀계약서.hwpx");
        assert!(
            hwpx_hits.hits[0]
                .snippet
                .as_deref()
                .unwrap()
                .contains("손해배상")
        );

        let pdf_hits = guard.search(&SearchQuery::simple("PDFKit")).unwrap();
        assert_eq!(pdf_hits.hits.len(), 1);
        assert_eq!(pdf_hits.hits[0].name, "architecture_spec.pdf");
    }

    // MCP tools: search_files + get_document_text (both indexed Hot HWPX and on-demand Cold DOCX!)
    let mcp = McpServer::new(Some(&cfg_path)).unwrap();

    let list_resp = mcp
        .handle_line(r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#)
        .await
        .unwrap();
    assert_eq!(list_resp["result"]["tools"].as_array().unwrap().len(), 9);

    let read_hwpx = json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/call",
        "params": {
            "name": "get_document_text",
            "arguments": { "path": hwpx_path.to_string_lossy() }
        }
    });
    let hwpx_resp = mcp.handle_line(&read_hwpx.to_string()).await.unwrap();
    assert_eq!(hwpx_resp["result"]["isError"], false);
    let parsed_hwpx: Value =
        serde_json::from_str(hwpx_resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert!(
        parsed_hwpx["text"]
            .as_str()
            .unwrap()
            .contains("비밀유지 의무")
    );

    let read_cold = json!({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "tools/call",
        "params": {
            "name": "get_document_text",
            "arguments": { "path": cold_docx.to_string_lossy() }
        }
    });
    let cold_resp = mcp.handle_line(&read_cold.to_string()).await.unwrap();
    assert_eq!(cold_resp["result"]["isError"], false);
    let parsed_cold: Value =
        serde_json::from_str(cold_resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(parsed_cold["source"], "on_demand");
    assert!(
        parsed_cold["text"]
            .as_str()
            .unwrap()
            .contains("콜드 아카이브 온디맨드 추출")
    );
}

/// XML references must stay in place inside a sentence and be decoded exactly once.
#[test]
fn decodes_xml_references_once_in_every_zip_document_format() {
    let dir = tempdir().unwrap();
    // Predefined entities, decimal/hex character references (한 = U+D55C, 글 = U+AE00),
    // double-escaped input that must be decoded one level only, and CDATA kept verbatim.
    let body = "연구&amp;개발 &lt;초안&gt; &quot;인용&quot; &apos;강조&apos; &#54620;&#xAE00;문서 \
                &amp;lt;원문&amp;gt; &amp;#44032; <![CDATA[A&B &amp; <태그>]]> 끝";
    let expected =
        "연구&개발 <초안> \"인용\" '강조' 한글문서 &lt;원문&gt; &#44032; A&B &amp; <태그> 끝";

    let cases = [
        (
            "refs.docx",
            DocumentKind::Docx,
            "word/document.xml",
            "w:p",
            "w:t",
        ),
        (
            "refs.pptx",
            DocumentKind::Pptx,
            "ppt/slides/slide1.xml",
            "a:p",
            "a:t",
        ),
        (
            "refs.hwpx",
            DocumentKind::Hwpx,
            "Contents/section0.xml",
            "hp:p",
            "hp:t",
        ),
        (
            "refs.odt",
            DocumentKind::OpenDocument,
            "content.xml",
            "text:p",
            "text:span",
        ),
        (
            "shared.xlsx",
            DocumentKind::Xlsx,
            "xl/sharedStrings.xml",
            "si",
            "t",
        ),
        (
            "inline.xlsx",
            DocumentKind::Xlsx,
            "xl/worksheets/sheet1.xml",
            "c",
            "t",
        ),
    ];
    for (file_name, kind, entry, block, text) in cases {
        let path = dir.path().join(file_name);
        let xml = format!("<root><{block}><{text}>{body}</{text}></{block}></root>");
        write_zip_entries(&path, &[(entry, &xml)]);
        assert_eq!(
            extract_document_text(&path, kind, 65536).as_deref(),
            Some(expected),
            "{file_name}"
        );
    }
}

#[test]
fn decodes_xlsx_sheet_name_attribute_and_cell_value_references_once() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("시트.xlsx");
    write_zip_entries(
        &path,
        &[
            (
                "xl/workbook.xml",
                r#"<workbook><sheets><sheet name="연구&amp;개발 &#54620;&#xAE00; &amp;lt;" sheetId="1"/></sheets></workbook>"#,
            ),
            (
                "xl/worksheets/sheet1.xml",
                r#"<worksheet><sheetData><row><c t="str"><v>매출&amp;이익 &#44032;</v></c></row></sheetData></worksheet>"#,
            ),
        ],
    );
    assert_eq!(
        extract_document_text(&path, DocumentKind::Xlsx, 65536).as_deref(),
        Some("연구&개발 한글 &lt; \n매출&이익 가")
    );
}

#[test]
fn malformed_references_keep_surrounding_text_and_output_limit_holds() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("limits.docx");
    write_zip_entries(
        &path,
        &[(
            "word/document.xml",
            "<w:document><w:p><w:t>앞문장 &unknown; &#0; 연구 & 개발</w:t></w:p><w:p><w:t>뒷문장</w:t></w:p></w:document>",
        )],
    );
    assert_eq!(
        extract_document_text(&path, DocumentKind::Docx, 65536).as_deref(),
        Some("앞문장 &unknown; &#0; 연구 & 개발\n뒷문장")
    );

    // "가&" is 4 bytes; the next reference decodes to 3 bytes and must not be split at the cap.
    write_zip_entries(
        &path,
        &[(
            "word/document.xml",
            "<w:document><w:p><w:t>가&amp;&#45208;&#45796;</w:t></w:p></w:document>",
        )],
    );
    for (limit, expected) in [(3, "가"), (4, "가&"), (6, "가&"), (7, "가&나")] {
        assert_eq!(
            extract_document_text(&path, DocumentKind::Docx, limit).as_deref(),
            Some(expected),
            "limit {limit}"
        );
    }
}
