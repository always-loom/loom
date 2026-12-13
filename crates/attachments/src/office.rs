//! Convert DOCX, spreadsheet, and CSV contents to bounded plain text.

use std::io::{Cursor, Read};

use calamine::{open_workbook_auto_from_rs, Reader};
use quick_xml::{events::Event, Reader as XmlReader};

use crate::{limits::AttachmentLimits, text, AttachmentError, Result};

const MAX_DOCX_XML_BYTES: u64 = 10 * 1024 * 1024;

pub fn extract_word_text(data: &[u8], max_chars: usize) -> Result<String> {
    let mut archive = zip::ZipArchive::new(Cursor::new(data))
        .map_err(|error| AttachmentError::Invalid(format!("invalid DOCX archive: {error}")))?;
    let document = archive
        .by_name("word/document.xml")
        .map_err(|error| AttachmentError::Invalid(format!("DOCX has no document body: {error}")))?;
    if document.size() > MAX_DOCX_XML_BYTES {
        return Err(AttachmentError::TooLarge {
            size: document.size(),
            limit: MAX_DOCX_XML_BYTES,
        });
    }
    let mut xml = Vec::new();
    document
        .take(MAX_DOCX_XML_BYTES + 1)
        .read_to_end(&mut xml)
        .map_err(|error| AttachmentError::Invalid(format!("could not read DOCX body: {error}")))?;
    if xml.len() as u64 > MAX_DOCX_XML_BYTES {
        return Err(AttachmentError::TooLarge {
            size: xml.len() as u64,
            limit: MAX_DOCX_XML_BYTES,
        });
    }
    extract_docx_xml_text(&xml, max_chars)
}

fn extract_docx_xml_text(xml: &[u8], max_chars: usize) -> Result<String> {
    let mut reader = XmlReader::from_reader(Cursor::new(xml));
    reader.config_mut().trim_text(false);
    let mut buffer = Vec::new();
    let mut content = String::new();
    loop {
        match reader
            .read_event_into(&mut buffer)
            .map_err(|error| AttachmentError::Invalid(format!("invalid DOCX XML: {error}")))?
        {
            Event::Text(text) => {
                content.push_str(&text.xml10_content());
            }
            Event::GeneralRef(reference) => {
                push_reference(&mut content, &reference.xml10_content());
            }
            Event::End(element) if element.name().as_ref() == "w:p" => content.push('\n'),
            Event::Eof => break,
            _ => {}
        }
        if content.chars().count() > max_chars {
            return Ok(text::truncate(&content, max_chars));
        }
        buffer.clear();
    }
    Ok(text::truncate(&content, max_chars))
}

fn push_reference(content: &mut String, reference: &str) {
    if let Some(number) = reference.strip_prefix('#') {
        let code = if let Some(hex) = number.strip_prefix(['x', 'X']) {
            u32::from_str_radix(hex, 16).ok()
        } else {
            number.parse::<u32>().ok()
        };
        if let Some(character) = code.and_then(char::from_u32) {
            content.push(character);
        }
        return;
    }
    let resolved = match reference {
        "amp" => "&",
        "lt" => "<",
        "gt" => ">",
        "quot" => "\"",
        "apos" => "'",
        _ => "",
    };
    if resolved.is_empty() {
        content.push('&');
        content.push_str(reference);
        content.push(';');
    } else {
        content.push_str(resolved);
    }
}

pub fn extract_spreadsheet_text(
    path: &std::path::Path,
    limits: &AttachmentLimits,
) -> Result<String> {
    let bytes = std::fs::read(path)
        .map_err(|error| AttachmentError::Path(format!("{}: {error}", path.display())))?;
    extract_spreadsheet_text_from_bytes(&bytes, limits)
}

pub fn extract_spreadsheet_text_from_bytes(
    bytes: &[u8],
    limits: &AttachmentLimits,
) -> Result<String> {
    let mut workbook =
        open_workbook_auto_from_rs(Cursor::new(bytes.to_vec())).map_err(|error| {
            AttachmentError::Invalid(format!("could not read spreadsheet: {error}"))
        })?;
    let sheet_names = workbook.sheet_names().to_owned();
    let mut content = String::new();
    let mut cells = 0;
    for sheet_name in sheet_names {
        let range = workbook
            .worksheet_range(&sheet_name)
            .map_err(|error| AttachmentError::Invalid(format!("could not read sheet: {error}")))?;
        if !content.is_empty() {
            content.push('\n');
        }
        content.push_str(&format!("[Sheet: {sheet_name}]\n"));
        for row in range.rows() {
            for (index, cell) in row.iter().enumerate() {
                if index > 0 {
                    content.push('\t');
                }
                content.push_str(&cell.to_string());
                cells += 1;
                if cells >= limits.max_office_cells
                    || content.chars().count() >= limits.max_text_chars
                {
                    return Ok(text::truncate(&content, limits.max_text_chars));
                }
            }
            content.push('\n');
        }
    }
    Ok(text::truncate(&content, limits.max_text_chars))
}

pub fn extract_csv_text(data: &[u8], max_chars: usize) -> Result<String> {
    let mut reader = csv::ReaderBuilder::new()
        .has_headers(false)
        .from_reader(Cursor::new(data));
    let mut content = String::new();
    for record in reader.records() {
        let record =
            record.map_err(|error| AttachmentError::Invalid(format!("invalid CSV: {error}")))?;
        for (index, field) in record.iter().enumerate() {
            if index > 0 {
                content.push('\t');
            }
            content.push_str(field);
        }
        content.push('\n');
        if content.chars().count() >= max_chars {
            return Ok(text::truncate(&content, max_chars));
        }
    }
    Ok(text::truncate(&content, max_chars))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_docx_paragraphs_and_decodes_entities() {
        let xml = br#"<w:document xmlns:w="x"><w:p><w:r><w:t>Tom &amp; Ada</w:t></w:r></w:p><w:p><w:r><w:t>Second</w:t></w:r></w:p></w:document>"#;
        assert_eq!(
            extract_docx_xml_text(xml, 100).unwrap(),
            "Tom & Ada\nSecond\n"
        );
    }

    #[test]
    fn converts_csv_records_to_bounded_tabular_text() {
        assert_eq!(
            extract_csv_text(b"name,quote\nAda,\"hello, world\"\n", 100).unwrap(),
            "name\tquote\nAda\thello, world\n"
        );
    }
}
