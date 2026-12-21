//! 换算：单位、汇率、时区、日期、进制、百分比 / 折扣
//!
//! 例子：
//! - 单位：`10 km to mi`、`37.5 c`、`5 斤`、`3 GB in MB`、`100 平方米是多少亩`
//! - 汇率：`100 美元`、`100 usd to cny`、`$100`、`1000 日元是多少人民币`、`1.5万 港币 to 美元`
//! - 时区：`东京时间`、`time in london`、`下午3点 纽约 转 北京`、`3pm tokyo in beijing`、`世界时间`
//! - 日期：`100 天后`、`3 周前`、`in 30 days`、`距离 2027-01-01`、`12月25日是星期几`
//! - 进制：`0xff`、`255 to hex`、`0b1010`
//! - 百分比：`15% of 200`、`200 + 15%`、`300 打 8 折`

use std::collections::HashMap;
use std::fs;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use chrono::{DateTime, Datelike, FixedOffset, Local, Months, NaiveDate, NaiveTime, TimeZone, Utc};
use chrono_tz::Tz;
use eframe::egui;
use serde::{Deserialize, Serialize};

use crate::config::data_dir;
use crate::net;

const WEEKDAYS: [&str; 7] = ["星期一", "星期二", "星期三", "星期四", "星期五", "星期六", "星期日"];

fn weekday<D: Datelike>(d: &D) -> &'static str {
    WEEKDAYS[d.weekday().num_days_from_monday() as usize]
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConvKind {
    Unit,
    Currency,
    Time,
    Date,
    Number,
    Info,
}

