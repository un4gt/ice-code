use iced::{Color, Element, Point, Rectangle, Renderer, Size, Theme, mouse, widget::canvas};

#[derive(Clone, Copy)]
pub(in crate::app) enum Icon {
    Brand,
    Sidebar,
    Search,
    Folder,
    Compose,
    Settings,
    Usage,
    Details,
    Back,
    Forward,
    Monitor,
    Branch,
    Changes,
    Down,
    Up,
    Send,
    Stop,
    Copy,
    Code,
    Refresh,
    Close,
    Agent,
}

impl Icon {
    pub(in crate::app) fn view<'a, M: 'a>(self, color: Color, size: u32) -> Element<'a, M> {
        canvas::Canvas::new(Drawing { icon: self, color })
            .width(size)
            .height(size)
            .into()
    }
}

struct Drawing {
    icon: Icon,
    color: Color,
}

impl<M> canvas::Program<M> for Drawing {
    type State = ();

    fn draw(
        &self,
        _: &Self::State,
        renderer: &Renderer,
        _: &Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        let mut frame = canvas::Frame::new(renderer, bounds.size());
        frame.scale(bounds.width / 24.0);
        let path = canvas::Path::new(|path| match self.icon {
            Icon::Brand => {
                lines(
                    path,
                    &[
                        (12., 2.),
                        (21., 7.),
                        (21., 17.),
                        (12., 22.),
                        (3., 17.),
                        (3., 7.),
                        (12., 2.),
                    ],
                );
                lines(path, &[(3., 7.), (12., 12.), (21., 7.)]);
                lines(path, &[(12., 12.), (12., 22.)]);
            }
            Icon::Sidebar | Icon::Details => {
                path.rectangle(Point::new(3., 4.), Size::new(18., 16.));
                let x = if matches!(self.icon, Icon::Sidebar) {
                    8.
                } else {
                    16.
                };
                lines(path, &[(x, 4.), (x, 20.)]);
            }
            Icon::Search => {
                path.circle(Point::new(10., 10.), 5.5);
                lines(path, &[(14., 14.), (20., 20.)]);
            }
            Icon::Folder => {
                lines(
                    path,
                    &[
                        (3., 19.),
                        (3., 5.),
                        (10., 5.),
                        (12., 8.),
                        (21., 8.),
                        (21., 19.),
                        (3., 19.),
                    ],
                );
            }
            Icon::Compose => {
                lines(
                    path,
                    &[(11., 5.), (4., 5.), (4., 20.), (19., 20.), (19., 13.)],
                );
                lines(
                    path,
                    &[
                        (9., 15.),
                        (10., 11.),
                        (18., 3.),
                        (21., 6.),
                        (13., 14.),
                        (9., 15.),
                    ],
                );
            }
            Icon::Settings => {
                path.circle(Point::new(12., 12.), 3.);
                lines(
                    path,
                    &[
                        (10., 2.),
                        (14., 2.),
                        (15., 5.),
                        (17., 6.),
                        (20., 5.),
                        (22., 9.),
                        (20., 11.),
                        (20., 13.),
                        (22., 15.),
                        (20., 19.),
                        (17., 18.),
                        (15., 19.),
                        (14., 22.),
                        (10., 22.),
                        (9., 19.),
                        (7., 18.),
                        (4., 19.),
                        (2., 15.),
                        (4., 13.),
                        (4., 11.),
                        (2., 9.),
                        (4., 5.),
                        (7., 6.),
                        (9., 5.),
                        (10., 2.),
                    ],
                );
            }
            Icon::Usage => {
                lines(path, &[(5., 20.), (5., 13.)]);
                lines(path, &[(12., 20.), (12., 5.)]);
                lines(path, &[(19., 20.), (19., 9.)]);
            }
            Icon::Back | Icon::Forward => {
                let (start, end, wing) = if matches!(self.icon, Icon::Back) {
                    (5., 19., 11.)
                } else {
                    (19., 5., 13.)
                };
                lines(path, &[(wing, 6.), (start, 12.), (wing, 18.)]);
                lines(path, &[(start, 12.), (end, 12.)]);
            }
            Icon::Monitor => {
                path.rectangle(Point::new(3., 4.), Size::new(18., 12.));
                lines(path, &[(12., 16.), (12., 20.)]);
                lines(path, &[(8., 20.), (16., 20.)]);
            }
            Icon::Branch => {
                path.circle(Point::new(6., 5.), 2.);
                path.circle(Point::new(6., 19.), 2.);
                path.circle(Point::new(18., 6.), 2.);
                lines(path, &[(6., 7.), (6., 17.)]);
                path.move_to(Point::new(6., 15.));
                path.quadratic_curve_to(Point::new(18., 16.), Point::new(18., 8.));
            }
            Icon::Changes => {
                lines(
                    path,
                    &[
                        (5., 3.),
                        (14., 3.),
                        (19., 8.),
                        (19., 21.),
                        (5., 21.),
                        (5., 3.),
                    ],
                );
                lines(path, &[(14., 3.), (14., 8.), (19., 8.)]);
                lines(path, &[(8., 12.), (16., 12.)]);
                lines(path, &[(8., 16.), (14., 16.)]);
            }
            Icon::Down => lines(path, &[(6., 9.), (12., 15.), (18., 9.)]),
            Icon::Up => lines(path, &[(6., 15.), (12., 9.), (18., 15.)]),
            Icon::Send => {
                lines(path, &[(6., 10.), (12., 4.), (18., 10.)]);
                lines(path, &[(12., 4.), (12., 20.)]);
            }
            Icon::Stop => path.rectangle(Point::new(7., 7.), Size::new(10., 10.)),
            Icon::Copy => {
                path.rectangle(Point::new(8., 8.), Size::new(12., 13.));
                lines(path, &[(16., 4.), (4., 4.), (4., 17.)]);
            }
            Icon::Code => {
                lines(path, &[(8., 6.), (3., 12.), (8., 18.)]);
                lines(path, &[(16., 6.), (21., 12.), (16., 18.)]);
            }
            Icon::Refresh => {
                path.move_to(Point::new(20., 10.));
                path.bezier_curve_to(Point::new(17., 0.), Point::new(3., 3.), Point::new(4., 13.));
                path.move_to(Point::new(4., 14.));
                path.bezier_curve_to(
                    Point::new(7., 24.),
                    Point::new(21., 21.),
                    Point::new(20., 11.),
                );
                lines(path, &[(20., 4.), (20., 10.), (14., 10.)]);
                lines(path, &[(4., 20.), (4., 14.), (10., 14.)]);
            }
            Icon::Close => {
                lines(path, &[(6., 6.), (18., 18.)]);
                lines(path, &[(18., 6.), (6., 18.)]);
            }
            Icon::Agent => {
                path.rectangle(Point::new(4., 7.), Size::new(16., 13.));
                lines(path, &[(12., 7.), (12., 3.)]);
                lines(path, &[(8., 12.), (8., 13.)]);
                lines(path, &[(16., 12.), (16., 13.)]);
                lines(path, &[(9., 17.), (15., 17.)]);
            }
        });
        frame.stroke(
            &path,
            canvas::Stroke::default()
                .with_color(self.color)
                .with_width(1.65)
                .with_line_cap(canvas::LineCap::Round)
                .with_line_join(canvas::LineJoin::Round),
        );
        vec![frame.into_geometry()]
    }
}

fn lines(path: &mut canvas::path::Builder, points: &[(f32, f32)]) {
    let Some((&(x, y), rest)) = points.split_first() else {
        return;
    };
    path.move_to(Point::new(x, y));
    for &(x, y) in rest {
        path.line_to(Point::new(x, y));
    }
}
