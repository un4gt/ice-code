use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use std::{fs, thread};
use url::Url;

pub(super) fn url(args: &Value) -> Result<Option<String>> {
    let target = &args["target"];
    if target["kind"] == "environment-port" {
        let path = target["path"].as_str().unwrap_or("/");
        let port = target["port"]
            .as_u64()
            .ok_or_else(|| Error::invalid("Missing port"))?;
        let protocol = target["protocol"].as_str().unwrap_or("http");
        return Ok(Some(format!(
            "{protocol}://127.0.0.1:{port}/{}",
            path.trim_start_matches('/')
        )));
    }
    let Some(raw) = target["url"].as_str().or(args["url"].as_str()) else {
        return Ok(None);
    };
    let url = if raw.contains("://") {
        Url::parse(raw)
    } else {
        let url =
            Url::parse(&format!("https://{raw}")).map_err(|_| Error::invalid("Invalid URL"))?;
        let local = matches!(url.host(),Some(url::Host::Ipv4(ip)) if ip.is_loopback())
            || matches!(url.host(),Some(url::Host::Ipv6(ip)) if ip.is_loopback())
            || url.host_str() == Some("localhost");
        if local {
            Url::parse(&format!("http://{raw}"))
        } else {
            Ok(url)
        }
    }
    .map_err(|_| Error::invalid("Invalid URL"))?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(Error::invalid("Expected a website URL"));
    }
    Ok(Some(url.to_string()))
}

impl Page {
    pub(super) fn evaluate(&self, expression: &str, wait: bool) -> Result<Value> {
        let result = command!(
            self.tab,
            "Runtime.evaluate",
            json!({"expression":expression,"returnByValue":true,"awaitPromise":wait,"timeout":15000})
        )?;
        js_value(result)
    }
    pub(super) fn navigate(&mut self, url: &str, args: &Value) -> Result<()> {
        self.refs.clear();
        let result = command!(self.tab, "Page.navigate", json!({"url":url}))?;
        if let Some(e) = result["errorText"].as_str() {
            return Err(failed(e));
        }
        let readiness = args["readiness"].as_str().unwrap_or("load");
        if readiness != "none" {
            let until = deadline(args);
            loop {
                let state = self.evaluate("document.readyState", false)?;
                if state == "complete"
                    || (readiness == "domContentLoaded" && state == "interactive")
                {
                    break;
                }
                if Instant::now() >= until {
                    return Err(failed("Navigation timed out"));
                }
                thread::sleep(Duration::from_millis(40));
            }
        }
        Ok(())
    }
    fn metrics(&self, width: u64, height: u64) -> Result<()> {
        command!(
            self.tab,
            "Emulation.setDeviceMetricsOverride",
            json!({"width":width,"height":height,"deviceScaleFactor":1,"mobile":false})
        )?;
        Ok(())
    }
    fn resize(&mut self, id: &str, args: &Value) -> Result<Value> {
        let mode = required(args, "mode")?;
        self.setting = if mode == "fill" {
            command!(self.tab, "Emulation.clearDeviceMetricsOverride", json!({}))?;
            json!({"_tag":"fill"})
        } else {
            let (mut w, mut h) = if mode == "freeform" {
                (
                    args["width"]
                        .as_u64()
                        .ok_or_else(|| Error::invalid("Missing width"))?,
                    args["height"]
                        .as_u64()
                        .ok_or_else(|| Error::invalid("Missing height"))?,
                )
            } else {
                match required(args, "preset")? {
                    "iphone-se" => (375, 667),
                    "iphone-xr" => (414, 896),
                    "iphone-12-pro" => (390, 844),
                    "iphone-14-pro-max" => (430, 932),
                    "pixel-7" => (412, 915),
                    "samsung-galaxy-s8-plus" => (360, 740),
                    "samsung-galaxy-s20-ultra" => (412, 915),
                    "ipad-mini" => (768, 1024),
                    "ipad-air" => (820, 1180),
                    "ipad-pro" => (1024, 1366),
                    "surface-pro-7" => (912, 1368),
                    "surface-duo" => (540, 720),
                    "galaxy-z-fold-5" => (344, 882),
                    "asus-zenbook-fold" => (853, 1280),
                    "samsung-galaxy-a51-71" => (412, 914),
                    "nest-hub" => (1024, 600),
                    "nest-hub-max" => (1280, 800),
                    _ => return Err(Error::invalid("Unknown preset")),
                }
            };
            if args["orientation"] == "landscape" && w < h
                || args["orientation"] == "portrait" && w > h
            {
                std::mem::swap(&mut w, &mut h);
            }
            self.metrics(w, h)?;
            let mut setting = json!({"_tag":mode,"width":w,"height":h});
            if mode == "preset" {
                setting["presetId"] = args["preset"].clone();
            }
            setting
        };
        Ok(
            json!({"tabId":id,"setting":self.setting,"viewport":self.evaluate("({width:innerWidth,height:innerHeight})",false)?}),
        )
    }

    fn appearance(&mut self, scheme: &str) -> Result<()> {
        let features = if scheme == "system" {
            json!([])
        } else {
            json!([{"name":"prefers-color-scheme","value":scheme}])
        };
        command!(
            self.tab,
            "Emulation.setEmulatedMedia",
            json!({"features":features})
        )?;
        self.scheme = scheme.to_owned();
        Ok(())
    }

