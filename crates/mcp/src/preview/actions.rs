use super::page::{deadline, js_value};
use super::*;
use std::thread;

impl Page {
    fn object(&self, locator: &str) -> Result<Option<String>> {
        let response = if let Some(reference) = locator.strip_prefix("aria-ref=") {
            let backend = self
                .refs
                .get(reference)
                .ok_or_else(|| Error::invalid("Stale snapshot reference"))?;
            command!(
                self.tab,
                "DOM.resolveNode",
                json!({"backendNodeId":backend})
            )?["object"]
                .clone()
        } else {
            let expression = format!("document.querySelector({})", json!(locator));
            let reply = command!(
                self.tab,
                "Runtime.evaluate",
                json!({"expression":expression,"objectGroup":"ice-actions"})
            )?;
            if reply.get("exceptionDetails").is_some() {
                return Err(Error::invalid("Invalid selector"));
            }
            reply["result"].clone()
        };
        Ok(response["objectId"].as_str().map(str::to_owned))
    }
    fn on(&self, object: &str, function: &str, args: &[Value]) -> Result<Value> {
        let args: Vec<_> = args.iter().map(|v| json!({"value":v})).collect();
        js_value(command!(
            self.tab,
            "Runtime.callFunctionOn",
            json!({"objectId":object,"functionDeclaration":function,"arguments":args,"returnByValue":true})
        )?)
    }
    fn target(&self, locator: &str, args: &Value) -> Result<String> {
        let until = deadline(args);
        loop {
            if let Some(id) = self.object(locator)? {
                return Ok(id);
            }
            if Instant::now() >= until {
                return Err(failed("Element was not found before timeout"));
            }
            thread::sleep(Duration::from_millis(50));
        }
    }
    fn point(&self, locator: Option<&str>, args: &Value) -> Result<(f64, f64)> {
        if let Some(locator) = locator {
            let object = self.target(locator, args)?;
            let p=self.on(&object,"function(){this.scrollIntoView({block:'nearest'});const r=this.getBoundingClientRect();return [r.x+r.width/2,r.y+r.height/2]}",&[])?;
            if let (Some(x), Some(y)) = (p[0].as_f64(), p[1].as_f64()) {
                return Ok((x, y));
            }
        } else if let (Some(x), Some(y)) = (args["x"].as_f64(), args["y"].as_f64()) {
            return Ok((x, y));
        }
        Err(Error::invalid("Expected a locator or both x and y"))
    }
    fn mouse(
        &self,
        kind: &str,
        point: (f64, f64),
        button: &str,
        count: u64,
        buttons: u8,
    ) -> Result<()> {
        command!(
            self.tab,
            "Input.dispatchMouseEvent",
            json!({"type":kind,"x":point.0,"y":point.1,"button":button,"buttons":buttons,"clickCount":count})
        )?;
        Ok(())
    }
    pub(super) fn act(&self, args: &Value, full_access: bool) -> Result<Value> {
        let locator = args["locator"].as_str().or(args["selector"].as_str());
        let target = || {
            self.target(
                locator.ok_or_else(|| Error::invalid("Expected an element locator"))?,
                args,
            )
        };
        match required(args, "action")? {
            "click" | "hover" => {
                let point = self.point(locator, args)?;
                self.mouse("mouseMoved", point, "none", 0, 0)?;
                if args["action"] == "click" {
                    let button = args["button"].as_str().unwrap_or("left");
                    let count = args["clickCount"].as_i64().unwrap_or(1);
                    if !(1..=3).contains(&count) {
                        return Err(Error::invalid("clickCount must be 1 to 3"));
                    }
                    for n in 1..=count as u64 {
                        self.mouse(
                            "mousePressed",
                            point,
                            button,
                            n,
                            match button {
                                "right" => 2,
                                "middle" => 4,
                                _ => 1,
                            },
                        )?;
                        self.mouse("mouseReleased", point, button, n, 0)?;
                    }
                }
            }
            "drag" => {
                let from = self.point(Some(required(args, "source")?), args)?;
                let to = self.point(Some(required(args, "target")?), args)?;
                self.mouse("mouseMoved", from, "none", 0, 0)?;
                self.mouse("mousePressed", from, "left", 1, 1)?;
                for n in 1..=8 {
                    let t = f64::from(n) / 8.;
                    self.mouse(
                        "mouseMoved",
                        (from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t),
                        "left",
                        0,
                        1,
                    )?;
                }
                self.mouse("mouseReleased", to, "left", 1, 0)?;
            }
            "type" => {
                let text = required(args, "text")?;
                if locator.is_some() {
                    self.on(&target()?, "function(){this.focus()}", &[])?;
                }
                if args["clear"] == true {
                    self.evaluate("document.activeElement?.select?.()", false)?;
                }
                command!(self.tab, "Input.insertText", json!({"text":text}))?;
            }
            "press" => {
                use headless_chrome::browser::tab::ModifierKey;
                if locator.is_some() {
                    self.on(&target()?, "function(){this.focus()}", &[])?;
                }
                let modifiers = args["modifiers"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|v| match v.as_str() {
                        Some("Alt") => Ok(ModifierKey::Alt),
                        Some("Control") => Ok(ModifierKey::Ctrl),
                        Some("Shift") => Ok(ModifierKey::Shift),
                        Some("Meta") => Ok(ModifierKey::Meta),
                        _ => Err(Error::invalid("Unknown modifier")),
                    })
                    .collect::<Result<Vec<_>>>()?;
                self.tab
                    .press_key_with_modifiers(required(args, "key")?, Some(&modifiers))
                    .map_err(failed)?;
            }
            "select" => {
                let values = args["values"]
                    .as_array()
                    .ok_or_else(|| Error::invalid("values is required"))?;
                let selected=self.on(&target()?,"function(values){if(!(this instanceof HTMLSelectElement))throw Error('Expected a select');const opts=values.map(v=>Array.from(this.options).find(o=>o.value===v||o.label===v));if(opts.includes(undefined)||(!this.multiple&&opts.length>1))throw Error('Invalid option selection');for(const o of this.options)o.selected=opts.includes(o);this.dispatchEvent(new Event('input',{bubbles:true}));this.dispatchEvent(new Event('change',{bubbles:true}));return Array.from(this.selectedOptions,o=>o.value)}",&[json!(values)])?;
                return Ok(json!({"selected":selected}));
            }
            "scroll" => {
                let dx = args["deltaX"].as_f64().unwrap_or(0.);
                let dy = args["deltaY"].as_f64().unwrap_or(0.);
                if locator.is_some() {
                    self.on(
                        &target()?,
                        "function(x,y){this.scrollBy(x,y)}",
                        &[json!(dx), json!(dy)],
                    )?;
                } else {
                    self.evaluate(&format!("scrollBy({dx},{dy})"), false)?;
                }
            }
            "upload" => {
                if !full_access {
                    return Err(Error::denied("Uploading local files requires full access"));
                }
                let paths = args["paths"]
                    .as_array()
                    .ok_or_else(|| Error::invalid("paths is required"))?;
                for path in paths {
                    let path = Path::new(
                        path.as_str()
                            .ok_or_else(|| Error::invalid("Invalid file path"))?,
                    );
                    if !path.is_absolute() || !path.is_file() {
                        return Err(Error::invalid("Expected an absolute regular file path"));
                    }
                }
                if locator.is_some() {
                    command!(
                        self.tab,
                        "DOM.setFileInputFiles",
                        json!({"objectId":target()?,"files":paths})
                    )?;
                } else {
                    let chooser = self
                        .diagnostics
                        .lock()
                        .map_err(failed)?
                        .chooser
                        .clone()
                        .ok_or_else(|| Error::invalid("No open file chooser"))?;
                    command!(
                        self.tab,
                        "DOM.setFileInputFiles",
                        json!({"backendNodeId":chooser["backendNodeId"],"files":paths})
                    )?;
                }
                self.diagnostics.lock().map_err(failed)?.chooser = None;
            }
            _ => return Err(Error::invalid("Unknown action")),
        }
        Ok(json!({}))
    }
    pub(super) fn wait(&self, args: &Value) -> Result<Value> {
        let until = deadline(args);
        loop {
            let mut matched = true;
            for locator in [args["selector"].as_str(), args["locator"].as_str()]
                .into_iter()
                .flatten()
            {
                matched &= self.object(locator)?.is_some();
            }
            if let Some(text) = args["text"].as_str() {
                matched &= self.evaluate(
                    &format!("document.body?.innerText.includes({})", json!(text)),
                    false,
                )? == true;
            }
            if let Some(url) = args["urlIncludes"].as_str() {
                matched &= self
                    .evaluate(&format!("location.href.includes({})", json!(url)), false)?
                    == true;
            }
            if matched {
                return Ok(json!({}));
            }
            if Instant::now() >= until {
                return Err(failed("Page conditions did not match before timeout"));
            }
            thread::sleep(Duration::from_millis(50));
        }
    }
}
