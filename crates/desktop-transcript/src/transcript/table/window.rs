//! Iced keeps Row cells private. For plain data tables we can use the same
//! source parser as Copy. Leave inline formatting, media and wide tables to iced.
use std::{
    cell::RefCell,
    collections::VecDeque,
    hash::{DefaultHasher, Hash, Hasher},
    rc::Rc,
};

use iced::{
    Font, Length,
    widget::{Row, column, container},
};
use pulldown_cmark::Alignment;
use unicode_width::UnicodeWidthStr;
use uuid::Uuid;

use super::{Colors, Controls, Element, Message, export::Table, style};
use crate::transcript::{media::Images, selection::Document, windowing::BlockId};

#[derive(Default)]
pub(in crate::transcript) struct TableCache {
    entries: RefCell<VecDeque<(u64, Option<Rc<Layout>>)>>,
}

struct Layout {
    data: Table,
    widths: Vec<u16>,
}

impl Layout {
    fn parse(source: &str, index: usize) -> Option<Self> {
        let data = Table::parse(source, index)?;
        if data.alignments.len() > 6 {
            return None;
        }
        let mut widths = vec![6; data.alignments.len()];
        for row in &data.rows {
            for (cell, width) in row.iter().zip(&mut widths) {
                if cell.markdown != cell.text {
                    return None;
                }
                *width = (*width).max(cell.text.width().min(36) as u16);
            }
        }
        Some(Self { data, widths })
    }
}

impl TableCache {
    fn layout(&self, source: &str, index: usize) -> Option<Rc<Layout>> {
        let mut hash = DefaultHasher::new();
        (source, index).hash(&mut hash);
        let key = hash.finish();
        let mut entries = self.entries.borrow_mut();
        if let Some((_, layout)) = entries.iter().find(|(id, _)| *id == key) {
            return layout.clone();
        }
        let layout = Layout::parse(source, index).map(Rc::new);
        if entries.len() == 4 {
            entries.pop_front();
        }
        entries.push_back((key, layout.clone()));
        layout
    }
}

impl Controls<'_> {
    #[allow(clippy::too_many_arguments)]
    pub(in crate::transcript) fn long_table<'a>(
        &self,
        message: Uuid,
        count: usize,
        size: f32,
        font: Font,
        colors: Colors,
        selection: &Document,
        images: &Images,
    ) -> Option<Element<'a, Message>> {
        if count < 80 || self.source.is_empty() || self.source.len() > 1024 * 1024 {
            return None;
        }
        let index = self.next.get();
        let layout = images.large_tables.layout(self.source, index)?;
        if layout.data.rows.len() != count + 1 {
            return None;
        }
        let block = BlockId::Table(message, index);
        let window = images.windows.get(&block).cloned().unwrap_or_default();
        let rows = (0..=count)
            .map(|i| iced_virtual_list::Row {
                key: i as u128,
                estimate: size * 2.8,
            })
            .collect();
        let plan = window.plan(rows, 0.0, u64::from(size.to_bits()), 0..28);
        let mut children = Vec::new();
        for i in plan.indices() {
            let mut row = Row::new();
            for ((cell, alignment), width) in layout.data.rows[i]
                .iter()
                .zip(&layout.data.alignments)
                .zip(&layout.widths)
            {
                let align = match alignment {
                    Alignment::Right => iced::alignment::Horizontal::Right,
                    Alignment::Center => iced::alignment::Horizontal::Center,
                    _ => iced::alignment::Horizontal::Left,
                };
                let label = selection.plain(&cell.text, size, font, Some(colors.text));
                row = row.push(
                    container(label)
                        .width(Length::FillPortion(*width))
                        .align_x(align)
                        .padding([size * 0.55, size * 0.75]),
                );
            }
            children
                .push(column![row.width(iced::Fill), style::hairline_h(colors.border, 0.0)].into());
        }
        Some(plan.finish(children, move |window| Message::BlockWindow(block, window)))
    }
}
