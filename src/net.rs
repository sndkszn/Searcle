//! Translation: Gemini (if there is a key), then Google Translate (no key) + Urban Dictionary for slang.
use crate::logic::*;
use serde_json::Value;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

fn agent() -> &'static ureq::Agent {
    static A: OnceLock<ureq::Agent> = OnceLock::new();
    A.get_or_init(|| {
        let mut b = ureq::AgentBuilder::new()
            // Free services often reject the default "ureq/..." agent with code 429.
            .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0 Safari/537.36")
            .timeout_connect(Duration::from_secs(6))
            .timeout(Duration::from_secs(25))
            .try_proxy_from_env(true);
        if let Ok(tls) = native_tls::TlsConnector::new() {
            b = b.tls_connector(Arc::new(tls));
        }
        b.build()
    })
}

pub struct Job {
    pub text: String,
    pub context: String,
    pub source: String,
    pub target: String,
    pub ui: String,
    pub key: String,
    pub model: String,
    pub urban: bool,
    pub image_png_b64: Option<String>,
}

/// Error codes are localized in the UI.
fn gemini(job: &Job) -> Result<Translation, &'static str> {
    let body = gemini_request(&job.text, &job.context, &job.source, &job.target, &job.ui, job.image_png_b64.as_deref());
    let mut models: Vec<&str> = MODELS.to_vec();
    if !job.model.is_empty() {
        models.insert(0, &job.model);
    }
    let mut last = "net";
    for m in models {
        if !m.chars().all(|c| c.is_ascii_alphanumeric() || "-._".contains(c)) {
            continue;
        }
        let url = format!("https://generativelanguage.googleapis.com/v1beta/models/{m}:generateContent");
        match agent().post(&url).set("x-goog-api-key", &job.key).send_json(body.clone()) {
            Ok(r) => match r.into_json::<Value>().ok().as_ref().and_then(parse_gemini) {
                Some(mut t) => {
                    t.engine = format!("Gemini · {m}");
                    return Ok(t);
                }
                None => last = "bad_answer",
            },
            Err(ureq::Error::Status(code, r)) => {
                let msg = r.into_string().unwrap_or_default();
                if code == 401 || msg.contains("API_KEY_INVALID") || msg.contains("API key not valid") {
                    return Err("bad_key");
                }
                last = match code {
                    429 => "quota",
                    403 => "forbidden",
                    _ => "service",
                };
            }
            Err(_) => return Err("net"),
        }
    }
    Err(last)
}

/// Fallback Google address in case the main one refuses.
fn dict_once(text: &str, source: &str, target: &str) -> Result<(String, String), &'static str> {
    let v: Value = agent()
        .post("https://clients5.google.com/translate_a/t?client=dict-chrome-ex")
        .query("sl", source)
        .query("tl", target)
        .send_form(&[("q", text)])
        .map_err(|e| match e {
            ureq::Error::Status(429, _) => "quota",
            ureq::Error::Status(..) => "service",
            _ => "net",
        })?
        .into_json()
        .map_err(|_| "bad_answer")?;
    parse_dict(&v).ok_or("bad_answer")
}

fn google_once(text: &str, source: &str, target: &str) -> Result<(String, String), &'static str> {
    gtx_once(text, source, target).or_else(|_| dict_once(text, source, target))
}

fn gtx_once(text: &str, source: &str, target: &str) -> Result<(String, String), &'static str> {
    let v: Value = agent()
        .post("https://translate.googleapis.com/translate_a/single?client=gtx&dt=t")
        .query("sl", source)
        .query("tl", target)
        .send_form(&[("q", text)])
        .map_err(|e| match e {
            ureq::Error::Status(429, _) => "quota",
            ureq::Error::Status(..) => "service",
            _ => "net",
        })?
        .into_json()
        .map_err(|_| "bad_answer")?;
    parse_gtx(&v).ok_or("bad_answer")
}

fn gtx(job: &Job) -> Result<Translation, &'static str> {
    let first = if job.target == "auto" { "ru" } else { &job.target };
    let (mut t, src) = google_once(&job.text, &job.source, first)?;
    if job.target == "auto" && src == "ru" {
        t = google_once(&job.text, &job.source, "en")?.0;
    }
    Ok(Translation { translation: t, source_lang: src, engine: "Google Translate".into(), ..Default::default() })
}

