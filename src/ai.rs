//! 大模型：AI 对话、AI 命令、翻译
//!
//! 使用 OpenAI 兼容的 Chat Completions 接口（`{base_url}/chat/completions`，流式 SSE），
//! DeepSeek、通义千问、Kimi、智谱、豆包、硅基流动、OpenAI、Ollama / LM Studio 本地模型等都可以直接用。

use std::io::{BufRead, BufReader};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// 一个大模型配置
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct AiProvider {
    /// 显示名称，Tab 切换模型时显示
    pub name: String,
    /// 接口地址，到 /v1 为止，例如 https://api.deepseek.com/v1
    pub base_url: String,
    /// API Key：直接填 "sk-…"；或 "env:变量名" 读环境变量；或 "keychain:账户名" 读「钥匙串」；本地模型留空
    pub api_key: String,
    /// 模型名称，以服务商文档为准
    pub model: String,
    /// 采样温度，不填 = 服务商默认值
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f32>,
}

impl Default for AiProvider {
    fn default() -> Self {
        Self {
            name: String::new(),
            base_url: String::new(),
            api_key: String::new(),
            model: String::new(),
            temperature: None,
        }
    }
}

fn provider(name: &str, base_url: &str, model: &str) -> AiProvider {
    AiProvider {
        name: name.into(),
        base_url: base_url.into(),
        model: model.into(),
        ..Default::default()
    }
}

/// 默认的模型配置模板（填上 api_key 就能用；模型名称以各家文档为准）
pub fn default_providers() -> Vec<AiProvider> {
    vec![
        provider("DeepSeek", "https://api.deepseek.com/v1", "deepseek-chat"),
        provider("通义千问", "https://dashscope.aliyuncs.com/compatible-mode/v1", "qwen-plus"),
        provider("Kimi", "https://api.moonshot.cn/v1", "moonshot-v1-8k"),
        provider("智谱", "https://open.bigmodel.cn/api/paas/v4", "glm-4-flash"),
        provider("OpenAI", "https://api.openai.com/v1", "gpt-4o-mini"),
        provider("Ollama 本地", "http://localhost:11434/v1", "qwen2.5:7b"),
    ]
}

/// 「添加模型」菜单里的服务商模板（模型名称以服务商文档为准）
pub fn presets() -> Vec<AiProvider> {
    let mut v = default_providers();
    v.extend([
        provider("豆包（火山方舟）", "https://ark.cn-beijing.volces.com/api/v3", "填写推理接入点 ID 或模型名"),
        provider("硅基流动", "https://api.siliconflow.cn/v1", "deepseek-ai/DeepSeek-V3"),
        provider("OpenRouter", "https://openrouter.ai/api/v1", "openai/gpt-4o-mini"),
        provider("LM Studio 本地", "http://localhost:1234/v1", "local-model"),
        provider("自定义", "", ""),
    ]);
    v
}

/// 钥匙串账户名：由模型名称生成
pub fn keychain_account(name: &str) -> String {
    let s: String = name
        .trim()
        .chars()
        .map(|c| if c.is_alphanumeric() { c.to_ascii_lowercase() } else { '-' })
        .collect();
    let s = s.trim_matches('-').to_string();
    if s.is_empty() {
        "default".into()
    } else {
        s
    }
}