impl ConvKind {
    pub fn badge(self) -> &'static str {
        match self {
            ConvKind::Unit => "换",
            ConvKind::Currency => "汇",
            ConvKind::Time => "时",
            ConvKind::Date => "日",
            ConvKind::Number => "数",
            ConvKind::Info => "…",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Conv {
    pub kind: ConvKind,
    pub title: String,
    pub subtitle: String,
    /// 回车复制的内容；空 = 不可复制（提示信息）
    pub copy: String,
}

fn conv(kind: ConvKind, title: String, subtitle: String, copy: String) -> Conv {
    Conv {
        kind,
        title,
        subtitle,
        copy,
    }
}

// ───────────────────────── 数字 ─────────────────────────

/// 换算结果的数字格式：大数保留 2 位小数，小数保留更多有效位
pub fn fmt_num(v: f64) -> String {
    if !v.is_finite() {
        return v.to_string();
    }
    if v == 0.0 {
        return "0".into();
    }
    let a = v.abs();
    if !(1e-6..1e15).contains(&a) {
        return format!("{v:.4e}");
    }
    let decimals = if a >= 1000.0 {
        2
    } else if a >= 1.0 {
        4
    } else {
        8
    };
    let s = format!("{v:.decimals$}");
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        s
    }
}

fn fmt_money(v: f64) -> String {
    if v.abs() >= 1.0 || v == 0.0 {
        format!("{v:.2}")
    } else {
        let s = format!("{v:.4}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

/// 千位分隔（只用于显示，复制的内容不带逗号）
fn group(s: &str) -> String {
    let (sign, rest) = match s.strip_prefix('-') {
        Some(r) => ("-", r),
        None => ("", s),
    };
    let (int, frac) = match rest.split_once('.') {
        Some((a, b)) => (a, Some(b)),
        None => (rest, None),
    };
    if int.len() <= 4 || !int.chars().all(|c| c.is_ascii_digit()) {
        return s.to_string();
    }
    let mut out = String::new();
    for (i, c) in int.chars().enumerate() {
        if i > 0 && (int.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    match frac {
        Some(f) => format!("{sign}{out}.{f}"),
        None => format!("{sign}{out}"),
    }
}

/// 数字或简单算式
fn value(s: &str) -> Option<f64> {
    let t: String = s.trim().chars().filter(|c| *c != ',' && *c != '，').collect();
    if t.is_empty() {
        return None;
    }
    t.parse::<f64>()
        .ok()
        .or_else(|| crate::calc::eval_if_expr(&t))
        .filter(|v| v.is_finite())
}

/// 读取开头的数字（支持千位逗号、万 / 亿），返回 (数值, 剩余部分)
fn take_number(s: &str) -> Option<(f64, &str)> {
    let s = s.trim_start();
    let mut num = String::new();
    let mut end = 0;
    let mut seen_digit = false;
    let mut seen_dot = false;
    for (i, c) in s.char_indices() {
        let ok = if c.is_ascii_digit() {
            seen_digit = true;
            num.push(c);
            true
        } else if (c == '-' || c == '+') && i == 0 {
            num.push(c);
            true
        } else if c == '.' && seen_digit && !seen_dot {
            seen_dot = true;
            num.push(c);
            true
        } else {
            c == ',' && seen_digit && !seen_dot
        };
        if !ok {
            break;
        }
        end = i + c.len_utf8();
    }
    if !seen_digit {
        return None;
    }
    let mut v: f64 = num.trim_end_matches('.').parse().ok()?;
    let mut rest = &s[end..];
    let t = rest.trim_start();
    if let Some(r) = t.strip_prefix('万') {
        v *= 1e4;
        rest = r;
    } else if let Some(r) = t.strip_prefix('亿') {
        v *= 1e8;
        rest = r;
    }
    Some((v, rest))
}

/// 去掉目标单位前后的「多少」「?」等
fn clean_target(s: &str) -> &str {
    let mut t = s.trim();
    loop {
        let before = t;
        for p in ["多少", "几"] {
            if let Some(r) = t.strip_prefix(p) {
                t = r.trim_start();
            }
        }
        for p in ["多少", "?", "？", "=", "＝"] {
            if let Some(r) = t.strip_suffix(p) {
                t = r.trim_end();
            }
        }
        if t == before {
            return t;
        }
    }
}

fn strip_connector(s: &str) -> &str {
    let t = s.trim();
    for p in ["to ", "in ", "into ", "->", "→", "=", "等于", "换成", "转成", "转为", "转换成", "转", "是"] {
        if let Some(r) = t.strip_prefix(p) {
            return clean_target(r);
        }
    }
    clean_target(t)
}

const CONNECTORS: &[&str] = &[
    " to ", " in ", " into ", " as ", "->", "→", "=", "＝", "等于多少", "等于", "换算成", "换算为", "转换成", "转换为",
    "换成", "转成", "转为", "兑换成", "兑换", "折合", "是多少", "转", "换", "兑", "合", "是",
];

/// "km to mi" / "美元是多少人民币" / "usd cny" -> (来源单位, 目标单位)
fn split_units(rest: &str) -> (String, Option<String>) {
    let lower = format!(" {} ", clean_target(rest).to_lowercase());
    let mut best: Option<(usize, usize)> = None;
    for c in CONNECTORS {
        let mut from = 0;
        while let Some(p) = lower[from..].find(c) {
            let pos = from + p;
            if !lower[..pos].trim().is_empty() {
                let better = match best {
                    None => true,
                    Some((bp, bl)) => pos < bp || (pos == bp && c.len() > bl),
                };
                if better {
                    best = Some((pos, c.len()));
                }
                break;
            }
            from = pos + c.len();
        }
    }
    match best {
        Some((pos, len)) => {
            let a = lower[..pos].trim().to_string();
            let b = clean_target(&lower[pos + len..]).to_string();
            (a, Some(b).filter(|s| !s.is_empty()))
        }
        None => {
            let t = lower.trim();
            match t.split_once(char::is_whitespace) {
                Some((a, b)) => (a.to_string(), Some(clean_target(b).to_string()).filter(|s| !s.is_empty())),
                None => (t.to_string(), None),
            }
        }
    }
}

// ───────────────────────── 单位 ─────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cat {
    Length,
    Mass,
    Area,
    Volume,
    Data,
    Time,
    Speed,
    Temp,
}

struct UnitDef {
    names: &'static [&'static str],
    cat: Cat,
    /// 换算到基准单位的系数（温度：0 = 摄氏，1 = 华氏，2 = 开尔文）
    factor: f64,
    label: &'static str,
}

const fn u(names: &'static [&'static str], cat: Cat, factor: f64, label: &'static str) -> UnitDef {
    UnitDef {
        names,
        cat,
        factor,
        label,
    }
}

const UNITS: &[UnitDef] = &[
    // 长度（米）
    u(&["nm", "纳米"], Cat::Length, 1e-9, "纳米"),
    u(&["um", "μm", "微米"], Cat::Length, 1e-6, "微米"),
    u(&["mm", "毫米"], Cat::Length, 0.001, "毫米"),
    u(&["cm", "厘米"], Cat::Length, 0.01, "厘米"),
    u(&["dm", "分米"], Cat::Length, 0.1, "分米"),
    u(&["m", "米", "meter", "meters", "metre"], Cat::Length, 1.0, "米"),
    u(&["km", "公里", "千米", "kilometer", "kilometers"], Cat::Length, 1000.0, "公里"),
    u(&["in", "inch", "inches", "英寸", "\""], Cat::Length, 0.0254, "英寸"),
    u(&["ft", "foot", "feet", "英尺", "'"], Cat::Length, 0.3048, "英尺"),
    u(&["yd", "yard", "yards", "码"], Cat::Length, 0.9144, "码"),
    u(&["mi", "mile", "miles", "英里"], Cat::Length, 1609.344, "英里"),
    u(&["nmi", "海里"], Cat::Length, 1852.0, "海里"),
    u(&["寸", "市寸"], Cat::Length, 1.0 / 30.0, "寸"),
    u(&["尺", "市尺"], Cat::Length, 1.0 / 3.0, "尺"),
    u(&["丈"], Cat::Length, 10.0 / 3.0, "丈"),
    u(&["里", "市里"], Cat::Length, 500.0, "里"),
    // 质量（千克）
    u(&["mg", "毫克"], Cat::Mass, 1e-6, "毫克"),
    u(&["g", "克", "gram", "grams"], Cat::Mass, 0.001, "克"),
    u(&["kg", "千克", "公斤", "kilogram", "kilograms"], Cat::Mass, 1.0, "千克"),
    u(&["t", "吨", "ton", "tons", "tonne"], Cat::Mass, 1000.0, "吨"),
    u(&["lb", "lbs", "pound", "pounds", "磅"], Cat::Mass, 0.453_592_37, "磅"),
    u(&["oz", "ounce", "ounces", "盎司"], Cat::Mass, 0.028_349_523_125, "盎司"),
    u(&["斤", "市斤"], Cat::Mass, 0.5, "斤"),
    u(&["两"], Cat::Mass, 0.05, "两"),
    u(&["ct", "carat", "克拉"], Cat::Mass, 0.0002, "克拉"),
    // 面积（平方米）
    u(&["cm2", "平方厘米"], Cat::Area, 1e-4, "平方厘米"),
    u(&["m2", "平方米", "平米", "sqm"], Cat::Area, 1.0, "平方米"),
    u(&["km2", "平方公里", "平方千米"], Cat::Area, 1e6, "平方公里"),
    u(&["ha", "公顷", "hectare", "hectares"], Cat::Area, 1e4, "公顷"),
    u(&["亩"], Cat::Area, 10000.0 / 15.0, "亩"),
    u(&["acre", "acres", "英亩"], Cat::Area, 4046.856_422_4, "英亩"),
    u(&["ft2", "sqft", "平方英尺"], Cat::Area, 0.092_903_04, "平方英尺"),
    u(&["mi2", "平方英里"], Cat::Area, 2_589_988.110_336, "平方英里"),
    // 体积（升）
    u(&["ml", "毫升"], Cat::Volume, 0.001, "毫升"),
    u(&["l", "升", "公升", "liter", "liters", "litre"], Cat::Volume, 1.0, "升"),
    u(&["m3", "立方米", "方"], Cat::Volume, 1000.0, "立方米"),
    u(&["cm3", "cc", "立方厘米"], Cat::Volume, 0.001, "立方厘米"),
    u(&["gal", "gallon", "gallons", "加仑"], Cat::Volume, 3.785_411_784, "加仑"),
    u(&["qt", "quart", "夸脱"], Cat::Volume, 0.946_352_946, "夸脱"),
    u(&["pt", "pint", "pints", "品脱"], Cat::Volume, 0.473_176_473, "品脱"),
    u(&["cup", "cups", "杯"], Cat::Volume, 0.236_588_236_5, "杯"),
    u(&["floz", "液量盎司"], Cat::Volume, 0.029_573_529_562_5, "液量盎司"),
    u(&["tbsp", "汤匙"], Cat::Volume, 0.014_786_764_78, "汤匙"),
    u(&["tsp", "茶匙"], Cat::Volume, 0.004_928_921_59, "茶匙"),
    // 数据（字节，按 1024 换算）
    u(&["bit", "bits", "比特", "位"], Cat::Data, 0.125, "比特"),
    u(&["b", "byte", "bytes", "字节"], Cat::Data, 1.0, "字节"),
    u(&["kb", "kib", "k"], Cat::Data, 1024.0, "KB"),
    u(&["mb", "mib", "兆"], Cat::Data, 1_048_576.0, "MB"),
    u(&["gb", "gib"], Cat::Data, 1_073_741_824.0, "GB"),
    u(&["tb", "tib"], Cat::Data, 1_099_511_627_776.0, "TB"),
    u(&["pb", "pib"], Cat::Data, 1_125_899_906_842_624.0, "PB"),
    // 时间（秒）
    u(&["ms", "毫秒"], Cat::Time, 0.001, "毫秒"),
    u(&["s", "sec", "secs", "second", "seconds", "秒"], Cat::Time, 1.0, "秒"),
    u(&["min", "mins", "minute", "minutes", "分钟"], Cat::Time, 60.0, "分钟"),
    u(&["h", "hr", "hrs", "hour", "hours", "小时", "钟头"], Cat::Time, 3600.0, "小时"),
    u(&["d", "day", "days", "天", "日"], Cat::Time, 86400.0, "天"),
    u(&["wk", "week", "weeks", "周", "星期"], Cat::Time, 604_800.0, "周"),
    u(&["mo", "month", "months", "个月", "月"], Cat::Time, 2_629_746.0, "个月"),
    u(&["yr", "year", "years", "年"], Cat::Time, 31_556_952.0, "年"),
    // 速度（米 / 秒）
    u(&["m/s", "mps", "米每秒", "米/秒"], Cat::Speed, 1.0, "米/秒"),
    u(&["km/h", "kmh", "kph", "公里每小时", "千米每小时", "公里/小时"], Cat::Speed, 1.0 / 3.6, "公里/小时"),
    u(&["mph", "英里每小时", "英里/小时"], Cat::Speed, 0.447_04, "英里/小时"),
    u(&["kn", "knot", "knots", "节"], Cat::Speed, 1852.0 / 3600.0, "节"),
    // 温度
    u(&["c", "°c", "℃", "摄氏度", "摄氏", "celsius"], Cat::Temp, 0.0, "摄氏度"),
    u(&["f", "°f", "℉", "华氏度", "华氏", "fahrenheit"], Cat::Temp, 1.0, "华氏度"),
    u(&["kelvin", "开尔文", "开氏度"], Cat::Temp, 2.0, "开尔文"),
];

/// 只写来源单位时，换算成哪些单位
fn defaults(cat: Cat) -> &'static [&'static str] {
    match cat {
        Cat::Length => &["m", "km", "cm", "ft", "in", "mi"],
        Cat::Mass => &["kg", "g", "斤", "lb", "oz"],
        Cat::Area => &["m2", "亩", "ha", "ft2", "acre"],
        Cat::Volume => &["l", "ml", "gal", "cup"],
        Cat::Data => &["kb", "mb", "gb", "tb"],
        Cat::Time => &["s", "min", "h", "d"],
        Cat::Speed => &["km/h", "m/s", "mph", "kn"],
        Cat::Temp => &["c", "f", "kelvin"],
    }
}

fn unit_index() -> &'static HashMap<String, usize> {
    static IDX: OnceLock<HashMap<String, usize>> = OnceLock::new();
    IDX.get_or_init(|| {
        let mut m = HashMap::new();
        for (i, u) in UNITS.iter().enumerate() {
            for n in u.names {
                m.insert(n.to_lowercase(), i);
            }
        }
        m
    })
}

fn find_unit(s: &str) -> Option<&'static UnitDef> {
    let k = s.trim().to_lowercase().replace('²', "2").replace('³', "3");
    unit_index().get(&k).map(|i| &UNITS[*i])
}

