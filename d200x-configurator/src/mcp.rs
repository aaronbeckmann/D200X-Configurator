//! MCP server (Streamable HTTP, JSON responses only) so an assistant can read and edit the
//! configuration of the running configurator. It listens on 127.0.0.1 only. Tool calls that touch
//! the configuration are handed to the UI thread and run there between frames, so they land in
//! the same in-memory config the window shows: nothing is overwritten by the next save, and the
//! user sees every change (and can save or undo it).

use crate::app::{App, Sel};
use deck_config::{Config, KeyDef, KnobDef};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::Duration;

pub const DEFAULT_PORT: u16 = 9131;
const PROTOCOL_VERSIONS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];
const UNDO_DEPTH: usize = 30;

/// A tool call waiting for the UI thread.
struct Call {
    tool: String,
    args: Value,
    reply: Sender<Result<Value, String>>,
}

/// The UI side: calls to run, and the configs before each change (for `undo`).
pub struct Link {
    rx: Receiver<Call>,
    undo: Vec<Config>,
    pub port: u16,
}

/// Start listening; None when the port is taken (another configurator runs).
pub fn start(ctx: eframe::egui::Context) -> Option<Link> {
    let port = std::env::var("D200X_MCP_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(DEFAULT_PORT);
    let listener = TcpListener::bind(("127.0.0.1", port)).ok()?;
    let (tx, rx) = channel::<Call>();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let tx = tx.clone();
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                let _ = serve_connection(stream, &tx, &ctx);
            });
        }
    });
    Some(Link { rx, undo: Vec::new(), port })
}

/// Run the calls that arrived since the last frame (called from `update`).
pub fn run_pending(app: &mut App) {
    let Some(mut link) = app.mcp.take() else { return };
    while let Ok(call) = link.rx.try_recv() {
        let before = app.cfg.clone();
        let result = run_tool(app, &mut link, &call.tool, &call.args);
        if result.is_ok() && config_changed(&before, &app.cfg) {
            link.undo.push(before);
            if link.undo.len() > UNDO_DEPTH {
                link.undo.remove(0);
            }
            app.dirty = true;
            if !app.cfg.pages.contains_key(&app.page) {
                app.page = app.cfg.home.clone();
            }
            app.collect_icons();
            app.set_status(format!("changed by the assistant ({}) - not saved to the deck yet", call.tool), true);
        }
        let _ = call.reply.send(result);
    }
    app.mcp = Some(link);
}

fn config_changed(a: &Config, b: &Config) -> bool {
    serde_json::to_value(a).ok() != serde_json::to_value(b).ok()
}

// ---- HTTP ---------------------------------------------------------------------------------------

fn serve_connection(stream: TcpStream, tx: &Sender<Call>, ctx: &eframe::egui::Context) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(120)))?;
    let mut out = stream.try_clone()?;
    let mut reader = BufReader::new(stream);
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            return Ok(());
        }
        let mut parts = line.split_whitespace();
        let (method, path) = (parts.next().unwrap_or("").to_string(), parts.next().unwrap_or("").to_string());
        let mut headers = HashMap::new();
        loop {
            let mut h = String::new();
            if reader.read_line(&mut h)? == 0 {
                return Ok(());
            }
            let h = h.trim_end();
            if h.is_empty() {
                break;
            }
            if let Some((k, v)) = h.split_once(':') {
                headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
            }
        }
        let len: usize = headers.get("content-length").and_then(|l| l.parse().ok()).unwrap_or(0);
        if len > 8 << 20 {
            return respond(&mut out, 413, "text/plain", b"too large");
        }
        let mut body = vec![0; len];
        reader.read_exact(&mut body)?;
        // a web page must not drive this server (DNS rebinding): only local origins, or none
        if let Some(origin) = headers.get("origin") {
            let local = ["http://127.0.0.1", "http://localhost", "https://127.0.0.1", "https://localhost"];
            if !local.iter().any(|l| origin == l || origin.starts_with(&format!("{l}:"))) {
                respond(&mut out, 403, "text/plain", b"forbidden origin")?;
                continue;
            }
        }
        let path = path.split('?').next().unwrap_or("");
        if path != "/mcp" && path != "/" {
            respond(&mut out, 404, "text/plain", b"MCP endpoint is /mcp")?;
        } else if method == "POST" {
            match serde_json::from_slice::<Value>(&body) {
                Ok(msg) => match handle_rpc(&msg, tx, ctx) {
                    Some(reply) => respond(&mut out, 200, "application/json", reply.to_string().as_bytes())?,
                    None => respond(&mut out, 202, "text/plain", b"")?,
                },
                Err(e) => {
                    let err = json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": format!("parse error: {e}")}});
                    respond(&mut out, 400, "application/json", err.to_string().as_bytes())?;
                }
            }
        } else {
            // no server-initiated stream and no sessions to delete
            respond(&mut out, 405, "text/plain", b"POST JSON-RPC to /mcp")?;
        }
        if headers.get("connection").map(|c| c.eq_ignore_ascii_case("close")).unwrap_or(false) {
            return Ok(());
        }
    }
}