/// 把 API Key 存进「钥匙串」（服务名 raycast-cn），已存在则更新
pub fn store_in_keychain(account: &str, key: &str) -> Result<(), String> {
    if key.is_empty() {
        return Err("API Key 是空的".into());
    }
    let out = Command::new("security")
        .args(["add-generic-password", "-U", "-s", "raycast-cn", "-a", account, "-w", key])
        .output()
        .map_err(|e| format!("无法运行 security：{e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

/// AI 命令：处理剪贴板文本的预设提示词
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct AiCommand {
    pub name: String,
    /// 支持 {clipboard} {date} 等占位符（和文本片段一样）
    pub prompt: String,
    /// 使用的模型配置名称，留空 = 当前选中的模型
    #[serde(skip_serializing_if = "String::is_empty")]
    pub provider: String,
}

impl Default for AiCommand {
    fn default() -> Self {
        Self {
            name: String::new(),
            prompt: String::new(),
            provider: String::new(),
        }
    }
}

fn command(name: &str, prompt: &str) -> AiCommand {
    AiCommand {
        name: name.into(),
        prompt: prompt.into(),
        provider: String::new(),
    }
}

pub fn default_commands() -> Vec<AiCommand> {
    vec![
        command("润色文本", "请润色下面的文字，让它通顺、专业，保持原意和原来的语言，只输出润色后的结果：\n\n{clipboard}"),
        command("修正错别字和语法", "修正下面文字中的错别字、标点和语法错误，尽量少改动，只输出修改后的文字：\n\n{clipboard}"),
        command("总结要点", "用简体中文总结下面内容的要点，使用条目列表，最后用一句话概括：\n\n{clipboard}"),
        command("解释代码", "用简体中文解释下面这段代码的作用、关键逻辑和可能的问题：\n\n{clipboard}"),
        command("翻译成英文", "把下面的内容翻译成地道、自然的英文，只输出译文：\n\n{clipboard}"),
        command("帮我写回复", "根据下面这条消息，帮我写一条礼貌、简洁的中文回复，只输出回复内容：\n\n{clipboard}"),
    ]
}

fn is_local(url: &str) -> bool {
    ["://localhost", "://127.0.0.1", "://0.0.0.0", "://[::1]"]
        .iter()
        .any(|h| url.contains(h))
}

/// 检查配置是否完整（不读取环境变量 / 钥匙串，开销很小，可以在每次刷新列表时调用）
pub fn check(p: &AiProvider) -> Result<(), String> {
    if p.base_url.trim().is_empty() {
        return Err(format!("模型「{}」没有填写 base_url", p.name));
    }
    if p.model.trim().is_empty() {
        return Err(format!("模型「{}」没有填写 model", p.name));
    }
    if p.api_key.trim().is_empty() && !is_local(&p.base_url) {
        return Err(format!("模型「{}」还没有配置 API Key：在配置文件 ai_providers 里填写 api_key", p.name));
    }
    Ok(())
}

fn resolve_key(p: &AiProvider) -> Result<String, String> {
    let k = p.api_key.trim();
    if let Some(var) = k.strip_prefix("env:") {
        let var = var.trim();
        return std::env::var(var)
            .map(|v| v.trim().to_string())
            .map_err(|_| format!("环境变量 {var} 没有设置（从程序坞 / 登录项启动的应用读不到 ~/.zshrc 里的变量，建议改用 keychain:）"));
    }
    if let Some(account) = k.strip_prefix("keychain:") {
        let account = account.trim();
        let out = Command::new("security")
            .args(["find-generic-password", "-s", "raycast-cn", "-a", account, "-w"])
            .output()
            .map_err(|e| format!("无法读取钥匙串：{e}"))?;
        let key = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if !out.status.success() || key.is_empty() {
            return Err(format!(
                "钥匙串里没有找到 raycast-cn / {account}：在终端运行 security add-generic-password -s raycast-cn -a {account} -w 你的Key"
            ));
        }
        return Ok(key);
    }
    Ok(k.to_string())
}

fn endpoint(base: &str) -> String {
    let b = base.trim().trim_end_matches('/');
    if b.ends_with("/chat/completions") {
        b.to_string()
    } else {
        format!("{b}/chat/completions")
    }
}

fn short(s: &str) -> String {
    let t: String = s.trim().chars().take(200).collect();
    if t.is_empty() {
        "（空响应）".into()
    } else {
        t
    }
}

/// 从错误响应里取出错误信息
fn api_error(text: &str) -> String {
    if let Ok(v) = serde_json::from_str::<Value>(text) {
        let msg = v["error"]["message"]
            .as_str()
            .or_else(|| v["error"].as_str())
            .or_else(|| v["message"].as_str())
            .or_else(|| v["msg"].as_str());
        if let Some(m) = msg {
            return m.to_string();
        }
    }
    short(text)
}

fn status_hint(code: u16) -> &'static str {
    match code {
        400 => "请求参数有误（模型名称是否正确？）",
        401 | 403 => "API Key 无效、过期或没有权限",
        402 => "账户余额不足",
        404 => "接口地址或模型名称不对",
        429 => "请求太频繁或额度用完了",
        500..=599 => "服务商暂时出错，稍后再试",
        _ => "请求失败",
    }
}

#[derive(Clone)]
pub struct AskOptions {
    pub provider: AiProvider,
    pub system: String,
    /// HTTP 代理，例如 http://127.0.0.1:7890；留空 = 自动（环境变量 / 系统代理）；direct = 直连
    pub proxy: String,
    pub timeout: Duration,
}

/// 发送请求并逐段回调（正文, 思考过程）。被取消时提前返回 Ok
fn stream_chat(
    opts: &AskOptions,
    messages: &[(String, String)],
    cancel: &AtomicBool,
    mut on_delta: impl FnMut(&str, &str),
) -> Result<(), String> {
    let key = resolve_key(&opts.provider)?;

    // 本地模型不走代理
    let proxy = if is_local(&opts.provider.base_url) { "direct" } else { opts.proxy.as_str() };
    let agent = crate::net::agent(proxy, Some(opts.timeout), None)?;

    let msgs: Vec<Value> = messages
        .iter()
        .map(|(role, content)| json!({ "role": role, "content": content }))
        .collect();
    let mut body = json!({
        "model": opts.provider.model.trim(),
        "messages": msgs,
        "stream": true,
    });
    if let Some(t) = opts.provider.temperature {
        body["temperature"] = json!(t);
    }

    let mut req = agent
        .post(&endpoint(&opts.provider.base_url))
        .set("Content-Type", "application/json")
        .set("Accept", "text/event-stream");
    if !key.is_empty() {
        req = req.set("Authorization", &format!("Bearer {key}"));
    }

    let resp = match req.send_string(&body.to_string()) {
        Ok(r) => r,
        Err(ureq::Error::Status(code, r)) => {
            let text = r.into_string().unwrap_or_default();
            return Err(format!("{}（HTTP {code}）：{}", status_hint(code), api_error(&text)));
        }
        Err(e) => return Err(crate::net::explain(&e, proxy)),
    };

    let reader = BufReader::new(resp.into_reader());
    let mut raw = String::new();
    let mut got = false;
    for line in reader.lines() {
        if cancel.load(Ordering::SeqCst) {
            return Ok(());
        }
        let line = line.map_err(|e| format!("读取响应失败：{e}"))?;
        let line = line.trim();
        if line.is_empty() || line.starts_with(':') {
            continue;
        }
        if let Some(data) = line.strip_prefix("data:") {
            let data = data.trim();
            if data == "[DONE]" {
                break;
            }
            let Ok(v) = serde_json::from_str::<Value>(data) else { continue };
            if v.get("error").is_some() {
                return Err(api_error(data));
            }
            let delta = &v["choices"][0]["delta"];
            let content = delta["content"].as_str().unwrap_or("");
            // DeepSeek-R1 等推理模型的思考过程
            let reasoning = delta["reasoning_content"]
                .as_str()
                .or_else(|| delta["reasoning"].as_str())
                .unwrap_or("");
            if !content.is_empty() || !reasoning.is_empty() {
                got = true;
                on_delta(content, reasoning);
            }
        } else {
            raw.push_str(line);
            raw.push('\n');
        }
    }

    // 服务端没有按流式返回：按普通 JSON 解析
    if !got && !raw.trim().is_empty() {
        let v: Value = serde_json::from_str(&raw).map_err(|_| format!("无法解析响应：{}", short(&raw)))?;
        if v.get("error").is_some() {
            return Err(api_error(&raw));
        }
        let content = v["choices"][0]["message"]["content"].as_str().unwrap_or("");
        on_delta(content, "");
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq)]
pub enum Phase {
    Waiting,
    Streaming,
    Done,
    Stopped,
    Error(String),
}

#[derive(Clone, Debug)]
pub struct Turn {
    pub id: u64,
    /// 列表里显示的问题
    pub question: String,
    /// 实际发送给模型的内容
    pub prompt: String,
    pub answer: String,
    pub reasoning: String,
    pub phase: Phase,
    /// "DeepSeek · deepseek-chat"
    pub model: String,
    pub started: Instant,
    pub finished: Option<Instant>,
    /// 引用本地知识库时的检索设置（重新生成时会重新检索）
    pub kb: Option<crate::kb::KbSettings>,
    /// 检索到的资料
    pub sources: Vec<crate::kb::Source>,
    /// 检索情况，例如「检索 2680 个文件 · 引用 6 段 · 0.4 秒」；空 = 还在检索
    pub kb_note: String,
}

/// 一个对话（AI 对话和翻译各用一个）
pub struct AiSession {
    turns: Arc<Mutex<Vec<Turn>>>,
    version: Arc<AtomicU64>,
    cancel: Arc<AtomicBool>,
    next_id: u64,
}

const MAX_KEEP_TURNS: usize = 50;

impl AiSession {
    pub fn new() -> Self {
        Self {
            turns: Arc::new(Mutex::new(Vec::new())),
            version: Arc::new(AtomicU64::new(0)),
            cancel: Arc::new(AtomicBool::new(false)),
            next_id: 1,
        }
    }

    /// 每次有新内容或状态变化都会增加
    pub fn version(&self) -> u64 {
        self.version.load(Ordering::SeqCst)
    }

    pub fn turns(&self) -> Vec<Turn> {
        self.turns.lock().map(|t| t.clone()).unwrap_or_default()
    }

    pub fn last(&self) -> Option<Turn> {
        self.turns.lock().ok().and_then(|t| t.last().cloned())
    }

    fn bump(&self) {
        self.version.fetch_add(1, Ordering::SeqCst);
    }

    pub fn stop(&self) {
        self.cancel.store(true, Ordering::SeqCst);
        if let Ok(mut turns) = self.turns.lock() {
            for t in turns.iter_mut() {
                if matches!(t.phase, Phase::Waiting | Phase::Streaming) {
                    t.phase = Phase::Stopped;
                    t.finished = Some(Instant::now());
                }
            }
        }
        self.bump();
    }

    pub fn clear(&mut self) {
        self.stop();
        if let Ok(mut t) = self.turns.lock() {
            t.clear();
        }
        self.bump();
    }

    /// 提问。`history_turns` = 最多带上前几轮对话；`new_conversation` = 先清空对话
    pub fn ask(
        &mut self,
        opts: AskOptions,
        question: String,
        prompt: String,
        new_conversation: bool,
        history_turns: usize,
        ctx: &egui::Context,
    ) {
        self.start(opts, question, prompt, None, new_conversation, history_turns, ctx);
    }

    /// 先在本地知识库里检索，再把资料和问题一起发给模型
    pub fn ask_kb(
        &mut self,
        opts: AskOptions,
        question: String,
        kb: crate::kb::KbSettings,
        new_conversation: bool,
        history_turns: usize,
        ctx: &egui::Context,
    ) {
        self.start(opts, question.clone(), question, Some(kb), new_conversation, history_turns, ctx);
    }

    #[allow(clippy::too_many_arguments)]
    fn start(
        &mut self,
        opts: AskOptions,
        question: String,
        prompt: String,
        kb: Option<crate::kb::KbSettings>,
        new_conversation: bool,
        history_turns: usize,
        ctx: &egui::Context,
    ) {
        // 停止上一个还在生成的回答
        self.stop();
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = cancel.clone();

        let id = self.next_id;
        self.next_id += 1;
        let model = format!("{} · {}", opts.provider.name, opts.provider.model);

        let mut messages: Vec<(String, String)> = Vec::new();
        let system = if kb.is_some() {
            format!("{}\n\n{}", opts.system.trim(), crate::kb::SYSTEM_NOTE).trim().to_string()
        } else {
            opts.system.clone()
        };
        if !system.trim().is_empty() {
            messages.push(("system".into(), system));
        }
        // 上一个问题：追问很短时（「那第二步呢？」）和它一起检索
        let mut prev_question: Option<String> = None;
        if let Ok(mut turns) = self.turns.lock() {
            if new_conversation {
                turns.clear();
            }
            let history: Vec<&Turn> = turns
                .iter()
                .filter(|t| matches!(t.phase, Phase::Done | Phase::Stopped) && !t.answer.trim().is_empty())
                .collect();
            let skip = history.len().saturating_sub(history_turns);
            prev_question = history.last().map(|t| t.question.clone());
            for t in history.into_iter().skip(skip) {
                // 引用过知识库的轮次只带问题，不重复发送检索到的资料
                let user = if t.kb.is_some() { t.question.clone() } else { t.prompt.clone() };
                messages.push(("user".into(), user));
                messages.push(("assistant".into(), t.answer.clone()));
            }
            turns.push(Turn {
                id,
                question: question.clone(),
                prompt: prompt.clone(),
                answer: String::new(),
                reasoning: String::new(),
                phase: Phase::Waiting,
                model,
                started: Instant::now(),
                finished: None,
                kb: kb.clone(),
                sources: Vec::new(),
                kb_note: String::new(),
            });
            let n = turns.len();
            if n > MAX_KEEP_TURNS {
                turns.drain(..n - MAX_KEEP_TURNS);
            }
        }
        if kb.is_none() {
            messages.push(("user".into(), prompt));
        }
        self.bump();

        let turns = self.turns.clone();
        let version = self.version.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let update = |f: &mut dyn FnMut(&mut Turn)| {
                if let Ok(mut list) = turns.lock() {
                    if let Some(t) = list.iter_mut().find(|t| t.id == id) {
                        // 已经停止 / 结束的回答不再修改
                        if matches!(t.phase, Phase::Waiting | Phase::Streaming) {
                            f(t);
                        }
                    }
                }
                version.fetch_add(1, Ordering::SeqCst);
                ctx.request_repaint();
            };

            let mut messages = messages;
            if let Some(settings) = kb {
                let short = question.chars().count() < 12;
                let query = match prev_question {
                    Some(prev) if short => format!("{prev} {question}"),
                    _ => question.clone(),
                };
                match crate::kb::search(&settings, &query) {
                    Ok(r) => {
                        let full = crate::kb::build_prompt(&question, &r.sources);
                        let mut note = if r.sources.is_empty() {
                            format!("知识库里没有找到相关内容（检索了 {} 个文件）", r.files_total)
                        } else {
                            format!(
                                "知识库：检索 {} 个文件 · {} 个相关 · 引用 {} 段 · {:.1} 秒",
                                r.files_total,
                                r.files_hit,
                                r.sources.len(),
                                r.elapsed.as_secs_f32()
                            )
                        };
                        if let Some(n) = &r.note {
                            note.push_str(&format!(" · {n}"));
                        }
                        update(&mut |t: &mut Turn| {
                            t.sources = r.sources.clone();
                            t.kb_note = note.clone();
                            t.prompt = full.clone();
                        });
                        messages.push(("user".into(), full));
                    }
                    Err(e) => {
                        update(&mut |t: &mut Turn| {
                            t.finished = Some(Instant::now());
                            t.phase = Phase::Error(format!("知识库检索失败：{e}"));
                        });
                        return;
                    }
                }
                if cancel.load(Ordering::SeqCst) {
                    update(&mut |t: &mut Turn| {
                        t.finished = Some(Instant::now());
                        t.phase = Phase::Stopped;
                    });
                    return;
                }
            }

            let result = stream_chat(&opts, &messages, &cancel, |content, reasoning| {
                update(&mut |t: &mut Turn| {
                    if !content.is_empty() {
                        t.phase = Phase::Streaming;
                    }
                    t.answer.push_str(content);
                    t.reasoning.push_str(reasoning);
                });
            });

            let stopped = cancel.load(Ordering::SeqCst);
            update(&mut |t: &mut Turn| {
                t.finished = Some(Instant::now());
                t.phase = match &result {
                    _ if stopped => Phase::Stopped,
                    Ok(()) => Phase::Done,
                    Err(e) => Phase::Error(e.clone()),
                };
            });
        });
    }

    /// 重新生成最后一轮
    pub fn retry(&mut self, opts: AskOptions, history_turns: usize, ctx: &egui::Context) {
        self.stop();
        let last = self.turns.lock().ok().and_then(|mut t| t.pop());
        if let Some(t) = last {
            match t.kb {
                Some(kb) => self.ask_kb(opts, t.question, kb, false, history_turns, ctx),
                None => self.ask(opts, t.question, t.prompt, false, history_turns, ctx),
            }
        }
    }
}

