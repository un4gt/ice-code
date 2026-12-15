use serde::Deserialize;

pub const PREFIX: &str = "\u{e200}visualize\u{e202}";
pub const END: char = '\u{e201}';

#[derive(Clone, Debug, Deserialize)]
pub struct Reference {
    pub path: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub height: Option<u32>,
    #[serde(default)]
    pub heights: Vec<(u32, u32)>,
}

impl Reference {
    pub fn frame_height(&self, width: u32) -> u32 {
        let height = self.height.unwrap_or(240).clamp(80, 2000);
        if self.heights.is_empty() {
            return height;
        }
        let measured = |width| {
            let above = self.heights.partition_point(|&(w, _)| w < width);
            let Some(&(w, h)) = self.heights.get(above) else {
                return self.heights.last().map_or(height, |p| p.1);
            };
            if w == width || above == 0 {
                h
            } else {
                h.max(self.heights[above - 1].1)
            }
        };
        let cap = if measured(728) > height { height } else { 2000 };
        measured(width).clamp(80, cap)
    }
}
