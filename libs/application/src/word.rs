use std::io::{Cursor, Read, Write};

use zip::{ZipArchive, ZipWriter, result::ZipResult, write::SimpleFileOptions};

pub const DOCX_MIME: &str =
    "application/vnd.openxmlformats-officedocument.wordprocessingml.document";

const DOCUMENT: &str = "word/document.xml";
const LINE_BREAK: &str = r#"</w:t><w:br/><w:t xml:space="preserve">"#;

pub fn text(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\n' => out.push_str(LINE_BREAK),
            '\t' => out.push(' '),
            '\u{fffe}' | '\u{ffff}' => {}
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

pub fn fill(template: &str, mut value: impl FnMut(&str) -> String) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some((before, tail)) = rest.split_once("{{") {
        out.push_str(before);
        let Some((name, after)) = tail.split_once("}}") else {
            out.push_str("{{");
            rest = tail;
            break;
        };
        out.push_str(&value(name));
        rest = after;
    }
    out.push_str(rest);
    out
}

pub fn render(template: &[u8], value: impl FnMut(&str) -> String) -> ZipResult<Vec<u8>> {
    let mut source = ZipArchive::new(Cursor::new(template))?;
    let mut document = String::new();
    source.by_name(DOCUMENT)?.read_to_string(&mut document)?;
    let document = fill(&document, value);

    let mut target = ZipWriter::new(Cursor::new(Vec::new()));
    for index in 0..source.len() {
        let part = source.by_index_raw(index)?;
        if part.name()? == DOCUMENT {
            drop(part);
            target.start_file(DOCUMENT, SimpleFileOptions::default())?;
            target.write_all(document.as_bytes())?;
        } else {
            target.raw_copy_file(part)?;
        }
    }
    Ok(target.finish()?.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_cannot_break_the_document() {
        assert_eq!(
            text("A & B <w:t>\u{1}\u{ffff} \"x\"\tz"),
            "A &amp; B &lt;w:t&gt; \"x\" z"
        );
        assert_eq!(text("a\nb"), format!("a{LINE_BREAK}b"));
    }

    #[test]
    fn values_are_not_scanned_for_placeholders_again() {
        let out = fill("<a>{{x}}</a>{{y}}{{", |name| match name {
            "x" => "{{y}}".into(),
            other => other.to_uppercase(),
        });
        assert_eq!(out, "<a>{{y}}</a>Y{{");
    }
}
