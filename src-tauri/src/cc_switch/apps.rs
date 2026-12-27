//! Ported from CC Switch v4.0.63, `app_config.rs` and `settings.rs`. MIT © 2025 Jason Young.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum AppType {
    Claude,
    #[serde(
        rename = "claude-desktop",
        alias = "claudeDesktop",
        alias = "claude_desktop"
    )]
    ClaudeDesktop,
    Codex,
    Gemini,
    GrokBuild,
    Opencode,
    OpenClaw,
    Hermes,
    Pi,
    Mcode,
    Kimi,
    Dsh,
    Agy,
    Omp,
    Copilot,
    WorkBuddy,
    Codebuddy,
    ZCode,
    Qoder,
}

/// 原表描述 CC Switch 自身的能力。Turbo 只使用标识、追加方式和重载提示。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AppSpec {
    /// 序列化、命令参数和前端用的应用 ID
    pub(crate) id: &'static str,
    /// 累加式：供应商并存在一个 live 文件里，可以各自启用。
    ///
    /// GitHub Copilot CLI 是混合的：自带模型卡累加式写进 `providers.json`，官方登录卡仍是
    /// 启动式（只打开终端、不写文件，启动时照旧从 settings.json 导入）。
    pub(crate) additive: bool,
    /// 有完整的本地路由和故障转移（`proxy_config` 行）
    pub(crate) local_proxy: bool,
    /// 有设备级的直连 / 路由模式（`live-state.json`，`mode::controller`）。Claude Desktop 经
    /// 同一个路由服务转发，但没有 `proxy_config` 行、不做故障转移，所以只有这一项。
    pub(crate) route_mode: bool,
    /// 支持 Stack 模式（`mode::stack`）
    pub(crate) stack: bool,
    /// 支持桌面端安装探测与优雅重启（只给改了配置必须重启的桌面版做）
    pub(crate) desktop_app: bool,
    /// 改写客户端配置后要提示重启才能生效。累加式一律为 false：DSH、ZCode、WorkBuddy 和
    /// `OpenCode` 2.x 会自己重读配置。`OpenCode` 1.x 需要重启。
    pub(crate) restart_to_apply: bool,
}

impl AppType {
    /// 这个应用的功能表。不要加 `_ =>` 分支：新增应用必须在这里写全每一项。
    pub(crate) const fn spec(self) -> AppSpec {
        match self {
            Self::Claude => AppSpec {
                id: "claude",
                additive: false,
                local_proxy: true,
                route_mode: true,
                stack: true,
                desktop_app: false,
                restart_to_apply: false,
            },
            Self::ClaudeDesktop => AppSpec {
                id: "claude-desktop",
                additive: false,
                local_proxy: false,
                route_mode: true,
                stack: true,
                desktop_app: true,
                restart_to_apply: true,
            },
            Self::Codex => AppSpec {
                id: "codex",
                additive: false,
                local_proxy: true,
                route_mode: true,
                stack: true,
                desktop_app: true,
                restart_to_apply: true,
            },
            Self::Gemini => AppSpec {
                id: "gemini",
                additive: false,
                local_proxy: true,
                route_mode: true,
                stack: false,
                desktop_app: false,
                restart_to_apply: true,
            },
            Self::GrokBuild => AppSpec {
                id: "grokbuild",
                additive: false,
                local_proxy: true,
                route_mode: true,
                stack: false,
                desktop_app: false,
                restart_to_apply: true,
            },
            Self::Opencode => AppSpec {
                id: "opencode",
                additive: true,
                local_proxy: false,
                route_mode: false,
                stack: false,
                desktop_app: false,
                restart_to_apply: false,
            },
            Self::OpenClaw => AppSpec {
                id: "openclaw",
                additive: true,
                local_proxy: false,
                route_mode: false,
                stack: false,
                desktop_app: false,
                restart_to_apply: false,
            },
            Self::Hermes => AppSpec {
                id: "hermes",
                additive: true,
                local_proxy: false,
                route_mode: false,
                stack: false,
                desktop_app: false,
                restart_to_apply: false,
            },
            Self::Pi => AppSpec {
                id: "pi",
                additive: true,
                local_proxy: false,
                route_mode: false,
                stack: false,
                desktop_app: false,
                restart_to_apply: false,
            },
            Self::Mcode => AppSpec {
                id: "mcode",
                additive: true,
                local_proxy: false,
                route_mode: false,
                stack: false,
                desktop_app: false,
                restart_to_apply: false,
            },
            Self::Kimi => AppSpec {
                id: "kimi",
                additive: true,
                local_proxy: false,
                route_mode: false,
                stack: false,
                desktop_app: false,
                restart_to_apply: false,
            },
            Self::Dsh => AppSpec {
                id: "dsh",
                additive: true,
                local_proxy: false,
                route_mode: false,
                stack: false,
                desktop_app: false,
                restart_to_apply: false,
            },
            Self::Agy => AppSpec {
                id: "agy",
                additive: false,
                local_proxy: true,
                route_mode: true,
                stack: true,
                desktop_app: true,
                restart_to_apply: true,
            },
            Self::Omp => AppSpec {
                id: "omp",
                additive: true,
                local_proxy: false,
                route_mode: false,
                stack: false,
                desktop_app: false,
                restart_to_apply: false,
            },
            Self::Copilot => AppSpec {
                id: "copilot",
                additive: true,
                local_proxy: false,
                route_mode: false,
                stack: false,
                desktop_app: false,
                restart_to_apply: false,
            },
            Self::WorkBuddy => AppSpec {
                id: "workbuddy",
                additive: true,
                local_proxy: false,
                route_mode: false,
                stack: false,
                desktop_app: false,
                restart_to_apply: false,
            },
            Self::Codebuddy => AppSpec {
                id: "codebuddy",
                additive: true,
                local_proxy: false,
                route_mode: false,
                stack: false,
                desktop_app: false,
                restart_to_apply: false,
            },
            Self::ZCode => AppSpec {
                id: "zcode",
                additive: true,
                local_proxy: false,
                route_mode: false,
                stack: false,
                desktop_app: false,
                restart_to_apply: false,
            },
            // 国际版、国内版是同一个应用，按设备设置 `qoderEdition` 选数据目录和 CLI。
            // 累加式（同 Kimi）：卡片存库，「添加」写进所选版本 settings.json 的 providers。
            Self::Qoder => AppSpec {
                id: "qoder",
                additive: true,
                local_proxy: false,
                route_mode: false,
                stack: false,
                desktop_app: false,
                restart_to_apply: false,
            },
        }
    }