fn convert_unit(v: f64, a: &UnitDef, b: &UnitDef) -> f64 {
    if a.cat == Cat::Temp {
        let c = match a.factor as i32 {
            0 => v,
            1 => (v - 32.0) * 5.0 / 9.0,
            _ => v - 273.15,
        };
        match b.factor as i32 {
            0 => c,
            1 => c * 9.0 / 5.0 + 32.0,
            _ => c + 273.15,
        }
    } else {
        v * a.factor / b.factor
    }
}

fn unit_conv(q: &str) -> Vec<Conv> {
    let Some((v, rest)) = take_number(q) else { return Vec::new() };
    let (from, to) = split_units(rest);
    if from.is_empty() {
        return Vec::new();
    }
    let Some(fu) = find_unit(&from) else { return Vec::new() };
    let targets: Vec<&UnitDef> = match &to {
        Some(t) => match find_unit(t) {
            Some(tu) if tu.cat == fu.cat => vec![tu],
            _ => return Vec::new(),
        },
        None => {
            // 单个英文字母的单位（m、g、s、c…）必须写目标单位，避免搜「3d」之类时误触发
            if from.chars().count() < 2 && from.is_ascii() {
                return Vec::new();
            }
            defaults(fu.cat)
                .iter()
                .filter_map(|n| find_unit(n))
                .filter(|u| u.label != fu.label)
                .take(4)
                .collect()
        }
    };
    targets
        .into_iter()
        .map(|tu| {
            let r = convert_unit(v, fu, tu);
            conv(
                ConvKind::Unit,
                format!("{} {} = {} {}", group(&fmt_num(v)), fu.label, group(&fmt_num(r)), tu.label),
                "单位换算 · 回车复制结果".into(),
                fmt_num(r),
            )
        })
        .collect()
}

// ───────────────────────── 汇率 ─────────────────────────

const CURRENCIES: &[(&str, &[&str], &str)] = &[
    ("CNY", &["cny", "rmb", "人民币", "元", "块", "块钱", "¥", "￥"], "人民币"),
    ("USD", &["usd", "美元", "美金", "刀", "$", "us$", "dollar", "dollars"], "美元"),
    ("EUR", &["eur", "欧元", "€", "euro", "euros"], "欧元"),
    ("JPY", &["jpy", "日元", "日币", "円", "yen"], "日元"),
    ("GBP", &["gbp", "英镑", "£"], "英镑"),
    ("HKD", &["hkd", "港币", "港元", "港纸"], "港币"),
    ("TWD", &["twd", "台币", "新台币"], "新台币"),
    ("MOP", &["mop", "澳门元", "澳门币"], "澳门元"),
    ("KRW", &["krw", "韩元", "韩币"], "韩元"),
    ("SGD", &["sgd", "新加坡元", "新币"], "新加坡元"),
    ("AUD", &["aud", "澳元", "澳币"], "澳元"),
    ("CAD", &["cad", "加元", "加币"], "加元"),
    ("NZD", &["nzd", "新西兰元", "纽币"], "新西兰元"),
    ("CHF", &["chf", "瑞士法郎", "法郎"], "瑞士法郎"),
    ("RUB", &["rub", "卢布"], "卢布"),
    ("THB", &["thb", "泰铢"], "泰铢"),
    ("VND", &["vnd", "越南盾"], "越南盾"),
    ("INR", &["inr", "印度卢比", "卢比"], "印度卢比"),
    ("MYR", &["myr", "林吉特", "马币"], "林吉特"),
    ("PHP", &["php", "菲律宾比索"], "菲律宾比索"),
    ("IDR", &["idr", "印尼盾"], "印尼盾"),
    ("AED", &["aed", "迪拉姆"], "迪拉姆"),
    ("SAR", &["sar", "里亚尔"], "沙特里亚尔"),
    ("TRY", &["try", "里拉"], "土耳其里拉"),
    ("BRL", &["brl", "雷亚尔"], "巴西雷亚尔"),
    ("MXN", &["mxn", "墨西哥比索"], "墨西哥比索"),
    ("SEK", &["sek", "瑞典克朗"], "瑞典克朗"),
    ("NOK", &["nok", "挪威克朗"], "挪威克朗"),
    ("DKK", &["dkk", "丹麦克朗"], "丹麦克朗"),
    ("ZAR", &["zar", "兰特"], "南非兰特"),
];

fn currency_alias() -> &'static HashMap<String, usize> {
    static IDX: OnceLock<HashMap<String, usize>> = OnceLock::new();
    IDX.get_or_init(|| {
        let mut m = HashMap::new();
        for (i, (_, names, _)) in CURRENCIES.iter().enumerate() {
            for n in *names {
                m.insert(n.to_lowercase(), i);
            }
        }
        m
    })
}

pub fn currency_label(code: &str) -> String {
    CURRENCIES
        .iter()
        .find(|(c, _, _)| *c == code)
        .map(|(_, _, l)| l.to_string())
        .unwrap_or_else(|| code.to_string())
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Rates {
    /// 数据源的更新时间（Unix 秒）
    updated: i64,
    /// 本机获取的时间
    fetched: u64,
    /// 1 USD = x 该货币
    rates: HashMap<String, f64>,
    /// 数据来源
    #[serde(default)]
    source: String,
}

const RATES_TTL: u64 = 12 * 3600;
const RETRY_AFTER: u64 = 60;

fn rates_path() -> std::path::PathBuf {
    data_dir().join("rates.json")
}

/// 汇率数据源（按顺序尝试，前一个访问不了就用下一个）
const SOURCES: &[(&str, &str)] = &[
    ("open.er-api.com", "https://open.er-api.com/v6/latest/USD"),
    ("jsDelivr", "https://cdn.jsdelivr.net/npm/@fawazahmed0/currency-api@latest/v1/currencies/usd.json"),
    ("currency-api", "https://latest.currency-api.pages.dev/v1/currencies/usd.json"),
    ("frankfurter.app", "https://api.frankfurter.app/latest?from=USD"),
];

fn date_to_unix(d: &str) -> i64 {
    NaiveDate::parse_from_str(d.trim(), "%Y-%m-%d")
        .ok()
        .and_then(|d| d.and_hms_opt(0, 0, 0))
        .map(|dt| dt.and_utc().timestamp())
        .unwrap_or(0)
}

/// 解析各个数据源的格式，统一成「1 USD = x 该货币」
fn parse_rates(source: &str, v: &serde_json::Value) -> Result<(i64, HashMap<String, f64>), String> {
    let (updated, obj) = match source {
        "open.er-api.com" => {
            if v["result"].as_str() != Some("success") {
                return Err(format!("接口返回错误：{}", v["error-type"].as_str().unwrap_or("未知")));
            }
            (v["time_last_update_unix"].as_i64().unwrap_or(0), v["rates"].as_object())
        }
        "frankfurter.app" => (date_to_unix(v["date"].as_str().unwrap_or("")), v["rates"].as_object()),
        // jsDelivr / currency-api：{"date": "...", "usd": {"cny": 6.6, ...}}，代码是小写，还包含加密货币
        _ => (date_to_unix(v["date"].as_str().unwrap_or("")), v["usd"].as_object()),
    };
    let mut rates = HashMap::new();
    for (k, x) in obj.ok_or("数据格式不对")? {
        if k.len() != 3 || !k.chars().all(|c| c.is_ascii_alphabetic()) {
            continue;
        }
        if let Some(f) = x.as_f64().filter(|f| *f > 0.0) {
            rates.insert(k.to_uppercase(), f);
        }
    }
    rates.insert("USD".into(), 1.0);
    if rates.len() < 10 {
        return Err("数据为空".into());
    }
    Ok((updated, rates))
}

fn fetch_rates(proxy: &str) -> Result<Rates, String> {
    let agent = net::agent(proxy, None, Some(Duration::from_secs(8)))?;
    let mut errors: Vec<String> = Vec::new();
    for (name, url) in SOURCES {
        let result = agent
            .get(url)
            .call()
            .map_err(|e| net::explain(&e, proxy))
            .and_then(|r| r.into_string().map_err(|e| format!("读取失败：{e}")))
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).map_err(|_| "数据格式不对".to_string()))
            .and_then(|v| parse_rates(name, &v));
        match result {
            Ok((updated, rates)) => {
                return Ok(Rates {
                    updated,
                    fetched: now_secs(),
                    rates,
                    source: name.to_string(),
                })
            }
            Err(e) => errors.push(format!("{name}：{e}")),
        }
    }
    Err(errors.join("；"))
}