/// 按显示宽度折行（中文按 2 个宽度计），英文尽量在空格处断开
pub fn wrap(text: &str, width: usize) -> Vec<String> {
    let width = width.max(10);
    let mut out = Vec::new();
    for para in text.split('\n') {
        let para = para.trim_end_matches('\r');
        if para.is_empty() {
            out.push(String::new());
            continue;
        }
        let mut line = String::new();
        let mut w = 0usize;
        for c in para.chars() {
            let (s, cw): (String, usize) = if c == '\t' {
                ("    ".into(), 4)
            } else if c.is_ascii() {
                (c.to_string(), 1)
            } else {
                (c.to_string(), 2)
            };
            if w + cw > width && !line.is_empty() {
                let mut carry = String::new();
                if c != ' ' {
                    if let Some(pos) = line.rfind(' ') {
                        let tail = &line[pos + 1..];
                        if pos > 0 && tail.is_ascii() && tail.len() < 24 {
                            carry = tail.to_string();
                            line.truncate(pos);
                        }
                    }
                }
                out.push(std::mem::take(&mut line));
                w = carry.len();
                line = carry;
                if c == ' ' {
                    continue;
                }
            }
            line.push_str(&s);
            w += cw;
        }
        out.push(line);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrapping() {
        assert_eq!(wrap("abc", 10), vec!["abc"]);
        // 宽度最小是 10（中文按 2 个宽度算，一行 5 个字）
        assert_eq!(wrap("一二三四五六七八九十", 10), vec!["一二三四五", "六七八九十"]);
        assert_eq!(wrap("一二三四五六", 6), vec!["一二三四五", "六"]);
        assert_eq!(wrap("hello world foo", 12), vec!["hello world", "foo"]);
        assert_eq!(wrap("a\n\nb", 10), vec!["a", "", "b"]);
    }

    #[test]
    fn endpoints() {
        assert_eq!(endpoint("https://api.deepseek.com/v1/"), "https://api.deepseek.com/v1/chat/completions");
        assert_eq!(endpoint("http://x/v1/chat/completions"), "http://x/v1/chat/completions");
    }

    #[test]
    fn errors() {
        assert_eq!(api_error(r#"{"error":{"message":"bad key"}}"#), "bad key");
        assert_eq!(api_error(r#"{"message":"oops"}"#), "oops");
        assert_eq!(api_error("plain"), "plain");
    }

    #[test]
    fn checks() {
        let mut p = provider("X", "https://a/v1", "m");
        assert!(check(&p).is_err());
        p.api_key = "sk-1".into();
        assert!(check(&p).is_ok());
        assert!(check(&provider("O", "http://localhost:11434/v1", "q")).is_ok());
    }
}
