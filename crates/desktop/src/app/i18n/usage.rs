use time::OffsetDateTime;

use super::Locale;
use crate::app::usage::Period;

pub(in crate::app) struct Text {
    // Periods & metrics
    pub(in crate::app) period_day: &'static str,
    pub(in crate::app) period_week: &'static str,
    pub(in crate::app) period_month: &'static str,
    pub(in crate::app) period_quarter: &'static str,
    pub(in crate::app) breakdown_hour: &'static str,
    pub(in crate::app) breakdown_day: &'static str,
    pub(in crate::app) metric_cost: &'static str,
    pub(in crate::app) metric_tokens: &'static str,

    // Header & status
    pub(in crate::app) title: &'static str,
    pub(in crate::app) waiting_environment: &'static str,
    pub(in crate::app) select_environment: &'static str,
    pub(in crate::app) loading_history: &'static str,
    pub(in crate::app) no_usage_in_range: &'static str,
    pub(in crate::app) scanning: &'static str,
    pub(in crate::app) ready: &'static str,
    pub(in crate::app) model_prices: &'static str,
    pub(in crate::app) updating: &'static str,
    pub(in crate::app) refresh_usage: &'static str,
    pub(in crate::app) close_esc: &'static str,
    pub(in crate::app) auto_prices_unavailable: &'static str,
    pub(in crate::app) no_environments: &'static str,
    pub(in crate::app) all_environments: &'static str,
    pub(in crate::app) no_providers: &'static str,
    pub(in crate::app) all_providers: &'static str,