pub struct Converter {
    rates: Arc<Mutex<Option<Rates>>>,
    fetching: Arc<AtomicBool>,
    error: Arc<Mutex<Option<String>>>,
    last_attempt: Arc<Mutex<u64>>,
    version: Arc<AtomicU64>,
    default_currency: String,
    proxy: String,
}

impl Converter {
    pub fn new(default_currency: &str, proxy: &str) -> Self {
        let cached: Option<Rates> = fs::read_to_string(rates_path())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok());
        Self {
            rates: Arc::new(Mutex::new(cached)),
            fetching: Arc::new(AtomicBool::new(false)),
            error: Arc::new(Mutex::new(None)),
            last_attempt: Arc::new(Mutex::new(0)),
            version: Arc::new(AtomicU64::new(0)),
            default_currency: normalize_code(default_currency),
            proxy: proxy.to_string(),
        }
    }

    pub fn set_options(&mut self, default_currency: &str, proxy: &str) {
        self.default_currency = normalize_code(default_currency);
        self.proxy = proxy.to_string();
    }

    /// 汇率加载完成后会增加，用于刷新界面
    pub fn version(&self) -> u64 {
        self.version.load(Ordering::SeqCst)
    }

    /// 汇率缺失或过期时在后台获取（失败后 1 分钟内不重试）
    fn ensure_rates(&self, ctx: &egui::Context) {
        let stale = self
            .rates
            .lock()
            .map(|r| r.as_ref().map_or(true, |r| now_secs().saturating_sub(r.fetched) > RATES_TTL))
            .unwrap_or(true);
        if !stale {
            return;
        }
        {
            let Ok(mut last) = self.last_attempt.lock() else { return };
            if now_secs().saturating_sub(*last) < RETRY_AFTER {
                return;
            }
            if self.fetching.swap(true, Ordering::SeqCst) {
                return;
            }
            *last = now_secs();
        }
        let rates = self.rates.clone();
        let fetching = self.fetching.clone();
        let error = self.error.clone();
        let version = self.version.clone();
        let proxy = self.proxy.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            match fetch_rates(&proxy) {
                Ok(r) => {
                    if let Ok(text) = serde_json::to_string(&r) {
                        let _ = fs::create_dir_all(data_dir());
                        let _ = fs::write(rates_path(), text);
                    }
                    if let Ok(mut g) = rates.lock() {
                        *g = Some(r);
                    }
                    if let Ok(mut e) = error.lock() {
                        *e = None;
                    }
                }
                Err(e) => {
                    if let Ok(mut g) = error.lock() {
                        *g = Some(e);
                    }
                }
            }
            fetching.store(false, Ordering::SeqCst);
            version.fetch_add(1, Ordering::SeqCst);
            ctx.request_repaint();
        });
    }

    fn currency_code(&self, s: &str, rates: Option<&Rates>) -> Option<String> {
        let k = s.trim().to_lowercase();
        if k.is_empty() {
            return None;
        }
        if let Some(i) = currency_alias().get(&k) {
            return Some(CURRENCIES[*i].0.to_string());
        }
        let up = k.to_uppercase();
        if up.len() == 3 && up.chars().all(|c| c.is_ascii_alphabetic()) && rates.is_some_and(|r| r.rates.contains_key(&up)) {
            return Some(up);
        }
        None
    }

    fn currency_conv(&self, q: &str, ctx: &egui::Context) -> Vec<Conv> {
        let t = q.trim();
        // 开头的货币符号：$100、¥100、€100、£100
        let mut sym: Option<&str> = None;
        let mut body = t;
        for (s, code) in [("us$", "USD"), ("$", "USD"), ("¥", "CNY"), ("￥", "CNY"), ("€", "EUR"), ("£", "GBP")] {
            if let Some(r) = t.strip_prefix(s) {
                sym = Some(code);
                body = r;
                break;
            }
        }
        let Some((v, rest)) = take_number(body) else { return Vec::new() };
        let rates_guard = self.rates.lock().ok();
        let rates = rates_guard.as_ref().and_then(|g| g.as_ref());

        let (from, to) = match sym {
            Some(code) => (code.to_string(), Some(strip_connector(rest).to_string()).filter(|s| !s.is_empty())),
            None => {
                let (a, b) = split_units(rest);
                match self.currency_code(&a, rates) {
                    Some(code) => (code, b),
                    None => return Vec::new(),
                }
            }
        };
        let targets: Vec<String> = match &to {
            Some(t) => match self.currency_code(t, rates) {
                Some(c) => vec![c],
                None => return Vec::new(),
            },
            None => {
                let d = self.default_currency.clone();
                if from != d {
                    let mut list = vec![d];
                    if from != "USD" && list[0] != "USD" {
                        list.push("USD".into());
                    }
                    list
                } else {
                    ["USD", "EUR", "JPY", "HKD", "CNY"]
                        .iter()
                        .filter(|c| **c != from)
                        .take(4)
                        .map(|c| c.to_string())
                        .collect()
                }
            }
        };

        let Some(r) = rates else {
            drop(rates_guard);
            self.ensure_rates(ctx);
            let err = self.error.lock().ok().and_then(|e| e.clone());
            return match err {
                Some(e) if !self.fetching.load(Ordering::SeqCst) => vec![conv(
                    ConvKind::Info,
                    "获取汇率失败（回车复制完整错误）· 1 分钟后自动重试".into(),
                    format!("{} · {e}", net::describe(&self.proxy)),
                    format!("获取汇率失败\n网络：{}\n{}", net::describe(&self.proxy), e.replace("；", "\n")),
                )],
                _ => vec![conv(
                    ConvKind::Info,
                    "正在获取汇率…".into(),
                    format!("{} · 依次尝试 {} 个数据源", net::describe(&self.proxy), SOURCES.len()),
                    String::new(),
                )],
            };
        };
        let updated = Local
            .timestamp_opt(r.updated, 0)
            .single()
            .map(|d| d.format("%m-%d %H:%M").to_string())
            .unwrap_or_else(|| "未知".into());
        let mut out = Vec::new();
        for code in targets {
            let (Some(rf), Some(rt)) = (r.rates.get(&from), r.rates.get(&code)) else { continue };
            let result = v / rf * rt;
            let one = rt / rf;
            out.push(conv(
                ConvKind::Currency,
                format!(
                    "{} {} = {} {}",
                    group(&fmt_money(v)),
                    currency_label(&from),
                    group(&fmt_money(result)),
                    currency_label(&code)
                ),
                format!("1 {from} = {} {code} · {} 更新于 {updated} · 回车复制结果", fmt_num(one), r.source),
                fmt_money(result),
            ));
        }
        let stale = now_secs().saturating_sub(r.fetched) > RATES_TTL;
        drop(rates_guard);
        if stale {
            self.ensure_rates(ctx);
        }
        out
    }

    /// 换算入口：返回空 = 不是换算
    pub fn convert(&self, q: &str, ctx: &egui::Context) -> Vec<Conv> {
        let q = q.trim();
        if q.is_empty() {
            return Vec::new();
        }
        let today = Local::now().date_naive();
        let r = base_conv(q);
        if !r.is_empty() {
            return r;
        }
        let r = percent_conv(q);
        if !r.is_empty() {
            return r;
        }
        let r = date_conv(q, today);
        if !r.is_empty() {
            return r;
        }
        let r = time_conv(q);
        if !r.is_empty() {
            return r;
        }
        let r = unit_conv(q);
        if !r.is_empty() {
            return r;
        }
        self.currency_conv(q, ctx)
    }
}

