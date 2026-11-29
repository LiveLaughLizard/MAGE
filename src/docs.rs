//! What `read` makes of files that aren't plain text: images (shown to the model),
//! PDFs (text by page), Jupyter notebooks (cells and their outputs), and Office files
//! (Word paragraphs, spreadsheet sheets as tables, slide text).

use base64::Engine as _;
use serde_json::Value;
use std::io::Read as _;
use std::path::Path;

/// What reading a document gives the model.
pub struct Document {
    pub text: String,
    /// Images to show it: (media type, base64 data).
    pub images: Vec<(String, String)>,
}

/// The longest side an image is sent at (providers scale bigger ones down anyway, and
/// charge for the pixels).
const MAX_SIDE: u32 = 1568;
/// Text past this many characters is cut, with a note to read further with `pages`.
const MAX_TEXT: usize = 100_000;

/// The kinds `read` handles here, by extension.
pub fn handles(path: &Path) -> bool {
    matches!(
        extension(path).as_str(),
        "png"
            | "jpg"
            | "jpeg"
            | "gif"
            | "webp"
            | "pdf"
            | "ipynb"
            | "docx"
            | "xlsx"
            | "xlsm"
            | "xls"
            | "ods"
            | "pptx"
    )
}

fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}

/// Reads `bytes` (the file at `path`). `pages` picks a range of a PDF, like "3-5".
pub fn read(path: &Path, bytes: &[u8], pages: Option<&str>) -> anyhow::Result<Document> {
    match extension(path).as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" => image(bytes),
        "pdf" => pdf(bytes, pages),
        "ipynb" => notebook(bytes),
        "docx" => docx(bytes),
        "xlsx" | "xlsm" | "xls" | "ods" => spreadsheet(path),
        "pptx" => pptx(bytes),
        other => anyhow::bail!("can't read .{other} files"),
    }
}

/// An image, scaled down to fit `MAX_SIDE`, as PNG (or JPEG for photos).
pub fn image(bytes: &[u8]) -> anyhow::Result<Document> {
    let picture = image::load_from_memory(bytes)?;
    let (width, height) = (picture.width(), picture.height());
    let picture = if width.max(height) > MAX_SIDE {
        picture.resize(MAX_SIDE, MAX_SIDE, image::imageops::FilterType::Triangle)
    } else {
        picture
    };
    // PNG keeps screenshots and diagrams sharp; JPEG keeps photos small.
    let mut png = Vec::new();
    picture.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)?;
    let (media, data) = if png.len() > 1_500_000 {
        let mut jpeg = Vec::new();
        picture.to_rgb8().write_to(
            &mut std::io::Cursor::new(&mut jpeg),
            image::ImageFormat::Jpeg,
        )?;
        ("image/jpeg", jpeg)
    } else {
        ("image/png", png)
    };
    Ok(Document {
        text: format!(
            "An image, {width}×{height}{} (shown below).",
            if width.max(height) > MAX_SIDE {
                format!(", scaled to {}×{}", picture.width(), picture.height())
            } else {
                String::new()
            }
        ),
        images: vec![(
            media.to_owned(),
            base64::engine::general_purpose::STANDARD.encode(data),
        )],
    })
}

/// "3-5", "7" or "2-" as a 1-based inclusive range within `count`.
fn page_range(pages: Option<&str>, count: u32) -> anyhow::Result<(u32, u32)> {
    let Some(pages) = pages.map(str::trim).filter(|p| !p.is_empty()) else {
        return Ok((1, count));
    };
    let (first, last) = match pages.split_once('-') {
        Some((a, b)) => (
            a.trim().parse().unwrap_or(1),
            if b.trim().is_empty() {
                count
            } else {
                b.trim().parse()?
            },
        ),
        None => {
            let n: u32 = pages.parse()?;
            (n, n)
        }
    };
    if first < 1 || first > count || last < first {
        anyhow::bail!("pages {pages} isn't within 1-{count}");
    }
    Ok((first, last.min(count)))
}

