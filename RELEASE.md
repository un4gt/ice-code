# Ice Code 发布

GitHub Actions 为 Windows x64（MSVC）和 Linux x86-64（Ubuntu 24.04 构建，glibc）发布 CLI、Server 和 Desktop。CI 与发版职责分离，Rust 编译使用 sccache：

- **Test（`.github/workflows/test.yml`）**：在 PR、`main` 分支推送或手动触发时运行双平台工作区测试。
- **Lint（`.github/workflows/lint.yml`）**：在 PR、`main` 分支推送或手动触发时并行运行格式检查（`Format`）、依赖禁令（`Dependency bans`）与双平台 `Clippy`。
- **Nightly Release（`.github/workflows/release.yml`）**：当前阶段仅发布 Nightly 预发布版本，暂不发布 Stable。发版流程只负责构建 Web 资源、双平台二进制与安装器，并对产物执行 CLI/Server/Desktop 冒烟验证，不执行任何 lint 或单元测试。

| 频道 | 触发方式 | GitHub Release |
| --- | --- | --- |
| Nightly | 在 Actions 手动触发 `Nightly Release`（可选勾选 `force` 强制重打已发布提交） | 标签与标题均为 `v<workspace.version>-nightly.YYYYMMDD.<run_number>.<run_attempt>`，标记为 prerelease |

手动触发使用所选分支或提交，不启用定时任务。工作流在首阶段检查当前提交是否已经发布过 Nightly：若已发布且未勾选 `force`，会直接跳过整轮编译与打包。每次发版在临时检出中写入版本和仓库地址，先验证 CLI 和 Server 归档能正常启动并服务内嵌 Web 资源，再生成安装脚本、更新清单和 `SHA256SUMS`，并在双平台实测 Desktop 安装器与 15 种语法库加载。所有资产上传到草稿后才公开。

## CLI 和 Server

在目标版本的 Releases 页面获取 cargo-dist 生成的安装脚本。

| 程序 | Windows | Linux | 安装后更新 |
| --- | --- | --- | --- |
| CLI | `ice-code-cli-installer.ps1` | `ice-code-cli-installer.sh` | `ice update` |
| Server | `ice-code-server-installer.ps1` | `ice-code-server-installer.sh` | `ice-server --update` |

安装脚本将更新器放在程序旁。Nightly 安装会向 cargo-dist 更新器传入 `--prerelease`，以便查找最新的预发布版本。手动解压 CLI 或 Server 归档的用户可以再次下载归档，或运行同一版本的安装脚本以启用更新。替换正在使用的 Server 前请先停止服务。

Windows 会先退出主程序，再由更新器完成替换。自动化脚本需要等待更新结果时，可直接运行 `ice-code-cli-update.exe --prerelease` 或 `ice-code-server-update.exe --prerelease`。

## Desktop

Desktop 使用 **Velopack** 打包并内置增量自更新，随包附带外部语法动态库（15 种内置语法）、无重复内嵌前端的同版本 `ice` CLI 以及外置浏览器 Web 前端资产（`web-dist/`）：

- **Windows**：下载并双击 `IceCode-win-Setup.exe` 安装（默认安装至当前用户目录 `%LocalAppData%\IceCode` 或自动回填已有安装位置，安装向导支持直接编辑或浏览修改目录，无需提权即可保留桌面/开始菜单快捷方式、卸载入口与应用内增量自更新；命令行同样支持 `--silent` 与 `--installto <DIR>`；包内随附 Linux `wsl/ice-server` 供 WSL 后端使用）。更新元数据仅发布 `IceCode-<version>-full.nupkg` 与 `releases.win.json`（不冗余发布 Portable 压缩包与旧版 Squirrel `RELEASES`）。
- **Linux**：下载 `IceCode.AppImage`，赋予执行权限后直接运行；更新元数据为 `IceCode-<version>-linux-full.nupkg` 与 `releases.linux.json`。

可在 **Settings → About** 中一键安装/移除 `ice` 命令行工具，或在应用内检查与下载 Velopack 更新（启动约 15 秒后自动检查，之后每 4 小时检查一次；确认重启后由 Velopack 完成原子替换并自动重启）。`ice-desktop --check-grammars` 可验证全部 15 种语法配置。CI 使用 `GITHUB_REPOSITORY` 设置编译时的 `ICE_RELEASE_REPOSITORY`，并在发布成功后自动清理本次运行的临时 Actions Artifacts（仅保留 1 天用于失败排障）。