fn normalize_code(s: &str) -> String {
    let t = s.trim();
    if t.is_empty() {
        return "CNY".into();
    }
    currency_alias()
        .get(&t.to_lowercase())
        .map(|i| CURRENCIES[*i].0.to_string())
        .unwrap_or_else(|| t.to_uppercase())
}

// ───────────────────────── 时区 ─────────────────────────

const CITIES: &[(&[&str], &str, &str)] = &[
    (&["北京", "beijing", "上海", "shanghai", "深圳", "shenzhen", "广州", "guangzhou", "杭州", "成都", "中国", "china"], "Asia/Shanghai", "北京"),
    (&["香港", "hong kong", "hongkong", "hk"], "Asia/Hong_Kong", "香港"),
    (&["台北", "taipei", "台湾", "taiwan"], "Asia/Taipei", "台北"),
    (&["东京", "tokyo", "大阪", "osaka", "日本", "japan", "jst"], "Asia/Tokyo", "东京"),
    (&["首尔", "seoul", "韩国", "korea", "kst"], "Asia/Seoul", "首尔"),
    (&["新加坡", "singapore"], "Asia/Singapore", "新加坡"),
    (&["吉隆坡", "kuala lumpur", "马来西亚"], "Asia/Kuala_Lumpur", "吉隆坡"),
    (&["曼谷", "bangkok", "泰国"], "Asia/Bangkok", "曼谷"),
    (&["胡志明", "河内", "hanoi", "越南"], "Asia/Ho_Chi_Minh", "胡志明市"),
    (&["雅加达", "jakarta", "印尼"], "Asia/Jakarta", "雅加达"),
    (&["新德里", "孟买", "印度", "delhi", "new delhi", "mumbai", "india"], "Asia/Kolkata", "新德里"),
    (&["迪拜", "dubai", "阿联酋"], "Asia/Dubai", "迪拜"),
    (&["莫斯科", "moscow", "俄罗斯"], "Europe/Moscow", "莫斯科"),
    (&["伊斯坦布尔", "istanbul", "土耳其"], "Europe/Istanbul", "伊斯坦布尔"),
    (&["伦敦", "london", "英国", "uk"], "Europe/London", "伦敦"),
    (&["巴黎", "paris", "法国"], "Europe/Paris", "巴黎"),
    (&["柏林", "berlin", "德国", "法兰克福", "frankfurt"], "Europe/Berlin", "柏林"),
    (&["阿姆斯特丹", "amsterdam", "荷兰"], "Europe/Amsterdam", "阿姆斯特丹"),
    (&["罗马", "rome", "米兰", "milan", "意大利"], "Europe/Rome", "罗马"),
    (&["马德里", "madrid", "西班牙"], "Europe/Madrid", "马德里"),
    (&["苏黎世", "zurich", "瑞士"], "Europe/Zurich", "苏黎世"),
    (&["纽约", "new york", "newyork", "nyc", "华盛顿", "washington", "波士顿", "boston", "美东", "est", "edt"], "America/New_York", "纽约"),
    (&["芝加哥", "chicago", "美中"], "America/Chicago", "芝加哥"),
    (&["丹佛", "denver"], "America/Denver", "丹佛"),
    (&["洛杉矶", "los angeles", "旧金山", "san francisco", "西雅图", "seattle", "硅谷", "美西", "pst", "pdt"], "America/Los_Angeles", "洛杉矶"),
    (&["多伦多", "toronto", "加拿大"], "America/Toronto", "多伦多"),
    (&["温哥华", "vancouver"], "America/Vancouver", "温哥华"),
    (&["墨西哥城", "mexico city"], "America/Mexico_City", "墨西哥城"),
    (&["圣保罗", "sao paulo", "巴西"], "America/Sao_Paulo", "圣保罗"),
    (&["悉尼", "sydney", "澳大利亚", "澳洲"], "Australia/Sydney", "悉尼"),
    (&["墨尔本", "melbourne"], "Australia/Melbourne", "墨尔本"),
    (&["奥克兰", "auckland", "新西兰"], "Pacific/Auckland", "奥克兰"),
    (&["开罗", "cairo", "埃及"], "Africa/Cairo", "开罗"),
    (&["utc", "gmt", "世界标准时间", "格林尼治"], "UTC", "UTC"),
];

const WORLD_CLOCK: &[(&str, &str)] = &[
    ("Asia/Shanghai", "北京"),
    ("Asia/Tokyo", "东京"),
    ("Asia/Singapore", "新加坡"),
    ("Asia/Dubai", "迪拜"),
    ("Europe/Moscow", "莫斯科"),
    ("Europe/London", "伦敦"),
    ("Europe/Paris", "巴黎"),
    ("America/New_York", "纽约"),
    ("America/Los_Angeles", "洛杉矶"),
    ("Australia/Sydney", "悉尼"),
];

struct CityHit {
    start: usize,
    end: usize,
    tz: Tz,
    name: String,
}

fn city_aliases() -> &'static [(String, Tz, String)] {
    static A: OnceLock<Vec<(String, Tz, String)>> = OnceLock::new();
    A.get_or_init(|| {
        let mut v = Vec::new();
        for (aliases, tz, display) in CITIES {
            let Ok(tz) = tz.parse::<Tz>() else { continue };
            for a in *aliases {
                // 中文城市名显示输入的名字（「上海 15:00」），英文显示中文名
                let name = if a.is_ascii() { display.to_string() } else { a.to_string() };
                v.push((a.to_lowercase(), tz, name));
            }
        }
        v.sort_by_key(|(a, _, _)| std::cmp::Reverse(a.len()));
        v
    })
}

fn find_cities(lower: &str) -> Vec<CityHit> {
    let mut hits: Vec<CityHit> = Vec::new();
    for (alias, tz, name) in city_aliases() {
        let mut from = 0;
        while let Some(p) = lower[from..].find(alias.as_str()) {
            let s = from + p;
            let e = s + alias.len();
            from = e;
            if alias.is_ascii() {
                let before_ok = lower[..s].chars().last().map_or(true, |c| !c.is_ascii_alphanumeric());
                let after_ok = lower[e..].chars().next().map_or(true, |c| !c.is_ascii_alphanumeric());
                if !(before_ok && after_ok) {
                    continue;
                }
            }
            if hits.iter().any(|h| s < h.end && h.start < e) {
                continue;
            }
            hits.push(CityHit {
                start: s,
                end: e,
                tz: *tz,
                name: name.clone(),
            });
        }
    }
    hits.sort_by_key(|h| h.start);
    hits
}

fn read_digits(chars: &[(usize, char)], start: usize, max: usize) -> (u32, usize) {
    let mut v = 0u32;
    let mut i = start;
    while i < chars.len() && i - start < max && chars[i].1.is_ascii_digit() {
        v = v * 10 + chars[i].1.to_digit(10).unwrap_or(0);
        i += 1;
    }
    (v, i)
}

