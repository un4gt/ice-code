use ice::provider::failure::{FailureCode, FailureStage, ProviderFailure};

use super::Locale;

impl Locale {
    pub fn provider_failure(self, failure: ProviderFailure) -> (String, String) {
        use FailureCode::*;
        let zh = self == Self::ZhCn;
        let (title, hint) = match (zh, failure.code) {
            (true, ModelOptionsUnavailable) => ("未能获取模型选项", "请稍后重试。"),
            (true, ModelNotOffered) => ("所选模型不在当前会话的列表中", "请重新选择可用模型。"),
            (true, ReasoningOptionsUnavailable) => (
                "未能获取思考级别选项",
                "请稍后重试，或使用模型的默认思考级别。",
            ),
            (true, ReasoningNotOffered) => ("所选思考级别不在模型的选项中", "请重新选择思考级别。"),
            (true, SettingNotApplied) => ("代理未确认更改", "请检查所选模型和思考级别。"),
            (true, AuthRequired) => ("需要身份验证", "请检查提供商的登录状态或凭据。"),
            (true, SessionNotFound) => ("代理找不到原会话", "请检查当前环境和提供商实例。"),
            (true, RequestTimeout) => ("等待代理响应超时", "请检查代理运行状态，稍后重试。"),
            (true, AgentDisconnected) => ("代理连接已断开", "请检查代理进程和日志。"),
            (true, AgentError) => match failure.rpc_code {
                Some(-32002) => ("代理找不到请求的资源", "请检查当前会话和资源路径。"),
                Some(-32601) => ("代理不支持此操作", "请检查代理版本。"),
                Some(-32602) => ("代理拒绝了请求参数", "请检查当前会话的设置。"),
                Some(-32603) => ("代理报告内部错误", "请查看对应时间的提供商日志。"),
                _ => ("代理未能完成请求", "请查看对应时间的提供商日志。"),
            },
            (false, ModelOptionsUnavailable) => ("Model options unavailable", "Try again later."),
            (false, ModelNotOffered) => (
                "Model not listed for this session",
                "Select an available model.",
            ),
            (false, ReasoningOptionsUnavailable) => (
                "Reasoning options unavailable",
                "Retry later or use the default reasoning level.",
            ),
            (false, ReasoningNotOffered) => (
                "Reasoning level not listed",
                "Select an available reasoning level.",
            ),
            (false, SettingNotApplied) => (
                "Session settings not confirmed",
                "Check the model and reasoning level.",
            ),
            (false, AuthRequired) => (
                "Authentication required",
                "Check the provider's sign-in status or credentials.",
            ),
            (false, SessionNotFound) => (
                "Session not found",
                "Check the environment and provider instance.",
            ),
            (false, RequestTimeout) => (
                "Agent response timed out",
                "Check the agent status and retry later.",
            ),
            (false, AgentDisconnected) => {
                ("Agent disconnected", "Check the agent process and logs.")
            }
            (false, AgentError) => match failure.rpc_code {
                Some(-32002) => ("Resource not found", "Check the session and resource path."),
                Some(-32601) => (
                    "Operation unsupported by the agent",
                    "Check the agent version.",
                ),
                Some(-32602) => ("Agent rejected parameters", "Check your session settings."),
                Some(-32603) => (
                    "Internal agent error",
                    "Check the provider logs for this request.",
                ),
                _ => (
                    "Agent request failed",
                    "Check the provider logs for this request.",
                ),
            },
        };
        let stage = match (zh, failure.stage) {
            (true, FailureStage::Connect) => "连接代理时",
            (true, FailureStage::New) => "创建会话时",
            (true, FailureStage::Resume) => "恢复会话时",
            (true, FailureStage::Configure) => "配置会话时",
            (true, FailureStage::Prompt) => "处理消息时",
            (false, FailureStage::Connect) => "connecting to the agent",
            (false, FailureStage::New) => "opening the session",
            (false, FailureStage::Resume) => "restoring the session",
            (false, FailureStage::Configure) => "applying session settings",
            (false, FailureStage::Prompt) => "processing the message",
        };
        let title = if zh {
            format!("{stage}{title}")
        } else {
            format!("{title} while {stage}")
        };
        let body = match (zh, failure.stage) {
            (_, FailureStage::Prompt) => hint.to_owned(),
            (true, _) => format!("消息尚未发送。{hint}"),
            (false, _) => format!("Message not sent. {hint}"),
        };
        (title, body)
    }
}
