use std::{fmt::Write, io};

use pulldown_cmark::{Alignment, Event, Tag, TagEnd};
use unicode_width::UnicodeWidthStr;

use crate::{i18n, transcript::math};

#[derive(Default)]
pub(super) struct Cell {
    pub(super) markdown: String,
    pub(super) text: String,
}

pub(super) struct Table {
    pub(super) alignments: Vec<Alignment>,
    pub(super) rows: Vec<Vec<Cell>>,
}

pub(super) fn too_large() -> io::Error {
    io::Error::other(i18n::transcript().table_too_large)
}

impl Table {
    pub(super) fn parse(source: &str, index: usize) -> Option<Self> {
        let (source, formulas) = math::protect(source);
        let mut events = math::parser(&source).into_offset_iter();
        let alignments = events
            .by_ref()
            .filter_map(|(event, _)| match event {
                Event::Start(Tag::Table(alignments)) => Some(alignments),
                _ => None,
            })
            .nth(index)?;
        let mut rows = Vec::new();
        let mut row = Vec::new();
        let mut cell = Cell::default();
        for (event, range) in events {
            match event {
                Event::End(TagEnd::Table) => break,
                Event::Start(Tag::TableCell) => {
                    // Preserve links, escaped pipes, emphasis and code delimiters.
                    for c in source.get(range)?.trim().chars() {
                        if let Some(formula) = math::lookup(&formulas, c) {
                            cell.markdown.push_str(&formula.source);
                        } else {
                            cell.markdown.push(c);
                        }
                    }
                }
                Event::Text(value) | Event::Code(value) => {
                    for c in value.chars() {
                        if let Some(formula) = math::lookup(&formulas, c) {
                            cell.text.push_str(&formula.tex);
                        } else {
                            cell.text.push(c);
                        }
                    }
                }
                Event::InlineHtml(html)
                    if matches!(
                        html.to_ascii_lowercase().as_str(),
                        "<br>" | "<br/>" | "<br />"
                    ) =>
                {
                    cell.text.push(' ')
                }
                Event::SoftBreak | Event::HardBreak => cell.text.push(' '),
                Event::End(TagEnd::TableCell) => {
                    cell.text = cell.text.split_whitespace().collect::<Vec<_>>().join(" ");
                    row.push(std::mem::take(&mut cell));
                }
                Event::End(TagEnd::TableHead | TagEnd::TableRow) => {
                    if row.len() != alignments.len() {
                        return None;
                    }
                    rows.push(std::mem::take(&mut row));
                }
                _ => {}
            }
        }
        (!rows.is_empty() && !alignments.is_empty()).then_some(Self { alignments, rows })
    }

    pub(super) fn markdown(&self) -> String {
        let mut lines = Vec::new();
        for (i, row) in self.rows.iter().enumerate() {
            let cells = row
                .iter()
                .map(|cell| cell.markdown.as_str())
                .collect::<Vec<_>>();
            lines.push(format!("| {} |", cells.join(" | ")));
            if i == 0 {
                let separators = self
                    .alignments
                    .iter()
                    .map(|alignment| match alignment {
                        Alignment::None => "---",
                        Alignment::Left => ":---",
                        Alignment::Center => ":---:",
                        Alignment::Right => "---:",
                    })
                    .collect::<Vec<_>>();
                lines.push(format!("| {} |", separators.join(" | ")));
            }
        }
        lines.join("\n")
    }