fn urban(term: &str) -> Vec<Note> {
    agent()
        .get("https://api.urbandictionary.com/v0/define")
        .query("term", term)
        .timeout(Duration::from_secs(5))
        .call()
        .ok()
        .and_then(|r| r.into_json::<Value>().ok())
        .map(|v| parse_urban(&v))
        .unwrap_or_default()
}

pub fn translate(job: Job) -> Result<Translation, &'static str> {
    let mut warning = "";
    if !job.key.is_empty() {
        match gemini(&job) {
            Ok(t) => return Ok(t),
            Err(e) => warning = e,
        }
    }
    if job.image_png_b64.is_some() {
        return Err(if warning.is_empty() { "need_key" } else { warning });
    }
    // The slang dictionary is queried in parallel so it does not delay the translation.
    let term = job.text.trim().to_string();
    let slang = (job.urban && looks_like_slang_query(&term)).then(|| std::thread::spawn(move || urban(&term)));
    let mut t = gtx(&job)?;
    t.slang = slang.and_then(|h| h.join().ok()).unwrap_or_default();
    t.warning = warning.into();
    Ok(t)
}

fn gemini_blocks(
    items: &[String],
    source: &str,
    target: &str,
    key: &str,
    model: &str,
) -> Result<(Vec<String>, String), &'static str> {
    let body = gemini_blocks_request(items, source, target);
    let mut models: Vec<&str> = MODELS.to_vec();
    if !model.is_empty() {
        models.insert(0, model);
    }
    let mut last = "net";
    for m in models {
        if !m.chars().all(|c| c.is_ascii_alphanumeric() || "-._".contains(c)) {
            continue;
        }
        let url = format!("https://generativelanguage.googleapis.com/v1beta/models/{m}:generateContent");
        match agent().post(&url).set("x-goog-api-key", key).send_json(body.clone()) {
            Ok(r) => match r.into_json::<Value>().ok().and_then(|v| parse_gemini_blocks(&v, items.len())) {
                Some(v) => return Ok((v, format!("Gemini · {m}"))),
                None => last = "bad_answer",
            },
            Err(ureq::Error::Status(code, r)) => {
                let msg = r.into_string().unwrap_or_default();
                if code == 401 || msg.contains("API_KEY_INVALID") || msg.contains("API key not valid") {
                    return Err("bad_key");
                }
                last = match code {
                    429 => "quota",
                    403 => "forbidden",
                    _ => "service",
                };
            }
            Err(_) => return Err("net"),
        }
    }
    Err(last)
}

fn google_blocks(items: &[String], source: &str, target: &str) -> Result<Vec<String>, &'static str> {
    let mut out = Vec::new();
    for part in chunks(items, 3500) {
        let joined = google_once(&part.join("\n"), source, target)?.0;
        let lines: Vec<String> = joined.trim_end().split('\n').map(|s| s.trim().to_string()).collect();
        if lines.len() == part.len() {
            out.extend(lines);
        } else {
            // The service glued lines together: translate one by one so they do not get mixed up.
            for s in part {
                out.push(google_once(s, source, target)?.0);
            }
        }
    }
    // In a batch the service detects one language for everything and may return other lines untouched.
    // Translate those alone.
    let cyr = |s: &str| s.chars().filter(|c| ('\u{0400}'..='\u{04FF}').contains(c)).count() > 1;
    let word = |s: &str| s.chars().filter(|c| c.is_alphabetic()).count() > 2;
    let left = out
        .iter_mut()
        .zip(items)
        .filter(|(t, s)| word(s) && (t.trim() == s.trim() || (target != "ru" && target != "uk" && cyr(t))))
        .take(30);
    for (t, s) in left {
        if let Ok((v, _)) = google_once(s, source, target) {
            *t = v;
        }
    }
    Ok(out)
}

pub struct Blocks {
    pub items: Vec<String>,
    pub engine: String,
    /// Why Gemini was not used although a key is set.
    pub warning: &'static str,
}

/// In-place translation: every line on screen stays separate.
pub fn translate_blocks(
    items: &[String],
    source: &str,
    target: &str,
    key: &str,
    model: &str,
) -> Result<Blocks, &'static str> {
    let mut warning = "";
    if !key.is_empty() {
        match gemini_blocks(items, source, target, key, model) {
            Ok((items, engine)) => return Ok(Blocks { items, engine, warning }),
            Err(e) => warning = e,
        }
    }
    let items = google_blocks(items, source, target)?;
    Ok(Blocks { items, engine: "Google Translate".into(), warning })
}
