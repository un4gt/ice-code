use super::*;

// Exercises the installed Chromium through CDP; ordinary build hosts need no browser.
#[test]
#[ignore = "requires a locally installed Chromium"]
fn browser_round_trip() -> Result<()> {
    let previews = Previews::default();
    let userdata = tempfile::tempdir()?;
    let screenshots = screenshot_directory(userdata.path());
    let invoke = |name, args| previews.call("one", name, &args, &screenshots, false);
    let id = invoke("preview_open", json!({"open":false}))?["tabId"].clone();
    invoke(
        "preview_evaluate",
        json!({"expression":"document.body.innerHTML='<button>Submit</button>';document.querySelector('button').onclick=()=>document.title='clicked'"}),
    )?;
    let snapshot = invoke("preview_snapshot", json!({"includeImage":true,"save":true}))?;
    let saved = Path::new(required(&snapshot, "screenshotPath")?);
    assert_eq!(saved.parent(), Some(screenshots.as_path()));
    assert!(std::fs::read(saved)?.starts_with(b"\x89PNG\r\n\x1a\n"));
    assert!(
        snapshot["screenshot"]["data"]
            .as_str()
            .is_some_and(|s| s.starts_with("iVBOR"))
    );
    let locator = snapshot["accessibilityTree"]
        .as_array()
        .and_then(|v| v.iter().find(|n| n["role"] == "button"))
        .ok_or_else(|| failed("Missing accessible button"))?["locator"]
        .clone();
    invoke("preview_act", json!({"action":"click","locator":locator}))?;
    assert_eq!(
        invoke("preview_evaluate", json!({"expression":"document.title"}))?["value"],
        "clicked"
    );
    assert!(
        previews
            .call(
                "two",
                "preview_status",
                &json!({"tabId":id}),
                Path::new("."),
                false
            )
            .is_err()
    );
    invoke("ice_preview_close", json!({"tabId":id}))?;
    assert!(invoke("preview_status", json!({}))?["tabId"].is_null());
    let html = html_preview(
        "<body style='margin:0'><div style='height:212px'>Test</div></body>",
        390,
        "dark",
    )?;
    assert_eq!(html["contentHeight"], 212);
    Ok(())
}