    pub(super) fn csv(&self) -> String {
        self.rows
            .iter()
            .map(|row| {
                row.iter()
                    .map(|cell| {
                        if cell.text.contains([',', '"']) {
                            format!("\"{}\"", cell.text.replace('"', "\"\""))
                        } else {
                            cell.text.clone()
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(",")
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub(super) fn html(&self) -> String {
        let mut html = String::from("<table style=\"border-collapse:collapse\"><thead>");
        for (i, row) in self.rows.iter().enumerate() {
            let tag = if i == 0 { "th" } else { "td" };
            html.push_str("<tr>");
            for (cell, alignment) in row.iter().zip(&self.alignments) {
                let align = match alignment {
                    Alignment::Center => "center",
                    Alignment::Right => "right",
                    _ => "left",
                };
                let _ = write!(
                    html,
                    "<{tag} style=\"border:1px solid #cbd5e1;padding:6px 10px;text-align:{align}\">{}</{tag}>",
                    escape(&cell.text)
                );
            }
            html.push_str("</tr>");
            if i == 0 {
                html.push_str("</thead><tbody>");
            }
        }
        html.push_str("</tbody></table>");
        html
    }

    pub(super) fn chat(&self) -> io::Result<(String, String)> {
        let mut widths = vec![1; self.alignments.len()];
        for row in &self.rows {
            for (cell, width) in row.iter().zip(&mut widths) {
                *width = (*width).max(cell.text.width());
            }
        }
        // A single very long cell should not allocate its width for thousands of rows.
        let line_width = widths.iter().sum::<usize>() + widths.len() * 2;
        if line_width.saturating_mul(self.rows.len() + 1) > 8 * 1024 * 1024 {
            return Err(too_large());
        }
        let mut lines = Vec::new();
        for (i, row) in self.rows.iter().enumerate() {
            let mut line = String::new();
            for (j, cell) in row.iter().enumerate() {
                let gap = widths[j] - cell.text.width();
                let left = match self.alignments[j] {
                    Alignment::Right => gap,
                    Alignment::Center => gap / 2,
                    _ => 0,
                };
                line.push_str(&" ".repeat(left));
                line.push_str(&cell.text);
                line.push_str(&" ".repeat(gap - left + 2));
            }
            lines.push(line.trim_end().to_owned());
            if i == 0 {
                lines.push(
                    widths
                        .iter()
                        .map(|&w| "-".repeat(w))
                        .collect::<Vec<_>>()
                        .join("  "),
                );
            }
        }
        let aligned = lines.join("\n");
        let longest = aligned
            .split(|c| c != '`')
            .map(str::len)
            .max()
            .unwrap_or_default();
        let fence = "`".repeat((longest + 1).max(3));
        let html = format!("<meta charset=\"utf-8\"><pre>{}</pre>", escape(&aligned));
        Ok((format!("{fence}\n{aligned}\n{fence}"), html))
    }
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_selected_table_with_inline_markup_math_and_empty_cells()
    -> Result<(), Box<dyn std::error::Error>> {
        let source = "A | B\n--|--\n1|2\n\n> | 项目 | 值 |\n> | :--- | ---: |\n> | **中文** | a, \"b\" |\n> | [link](x) | `a\\|b` |\n> | $|x|$ | |\n> | `<script>` | 3 |";
        let table = Table::parse(source, 1).ok_or("missing table")?;
        assert_eq!(
            table.csv(),
            "项目,值\n中文,\"a, \"\"b\"\"\"\nlink,a|b\n|x|,\n<script>,3"
        );
        assert_eq!(
            table.markdown(),
            "| 项目 | 值 |\n| :--- | ---: |\n| **中文** | a, \"b\" |\n| [link](x) | `a\\|b` |\n| $|x|$ |  |\n| `<script>` | 3 |"
        );
        assert!(table.html().contains("&lt;script&gt;"));
        let (plain, rich) = table.chat()?;
        assert!(
            plain.starts_with("```\n项目          值\n--------  ------\n中文      a, \"b\""),
            "{plain}"
        );
        assert!(rich.contains("&lt;script&gt;"));
        #[cfg(windows)]
        {
            let pixels = super::super::image::render(&table)?;
            assert!(pixels.width() > 120 && pixels.height() > 260);
            assert!(pixels.pixels().any(|p| p[0] < 100));
        }
        Ok(())
    }
}
