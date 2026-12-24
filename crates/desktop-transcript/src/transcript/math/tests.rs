use super::super::{Transcript, prose};
use super::*;
use crate::style::Appearance;
use ice_ui::test_interface::Interface;
use iced::{Event, Point, Size, futures::StreamExt, window};

#[test]
fn protects_tex_but_leaves_code_currency_and_links_alone() {
    let source = r"能量$E=mc^2$是，行内 \(x_i*y_j\)。

$$
\begin{bmatrix}a&b\\c&d\end{bmatrix}
$$

\[\sqrt[3]{x}\]

```math
\frac{a}{b}
```

$10 和 $20，$HOME / $(whoami)，\$5，`$x^2$` 和 [$x$](https://example.com/$x$)

```bash
echo '$x$'
```
";
    let doc = Document::parse(source);
    let formulas: Vec<_> = doc
        .formulas
        .iter()
        .map(|f| (f.tex.as_ref(), f.display))
        .collect();
    assert_eq!(
        formulas,
        [
            ("E=mc^2", false),
            ("x_i*y_j", false),
            (r"\begin{bmatrix}a&b\\c&d\end{bmatrix}", true),
            (r"\sqrt[3]{x}", true),
            (r"\frac{a}{b}", true),
        ]
    );
}

#[test]
fn streaming_waits_for_the_closing_delimiter() {
    for (open, end) in [
        (r"公式 \(x_i", r"\)"),
        ("$$x", "$$"),
        ("~~~math\nx\n", "~~~"),
    ] {
        let mut doc = Document::parse(open);
        assert!(doc.formulas.is_empty());
        let source = format!("{open}{end}");
        doc.append(&source, end);
        doc.append(&format!("{source}\nnext"), "\nnext");
        assert_eq!(doc.formulas.len(), 1);
        assert!(source.ends_with(doc.formulas[0].source.as_ref()));
    }
}

#[tokio::test]
async fn visible_math_renders_once_and_failure_keeps_source()
-> Result<(), Box<dyn std::error::Error>> {
    let mut ui = Interface::new(Size::new(640., 480.)).await?;
    let mut transcript = Transcript::default();
    let workspace = Default::default();
    let wraps = Default::default();
    let appearance = Appearance::Light;
    let colors = appearance.colors();
    let doc = Document::parse(
        r"能量$E=mc^2$是质量与光速平方的乘积。 **Power** and $x_i$ are inline.

$$\int_0^1 x^2\,dx = \frac{1}{3}$$

矩阵与根式 \(\sqrt[3]{x}\)，不支持的命令 $\notARealCommand{x}$。

\[\begin{bmatrix}a & b\\c & d\end{bmatrix}\]

```math
\sum_{i=1}^{n} i = \frac{n(n+1)}{2}
```",
    );
    let view = |images, render_math| {
        prose::view(
            doc.content.items(),
            Uuid::nil(),
            prose::Context {
                colors,
                typography: ice_desktop_client::typography::Typography {
                    render_math,
                    ..Default::default()
                },
                wrap_overrides: &wraps,
                images,
                selection: &Default::default(),
                workspace: &workspace,
                environment_id: None,
                prompt_skills: None,
                formulas: &doc.formulas,
                streaming_source: None,
                tables: Default::default(),
            },
        )
    };
    let redraw = || {
        Some((
            Event::Window(window::Event::RedrawRequested(iced::time::Instant::now())),
            Point::ORIGIN,
        ))
    };
    let initial = Default::default();
    assert!(ui.prepare(view(&initial, false), redraw()).1.is_empty());
    let (_, messages) = ui.prepare(view(&initial, true), redraw());
    assert_eq!(messages.len(), 7, "{messages:?}");
    for request in messages {
        let task = transcript.update(request.clone(), None, None);
        assert!(iced_runtime::task::into_stream(transcript.update(request, None, None)).is_none());
        let mut stream = iced_runtime::task::into_stream(task).ok_or("missing formula task")?;
        let Some(iced_runtime::Action::Output(message)) = stream.next().await else {
            return Err("missing formula result".into());
        };
        let _ = transcript.update(message, None, None);
    }
    let cache = &transcript.images.formulas;
    for (key, state) in &cache.entries {
        if key.tex.contains("notARealCommand") {
            assert!(matches!(state, State::Failed));
            continue;
        }
        let State::Ready(Rendered {
            handle: Handle::Rgba { pixels, .. },
            ..
        }) = state
        else {
            return Err(format!("failed to render {}", key.tex).into());
        };
        let rgba = pixels.as_chunks::<4>().0;
        assert!(rgba.iter().any(|p| p[3] == 0));
        assert!(rgba.iter().any(|p| p[3] > 100 && p[0] < 100));
    }
    assert!(
        ui.prepare(view(&transcript.images, true), redraw())
            .1
            .is_empty()
    );
    Ok(())
}
