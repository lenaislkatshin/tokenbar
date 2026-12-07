use crate::collectors::common::home_dir;
use chrono::{DateTime, Datelike, Timelike, Weekday};
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

pub const APP_IDENTIFIER: &str = "com.tokenbar.desktop";
pub const PRICING_CHECKED_ON: &str = "2026-12-07";
pub const CLAUDE_HAIKU_LONG_CTX: u64 = 100_000;
/// xAI 长上下文阈值：单次请求提示 Token（含缓存读）达到该值时整次请求按长上下文单价计费
pub const GROK_LONG_CTX: u64 = 200_000;

/// 通用三项单价（美元 / 百万 token）：输入、缓存读、输出
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StandardRate {
    pub input: f64,
    pub cache_read: f64,
    pub output: f64,
}

impl StandardRate {
    fn approx_eq(&self, other: &Self) -> bool {
        approx(self.input, other.input)
            && approx(self.cache_read, other.cache_read)
            && approx(self.output, other.output)
    }
}

/// OpenAI / Codex 单价（美元 / 百万 token），超过 long_ctx（>0）触发输入/缓存 2x、输出 1.5x
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpenAiRate {
    pub input: f64,
    pub cache_read: f64,
    pub output: f64,
    pub long_ctx: u64,
}

impl OpenAiRate {
    fn approx_eq(&self, other: &Self) -> bool {
        approx(self.input, other.input)
            && approx(self.cache_read, other.cache_read)
            && approx(self.output, other.output)
            && self.long_ctx == other.long_ctx
    }
}

/// Anthropic Claude 单价（美元 / 百万 token）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClaudeRate {
    pub display: String,
    pub input: f64,
    pub cache_write_5m: f64,
    pub cache_write_1h: f64,
    pub cache_read: f64,
    pub output: f64,
}

impl ClaudeRate {
    fn approx_eq(&self, other: &Self) -> bool {
        self.display == other.display
            && approx(self.input, other.input)
            && approx(self.cache_write_5m, other.cache_write_5m)
            && approx(self.cache_write_1h, other.cache_write_1h)
            && approx(self.cache_read, other.cache_read)
            && approx(self.output, other.output)
    }
}

/// 单次请求的精确费用拆分与缓存净省费（美元）
#[derive(Debug, Clone, Copy, Default)]
pub struct CostBreakdown {
    pub c_in: f64,
    pub c_cr: f64,
    pub c_cw: f64,
    pub c_out: f64,
    /// 相对无缓存全按输入价计费的净节省额（已扣除缓存写入溢价，单次可为负）
    pub cache_saved: f64,
    pub long_ctx: bool,
}

