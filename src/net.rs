//! 网络请求：统一创建 HTTP 客户端，自动使用代理
//!
//! 代理的优先级：
//! 1. 设置里填的代理（设置 → AI 模型 →「HTTP 代理」），填 `direct` 或 `直连` = 不用代理
//! 2. 环境变量 HTTPS_PROXY / ALL_PROXY / HTTP_PROXY
//! 3. macOS 系统代理（系统设置 → 网络 → 代理，Clash、Surge 等「设置为系统代理」时就是这里）
//!
//! 不支持 PAC 自动代理配置文件；用 PAC 的话请在设置里手动填代理地址。

use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// 系统代理设置的缓存时间（切换代理后最多这么久生效）
const SYSTEM_PROXY_TTL: Duration = Duration::from_secs(30);

static SYSTEM_PROXY: Mutex<Option<(Instant, Option<String>)>> = Mutex::new(None);

fn is_direct(s: &str) -> bool {
    matches!(s.trim().to_lowercase().as_str(), "direct" | "none" | "no" | "off" | "直连" | "不用代理")
}

/// 规范成 ureq 认识的格式：http://host:port 或 socks5://host:port
fn normalize(p: &str) -> String {
    let p = p.trim().trim_end_matches('/');
    if let Some(rest) = p.strip_prefix("https://") {
        // 系统里的「HTTPS 代理」其实也是 HTTP CONNECT 代理
        format!("http://{rest}")
    } else if p.starts_with("socks5h://") {
        p.replacen("socks5h://", "socks5://", 1)
    } else if p.contains("://") {
        p.to_string()
    } else {
        format!("http://{p}")
    }
}

/// 解析 `scutil --proxy` 的输出
fn parse_scutil(out: &str) -> Option<String> {
    let get = |key: &str| -> Option<String> {
        out.lines().find_map(|l| {
            let (k, v) = l.split_once(" : ")?;
            (k.trim() == key).then(|| v.trim().to_string())
        })
    };
    let enabled = |key: &str| get(key).as_deref() == Some("1");
    for (flag, host, port, scheme) in [
        ("HTTPSEnable", "HTTPSProxy", "HTTPSPort", "http"),
        ("HTTPEnable", "HTTPProxy", "HTTPPort", "http"),
        ("SOCKSEnable", "SOCKSProxy", "SOCKSPort", "socks5"),
    ] {
        if !enabled(flag) {
            continue;
        }
        let Some(h) = get(host).filter(|h| !h.is_empty()) else { continue };
        let p = get(port).unwrap_or_default();
        return Some(if p.is_empty() { format!("{scheme}://{h}") } else { format!("{scheme}://{h}:{p}") });
    }
    None
}

/// macOS 系统代理（缓存 30 秒）
pub fn system_proxy() -> Option<String> {
    let mut g = SYSTEM_PROXY.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((t, v)) = g.as_ref() {
        if t.elapsed() < SYSTEM_PROXY_TTL {
            return v.clone();
        }
    }
    let v = Command::new("scutil")
        .arg("--proxy")
        .output()
        .ok()
        .and_then(|o| parse_scutil(&String::from_utf8_lossy(&o.stdout)));
    *g = Some((Instant::now(), v.clone()));
    v
}

/// 实际要用的代理；None = 直连
pub fn effective_proxy(configured: &str) -> Option<String> {
    let c = configured.trim();
    if is_direct(c) {
        return None;
    }
    if !c.is_empty() {
        return Some(normalize(c));
    }
    for k in ["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy", "HTTP_PROXY", "http_proxy"] {
        if let Ok(v) = std::env::var(k) {
            if !v.trim().is_empty() {
                return Some(normalize(&v));
            }
        }
    }
    system_proxy().map(|p| normalize(&p))
}

/// 说明当前用的是哪种网络方式（用于提示）
pub fn describe(configured: &str) -> String {
    match effective_proxy(configured) {
        Some(p) if !configured.trim().is_empty() => format!("代理 {p}（设置里填的）"),
        Some(p) => format!("代理 {p}（系统 / 环境变量）"),
        None => "直连".to_string(),
    }
}

/// 创建 HTTP 客户端。`read` = 读取超时（流式响应用），`total` = 整个请求的超时
pub fn agent(configured_proxy: &str, read: Option<Duration>, total: Option<Duration>) -> Result<ureq::Agent, String> {
    let mut b = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(10))
        .user_agent("RayCN/0.1");
    if let Some(r) = read {
        b = b.timeout_read(r);
    }
    if let Some(t) = total {
        b = b.timeout(t);
    }
    if let Some(p) = effective_proxy(configured_proxy) {
        let proxy = ureq::Proxy::new(&p).map_err(|e| format!("代理地址无效（{p}）：{e}"))?;
        b = b.proxy(proxy);
    }
    Ok(b.build())
}

/// 把 ureq 的网络错误翻译成中文，附上原始错误
pub fn explain(e: &ureq::Error, configured_proxy: &str) -> String {
    match e {
        ureq::Error::Status(code, _) => format!("服务器返回 HTTP {code}"),
        ureq::Error::Transport(t) => {
            use ureq::ErrorKind::*;
            let via = describe(configured_proxy);
            let reason = match t.kind() {
                Dns => "域名解析失败（网络不通，或者这个网站在当前网络下访问不了）",
                ConnectionFailed => "连接失败（网络不通、被墙或者代理没开）",
                TooManyRedirects => "重定向次数太多",
                BadStatus | BadHeader => "服务器返回的数据格式不对",
                Io => "网络中断或超时",
                InvalidProxyUrl => "代理地址格式不对",
                ProxyConnect => "连接代理失败（代理软件没开，或者端口不对）",
                ProxyUnauthorized => "代理需要用户名密码",
                InvalidUrl | UnknownScheme => "网址格式不对",
                _ => "网络错误",
            };
            format!("{reason} · {via} · {t}")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scutil_output() {
        let out = "<dictionary> {\n  ExceptionsList : <array> {\n    0 : localhost\n  }\n  HTTPEnable : 1\n  HTTPPort : 7890\n  HTTPProxy : 127.0.0.1\n  HTTPSEnable : 1\n  HTTPSPort : 7891\n  HTTPSProxy : 127.0.0.1\n  SOCKSEnable : 0\n}\n";
        assert_eq!(parse_scutil(out), Some("http://127.0.0.1:7891".into()));
        let socks = "<dictionary> {\n  SOCKSEnable : 1\n  SOCKSPort : 1080\n  SOCKSProxy : 127.0.0.1\n}\n";
        assert_eq!(parse_scutil(socks), Some("socks5://127.0.0.1:1080".into()));
        assert_eq!(parse_scutil("<dictionary> {\n  HTTPEnable : 0\n}\n"), None);
    }

    #[test]
    fn normalizing() {
        assert_eq!(normalize("127.0.0.1:7890"), "http://127.0.0.1:7890");
        assert_eq!(normalize("https://127.0.0.1:7890/"), "http://127.0.0.1:7890");
        assert_eq!(normalize("socks5h://h:1"), "socks5://h:1");
        assert!(effective_proxy("直连").is_none());
        assert_eq!(effective_proxy("10.0.0.1:8080"), Some("http://10.0.0.1:8080".into()));
    }
}