/// 找出时间：15:00、3pm、3:30 pm、15点、15点30、下午3点、晚上8点半。返回 (开始, 结束, 时间)
fn parse_time_expr(q: &str) -> Option<(usize, usize, NaiveTime)> {
    let chars: Vec<(usize, char)> = q.char_indices().collect();
    let n = chars.len();
    let mut i = 0;
    while i < n {
        let c = chars[i].1;
        let prev_blocks = i > 0 && {
            let p = chars[i - 1].1;
            p.is_ascii_digit() || matches!(p, ':' | '.' | '-' | '/' | '：')
        };
        if !c.is_ascii_digit() || prev_blocks {
            i += 1;
            continue;
        }
        let (mut h, j) = read_digits(&chars, i, 2);
        if j < n && chars[j].1.is_ascii_digit() {
            i = j + 1;
            continue;
        }
        let mut m = 0u32;
        let mut k = j;
        let mut marked = false;
        if k < n && matches!(chars[k].1, ':' | '：') {
            let (mm, kk) = read_digits(&chars, k + 1, 2);
            if kk - (k + 1) != 2 {
                i = j;
                continue;
            }
            m = mm;
            k = kk;
            marked = true;
        } else if k < n && matches!(chars[k].1, '点' | '时' | '時') {
            k += 1;
            marked = true;
            if k < n && chars[k].1 == '半' {
                m = 30;
                k += 1;
            } else {
                let (mm, kk) = read_digits(&chars, k, 2);
                if kk > k {
                    m = mm;
                    k = kk;
                    if k < n && chars[k].1 == '分' {
                        k += 1;
                    }
                }
            }
        }
        // am / pm
        let mut pm: Option<bool> = None;
        let mut s = k;
        while s < n && chars[s].1 == ' ' {
            s += 1;
        }
        let rest: String = chars[s..].iter().map(|c| c.1).take(4).collect();
        for (pat, is_pm) in [("p.m.", true), ("a.m.", false), ("pm", true), ("am", false)] {
            if rest.starts_with(pat) {
                let after = s + pat.chars().count();
                if after >= n || !chars[after].1.is_ascii_alphabetic() {
                    pm = Some(is_pm);
                    k = after;
                    marked = true;
                }
                break;
            }
        }
        if !marked {
            i = j;
            continue;
        }
        // 中文的上午 / 下午
        let bi = chars[i].0;
        let mut start = bi;
        let bt = q[..bi].trim_end();
        for (pat, kind) in [
            ("上午", 0),
            ("早上", 0),
            ("早晨", 0),
            ("凌晨", 0),
            ("下午", 1),
            ("晚上", 1),
            ("傍晚", 1),
            ("夜里", 1),
            ("中午", 2),
        ] {
            if bt.ends_with(pat) {
                start = bt.len() - pat.len();
                if pm.is_none() {
                    pm = Some(match kind {
                        0 => false,
                        1 => true,
                        _ => h <= 3 || h == 12,
                    });
                }
                break;
            }
        }
        match pm {
            Some(true) if h < 12 => h += 12,
            Some(false) if h == 12 => h = 0,
            _ => {}
        }
        if h > 23 || m > 59 {
            i = j;
            continue;
        }
        let end = if k < n { chars[k].0 } else { q.len() };
        return Some((start, end, NaiveTime::from_hms_opt(h, m, 0)?));
    }
    None
}

#[derive(Clone)]
enum Zone {
    Local,
    Named(Tz, String),
}

impl Zone {
    fn of(c: &CityHit) -> Self {
        Zone::Named(c.tz, c.name.clone())
    }

    fn name(&self) -> String {
        match self {
            Zone::Local => "本地".into(),
            Zone::Named(_, n) => n.clone(),
        }
    }

    fn now(&self) -> DateTime<FixedOffset> {
        match self {
            Zone::Local => Local::now().fixed_offset(),
            Zone::Named(tz, _) => Utc::now().with_timezone(tz).fixed_offset(),
        }
    }

    fn at(&self, date: NaiveDate, t: NaiveTime) -> Option<DateTime<FixedOffset>> {
        let ndt = date.and_time(t);
        match self {
            Zone::Local => Local.from_local_datetime(&ndt).earliest().map(|d| d.fixed_offset()),
            Zone::Named(tz, _) => tz.from_local_datetime(&ndt).earliest().map(|d| d.fixed_offset()),
        }
    }

    fn convert(&self, dt: &DateTime<FixedOffset>) -> DateTime<FixedOffset> {
        match self {
            Zone::Local => dt.with_timezone(&Local).fixed_offset(),
            Zone::Named(tz, _) => dt.with_timezone(tz).fixed_offset(),
        }
    }
}

fn utc_label(secs: i32) -> String {
    let sign = if secs < 0 { '-' } else { '+' };
    let a = secs.abs();
    let (h, m) = (a / 3600, (a % 3600) / 60);
    if m == 0 {
        format!("UTC{sign}{h}")
    } else {
        format!("UTC{sign}{h}:{m:02}")
    }
}

fn hours_text(diff_secs: i32) -> String {
    let h = diff_secs as f64 / 3600.0;
    if h.fract() == 0.0 {
        format!("{}", h.abs() as i64)
    } else {
        format!("{:.1}", h.abs())
    }
}

fn now_item(tz: Tz, name: &str, local: &DateTime<FixedOffset>) -> Conv {
    let dt = Utc::now().with_timezone(&tz).fixed_offset();
    let diff = dt.offset().local_minus_utc() - local.offset().local_minus_utc();
    let rel = match diff {
        0 => "与本地相同".to_string(),
        d if d > 0 => format!("比本地快 {} 小时", hours_text(d)),
        d => format!("比本地慢 {} 小时", hours_text(d)),
    };
    conv(
        ConvKind::Time,
        format!("{name} {}  {}", dt.format("%H:%M"), weekday(&dt)),
        format!("{} · {} · {rel} · 回车复制", dt.format("%m月%d日"), utc_label(dt.offset().local_minus_utc())),
        dt.format("%Y-%m-%d %H:%M").to_string(),
    )
}

fn convert_item(src: &Zone, dst: &Zone, t: NaiveTime) -> Option<Conv> {
    let today = src.now().date_naive();
    let s = src.at(today, t)?;
    let d = dst.convert(&s);
    let day = match (d.date_naive() - s.date_naive()).num_days() {
        0 => String::new(),
        1 => "（第二天）".into(),
        -1 => "（前一天）".into(),
        n => format!("（{n:+} 天）"),
    };
    let diff = d.offset().local_minus_utc() - s.offset().local_minus_utc();
    let diff_text = if diff == 0 {
        "没有时差".to_string()
    } else {
        format!("时差 {} 小时", hours_text(diff))
    };
    Some(conv(
        ConvKind::Time,
        format!("{} {} = {} {}{day}", src.name(), s.format("%H:%M"), dst.name(), d.format("%H:%M")),
        format!(
            "{} {} {} → {} {} {} · {diff_text} · 回车复制",
            src.name(),
            s.format("%m月%d日"),
            weekday(&s),
            dst.name(),
            d.format("%m月%d日"),
            weekday(&d)
        ),
        d.format("%Y-%m-%d %H:%M").to_string(),
    ))
}

fn time_conv(q: &str) -> Vec<Conv> {
    let lower = q.trim().to_lowercase();
    let local = Local::now().fixed_offset();
    if ["世界时间", "世界时钟", "world clock", "时区", "world time"].contains(&lower.as_str()) {
        return WORLD_CLOCK
            .iter()
            .filter_map(|(tz, name)| tz.parse::<Tz>().ok().map(|t| now_item(t, name, &local)))
            .collect();
    }
    let cities = find_cities(&lower);
    if cities.is_empty() {
        return Vec::new();
    }
    let texp = parse_time_expr(&lower);
    let keyword = ["时间", "几点", "time", "现在", "now", "时区", "clock"].iter().any(|k| lower.contains(k));
    if texp.is_none() && !keyword {
        return Vec::new();
    }
    match texp {
        None => cities.iter().take(3).map(|c| now_item(c.tz, &c.name, &local)).collect(),
        Some((ts, _, t)) => {
            let (src, dst) = if cities.len() >= 2 {
                (Zone::of(&cities[0]), Zone::of(&cities[1]))
            } else {
                let c = &cities[0];
                let before = format!(" {} ", &lower[..c.start]);
                let conn = c.start > ts
                    && [" to ", " in ", "->", "→", "=", "转", "换成", "是", "等于", "在"]
                        .iter()
                        .any(|k| before.contains(k));
                if conn {
                    (Zone::Local, Zone::of(c))
                } else {
                    (Zone::of(c), Zone::Local)
                }
            };
            convert_item(&src, &dst, t).into_iter().collect()
        }
    }
}