    fn snapshot(&mut self, args: &Value, directory: &Path) -> Result<Value> {
        let page=self.evaluate("({url:location.href,title:document.title,loading:document.readyState!=='complete',visibleText:(document.body?.innerText??'').slice(0,20000),width:innerWidth,height:innerHeight})",false)?;
        let ax = command!(self.tab, "Accessibility.getFullAXTree", json!({}))?;
        self.refs.clear();
        let snapshot = Uuid::new_v4().simple().to_string();
        let mut tree = Vec::new();
        for n in ax["nodes"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|n| n["ignored"] != true)
            .take(1200)
        {
            let mut node = json!({"role":n["role"]["value"],"name":n["name"]["value"].as_str().unwrap_or("").chars().take(512).collect::<String>()});
            if let Some(backend) = n["backendDOMNodeId"].as_u64() {
                let reference = format!("{snapshot}-{backend}");
                self.refs.insert(reference.clone(), backend);
                node["locator"] = json!(format!("aria-ref={reference}"));
            }
            tree.push(node);
        }
        let (console, network) = {
            let log = self.diagnostics.lock().map_err(failed)?;
            (log.console.clone(), log.network.clone())
        };
        let mut shot = json!({"width":page["width"],"height":page["height"]});
        let mut result = json!({"url":page["url"],"title":page["title"],"loading":page["loading"],"visibleText":page["visibleText"],"accessibilityTree":tree,"actionTimeline":self.actions,"consoleEntries":console,"networkEntries":network});
        if args["includeImage"] == true || args["save"] == true {
            let png = self.png()?;
            if args["save"] == true {
                fs::create_dir_all(directory)?;
                let path = directory.join(format!("{}.png", Uuid::new_v4()));
                fs::write(&path, STANDARD.decode(&png).map_err(failed)?)?;
                result["screenshotPath"] = json!(path);
            }
            if args["includeImage"] == true {
                shot["mimeType"] = json!("image/png");
                shot["data"] = json!(png);
            }
        }
        result["screenshot"] = shot;
        Ok(result)
    }
    fn png(&self) -> Result<String> {
        let result = command!(
            self.tab,
            "Page.captureScreenshot",
            json!({"format":"png","fromSurface":true})
        )?;
        Ok(required(&result, "data")?.into())
    }
    pub(super) fn call(
        &mut self,
        id: &str,
        name: &str,
        args: &Value,
        directory: &Path,
        full_access: bool,
    ) -> Result<Value> {
        match name {
            "preview_status" => self.status(id),
            "preview_navigate" => {
                self.navigate(
                    &url(args)?.ok_or_else(|| Error::invalid("Missing URL or target"))?,
                    args,
                )?;
                self.status(id)
            }
            "preview_evaluate" => {
                let value = self.evaluate(
                    required(args, "expression")?,
                    args["awaitPromise"].as_bool().unwrap_or(true),
                )?;
                if value.to_string().len() > 65536 {
                    return Err(Error::invalid("Result exceeds 64 KiB"));
                }
                Ok(json!({"value":value}))
            }
            "preview_resize" => self.resize(id, args),
            "preview_set_appearance" => {
                self.appearance(required(args, "colorScheme")?)?;
                Ok(json!({"tabId":id,"colorScheme":self.scheme}))
            }
            "preview_snapshot" => self.snapshot(args, directory),
            "preview_act" => self.act(args, full_access),
            "preview_wait_for" => self.wait(args),
            _ => Err(Error::invalid("Unknown preview operation")),
        }
    }
}

pub(super) fn js_value(result: Value) -> Result<Value> {
    if let Some(error) = result.get("exceptionDetails") {
        return Err(Error::invalid(
            error["exception"]["description"]
                .as_str()
                .or(error["text"].as_str())
                .unwrap_or("JavaScript exception"),
        ));
    }
    Ok(result["result"]["value"].clone())
}
pub(super) fn deadline(args: &Value) -> Instant {
    Instant::now() + Duration::from_millis(args["timeoutMs"].as_u64().unwrap_or(15000).min(60000))
}

pub fn html_preview(source: &str, width: u64, appearance: &str) -> Result<Value> {
    let mut page = Page::launch(false, true)?;
    page.metrics(width, 1)?;
    page.appearance(appearance)?;
    let url = format!(
        "data:text/html;charset=utf-8;base64,{}",
        STANDARD.encode(source)
    );
    page.navigate(&url, &Value::Null)?;
    page.evaluate("document.fonts.ready.then(()=>true)", true)?;
    let height = page
        .evaluate(
            "Math.max(document.documentElement.scrollHeight,document.body?.scrollHeight??0,1)",
            false,
        )?
        .as_u64()
        .ok_or_else(|| failed("Could not measure the document"))?;
    let captured = height.min(4000);
    page.metrics(width, captured)?;
    let png = page.png()?;
    let missing=page.evaluate("Array.from(document.images).filter(i=>!i.naturalWidth).map(i=>i.getAttribute('src')).slice(0,50)",false)?;
    let log = page.diagnostics.lock().map_err(failed)?;
    let messages:Vec<_>=log.console.iter().map(|m|json!({"level":match m["level"].as_str(){Some("error")=>"error",Some("warning")=>"warning",Some("info")=>"info",_=>"log"},"text":m["text"]})).collect();
    Ok(
        json!({"width":width,"contentHeight":height,"capturedHeight":captured,"consoleMessages":messages,"missingImages":missing,"screenshot":{"mimeType":"image/png","width":width,"height":captured,"data":png}}),
    )
}
