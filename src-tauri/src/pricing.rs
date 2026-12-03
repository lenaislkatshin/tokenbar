use chrono::{DateTime, Datelike, Timelike, Weekday};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

pub const APP_IDENTIFIER: &str = "com.tokenbar.desktop";
pub const PRICING_CHECKED_ON: &str = "2026-12-03";
pub const CLAUDE_HAIKU_LONG_CTX: u64 = 100_000;

/// 通用三项单价（美元 / 百万 token）：输入、缓存读、输出
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GeminiRate {
    pub input: f64,
    pub cache_read: f64,
    pub output: f64,
}

impl GeminiRate {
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
    pub off_peak: bool,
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
    pub gemini: BTreeMap<String, GeminiRate>,
    #[serde(default)]
    pub openai: BTreeMap<String, OpenAiRate>,
    #[serde(default)]
    pub claude: BTreeMap<String, ClaudeRate>,
    #[serde(default)]
    pub zcode: BTreeMap<String, GeminiRate>,
    #[serde(default)]
    pub deepseek: BTreeMap<String, GeminiRate>,
}

fn default_zcode_pricing() -> BTreeMap<String, GeminiRate> {
    let mut zcode = BTreeMap::new();
    // Z.ai 官方标准价（缓存存储免费）
    zcode.insert(
        "glm-5.4".into(),
        GeminiRate {
            input: 1.40,
            cache_read: 0.26,
            output: 4.40,
        },
    );
    zcode.insert(
        "glm-5.3".into(),
        GeminiRate {
            input: 1.40,
            cache_read: 0.26,
            output: 4.40,
        },
    );
    zcode.insert(
        "glm-5.3-flash".into(),
        GeminiRate {
            input: 0.15,
            cache_read: 0.03,
            output: 0.50,
        },
    );
    zcode.insert(
        "glm-5.3-flashx".into(),
        GeminiRate {
            input: 0.37,
            cache_read: 0.075,
            output: 1.25,
        },
    );
    zcode
}

fn default_deepseek_pricing() -> BTreeMap<String, GeminiRate> {
    let mut deepseek = BTreeMap::new();
    // DeepSeek 官方高峰单价，非高峰时段自动按 0.5x 折算
    for name in [
        "deepseek-flash",
        "deepseek-v4-flash",
        "deepseek-v4.1-flash-1017",
    ] {
        deepseek.insert(
            name.into(),
            GeminiRate {
                input: 0.30,
                cache_read: 0.006,
                output: 1.20,
            },
        );
    }
    deepseek
}

fn default_tray_mode() -> String {
    "today".to_string()
}