// ───────────────────────── 日期 ─────────────────────────

fn relative_date(lower: &str, today: NaiveDate) -> Option<Conv> {
    let (s, in_prefix) = match lower.strip_prefix("in ") {
        Some(r) => (r, true),
        None => (lower, false),
    };
    let (n, rest) = take_number(s)?;
    if n < 0.0 || n.fract() != 0.0 || n > 100_000.0 {
        return None;
    }
    let n = n as i64;
    let rest = rest.trim();
    const UNITS: [(&str, char); 15] = [
        ("个月", 'm'),
        ("months", 'm'),
        ("month", 'm'),
        ("天", 'd'),
        ("日", 'd'),
        ("days", 'd'),
        ("day", 'd'),
        ("周", 'w'),
        ("星期", 'w'),
        ("weeks", 'w'),
        ("week", 'w'),
        ("年", 'y'),
        ("years", 'y'),
        ("year", 'y'),
        ("月", 'm'),
    ];
    let (unit, after) = UNITS.iter().find_map(|(p, u)| rest.strip_prefix(p).map(|a| (*u, a.trim())))?;
    let sign: i64 = if in_prefix && after.is_empty() {
        1
    } else if ["后", "以后", "之后", "later", "from now", "after"].contains(&after) {
        1
    } else if ["前", "以前", "之前", "ago", "before"].contains(&after) {
        -1
    } else {
        return None;
    };
    let date = match unit {
        'd' => today.checked_add_signed(chrono::Duration::days(sign * n))?,
        'w' => today.checked_add_signed(chrono::Duration::days(sign * n * 7))?,
        _ => {
            let months = if unit == 'y' { n * 12 } else { n };
            let m = Months::new(u32::try_from(months).ok()?);
            if sign > 0 {
                today.checked_add_months(m)?
            } else {
                today.checked_sub_months(m)?
            }
        }
    };
    let label = match unit {
        'd' => "天",
        'w' => "周",
        'y' => "年",
        _ => "个月",
    };
    let dir = if sign > 0 { "后" } else { "前" };
    Some(conv(
        ConvKind::Date,
        format!("{}  {}", date.format("%Y-%m-%d"), weekday(&date)),
        format!("今天起 {n} {label}{dir} · 回车复制日期"),
        date.format("%Y-%m-%d").to_string(),
    ))
}

/// 找出日期：2027-01-01、2027/1/1、2027年1月1日、12月25日（今年；`future` 时已过去就算明年）
fn parse_date_in(q: &str, today: NaiveDate, future: bool) -> Option<(NaiveDate, usize, usize)> {
    let chars: Vec<(usize, char)> = q.char_indices().collect();
    let n = chars.len();
    let byte = |i: usize| if i < n { chars[i].0 } else { q.len() };
    let mut i = 0;
    while i < n {
        if !chars[i].1.is_ascii_digit() || (i > 0 && chars[i - 1].1.is_ascii_digit()) {
            i += 1;
            continue;
        }
        let (a, j) = read_digits(&chars, i, 4);
        // 年-月-日
        if j - i == 4 && j < n && matches!(chars[j].1, '-' | '/' | '.' | '年') {
            let sep = chars[j].1;
            let (mo, k) = read_digits(&chars, j + 1, 2);
            let sep2 = if sep == '年' { '月' } else { sep };
            if k > j + 1 && k < n && chars[k].1 == sep2 {
                let (d, l) = read_digits(&chars, k + 1, 2);
                if l > k + 1 {
                    let mut end = l;
                    if end < n && matches!(chars[end].1, '日' | '号') {
                        end += 1;
                    }
                    if let Some(date) = NaiveDate::from_ymd_opt(a as i32, mo, d) {
                        return Some((date, byte(i), byte(end)));
                    }
                }
            }
        }
        // 月日
        if (1..=2).contains(&(j - i)) && j < n && chars[j].1 == '月' {
            let (d, k) = read_digits(&chars, j + 1, 2);
            if k > j + 1 {
                let mut end = k;
                if end < n && matches!(chars[end].1, '日' | '号') {
                    end += 1;
                }
                if let Some(mut date) = NaiveDate::from_ymd_opt(today.year(), a, d) {
                    if future && date < today {
                        date = NaiveDate::from_ymd_opt(today.year() + 1, a, d).unwrap_or(date);
                    }
                    return Some((date, byte(i), byte(end)));
                }
            }
        }
        i = j.max(i + 1);
    }
    None
}

fn date_conv(q: &str, today: NaiveDate) -> Vec<Conv> {
    let lower = q.trim().to_lowercase();
    if let Some(c) = relative_date(&lower, today) {
        return vec![c];
    }
    let keywords = ["距离", "距", "还有", "多少天", "几天", "until", "since", "星期几", "周几", "礼拜几", "weekday", "days"];
    let has_kw = keywords.iter().any(|k| lower.contains(k));
    let future = ["距离", "距", "还有", "until"].iter().any(|k| lower.contains(k));
    let Some((date, s, e)) = parse_date_in(&lower, today, future) else { return Vec::new() };
    let leftover = format!("{}{}", &lower[..s], &lower[e..]);
    if !has_kw && !leftover.trim().is_empty() {
        return Vec::new();
    }
    let diff = (date - today).num_days();
    let rel = match diff {
        0 => "就是今天".to_string(),
        d if d > 0 => format!("还有 {d} 天"),
        d => format!("已经过去 {} 天", -d),
    };
    let weeks = if diff.abs() >= 14 {
        format!("（约 {:.1} 周）", diff.abs() as f64 / 7.0)
    } else {
        String::new()
    };
    vec![conv(
        ConvKind::Date,
        format!("{}  {} · {rel}{weeks}", date.format("%Y-%m-%d"), weekday(&date)),
        "日期计算 · 回车复制天数".into(),
        diff.abs().to_string(),
    )]
}

// ───────────────────────── 进制 / 百分比 ─────────────────────────

fn radix_items(n: u128, skip: u32) -> Vec<Conv> {
    let mut out = Vec::new();
    for (radix, label, text) in [
        (10, "十进制", n.to_string()),
        (16, "十六进制", format!("0x{n:x}")),
        (2, "二进制", format!("0b{n:b}")),
        (8, "八进制", format!("0o{n:o}")),
    ] {
        if radix != skip {
            out.push(conv(ConvKind::Number, text.clone(), format!("{label} · 回车复制"), text));
        }
    }
    out
}

fn base_conv(q: &str) -> Vec<Conv> {
    let s: String = q.trim().to_lowercase().chars().filter(|c| *c != '_').collect();
    for (prefix, radix) in [("0x", 16), ("0b", 2), ("0o", 8)] {
        if let Some(body) = s.strip_prefix(prefix) {
            if let Ok(n) = u128::from_str_radix(body, radix) {
                return radix_items(n, radix);
            }
            return Vec::new();
        }
    }
    let Some((v, rest)) = take_number(&s) else { return Vec::new() };
    if v < 0.0 || v.fract() != 0.0 || v > 1e18 {
        return Vec::new();
    }
    let n = v as u128;
    let target = strip_connector(rest);
    let radix = match target {
        "hex" | "十六进制" | "16进制" => 16,
        "bin" | "binary" | "二进制" | "2进制" => 2,
        "oct" | "八进制" | "8进制" => 8,
        _ => return Vec::new(),
    };
    radix_items(n, 10).into_iter().filter(|c| match radix {
        16 => c.copy.starts_with("0x"),
        2 => c.copy.starts_with("0b"),
        _ => c.copy.starts_with("0o"),
    }).collect()
}