fn respond(out: &mut TcpStream, status: u16, ctype: &str, body: &[u8]) -> std::io::Result<()> {
    let reason = match status {
        200 => "OK",
        202 => "Accepted",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        _ => "Error",
    };
    let allow = if status == 405 { "Allow: POST\r\n" } else { "" };
    write!(out, "HTTP/1.1 {status} {reason}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\n{allow}Connection: keep-alive\r\n\r\n", body.len())?;
    out.write_all(body)?;
    out.flush()
}

// ---- JSON-RPC -----------------------------------------------------------------------------------

fn handle_rpc(msg: &Value, tx: &Sender<Call>, ctx: &eframe::egui::Context) -> Option<Value> {
    let id = msg.get("id").cloned();
    let method = msg.get("method").and_then(|m| m.as_str()).unwrap_or("");
    let params = msg.get("params").cloned().unwrap_or(json!({}));
    // notifications and responses get no answer
    let id = id?;
    let result = match method {
        "initialize" => {
            let asked = params.get("protocolVersion").and_then(|v| v.as_str()).unwrap_or("");
            let version = PROTOCOL_VERSIONS.iter().find(|v| **v == asked).copied().unwrap_or(PROTOCOL_VERSIONS[0]);
            Ok(json!({
                "protocolVersion": version,
                "capabilities": {"tools": {"listChanged": false}},
                "serverInfo": {"name": "d200x-configurator", "version": env!("CARGO_PKG_VERSION")},
                "instructions": INSTRUCTIONS,
            }))
        }
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({"tools": tools()})),
        "tools/call" => {
            let name = params.get("name").and_then(|n| n.as_str()).unwrap_or("").to_string();
            let args = params.get("arguments").cloned().unwrap_or(json!({}));
            let out = if name == "list_states" { list_states(&args) } else { call_ui(tx, ctx, name, args) };
            Ok(match out {
                Ok(v) => json!({"content": [{"type": "text", "text": if v.is_string() { v.as_str().unwrap().to_string() } else { serde_json::to_string_pretty(&v).unwrap_or_default() }}], "isError": false}),
                Err(e) => json!({"content": [{"type": "text", "text": e}], "isError": true}),
            })
        }
        other => Err(json!({"code": -32601, "message": format!("method not found: {other}")})),
    };
    Some(match result {
        Ok(r) => json!({"jsonrpc": "2.0", "id": id, "result": r}),
        Err(e) => json!({"jsonrpc": "2.0", "id": id, "error": e}),
    })
}

fn call_ui(tx: &Sender<Call>, ctx: &eframe::egui::Context, tool: String, args: Value) -> Result<Value, String> {
    let (reply, rx) = channel();
    tx.send(Call { tool, args, reply }).map_err(|_| "configurator is closing".to_string())?;
    ctx.request_repaint();
    // saving uploads icons over HID and may take a while
    rx.recv_timeout(Duration::from_secs(60))
        .map_err(|_| "the configurator window did not answer (minimized? restore it and retry)".to_string())?
}