    // Keep saved order, inserting new applications after the nearest previous
    // known client as CC Switch does when the registry grows.
    pub(crate) fn ordered(saved: &[String]) -> Vec<Self> {
        let mut ordered: Vec<Self> = Vec::with_capacity(Self::ALL.len());
        for id in saved {
            if let Some(app) = Self::ALL.iter().find(|app| app.id() == id)
                && !ordered.contains(app)
            {
                ordered.push(*app);
            }
        }
        for (index, app) in Self::ALL.iter().enumerate() {
            if ordered.contains(app) {
                continue;
            }
            let at = Self::ALL
                .iter()
                .take(index)
                .rev()
                .find_map(|prev| ordered.iter().position(|o| o == prev))
                .map_or(0, |pos| pos + 1);
            ordered.insert(at, *app);
        }
        ordered
    }

    // Wire IDs are stable across UI ordering and release visibility changes.
    pub(crate) const fn turbo_agent_id(self) -> &'static str {
        match self {
            Self::Codex => "0",
            Self::Claude => "1",
            Self::Pi => "2",
            Self::Opencode => "3",
            Self::Mcode => "4",
            Self::Dsh => "5",
            Self::Agy => "6",
            Self::GrokBuild => "7",
            Self::OpenClaw => "8",
            Self::Hermes => "9",
            Self::Kimi => "10",
            Self::Omp => "11",
            Self::WorkBuddy => "12",
            Self::ZCode => "13",
            Self::ClaudeDesktop => "14",
            Self::Gemini => "15",
            Self::Copilot => "16",
            Self::Codebuddy => "17",
            Self::Qoder => "18",
        }
    }

    pub(crate) const fn id(self) -> &'static str {
        self.spec().id
    }

    /// 应用全称（产品名，不翻译）。Claude 与 Claude Desktop、Pi 与 Oh My Pi
    /// 必须能区分，用户可见的错误文案和托盘菜单都用它，不要另建映射。
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Claude => "Claude Code",
            Self::ClaudeDesktop => "Claude Desktop",
            Self::Codex => "Codex",
            Self::Gemini => "Gemini CLI",
            Self::GrokBuild => "Grok Build",
            Self::Opencode => "OpenCode",
            Self::OpenClaw => "OpenClaw",
            Self::Hermes => "Hermes",
            Self::Pi => "Pi",
            Self::Mcode => "MiniMax Code",
            Self::Kimi => "Kimi Code",
            Self::Dsh => "DeepSeek Harness",
            Self::WorkBuddy => "WorkBuddy",
            Self::Agy => "Antigravity",
            Self::Omp => "Oh My Pi",
            Self::Copilot => "Copilot CLI",
            Self::Codebuddy => "CodeBuddy CLI",
            Self::ZCode => "ZCode",
            Self::Qoder => "Qoder CLI",
        }
    }

    /// 所有应用，按默认顺序
    pub(crate) const ALL: [Self; 19] = [
        Self::Claude,
        Self::ClaudeDesktop,
        Self::Codex,
        Self::Gemini,
        Self::GrokBuild,
        Self::Opencode,
        Self::OpenClaw,
        Self::Hermes,
        Self::Pi,
        Self::Mcode,
        Self::Kimi,
        Self::Dsh,
        Self::Agy,
        Self::Omp,
        Self::Copilot,
        Self::WorkBuddy,
        Self::Codebuddy,
        Self::ZCode,
        Self::Qoder,
    ];
}

const fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct VisibleApps {
    #[serde(default = "default_true")]
    pub(crate) claude: bool,
    #[serde(
        rename = "claude-desktop",
        alias = "claudeDesktop",
        alias = "claude_desktop",
        default = "default_true"
    )]
    pub(crate) claude_desktop: bool,
    #[serde(default = "default_true")]
    pub(crate) codex: bool,
    #[serde(default = "default_true")]
    pub(crate) gemini: bool,
    #[serde(default = "default_true")]
    pub(crate) grokbuild: bool,
    #[serde(default = "default_true")]
    pub(crate) opencode: bool,
    #[serde(default = "default_true")]
    pub(crate) openclaw: bool,
    #[serde(default = "default_true")]
    pub(crate) hermes: bool,
    #[serde(default = "default_true")]
    pub(crate) pi: bool,
    #[serde(default = "default_true")]
    pub(crate) omp: bool,
    #[serde(default = "default_true")]
    pub(crate) mcode: bool,
    #[serde(default = "default_true")]
    pub(crate) kimi: bool,
    #[serde(default = "default_true")]
    pub(crate) dsh: bool,
    #[serde(default = "default_true")]
    pub(crate) agy: bool,
    #[serde(default = "default_true")]
    pub(crate) copilot: bool,
    #[serde(default = "default_true")]
    pub(crate) workbuddy: bool,
    #[serde(default = "default_true")]
    pub(crate) codebuddy: bool,
    #[serde(default = "default_true")]
    pub(crate) zcode: bool,
    #[serde(default = "default_true")]
    pub(crate) qoder: bool,
}

impl Default for VisibleApps {
    fn default() -> Self {
        Self {
            claude: true,
            claude_desktop: true,
            codex: true,
            gemini: true,
            grokbuild: true,
            opencode: true,
            openclaw: true,
            hermes: true,
            pi: true,
            mcode: true,
            kimi: true,
            dsh: true,
            agy: true,
            omp: true,
            copilot: true,
            workbuddy: true,
            codebuddy: true,
            zcode: true,
            qoder: true,
        }
    }
}

impl VisibleApps {
    /// Check if the specified app is visible
    pub(crate) const fn is_visible(&self, app: AppType) -> bool {
        match app {
            AppType::Claude => self.claude,
            AppType::ClaudeDesktop => self.claude_desktop,
            AppType::Codex => self.codex,
            AppType::Gemini => self.gemini,
            AppType::GrokBuild => self.grokbuild,
            AppType::Opencode => self.opencode,
            AppType::OpenClaw => self.openclaw,
            AppType::Hermes => self.hermes,
            AppType::Pi => self.pi,
            AppType::Mcode => self.mcode,
            AppType::Kimi => self.kimi,
            AppType::Dsh => self.dsh,
            AppType::Agy => self.agy,
            AppType::Omp => self.omp,
            AppType::Copilot => self.copilot,
            AppType::WorkBuddy => self.workbuddy,
            AppType::Codebuddy => self.codebuddy,
            AppType::ZCode => self.zcode,
            AppType::Qoder => self.qoder,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn turbo_agent_ids_are_stable_and_unique_for_all_clients() {
        let mut clients = AppType::ALL.map(|app| (app.turbo_agent_id(), app.id()));
        clients.sort_by_key(|(id, _)| (id.len(), *id));
        assert_eq!(
            clients.map(|(_, name)| name),
            [
                "codex",
                "claude",
                "pi",
                "opencode",
                "mcode",
                "dsh",
                "agy",
                "grokbuild",
                "openclaw",
                "hermes",
                "kimi",
                "omp",
                "workbuddy",
                "zcode",
                "claude-desktop",
                "gemini",
                "copilot",
                "codebuddy",
                "qoder"
            ]
        );
        for (index, (id, _)) in clients.iter().enumerate() {
            assert_eq!(*id, index.to_string());
        }
    }

    #[test]
    fn visible_apps_defaults_show_every_app_like_the_frontend() {
        let visible = VisibleApps::default();
        assert!(AppType::ALL.iter().all(|&app| visible.is_visible(app)));
    }

    #[test]
    fn app_specs_and_wire_ids_match_cc_switch() -> Result<(), serde_json::Error> {
        let reference: serde_json::Value =
            serde_json::from_str(include_str!("../../../third_party/cc-switch/appSpecs.json"))?;
        assert_eq!(
            serde_json::json!(AppType::ALL.map(AppType::spec)),
            reference
        );
        for app in AppType::ALL {
            assert_eq!(serde_json::json!(app), app.id());
            assert_eq!(
                serde_json::from_value::<AppType>(serde_json::json!(app.id()))?,
                app
            );
        }
        Ok(())
    }
}
