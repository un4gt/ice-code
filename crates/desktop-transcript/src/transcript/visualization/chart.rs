use ice_ui::Element;
use iced::{
    Fill, Length,
    widget::{Space, column, container, row, text},
};
use scraper::{Html, Selector};
use serde::Deserialize;
use serde_json::Value;
use std::{collections::HashMap, io, sync::LazyLock};

use super::{Colors, Message};

#[derive(Debug, Deserialize)]
struct Config {
    title: String,
    #[serde(default)]
    description: String,
    columns: Vec<String>,
    rows: Vec<Vec<Value>>,
    spec: Spec,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Spec {
    #[serde(rename = "type")]
    kind: String,
    x: Value,
    y: String,
    #[serde(default)]
    x_label: String,
    #[serde(default)]
    value_format: Value,
}

#[derive(Debug)]
pub(super) struct Chart {
    pub(super) label: String,
    title: String,
    description: String,
    unit: String,
    series: Vec<String>,
    rows: Vec<(String, Vec<f64>)>,
    percent: bool,
    digits: usize,
}

pub(super) fn parse(source: &str) -> io::Result<Vec<Chart>> {
    static DATA: LazyLock<Selector> = LazyLock::new(|| {
        Selector::parse("script[type='application/json'][data-viz-chart]").expect("chart selector")
    });
    static OPTION: LazyLock<Selector> =
        LazyLock::new(|| Selector::parse("option[value]").expect("option selector"));
    let document = Html::parse_fragment(source);
    let labels: HashMap<_, _> = document
        .select(&OPTION)
        .filter_map(|e| Some((e.attr("value")?, e.text().collect::<String>())))
        .collect();
    let mut charts = Vec::new();
    for script in document.select(&DATA) {
        let config: Config = serde_json::from_str(&script.text().collect::<String>())?;
        let chart = Chart::new(
            config,
            script.attr("data-key").and_then(|key| labels.get(key)),
        )?;
        charts.push(chart);
    }
    if charts.is_empty() {
        return Err(io::Error::other(
            "No supported chart data in this HTML visualization",
        ));
    }
    Ok(charts)
}

impl Chart {
    fn new(config: Config, label: Option<&String>) -> io::Result<Self> {
        let invalid = || io::Error::other("Unsupported visualization chart or data");
        let spec = config.spec;
        let names: Vec<&str> = match spec.kind.as_str() {
            "horizontalBar" => vec![spec.x.as_str().ok_or_else(invalid)?],
            "horizontalStackedBar" => spec
                .x
                .as_array()
                .ok_or_else(invalid)?
                .iter()
                .map(|v| v.as_str().ok_or_else(invalid))
                .collect::<Result<_, _>>()?,
            _ => return Err(invalid()),
        };
        if names.is_empty() || names.len() > 64 || config.rows.len() > 1000 {
            return Err(invalid());
        }
        let column = |name: &str| {
            config
                .columns
                .iter()
                .position(|c| c == name)
                .ok_or_else(invalid)
        };
        let y = column(&spec.y)?;
        let xs = names
            .iter()
            .map(|name| column(name))
            .collect::<Result<Vec<_>, _>>()?;
        let mut rows = Vec::new();
        for row in config.rows {
            let name = row.get(y).and_then(Value::as_str).ok_or_else(invalid)?;
            let values = xs
                .iter()
                .map(|&x| {
                    row.get(x)
                        .and_then(Value::as_f64)
                        .filter(|v| *v >= 0.)
                        .ok_or_else(invalid)
                })
                .collect::<Result<Vec<_>, _>>()?;
            rows.push((name.to_owned(), values));
        }
        Ok(Self {
            label: label.unwrap_or(&config.title).clone(),
            title: config.title,
            description: config.description,
            unit: spec.x_label,
            series: names.into_iter().map(str::to_owned).collect(),
            rows,
            percent: spec.value_format["style"] == "percent",
            digits: spec.value_format["maximumFractionDigits"]
                .as_u64()
                .unwrap_or(2)
                .min(10) as usize,
        })
    }

    pub(super) fn view(&self, size: f32, cs: Colors) -> Element<'_, Message> {
        let colors = [
            cs.accent,
            iced::color!(0x6b9ace),
            iced::color!(0xd9a45f),
            iced::color!(0xb08ebc),
            iced::color!(0x69adad),
        ];
        let mut body = column![
            text(&self.title).size(size * 1.15),
            text(&self.description).size(size).color(cs.muted)
        ]
        .spacing(size * 0.55);
        if !self.unit.is_empty() {
            body = body.push(text(&self.unit).size(size).color(cs.muted));
        }
        let max = self
            .rows
            .iter()
            .map(|(_, values)| values.iter().sum::<f64>())
            .fold(0., f64::max);
        for (name, values) in &self.rows {
            let mut bar = row![].width(Fill);
            let mut legend = Vec::new();
            let weight = |v: f64| ((v / max * 10000.).round() as u16).max(1);
            for (i, &v) in values.iter().enumerate() {
                let color = colors[i % colors.len()];
                if v > 0. {
                    bar = bar.push(
                        container(Space::new())
                            .width(Length::FillPortion(weight(v)))
                            .height(size * 0.8)
                            .style(move |_| container::Style {
                                background: Some(color.into()),
                                ..Default::default()
                            }),
                    );
                }
                let value = if self.percent { v * 100. } else { v };
                let formatted = format!(
                    "{value:.precision$}{}",
                    if self.percent { "%" } else { "" },
                    precision = self.digits
                );
                legend.push(format!("{} {formatted}", self.series[i]));
            }
            let remaining = max - values.iter().sum::<f64>();
            if remaining > 0. {
                bar = bar.push(Space::new().width(Length::FillPortion(weight(remaining))));
            }
            body = body.push(
                column![
                    text(name).size(size),
                    bar,
                    text(legend.join("  ·  ")).size(size * 0.9).color(cs.muted)
                ]
                .spacing(3),
            );
        }
        body.width(Fill).into()
    }
}