impl CostBreakdown {
    pub fn total(&self) -> f64 {
        self.c_in + self.c_cr + self.c_cw + self.c_out
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PricingTable {
    #[serde(default)]
    pub checked_on: String,
    #[serde(default)]
    pub gemini: BTreeMap<String, StandardRate>,
    #[serde(default)]
    pub openai: BTreeMap<String, OpenAiRate>,
    #[serde(default)]
    pub claude: BTreeMap<String, ClaudeRate>,
    #[serde(default)]
    pub zcode: BTreeMap<String, StandardRate>,
    #[serde(default)]
    pub deepseek: BTreeMap<String, StandardRate>,
    #[serde(default)]
    pub grok: BTreeMap<String, StandardRate>,
    #[serde(default)]
    pub kimi: BTreeMap<String, StandardRate>,
    #[serde(default)]
    pub minimax: BTreeMap<String, StandardRate>,
}

/// 顶栏显示模式
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TrayMode {
    #[default]
    Today,
    IconOnly,
}

impl<'de> Deserialize<'de> for TrayMode {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        Ok(match raw.as_str() {
            "icon_only" => Self::IconOnly,
            _ => Self::Today,
        })
    }
}

pub fn default_enabled_platforms() -> Vec<String> {
    crate::collectors::PLATFORMS
        .iter()
        .map(|p| p.id.to_string())
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppPreferences {
    #[serde(default)]
    pub tray_mode: TrayMode,
    #[serde(default = "default_enabled_platforms")]
    pub enabled_platforms: Vec<String>,
}

/// 前端只提交改动的偏好字段，后端在持锁状态下合并，避免用过期的完整偏好覆盖其他入口的修改
#[derive(Debug, Clone, Default, Deserialize)]
pub struct PreferencesPatch {
    pub tray_mode: Option<TrayMode>,
    pub enabled_platforms: Option<Vec<String>>,
}

impl Default for AppPreferences {
    fn default() -> Self {
        Self {
            tray_mode: TrayMode::default(),
            enabled_platforms: default_enabled_platforms(),
        }
    }
}

impl AppPreferences {
    pub fn path() -> Option<PathBuf> {
        Some(config_dir()?.join("preferences.json"))
    }

    pub fn sanitized(mut self) -> Self {
        let mut cleaned: Vec<String> = crate::collectors::PLATFORMS
            .iter()
            .filter(|info| self.enabled_platforms.iter().any(|p| p == info.id))
            .map(|info| info.id.to_string())
            .collect();
        if cleaned.is_empty() {
            cleaned = default_enabled_platforms();
        }
        self.enabled_platforms = cleaned;
        self
    }

    pub fn with_patch(&self, patch: PreferencesPatch) -> Self {
        Self {
            tray_mode: patch.tray_mode.unwrap_or(self.tray_mode),
            enabled_platforms: patch
                .enabled_platforms
                .unwrap_or_else(|| self.enabled_platforms.clone()),
        }
    }

    pub fn is_platform_enabled(&self, platform: &str) -> bool {
        self.enabled_platforms.iter().any(|p| p == platform)
    }

    pub fn load() -> Self {
        if let Some(path) = Self::path() {
            if let Ok(content) = fs::read_to_string(path) {
                if let Ok(p) = serde_json::from_str::<Self>(&content) {
                    return p.sanitized();
                }
            }
        }
        Self::default()
    }

    pub fn save(&self) -> Result<(), String> {
        let path = Self::path().ok_or("无法定位配置目录")?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let body = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        fs::write(path, body).map_err(|e| e.to_string())
    }
}

pub fn config_dir() -> Option<PathBuf> {
    Some(
        home_dir()?
            .join("Library")
            .join("Application Support")
            .join(APP_IDENTIFIER),
    )
}

fn default_zcode_pricing() -> BTreeMap<String, StandardRate> {
    let mut zcode = BTreeMap::new();
    // Z.ai 官方标准价（缓存存储免费）
    for (id, input, cache_read, output) in [
        ("glm-5.4", 1.40, 0.26, 4.40),
        ("glm-5.3", 1.40, 0.26, 4.40),
        ("glm-5.3-flash", 0.15, 0.03, 0.50),
        ("glm-5.3-flashx", 0.37, 0.075, 1.25),
    ] {
        zcode.insert(
            id.into(),
            StandardRate {
                input,
                cache_read,
                output,
            },
        );
    }
    zcode
}

fn default_deepseek_pricing() -> BTreeMap<String, StandardRate> {
    let mut deepseek = BTreeMap::new();
    // DeepSeek 官方高峰单价，非高峰时段自动按 0.5x 折算
    for name in [
        "deepseek-flash",
        "deepseek-v4-flash",
        "deepseek-v4.1-flash-1017",
    ] {
        deepseek.insert(
            name.into(),
            StandardRate {
                input: 0.30,
                cache_read: 0.006,
                output: 1.20,
            },
        );
    }
    deepseek
}

fn default_minimax_pricing() -> BTreeMap<String, StandardRate> {
    let mut minimax = BTreeMap::new();
    // MiniMax 官方国际站公开 API 美元单价
    for (id, input, cache_read, output) in [
        ("minimax-m4", 0.80, 0.05, 3.10),
        ("minimax-m3.1-flash", 0.15, 0.015, 0.60),
        ("minimax-m3", 0.30, 0.06, 1.20),
        ("minimax-m2.7", 0.30, 0.06, 1.20),
        ("minimax-m2.7-highspeed", 0.60, 0.06, 2.40),
        ("minimax-m2.5", 0.30, 0.03, 1.20),
        ("minimax-m2.5-highspeed", 0.60, 0.03, 2.40),
    ] {
        minimax.insert(
            id.into(),
            StandardRate {
                input,
                cache_read,
                output,
            },
        );
    }
    minimax
}

fn default_grok_pricing() -> BTreeMap<String, StandardRate> {
    let mut grok = BTreeMap::new();
    // xAI 官方公开 API 美元单价（不足 200K 提示 Token 档）；Grok 4.7 Fast 仅在 Grok Build 与 Cursor 内提供
    for (id, input, cache_read, output) in [
        ("grok-4.7", 2.00, 0.50, 6.00),
        ("grok-4.7-fast", 4.00, 1.00, 12.00),
        ("grok-4.6", 2.00, 0.50, 6.00),
        ("grok-4.5", 2.00, 0.30, 6.00),
    ] {
        grok.insert(
            id.into(),
            StandardRate {
                input,
                cache_read,
                output,
            },
        );
    }
    grok
}

fn default_kimi_pricing() -> BTreeMap<String, StandardRate> {
    let mut kimi = BTreeMap::new();
    // Moonshot / Kimi 官方国际站公开 API 美元单价
    for (id, input, cache_read, output) in [
        ("kimi-k3.1-pro", 2.00, 0.20, 10.00),
        ("kimi-k3.1-pro-highspeed", 4.00, 0.20, 20.00),
        ("kimi-k3", 3.00, 0.30, 15.00),
        ("kimi-k2.7-code", 0.95, 0.19, 4.00),
        ("kimi-k2.7-code-highspeed", 1.90, 0.38, 8.00),
        ("kimi-k2.6", 0.95, 0.16, 4.00),
    ] {
        kimi.insert(
            id.into(),
            StandardRate {
                input,
                cache_read,
                output,
            },
        );
    }
    kimi
}

/// DeepSeek 官方非高峰时段判定（UTC）：
/// 周一至周五 UTC 01:00–04:00 与 06:00–10:00 为高峰（1x），其余时段及全天周末为非高峰（0.5x）
pub fn is_deepseek_off_peak(ts_ms: i64) -> bool {
    let Some(dt) = DateTime::from_timestamp_millis(ts_ms) else {
        return false;
    };
    if matches!(dt.weekday(), Weekday::Sat | Weekday::Sun) {
        return true;
    }
    let hr = dt.hour();
    let is_peak = (1..4).contains(&hr) || (6..10).contains(&hr);
    !is_peak
}

impl PricingTable {
    pub fn default_table() -> Self {
        let mut gemini = BTreeMap::new();
        gemini.insert(
            "Gemini 4 Neon".into(),
            StandardRate {
                input: 3.0,
                cache_read: 0.15,
                output: 15.0,
            },
        );
        // Gemini 4 Carbon 标准价 $4/$20（隐式缓存 95% 折扣对应 $0.20）
        gemini.insert(
            "Gemini 4 Carbon".into(),
            StandardRate {
                input: 4.0,
                cache_read: 0.20,
                output: 20.0,
            },
        );
        gemini.insert(
            "Gemini 4 Hydrogen".into(),
            StandardRate {
                input: 1.5,
                cache_read: 0.075,
                output: 7.5,
            },
        );

        let mut openai = BTreeMap::new();
        let openai_entries = [
            ("gpt-6.2-astra", 8.0, 0.40, 40.0, 272_000),
            ("gpt-6-astra", 10.0, 1.00, 50.0, 272_000),
            ("gpt-6.2-sol", 2.0, 0.10, 10.0, 272_000),
            ("gpt-6.1-sol", 2.0, 0.10, 10.0, 272_000),
            ("gpt-6-sol", 2.0, 0.20, 10.0, 272_000),
            ("gpt-6.1-terra", 1.0, 0.05, 5.0, 272_000),
            ("gpt-6-luna", 0.10, 0.01, 0.50, 272_000),
            ("gpt-5.6-sol", 5.0, 0.50, 30.0, 272_000),
            ("gpt-5.6-terra", 2.0, 0.20, 12.0, 272_000),
        ];
        for (id, input, cache_read, output, long_ctx) in openai_entries {
            openai.insert(
                id.into(),
                OpenAiRate {
                    input,
                    cache_read,
                    output,
                    long_ctx,
                },
            );
        }

        let mut claude = BTreeMap::new();
        let claude_entries = [
            ("claude-opus-5-5", "Opus 5.5", 4.0, 5.0, 8.0, 0.20, 20.0),
            ("claude-opus-5", "Opus 5", 5.0, 6.25, 10.0, 0.50, 25.0),
            ("claude-opus-4-8", "Opus 4.8", 5.0, 6.25, 10.0, 0.50, 25.0),
            ("claude-opus-4-7", "Opus 4.7", 5.0, 6.25, 10.0, 0.50, 25.0),
            ("claude-opus-4-6", "Opus 4.6", 5.0, 6.25, 10.0, 0.50, 25.0),
            ("claude-fable-5-2", "Fable 5.2", 8.0, 10.0, 16.0, 0.20, 40.0),
            (
                "claude-fable-5-1",
                "Fable 5.1",
                10.0,
                12.5,
                20.0,
                0.25,
                50.0,
            ),
            ("claude-fable-5", "Fable 5", 10.0, 12.5, 20.0, 1.00, 50.0),
            ("claude-sonnet-5-5", "Sonnet 5.5", 2.0, 2.5, 4.0, 0.10, 10.0),
            ("claude-sonnet-5", "Sonnet 5", 2.0, 2.5, 4.0, 0.20, 10.0),
            (
                "claude-haiku-5-5",
                "Haiku 5.5",
                0.10,
                0.125,
                0.20,
                0.01,
                0.50,
            ),
            (
                "claude-haiku-4-5-20251001",
                "Haiku 4.5",
                1.0,
                1.25,
                2.0,
                0.10,
                5.0,
            ),
        ];
        for (id, display, input, cw5, cw1, cr, output) in claude_entries {
            claude.insert(
                id.into(),
                ClaudeRate {
                    display: display.into(),
                    input,
                    cache_write_5m: cw5,
                    cache_write_1h: cw1,
                    cache_read: cr,
                    output,
                },
            );
        }

        Self {
            checked_on: PRICING_CHECKED_ON.into(),
            gemini,
            openai,
            claude,
            zcode: default_zcode_pricing(),
            deepseek: default_deepseek_pricing(),
            grok: default_grok_pricing(),
            kimi: default_kimi_pricing(),
            minimax: default_minimax_pricing(),
        }
    }

    pub fn config_path() -> Option<PathBuf> {
        Some(config_dir()?.join("pricing.json"))
    }

    pub fn load_or_default() -> Self {
        let mut base = Self::default_table();
        if let Some(path) = Self::config_path() {
            if let Ok(content) = fs::read_to_string(&path) {
                if let Ok(saved) = serde_json::from_str::<PricingTable>(&content) {
                    for (k, v) in saved.gemini {
                        base.gemini.insert(k, sanitize_standard(v));
                    }
                    for (k, v) in saved.openai {
                        base.openai.insert(k, sanitize_openai(v));
                    }
                    for (k, v) in saved.claude {
                        base.claude.insert(k, sanitize_claude(v));
                    }
                    for (k, v) in saved.zcode {
                        base.zcode.insert(k.to_lowercase(), sanitize_standard(v));
                    }
                    for (k, v) in saved.deepseek {
                        base.deepseek.insert(k.to_lowercase(), sanitize_standard(v));
                    }
                    for (k, v) in saved.grok {
                        base.grok.insert(k.to_lowercase(), sanitize_standard(v));
                    }
                    for (k, v) in saved.kimi {
                        base.kimi.insert(k.to_lowercase(), sanitize_standard(v));
                    }
                    for (k, v) in saved.minimax {
                        base.minimax.insert(k.to_lowercase(), sanitize_standard(v));
                    }
                }
            }
        }
        base
    }

    /// 仅持久化与内置默认表存在差异的条目，避免软件更新默认单价时被旧全量文件覆盖
    pub fn diff_from_default(&self) -> PricingTable {
        let defaults = Self::default_table();
        let mut diff = PricingTable {
            checked_on: String::new(),
            gemini: BTreeMap::new(),
            openai: BTreeMap::new(),
            claude: BTreeMap::new(),
            zcode: BTreeMap::new(),
            deepseek: BTreeMap::new(),
            grok: BTreeMap::new(),
            kimi: BTreeMap::new(),
            minimax: BTreeMap::new(),
        };

        for (k, v) in &self.gemini {
            let clean = sanitize_standard(v.clone());
            if defaults.gemini.get(k).is_none_or(|d| !d.approx_eq(&clean)) {
                diff.gemini.insert(k.clone(), clean);
            }
        }
        for (k, v) in &self.openai {
            let clean = sanitize_openai(v.clone());
            if defaults.openai.get(k).is_none_or(|d| !d.approx_eq(&clean)) {
                diff.openai.insert(k.clone(), clean);
            }
        }
        for (k, v) in &self.claude {
            let clean = sanitize_claude(v.clone());
            if defaults.claude.get(k).is_none_or(|d| !d.approx_eq(&clean)) {
                diff.claude.insert(k.clone(), clean);
            }
        }
        for (k, v) in &self.zcode {
            let lk = k.to_lowercase();
            let clean = sanitize_standard(v.clone());
            if defaults.zcode.get(&lk).is_none_or(|d| !d.approx_eq(&clean)) {
                diff.zcode.insert(lk, clean);
            }
        }
        for (k, v) in &self.deepseek {
            let lk = k.to_lowercase();
            let clean = sanitize_standard(v.clone());
            if defaults
                .deepseek
                .get(&lk)
                .is_none_or(|d| !d.approx_eq(&clean))
            {
                diff.deepseek.insert(lk, clean);
            }
        }
        for (k, v) in &self.grok {
            let lk = k.to_lowercase();
            let clean = sanitize_standard(v.clone());
            if defaults.grok.get(&lk).is_none_or(|d| !d.approx_eq(&clean)) {
                diff.grok.insert(lk, clean);
            }
        }
        for (k, v) in &self.kimi {
            let lk = k.to_lowercase();
            let clean = sanitize_standard(v.clone());
            if defaults.kimi.get(&lk).is_none_or(|d| !d.approx_eq(&clean)) {
                diff.kimi.insert(lk, clean);
            }
        }
        for (k, v) in &self.minimax {
            let lk = k.to_lowercase();
            let clean = sanitize_standard(v.clone());
            if defaults
                .minimax
                .get(&lk)
                .is_none_or(|d| !d.approx_eq(&clean))
            {
                diff.minimax.insert(lk, clean);
            }
        }
        diff
    }

    pub fn is_empty(&self) -> bool {
        self.gemini.is_empty()
            && self.openai.is_empty()
            && self.claude.is_empty()
            && self.zcode.is_empty()
            && self.deepseek.is_empty()
            && self.grok.is_empty()
            && self.kimi.is_empty()
            && self.minimax.is_empty()
    }

    pub fn save(&self) -> Result<(), String> {
        let path = Self::config_path().ok_or("无法定位配置目录")?;
        let diff = self.diff_from_default();
        if diff.is_empty() {
            if path.exists() {
                fs::remove_file(&path).map_err(|e| e.to_string())?;
            }
            return Ok(());
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let body = serde_json::to_string_pretty(&diff).map_err(|e| e.to_string())?;
        fs::write(path, body).map_err(|e| e.to_string())
    }

    pub fn sanitized(&self) -> Self {
        let mut out = Self::default_table();
        let diff = self.diff_from_default();
        out.gemini.extend(diff.gemini);
        out.openai.extend(diff.openai);
        out.claude.extend(diff.claude);
        out.zcode.extend(diff.zcode);
        out.deepseek.extend(diff.deepseek);
        out.grok.extend(diff.grok);
        out.kimi.extend(diff.kimi);
        out.minimax.extend(diff.minimax);
        out
    }

    pub fn antigravity_rates(&self, model: &str) -> Option<StandardRate> {
        if let Some(r) = self.gemini.get(model) {
            return Some(r.clone());
        }
        if let Some(rest) = model.strip_prefix("Claude ") {
            if let Some(cl) = self.claude.values().find(|cl| cl.display == rest) {
                return Some(StandardRate {
                    input: cl.input,
                    cache_read: cl.cache_read,
                    output: cl.output,
                });
            }
        }
        None
    }

    pub fn antigravity_cost(
        &self,
        model: &str,
        inp: u64,
        cache_read: u64,
        out: u64,
    ) -> Option<CostBreakdown> {
        let r = self.antigravity_rates(model)?;
        Some(standard_cost(&r, 1.0, inp, cache_read, 0, out))
    }

    pub fn openai_cost(
        &self,
        model_id: &str,
        raw_in: u64,
        cache_read: u64,
        cache_write: u64,
        out: u64,
    ) -> Option<CostBreakdown> {
        let rates = self.openai.get(model_id)?;
        let inp = raw_in.saturating_sub(cache_read.saturating_add(cache_write));
        let longer = rates.long_ctx > 0 && raw_in > rates.long_ctx;
        let in_mult = if longer { 2.0 } else { 1.0 };
        let out_mult = if longer { 1.5 } else { 1.0 };
        let eff_in = rates.input * in_mult;
        let c_in = inp as f64 * eff_in / 1e6;
        let c_cr = cache_read as f64 * rates.cache_read * in_mult / 1e6;
        let c_cw = cache_write as f64 * eff_in / 1e6;
        let c_out = out as f64 * rates.output * out_mult / 1e6;
        let cache_saved =
            cache_read.saturating_add(cache_write) as f64 * eff_in / 1e6 - (c_cr + c_cw);
        Some(CostBreakdown {
            c_in,
            c_cr,
            c_cw,
            c_out,
            cache_saved,
            long_ctx: longer,
        })
    }

    pub fn claude_cost(
        &self,
        model_id: &str,
        inp: u64,
        cw_5m: u64,
        cw_1h: u64,
        cache_read: u64,
        out: u64,
    ) -> Option<CostBreakdown> {
        let rates = self.claude.get(model_id)?;
        let total_in = inp
            .saturating_add(cw_5m)
            .saturating_add(cw_1h)
            .saturating_add(cache_read);
        let mult = if model_id == "claude-haiku-5-5" && total_in > CLAUDE_HAIKU_LONG_CTX {
            5.0
        } else {
            1.0
        };
        let eff_in = rates.input * mult;
        let c_in = inp as f64 * eff_in / 1e6;
        let c_cr = cache_read as f64 * rates.cache_read * mult / 1e6;
        let c_cw = (cw_5m as f64 * rates.cache_write_5m + cw_1h as f64 * rates.cache_write_1h)
            * mult
            / 1e6;
        let c_out = out as f64 * rates.output * mult / 1e6;
        let cache_saved = cache_read.saturating_add(cw_5m).saturating_add(cw_1h) as f64 * eff_in
            / 1e6
            - (c_cr + c_cw);
        Some(CostBreakdown {
            c_in,
            c_cr,
            c_cw,
            c_out,
            cache_saved,
            long_ctx: mult > 1.0,
        })
    }

    pub fn deepseek_cost(
        &self,
        model: &str,
        ts_ms: i64,
        inp: u64,
        cache_read: u64,
        cache_write: u64,
        out: u64,
    ) -> Option<CostBreakdown> {
        let lower = model.to_lowercase();
        let rates = self.deepseek.get(&lower)?;
        let mult = if is_deepseek_off_peak(ts_ms) {
            0.5
        } else {
            1.0
        };
        Some(standard_cost(
            rates,
            mult,
            inp,
            cache_read,
            cache_write,
            out,
        ))
    }

    /// Zcode 支持原生 GLM 以及配置的第三方模型（DeepSeek / Kimi / MiniMax / OpenAI / Claude）
    pub fn zcode_cost(
        &self,
        model: &str,
        ts_ms: i64,
        raw_in: u64,
        cache_read: u64,
        cache_write: u64,
        out: u64,
    ) -> Option<CostBreakdown> {
        let lower = model.to_lowercase();
        let inp = raw_in.saturating_sub(cache_read.saturating_add(cache_write));
        if let Some(rates) = self.zcode.get(&lower) {
            return Some(standard_cost(rates, 1.0, inp, cache_read, cache_write, out));
        }
        if self.deepseek.contains_key(&lower) {
            return self.deepseek_cost(&lower, ts_ms, inp, cache_read, cache_write, out);
        }
        if let Some(rates) = self.kimi.get(&lower) {
            return Some(standard_cost(rates, 1.0, inp, cache_read, cache_write, out));
        }
        if let Some(rates) = self.minimax.get(&lower) {
            return Some(standard_cost(rates, 1.0, inp, cache_read, cache_write, out));
        }
        if let Some((key, _)) = self
            .openai
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(&lower))
        {
            return self.openai_cost(key, raw_in, cache_read, cache_write, out);
        }
        if let Some((key, _)) = self
            .claude
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(&lower))
        {
            return self.claude_cost(key, inp, cache_write, 0, cache_read, out);
        }
        None
    }

    /// Grok Build 按轮次记录用量：以本轮平均每次请求的提示 Token 判定长上下文档，
    /// 达到阈值时标准模型按 2 倍、Fast 模型按 1.5 倍计费
    pub fn grok_cost(
        &self,
        model: &str,
        inp: u64,
        cache_read: u64,
        cache_write: u64,
        out: u64,
        requests: u64,
    ) -> Option<CostBreakdown> {
        let lower = model.to_lowercase();
        let rates = self.grok.get(&lower)?;
        let prompt_per_request =
            inp.saturating_add(cache_read).saturating_add(cache_write) / requests.max(1);
        let long_ctx = prompt_per_request >= GROK_LONG_CTX;
        let mult = match (long_ctx, lower.ends_with("-fast")) {
            (false, _) => 1.0,
            (true, true) => 1.5,
            (true, false) => 2.0,
        };
        let mut cb = standard_cost(rates, mult, inp, cache_read, cache_write, out);
        cb.long_ctx = long_ctx;
        Some(cb)
    }

    /// Kimi Code 默认使用原生 Kimi 模型，也兼容配置的其他主流模型单价回退
    pub fn kimi_cost(
        &self,
        model: &str,
        ts_ms: i64,
        inp: u64,
        cache_read: u64,
        cache_write: u64,
        out: u64,
    ) -> Option<CostBreakdown> {
        let lower = model.to_lowercase();
        if let Some(rates) = self.kimi.get(&lower) {
            return Some(standard_cost(rates, 1.0, inp, cache_read, cache_write, out));
        }
        if self.deepseek.contains_key(&lower) {
            return self.deepseek_cost(&lower, ts_ms, inp, cache_read, cache_write, out);
        }
        if let Some(rates) = self.minimax.get(&lower) {
            return Some(standard_cost(rates, 1.0, inp, cache_read, cache_write, out));
        }
        if let Some(rates) = self.zcode.get(&lower) {
            return Some(standard_cost(rates, 1.0, inp, cache_read, cache_write, out));
        }
        if let Some((key, _)) = self
            .openai
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(&lower))
        {
            let raw_in = inp.saturating_add(cache_read).saturating_add(cache_write);
            return self.openai_cost(key, raw_in, cache_read, cache_write, out);
        }
        if let Some((key, _)) = self
            .claude
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(&lower))
        {
            return self.claude_cost(key, inp, cache_write, 0, cache_read, out);
        }
        None
    }

    /// MiniMax Code 默认使用原生 MiniMax 模型，也兼容配置的其他主流模型单价回退
    pub fn minimax_cost(
        &self,
        model: &str,
        ts_ms: i64,
        inp: u64,
        cache_read: u64,
        cache_write: u64,
        out: u64,
    ) -> Option<CostBreakdown> {
        let lower = model.to_lowercase();
        if let Some(rates) = self.minimax.get(&lower) {
            return Some(standard_cost(rates, 1.0, inp, cache_read, cache_write, out));
        }
        if let Some(rates) = self.kimi.get(&lower) {
            return Some(standard_cost(rates, 1.0, inp, cache_read, cache_write, out));
        }
        if self.deepseek.contains_key(&lower) {
            return self.deepseek_cost(&lower, ts_ms, inp, cache_read, cache_write, out);
        }
        if let Some(rates) = self.zcode.get(&lower) {
            return Some(standard_cost(rates, 1.0, inp, cache_read, cache_write, out));
        }
        if let Some((key, _)) = self
            .openai
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(&lower))
        {
            let raw_in = inp.saturating_add(cache_read).saturating_add(cache_write);
            return self.openai_cost(key, raw_in, cache_read, cache_write, out);
        }
        if let Some((key, _)) = self
            .claude
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(&lower))
        {
            return self.claude_cost(key, inp, cache_write, 0, cache_read, out);
        }
        None
    }

    pub fn claude_display(&self, model_id: &str) -> String {
        self.claude
            .get(model_id)
            .map(|r| r.display.clone())
            .unwrap_or_else(|| model_id.to_string())
    }
}