const INSTRUCTIONS: &str = "Edits the configuration open in the D200X Configurator window (the user sees every change live). \
Changes stay in the window until save_to_deck; undo reverts the last change made here. \
Layout: 14 keys, slots \"0\"-\"4\" top row, \"5\"-\"9\" middle row, \"10\"-\"12\" bottom row and \"13\" the wide key at the bottom right; \
a page's knobs (max 3) are drawn as boxes at the bottom of the wide key, which then shows only its label (no icon). \
Key fields: label (templates: {} = the key's `value` state, {state|fmt} = any state, \\n for a second line), icon (file in the icon store, see make_icon), \
color / text_color (#rrggbb, \"none\" = transparent), action, state + looks (rules on the state value: exact, a|b, >n, <=n, a..b, ~contains, * fallback; \
a look overrides icon, color, text_color, label, background), value, progress {state,min,max,style fill|border,start,color,width}, wake (look change wakes a dimmed deck). \
Actions: {type:key,keys:[..]}, {type:text,text}, {type:page,page}, page-next, page-prev, {type:macro,steps}, \
{type:host,plugin,op,args} (e.g. plugin homeassistant: toggle/turn_on/turn_off/script/scene/call_service{domain,service,data}/brightness/volume/select_next), none. \
States are named like ha:<entity_id>, ha:<entity_id>:attr:<attribute>, ha:<entity_id>:text, system:..., spotify:...; list_states shows the live ones. \
Read with get_config before editing; prefer set_key / set_knobs, use patch_config for anything else.";

fn tools() -> Value {
    let obj = |props: Value, required: &[&str]| json!({"type": "object", "properties": props, "required": required});
    json!([
        {"name": "status", "description": "Window state: deck connected, unsaved changes, shown page, page order, icons waiting for upload, undo depth, status line.",
         "inputSchema": obj(json!({}), &[]), "annotations": {"readOnlyHint": true}},
        {"name": "get_config", "description": "The configuration as JSON: all of it, or one page.",
         "inputSchema": obj(json!({"page": {"type": "string", "description": "only this page"}}), &[]), "annotations": {"readOnlyHint": true}},
        {"name": "set_key", "description": "Replace one key of a page with a full key definition, or clear it (key: null). Read it first with get_config to keep fields you don't change.",
         "inputSchema": obj(json!({"page": {"type": "string"}, "slot": {"type": "integer", "minimum": 0, "maximum": 13}, "key": {"type": ["object", "null"], "description": "KeyDef JSON"}}), &["page", "slot", "key"])},
        {"name": "set_knobs", "description": "Replace the knobs of a page (0-3 entries: {label, press, left, right, progress}).",
         "inputSchema": obj(json!({"page": {"type": "string"}, "knobs": {"type": "array", "maxItems": 3, "items": {"type": "object"}}}), &["page", "knobs"])},
        {"name": "patch_config", "description": "JSON merge patch (RFC 7396) on the whole configuration: objects merge, null deletes, arrays and values replace. For settings, new pages (add to page_order too), deleting pages, side buttons.",
         "inputSchema": obj(json!({"patch": {"type": "object"}}), &["patch"])},
        {"name": "rename_page", "description": "Rename a page; page order, home and every page link follow.",
         "inputSchema": obj(json!({"from": {"type": "string"}, "to": {"type": "string"}}), &["from", "to"])},
        {"name": "make_icon", "description": "Render an icon into the icon store and queue it for upload; returns the file name to use as icon. Give mdi (Material Design Icons name, e.g. robot-vacuum) with color, or minecraft (item name).",
         "inputSchema": obj(json!({"mdi": {"type": "string"}, "color": {"type": "string", "default": "#ffffff"}, "minecraft": {"type": "string"}}), &[])},
        {"name": "show", "description": "Show a page in the window and optionally select a key, so the user looks at the right place.",
         "inputSchema": obj(json!({"page": {"type": "string"}, "slot": {"type": "integer", "minimum": 0, "maximum": 13}}), &["page"])},
        {"name": "undo", "description": "Revert the last change made through this server.",
         "inputSchema": obj(json!({}), &[])},
        {"name": "save_to_deck", "description": "Upload waiting icons and the configuration to the deck (what the Save button does).",
         "inputSchema": obj(json!({}), &[])},
        {"name": "load_from_deck", "description": "Replace the window's configuration with the one stored on the deck (discards unsaved changes; undo brings them back).",
         "inputSchema": obj(json!({}), &[])},
        {"name": "list_states", "description": "Live states the PC agent knows (name = value), to pick state names for keys. bridge: also ask the ESP32 bridge (slow).",
         "inputSchema": obj(json!({"filter": {"type": "string", "description": "substring of the name, case-insensitive"}, "bridge": {"type": "boolean"}, "limit": {"type": "integer", "default": 200}}), &[]),
         "annotations": {"readOnlyHint": true}},
    ])
}

