//! 真实推理客户端：SSE 流式调用网关的 chat completions。
//!
//! 两条路径：
//! - `POST /v1/chat/completions` —— 走网关路由（受全局放行清单约束，清单为空时 403）
//! - `POST /{provider}/v1/chat/completions` —— 直连某个渠道（受该渠道闸门约束）
//!
//! 全部为真实上游调用，不产生任何模拟回复。

use std::io::{BufRead, BufReader};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use crate::kernel::repaint::Repaint;
use serde_json::{json, Value};

#[derive(Clone, Debug)]
pub struct ChatMsg {
    pub role: String,
    pub content: String,
}

#[derive(Clone, Debug)]
pub struct ChatRequest {
    /// None = 走网关路由；Some(p) = 直连该渠道
    pub provider: Option<String>,
    pub model: String,
    pub messages: Vec<ChatMsg>,
    pub temperature: f32,
    pub max_tokens: u32,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Usage {
    pub prompt: u64,
    pub completion: u64,
    pub total: u64,
}

#[derive(Clone, Debug)]
pub enum ChatEvent {
    Delta { content: String, reasoning: String },
    Done { usage: Option<Usage>, elapsed_ms: u64 },
    Error(String),
}

/// 发起一次流式请求。事件通过 `tx` 回传，每批都会 `repaint()`。
pub fn spawn(
    repaint: Repaint,
    base: String,
    req: ChatRequest,
    tx: mpsc::Sender<ChatEvent>,
) {
    std::thread::spawn(move || {
        let started = Instant::now();
        let path = match &req.provider {
            Some(p) => format!("/{}/v1/chat/completions", crate::gateway::enc_segment(p)),
            None => "/v1/chat/completions".to_string(),
        };
        let url = format!("{}{}", base.trim_end_matches('/'), path);

        let mut msgs = Vec::with_capacity(req.messages.len());
        for m in &req.messages {
            msgs.push(json!({ "role": m.role, "content": m.content }));
        }
        let body = json!({
            "model": req.model,
            "messages": msgs,
            "temperature": req.temperature,
            "max_tokens": req.max_tokens,
            "stream": true,
        });

        // ureq 2.x 的 `timeout_connect`/`timeout_read` 在 `AgentBuilder` 上，不在 `Request` 上。
        // 读超时按「两次读之间」计，流式响应不会被整体时长截断。
        let agent = ureq::AgentBuilder::new()
            .redirects(0)
            .timeout_connect(Duration::from_secs(15))
            .timeout_read(Duration::from_secs(240))
            .build();

        let resp = crate::gateway::auth::authorize(agent.post(&url), &url)
            .set("Accept", "text/event-stream")
            .send_json(body);

        let resp = match resp {
            Ok(r) => r,
            Err(ureq::Error::Status(code, resp)) => {
                let raw = resp.into_string().unwrap_or_default();
                let _ = tx.send(ChatEvent::Error(fmt_http_error(code, &raw)));
                repaint();
                return;
            }
            Err(e) => {
                let _ = tx.send(ChatEvent::Error(format!("请求失败：{e}")));
                repaint();
                return;
            }
        };

        let is_sse = resp
            .header("Content-Type")
            .map(|c| c.contains("text/event-stream"))
            .unwrap_or(false);

        let reader = resp.into_reader();
        let mut usage: Option<Usage> = None;
        let mut saw_output = false;
        let mut last_repaint = Instant::now();
        let mut raw = String::new();

        for line in BufReader::new(reader).lines() {
            let line = match line {
                Ok(line) => line,
                Err(e) => {
                    let _ = tx.send(ChatEvent::Error(format!("Stream interrupted: {e}")));
                    repaint();
                    return;
                }
            };
            if line.is_empty() {
                continue;
            }
            if !is_sse {
                // 非 SSE（网关回退成 JSON 一次性响应）：整段攒起来最后解析
                raw.push_str(&line);
                continue;
            }
            let Some(rest) = line.strip_prefix("data:") else {
                continue;
            };
            let rest = rest.trim();
            if rest.is_empty() {
                continue;
            }
            if rest == "[DONE]" {
                break;
            }
            let Ok(v) = serde_json::from_str::<Value>(rest) else {
                continue;
            };
            if let Some(err) = v.get("error").filter(|e| !e.is_null()) {
                let _ = tx.send(ChatEvent::Error(fmt_error_obj(err)));
                repaint();
                return;
            }
            if let Some(u) = v.get("usage") {
                if !u.is_null() {
                    usage = Some(parse_usage(u));
                }
            }
            if let Some(delta) = v["choices"][0]["delta"].as_object() {
                let content = delta
                    .get("content")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .to_string();
                let reasoning = delta
                    .get("reasoning_content")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .to_string();
                if !content.is_empty() || !reasoning.is_empty() {
                    saw_output = true;
                    if tx
                        .send(ChatEvent::Delta {
                            content,
                            reasoning,
                        })
                        .is_err()
                    {
                        return;
                    }
                    if last_repaint.elapsed() >= Duration::from_millis(33) {
                        repaint();
                        last_repaint = Instant::now();
                    }
                }
            }
        }

        if !is_sse {
            // 兜底：一次性 JSON 响应
            match serde_json::from_str::<Value>(&raw) {
                Ok(v) => {
                    if let Some(err) = v.get("error").filter(|e| !e.is_null()) {
                        let _ = tx.send(ChatEvent::Error(fmt_error_obj(err)));
                        repaint();
                        return;
                    }
                    if let Some(u) = v.get("usage").filter(|u| !u.is_null()) {
                        usage = Some(parse_usage(u));
                    }
                    let msg = &v["choices"][0]["message"];
                    let content = msg["content"].as_str().unwrap_or("").to_string();
                    let reasoning = msg["reasoning_content"]
                        .as_str()
                        .unwrap_or("")
                        .to_string();
                    if !content.is_empty() || !reasoning.is_empty() {
                        let _ = tx.send(ChatEvent::Delta { content, reasoning });
                    } else {
                        let _ = tx.send(ChatEvent::Error("Response contained no displayable text".into()));
                        repaint();
                        return;
                    }
                }
                Err(e) => {
                    let _ = tx.send(ChatEvent::Error(format!("响应解析失败：{e}")));
                    repaint();
                    return;
                }
            }
        } else if !saw_output {
            let _ = tx.send(ChatEvent::Error("上游返回了空流".to_string()));
            repaint();
            return;
        }

        let _ = tx.send(ChatEvent::Done {
            usage,
            elapsed_ms: started.elapsed().as_millis() as u64,
        });
        repaint();
    });
}

fn parse_usage(u: &Value) -> Usage {
    Usage {
        prompt: u["prompt_tokens"].as_u64().unwrap_or(0),
        completion: u["completion_tokens"].as_u64().unwrap_or(0),
        total: u["total_tokens"].as_u64().unwrap_or(0),
    }
}

/// 把网关错误体翻成人话：`{"error":{"code":"model_not_allowed","message":"..."}}`
fn fmt_http_error(code: u16, body: &str) -> String {
    if let Ok(v) = serde_json::from_str::<Value>(body) {
        if let Some(err) = v.get("error").filter(|e| !e.is_null()) {
            return format!("HTTP {code} · {}", fmt_error_obj(err));
        }
    }
    let brief = body.chars().take(200).collect::<String>();
    if brief.is_empty() {
        format!("HTTP {code}")
    } else {
        format!("HTTP {code} · {brief}")
    }
}

fn fmt_error_obj(err: &Value) -> String {
    let code = err["code"].as_str().unwrap_or("");
    let msg = err["message"].as_str().unwrap_or("");
    let ty = err["type"].as_str().unwrap_or("");
    match (code.is_empty(), msg.is_empty()) {
        (true, true) => format!("{err}"),
        (true, false) => msg.to_string(),
        (false, true) => format!("{code}"),
        (false, false) => {
            if ty.is_empty() || ty == code {
                format!("{code}：{msg}")
            } else {
                format!("{code}（{ty}）：{msg}")
            }
        }
    }
}