    // Overview
    pub(in crate::app) hourly_tokens: &'static str,
    pub(in crate::app) daily_tokens: &'static str,
    pub(in crate::app) hourly_cost: &'static str,
    pub(in crate::app) daily_cost: &'static str,
    pub(in crate::app) breakdown: &'static str,
    pub(in crate::app) model: &'static str,
    pub(in crate::app) totals: &'static str,
    pub(in crate::app) processed_tokens: &'static str,
    pub(in crate::app) cached_input: &'static str,
    pub(in crate::app) uncached_input: &'static str,
    pub(in crate::app) output: &'static str,
    pub(in crate::app) cache_savings: &'static str,
    pub(in crate::app) tokens_by_type: &'static str,
    pub(in crate::app) cost_by_type: &'static str,
    pub(in crate::app) cost_by_speed: &'static str,
    pub(in crate::app) token_types: [&'static str; 4],
    pub(in crate::app) cost_types: [&'static str; 5],
    pub(in crate::app) speeds: [&'static str; 3],
    pub(in crate::app) premium: &'static str,
    pub(in crate::app) share: &'static str,
    pub(in crate::app) total: &'static str,
    pub(in crate::app) unpriced: &'static str,
    pub(in crate::app) per_million_tokens: &'static str,
    pub(in crate::app) cache_hit: &'static str,
    pub(in crate::app) set_price: &'static str,
    pub(in crate::app) no_activity_in_window: &'static str,

    // Custom model prices
    pub(in crate::app) price_headings: [&'static str; 5],
    pub(in crate::app) apply_to: &'static str,
    pub(in crate::app) usd_per_million_tokens: &'static str,
    pub(in crate::app) select_env_for_prices: &'static str,
    pub(in crate::app) price_editor_hint: &'static str,
    pub(in crate::app) saved: &'static str,
    pub(in crate::app) custom_model_prices: &'static str,
    pub(in crate::app) custom_prices_subtitle: &'static str,
    pub(in crate::app) discard_changes: &'static str,
    pub(in crate::app) save_changes: &'static str,
    pub(in crate::app) model_id: &'static str,
    pub(in crate::app) add_model_price: &'static str,
    pub(in crate::app) automatic_pricing_after_saving: &'static str,
    pub(in crate::app) mixed: &'static str,
    pub(in crate::app) optional: &'static str,
    pub(in crate::app) input_rate: &'static str,
    pub(in crate::app) remove_row: &'static str,
    pub(in crate::app) undo_reset: &'static str,
    pub(in crate::app) reset_to_automatic: &'static str,
    pub(in crate::app) no_custom_prices: &'static str,
    pub(in crate::app) err_missing_model_id: &'static str,
}

const EN: Text = Text {
    period_day: "Past 24h",
    period_week: "7 days",
    period_month: "30 days",
    period_quarter: "90 days",
    breakdown_hour: "Hour",
    breakdown_day: "Day",
    metric_cost: "Cost",
    metric_tokens: "Tokens",

    title: "Usage",
    waiting_environment: "Waiting for an environment.",
    select_environment: "Select an environment to see usage.",
    loading_history: "Loading usage history…",
    no_usage_in_range: "No usage in the selected range.",
    scanning: "Scanning",
    ready: "Ready",
    model_prices: "Model prices",
    updating: "Updating…",
    refresh_usage: "Refresh usage",
    close_esc: "Close (Esc)",
    auto_prices_unavailable: "Automatic model prices are temporarily unavailable.",
    no_environments: "No environments",
    all_environments: "All environments",
    no_providers: "No providers",
    all_providers: "All providers",

    hourly_tokens: "Hourly processed tokens",
    daily_tokens: "Daily processed tokens",
    hourly_cost: "Hourly cost",
    daily_cost: "Daily cost",
    breakdown: "Breakdown",
    model: "Model",
    totals: "Totals",
    processed_tokens: "Processed tokens",
    cached_input: "Cached input",
    uncached_input: "Uncached input",
    output: "Output",
    cache_savings: "Cache savings",
    tokens_by_type: "Tokens by type",
    cost_by_type: "Cost by type",
    cost_by_speed: "Cost by speed",
    token_types: ["Input", "Cache read", "Cache write", "Output"],
    cost_types: ["Input", "Cache read", "Cache write", "Output", "Other"],
    speeds: ["Standard", "Fast", "Ultrafast"],
    premium: "Premium",
    share: "Share",
    total: "Total",
    unpriced: "Unpriced",
    per_million_tokens: "Per 1M tokens",
    cache_hit: "Cache hit",
    set_price: "Set price",
    no_activity_in_window: "No activity in this window.",

    price_headings: ["Map to", "Input", "Cache read", "Cache write", "Output"],
    apply_to: "Apply to",
    usd_per_million_tokens: "USD / million tokens",
    select_env_for_prices: "Select an environment to see and change its model prices.",
    price_editor_hint: "Blank cache rates use the input price. Enter 0 for free tokens. Mixed cells keep each environment’s rate until you edit them.",
    saved: "Saved",
    custom_model_prices: "Custom model prices",
    custom_prices_subtitle: "Prices and mappings apply to the selected environments.",
    discard_changes: "Discard changes",
    save_changes: "Save changes",
    model_id: "Model ID",
    add_model_price: "Add model price",
    automatic_pricing_after_saving: "Automatic pricing after saving",
    mixed: "Mixed",
    optional: "Optional",
    input_rate: "Input rate",
    remove_row: "Remove row",
    undo_reset: "Undo reset",
    reset_to_automatic: "Reset to automatic",
    no_custom_prices: "No custom prices or mappings. Add a row to set one.",
    err_missing_model_id: "Enter a model ID for every edited row.",
};

const ZH_CN: Text = Text {
    period_day: "近 24 小时",
    period_week: "近 7 天",
    period_month: "近 30 天",
    period_quarter: "近 90 天",
    breakdown_hour: "小时",
    breakdown_day: "天",
    metric_cost: "费用",
    metric_tokens: "Token",

    title: "用量",
    waiting_environment: "正在等待运行环境就绪。",
    select_environment: "请选择运行环境以查看用量。",
    loading_history: "正在加载用量历史…",
    no_usage_in_range: "所选时间范围内暂无用量记录。",
    scanning: "扫描中",
    ready: "就绪",
    model_prices: "模型定价",
    updating: "更新中…",
    refresh_usage: "刷新用量",
    close_esc: "关闭 (Esc)",
    auto_prices_unavailable: "自动模型定价暂时不可用。",
    no_environments: "未选择运行环境",
    all_environments: "全部运行环境",
    no_providers: "未选择 Provider",
    all_providers: "全部 Provider",

    hourly_tokens: "每小时处理 Token 数",
    daily_tokens: "每日处理 Token 数",
    hourly_cost: "每小时费用",
    daily_cost: "每日费用",
    breakdown: "明细",
    model: "模型",
    totals: "汇总",
    processed_tokens: "处理 Token 总量",
    cached_input: "缓存命中输入",
    uncached_input: "未缓存输入",
    output: "输出",
    cache_savings: "缓存节省费用",
    tokens_by_type: "按类型分布（Token）",
    cost_by_type: "按类型分布（费用）",
    cost_by_speed: "按速率分布（费用）",
    token_types: ["输入", "缓存读取", "缓存写入", "输出"],
    cost_types: ["输入", "缓存读取", "缓存写入", "输出", "其他"],
    speeds: ["标准", "快速", "极速"],
    premium: "加速溢价",
    share: "占比",
    total: "合计",
    unpriced: "暂无定价",
    per_million_tokens: "每百万 Token",
    cache_hit: "缓存命中率",
    set_price: "设置定价",
    no_activity_in_window: "此时间窗口内暂无活动。",

    price_headings: ["映射到", "输入", "缓存读取", "缓存写入", "输出"],
    apply_to: "应用于",
    usd_per_million_tokens: "美元 / 百万 Token",
    select_env_for_prices: "请选择运行环境以查看和修改其模型定价。",
    price_editor_hint: "留空的缓存价格默认沿用输入价格；免费 Token 请填 0；标记为“多项不同”的单元格在修改前会保留各运行环境原有价格。",
    saved: "已保存",
    custom_model_prices: "自定义模型定价",
    custom_prices_subtitle: "定价与模型映射将应用于所选运行环境。",
    discard_changes: "放弃更改",
    save_changes: "保存更改",
    model_id: "模型 ID",
    add_model_price: "添加模型定价",
    automatic_pricing_after_saving: "保存后恢复自动定价",
    mixed: "多项不同",
    optional: "可选",
    input_rate: "沿用输入价",
    remove_row: "移除行",
    undo_reset: "撤销重置",
    reset_to_automatic: "恢复自动定价",
    no_custom_prices: "暂无自定义定价或映射，点击右上角添加一行。",
    err_missing_model_id: "请为每一处修改填写模型 ID。",
};

pub(super) const fn text(locale: Locale) -> &'static Text {
    match locale {
        Locale::En => &EN,
        Locale::ZhCn => &ZH_CN,
    }
}

impl Locale {
    pub(in crate::app) fn usage_environments_count(self, count: usize) -> String {
        match self {
            Self::En => format!("{count} environments"),
            Self::ZhCn => format!("{count} 个运行环境"),
        }
    }

    pub(in crate::app) fn usage_providers_count(self, count: usize) -> String {
        match self {
            Self::En => format!("{count} providers"),
            Self::ZhCn => format!("{count} 个 Provider"),
        }
    }

    pub(in crate::app) fn usage_refresh_error(self, error: &str) -> String {
        match self {
            Self::En => format!("Could not refresh usage: {error}"),
            Self::ZhCn => format!("无法刷新用量：{error}"),
        }
    }

    pub(in crate::app) fn usage_group_error(self, error: &str) -> String {
        match self {
            Self::En => format!("Could not group usage: {error}"),
            Self::ZhCn => format!("无法汇总用量：{error}"),
        }
    }

    pub(in crate::app) fn usage_sessions(self, sessions: u64, formatted: &str) -> String {
        match self {
            Self::En => {
                let noun = if sessions == 1 { "session" } else { "sessions" };
                format!("{formatted} {noun}")
            }
            Self::ZhCn => format!("{formatted} 次会话"),
        }
    }

    pub(in crate::app) fn usage_headline_cost(self, sessions: &str) -> String {
        match self {
            Self::En => format!("{sessions} · API estimate"),
            Self::ZhCn => format!("{sessions} · 按 API 定价估算"),
        }
    }

    pub(in crate::app) fn usage_unpriced_tooltip(self, pct: &str) -> String {
        match self {
            Self::En => format!("API estimate excludes {pct} of tokens without known prices."),
            Self::ZhCn => format!("API 估算未包含占比 {pct} 的未知定价 Token。"),
        }
    }

    pub(in crate::app) fn usage_provider_cost_detail(self, ratio: &str, tokens: &str) -> String {
        match self {
            Self::En => format!("{ratio} of cost · {tokens} tokens"),
            Self::ZhCn => format!("占总费用 {ratio} · {tokens} Token"),
        }
    }

    pub(in crate::app) fn usage_provider_tokens_detail(self, ratio: &str, cost: &str) -> String {
        match self {
            Self::En => format!("{ratio} of tokens · {cost}"),
            Self::ZhCn => format!("占总 Token {ratio} · {cost}"),
        }
    }

    pub(in crate::app) fn usage_model_cost_share(self, provider: &str, ratio: &str) -> String {
        match self {
            Self::En => format!("{provider} · {ratio} of cost"),
            Self::ZhCn => format!("{provider} · 占总费用 {ratio}"),
        }
    }

    pub(in crate::app) fn usage_tokens_no_known_price(self, tokens: &str) -> String {
        match self {
            Self::En => format!("{tokens} tokens have no known price"),
            Self::ZhCn => format!("有 {tokens} Token 暂无已知定价"),
        }
    }

    pub(in crate::app) fn usage_changes_apply_to(self, target: &str) -> String {
        match self {
            Self::En => format!("Changes apply to {target}"),
            Self::ZhCn => format!("更改将应用于：{target}"),
        }
    }

    pub(in crate::app) fn usage_counted_as(self, model: &str) -> String {
        match self {
            Self::En => format!("Counted as {model}"),
            Self::ZhCn => format!("按 {model} 计价"),
        }
    }

    pub(in crate::app) fn usage_could_not_read_prices(self, error: &str) -> String {
        match self {
            Self::En => format!("Could not read model prices: {error}"),
            Self::ZhCn => format!("无法读取模型定价：{error}"),
        }
    }

    pub(in crate::app) fn usage_duplicate_model(self, model: &str) -> String {
        match self {
            Self::En => format!("{model} is listed more than once."),
            Self::ZhCn => format!("模型 {model} 重复出现。"),
        }
    }

    pub(in crate::app) fn usage_self_mapping(self, model: &str) -> String {
        match self {
            Self::En => format!("{model} cannot map to itself."),
            Self::ZhCn => format!("模型 {model} 不能映射到自身。"),
        }
    }

    pub(in crate::app) fn usage_invalid_rate(self, field: usize, model: &str) -> String {
        let heading = self.usage().price_headings[field];
        match self {
            Self::En => format!("Enter a valid {} rate for {model}.", heading.to_lowercase()),
            Self::ZhCn => format!("请为 {model} 输入有效的{heading}价格。"),
        }
    }

    pub(in crate::app) fn usage_circular_mapping(self, model: &str) -> String {
        match self {
            Self::En => format!("{model} is part of a circular model mapping."),
            Self::ZhCn => format!("模型 {model} 存在循环映射。"),
        }
    }

    pub(in crate::app) fn usage_bucket_label(
        self,
        at: OffsetDateTime,
        period: Period,
        with_date: bool,
    ) -> String {
        match self {
            Self::En => {
                const MONTHS: [&str; 12] = [
                    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov",
                    "Dec",
                ];
                let day = || {
                    format!(
                        "{} {}",
                        MONTHS[usize::from(u8::from(at.month())) - 1],
                        at.day()
                    )
                };
                if period != Period::Day {
                    return day();
                }
                let hour = match at.hour() % 12 {
                    0 => 12,
                    value => value,
                };
                let meridiem = if at.hour() < 12 { "AM" } else { "PM" };
                if with_date {
                    format!("{}, {hour} {meridiem}", day())
                } else {
                    format!("{hour} {meridiem}")
                }
            }
            Self::ZhCn => {
                let day = || format!("{}月{}日", u8::from(at.month()), at.day());
                if period != Period::Day {
                    return day();
                }
                if with_date {
                    format!("{} {:02}:00", day(), at.hour())
                } else {
                    format!("{:02}:00", at.hour())
                }
            }
        }
    }
}
