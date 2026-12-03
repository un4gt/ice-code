# Ice Code 发布

GitHub Actions 为 Windows x64（MSVC）和 Linux x86-64（Ubuntu 24.04 构建，glibc）发布 CLI、Server 和 Desktop。分支推送和 PR 会在两个平台运行格式检查、Clippy 和工作区测试，Rust 编译使用 sccache。

| 频道 | 触发方式 | GitHub Release |
| --- | --- | --- |
| Nightly | 默认分支每日 UTC 19:17、在 Actions 手动运行 Release，或推送匹配当前提交的 nightly 标签 | 标签为 `nightly-<12 位提交哈希>`，标题为 `v<workspace.version>-nightly.YYYYMMDD.<run_number>.<run_attempt>`，标记为 prerelease |
| Stable | 推送严格符合 `v主版本.次版本.修订号` 的 Git 标签，例如 `v1.2.3` | 使用标签内的版本号发布，设为 Latest |

定时任务使用默认分支，手动任务使用所选提交。工作流在临时检出中设置版本和仓库地址。每次发版会测试两个平台，从 CLI 和 Server 的归档启动服务并请求内嵌 Web 资源，随后生成安装脚本、更新清单和 `SHA256SUMS`。所有资产上传到草稿后才公开。

## CLI 和 Server

在目标版本的 Releases 页面获取 cargo-dist 生成的安装脚本。

| 程序 | Windows | Linux | 安装后更新 |
| --- | --- | --- | --- |
| CLI | `ice-code-cli-installer.ps1` | `ice-code-cli-installer.sh` | `ice update` |
| Server | `ice-code-server-installer.ps1` | `ice-code-server-installer.sh` | `ice-server --update` |

`nightly-0df256b01117` 的 CLI 和 Server 使用旧安装包名 `t3coder` 和 `t3coder-server`。从该版本迁移时，运行新版对应的安装脚本一次，以便更新器使用新的包名查找后续版本。

安装脚本将更新器放在程序旁。Stable 安装默认检查正式版。Nightly 安装向 cargo-dist 更新器传入 `--prerelease`，允许选择预发布版本。手动解压 CLI 或 Server 归档的用户可以再次下载归档，或运行同一版本的安装脚本以启用更新。替换正在使用的 Server 前请先停止服务。

Windows 会先退出主程序，再由更新器完成替换。自动化脚本需要等待更新结果时，可直接运行 `ice-code-cli-update.exe` 或 `ice-code-server-update.exe`。Nightly 需要加上 `--prerelease`。

## Desktop

首次安装可运行同一发布页中的 `ice-code-desktop-installer.ps1`（Windows）或 `ice-code-desktop-installer.sh`（Linux）。安装器将程序与对应平台的语法动态库一起安装。`ice-desktop --check-grammars` 可验证全部 15 种语法配置。手动安装可解压 `ice-desktop-x86_64-pc-windows-msvc.zip` 或 `ice-desktop-x86_64-unknown-linux-gnu.tar.gz`，保留程序旁的动态库。请选择当前用户有写权限的目录，以便应用替换自身。

Desktop 从安装包的频道开始检查更新。在 **Settings → About** 可以切换 Nightly 或 Stable、手动检查和查看发行说明。启动约 15 秒后自动检查，之后每 4 小时检查一次。发现新版本后可从侧栏下载，下载完成后确认重启。如果有正在执行的本地任务，确认框会提示重启会中断任务。

Desktop 从公开 GitHub Release 下载当前平台的 `ice-desktop-update-<target>.tar.gz`，核对大小和 SHA-256，将语法库写入安装目录下的 `ice-resources/<version>/`，再替换可执行文件。安装或启动新文件失败时，更新助手会尝试恢复并重新打开旧版本。CI 使用 `GITHUB_REPOSITORY` 设置编译时的 `ICE_RELEASE_REPOSITORY`。