// ---- tools --------------------------------------------------------------------------------------

fn arg_str<'a>(args: &'a Value, k: &str) -> Result<&'a str, String> {
    args.get(k).and_then(|v| v.as_str()).ok_or_else(|| format!("missing string argument `{k}`"))
}

fn page_exists(app: &App, page: &str) -> Result<(), String> {
    if app.cfg.pages.contains_key(page) {
        Ok(())
    } else {
        Err(format!("no page `{page}`; pages: {}", app.cfg.order().join(", ")))
    }
}

fn run_tool(app: &mut App, link: &mut Link, tool: &str, args: &Value) -> Result<Value, String> {
    match tool {
        "status" => Ok(json!({
            "deck_connected": app.connected,
            "unsaved_changes": app.dirty,
            "shown_page": app.page,
            "selected": format!("{:?}", app.sel),
            "page_order": app.cfg.order(),
            "home": app.cfg.home,
            "icons_waiting_for_upload": app.pending_icons.keys().collect::<Vec<_>>(),
            "undo_depth": link.undo.len(),
            "status_line": app.status,
        })),
        "get_config" => match args.get("page").and_then(|p| p.as_str()) {
            Some(p) => {
                page_exists(app, p)?;
                serde_json::to_value(&app.cfg.pages[p]).map_err(|e| e.to_string())
            }
            None => serde_json::to_value(&app.cfg).map_err(|e| e.to_string()),
        },
        "set_key" => {
            let page = arg_str(args, "page")?;
            page_exists(app, page)?;
            let slot = args.get("slot").and_then(|s| s.as_u64()).filter(|s| *s <= 13).ok_or("slot must be 0-13")?;
            let key = match args.get("key") {
                None | Some(Value::Null) => KeyDef::default(),
                Some(v) => serde_json::from_value::<KeyDef>(v.clone()).map_err(|e| format!("key not understood: {e}"))?,
            };
            app.cfg.pages.get_mut(page).unwrap().keys.insert(slot.to_string(), key);
            Ok(json!(format!("key {slot} on {page} set")))
        }
        "set_knobs" => {
            let page = arg_str(args, "page")?;
            page_exists(app, page)?;
            let knobs: Vec<KnobDef> = serde_json::from_value(args.get("knobs").cloned().unwrap_or(json!([]))).map_err(|e| format!("knobs not understood: {e}"))?;
            if knobs.len() > 3 {
                return Err("at most 3 knobs".into());
            }
            let n = knobs.len();
            app.cfg.pages.get_mut(page).unwrap().knobs = knobs;
            Ok(json!(format!("{n} knob(s) on {page} set")))
        }
        "patch_config" => {
            let patch = args.get("patch").filter(|p| p.is_object()).ok_or("patch must be an object")?;
            let mut v = serde_json::to_value(&app.cfg).map_err(|e| e.to_string())?;
            merge_patch(&mut v, patch);
            let cfg: Config = serde_json::from_value(v).map_err(|e| format!("the patched configuration is not valid: {e}"))?;
            if cfg.pages.is_empty() {
                return Err("a configuration needs at least one page".into());
            }
            app.cfg = cfg;
            Ok(json!("patched"))
        }
        "rename_page" => {
            let (from, to) = (arg_str(args, "from")?, arg_str(args, "to")?.trim());
            page_exists(app, from)?;
            if !app.cfg.rename_page(from, to) {
                return Err(format!("cannot rename to `{to}` (empty or taken)"));
            }
            if app.page == from {
                app.page = to.to_string();
            }
            Ok(json!(format!("{from} is now {to}")))
        }
        "make_icon" => {
            let file = if let Some(name) = args.get("mdi").and_then(|v| v.as_str()) {
                let color = args.get("color").and_then(|v| v.as_str()).unwrap_or("#ffffff");
                app.mdi_icon(name, color).ok_or_else(|| format!("no MDI icon `{name}` (or the colour is not #rrggbb)"))?
            } else if let Some(name) = args.get("minecraft").and_then(|v| v.as_str()) {
                app.mc_icon(name).ok_or_else(|| format!("no Minecraft item `{name}` (items imported?)"))?
            } else {
                return Err("give mdi or minecraft".into());
            };
            Ok(json!({"icon": file, "note": "queued; uploaded by save_to_deck"}))
        }
        "show" => {
            let page = arg_str(args, "page")?;
            page_exists(app, page)?;
            app.page = page.to_string();
            app.sel = match args.get("slot").and_then(|s| s.as_u64()) {
                Some(s) if s <= 13 => Sel::Key(s as usize),
                _ => Sel::None,
            };
            Ok(json!(format!("showing {page}")))
        }
        "undo" => {
            let prev = link.undo.pop().ok_or("nothing to undo")?;
            app.cfg = prev;
            app.dirty = true;
            if !app.cfg.pages.contains_key(&app.page) {
                app.page = app.cfg.home.clone();
            }
            app.collect_icons();
            app.set_status("assistant change undone - not saved to the deck yet", true);
            Ok(json!(format!("undone; {} more step(s) available", link.undo.len())))
        }
        "save_to_deck" => {
            app.save_to_deck();
            if app.status_ok && !app.dirty {
                Ok(json!(app.status))
            } else {
                Err(app.status.clone())
            }
        }
        "load_from_deck" => {
            let before = app.cfg.clone();
            app.load_from_deck();
            if !app.status_ok {
                return Err(app.status.clone());
            }
            link.undo.push(before);
            Ok(json!(app.status))
        }
        other => Err(format!("unknown tool {other}")),
    }
}

