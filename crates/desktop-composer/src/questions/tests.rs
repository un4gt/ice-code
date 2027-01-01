use super::*;
use ice_ui::{style::Appearance, test_interface::Interface};
use iced::{Event, Size, advanced::input_method::Event as Ime, mouse};

#[tokio::test]
async fn single_choice_leaves_custom_input_empty_even_for_numeric_values()
-> Result<(), &'static str> {
    let pending = PendingQuestion {
        id: Uuid::new_v4(),
        created_at: String::new(),
        message_response: true,
        questions: vec![json!({
            "id": "source", "question": "Choose or type",
            "options": [{"label": "First", "value": "1"}, {"label": "Second"}],
            "allowCustomAnswer": true
        })],
    };
    let mut panel = Panel {
        request: Some(pending.id),
        ..Panel::default()
    };
    let layout = Prompt::new(Default::default(), 900.0, Appearance::Light.colors());
    let mut ui = Interface::new(Size::new(640.0, 500.0)).await?;
    let labels = ui.prepare(panel.question_card(&pending, layout), None).0;
    let first = labels.at("First").ok_or("first option")?;
    let second = labels.at("Second").ok_or("second option")?;
    let submit = labels
        .at(i18n::current().composer().submit_answers)
        .ok_or("submit")?;
    let input = labels
        .focusable
        .iter()
        .copied()
        .find(|point| point.y > second.y + 5.0 && point.y < submit.y - 5.0)
        .ok_or("custom input")?;
    let mut click = |panel: &mut Panel, point| {
        for event in [
            mouse::Event::ButtonPressed(mouse::Button::Left),
            mouse::Event::ButtonReleased(mouse::Button::Left),
        ] {
            let (_, messages) = ui.prepare(
                panel.question_card(&pending, layout),
                Some((Event::Mouse(event), point)),
            );
            for message in messages {
                let _ = panel.update(message, None);
            }
        }
    };
    click(&mut panel, first);
    assert_eq!(panel.answers["source"].value(), "1");
    assert_eq!(panel.answers["source"].input(), "");
    click(&mut panel, second);
    assert_eq!(panel.answers["source"].value(), "Second");
    assert_eq!(panel.answers["source"].input(), "");
    click(&mut panel, first);
    click(&mut panel, input);
    let (_, messages) = ui.prepare(
        panel.question_card(&pending, layout),
        Some((Event::InputMethod(Ime::Commit("1".into())), input)),
    );
    for message in messages {
        let _ = panel.update(message, None);
    }
    assert_eq!(panel.answers["source"].input(), "1");
    assert_eq!(panel.answers["source"].value(), "1");
    Ok(())
}