fn pdf(bytes: &[u8], pages: Option<&str>) -> anyhow::Result<Document> {
    let document = lopdf::Document::load_mem(bytes)?;
    let numbers: Vec<u32> = document.get_pages().keys().copied().collect();
    let count = numbers.len() as u32;
    if count == 0 {
        anyhow::bail!("the PDF has no pages");
    }
    let (first, last) = page_range(pages, count)?;
    let mut text = format!(
        "A PDF of {count} page{}.\n",
        if count == 1 { "" } else { "s" }
    );
    let mut any = false;
    for page in first..=last {
        let body = document.extract_text(&[page]).unwrap_or_default();
        let body = body.trim();
        any |= !body.is_empty();
        text.push_str(&format!("\n--- page {page} ---\n{body}\n"));
        if text.len() > MAX_TEXT {
            text.truncate(crate::tools::floor_char(&text, MAX_TEXT));
            text.push_str(&format!(
                "\n\n[Cut here: read on with pages=\"{}-{last}\".]",
                page + 1
            ));
            break;
        }
    }
    if !any {
        text.push_str(
            "\n(No text layer on these pages: it may be scanned. Converting pages to images \
             would be needed to read them.)",
        );
    }
    Ok(Document {
        text,
        images: Vec::new(),
    })
}

/// A notebook's cells in order, with their outputs (images shown).
fn notebook(bytes: &[u8]) -> anyhow::Result<Document> {
    let json: Value = serde_json::from_slice(bytes)?;
    let join = |v: &Value| -> String {
        match v {
            Value::String(s) => s.clone(),
            Value::Array(lines) => lines.iter().filter_map(Value::as_str).collect(),
            _ => String::new(),
        }
    };
    let mut text = String::new();
    let mut images = Vec::new();
    for (i, cell) in json["cells"].as_array().into_iter().flatten().enumerate() {
        let kind = cell["cell_type"].as_str().unwrap_or("code");
        text.push_str(&format!(
            "\n# cell {} ({kind})\n{}\n",
            i + 1,
            join(&cell["source"])
        ));
        for output in cell["outputs"].as_array().into_iter().flatten() {
            let data = &output["data"];
            if let Some(png) = data["image/png"].as_str() {
                if images.len() < 8 {
                    images.push(("image/png".to_owned(), png.replace('\n', "")));
                    text.push_str("[output: an image, shown below]\n");
                }
            } else if !output["text"].is_null() {
                text.push_str(&format!("[output]\n{}\n", join(&output["text"])));
            } else if !data["text/plain"].is_null() {
                text.push_str(&format!("[output]\n{}\n", join(&data["text/plain"])));
            } else if output["output_type"] == "error" {
                text.push_str(&format!(
                    "[error] {}: {}\n",
                    output["ename"].as_str().unwrap_or(""),
                    output["evalue"].as_str().unwrap_or("")
                ));
            }
        }
    }
    if text.len() > MAX_TEXT {
        text = crate::tools::truncate_middle(&text, MAX_TEXT);
    }
    Ok(Document { text, images })
}

fn zip_entry(bytes: &[u8], name: &str) -> anyhow::Result<String> {
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes))?;
    let mut file = archive.by_name(name)?;
    let mut text = String::new();
    file.read_to_string(&mut text)?;
    Ok(text)
}

/// The text of the elements named `text_tag`, a line per `para_tag`.
fn xml_text(xml: &str, para_tag: &str, text_tag: &str) -> anyhow::Result<String> {
    let document = roxmltree::Document::parse(xml)?;
    let mut out = String::new();
    for para in document
        .descendants()
        .filter(|n| n.tag_name().name() == para_tag)
    {
        let line: String = para
            .descendants()
            .filter(|n| n.tag_name().name() == text_tag)
            .filter_map(|n| n.text())
            .collect();
        if !line.trim().is_empty() {
            out.push_str(&line);
            out.push('\n');
        }
    }
    Ok(out)
}