fn percent_conv(q: &str) -> Vec<Conv> {
    let s = q.trim().to_lowercase();
    let compact: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    let item = |title: String, r: f64| vec![conv(ConvKind::Number, format!("{title} = {}", group(&fmt_num(r))), "百分比 · 回车复制结果".into(), fmt_num(r))];

    // 15% of 200 / 15%的200
    for sep in ["%of", "%的"] {
        if let Some((a, b)) = compact.split_once(sep) {
            if let (Some(x), Some(y)) = (value(a), value(b)) {
                return item(format!("{}% × {}", fmt_num(x), fmt_num(y)), x / 100.0 * y);
            }
        }
    }
    if let Some(stripped) = compact.strip_suffix('%') {
        // 200 的 15%
        if let Some((a, b)) = stripped.rsplit_once('的') {
            if let (Some(y), Some(x)) = (value(a), value(b)) {
                return item(format!("{} × {}%", fmt_num(y), fmt_num(x)), y * x / 100.0);
            }
        }
        // 200 + 15% / 200 - 15%
        if let Some(pos) = stripped.rfind(|c| c == '+' || c == '-') {
            if pos > 0 {
                let op = &stripped[pos..pos + 1];
                if let (Some(y), Some(x)) = (value(&stripped[..pos]), value(&stripped[pos + 1..])) {
                    let r = if op == "+" { y * (1.0 + x / 100.0) } else { y * (1.0 - x / 100.0) };
                    return item(format!("{} {op} {}%", fmt_num(y), fmt_num(x)), r);
                }
            }
        }
    }
    // 300 打 8 折 / 300 8.5折
    if compact.ends_with('折') {
        let body = compact.trim_end_matches('折');
        let parts = if let Some((a, b)) = body.rsplit_once('打') {
            Some((a.to_string(), b.to_string()))
        } else {
            s.trim_end_matches('折')
                .trim()
                .rsplit_once(char::is_whitespace)
                .map(|(a, b)| (a.to_string(), b.to_string()))
        };
        if let Some((a, b)) = parts {
            if let (Some(y), Some(x)) = (value(&a), value(&b)) {
                if x > 0.0 && x <= 10.0 {
                    return item(format!("{} 打 {} 折", fmt_num(y), fmt_num(x)), y * x / 10.0);
                }
            }
        }
    }
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).unwrap()
    }

    #[test]
    fn units() {
        let r = unit_conv("10 km to mi");
        assert_eq!(r[0].copy, "6.2137");
        assert_eq!(unit_conv("100 c to f")[0].copy, "212");
        assert_eq!(unit_conv("5斤 kg")[0].copy, "2.5");
        assert_eq!(unit_conv("1 GB in MB")[0].copy, "1024");
        assert_eq!(unit_conv("10 in to cm")[0].copy, "25.4");
        assert_eq!(unit_conv("1公顷是多少亩")[0].copy, "15");
        assert!(!unit_conv("10km").is_empty());
        assert!(unit_conv("3d").is_empty());
        assert!(unit_conv("1password").is_empty());
    }

    #[test]
    fn splitting() {
        assert_eq!(split_units("美元等于多少人民币"), ("美元".into(), Some("人民币".into())));
        assert_eq!(split_units("usd cny"), ("usd".into(), Some("cny".into())));
        assert_eq!(split_units("km"), ("km".into(), None));
    }

    #[test]
    fn numbers() {
        assert_eq!(take_number("1,000 usd").map(|x| x.0), Some(1000.0));
        assert_eq!(take_number("1.5万日元").map(|x| x.0), Some(15000.0));
        assert_eq!(group("1234567.89"), "1,234,567.89");
        assert_eq!(fmt_num(1.0 / 3.0), "0.33333333");
    }

    #[test]
    fn times() {
        let t = |s: &str| parse_time_expr(s).map(|x| x.2.format("%H:%M").to_string());
        assert_eq!(t("下午3点 纽约"), Some("15:00".into()));
        assert_eq!(t("3pm tokyo"), Some("15:00".into()));
        assert_eq!(t("15:30 伦敦"), Some("15:30".into()));
        assert_eq!(t("晚上8点半"), Some("20:30".into()));
        assert_eq!(t("12am"), Some("00:00".into()));
        assert_eq!(t("2027-01-01"), None);
        assert_eq!(t("100 天后"), None);
        assert!(!time_conv("东京时间").is_empty());
        assert!(!time_conv("下午3点 纽约 转 北京").is_empty());
        assert!(time_conv("北京烤鸭").is_empty());
        assert_eq!(time_conv("世界时间").len(), WORLD_CLOCK.len());
    }

    #[test]
    fn dates() {
        let today = d(2026, 11, 28);
        assert_eq!(date_conv("100天后", today)[0].copy, "2027-03-08");
        assert_eq!(date_conv("3 weeks ago", today)[0].copy, "2026-11-07");
        assert_eq!(date_conv("1个月后", today)[0].copy, "2026-12-28");
        assert_eq!(date_conv("距离 2027-01-01", today)[0].copy, "34");
        assert_eq!(date_conv("2027年1月1日", today)[0].copy, "34");
        assert_eq!(date_conv("距离1月1日还有几天", today)[0].copy, "34");
        assert!(date_conv("2027 新年计划 1月1日", today).is_empty());
    }

    #[test]
    fn bases_and_percent() {
        assert_eq!(base_conv("0xff")[0].copy, "255");
        assert_eq!(base_conv("255 to hex")[0].copy, "0xff");
        assert_eq!(base_conv("10 二进制")[0].copy, "0b1010");
        assert_eq!(percent_conv("15% of 200")[0].copy, "30");
        assert_eq!(percent_conv("200 + 15%")[0].copy, "230");
        assert_eq!(percent_conv("300 打 8 折")[0].copy, "240");
        assert!(percent_conv("15%").is_empty());
    }

    #[test]
    fn rate_sources() {
        let er: serde_json::Value = serde_json::from_str(
            r#"{"result":"success","time_last_update_unix":100,"rates":{"USD":1,"CNY":6.6,"EUR":0.9,"JPY":159,"HKD":7.8,"GBP":0.76,"KRW":1334,"AUD":1.5,"CAD":1.4,"SGD":1.29}}"#,
        )
        .unwrap();
        let (t, r) = parse_rates("open.er-api.com", &er).unwrap();
        assert_eq!(t, 100);
        assert_eq!(r["CNY"], 6.6);
        let js: serde_json::Value = serde_json::from_str(
            r#"{"date":"2026-11-28","usd":{"cny":6.65,"btc":0.00001,"1inch":17.6,"eur":0.91,"jpy":159,"hkd":7.8,"gbp":0.76,"krw":1334,"aud":1.5,"cad":1.4,"sgd":1.29}}"#,
        )
        .unwrap();
        let (t, r) = parse_rates("jsDelivr", &js).unwrap();
        assert!(t > 0);
        assert_eq!(r["CNY"], 6.65);
        assert!(!r.contains_key("1INCH"));
        let fr: serde_json::Value = serde_json::from_str(
            r#"{"base":"USD","date":"2026-11-27","rates":{"CNY":6.65,"EUR":0.91,"JPY":159,"HKD":7.8,"GBP":0.76,"KRW":1334,"AUD":1.5,"CAD":1.4,"SGD":1.29}}"#,
        )
        .unwrap();
        let (_, r) = parse_rates("frankfurter.app", &fr).unwrap();
        assert_eq!(r["USD"], 1.0);
        assert!(parse_rates("open.er-api.com", &serde_json::json!({"result":"error","error-type":"x"})).is_err());
    }

    #[test]
    fn currency_codes() {
        let c = Converter::new("CNY", "");
        assert_eq!(c.currency_code("美元", None), Some("USD".into()));
        assert_eq!(c.currency_code("rmb", None), Some("CNY".into()));
        assert_eq!(normalize_code("人民币"), "CNY");
    }
}
