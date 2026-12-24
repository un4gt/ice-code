//! Environment navigation for the desktop. The app owns sessions and workbenches.
//! Only small presentation records cross this boundary, never credentials or threads.
#[cfg(test)]
mod tests;
mod view;
use iced::keyboard::{Key, Modifiers, key::Named};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Local,
    Wsl,
    Remote,
}

#[derive(Debug, Clone)]
pub struct Item {
    pub id: Uuid,
    pub kind: Kind,
    pub name: String,
    pub host: String,
    pub last_thread: String,
    pub running: usize,
    pub waiting: usize,
    pub online: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    More,
    Switch,
    New,
}

#[derive(Debug, Clone)]
pub enum Event {
    Open(Mode),
    Close,
    Query(String),
    Step(i32),
    Submit,
    All,
    Select(Uuid),
    New(Uuid),
    Pin(Uuid),
    Previous,
    Resize(f32),
}

#[derive(Default)]
pub struct State {
    pub filter: Option<Uuid>,
    pub previous: Option<Uuid>,
    pub width: Option<f32>,
    mode: Option<Mode>,
    query: String,
    index: usize,
}

pub struct Overview<'a> {
    pub items: Vec<Item>,
    pub active: Uuid,
    pub pins: &'a [Uuid],
    pub state: &'a State,
}

impl State {
    pub fn is_open(&self) -> bool {
        self.mode.is_some()
    }

    pub fn open(&mut self, mode: Mode) {
        self.mode = Some(mode);
        self.query.clear();
        self.index = 0;
    }

    pub fn close(&mut self) {
        self.mode = None;
    }

    pub fn search(&mut self, query: String) {
        self.query = query;
        self.index = 0;
    }

    pub fn step(&mut self, delta: i32, count: usize) {
        self.index =
            (self.index as i64 + i64::from(delta)).rem_euclid(count.max(1) as i64) as usize;
    }

    pub fn switched(&mut self, from: Uuid, to: Uuid) {
        if from != to {
            self.previous = Some(from);
        }
        if self.filter.is_some() {
            self.filter = Some(to);
        }
    }

    pub fn key(&self, key: &Key, modifiers: Modifiers) -> Option<Event> {
        match key.as_ref() {
            Key::Character(c)
                if modifiers == (Modifiers::CTRL | Modifiers::SHIFT)
                    && c.eq_ignore_ascii_case("e") =>
            {
                Some(if self.is_open() {
                    Event::Close
                } else {
                    Event::Open(Mode::Switch)
                })
            }
            Key::Character("`") if modifiers == Modifiers::CTRL => Some(Event::Previous),
            Key::Named(Named::Escape) if self.is_open() => Some(Event::Close),
            Key::Named(Named::ArrowDown) if self.is_open() => Some(Event::Step(1)),
            Key::Named(Named::ArrowUp) if self.is_open() => Some(Event::Step(-1)),
            Key::Named(Named::Enter) if self.is_open() => Some(Event::Submit),
            _ => None,
        }
    }
}

impl Overview<'_> {
    pub fn multiple(&self) -> bool {
        self.items.len() > 1
    }
    pub fn active_item(&self) -> Option<&Item> {
        self.items.iter().find(|item| item.id == self.active)
    }
    pub fn previous(&self) -> Option<Uuid> {
        let mut others = self
            .items
            .iter()
            .map(|item| item.id)
            .filter(|id| *id != self.active);
        self.state
            .previous
            .filter(|id| others.clone().any(|key| key == *id))
            .or_else(|| others.next())
    }

    fn segments(&self, width: f32) -> (Vec<&Item>, usize, bool) {
        let count = self.items.len();
        let all_fit = 80.0 + 82.0 * count as f32 <= width;
        let capacity = if all_fit {
            count
        } else {
            (((width - 117.0) / 82.0) as usize).max(2).min(count)
        };
        let mut items = self.items.iter().collect::<Vec<_>>();
        items.sort_by_key(|item| {
            self.pins
                .iter()
                .position(|p| p == &item.id)
                .unwrap_or(usize::MAX)
        });
        items.truncate(capacity);
        if !items.iter().any(|item| item.id == self.active)
            && let (Some(last), Some(active)) = (items.last_mut(), self.active_item())
        {
            *last = active;
        }
        let waiting = self.items.iter().any(|item| {
            item.online && item.waiting > 0 && !items.iter().any(|shown| shown.id == item.id)
        });
        (items, count - capacity, waiting)
    }

    fn matches(&self) -> Vec<&Item> {
        let query = self.state.query.trim().to_lowercase();
        let mut items = self
            .items
            .iter()
            .filter(|item| {
                query.is_empty()
                    || [&item.name, &item.host, &item.last_thread]
                        .iter()
                        .any(|value| value.to_lowercase().contains(&query))
            })
            .collect::<Vec<_>>();
        let first = match self.state.mode {
            Some(Mode::New) => Some(self.active),
            Some(Mode::Switch) => self.previous(),
            _ => None,
        };
        if let Some(first) = first {
            items.sort_by_key(|item| {
                (
                    self.state.mode == Some(Mode::New) && !item.online,
                    item.id != first,
                )
            });
        }
        items
    }

    pub fn selectable_count(&self) -> usize {
        self.matches()
            .iter()
            .filter(|item| self.state.mode != Some(Mode::New) || item.online)
            .count()
    }

    pub fn scroll_to_selection<M>(&self) -> iced::Task<M> {
        use iced::widget::operation::{self, RelativeOffset};
        let last = self.matches().len().saturating_sub(1);
        let y = self.state.index.min(last) as f32 / last.max(1) as f32;
        operation::snap_to("environment-options", RelativeOffset { x: 0.0, y })
    }

    pub fn submit(&self) -> Option<Event> {
        let new = self.state.mode? == Mode::New;
        let index = self
            .state
            .index
            .min(self.selectable_count().saturating_sub(1));
        let item = self
            .matches()
            .into_iter()
            .filter(|i| !new || i.online)
            .nth(index)?;
        Some(if new {
            Event::New(item.id)
        } else {
            Event::Select(item.id)
        })
    }
}
