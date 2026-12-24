use super::*;

fn item(index: u128) -> Item {
    Item {
        id: Uuid::from_u128(index),
        kind: Kind::Remote,
        name: format!("Server {index}"),
        host: "shared-host".into(),
        last_thread: format!("会话 {index}"),
        running: 0,
        waiting: usize::from(index == 4),
        online: index != 5,
    }
}

#[test]
fn overflow_keeps_active_and_pinned_environments_and_surfaces_hidden_requests() {
    let state = State::default();
    let pins = [Uuid::from_u128(2)];
    for count in [2, 4, 5, 8] {
        let mut overview = Overview {
            items: (1..=count).map(item).collect(),
            active: Uuid::from_u128(1),
            pins: &pins,
            state: &state,
        };
        let (visible, overflow, waiting) = overview.segments(304.0);
        assert_eq!(visible.len(), 2);
        assert_eq!(overflow, count as usize - 2);
        assert_eq!(waiting, count >= 4);
        if count >= 4 {
            overview.active = Uuid::from_u128(4);
            let (visible, _, waiting) = overview.segments(244.0);
            assert_eq!(visible[0].id, pins[0]);
            assert_eq!(visible[1].id, overview.active);
            assert!(!waiting);
            assert!(overview.segments(560.0).0.len() >= 4);
        }
    }
}

#[test]
fn previous_uses_identity_and_new_threads_skip_offline_matches() {
    let mut state = State::default();
    let active = Uuid::from_u128(2);
    let previous = Uuid::from_u128(3);
    state.switched(previous, active);
    assert_eq!(state.filter, None);
    fn overview(state: &State) -> Overview<'_> {
        Overview {
            items: (1..=5).map(item).collect(),
            active: Uuid::from_u128(2),
            pins: &[],
            state,
        }
    }
    state.open(Mode::Switch);
    assert!(matches!(overview(&state).submit(), Some(Event::Select(id)) if id == previous));
    state.search("会话 5".into());
    assert!(
        matches!(overview(&state).submit(), Some(Event::Select(id)) if id == Uuid::from_u128(5))
    );
    state.open(Mode::New);
    state.search("会话 5".into());
    assert_eq!(overview(&state).selectable_count(), 0);
    assert!(overview(&state).submit().is_none());
    state.search("SHARED-HOST".into());
    let count = overview(&state).selectable_count();
    assert_eq!(count, 4);
    state.step(-1, count);
    assert!(matches!(overview(&state).submit(), Some(Event::New(id)) if id == Uuid::from_u128(4)));
    state.close();
    assert!(overview(&state).submit().is_none());
}
