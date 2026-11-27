use super::*;

#[test]
fn usage_filters_intersect_and_allow_empty_selections() {
    let mut usage = Usage::default();
    usage.show();

    let _ = usage.update(Message::OpenFilter(Filter::Environments));
    let _ = usage.update(Message::Environment(None));
    assert!(usage.environments.is_empty());
    let _ = usage.update(Message::Environment(Some(Environment::Local)));
    assert_eq!(usage.filter, Some(Filter::Environments));
    assert_eq!(controls::environment_label(&usage.environments), "Local");

    let _ = usage.update(Message::OpenFilter(Filter::Providers));
    let _ = usage.update(Message::Provider(None));
    assert_eq!(usage.provider_label(), "No providers");
    let _ = usage.update(Message::Provider(Some(Provider::OpenCode)));
    assert_eq!(usage.filter, Some(Filter::Providers));
    assert_eq!(usage.provider_label(), "OpenCode");

    let report = |usage: &Usage| {
        Report::new(
            usage.preferences.period,
            usage.now,
            &usage.environments,
            &usage.preferences.hidden_providers,
            None,
        )
    };
    assert!(report(&usage).models.is_empty());
    let _ = usage.update(Message::Environment(Some(Environment::DevServer)));
    let filtered = report(&usage);
    assert_eq!(
        filtered.active_providers().collect::<Vec<_>>(),
        [Provider::OpenCode]
    );
    assert!(filtered.total.processed() > 0);
    assert!(
        filtered
            .models
            .keys()
            .all(|model| model.provider == Provider::OpenCode)
    );

    let _ = usage.update(Message::Environment(None));
    let _ = usage.update(Message::Provider(None));
    assert_eq!(
        controls::environment_label(&usage.environments),
        "All environments"
    );
    assert_eq!(usage.provider_label(), "All providers");
    assert!(report(&usage).total.processed() > filtered.total.processed());
}