/// RFC 7396 JSON merge patch.
fn merge_patch(target: &mut Value, patch: &Value) {
    let Value::Object(p) = patch else {
        *target = patch.clone();
        return;
    };
    if !target.is_object() {
        *target = json!({});
    }
    let t = target.as_object_mut().unwrap();
    for (k, v) in p {
        if v.is_null() {
            t.remove(k);
        } else {
            merge_patch(t.entry(k.clone()).or_insert(Value::Null), v);
        }
    }
}

fn list_states(args: &Value) -> Result<Value, String> {
    let agent = crate::states::fetch_snapshot().map_err(|e| format!("PC agent not reachable: {e}"));
    let bridge = if args.get("bridge").and_then(|b| b.as_bool()).unwrap_or(false) { crate::states::fetch_bridge().ok() } else { None };
    let snap = match (agent, &bridge) {
        (Ok(a), b) => crate::states::merge(&a, b.as_ref()),
        (Err(_), Some(b)) => crate::states::merge(&Default::default(), Some(b)),
        (Err(e), None) => return Err(e),
    };
    let filter = args.get("filter").and_then(|f| f.as_str()).unwrap_or("").to_lowercase();
    let limit = args.get("limit").and_then(|l| l.as_u64()).unwrap_or(200) as usize;
    let matching: Vec<String> = snap.states.iter().filter(|(k, _)| k.to_lowercase().contains(&filter)).map(|(k, v)| format!("{k} = {v}")).collect();
    let total = matching.len();
    let mut lines: Vec<String> = matching.into_iter().take(limit).collect();
    if total > limit {
        lines.push(format!("... {} more (narrow the filter or raise limit)", total - limit));
    }
    Ok(json!(lines.join("\n")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_patch_follows_rfc7396() {
        let mut t = json!({"a": {"b": 1, "c": 2}, "d": [1, 2], "e": 1});
        merge_patch(&mut t, &json!({"a": {"b": null, "x": 3}, "d": [9], "e": null}));
        assert_eq!(t, json!({"a": {"c": 2, "x": 3}, "d": [9]}));
    }

    #[test]
    fn notifications_get_no_reply_and_tools_are_listed() {
        let (tx, _rx) = channel();
        let ctx = eframe::egui::Context::default();
        assert!(handle_rpc(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}), &tx, &ctx).is_none());
        let init = handle_rpc(&json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-03-26"}}), &tx, &ctx).unwrap();
        assert_eq!(init["result"]["protocolVersion"], "2025-03-26");
        let list = handle_rpc(&json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}), &tx, &ctx).unwrap();
        let names: Vec<&str> = list["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert!(names.contains(&"set_key") && names.contains(&"save_to_deck"));
        let unknown = handle_rpc(&json!({"jsonrpc": "2.0", "id": 3, "method": "nope"}), &tx, &ctx).unwrap();
        assert_eq!(unknown["error"]["code"], -32601);
    }
}