fn standard_cost(
    rates: &StandardRate,
    mult: f64,
    inp: u64,
    cache_read: u64,
    cache_write: u64,
    out: u64,
) -> CostBreakdown {
    let eff_in = rates.input * mult;
    let c_in = inp as f64 * eff_in / 1e6;
    let c_cr = cache_read as f64 * rates.cache_read * mult / 1e6;
    let c_cw = cache_write as f64 * eff_in / 1e6;
    let c_out = out as f64 * rates.output * mult / 1e6;
    let cache_saved = cache_read.saturating_add(cache_write) as f64 * eff_in / 1e6 - (c_cr + c_cw);
    CostBreakdown {
        c_in,
        c_cr,
        c_cw,
        c_out,
        cache_saved,
        long_ctx: false,
    }
}

fn approx(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

fn clamp_non_neg(v: f64) -> f64 {
    if v.is_finite() && v > 0.0 {
        v
    } else {
        0.0
    }
}

fn sanitize_standard(r: StandardRate) -> StandardRate {
    StandardRate {
        input: clamp_non_neg(r.input),
        cache_read: clamp_non_neg(r.cache_read),
        output: clamp_non_neg(r.output),
    }
}

fn sanitize_openai(r: OpenAiRate) -> OpenAiRate {
    OpenAiRate {
        input: clamp_non_neg(r.input),
        cache_read: clamp_non_neg(r.cache_read),
        output: clamp_non_neg(r.output),
        long_ctx: r.long_ctx,
    }
}

fn sanitize_claude(r: ClaudeRate) -> ClaudeRate {
    ClaudeRate {
        display: r.display,
        input: clamp_non_neg(r.input),
        cache_write_5m: clamp_non_neg(r.cache_write_5m),
        cache_write_1h: clamp_non_neg(r.cache_write_1h),
        cache_read: clamp_non_neg(r.cache_read),
        output: clamp_non_neg(r.output),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{TimeZone, Utc};

    #[test]
    fn verify_pricing_preferences_and_deepseek_off_peak() {
        let p_icon: AppPreferences = serde_json::from_str(r#"{"tray_mode":"icon_only"}"#).unwrap();
        assert_eq!(p_icon.tray_mode, TrayMode::IconOnly);
        assert_eq!(p_icon.enabled_platforms.len(), 8);
        // 兼容历史遗留 today_cost 配置，平稳回落至 Today
        let p_legacy = serde_json::from_str::<AppPreferences>(
            r#"{"tray_mode":"today_cost","enabled_platforms":["minimax","codex","invalid"]}"#,
        )
        .unwrap()
        .sanitized();
        assert_eq!(p_legacy.tray_mode, TrayMode::Today);
        assert_eq!(p_legacy.enabled_platforms, vec!["codex", "minimax"]);
        // 空列表回退为全启用，避免出现无平台可显示的空状态
        let p_empty = serde_json::from_str::<AppPreferences>(r#"{"enabled_platforms":[]}"#)
            .unwrap()
            .sanitized();
        assert_eq!(p_empty.enabled_platforms.len(), 8);
        // 补丁只覆盖提交的字段
        let patched = p_legacy.with_patch(PreferencesPatch {
            tray_mode: Some(TrayMode::IconOnly),
            enabled_platforms: None,
        });
        assert_eq!(patched.tray_mode, TrayMode::IconOnly);
        assert_eq!(patched.enabled_platforms, vec!["codex", "minimax"]);

        let tbl = PricingTable::default_table();
        let carbon = tbl
            .antigravity_cost("Gemini 4 Carbon", 1_000_000, 1_000_000, 1_000_000)
            .unwrap();
        assert!((carbon.c_in - 4.0).abs() < 1e-9);
        assert!((carbon.c_cr - 0.20).abs() < 1e-9);
        assert!((carbon.c_out - 20.0).abs() < 1e-9);
        assert!((carbon.cache_saved - 3.80).abs() < 1e-9);

        // Antigravity 复用 Claude 单价表无需堆分配
        let ag_claude = tbl
            .antigravity_cost("Claude Opus 5.5", 1_000_000, 0, 0)
            .unwrap();
        assert!((ag_claude.c_in - 4.0).abs() < 1e-9);

        let gpt56 = tbl
            .openai_cost("gpt-5.6-sol", 100_000, 50_000, 0, 10_000)
            .unwrap();
        assert!(!gpt56.long_ctx);
        assert!((gpt56.c_in - 0.25).abs() < 1e-9);
        assert!((gpt56.c_cr - 0.025).abs() < 1e-9);
        assert!((gpt56.c_out - 0.30).abs() < 1e-9);

        // Claude 缓存写 1h 溢价应从净省费中扣除
        let cl_write = tbl
            .claude_cost("claude-opus-5-5", 0, 0, 1_000_000, 0, 0)
            .unwrap();
        assert!((cl_write.c_cw - 8.0).abs() < 1e-9);
        assert!((cl_write.cache_saved - (-4.0)).abs() < 1e-9);

        // DeepSeek UTC 2026-12-03（周四）02:00 为高峰，05:00 为非高峰，周六 02:00 为非高峰
        let peak_ms = Utc
            .with_ymd_and_hms(2026, 12, 3, 2, 0, 0)
            .unwrap()
            .timestamp_millis();
        let off_ms = Utc
            .with_ymd_and_hms(2026, 12, 3, 5, 0, 0)
            .unwrap()
            .timestamp_millis();
        let sat_ms = Utc
            .with_ymd_and_hms(2026, 12, 5, 2, 0, 0)
            .unwrap()
            .timestamp_millis();
        assert!(!is_deepseek_off_peak(peak_ms));
        assert!(is_deepseek_off_peak(off_ms));
        assert!(is_deepseek_off_peak(sat_ms));

        let d_peak = tbl
            .deepseek_cost("deepseek-flash", peak_ms, 1_000_000, 0, 0, 1_000_000)
            .unwrap();
        let d_off = tbl
            .deepseek_cost("deepseek-flash", off_ms, 1_000_000, 0, 0, 1_000_000)
            .unwrap();
        assert!((d_peak.total() - 1.50).abs() < 1e-9);
        assert!((d_off.total() - 0.75).abs() < 1e-9);

        // Kimi K3.1 Pro：$2.00 输入 / $0.20 缓存读 / $10.00 输出
        let km = tbl
            .kimi_cost("kimi-k3.1-pro", peak_ms, 1_000_000, 1_000_000, 0, 1_000_000)
            .unwrap();
        assert!((km.c_in - 2.00).abs() < 1e-9);
        assert!((km.c_cr - 0.20).abs() < 1e-9);
        assert!((km.c_out - 10.00).abs() < 1e-9);
        assert!((km.cache_saved - 1.80).abs() < 1e-9);

        // Grok 4.7：$2.00 输入 / $0.50 缓存读 / $6.00 输出；与本机 Grok Build 记录的官方费用一致
        let gk = tbl.grok_cost("grok-4.7", 7_800, 10_112, 0, 133, 1).unwrap();
        assert!(!gk.long_ctx);
        assert!((gk.total() - 0.021454).abs() < 1e-9);
        // 两次请求平均提示 Token 不足 200K 时仍按标准档
        let gk_split = tbl
            .grok_cost("grok-4.7", 300_000, 0, 0, 1_000_000, 2)
            .unwrap();
        assert!(!gk_split.long_ctx);
        assert!((gk_split.total() - 6.60).abs() < 1e-9);
        // 单次请求达到 200K：标准模型 2 倍，Fast 模型 1.5 倍
        let gk_long = tbl
            .grok_cost("grok-4.7", 200_000, 0, 0, 1_000_000, 1)
            .unwrap();
        assert!(gk_long.long_ctx);
        assert!((gk_long.total() - 12.80).abs() < 1e-9);
        let gk_fast = tbl
            .grok_cost("grok-4.7-fast", 200_000, 0, 0, 1_000_000, 1)
            .unwrap();
        assert!((gk_fast.total() - 19.20).abs() < 1e-9);

        // MiniMax-M4：$0.80 输入 / $0.05 缓存读 / $3.10 输出
        let mm = tbl
            .minimax_cost("MiniMax-M4", peak_ms, 1_000_000, 1_000_000, 0, 1_000_000)
            .unwrap();
        assert!((mm.c_in - 0.80).abs() < 1e-9);
        assert!((mm.c_cr - 0.05).abs() < 1e-9);
        assert!((mm.c_out - 3.10).abs() < 1e-9);
        assert!((mm.cache_saved - 0.75).abs() < 1e-9);
    }
}
