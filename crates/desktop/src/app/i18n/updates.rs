use super::Locale;
use crate::app::{notifications, updater::Channel};

pub(in crate::app) struct Text {
    // Updates
    pub(in crate::app) channel_nightly: &'static str,
    pub(in crate::app) channel_stable: &'static str,
    pub(in crate::app) checking: &'static str,
    pub(in crate::app) downloading: &'static str,
    pub(in crate::app) confirm_restart: &'static str,
    pub(in crate::app) restarting: &'static str,
    pub(in crate::app) restart_to_update: &'static str,
    pub(in crate::app) download_update: &'static str,
    pub(in crate::app) check_for_updates: &'static str,
    pub(in crate::app) unavailable_for_build: &'static str,
    pub(in crate::app) preparing_restart: &'static str,

    // Notifications modes & titles
    pub(in crate::app) notif_mode_off: &'static str,
    pub(in crate::app) notif_mode_alerts: &'static str,
    pub(in crate::app) notif_mode_sound: &'static str,
    pub(in crate::app) notif_mode_both: &'static str,
    pub(in crate::app) notif_approval: &'static str,
    pub(in crate::app) notif_input: &'static str,
    pub(in crate::app) notif_guest: &'static str,
    pub(in crate::app) notif_limited: &'static str,
    pub(in crate::app) notif_failed: &'static str,
    pub(in crate::app) notif_completed: &'static str,
    pub(in crate::app) notif_guide_ready: &'static str,
    pub(in crate::app) notif_guide_failed: &'static str,

    // App-level chrome
    pub(in crate::app) review_guide_title: &'static str,
    pub(in crate::app) remote_workspace_unavailable: &'static str,
    pub(in crate::app) environment_settings: &'static str,
    pub(in crate::app) window_minimize: &'static str,
    pub(in crate::app) window_maximize: &'static str,
    pub(in crate::app) window_restore: &'static str,
    pub(in crate::app) window_close: &'static str,
    pub(in crate::app) local_service_unavailable: &'static str,
}

const EN: Text = Text {
    channel_nightly: "Nightly",
    channel_stable: "Stable",
    checking: "Checking…",
    downloading: "Downloading…",
    confirm_restart: "Confirm restart",
    restarting: "Restarting…",
    restart_to_update: "Restart to update",
    download_update: "Download update",
    check_for_updates: "Check for updates",
    unavailable_for_build: "Desktop updates are unavailable for this build.",
    preparing_restart: "Preparing to restart Ice Code Desktop…",

    notif_mode_off: "Off",
    notif_mode_alerts: "Notifications only",
    notif_mode_sound: "Sound only",
    notif_mode_both: "Notifications with sound",
    notif_approval: "Approval needed",
    notif_input: "Input needed",
    notif_guest: "Guest request",
    notif_limited: "Usage limit reached",
    notif_failed: "Thread failed",
    notif_completed: "Thread completed",
    notif_guide_ready: "Review guide ready",
    notif_guide_failed: "Review guide failed",

    review_guide_title: "Review guide",
    remote_workspace_unavailable: "Remote workspace unavailable",
    environment_settings: "Environment settings",
    window_minimize: "Minimize window",
    window_maximize: "Maximize window",
    window_restore: "Restore window",
    window_close: "Close window",
    local_service_unavailable: "The local service is unavailable",
};

const ZH_CN: Text = Text {
    channel_nightly: "Nightly 预览版",
    channel_stable: "Stable 正式版",
    checking: "检查中…",
    downloading: "下载中…",
    confirm_restart: "确认重启",
    restarting: "正在重启…",
    restart_to_update: "重启以更新",
    download_update: "下载更新",
    check_for_updates: "检查更新",
    unavailable_for_build: "当前构建不支持桌面端自动更新。",
    preparing_restart: "正在准备重启 Ice Code 桌面端…",

    notif_mode_off: "关闭",
    notif_mode_alerts: "仅系统通知",
    notif_mode_sound: "仅提示音",
    notif_mode_both: "系统通知与提示音",
    notif_approval: "需要审批",
    notif_input: "需要输入",
    notif_guest: "访客请求",
    notif_limited: "已达用量上限",
    notif_failed: "会话执行失败",
    notif_completed: "会话已完成",
    notif_guide_ready: "审查指南已生成",
    notif_guide_failed: "审查指南生成失败",

    review_guide_title: "审查指南",
    remote_workspace_unavailable: "远端工作区不可用",
    environment_settings: "运行环境设置",
    window_minimize: "最小化窗口",
    window_maximize: "最大化窗口",
    window_restore: "还原窗口",
    window_close: "关闭窗口",
    local_service_unavailable: "本地服务不可用",
};

