use iced::{Point, Size};
use serde::{Deserialize, Serialize};
pub const MIN_WINDOW_SIZE: Size = Size::new(850.0, 545.0);
pub const MIN_VALID_COORD: f32 = -10_000.0;
pub const MAX_VALID_COORD: f32 = 20_000.0;
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct WindowState {
    pub width: f32,
    pub height: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub x: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub y: Option<f32>,
    #[serde(default)]
    pub maximized: bool,
}

impl WindowState {
    pub fn sanitized_size(self) -> Option<Size> {
        (self.width.is_finite()
            && self.height.is_finite()
            && self.width >= MIN_WINDOW_SIZE.width
            && self.height >= MIN_WINDOW_SIZE.height
            && self.width <= MAX_VALID_COORD
            && self.height <= MAX_VALID_COORD)
            .then_some(Size::new(self.width.round(), self.height.round()))
    }

    pub fn sanitized_position(self) -> Option<Point> {
        let (x, y) = (self.x?, self.y?);
        (x.is_finite()
            && y.is_finite()
            && (MIN_VALID_COORD..=MAX_VALID_COORD).contains(&x)
            && (MIN_VALID_COORD..=MAX_VALID_COORD).contains(&y))
        .then_some(Point::new(x.round(), y.round()))
    }
}
