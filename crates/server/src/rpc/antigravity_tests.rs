use super::*;
use crate::{launch, mcp::attachments, orchestration::Orchestration};
use actix_web::{App, test};
use uuid::Uuid;

#[actix_web::test]
async fn remote_instance_mutations_and_uploads_follow_the_paired_client() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let token = Uuid::new_v4();
    let service = Orchestration::open(root)?;
    let address = ([127, 0, 0, 1], 3820).into();
    let state = web::Data::new(launch::state_for(
        address,
        service.clone(),
        auth::BrowserAuth::open(root, 3820, Some(token))?,
        root,
        root.into(),
        false,
    )?);
    let app =
        test::init_service(App::new().app_data(state.clone()).configure(launch::routes)).await;
    let exchange = test::TestRequest::post()
        .uri("/api/auth/browser-session")
        .set_json(json!({"credential":token}))
        .to_request();
    let response = test::call_service(&app, exchange).await;
    let cookie = response
        .response()
        .cookies()
        .next()
        .ok_or_else(|| io::Error::other("Missing pairing cookie"))?
        .into_owned();
    let session: Value = test::read_body_json(response).await;
    let owner = session["sessionId"]
        .as_str()
        .ok_or_else(|| io::Error::other("Missing client id"))?;
    let config = snapshot(&state, &Subscription::Config)?;
    let limit =
        config["config"]["environment"]["capabilities"]["fileAttachments"]["maxUploadBytes"]
            .as_u64()
            .ok_or_else(|| io::Error::other("Missing file attachment limit"))?;
    assert_eq!(limit, crate::local::MAX_ATTACHMENT_BYTES);
    let oversized = test::TestRequest::post()
        .uri(&format!(
            "/api/orchestration/attachments?type=file&name=large.txt&mimeType=text%2Fplain&sizeBytes={}",
            limit + 1
        ))
        .cookie(cookie.clone())
        .to_request();
    assert_eq!(test::call_service(&app, oversized).await.status(), 413);
    let url =
        "/api/orchestration/attachments?type=file&name=note.txt&mimeType=text%2Fplain&sizeBytes=3";
    let upload = || test::TestRequest::post().uri(url).set_payload("abc");
    assert_eq!(
        test::call_service(&app, upload().to_request())
            .await
            .status(),
        401
    );
    let reference: Value =
        test::call_and_read_body_json(&app, upload().cookie(cookie).to_request()).await;
    assert!(
        attachments::claim_for_client(&service.uploads, "someone-else", vec![reference.clone()])
            .is_err()
    );
    let claims = attachments::claim_for_client(&service.uploads, owner, vec![reference.clone()])?;
    assert_eq!(claims.attachments[0].name, "note.txt");
    drop(claims);
    attachments::claim_for_client(&service.uploads, owner, vec![reference.clone()])?.keep();
    assert!(attachments::claim_for_client(&service.uploads, owner, vec![reference]).is_err());

    let mut instance = json!({"driver":"antigravity","displayName":"Team","enabled":false,
    "config":{"authMethod":"gemini-api-key"},"environment":[
        {"name":"GEMINI_API_KEY","value":"fixture-only","sensitive":true},
        {"name":"GOOGLE_GEMINI_BASE_URL","value":"https://fixture.invalid"}
    ]});
    for create in [true, false] {
        let updated = providers::update(
            &state,
            json!({"patch":{},"providerInstanceMutation":{
                "operation":"upsert","instanceId":"team","instance":instance,"create":create
            }}),
        )
        .await?;
        let snapshot = snapshot(&state, &Subscription::Config)?;
        assert!(!updated.to_string().contains("fixture-only"));
        let current = &snapshot["config"]["settings"]["providerInstances"]["team"];
        assert_eq!(current["config"]["authMethod"], "gemini-api-key");
        assert_eq!(current["displayName"], instance["displayName"]);
        assert_eq!(current["environment"][0]["valueRedacted"], true);
        instance = current.clone();
        instance["displayName"] = json!("Renamed");
    }
    providers::antigravity_action(
        &state,
        json!({"instanceId":"team","action":{"operation":"removeInstance"}}),
        owner,
    )
    .await?;
    let final_config = snapshot(&state, &Subscription::Config)?;
    assert!(
        final_config["config"]["settings"]["providerInstances"]
            .get("team")
            .is_none()
    );
    assert!(service.catalog.borrow().get("team").is_none());
    Ok(())
}