pub(super) const fn text(locale: Locale) -> &'static Text {
    match locale {
        Locale::En => &EN,
        Locale::ZhCn => &ZH_CN,
    }
}

impl Locale {
    pub(in crate::app) const fn channel_label(self, channel: Channel) -> &'static str {
        let t = self.updates();
        match channel {
            Channel::Nightly => t.channel_nightly,
            Channel::Stable => t.channel_stable,
        }
    }

    pub(in crate::app) const fn notification_mode_label(
        self,
        mode: notifications::Mode,
    ) -> &'static str {
        let t = self.updates();
        match mode {
            notifications::Mode::Off => t.notif_mode_off,
            notifications::Mode::Notifications => t.notif_mode_alerts,
            notifications::Mode::Sound => t.notif_mode_sound,
            notifications::Mode::NotificationsAndSound => t.notif_mode_both,
        }
    }

    pub(in crate::app) fn update_checking_channel(self, channel: Channel) -> String {
        let name = self.channel_label(channel);
        match self {
            Self::En => format!("Checking the {name} channel…"),
            Self::ZhCn => format!("正在检查 {name} 频道…"),
        }
    }

    pub(in crate::app) fn update_downloading_percent(self, percent: u8) -> String {
        match self {
            Self::En => format!("Downloading desktop update · {percent}%"),
            Self::ZhCn => format!("正在下载桌面端更新 · {percent}%"),
        }
    }

    pub(in crate::app) fn update_ready_to_install(self, version: &str) -> String {
        match self {
            Self::En => format!("Version {version} is ready to install."),
            Self::ZhCn => format!("版本 {version} 已就绪，可重启安装。"),
        }
    }

    pub(in crate::app) fn update_available(self, version: &str) -> String {
        match self {
            Self::En => format!("Version {version} is available."),
            Self::ZhCn => format!("发现新版本 {version}。"),
        }
    }

    pub(in crate::app) fn update_up_to_date(self, channel: Channel) -> String {
        let name = self.channel_label(channel);
        match self {
            Self::En => format!("You’re up to date on {name}."),
            Self::ZhCn => format!("当前已是 {name} 频道最新版本。"),
        }
    }

    pub(in crate::app) fn update_check_channel(self, channel: Channel) -> String {
        let name = self.channel_label(channel);
        match self {
            Self::En => format!("Check the {name} channel for a new version."),
            Self::ZhCn => format!("检查 {name} 频道是否有新版本。"),
        }
    }

    pub(in crate::app) fn system_notification_error(self, error: &str) -> String {
        match self {
            Self::En => format!("System notification: {error}"),
            Self::ZhCn => format!("系统通知：{error}"),
        }
    }

    pub(in crate::app) fn could_not_open_path(self, path: &str, error: &str) -> String {
        match self {
            Self::En => format!("Could not open {path}: {error}"),
            Self::ZhCn => format!("无法打开 {path}：{error}"),
        }
    }

    pub(in crate::app) fn update_confirm_message(
        self,
        version: &str,
        has_active_tasks: bool,
    ) -> String {
        match self {
            Self::En => {
                let mut msg = format!("Restart Ice Code Desktop to install version {version}?");
                if has_active_tasks {
                    msg.push_str(" Running local agent tasks will be interrupted.");
                }
                msg
            }
            Self::ZhCn => {
                let mut msg = format!("重启 Ice Code 桌面端以安装版本 {version}？");
                if has_active_tasks {
                    msg.push_str(" 正在运行的本地智能体任务将被中断。");
                }
                msg
            }
        }
    }
}