fn default_monthly_plan_usd() -> f64 {
    100.0
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppPreferences {
    #[serde(default = "default_tray_mode")]
    pub tray_mode: String, // "today" | "cur_week" | "icon_only"
    #[serde(default = "default_monthly_plan_usd")]
    pub monthly_plan_usd: f64,
    /// 本周期起始星期（0=周一 .. 6=周日，默认 0 周一）
    #[serde(default)]
    pub cycle_start_weekday: u8,
}

impl Default for AppPreferences {
    fn default() -> Self {
        Self {
            tray_mode: default_tray_mode(),
            monthly_plan_usd: default_monthly_plan_usd(),
            cycle_start_weekday: 0,
        }
    }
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
            GeminiRate {
                input: 3.0,
                cache_read: 0.15,
                output: 15.0,
            },
        );
        // Gemini 4 Carbon 推广价已于 2026-11-30 结束，现为 $4/$20（隐式缓存 95% 折扣对应 $0.20）
        gemini.insert(
            "Gemini 4 Carbon".into(),
            GeminiRate {
                input: 4.0,
                cache_read: 0.20,
                output: 20.0,
            },
        );
        gemini.insert(
            "Gemini 4 Hydrogen".into(),
            GeminiRate {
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
        }
    }

    pub fn config_dir() -> Option<PathBuf> {
        let home = std::env::var_os("HOME")?;
        Some(
            PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join(APP_IDENTIFIER),
        )
    }

    pub fn config_path() -> Option<PathBuf> {
        Some(Self::config_dir()?.join("pricing.json"))
    }

    pub fn prefs_path() -> Option<PathBuf> {
        Some(Self::config_dir()?.join("preferences.json"))
    }

    pub fn load_or_default() -> Self {
        let mut base = Self::default_table();
        if let Some(path) = Self::config_path() {
            if let Ok(content) = fs::read_to_string(&path) {
                if let Ok(saved) = serde_json::from_str::<PricingTable>(&content) {
                    for (k, v) in saved.gemini {
                        base.gemini.insert(k, sanitize_gemini(v));
                    }
                    for (k, v) in saved.openai {
                        base.openai.insert(k, sanitize_openai(v));
                    }
                    for (k, v) in saved.claude {
                        base.claude.insert(k, sanitize_claude(v));
                    }
                    for (k, v) in saved.zcode {
                        base.zcode.insert(k.to_lowercase(), sanitize_gemini(v));
                    }
                    for (k, v) in saved.deepseek {
                        base.deepseek.insert(k.to_lowercase(), sanitize_gemini(v));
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
        };

        for (k, v) in &self.gemini {
            let clean = sanitize_gemini(v.clone());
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
            let clean = sanitize_gemini(v.clone());
            if defaults.zcode.get(&lk).is_none_or(|d| !d.approx_eq(&clean)) {
                diff.zcode.insert(lk, clean);
            }
        }
        for (k, v) in &self.deepseek {
            let lk = k.to_lowercase();
            let clean = sanitize_gemini(v.clone());
            if defaults
                .deepseek
                .get(&lk)
                .is_none_or(|d| !d.approx_eq(&clean))
            {
                diff.deepseek.insert(lk, clean);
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
        for (k, v) in diff.gemini {
            out.gemini.insert(k, v);
        }
        for (k, v) in diff.openai {
            out.openai.insert(k, v);
        }
        for (k, v) in diff.claude {
            out.claude.insert(k, v);
        }
        for (k, v) in diff.zcode {
            out.zcode.insert(k, v);
        }
        for (k, v) in diff.deepseek {
            out.deepseek.insert(k, v);
        }
        out
    }

    pub fn load_prefs() -> AppPreferences {
        if let Some(path) = Self::prefs_path() {
            if let Ok(content) = fs::read_to_string(path) {
                if let Ok(mut p) = serde_json::from_str::<AppPreferences>(&content) {
                    p.cycle_start_weekday = p.cycle_start_weekday.min(6);
                    if !p.monthly_plan_usd.is_finite() || p.monthly_plan_usd < 1.0 {
                        p.monthly_plan_usd = default_monthly_plan_usd();
                    }
                    return p;
                }
            }
        }
        AppPreferences::default()
    }

    pub fn save_prefs(prefs: &AppPreferences) -> Result<(), String> {
        let path = Self::prefs_path().ok_or("无法定位配置目录")?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let mut clean = prefs.clone();
        clean.cycle_start_weekday = clean.cycle_start_weekday.min(6);
        if !clean.monthly_plan_usd.is_finite() || clean.monthly_plan_usd < 1.0 {
            clean.monthly_plan_usd = default_monthly_plan_usd();
        }
        let body = serde_json::to_string_pretty(&clean).map_err(|e| e.to_string())?;
        fs::write(path, body).map_err(|e| e.to_string())
    }

    pub fn antigravity_rates(&self, model: &str) -> Option<GeminiRate> {
        if let Some(r) = self.gemini.get(model) {
            return Some(r.clone());
        }
        for cl in self.claude.values() {
            if format!("Claude {}", cl.display) == model {
                return Some(GeminiRate {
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
        let c_in = inp as f64 * r.input / 1e6;
        let c_cr = cache_read as f64 * r.cache_read / 1e6;
        let c_out = out as f64 * r.output / 1e6;
        let cache_saved = cache_read as f64 * r.input / 1e6 - c_cr;
        Some(CostBreakdown {
            c_in,
            c_cr,
            c_cw: 0.0,
            c_out,
            cache_saved,
            long_ctx: false,
            off_peak: false,
        })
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
        let cache_saved = (cache_read + cache_write) as f64 * eff_in / 1e6 - (c_cr + c_cw);
        Some(CostBreakdown {
            c_in,
            c_cr,
            c_cw,
            c_out,
            cache_saved,
            long_ctx: longer,
            off_peak: false,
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
        let total_in = inp + cw_5m + cw_1h + cache_read;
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
        let cache_saved = (cache_read + cw_5m + cw_1h) as f64 * eff_in / 1e6 - (c_cr + c_cw);
        Some(CostBreakdown {
            c_in,
            c_cr,
            c_cw,
            c_out,
            cache_saved,
            long_ctx: mult > 1.0,
            off_peak: false,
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
        let off_peak = is_deepseek_off_peak(ts_ms);
        let mult = if off_peak { 0.5 } else { 1.0 };
        let eff_in = rates.input * mult;
        let c_in = inp as f64 * eff_in / 1e6;
        let c_cr = cache_read as f64 * rates.cache_read * mult / 1e6;
        let c_cw = cache_write as f64 * eff_in / 1e6;
        let c_out = out as f64 * rates.output * mult / 1e6;
        let cache_saved = (cache_read + cache_write) as f64 * eff_in / 1e6 - (c_cr + c_cw);
        Some(CostBreakdown {
            c_in,
            c_cr,
            c_cw,
            c_out,
            cache_saved,
            long_ctx: false,
            off_peak,
        })
    }

    /// Zcode 支持原生 GLM 以及配置的第三方模型（DeepSeek / OpenAI / Claude）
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
            let c_in = inp as f64 * rates.input / 1e6;
            let c_cr = cache_read as f64 * rates.cache_read / 1e6;
            let c_cw = cache_write as f64 * rates.input / 1e6;
            let c_out = out as f64 * rates.output / 1e6;
            let cache_saved = (cache_read + cache_write) as f64 * rates.input / 1e6 - (c_cr + c_cw);
            return Some(CostBreakdown {
                c_in,
                c_cr,
                c_cw,
                c_out,
                cache_saved,
                long_ctx: false,
                off_peak: false,
            });
        }
        if self.deepseek.contains_key(&lower) {
            return self.deepseek_cost(&lower, ts_ms, inp, cache_read, cache_write, out);
        }
        if self.openai.contains_key(&lower) {
            return self.openai_cost(&lower, raw_in, cache_read, cache_write, out);
        }
        if self.claude.contains_key(&lower) {
            return self.claude_cost(&lower, inp, cache_write, 0, cache_read, out);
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

fn sanitize_gemini(r: GeminiRate) -> GeminiRate {
    GeminiRate {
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