fn docx(bytes: &[u8]) -> anyhow::Result<Document> {
    let xml = zip_entry(bytes, "word/document.xml")?;
    let mut text = xml_text(&xml, "p", "t")?;
    if text.len() > MAX_TEXT {
        text = crate::tools::truncate_middle(&text, MAX_TEXT);
    }
    Ok(Document {
        text,
        images: Vec::new(),
    })
}

fn pptx(bytes: &[u8]) -> anyhow::Result<Document> {
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes))?;
    let mut slides: Vec<(u32, String)> = Vec::new();
    for i in 0..archive.len() {
        let mut file = archive.by_index(i)?;
        let name = file.name().to_owned();
        let Some(n) = name
            .strip_prefix("ppt/slides/slide")
            .and_then(|r| r.strip_suffix(".xml"))
            .and_then(|n| n.parse().ok())
        else {
            continue;
        };
        let mut xml = String::new();
        file.read_to_string(&mut xml)?;
        slides.push((n, xml_text(&xml, "p", "t")?));
    }
    slides.sort();
    let mut text = String::new();
    for (n, body) in slides {
        text.push_str(&format!("\n--- slide {n} ---\n{body}"));
    }
    Ok(Document {
        text,
        images: Vec::new(),
    })
}

fn spreadsheet(path: &Path) -> anyhow::Result<Document> {
    use calamine::Reader as _;
    let mut workbook = calamine::open_workbook_auto(path)?;
    let mut text = String::new();
    for name in workbook.sheet_names().to_owned() {
        let Ok(range) = workbook.worksheet_range(&name) else {
            continue;
        };
        let (rows, cols) = range.get_size();
        text.push_str(&format!(
            "\n--- sheet {name} ({rows} rows × {cols} columns) ---\n"
        ));
        for row in range.rows().take(500) {
            let cells: Vec<String> = row
                .iter()
                .map(|c| c.to_string().replace('\t', " "))
                .collect();
            text.push_str(&cells.join("\t"));
            text.push('\n');
        }
        if rows > 500 {
            text.push_str(&format!("[… {} more rows]\n", rows - 500));
        }
        if text.len() > MAX_TEXT {
            text = crate::tools::truncate_middle(&text, MAX_TEXT);
            break;
        }
    }
    Ok(Document {
        text,
        images: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;

    fn zipped(entries: &[(&str, &str)]) -> Vec<u8> {
        let mut buffer = std::io::Cursor::new(Vec::new());
        {
            let mut writer = zip::ZipWriter::new(&mut buffer);
            for (name, body) in entries {
                writer
                    .start_file(*name, zip::write::SimpleFileOptions::default())
                    .unwrap();
                writer.write_all(body.as_bytes()).unwrap();
            }
            writer.finish().unwrap();
        }
        buffer.into_inner()
    }

    #[test]
    fn images_are_scaled_and_encoded() {
        let big = image::RgbImage::from_pixel(3000, 1000, image::Rgb([200, 30, 30]));
        let mut png = Vec::new();
        image::DynamicImage::ImageRgb8(big)
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let doc = image(&png).unwrap();
        assert!(
            doc.text.contains("3000×1000, scaled to 1568×523"),
            "{}",
            doc.text
        );
        assert_eq!(doc.images.len(), 1);
        let back = base64::engine::general_purpose::STANDARD
            .decode(&doc.images[0].1)
            .unwrap();
        let small = image::load_from_memory(&back).unwrap();
        assert_eq!(small.width(), 1568);
    }

    #[test]
    fn office_files_and_notebooks_read_as_text() {
        let docx = zipped(&[(
            "word/document.xml",
            r#"<w:document xmlns:w="w"><w:body><w:p><w:r><w:t>Hello</w:t></w:r><w:r><w:t> world</w:t></w:r></w:p><w:p><w:r><w:t>Second</w:t></w:r></w:p></w:body></w:document>"#,
        )]);
        assert_eq!(
            read(Path::new("a.docx"), &docx, None).unwrap().text,
            "Hello world\nSecond\n"
        );
        let pptx = zipped(&[
            (
                "ppt/slides/slide2.xml",
                r#"<p:sld xmlns:a="a" xmlns:p="p"><a:p><a:r><a:t>Two</a:t></a:r></a:p></p:sld>"#,
            ),
            (
                "ppt/slides/slide1.xml",
                r#"<p:sld xmlns:a="a" xmlns:p="p"><a:p><a:r><a:t>One</a:t></a:r></a:p></p:sld>"#,
            ),
        ]);
        let slides = read(Path::new("a.pptx"), &pptx, None).unwrap().text;
        assert!(slides.find("One").unwrap() < slides.find("Two").unwrap());
        let notebook = serde_json::json!({"cells": [
            {"cell_type": "code", "source": ["print(1)\n"], "outputs": [{"output_type": "stream", "text": ["1\n"]}]},
            {"cell_type": "markdown", "source": "# Notes"}
        ]});
        let read_back = read(Path::new("a.ipynb"), notebook.to_string().as_bytes(), None).unwrap();
        assert!(read_back.text.contains("print(1)") && read_back.text.contains("[output]\n1"));
        assert!(read_back.text.contains("# cell 2 (markdown)"));
    }

    /// A PDF with one line of text on each page.
    fn pdf_with(pages: &[&str]) -> Vec<u8> {
        use lopdf::content::{Content, Operation};
        use lopdf::{Document, Object, Stream, dictionary};
        let mut doc = Document::with_version("1.5");
        let pages_id = doc.new_object_id();
        let font_id = doc.add_object(dictionary! {
            "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Courier",
        });
        let resources_id =
            doc.add_object(dictionary! { "Font" => dictionary! { "F1" => font_id } });
        let mut kids = Vec::new();
        for text in pages {
            let content = Content {
                operations: vec![
                    Operation::new("BT", vec![]),
                    Operation::new("Tf", vec!["F1".into(), 24.into()]),
                    Operation::new("Td", vec![72.into(), 700.into()]),
                    Operation::new("Tj", vec![Object::string_literal(*text)]),
                    Operation::new("ET", vec![]),
                ],
            };
            let content_id = doc.add_object(Stream::new(dictionary! {}, content.encode().unwrap()));
            let page_id = doc.add_object(dictionary! {
                "Type" => "Page", "Parent" => pages_id, "Contents" => content_id,
            });
            kids.push(page_id.into());
        }
        let count = kids.len() as i64;
        doc.objects.insert(
            pages_id,
            Object::Dictionary(dictionary! {
                "Type" => "Pages", "Kids" => kids, "Count" => count,
                "Resources" => resources_id,
                "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
            }),
        );
        let catalog_id = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
        doc.trailer.set("Root", catalog_id);
        let mut out = Vec::new();
        doc.save_to(&mut out).unwrap();
        out
    }

    #[test]
    fn pdfs_read_by_page() {
        let pdf = pdf_with(&["Hello first page", "Second page here"]);
        let all = read(Path::new("a.pdf"), &pdf, None).unwrap().text;
        assert!(all.starts_with("A PDF of 2 pages."), "{all}");
        assert!(
            all.contains("Hello first page") && all.contains("Second page here"),
            "{all}"
        );
        let second = read(Path::new("a.pdf"), &pdf, Some("2")).unwrap().text;
        assert!(
            !second.contains("Hello first") && second.contains("--- page 2 ---"),
            "{second}"
        );
        assert!(read(Path::new("a.pdf"), &pdf, Some("5")).is_err());
    }

    #[test]
    fn page_ranges() {
        assert_eq!(page_range(None, 9).unwrap(), (1, 9));
        assert_eq!(page_range(Some("3-5"), 9).unwrap(), (3, 5));
        assert_eq!(page_range(Some("7"), 9).unwrap(), (7, 7));
        assert_eq!(page_range(Some("8-"), 9).unwrap(), (8, 9));
        assert!(page_range(Some("12"), 9).is_err());
    }
}
